use std::collections::{BTreeSet, HashSet, VecDeque};
use std::sync::Arc;

use craft_geom::kurbo::PathEl;
use vectorcraft_doc::image_quad::max_stretch;
use vectorcraft_doc::node::ClipPaint;
use vectorcraft_doc::symbol_overrides::SymbolOverride;
use vectorcraft_doc::{InlinePlacement, Knockout, MaskId, OpacityMask};

use super::outlined::EffectGroup;
use super::output::{sanitize_id, valid_xml_value, xml_attr_escape};
use super::paint::{
    MAX_IMAGE_SIZES, SHARED_IMAGE_SIZE, StrokePlan, exact_matrix, has_halo, has_raster, mixes_spot_inks, pixel_gradient, shown_ramp, shown_stroke,
};
use super::text::OUTLINE_TOLERANCE;
use super::{
    Affine, AppearanceItem, ArtPlace, BezPath, BlendMode, Document, DrawnSize, FillRule, FilterContext, HashMap, ImageSizes, ImageTag, KnockoutMark,
    Node, NodeKind, Paint, PathData, PatternNesting, Props, Rect, SampledFor, StrokeAlign, StrokeLayer, StrokeSpace, Writer, Written, WrittenShape,
    blend_css, css, fmt_num, stroke,
};

#[cfg(test)]
thread_local! {
    static ART_PATH_FORMATS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Nodes inspected for strokes in nested symbol art on this thread.
    static NESTED_STROKE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Objects [`Writer::blends_in`] looked at on this thread.
    static BLEND_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Those it looked at in a search of symbol art ([`Writer::search_symbol_art`]).
    static SYMBOL_BLEND_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The limit exports on this thread use in place of [`MAX_SYMBOL_TEXT`].
    static SYMBOL_TEXT_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_SYMBOL_TEXT) };
}

/// A symbol's definitions and the instance transforms that can `<use>` them.
pub(super) struct SymbolDef {
    reuse: Reuse,
    nested_strokes: NestedStrokes,
    /// The art can hold the pieces of a mesh-warped image ([`holds_warp_pieces`]) and the file
    /// writes them wider ([`Writer::page_pieces`]).
    warp_pieces: bool,
    /// The regular definitions and, when needed, those that retain clear bounds for live filters: for
    /// the symbol's own size and axes (`None`) and, when the art holds `warp_pieces`, for each other
    /// size and turn on the page ([`Writer::symbol_placement`]). Each list can hold definitions for
    /// different pattern nesting, link contexts, opacity mask contexts, or sizes of images.
    written: HashMap<SymbolPlacement, [Vec<WrittenSymbol>; 2]>,
}

/// The size and turn on the page that a symbol is written for: the bits of the placement's rounded
/// linear part, or `None` for the symbol's own size and axes.
type SymbolPlacement = Option<[u32; 4]>;

struct WrittenSymbol {
    id: String,
    filter_dependent: bool,
    /// The objects in the placed art of the 9-slice instances in the def (see
    /// [`Writer::symbol_nodes`]), charged again for each `<use>` of it.
    nodes: u64,
    nesting: PatternNesting,
    /// Whether it was written for instances inside an `<a>`, and so without the links in its art.
    in_link: bool,
    /// The links in its art, written or not.
    links: Option<FoundLinks>,
    /// The sizes its images were sampled for.
    sampled: SampledFor,
    /// This records the symbol's mask context if any gradients depend on it.
    in_mask: Option<bool>,
    /// The copies of symbol art written in the def ([`MaskLog::copies`]).
    copies: usize,
    /// The masks written with the def ([`MaskLog`]).
    masks: Vec<Arc<WrittenMasks>>,
    /// How deep the symbols and inline graphics in the def nest.
    art: ArtNesting,
}

/// How deep the symbols and inline graphics in a `<symbol>` or `<pattern>` definition nest.
#[derive(Clone, Copy, Default)]
pub(super) struct ArtNesting {
    /// Where the definition lacks art that was nested too deep ([`Writer::art_cut`]): how many symbols and
    /// inline graphics it was written in.
    pub(super) cut_at: Option<(u32, u32)>,
    /// How many instances are in one another there, also through the definitions it shares, counted from
    /// the object that uses the definition, which can be one itself. 0 where the definition has no instance.
    pub(super) symbols: u32,
    /// How many levels of inline graphics are in the definition, counted in the same way.
    pub(super) inlines: u32,
}

/// Where a `<symbol>` or `<pattern>` definition is used.
#[derive(Clone, Copy, Default)]
pub(super) struct ArtPosition {
    /// The symbols and inline graphics around it.
    pub(super) symbols: u32,
    pub(super) inlines: u32,
    /// How many symbols may be around an instance ([`Writer::max_symbol_nest`]).
    pub(super) most_symbols: u32,
    /// Whether a definition that lacks art is used here too, as the file takes no more definitions.
    pub(super) any_art: bool,
}

impl ArtNesting {
    /// Whether the art in the definition stays within the limits for nesting `at` a position.
    fn fits(&self, at: ArtPosition) -> bool {
        let symbols_fit = self.symbols == 0 || at.symbols + self.symbols <= at.most_symbols + 1;
        symbols_fit && (self.inlines == 0 || at.inlines + self.inlines <= MAX_INLINE_NEST)
    }

    /// Whether another definition written `at` a position would not hold more art.
    pub(super) fn is_whole(&self, at: ArtPosition) -> bool {
        self.cut_at.is_none_or(|(s, i)| at.symbols >= s && at.inlines >= i)
    }

    /// Whether the definition can be used `at` a position: it fits there, and is whole there or the file
    /// takes no more definitions.
    pub(super) fn serves(&self, at: ArtPosition) -> bool {
        self.fits(at) && (at.any_art || self.is_whole(at))
    }

    /// Whether the file takes no more definitions and each of those in `written` nests too deep `at` a
    /// position.
    pub(super) fn none_fits<'n>(written: impl Iterator<Item = &'n Self>, at: ArtPosition) -> bool {
        let mut written = written.peekable();
        at.any_art && written.peek().is_some() && written.all(|n| !n.fits(at))
    }
}

/// What [`Writer::symbol_reach`], [`Writer::inline_reach`] and [`Writer::art_cut`] are around a definition.
pub(super) struct EnclosingArt(u32, u32, bool);

impl Writer<'_> {
    /// Where a definition for the object being written is used. `room` tells whether the file has room for
    /// more text.
    pub(super) fn art_position(&self, room: bool) -> ArtPosition {
        let any_art = self.cut_symbols >= MAX_CUT_SYMBOLS || !room;
        ArtPosition { symbols: self.symbol_nest, inlines: self.inline_nest, most_symbols: self.max_symbol_nest, any_art }
    }

    /// Starts to measure the art of a definition.
    pub(super) fn start_art_nesting(&mut self) -> EnclosingArt {
        EnclosingArt(std::mem::take(&mut self.symbol_reach), std::mem::take(&mut self.inline_reach), std::mem::take(&mut self.art_cut))
    }

    /// How deep the art written since [`Self::start_art_nesting`] gave `around` nests, in a definition used
    /// `at` a position.
    pub(super) fn end_art_nesting(&mut self, around: EnclosingArt, at: ArtPosition) -> ArtNesting {
        self.cut_symbols += u32::from(self.art_cut);
        self.art_nesting_since(around, at)
    }

    /// [`Self::end_art_nesting`] for art that is no definition of its own, as masks are.
    fn art_nesting_since(&mut self, around: EnclosingArt, at: ArtPosition) -> ArtNesting {
        let nesting = ArtNesting {
            cut_at: self.art_cut.then_some((at.symbols, at.inlines)),
            symbols: self.symbol_reach.saturating_sub(at.symbols),
            inlines: self.inline_reach.saturating_sub(at.inlines),
        };
        let EnclosingArt(symbols, inlines, cut) = around;
        self.symbol_reach = self.symbol_reach.max(symbols);
        self.inline_reach = self.inline_reach.max(inlines);
        self.art_cut |= cut;
        nesting
    }

    /// Counts the art of a written definition, used again `at` a position, as art written there.
    pub(super) fn note_art_nesting(&mut self, nesting: ArtNesting, at: ArtPosition) {
        self.art_cut |= nesting.cut_at.is_some();
        if nesting.symbols > 0 {
            self.symbol_reach = self.symbol_reach.max(at.symbols + nesting.symbols);
        }
        if nesting.inlines > 0 {
            self.inline_reach = self.inline_reach.max(at.inlines + nesting.inlines);
        }
    }
}

impl WrittenSymbol {
    /// Returns whether the definition serves the instance's pattern nesting, link context, and mask context.
    fn serves(&self, nest: u32, in_link: bool, in_mask: bool) -> bool {
        self.nesting.serves(nest) && (self.links.is_none() || self.in_link == in_link) && self.in_mask.is_none_or(|m| m == in_mask)
    }
}

/// The links around the object being written ([`Writer::linked`]).
#[derive(Default)]
pub(super) struct Links {
    /// The URL of the `<a>` that is open.
    open: Option<String>,
    /// The URL of a group or layer that has no `<a>` of its own because something in it links
    /// elsewhere: the objects directly in it take it when they have no link.
    passed: Option<String>,
    /// The links of the objects in the symbol definition being written, written there or not.
    found: Option<FoundLinks>,
}

/// A hidden member of a knockout group ([`Writer::kept_hidden`]): the number of the group's elements
/// below it, the member and what the flattened groups around it give it.
type HiddenMember<'n> = (usize, &'n Node, Flattened<'n>);

/// What the neutral groups that a knockout group flattens ([`Node::knockout_elements`]) give a member.
#[derive(Clone, Default)]
struct Flattened<'n> {
    /// The link of the innermost linked group around it.
    url: Option<&'n str>,
    /// The groups around it that are written for their attributes, outermost first.
    groups: Vec<HeldGroup<'n>>,
}

/// A flattened group with attributes of its own ([`has_own_attributes`]), written as a plain `<g>`
/// around its members.
#[derive(Clone, Copy)]
struct HeldGroup<'n> {
    node: &'n Node,
    /// Whether a member has the id of the group, whose element is then the one with the identity.
    shares_id: bool,
}

/// How many of the outermost groups `a` and `b` have in common.
fn common_groups(a: &[HeldGroup<'_>], b: &[HeldGroup<'_>]) -> usize {
    a.iter().zip(b).take_while(|(a, b)| std::ptr::eq(a.node, b.node)).count()
}

/// The groups that all of the first `count` elements of a knockout group are in, and the `hidden`
/// members among them. `around` tells the groups of each element.
fn groups_around<'n>(around: &[Flattened<'n>], hidden: &VecDeque<HiddenMember<'n>>, count: usize) -> Vec<HeldGroup<'n>> {
    let mut members = around.iter().take(count).chain(hidden.iter().filter(|(below, ..)| *below < count).map(|(_, _, around)| around));
    let Some(first) = members.next() else { return vec![] };
    let mut groups = first.groups.clone();
    for member in members {
        groups.truncate(common_groups(&groups, &member.groups));
    }
    groups
}

/// The groups around the member of a knockout group that is written next: the first of the `hidden`
/// members when it has at most `elements` elements below it, or else the element that `around` is for.
fn next_groups<'a, 'n>(hidden: &'a VecDeque<HiddenMember<'n>>, elements: usize, around: &'a Flattened<'n>) -> &'a [HeldGroup<'n>] {
    &hidden.front().filter(|(below, ..)| *below <= elements).map_or(around, |(_, _, around)| around).groups
}

/// Does `n` have an SVG id, data, classes, events or attributes of other applications?
fn has_own_attributes(n: &Node) -> bool {
    n.extras().attrs.as_deref().is_some_and(|a| {
        a.svg_id.as_deref().is_some_and(|id| !id.is_empty())
            || a.data.iter().any(|(k, _)| k != "name" && !k.starts_with("vc-"))
            || !(a.classes.is_empty() && a.events.is_empty() && a.foreign.is_empty())
    })
}

/// The pieces of a mesh-warped image as they are written ([`Writer::page_pieces`]).
struct PagePieces {
    /// The pieces, each reaching past its triangle by a set distance on the page
    /// ([`vectorcraft_effects::page_warp_piece`]), so that a viewer shows no seams between them.
    wide: Vec<Arc<Node>>,
    /// Which pieces may show what is below them, `None` when the image is partly transparent
    /// ([`vectorcraft_effects::unread_warp_pieces`]).
    unread: Option<Vec<bool>>,
    /// Whether a piece can show the pieces below it ([`vectorcraft_effects::warp_pieces_show_through`]).
    show_through: bool,
}

/// The links of some objects: one URL that all of them have, or several.
#[derive(Clone)]
enum FoundLinks {
    One(String),
    Several,
}

impl FoundLinks {
    /// Whether one of them leads elsewhere than `url`.
    fn differ_from(&self, url: &str) -> bool {
        !matches!(self, Self::One(one) if one == url)
    }
}

impl Links {
    /// Notes a link to `url`.
    fn find(&mut self, url: &str) {
        match &self.found {
            None => self.found = Some(FoundLinks::One(url.to_string())),
            Some(found) if found.differ_from(url) => self.found = Some(FoundLinks::Several),
            Some(_) => {}
        }
    }

    /// Notes the links that a symbol definition holds.
    fn find_all(&mut self, links: Option<&FoundLinks>) {
        match links {
            Some(FoundLinks::One(url)) => self.find(url),
            Some(FoundLinks::Several) => self.found = Some(FoundLinks::Several),
            None => {}
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct SymbolKey {
    name: String,
    appearance: SymbolAppearance,
    nesting: Option<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum SymbolAppearance {
    Base,
    Sampled([u32; 3]),
    Scaled(u64),
}

impl SymbolAppearance {
    /// The instance art that can be shared, independent of placement.
    fn of(inst: &Node) -> Option<Self> {
        if !inst.extras().symbol_overrides.is_empty() || vectorcraft_brush::stain(inst).is_some() {
            return None;
        }
        let scale = inst.art_stroke_scale();
        match (scale != 1.0, inst.extras().repeater_color.is_some()) {
            (false, false) => Some(Self::Base),
            (false, true) => sampled_symbol_ink(inst).map(Self::Sampled),
            (true, false) => Some(Self::Scaled(scale.to_bits())),
            (true, true) => None,
        }
    }
}

/// The exact Lab components used by a generated Repeater color. Other stored paints
/// can require placement-specific work and stay in the existing per-instance path.
fn sampled_symbol_ink(node: &Node) -> Option<[u32; 3]> {
    let Paint::Solid { color: vectorcraft_color::Color::Lab { l, a, b }, swatch: None, tint } = node.extras().repeater_color.as_deref()? else {
        return None;
    };
    (*tint == 1.0 && [*l, *a, *b].iter().all(|value| value.is_finite())).then(|| [l.to_bits(), a.to_bits(), b.to_bits()])
}

/// Which instance transforms paint a symbol's art exactly as the def under that transform (the
/// canvas transforms the art's geometry alone: stroke weights, effects, patterns and unlinked
/// masks stay put).
#[derive(Clone, Copy)]
pub(crate) struct Reuse {
    /// Translations (no pattern paints or unlinked masks).
    moves: bool,
    /// Rigid transforms (nor effects or brushes).
    turns: bool,
    /// Reflections when the other restrictions allow them (no uneven width profiles).
    reflects: bool,
    /// Any other transform (nor strokes or live objects).
    scales: bool,
}

/// Can `art`, with the symbols and patterns it shows, hold the pieces of a mesh-warped image? They
/// overlap by a set distance along the page's axes, so a def of such art stands only for placements
/// with the size and the axes it was written for ([`keeps_page_axes`]). `find` finds a symbol of
/// `doc` by name. An envelope or an effect that bends art counts only when some of the art can draw an
/// image ([`can_draw_image`]) or is painted with a contour gradient. The paints include those that symbol
/// instances give the objects of their symbols.
pub(super) fn holds_warp_pieces<'d>(doc: &'d Document, find: &dyn Fn(&str) -> Option<&'d vectorcraft_doc::Symbol>, art: Vec<&'d Node>) -> bool {
    let (mut stack, mut symbols, mut patterns) = (art, HashSet::new(), HashSet::new());
    let (mut bent, mut image) = (false, false);
    while let Some(n) = stack.pop() {
        if n.extras().warp_piece || n.is_distorted_image() || matches!(n.kind, NodeKind::PlacedDocument(_)) {
            return true;
        }
        bent |= matches!(n.kind, NodeKind::Envelope { .. })
            || node_appearances(n).any(|ap| ap.effects.iter().chain(ap.items.iter().flat_map(|i| i.effects())).any(|e| e.visible && bends(e)));
        image |= can_draw_image(n);
        let mut show = |name: &'d str| {
            if symbols.insert(name)
                && let Some(s) = find(name)
            {
                stack.push(&s.art);
            }
        };
        let mut paints = vec![];
        for ap in node_appearances(n) {
            paints.extend(ap.items.iter().map(|i| i.paint()));
        }
        // An instance paints the objects of its symbol with its overrides.
        paints.extend(n.extras().symbol_overrides.iter().flat_map(|o| [&o.fill, &o.stroke]).flatten());
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => show(symbol),
            NodeKind::Text(t) => {
                for run in &t.runs {
                    paints.extend([&run.style.fill, &run.style.stroke]);
                    if let Some(art) = &run.inline {
                        show(&art.symbol);
                    }
                }
            }
            _ => {}
        }
        for p in paints {
            // A contour gradient is drawn as pixels.
            image |= matches!(p, Paint::Gradient(g) if g.contour().is_some());
            if let Paint::Pattern { pattern, .. } = p
                && patterns.insert(pattern.as_str())
                && let Some(def) = doc.pattern(pattern)
            {
                stack.extend(def.art.iter().map(|a| &**a));
            }
        }
        if bent && image {
            return true;
        }
        stack.extend(n.extras().mask.as_ref().map(|m| &*m.art));
        stack.extend(n.children().into_iter().flatten().map(|c| &**c));
    }
    false
}

/// Is `e` an effect that moves the points of the art, as a warp does?
fn bends(e: &vectorcraft_doc::Effect) -> bool {
    e.id.starts_with("warp.") || e.id.starts_with("distort.")
}

/// Can `n` itself, apart from its members, its opacity mask, its paints and the symbols it shows, draw an
/// image? Besides an image, type can, whose characters can be bitmaps, and so can brushed strokes and the
/// effects that do not only bend art.
fn can_draw_image(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Image(_) | NodeKind::Text(_))
        || node_appearances(n).any(|ap| {
            ap.effects.iter().chain(ap.items.iter().flat_map(|i| i.effects())).any(|e| e.visible && !bends(e))
                || ap.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()))
        })
}

/// How deep symbols may sit in one another's art. Deeper instances are left out, with a warning
/// ([`NESTED_SYMBOLS`]). Each level adds three elements inside one another, such as a `<use>`, its
/// `<symbol>` and a group, or more with filters and masks. SVG import refuses a file with more than
/// [`crate::import::MAX_ELEMENT_DEPTH`], which is lower in the web app, and so is this. A file that is past
/// it even so is written with [`SHALLOW_SYMBOL_NEST`]. The text and the objects of the copies have limits of
/// their own ([`MAX_SYMBOL_TEXT`]).
pub(super) const MAX_SYMBOL_NEST: u32 = if cfg!(target_arch = "wasm32") { SHALLOW_SYMBOL_NEST } else { 48 };

/// How deep symbols may sit in one another's art where a deeper file is one that import refuses.
pub(super) const SHALLOW_SYMBOL_NEST: u32 = 8;

/// What an export leaves out past [`MAX_SYMBOL_NEST`] and [`MAX_INLINE_NEST`].
pub(super) const NESTED_SYMBOLS: &str = "symbols nested too deep in one another are left out";

/// What an export says of a file that import refuses with [`SHALLOW_SYMBOL_NEST`] too.
pub(super) const UNREADABLE_SYMBOLS: &str = "the symbols nested in one another are too many or too deep for VectorCraft to open this file";

/// How deep inline graphics may sit in the type of one another's art. Deeper ones are left out, with a
/// warning ([`NESTED_SYMBOLS`]). The canvas draws fewer of them ([`vectorcraft_doc::MAX_INLINE_DEPTH`]).
pub(super) const MAX_INLINE_NEST: u32 = 8;

/// How many symbol defs an export writes for a size or turn of their own because the symbol holds a
/// bent image ([`holds_warp_pieces`]). Further sizes and turns use the symbol's regular def.
const MAX_PLACED_SYMBOLS: u32 = 256;

/// How many symbol and pattern defs without their most deeply nested art an export writes before objects at
/// any depth share them ([`ArtNesting::serves`]).
const MAX_CUT_SYMBOLS: u32 = 512;

/// How much text (in bytes) copies of symbol art add to one file before no more are started, as
/// much as an EPS file may hold: each instance that can't share a definition writes its symbol's
/// art again, with every such instance nested in it, so nesting depth alone doesn't bound the file.
/// The text of a copy counts when the copy ends, so copies nested in it can start after its own text
/// has passed the limit.
const MAX_SYMBOL_TEXT: usize = 256 << 20;

/// What an export that reaches [`MAX_SYMBOL_TEXT`] leaves out.
const SYMBOL_TEXT: &str = "the symbol art is too large for SVG: symbol instances past 256 MB of copied symbol art were left out";

/// A copy of symbol art being written ([`Writer::start_symbol_copy`]).
struct SymbolCopy {
    /// [`Writer::symbol_text`] before the copy's own text.
    counted: usize,
    /// The length of the body before the copy.
    body: usize,
    /// [`Writer::shared_len`] before the copy.
    shared: usize,
    /// How many times the copy's text in the body counts: once, and once for each knockout shape
    /// that will repeat it. 0 in such a shape.
    times: usize,
}

/// Whether writing this art can try to place another symbol, whose output depends on depth.
fn has_symbol_placements(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. })
        || matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()))
        || vectorcraft_doc::live::is_live(n)
        || n.extras().mask.as_ref().is_some_and(|m| has_symbol_placements(&m.art))
        || n.children().into_iter().flatten().any(|child| has_symbol_placements(child))
}

/// Gradient placement and outside-aligned stroke masks need the shape's geometric box.
/// Solid colours and patterns do not, so avoid walking their path geometry for a box.
fn export_shape_bounds(n: &Node) -> Option<Rect> {
    n.appearance
        .items
        .iter()
        .any(|item| match item {
            AppearanceItem::Fill(f) => f.visible && matches!(f.paint, Paint::Gradient(_)),
            AppearanceItem::Stroke(s) => {
                s.visible && s.width > 0.0 && !s.paint.is_none() && (matches!(s.paint, Paint::Gradient(_)) || s.align == StrokeAlign::Outside)
            }
        })
        .then(|| n.geometric_bounds())
        .flatten()
}

fn uneven_width(stroke: &StrokeLayer) -> bool {
    stroke.profile.as_ref().is_some_and(|profile| profile.points.iter().any(|&(_, left, right)| left != right))
}

/// The canvas places the centerline before stroking it. When SVG outlines in local coordinates,
/// a reflection reverses the path normal, so exchange the two widths before forming the outline.
/// `in_mask`: the art is in an opacity mask ([`shown_ramp`]).
fn reflected_width_appearance(doc: &Document, appearance: &vectorcraft_doc::Appearance, in_mask: bool) -> Option<vectorcraft_doc::Appearance> {
    if !appearance.painted_strokes().any(|s| s.width > 0.0 && uneven_width(s)) {
        return None;
    }
    let mut appearance = appearance.clone();
    for item in &mut appearance.items {
        if let AppearanceItem::Stroke(stroke) = item
            && uneven_width(stroke)
            && let Some(profile) = &mut stroke.profile
        {
            for (_, left, right) in &mut profile.points {
                std::mem::swap(left, right);
            }
            if stroke.gradient_mode == vectorcraft_doc::StrokeGradientMode::Across
                && stroke.path_gradient().is_some()
                && let Paint::Gradient(paint) = &mut stroke.paint
            {
                // Across uses the same path normal. Reverse its complete visible ramp, including
                // repeated runs, so its colors reach the same sides as on the canvas. Two spot inks
                // mix before the runs are written out, which can straighten Smooth midpoints.
                if let std::borrow::Cow::Owned(shown) = shown_ramp(doc, paint, in_mask) {
                    **paint = shown;
                }
                if let std::borrow::Cow::Owned(ramp) = paint.gradient.unrolled() {
                    paint.gradient = ramp;
                }
                paint.gradient.reverse();
            }
        }
    }
    Some(appearance)
}

/// The node's appearance and, for type outside perspective, its drawable type path's appearance.
pub(super) fn node_appearances(n: &Node) -> impl Iterator<Item = &vectorcraft_doc::Appearance> {
    let type_path = match &n.kind {
        NodeKind::Text(t) if n.extras().perspective.is_none() => t.type_path_appearance(),
        _ => None,
    };
    std::iter::once(&*n.appearance).chain(type_path)
}

/// Whether [`Writer::shape`] writes `i`: it is visible, painted and, as a stroke, has a width.
pub(super) fn item_paints(i: &AppearanceItem) -> bool {
    match i {
        AppearanceItem::Fill(f) => f.visible && !f.paint.is_none(),
        AppearanceItem::Stroke(s) => s.visible && !s.paint.is_none() && s.width > 0.0,
    }
}

/// Whether [`Writer::shape`] writes `i` and it isn't fully transparent.
fn item_shows(i: &AppearanceItem) -> bool {
    item_paints(i) && i.opacity() > 0.0
}

/// Whether `n` is type that shows something below the lowest of its own fills and strokes: its frame or
/// path, or its characters and inline art.
fn type_shows_below_items(n: &Node) -> bool {
    let NodeKind::Text(t) = &n.kind else { return false };
    let (below, _) = n.appearance.split_contents();
    let contents = || t.runs.iter().any(|r| r.inline.is_some() || (!r.text.is_empty() && (!r.style.fill.is_none() || r.style.has_stroke())));
    node_appearances(n).skip(1).any(|ap| ap.items.iter().any(item_shows)) || (!below.iter().any(item_shows) && contents())
}

/// Whether `n` is type without characters and inline art whose frame or path paints nothing.
fn is_empty_type(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().all(|r| r.text.is_empty() && r.inline.is_none()))
        && !node_appearances(n).skip(1).any(|ap| ap.items.iter().any(item_shows))
}

/// Can a fill or stroke of `n`, or inline art of its type, blend with the art below it? Brush art
/// and inline art count as if they had a blend mode.
fn blends_inside(n: &Node) -> bool {
    let brushed = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some());
    matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()))
        || node_appearances(n).any(|ap| ap.items.iter().any(|i| item_paints(i) && (i.blend() != BlendMode::Normal || brushed(i))))
}

#[derive(Default)]
struct NestedStrokes {
    ordinary: bool,
    inline: bool,
    inline_lobes: bool,
    inline_uneven_width: bool,
    own_lobes: bool,
}

/// Find the symbol's own strokes and the nested strokes that can depend on placement. Visit each
/// symbol once per placement mode and stretch state.
fn nested_strokes<'d>(doc: &Document, find: &dyn Fn(&str) -> Option<&'d vectorcraft_doc::Symbol>, art: &Node) -> NestedStrokes {
    let mut found = NestedStrokes::default();
    let mut visited = HashSet::new();
    let mut pending = VecDeque::from([(art, None, false, 0)]);
    while let Some((art, is_inline, stretched, depth)) = pending.pop_front() {
        let mut enqueue = |name: &str, is_inline: bool, xf: Affine| {
            let stretched = stretched || !is_similarity(xf) || (is_inline && !is_similarity(doc.symbol_natural_xf(name)));
            if depth < MAX_SYMBOL_NEST
                && let Some(s) = find(name)
                && visited.insert((s.name.as_str(), is_inline, stretched))
            {
                pending.push_back((&*s.art, Some(is_inline), stretched, depth + 1));
            }
        };
        scan_nested_strokes(art, is_inline, stretched, &mut enqueue, &mut found);
        if found.ordinary && found.inline_lobes && found.inline_uneven_width {
            break;
        }
    }
    found
}

/// Scan this art's own nodes and collect the symbol references to visit next.
fn scan_nested_strokes(n: &Node, is_inline: Option<bool>, stretched: bool, enqueue: &mut impl FnMut(&str, bool, Affine), found: &mut NestedStrokes) {
    #[cfg(test)]
    NESTED_STROKE_VISITS.with(|count| count.set(count.get() + 1));

    let unknown = matches!(n.kind, NodeKind::PlacedDocument(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_));
    let strokes = || node_appearances(n).flat_map(|ap| ap.painted_strokes()).filter(|s| s.width > 0.0);
    if is_inline == Some(false) {
        found.ordinary = found.ordinary || unknown || strokes().next().is_some();
    } else {
        if is_inline == Some(true) {
            found.inline = found.inline || unknown || strokes().next().is_some();
            found.inline_uneven_width = found.inline_uneven_width || strokes().any(uneven_width);
        }
        let lobes = if is_inline == Some(true) { &mut found.inline_lobes } else { &mut found.own_lobes };
        let mut line = None;
        *lobes = *lobes
            || unknown
            || strokes().any(|s| {
                if s.dash.is_some()
                    || s.brush.is_some()
                    || s.effects.iter().any(|e| e.visible)
                    || n.appearance.effects.iter().any(|e| e.visible)
                    || matches!(&s.paint, Paint::Gradient(g) if g.contour().is_some())
                {
                    return true;
                }
                let NodeKind::Path { path, live: None, .. } = &n.kind else { return true };
                let line = line.get_or_insert_with(|| path.to_bezpath());
                if s.profile.is_some() {
                    // The normals along one straight segment per open subpath cannot cross.
                    let (subpaths, remainder) = line.elements().as_chunks::<2>();
                    return !subpaths.iter().all(|els| matches!(els, [PathEl::MoveTo(_), PathEl::LineTo(_)])) || !remainder.is_empty();
                }
                if stretched {
                    return line.segments().any(|seg| !matches!(seg, craft_geom::kurbo::PathSeg::Line(_)));
                }
                stroke::may_have_inner_lobe(line, s, stroke::aligned_width(s, stroke::is_closed(line)))
            });
    }
    match &n.kind {
        NodeKind::SymbolInstance { .. } if !n.extras().symbol_overrides.is_empty() => found.ordinary = true,
        NodeKind::SymbolInstance { symbol, xf } => enqueue(symbol, false, *xf),
        NodeKind::Text(t) => {
            for art in t.runs.iter().filter_map(|r| r.inline.as_ref()) {
                enqueue(&art.symbol, true, t.xf);
            }
        }
        _ => {}
    }
    if let Some(m) = &n.extras().mask {
        scan_nested_strokes(&m.art, is_inline, stretched, enqueue, found);
    }
    for c in n.children().into_iter().flatten() {
        scan_nested_strokes(c, is_inline, stretched, enqueue, found);
    }
}

impl Reuse {
    const NONE: Self = Self { moves: false, turns: false, reflects: false, scales: false };
    const RIGID: Self = Self { moves: true, turns: true, reflects: true, scales: false };
    const MOVES: Self = Self { moves: true, ..Self::NONE };

    /// What a def of symbol art `art` stands for, in `doc`. `find` finds the symbol of each
    /// instance in it by name.
    pub(crate) fn of<'d>(doc: &'d Document, find: &dyn Fn(&str) -> Option<&'d vectorcraft_doc::Symbol>, art: &'d Node) -> Self {
        let mut r = Self { scales: true, ..Self::RIGID };
        r.scan(doc, find, art, 0, false, &mut HashSet::new());
        r
    }

    /// Narrow down to what `n` (inside symbols nested `depth` deep) allows, including its type
    /// path's stroke weights, brush orientation and visible stack and row effects. `inline` is
    /// set inside the art of an inline graphic.
    fn scan<'d>(
        &mut self,
        doc: &'d Document,
        find: &dyn Fn(&str) -> Option<&'d vectorcraft_doc::Symbol>,
        n: &'d Node,
        depth: u32,
        inline: bool,
        seen: &mut HashSet<(&'d str, u32, bool)>,
    ) {
        if !self.moves {
            return;
        }
        let pattern = |p: &Paint| matches!(p, Paint::Pattern { .. });
        let text_patterns = matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| pattern(&r.style.fill) || pattern(&r.style.stroke)));
        let unlinked_mask = n.extras().mask.as_ref().is_some_and(|m| !m.linked);
        if depth > MAX_SYMBOL_NEST || text_patterns || unlinked_mask || vectorcraft_doc::pattern::uses_pattern(n, None) {
            *self = Self::NONE;
            return;
        }
        let effects = |fx: &[vectorcraft_doc::Effect]| fx.iter().any(|e| e.visible);
        if inline && brushed(n) {
            // Its strokes scale with the placement, but the brush follows the placed path.
            (self.turns, self.scales) = (false, false);
        }
        for ap in node_appearances(n).filter(|_| !inline) {
            if effects(&ap.effects) || ap.items.iter().any(|i| effects(i.effects())) {
                (self.turns, self.scales) = (false, false);
            }
            for i in &ap.items {
                if i.visible() && matches!(i.paint(), Paint::Gradient(g) if g.contour().is_some()) {
                    // A baked raster would scale the distance along with the geometry.
                    self.scales = false;
                }
                if let AppearanceItem::Stroke(s) = i
                    && s.visible
                    && !s.paint.is_none()
                    && s.width > 0.0
                {
                    // Stroke weights don't scale; brushes can orient their art to the page.
                    self.scales = false;
                    self.turns &= s.brush.is_none();
                    self.reflects &= !uneven_width(s);
                }
            }
        }
        match &n.kind {
            NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_)
            | NodeKind::Intertwine { .. }
                if !inline =>
            {
                (self.turns, self.scales) = (false, false);
            }
            NodeKind::Image(_) if !inline && n.is_distorted_image() => (self.turns, self.scales) = (false, false),
            NodeKind::Text(text) => {
                // Inline graphics scale with the placement, including their own strokes.
                for art in text.runs.iter().filter_map(|run| run.inline.as_ref()) {
                    self.scan_symbol(doc, find, &art.symbol, depth + 1, true, seen);
                }
            }
            NodeKind::SymbolInstance { symbol, .. } => {
                // A scale reaching an instance of a symbol with 9-slice guides changes how its
                // cells are sized.
                if doc.symbol_nine_slice(symbol).is_some() {
                    self.scales = false;
                }
                let overrides = &n.extras().symbol_overrides;
                if overrides.iter().flat_map(|part| [part.fill.as_ref(), part.stroke.as_ref()]).flatten().any(pattern) {
                    *self = Self::NONE;
                    return;
                }
                // An override can enable a stroke absent from the painted definition.
                // Its weight stays fixed under scaling, and its brush can stay page-aligned.
                if overrides.iter().any(|part| part.stroke.as_ref().is_some_and(|paint| !paint.is_none())) {
                    self.scales = false;
                    self.turns = false;
                }
                self.scan_symbol(doc, find, symbol, depth + 1, false, seen);
            }
            _ => {}
        }
        if let Some(m) = &n.extras().mask {
            self.scan(doc, find, &m.art, depth, inline, seen);
        }
        for c in n.children().into_iter().flatten() {
            self.scan(doc, find, c, depth, inline, seen);
        }
    }

    /// Restrictions only remove reuse options, so each definition contributes once per depth.
    /// A deeper visit still matters because its children can exceed the nesting limit.
    fn scan_symbol<'d>(
        &mut self,
        doc: &'d Document,
        find: &dyn Fn(&str) -> Option<&'d vectorcraft_doc::Symbol>,
        name: &'d str,
        depth: u32,
        inline: bool,
        seen: &mut HashSet<(&'d str, u32, bool)>,
    ) {
        if self.moves
            && seen.insert((name, depth, inline))
            && let Some(symbol) = find(name)
        {
            self.scan(doc, find, &symbol.art, depth, inline, seen);
        }
    }

    /// Can the def stand for an instance with transform `xf`?
    pub(crate) fn allows(self, xf: Affine) -> bool {
        if !self.reflects && xf.determinant() < 0.0 {
            return false;
        }
        const EPS: f64 = 1e-9;
        let [a, b, c, d, _, _] = xf.as_coeffs();
        if (a - 1.0).abs() < EPS && b.abs() < EPS && c.abs() < EPS && (d - 1.0).abs() < EPS {
            return self.moves;
        }
        if preserves_stroke_width(xf) { self.turns } else { self.scales }
    }
}

/// Whether the transform's linear part is a rotation or reflection, preserving distances.
pub(super) fn preserves_stroke_width(xf: Affine) -> bool {
    const EPS: f64 = 1e-9;
    let [a, b, c, d, _, _] = xf.as_coeffs();
    (a * a + b * b - 1.0).abs() < EPS && (c * c + d * d - 1.0).abs() < EPS && (a * c + b * d).abs() < EPS
}

/// Whether the transform's linear part is a quarter turn, a reflection along an axis or a
/// combination of them: distances along the page's axes stay the same.
pub(super) fn keeps_page_axes(xf: Affine) -> bool {
    const EPS: f64 = 1e-9;
    let [a, b, c, d, _, _] = xf.as_coeffs();
    preserves_stroke_width(xf) && ((b.abs() < EPS && c.abs() < EPS) || (a.abs() < EPS && d.abs() < EPS))
}

/// Whether the transform scales all directions equally, including under reflection.
pub(super) fn is_similarity(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    let (x, y) = (a.hypot(b), c.hypot(d));
    let tol = 1e-9 * x.max(y);
    x.is_finite() && y.is_finite() && x > 0.0 && y > 0.0 && (x - y).abs() <= tol && (a * c + b * d).abs() <= tol * x.max(y)
}

fn contour_art(n: &Node) -> bool {
    let contour = |p: &Paint| matches!(p, Paint::Gradient(g) if g.contour().is_some());
    let mut used = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
        used |= node_appearances(n).any(|ap| ap.items.iter().any(|i| i.visible() && contour(i.paint())))
            || matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| contour(&r.style.fill) || contour(&r.style.stroke)));
    });
    used
}

/// Whether `n` itself paints a stroke with a brush.
fn brushed(n: &Node) -> bool {
    node_appearances(n).any(|ap| ap.painted_strokes().any(|s| s.width > 0.0 && s.brush.is_some()))
}

/// Whether symbol art `art`, which the instances around it place by `xf`, must be placed before it
/// is written, as the canvas places all symbol art: a brush then follows the placed path at its
/// own size, a contour gradient's image keeps its falloff, and the effects and stroke weights in a
/// placed document have the size that its whole placement gives them.
fn placed_first(art: &Node, xf: Affine) -> bool {
    let follows_placement = || {
        let mut found = false;
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
            found = found || matches!(n.kind, NodeKind::PlacedDocument(_)) || brushed(n);
        });
        found
    };
    (!Reuse::RIGID.allows(xf) && contour_art(art)) || (!Reuse::MOVES.allows(xf) && follows_placement())
}

/// The editable path marker for the first element that `allowed` lets carry it.
fn editable_marker(slot: &mut bool, allowed: bool) -> String {
    if allowed && std::mem::take(slot) { format!(" {}=\"true\"", crate::source::PATH_KEY) } else { String::new() }
}

/// Art about to be written moved by `m.inverse()` (a symbol instance's): map what the canvas
/// leaves on the page by `m` first, so it stays there. That is every pattern paint's placement
/// and the art of the opacity masks that do not move with their objects, as `outer`, the scope
/// around `n`, says.
fn pin_to_page(n: &mut Node, m: Affine, outer: vectorcraft_doc::pattern::MaskScope) {
    let scope = outer.at(n);
    vectorcraft_doc::pattern::transform_pattern_paints(n, m);
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
        let moves = scope.moves(mask);
        let art = std::sync::Arc::make_mut(&mut mask.art);
        if !moves {
            art.transform(m, false);
        }
        pin_to_page(art, m, scope.mask_art());
    }
    for c in n.children_mut().into_iter().flatten() {
        pin_to_page(std::sync::Arc::make_mut(c), m, scope);
    }
}

/// What SVG Tiny 1.2 does without masks.
const TINY_MASKS: &str = "SVG Tiny 1.2 has no masks: opacity masks are left out and knockout groups written as plain groups";

/// What SVG loses of a link in art written whole inside another link ([`Writer::linked`]).
const NESTED_LINKS: &str = "links inside linked symbols, placed files and live art are left out: SVG links can't be nested";

/// What happens to a group when a mask is around some of its members and other objects, but not
/// around all of its members ([`Writer::masked_elements`]).
const SPLIT_GROUP: &str = "groups that a knockout mask covers in part together with other objects are written in parts: each part has the group's \
     data, classes and events, and an SVG id that is written gets a number after the first part";

/// What a knockout group too large to mask is written as.
const KNOCKOUT_SIZE: &str = "knockout groups with too many overlapping elements to mask are written as plain groups";

/// What the pieces of a mesh-warped image do that are written without masks because too many others
/// overlap them.
const KNOCKOUT_WARP_PIECES: &str = "pieces of warped images with too many overlapping neighbors to mask can show the pieces below them";

/// What a knockout clip group is written as when it is too large to mask with the fill of its
/// clipping path.
const KNOCKOUT_FILL: &str = "the fill of a clipping path shows through a knockout group with too many overlapping elements to mask";

/// The most knockout shapes the masks of one knockout group's elements use between them: each
/// mask uses the shapes of the elements above its own element that overlap it.
const MAX_KNOCKOUT_MASK_SHAPES: usize = 1 << 16;

/// The most elements of one knockout group drawn through masks: finding the elements that
/// overlap compares every pair.
const MAX_MASKED_ELEMENTS: usize = 2048;

/// The most masks around the lower elements of knockout groups that may nest in each other, over
/// all the groups around an object in one picture ([`Writer::knockout_plan`]): readers limit how
/// deep elements nest.
const MAX_KNOCKOUT_LEVELS: usize = 8;

/// The most groups of shapes drawn through filters in one knockout mask: each filter covers the
/// whole mask region.
const MAX_KNOCKOUT_FILTERS: usize = 8;

/// What a knockout group that needs more than [`MAX_KNOCKOUT_LEVELS`] is written as.
const KNOCKOUT_LEVELS: &str =
    "knockout groups whose elements have many different opacities hide too much of the art under their partly transparent elements";

/// What SVG loses of a knockout group with blend modes that it isolates.
const KNOCKOUT_BLENDS: &str = "blend modes inside some knockout groups do not blend with the art below the group";

/// What SVG loses of an object with an opacity mask and more than one paint or member, some of which
/// blend: SVG isolates it.
const MASK_BLENDS: &str = "blend modes inside some objects with an opacity mask do not blend with the art below the object";

/// What SVG loses of an object that it isolates for its opacity, blend mode, clipping path or effects,
/// when its blend modes can't go on the object itself ([`Writer::with_sole_blend`]).
const GROUP_BLENDS: &str = "blend modes inside some translucent, clipped or filtered objects do not blend with the art below the object";

/// What SVG loses of a fill or stroke that blends and has a shadow or glow of its own: the canvas draws
/// that in a mode of its own, and SVG isolates the two together.
const EFFECT_BLENDS: &str = "blend modes of some fills and strokes with effects of their own do not blend with the art below them";

/// The blend modes in an object that reach the art below it ([`Writer::blends_in`]).
#[derive(Clone, Copy, PartialEq)]
pub(super) struct BlendsInside {
    /// Whether there are any ([`Node::blends_through_in`]).
    any: bool,
    /// Whether the file has any, those on paths that paint nothing too: import looks for blend modes
    /// in the file, painted or not. `any` is never set without it.
    written: bool,
    /// The one that all the paint in the object blends with: drawing the object with it, and
    /// without it inside, looks the same.
    sole: Option<BlendMode>,
    /// Whether one of them is in a knockout group in the object.
    knockout: bool,
    /// Whether one of them is in an object with an opacity mask in the object.
    masked: bool,
}

/// No blend modes.
const NO_BLENDS: BlendsInside = BlendsInside { any: false, written: false, sole: None, knockout: false, masked: false };

/// What a [`ShownArt`] is the art of.
#[derive(PartialEq, Eq, Hash)]
enum ArtOf {
    /// The symbol of that name.
    Symbol,
    /// The file placed under that name as its key ([`vectorcraft_doc::PlacedDocument::key`]).
    File,
    /// The brush of that name, of the file placed under the key when there is one
    /// ([`StrokeLayer::brush_placement`]), and the numbers of the tiles being checked.
    Brush(Option<Arc<str>>, Vec<usize>),
}

/// The art of a symbol as an instance shows it, as far as its blend modes go, or that of a placed file or
/// a brush. An instance's stain, its stroke scale and the color of a sampled paint change none, so they
/// are left out.
#[derive(PartialEq, Eq, Hash)]
pub(super) struct ShownArt {
    of: ArtOf,
    name: String,
    overrides: Vec<BlendOverride>,
    /// Whether the sampled paint of the instance paints, if it has one. That paint replaces those in the
    /// art and the sampled paints of the instances in it: with None, the art paints nothing.
    sampled_paints: Option<bool>,
}

impl ShownArt {
    /// The art of the symbol named `name` as `inst` shows it, or as an inline graphic does.
    fn new(name: &str, inst: Option<&Node>) -> Self {
        let extras = inst.map(Node::extras);
        ShownArt {
            of: ArtOf::Symbol,
            name: name.to_string(),
            overrides: extras.iter().flat_map(|e| &e.symbol_overrides).map(BlendOverride::of).collect(),
            sampled_paints: extras.and_then(|e| e.repeater_color.as_deref()).map(|p| !p.is_none()),
        }
    }

    /// The art of a placed file or a brush, `of`, with that name.
    fn of(of: ArtOf, name: &str) -> Self {
        ShownArt { of, name: name.to_string(), overrides: vec![], sampled_paints: None }
    }
}

/// What a [`SymbolOverride`] can do to the blend modes of the object at `path`: paint its fill or stroke
/// or take that paint away, whichever paint it is, and set its blend mode.
#[derive(PartialEq, Eq, Hash)]
struct BlendOverride {
    path: Vec<u32>,
    paints_fill: Option<bool>,
    paints_stroke: Option<bool>,
    blend: Option<BlendMode>,
}

impl BlendOverride {
    fn of(o: &SymbolOverride) -> Self {
        let paints = |p: &Option<Paint>| p.as_ref().map(|p| !p.is_none());
        BlendOverride { path: o.path.clone(), paints_fill: paints(&o.fill), paints_stroke: paints(&o.stroke), blend: o.blend }
    }
}

/// A search for the blend modes in the art of symbols that show each other
/// ([`Writer::search_symbol_art`]). An art that shows others is looked at once to find those, and again
/// when they are done. In symbols that hold each other, one is done before another that it shows, and is
/// looked at again when more is found in that one. What is found only grows, so the search ends.
#[derive(Default)]
pub(super) struct BlendSearch {
    /// The place in `arts` of each symbol art reached so far.
    indices: HashMap<ShownArt, usize>,
    arts: Vec<SearchedArt>,
    /// The art to look at, by index: the last one is next.
    stack: Vec<usize>,
    /// The art that was done before more was found in art that it shows, by index. It is looked at again
    /// in this order once `stack` is empty.
    again: VecDeque<usize>,
    /// The art that the one being looked at shows, by index.
    shows: BTreeSet<usize>,
    /// What [`Writer::blends_of`] found in the containers of the art being looked at that show art which
    /// is not final, by address, with the container.
    inside: HashMap<usize, (Arc<Node>, BlendsInside)>,
    /// How many times something found so far, to which more can still be added, has been used.
    reads: usize,
}

struct SearchedArt {
    art: Arc<Node>,
    /// What has been found in it so far. It has no [`BlendsInside::sole`].
    found: BlendsInside,
    /// The art that shows it, by index.
    shown_in: BTreeSet<usize>,
    step: SearchStep,
    /// Whether it is done and so is all the art it shows, so that no more can be found in it. Symbols
    /// that hold each other are never final.
    is_final: bool,
}

/// How far a search is with an art.
#[derive(Clone, Copy, PartialEq)]
enum SearchStep {
    /// It has not been looked at.
    New,
    /// It is being looked at, or has to be looked at again.
    Open,
    Done,
}

impl BlendSearch {
    /// Adds `art`, which is `shown` and has not been reached. Returns its index.
    fn add(&mut self, shown: ShownArt, art: Arc<Node>) -> usize {
        let index = self.arts.len();
        self.indices.insert(shown, index);
        self.arts.push(SearchedArt { art, found: NO_BLENDS, shown_in: BTreeSet::new(), step: SearchStep::New, is_final: false });
        index
    }

    /// What has been found so far in symbol art that the art being looked at shows. `art` makes it when
    /// the search reaches it first.
    fn read(&mut self, shown: ShownArt, art: impl FnOnce() -> Arc<Node>) -> BlendsInside {
        let index = self.indices.get(&shown).copied().unwrap_or_else(|| self.add(shown, art()));
        self.shows.insert(index);
        let art = &self.arts[index];
        self.reads += usize::from(!art.is_final);
        art.found
    }

    /// What was found in the container with address `key` of the art being looked at, when it is in
    /// `inside`.
    fn read_inside(&mut self, key: usize) -> Option<BlendsInside> {
        let (_, found) = self.inside.get(&key)?;
        self.reads += 1;
        Some(*found)
    }

    /// The next art to look at, with its index.
    fn take_next(&mut self) -> Option<(usize, Arc<Node>)> {
        // An art that several others show can be on the stack more than once.
        while let Some(index) = self.stack.pop().or_else(|| self.again.pop_front()) {
            let next = &mut self.arts[index];
            if next.step != SearchStep::Done {
                next.step = SearchStep::Open;
                return Some((index, next.art.clone()));
            }
        }
        None
    }

    /// Takes in what was `found` in the art at `index`. When it shows art that has not been looked at,
    /// that comes first and this one is looked at again after it. When more was found than before, the art
    /// that shows it and is done is looked at again.
    fn note(&mut self, index: usize, found: BlendsInside) {
        self.inside.clear();
        let (mut first, mut is_final) = (vec![], true);
        for shown in std::mem::take(&mut self.shows) {
            let art = &mut self.arts[shown];
            art.shown_in.insert(index);
            is_final &= art.is_final;
            if art.step == SearchStep::New {
                first.push(shown);
            }
        }
        if !first.is_empty() {
            self.stack.push(index);
            self.stack.append(&mut first);
            return;
        }
        let found = BlendsInside { sole: None, ..found };
        let art = &mut self.arts[index];
        (art.step, art.is_final) = (SearchStep::Done, is_final);
        if art.found == found {
            return;
        }
        art.found = found;
        for holder in art.shown_in.clone() {
            let art = &mut self.arts[holder];
            if art.step == SearchStep::Done {
                art.step = SearchStep::Open;
                self.again.push_back(holder);
            }
        }
    }
}

/// Whether `n` shows symbol art by name: it is an instance, or type with an inline graphic.
fn shows_symbols(n: &Node) -> bool {
    match &n.kind {
        NodeKind::SymbolInstance { .. } => true,
        NodeKind::Text(t) => t.runs.iter().any(|r| r.inline.is_some()),
        _ => false,
    }
}

/// Whether `n` shows art that [`Writer::search_symbol_art`] searches: that of a symbol, a placed file or
/// a brush.
fn shows_searched_art(n: &Node) -> bool {
    shows_symbols(n) || matches!(n.kind, NodeKind::PlacedDocument(_)) || node_appearances(n).flat_map(open_brushed_strokes).next().is_some()
}

/// Whether `n`, which isn't a group, can hold blend modes that SVG isolates with it: a path that isn't
/// a guide, a compound path, type or a symbol instance.
fn is_leaf_that_blends(n: &Node) -> bool {
    match n.kind {
        NodeKind::Path { guide, .. } => !guide,
        NodeKind::Compound { .. } | NodeKind::Text(_) | NodeKind::SymbolInstance { .. } => true,
        _ => false,
    }
}

/// The strokes of `look` that draw brush art straight onto the art below ([`open_brushed_stroke`]).
fn open_brushed_strokes(look: &vectorcraft_doc::Appearance) -> impl Iterator<Item = &StrokeLayer> {
    look.items.iter().filter_map(open_brushed_stroke)
}

/// `i` when it is a stroke that draws brush art straight onto the art below. One that is translucent or
/// has a blend mode draws its brush art in an isolated group.
fn open_brushed_stroke(i: &AppearanceItem) -> Option<&StrokeLayer> {
    match i {
        AppearanceItem::Stroke(s) if item_paints(i) && s.brush.is_some() && s.opacity >= 1.0 && s.blend == BlendMode::Normal => Some(s),
        _ => None,
    }
}

/// An object to write in a group that SVG isolates, such as a `<g mask>` ([`Writer::lifted`]).
struct Lifted {
    node: Node,
    /// The blend mode the group takes over from the object.
    blend: BlendMode,
    /// Whether a blend mode left inside `node` reaches the art below it on the canvas.
    lost: bool,
    /// Whether the group gets the [`MIXES`] attribute: the file has a blend mode inside `node`, and
    /// `node` isn't set to isolate it.
    mixes: bool,
    /// Whether `blend` was that of a stroke with a brush ([`take_sole_blend`]).
    brushed: bool,
}

/// Whether `n` is written as a knockout group, inside a knockout group when `enclosing`: it is one,
/// or it is a blend whose steps are. The art of any other live object is not
/// ([`Node::members_knock_out`]).
fn written_as_knockout(n: &Node, enclosing: bool) -> bool {
    n.members_knock_out(enclosing)
}

/// Whether SVG isolates `n` for its opacity, blend mode, clipping path or raster effects.
fn svg_isolates(n: &Node) -> bool {
    let clips = matches!(n.kind, NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. });
    clips || n.opacity < 1.0 || n.blend != BlendMode::Normal || has_raster(&n.appearance.effects)
}

/// Whether clipping group or layer `n` has a clipping path with a visible fill. It paints first in the
/// clipped group, where import would take it for one more element of a knockout group.
fn fills_its_clip(n: &Node) -> bool {
    n.clips() && n.clipping_path().and_then(|clip| clip.clip_paint().fill).is_some_and(|fill| fill.visible)
}

/// Whether `n` paints nothing in the file whatever is around it: it is hidden, a guide or a template
/// layer, or a path or compound path without a visible effect whose fills and strokes paint nothing,
/// such as a stroke of zero width.
pub(super) fn paints_nothing(n: &Node) -> bool {
    !n.visible
        || n.is_guide()
        || match n.kind {
            NodeKind::Layer { template, .. } => template,
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                !n.appearance.items.iter().any(item_paints) && !n.appearance.effects.iter().any(|e| e.visible)
            }
            _ => false,
        }
}

/// Is `n` a path without points, or a compound path without a visible member that has some?
pub(super) fn shapeless(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { path, .. } => path.is_empty(),
        NodeKind::Compound { children, .. } => visible_compound_paths(children).next().is_none(),
        _ => false,
    }
}

/// The runs of a type object that are written, by index ([`Writer::drawn_runs`]).
#[derive(Clone)]
pub(super) struct DrawnRuns {
    /// Those whose inline graphics are written, if they have one.
    pub(super) inlines: Vec<usize>,
    /// Those with characters or ruby that are written.
    pub(super) characters: HashSet<usize>,
}

/// The members of `n` as the file draws them, in that order: in place of the clipping path of a clip group
/// or clipping layer, the parts that it paints ([`Node::clip_paint`]), if any. Those parts alone when its
/// outline encloses no area, which hides what it clips.
pub(super) fn drawn_members(n: &Node) -> Vec<Arc<Node>> {
    let clip = n.clipping_path_index();
    let outline = std::cell::OnceCell::new();
    let region =
        |clip: &Arc<Node>| outline.get_or_init(|| vectorcraft_effects::stroke::without_lobe_fallback(|| vectorcraft_effects::clip_outline(clip)));
    let shows = |clip: &Arc<Node>| region(clip).as_ref().is_some_and(|(path, rule)| vectorcraft_effects::preview::encloses_area(path, *rule));
    let hides = n.children().is_some_and(|members| members.len() > 1) && n.clipping_path().is_some_and(|clip| !shows(clip));
    let (mut below, mut members, mut above) = (vec![], vec![], None);
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        if Some(i) == clip {
            let paint = c.clip_paint();
            below.extend([paint.background, paint.fill].into_iter().flatten().map(Arc::new));
            above = c.strokes_over_clip(paint.stroke, || region(c).is_some()).map(Arc::new);
        } else if !hides {
            members.push(c.clone());
        }
    }
    below.into_iter().chain(members).chain(above).collect()
}

/// Whether each clipping path looked at has a region to clip to ([`vectorcraft_effects::clip_outline`]),
/// by address. The clipping path is kept with the result to preserve its address.
#[derive(Default)]
pub(super) struct ClipRegions(std::cell::RefCell<HashMap<usize, (Arc<Node>, bool)>>);

impl ClipRegions {
    /// Keep that `clip` has a region, or that it has none.
    pub(super) fn note(&self, clip: &Arc<Node>, has_region: bool) {
        self.0.borrow_mut().insert(Arc::as_ptr(clip) as usize, (clip.clone(), has_region));
    }

    /// Whether `clip` has a region.
    fn has(&self, clip: &Arc<Node>) -> bool {
        if let Some((_, known)) = self.0.borrow().get(&(Arc::as_ptr(clip) as usize)) {
            return *known;
        }
        let has_region = vectorcraft_effects::stroke::without_lobe_fallback(|| vectorcraft_effects::clip_outline(clip)).is_some();
        self.note(clip, has_region);
        has_region
    }

    /// What `clip` writes of its own paint ([`Node::clip_paint_kept`], with hidden art when `hidden`), with
    /// the strokes that a group of a clipping path's pieces writes over the clipped art
    /// ([`Node::strokes_over_clip`]).
    fn paint_of(&self, clip: &Arc<Node>, hidden: bool) -> ClipPaint {
        let mut paint = clip.clip_paint_kept(hidden);
        paint.stroke = clip.strokes_over_clip(paint.stroke.take(), || self.has(clip));
        paint
    }

    /// Whether `clip` writes any paint of its own ([`Self::paint_of`]).
    pub(super) fn paints(&self, clip: &Arc<Node>, hidden: bool) -> bool {
        let paint = self.paint_of(clip, hidden);
        paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some()
    }
}

/// The one member that group or layer `n` paints, when it paints nothing else.
fn sole_member(n: &Node, regions: &ClipRegions) -> Option<usize> {
    let (children, clip) = match &n.kind {
        NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, template: false, .. } => (children, *clip),
        _ => return None,
    };
    if n.appearance.items.iter().any(item_paints) || n.appearance.effects.iter().any(|e| e.visible) {
        return None;
    }
    let clip_at = n.clipping_path_index();
    let mut shown = children.iter().enumerate().filter(|(i, c)| Some(*i) != clip_at && !paints_nothing(c));
    let (sole, _) = shown.next()?;
    if shown.next().is_some() {
        return None;
    }
    if clip && regions.paints(n.clipping_path()?, false) {
        return None;
    }
    Some(sole)
}

/// Whether group or layer `n` paints one member ([`sole_member`]) that has nothing below it: `n` has
/// nothing below it (`isolated`), or is itself set to isolate blending.
fn member_over_nothing(n: &Node, isolated: bool, regions: &ClipRegions) -> bool {
    (isolated || n.isolate) && sole_member(n, regions).is_some()
}

/// Takes the blend mode [`BlendsInside::sole`] out of `n`. Returns whether a stroke with a brush had it:
/// its brush art is isolated in that stroke's own group, and does not blend with the art below `n`.
fn take_sole_blend(n: &mut Node, regions: &ClipRegions) -> bool {
    if let Some(i) = sole_member(n, regions) {
        let Some(c) = n.children_mut().and_then(|children| children.get_mut(i)) else { return false };
        let c = Arc::make_mut(c);
        if c.blend == BlendMode::Normal {
            return take_sole_blend(c, regions);
        }
        c.blend = BlendMode::Normal;
        return false;
    }
    let mut brushed = false;
    for i in n.appearance.items.iter_mut().filter(|i| item_shows(i)) {
        match i {
            AppearanceItem::Fill(f) => f.blend = BlendMode::Normal,
            AppearanceItem::Stroke(s) => {
                s.blend = BlendMode::Normal;
                brushed |= s.brush.is_some();
            }
        }
    }
    brushed
}

/// `n` without the brush of the stroke that [`take_sole_blend`] took the blend mode of.
fn without_sole_brush(n: &Node, regions: &ClipRegions) -> Node {
    let mut n = n.clone();
    if let Some(i) = sole_member(&n, regions) {
        if let Some(c) = n.children_mut().and_then(|children| children.get_mut(i)) {
            *c = Arc::new(without_sole_brush(c, regions));
        }
        return n;
    }
    for i in n.appearance.items.iter_mut() {
        if let AppearanceItem::Stroke(s) = i {
            s.brush = None;
        }
    }
    n
}

/// The steps of the table that maps a knockout shape's alpha to what its mask hides
/// ([`Writer::knockout_filter`]), a divisor of the 255 steps of 8-bit alpha.
const KNOCKOUT_TABLE_STEPS: u32 = 51;

/// A mask over elements of a knockout group: the elements above them whose knockout shapes it
/// holds, by index, in groups by the opacity those are taken to be drawn at ([`knockout_opacity`]).
struct KnockoutMask {
    groups: Vec<(f32, Vec<usize>)>,
}

/// How the elements of a knockout group are masked ([`Writer::knockout_plan`]).
struct KnockoutPlan {
    /// The mask of each element alone.
    own: Vec<Option<KnockoutMask>>,
    /// The masks around the first elements together, with how many: each covers fewer than the
    /// one before and nests in it.
    below: Vec<(usize, KnockoutMask)>,
}

/// How a knockout group whose elements blend with the art below it is written
/// ([`Writer::blending_knockout`]).
struct BlendingKnockout {
    plan: KnockoutPlan,
    /// How each element that blends is written when SVG isolates it: in its own mask's group, or with
    /// the blend mode on the element itself when it is in none.
    lifted: Vec<Option<Lifted>>,
}

/// The fill of a clipping path that is written as the lowest element of the knockout group in the
/// clip ([`Writer::knocks_out_fill`]).
struct ClipFill<'a> {
    node: &'a Node,
    /// The opacity masks that it shares with the other parts of the clipping path.
    shared: &'a mut SharedMasks,
}

pub(super) const UNDECODED: &str = "an image couldn't be decoded and is missing from the picture";

/// The least region of a mask or filter over art whose painted box can't be told.
const BIG: Rect = Rect::new(-100_000.0, -100_000.0, 100_000.0, 100_000.0);

/// How deep [`Writer::paint_reach`] looks into members and symbol art.
const MAX_REACH_DEPTH: u32 = 64;

/// How far an object paints past its visual box ([`Writer::paint_reach`]).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct PaintReach {
    /// Raster effects and brush art together.
    all: f64,
    /// Without the room for brush art. A symbol instance leaves its own room for the brushes in its
    /// art, which it can paint, stretch and scale.
    effects: f64,
}

impl PaintReach {
    fn max(self, other: Self) -> Self {
        Self { all: self.all.max(other.all), effects: self.effects.max(other.effects) }
    }

    fn plus(self, other: Self) -> Self {
        Self { all: self.all + other.all, effects: self.effects + other.effects }
    }

    fn times(self, k: f64) -> Self {
        Self { all: self.all * k, effects: self.effects * k }
    }
}

/// Attributes of every `<mask>`: user-space units, and luminance taken from the sRGB values (as the
/// canvas and PDF take it) rather than from linearised ones.
pub(super) const MASK: &str = "maskUnits=\"userSpaceOnUse\" color-interpolation=\"sRGB\"";

/// Attribute of an exported mask listing the options of an opacity mask that differ from the
/// defaults (clipping, not inverted): `noclip`, `invert`. `isolated` says that the art is in a group
/// that keeps it from blending with the rectangle that stands for those options. `knockout` marks a
/// mask that hides one or more elements of a knockout group below the elements above them. Import
/// leaves it out of a group marked with [`super::KNOCKOUT`], unless another app changed the file
/// ([`super::knockouts_intact`]).
pub(crate) const MASK_FLAGS: &str = "data-vectorcraft-mask";

/// Attribute of an exported group in which art blends with the art below the group, as on the
/// canvas, though SVG isolates it. Import then opens the group as it was; browsers don't read it.
pub(crate) const MIXES: &str = "data-vc-blend-through";
const MIXES_ATTR: &str = " data-vc-blend-through=\"true\"";

/// Attribute of an exported open path that Don't Fill Open Paths leaves unpainted
/// ([`keeps_outline`](vectorcraft_doc::Appearance::keeps_outline)). Import opens it as that path; it
/// leaves out the other paths that paint nothing.
pub(crate) const UNPAINTED: &str = "data-vc-unpainted";
const UNPAINTED_ATTR: &str = " data-vc-unpainted=\"true\"";

/// The [`UNPAINTED`] attribute of the element of `n`. `empty`: the element has no fill and no stroke.
fn unpainted_mark(n: &Node, empty: bool) -> &'static str {
    if empty && n.appearance.keeps_outline() { UNPAINTED_ATTR } else { "" }
}

/// The [`MIXES`] attribute of the filter groups around fill or stroke `item`: the canvas blends it with
/// the art below the object.
fn item_mixes(item: &AppearanceItem) -> &'static str {
    if item.blend() != BlendMode::Normal { MIXES_ATTR } else { "" }
}

/// The masks one object with an opacity mask, or one knockout group, was written with.
struct WrittenMasks {
    of: Masked,
    /// The mask ids: the object's one, or one per element of the group (`None` for an element
    /// that needs none) and then those around the group's lower elements
    /// ([`KnockoutPlan::below`]).
    ids: Vec<Option<String>>,
    /// The symbol art that defining them placed ([`Writer::symbol_nodes`]), charged again for
    /// each use, so that the art after them is written as it was the first time.
    nodes: u64,
    /// How deep the symbols and inline graphics in the masks nest, noted again for each use, so that a
    /// definition that uses masks without art nested too deep counts as one without it.
    art: ArtNesting,
    /// How many patterns are in one another in the masks ([`Writer::pattern_reach`]), noted again for each use.
    patterns: u32,
}

/// What [`WrittenMasks`] were written for, enough to tell the same object written again.
#[derive(PartialEq)]
enum Masked {
    Opacity { art: vectorcraft_doc::NodeId, clip: bool, invert: bool, region: String },
    Knockout { elements: usize, region: String },
}

/// The masks written with the art of the picture being written, in order. An element of a
/// knockout group is written twice, as itself and as its knockout shape: the shape takes the masks
/// written with the element instead of defining them again, which would double the file with each
/// knockout group nested in another.
#[derive(Default)]
pub(super) struct MaskLog {
    written: Vec<std::sync::Arc<WrittenMasks>>,
    /// While a knockout shape is written: the masks its element was written with that the shape
    /// has not come to yet.
    again: VecDeque<std::sync::Arc<WrittenMasks>>,
    /// The copies of symbol art written in the picture ([`Writer::start_symbol_copy`]).
    copies: usize,
    /// While a knockout shape is written: the copies its element was written with that the shape
    /// has not come to yet. The shape holds those copies and no others.
    copies_again: Option<usize>,
    /// How many knockout shapes will repeat the art being written, one for each knockout group
    /// around it that has an element over it. While copies are repeated: how often each counts.
    shapes: usize,
}

impl MaskLog {
    /// The masks of `of`, from the element being written again, or as `define` writes them.
    fn masks(w: &mut Writer, of: Masked, define: impl FnOnce(&mut Writer) -> Vec<Option<String>>) -> std::sync::Arc<WrittenMasks> {
        let (at, nest) = (w.art_position(true), w.pattern_nest);
        let masks = if let Some(known) = w.masks.again.pop_front().filter(|k| k.of == of) {
            w.symbol_nodes = w.symbol_nodes.saturating_add(known.nodes);
            w.note_art_nesting(known.art, at);
            w.pattern_reach = w.pattern_reach.max(nest + known.patterns);
            known
        } else {
            // Out of step with the element: the rest of the shape defines its own masks.
            w.masks.again.clear();
            let before = w.symbol_nodes;
            let reach = std::mem::replace(&mut w.pattern_reach, nest);
            let around = w.start_art_nesting();
            let ids = define(w);
            let art = w.art_nesting_since(around, at);
            let patterns = w.pattern_reach - nest;
            w.pattern_reach = w.pattern_reach.max(reach);
            std::sync::Arc::new(WrittenMasks { of, ids, nodes: w.symbol_nodes.saturating_sub(before), art, patterns })
        };
        w.masks.written.push(masks.clone());
        masks
    }
}

/// The opacity masks that the painted parts of a clipping path share.
pub(super) type SharedMasks = HashMap<MaskId, SharedMask>;

/// One `<mask>` for every object that uses it.
pub(super) struct SharedMask {
    /// The region that covers all of those objects and the mask art, measured in user space `xf`.
    region: String,
    xf: Affine,
    /// [`Writer::anonymous`] and [`Writer::suppress_identity`] where the clip group is written: the
    /// mask art is written once, so its objects keep the ids they have there.
    anonymous: bool,
    suppress_identity: bool,
    /// The mask's id, once it is defined.
    id: Option<String>,
}

struct ShapePaint {
    rule: FillRule,
    bounds: Option<Rect>,
    stroke_scale: Option<OutlineScale>,
}

/// How glyph outlines are shown, for outlining their strokes.
#[derive(Clone, Copy)]
pub(super) struct OutlineScale {
    /// The size they are shown at, relative to text space.
    pub(super) scale: f64,
    /// Whether every direction is scaled alike, so that a plain stroke keeps its look.
    pub(super) even: bool,
}

/// `stroke` along `path`, enlarged by `scale`, as the region it paints mapped back to the space of
/// `path`. Empty when it cannot be outlined.
fn enlarged_region(path: &BezPath, rule: FillRule, stroke: &StrokeLayer, scale: f64) -> BezPath {
    // Outline at the displayed scale so the geometry tolerance stays in document units.
    let outline = stroke::EnlargedStroke::new(path, stroke, scale).region(rule).unwrap_or_default();
    Affine::scale(scale.recip()) * outline.to_bezpath()
}

/// The region that `stroke`, whose gradient has contours, paints along `path`, outlined at the size
/// glyphs are shown at (`shown`) when that is larger.
fn contour_stroke_region(
    path: &BezPath,
    rule: FillRule,
    stroke: &StrokeLayer,
    shown: Option<OutlineScale>,
) -> Result<BezPath, craft_pathops::PathOpsError> {
    if let Some(shown) = shown.filter(|shown| shown.scale > 1.0) {
        let region = enlarged_region(path, rule, stroke, shown.scale);
        if !region.elements().is_empty() {
            return Ok(region);
        }
    }
    stroke::contour_region(&PathData::from_bezpath(path), rule, stroke, 0.0).map(|region| region.to_bezpath())
}

/// The outline of a glyph stroke shown at `shown`. `None` for a stroke to plan as any other: a plain
/// stroke scaled evenly, or one that cannot be outlined.
fn glyph_stroke_plan(path: &PathData, rule: FillRule, stroke: &StrokeLayer, shown: OutlineScale) -> Option<StrokePlan> {
    if !(stroke.width > 0.0 && stroke.width.is_finite()) || path.is_empty() {
        return Some(StrokePlan::Written { stroke: Written { shape: WrittenShape::Fill(Vec::new()), side: None }, placed: None });
    }
    if shown.even && pixel_gradient(&stroke.paint, false).is_none() && !stroke::writes_outline(&path.to_bezpath(), stroke) {
        return None;
    }
    let region = if shown.scale > 1.0 {
        enlarged_region(&path.to_bezpath(), rule, stroke, shown.scale)
    } else {
        stroke::outline_region(path, rule, stroke).to_bezpath()
    };
    if region.elements().is_empty() {
        return None;
    }
    Some(StrokePlan::Written { stroke: Written { shape: WrittenShape::Fill(vec![region]), side: None }, placed: None })
}

impl Writer<'_> {
    /// Paint a shape (`d`) with a node's appearance stack. `paths` is the same shape in document
    /// space, for strokes that aren't plain (it may be empty when all are). `basic` is the shape
    /// as an SVG basic shape element ([`Writer::basic_shape`]) to paint instead of `<path>`.
    pub(super) fn shape(&mut self, n: &Node, d: &str, basic: Option<(&str, String)>, paths: &[&PathData], rule: FillRule, bounds: Option<Rect>) {
        self.shape_with_path_data(n, |_| d, basic, paths, ShapePaint { rule, bounds, stroke_scale: None });
    }

    /// Write a run of glyph outlines. A native stroke under a stretch would become isotropic
    /// when reopened, so write the painted region of such strokes as a filled path.
    pub(super) fn glyph_shape(&mut self, n: &Node, path: &PathData, bounds: Rect, stroke_scale: Option<OutlineScale>) {
        let d = self.path_d(path, self.xf);
        self.shape_with_path_data(n, |_| d.as_str(), None, &[path], ShapePaint { rule: FillRule::NonZero, bounds: Some(bounds), stroke_scale });
    }

    /// Whether a group of appearance items can carry the object's editable path, and whether a
    /// native fill carries it.
    fn editable_geometry(&self, n: &Node, tag: &str, items: &[(&AppearanceItem, &AppearanceItem)], bounds: Option<Rect>) -> (bool, bool) {
        let editable = self.opts.editor_markers
            && !self.identity_hidden(n)
            && !self.type_frames
            && tag == "path"
            && n.appearance.effects.is_empty()
            && matches!(&n.kind, NodeKind::Path { live: None, guide: false, clipping: false, .. });
        let native_fill = editable
            && items.iter().any(|(item, _)| match item {
                AppearanceItem::Fill(fill) => pixel_gradient(&fill.paint, true).zip(bounds).is_none(),
                AppearanceItem::Stroke(_) => false,
            });
        (editable, native_fill)
    }

    /// Returns the fill, stroke, and paint order properties for a single SVG element. The lower of the two
    /// takes its room for pattern tiles first, as it does when a filter is chosen by them ([`Writer::draws`]).
    /// One that is written at 0% opacity takes the room that the other one leaves.
    fn simple_shape_props(&mut self, items: &[(&AppearanceItem, &AppearanceItem)], fills: usize, rule: FillRule, bounds: Option<Rect>) -> Props {
        let mut p = Props::new();
        let stroke = items.iter().find_map(|(i, _)| if let AppearanceItem::Stroke(s) = i { Some(s) } else { None });
        let stroke_props = |w: &mut Self| {
            let mut p = Props::new();
            if let Some(s) = stroke {
                w.stroke_props(s, s.width, bounds.map(|b| s.paint_bounds(b)), &mut p);
            }
            p
        };
        let stroke_first = matches!(items.first(), Some((AppearanceItem::Stroke(_), _))) && fills == 1;
        let clear = |fill: bool| items.iter().any(|(i, _)| i.is_fill() == fill && super::glow::written_opacity(i.opacity()) <= 0.0);
        let ahead = (!clear(false) && (stroke_first || clear(true))).then(|| stroke_props(self));
        match items.iter().find_map(|(i, _)| if let AppearanceItem::Fill(f) = i { Some(f) } else { None }) {
            Some(f) => self.fill_props(f, rule, bounds, &mut p),
            None => {
                p.push(("fill", "none".into()));
                if rule == FillRule::EvenOdd {
                    p.push(("fill-rule", "evenodd".into()));
                }
            }
        }
        p.extend(ahead.unwrap_or_else(|| stroke_props(self)));
        if stroke_first {
            p.push(("paint-order", "stroke".into()));
        }
        p
    }

    /// Returns the stroke layer for painting, the transform from local to paint space, and the paint box.
    fn written_stroke_paint<'s>(
        &mut self,
        s: &'s StrokeLayer,
        placed: Option<&BezPath>,
        bounds: Option<Rect>,
        plan_xf: Affine,
    ) -> (std::borrow::Cow<'s, StrokeLayer>, Affine, Option<Rect>) {
        // A stroke's paint box is the bounds grown by half its weight, as on the canvas.
        let local_bounds = bounds.map(|b| s.paint_bounds(b));
        let mut paint_from_local = Affine::IDENTITY;
        let mut paint_box = local_bounds;
        let mut paint_stroke = std::borrow::Cow::Borrowed(s);
        // Fit the gradient to the placed stroke and map it back with the outlines.
        if let (Some(line), Paint::Gradient(g)) = (placed, &s.paint)
            && s.path_gradient().is_none()
        {
            paint_from_local = plan_xf;
            paint_box = Some(paint_stroke.paint_bounds(craft_geom::kurbo::Shape::bounding_box(line)));
            let mut g = g.clone();
            if !vectorcraft_doc::node::keeps_gradient_fit(paint_from_local)
                && let Some(b) = local_bounds
            {
                g.pin(b);
            }
            g.transform(paint_from_local);
            paint_stroke.to_mut().paint = Paint::Gradient(g);
            self.xf *= paint_from_local.inverse();
        }
        (paint_stroke, paint_from_local, paint_box)
    }

    /// The clean outline of plain stroke `s` whose gradient is an image, in local space and already
    /// on its side of an aligned stroke's path. `None` when it can't be made: the line's own
    /// outline is then clipped to its side.
    fn image_stroke_region(
        s: &StrokeLayer,
        placed: Option<&BezPath>,
        plan_xf: Affine,
        bp: &mut Option<BezPath>,
        paths: &[&PathData],
        rule: FillRule,
    ) -> Option<BezPath> {
        let clean = |line: &BezPath| stroke::written_region(&PathData::from_bezpath(line), rule, s);
        match placed {
            Some(line) => clean(line).map(|region| plan_xf.inverse() * region.to_bezpath()),
            None => clean(bp.get_or_insert_with(|| doc_path(paths))).map(|region| region.to_bezpath()),
        }
    }

    /// Whether the outermost filter group of fill or stroke `item` takes its blend mode, as the art that
    /// Expand Appearance makes of it does ([`vectorcraft_effects::hoists_blend`]). It doesn't with a shadow
    /// or glow, which the canvas draws beside the paint in a mode of its own. In SVG Source the blend mode
    /// stays on the element of the fill or stroke.
    fn filter_takes_blend(&self, item: &AppearanceItem) -> bool {
        item.blend() != BlendMode::Normal
            && !self.opts.editor_markers
            && vectorcraft_effects::raster_effects(item.effects()).iter().all(|f| f.mode().is_none())
            && vectorcraft_effects::hoists_blend(item)
    }

    /// Opens the filter groups of the raster effects that fill or stroke `item` of `n` has of its own
    /// ([`Self::open_filters`]). Returns the groups to close ([`Self::close_effects`]), and the blend mode
    /// to write on the element inside them: that of `item`, unless the outermost group has it
    /// ([`Self::filter_takes_blend`]).
    fn open_item_filters(&mut self, n: &Node, item: &AppearanceItem) -> (Vec<EffectGroup>, Option<(&'static str, String)>) {
        let blend = (item.blend() != BlendMode::Normal).then(|| ("mix-blend-mode", blend_css(item.blend()).to_string()));
        if !self.filter_takes_blend(item) {
            let mixes = if self.filtered_brush_blends(n, item).written { MIXES_ATTR } else { item_mixes(item) };
            let (opened, _) = self.open_filters(n, Some(item), &mut None, mixes);
            return (opened, blend);
        }
        let mut outer: Option<Props> = Some(blend.into_iter().collect());
        let (opened, _) = self.open_filters(n, Some(item), &mut outer, "");
        (opened, outer.and_then(|props| props.into_iter().next()))
    }

    /// Basic SVG elements need full path data only when a mask, clip, or raster fill uses it.
    fn shape_with_path_data<'p>(
        &mut self,
        n: &Node,
        path_data: impl Fn(&Self) -> &'p str,
        basic: Option<(&str, String)>,
        paths: &[&PathData],
        paint: ShapePaint,
    ) {
        let ShapePaint { rule, bounds, stroke_scale } = paint;
        let (tag, geom) = basic.unwrap_or_else(|| ("path", format!(" d=\"{}\"", path_data(self))));
        let id = self.id_attr(n);
        let clear_contour =
            |i: &AppearanceItem| (i.opacity() <= 0.0 || i.opacity().is_nan()) && matches!(i.paint(), Paint::Gradient(g) if g.contour().is_some());
        let in_mask = self.canvas_space.in_mask;
        let reflected = if self.xf.determinant() < 0.0 { reflected_width_appearance(self.doc, &n.appearance, in_mask) } else { None };
        let appearance = reflected.as_ref().unwrap_or(&n.appearance);
        let items: Vec<(&AppearanceItem, &AppearanceItem)> = appearance
            .items
            .iter()
            .zip(&n.appearance.items)
            .filter(|(i, _)| !clear_contour(i) || has_raster(i.effects()))
            .filter(|(i, _)| match i {
                AppearanceItem::Fill(f) => f.visible && !f.paint.is_none(),
                AppearanceItem::Stroke(s) => s.visible && !s.paint.is_none() && s.width > 0.0,
            })
            .collect();
        let mut bp = None;
        let plans: Vec<Option<StrokePlan>> = items
            .iter()
            .map(|&(i, original)| match (i, original) {
                (AppearanceItem::Stroke(s), AppearanceItem::Stroke(original)) if !clear_contour(i) => match stroke_scale {
                    Some(scale) => paths
                        .first()
                        .map(|path| glyph_stroke_plan(path, rule, s, scale).unwrap_or_else(|| self.stroke_plan(s, original, &mut bp, paths, rule))),
                    None => Some(self.stroke_plan(s, original, &mut bp, paths, rule)),
                },
                _ => None,
            })
            .collect();
        let fills = items.iter().filter(|(i, _)| matches!(i, AppearanceItem::Fill(_))).count();
        let strokes = items.len() - fills;
        let simple = fills <= 1
            && strokes <= 1
            && !items.iter().any(|(i, _)| has_raster(i.effects()))
            && items.iter().all(|(i, _)| i.blend() == BlendMode::Normal)
            && !items.iter().any(|(i, _)| pixel_gradient(i.paint(), matches!(i, AppearanceItem::Fill(_))).is_some())
            && items.iter().zip(&plans).all(|((item, _), plan)| match plan {
                None => true,
                Some(StrokePlan::Written { stroke: Written { shape: WrittenShape::Stroke { .. }, side: None }, placed }) => {
                    placed.is_none() || !matches!(item.paint(), Paint::Gradient(_))
                }
                _ => false,
            });
        if simple {
            let mut p = self.simple_shape_props(&items, fills, rule, bounds);
            p.extend(css::transparency(n));
            let a = self.attrs(&p);
            let mark = unpainted_mark(n, items.is_empty());
            self.line(&format!("<{tag}{id}{geom}{mark}{a}/>"));
            return;
        }
        let a = self.attrs(&css::transparency(n));
        self.line(&format!("<g{id}{a}>"));
        self.depth += 1;
        // The group keeps the object's ID and classes. A native fill, or a native stroke when
        // there is no native fill, carries its single editable path.
        let (mut editable_geometry, native_fill) = self.editable_geometry(n, tag, &items, bounds);
        for ((local, original), plan) in items.into_iter().zip(plans) {
            let it = if matches!(&plan, Some(StrokePlan::Written { placed: Some(_), .. })) { original } else { local };
            // The item's own raster effects filter that item alone, with its opacity.
            let (filters, blend) = self.open_item_filters(n, it);
            if clear_contour(it) {
                self.close_effects(filters);
                continue;
            }
            let mut p = Props::new();
            match (it, plan) {
                (AppearanceItem::Fill(f), _) => {
                    if let Paint::Gradient(g) = &f.paint
                        && g.contour().is_some()
                    {
                        p.extend((f.opacity < 1.0).then(|| ("opacity", fmt_num(f.opacity as f64, 3))));
                        p.extend(blend);
                        let bp = bp.get_or_insert_with(|| doc_path(paths));
                        self.contour_image(g, bp, rule, &p, true);
                    } else if let (Some(g), Some(b)) = (pixel_gradient(&f.paint, true), bounds) {
                        p.extend((f.opacity < 1.0).then(|| ("opacity", fmt_num(f.opacity as f64, 3))));
                        p.extend(blend);
                        let d = path_data(self).to_string();
                        self.raster_paint(g, b, b, &[d], rule, &p, "", true);
                    } else {
                        self.fill_props(f, rule, bounds, &mut p);
                        p.extend(blend);
                        let a = self.attrs(&p);
                        let editable = editable_marker(&mut editable_geometry, true);
                        self.line(&format!("<{tag}{geom}{editable}{a}/>"));
                    }
                }
                (AppearanceItem::Stroke(s), Some(StrokePlan::Brush { art })) => {
                    // The brush art takes the stroke's opacity and blend mode as a group.
                    if s.opacity < 1.0 {
                        p.push(("opacity", fmt_num(s.opacity as f64, 3)));
                    }
                    p.extend(blend);
                    let a = self.attrs(&p);
                    self.line(&format!("<g{a}>"));
                    self.depth += 1;
                    for piece in &art {
                        self.node(piece);
                    }
                    self.depth -= 1;
                    self.line("</g>");
                }
                (AppearanceItem::Stroke(s @ StrokeLayer { paint: Paint::Gradient(g), .. }), Some(StrokePlan::Written { .. }))
                    if g.contour().is_some() =>
                {
                    if g.has_only_transparent_stops() && !self.filter_context.check_clear_bounds() {
                        self.close_effects(filters);
                        continue;
                    }
                    p.extend((s.opacity < 1.0).then(|| ("opacity", fmt_num(s.opacity as f64, 3))));
                    p.extend(blend);
                    let bp = bp.get_or_insert_with(|| doc_path(paths));
                    match contour_stroke_region(bp, rule, s, stroke_scale) {
                        Ok(region) => self.contour_image(g, &region, FillRule::NonZero, &p, false),
                        Err(_) if !g.has_only_transparent_stops() || self.filter_context.active => {
                            self.warn("a contour stroke outline could not be written and was left out");
                        }
                        Err(_) => {}
                    }
                }
                (AppearanceItem::Stroke(s), Some(StrokePlan::Written { stroke: w, placed })) => {
                    let xf = self.xf;
                    let plan_xf = self.stroke_plan_xf();
                    let image = matches!(w.shape, WrittenShape::Stroke { .. }) && pixel_gradient(&s.paint, false).is_some();
                    let region = image.then(|| Self::image_stroke_region(s, placed.as_ref(), plan_xf, &mut bp, paths, rule)).flatten();
                    let sided = w.side.filter(|_| region.is_none());
                    let side = sided.map_or_else(String::new, |side| {
                        let shape = &*bp.get_or_insert_with(|| doc_path(paths));
                        // Type's bounds leave out an underline under trailing spaces.
                        let shape_box = craft_geom::kurbo::Shape::bounding_box(shape);
                        let reach = w.reach(s, bounds.map_or(shape_box, |b| b.union(shape_box)));
                        let d = path_data(self);
                        self.side_attr(side, (shape, d), rule, reach)
                    });
                    let opacity = (s.opacity < 1.0).then(|| ("opacity", fmt_num(s.opacity as f64, 3)));
                    let (paint_stroke, paint_from_local, paint_box) = self.written_stroke_paint(s, placed.as_ref(), bounds, plan_xf);
                    let paint_reach = |outline: &BezPath| {
                        let b = craft_geom::kurbo::Shape::bounding_box(outline);
                        if placed.is_some() { paint_from_local.transform_rect_bbox(b) } else { b }
                    };
                    match (&w.shape, pixel_gradient(&paint_stroke.paint, false).zip(paint_box)) {
                        // Empty outlines paint no ink, including gradients clipped to them.
                        (WrittenShape::Fill(outlines), _) if outlines.is_empty() => {}
                        (WrittenShape::Stroke { width }, Some((g, b))) => {
                            // The stroke's outline clips the gradient's image.
                            let outline = if let Some(region) = region {
                                region
                            } else if let Some(line) = &placed {
                                plan_xf.inverse() * stroke::line_outline(line, s, *width, OUTLINE_TOLERANCE)
                            } else {
                                let bp = bp.get_or_insert_with(|| doc_path(paths));
                                stroke::line_outline(bp, s, *width, OUTLINE_TOLERANCE)
                            };
                            if !outline.elements().is_empty() {
                                let clip = self.path_d(&PathData::from_bezpath(&outline), xf);
                                p.extend(opacity);
                                p.extend(blend);
                                let reach = b.union(paint_reach(&outline));
                                self.raster_paint(g, b, reach, &[clip], FillRule::NonZero, &p, &side, false);
                            }
                        }
                        (WrittenShape::Fill(outlines), Some((g, b))) if s.path_gradient().is_none() => {
                            let clip: Vec<String> = outlines.iter().map(|o| self.path_d(&PathData::from_bezpath(o), xf)).collect();
                            p.extend(opacity);
                            p.extend(blend);
                            let reach = outlines.iter().filter(|o| !o.elements().is_empty()).fold(b, |r, o| r.union(paint_reach(o)));
                            self.raster_paint(g, b, reach, &clip, FillRule::NonZero, &p, &side, false);
                        }
                        (WrittenShape::Stroke { width }, _) => {
                            p.push(("fill", "none".into()));
                            self.stroke_props(&paint_stroke, *width, paint_box, &mut p);
                            p.extend(blend);
                            let a = self.attrs(&p);
                            let editable = editable_marker(&mut editable_geometry, !native_fill);
                            self.line(&format!("<{tag}{geom}{editable}{a}{side}/>"));
                        }
                        (WrittenShape::Fill(outlines), _) if s.path_gradient().is_some() => {
                            // A gradient along or across the stroke: slices clipped to its outlines.
                            self.note_paint_mask_mix(original.paint());
                            let drawn = shown_stroke(self.doc, &paint_stroke, in_mask);
                            let (slices, slice_xf) = if let Some(line) = &placed {
                                let outlines: Vec<_> = outlines.iter().map(|o| plan_xf * o).collect();
                                (stroke::written_slices(line, rule, &drawn, &outlines), xf * plan_xf.inverse())
                            } else {
                                (bp.as_ref().and_then(|bp| stroke::written_slices(bp, rule, &drawn, outlines)), xf)
                            };
                            if let Some(ws) = slices {
                                // Note original stops as well as colors derived for the slices.
                                self.note_paint(original.paint());
                                p.extend(opacity);
                                p.extend(blend);
                                self.xf = slice_xf;
                                self.sliced(&ws, &p, &side, original.paint());
                            }
                        }
                        (WrittenShape::Fill(outlines), _) => {
                            self.note_sources(&s.paint, &s.source_inks);
                            let (paint, opacity) = self.paint_at_opacity(&paint_stroke.paint, paint_box, s.opacity);
                            let ds: Vec<String> = outlines.iter().map(|o| self.path_d(&PathData::from_bezpath(o), xf)).collect();
                            let opacity = (opacity < 1.0).then(|| fmt_num(f64::from(opacity), 3));
                            if let [one] = &ds[..] {
                                p.push(("fill", paint));
                                p.extend(opacity.map(|o| ("fill-opacity", o)));
                                p.extend(blend);
                                let a = self.attrs(&p);
                                self.line(&format!("<path d=\"{one}\"{a}{side}/>"));
                            } else if !ds.is_empty() {
                                // The line and its arrowheads overlap: one group takes the opacity.
                                p.extend(opacity.map(|o| ("opacity", o)));
                                p.extend(blend);
                                let a = self.attrs(&p);
                                self.line(&format!("<g{a}{side}>"));
                                self.depth += 1;
                                let fill = self.attrs(&vec![("fill", paint)]);
                                for one in &ds {
                                    self.line(&format!("<path d=\"{one}\"{fill}/>"));
                                }
                                self.depth -= 1;
                                self.line("</g>");
                            }
                        }
                    }
                    self.xf = xf;
                }
                (AppearanceItem::Stroke(_), None) => {}
            }
            self.close_effects(filters);
        }
        self.depth -= 1;
        self.line("</g>");
    }

    /// A stroke whose gradient runs along or across it ([`stroke::written_slices`]): a group (with
    /// `props` and the `side` attribute) of its slices, clipped to its outlines. `own` is the
    /// stroke's paint.
    fn sliced(&mut self, ws: &stroke::WrittenSlices, props: &Props, side: &str, own: &Paint) {
        self.warn("gradients along or across strokes are written as slices of linear gradients");
        let cid = self.clip_path_id();
        let clip = self.path_d(&PathData::from_bezpath(&ws.clip), self.xf);
        self.def(1, &format!("<clipPath id=\"{cid}\">"));
        self.def(2, &format!("<path d=\"{clip}\"/>"));
        self.def(1, "</clipPath>");
        let a = self.attrs(props);
        self.line(&format!("<g{a}{side}>"));
        self.depth += 1;
        self.line(&format!("<g clip-path=\"url(#{cid})\">"));
        self.depth += 1;
        // Slices of a ramp in display colors ([`shown_ramp`]) mix them, as mask art does. The others mix
        // their colors in inks.
        let in_mask = self.canvas_space.in_mask;
        self.canvas_space.in_mask |= matches!(own, Paint::Gradient(g) if mixes_spot_inks(self.doc, &g.gradient, false));
        for (shape, paint) in &ws.slices {
            let fill = self.paint(paint, None);
            let fill = self.attrs(&vec![("fill", fill)]);
            let d = self.path_d(&PathData::from_bezpath(shape), self.xf);
            self.line(&format!("<path d=\"{d}\"{fill}/>"));
        }
        self.canvas_space.in_mask = in_mask;
        self.depth -= 1;
        self.line("</g>");
        self.depth -= 1;
        self.line("</g>");
    }

    /// An object with an opacity mask: `<g mask="url(#…)">` around the unmasked object. The mask
    /// art goes in `<defs>`; no-clip adds a white backdrop and invert a colour-inverting filter.
    /// `isolated`: `n` has nothing below it ([`Writer::wrapped`]), and `on_import`: it does once the file
    /// is imported ([`Writer::blends_on_import`]).
    fn masked(&mut self, n: &Node, m: &OpacityMask, isolated: bool, on_import: bool) {
        if self.tiny() {
            self.warn(TINY_MASKS);
            let mut bare = n.clone();
            bare.extras_mut().mask = None;
            return self.node_body(&bare);
        }
        // A `<g mask>` isolates what is in it from the art below: the blend mode of the object, or the
        // one that all its paint has, goes on it.
        let Lifted { node: mut bare, blend, lost, mixes, .. } = self.lifted(n);
        if lost && !isolated && !self.over_nothing() {
            self.warn_blends(MASK_BLENDS);
        }
        bare.extras_mut().mask = None;
        // The region covers what the object and the mask art paint: readers draw the mask into an
        // image of the region's size.
        let shared = self.shared_masks.get(&m.id()).filter(|s| s.xf == self.xf).map(|s| s.region.clone());
        let is_shared = shared.is_some();
        let region = shared.unwrap_or_else(|| self.region_attrs(&[&bare, &m.art]));
        let of = Masked::Opacity { art: m.art.id, clip: m.clip, invert: m.invert, region: region.clone() };
        let masks = MaskLog::masks(self, of, |w| vec![Some(if is_shared { w.shared_mask_def(m, &region) } else { w.mask_def(m, &region) })]);
        let mid = masks.ids.first().and_then(Option::as_deref).unwrap_or_default();
        let blend = self.lifted_attrs(blend, mixes);
        self.line(&format!("<g mask=\"url(#{mid})\"{blend}>"));
        self.depth += 1;
        self.spanning_rect(&bare, &region);
        // Import lets the blend modes in an object with a mask through to the art below it ([`MIXES`]).
        let has_art_below = on_import || !(isolated || self.over_nothing());
        (self.wrapped, self.blends_on_import) = (true, mixes && has_art_below);
        self.node_body(&bare);
        self.depth -= 1;
        self.line("</g>");
    }

    /// `n` for a group that SVG isolates: its blend mode goes on that group. When `n` has none, the
    /// one that all the paint in it has does ([`BlendsInside::sole`]): the group's mask scales how much
    /// of the blended color shows, wherever in the group the blend mode is
    /// (<https://www.w3.org/TR/compositing-1/#generalformula>).
    fn lifted(&self, n: &Node) -> Lifted {
        let mut node = n.clone();
        let mut blend = std::mem::replace(&mut node.blend, BlendMode::Normal);
        let mut brushed = false;
        if blend == BlendMode::Normal
            && !n.isolate
            && let Some(sole) = self.blends_in(n).sole
        {
            brushed = take_sole_blend(&mut node, &self.clip_regions);
            blend = sole;
        }
        let inside = if brushed { self.blends_in(&without_sole_brush(&node, &self.clip_regions)) } else { self.blends_in(&node) };
        let (lost, mixes) = (!n.isolate && inside.any, !n.isolate && inside.written);
        Lifted { node, blend, lost, mixes, brushed }
    }

    /// Object `n` with the blend mode that all the paint in it has ([`BlendsInside::sole`]) on `n`
    /// itself, when SVG isolates `n` and the canvas doesn't: that blend mode then reaches the art below
    /// in the file too. `None` for other objects, and for one with nothing below it (`isolated`). A
    /// clipping layer at full opacity keeps its blend modes inside: import takes a group with one for an
    /// object, not a layer. So do type, which paints its characters too, a knockout group, which has a
    /// mark of its own, and the objects in SVG Source.
    fn with_sole_blend(&self, n: &Node, isolated: bool) -> Option<Node> {
        let holds = match n.kind {
            NodeKind::Layer { .. } => n.opacity < 1.0,
            NodeKind::Group { .. } | NodeKind::Path { .. } | NodeKind::Compound { .. } => true,
            _ => false,
        };
        let isolates = holds && svg_isolates(n) && n.blend == BlendMode::Normal && !n.isolate && !isolated;
        if !isolates || self.tiny() || self.opts.editor_markers || self.over_nothing() || n.knocks_out(self.knockout) {
            return None;
        }
        self.blends_in(n).sole?;
        let Lifted { mut node, blend, brushed, .. } = self.lifted(n);
        node.blend = blend;
        // The brush art of a stroke that had the blend mode was isolated in that stroke's own group, and
        // `n` paints nothing else.
        node.isolate = brushed && self.blends_in(&node).any;
        Some(node)
    }

    /// The [`MIXES`] attribute and the blend mode of the group that isolates an object, with the
    /// `blend` and `mixes` of its [`Lifted`].
    fn lifted_attrs(&mut self, blend: BlendMode, mixes: bool) -> String {
        let mixes = if mixes { MIXES_ATTR } else { "" };
        let blend = (blend != BlendMode::Normal).then(|| ("mix-blend-mode", blend_css(blend).to_string()));
        format!("{mixes}{}", self.attrs(&blend.into_iter().collect::<Props>()))
    }

    /// The blend modes in `n` that reach the art below it. Each container in it is looked at once in
    /// an export ([`Self::blends_of`]).
    fn blends_in(&self, n: &Node) -> BlendsInside {
        #[cfg(test)]
        {
            BLEND_VISITS.with(|count| count.set(count.get() + 1));
            SYMBOL_BLEND_VISITS.with(|count| count.set(count.get() + usize::from(self.blend_search.borrow().is_some())));
        }
        let children = n.children().filter(|_| !matches!(n.kind, NodeKind::Compound { .. }));
        let Some(children) = children else {
            // Its own paint, that of a type path and the art it shows by name.
            // A fully transparent one is in the file and has nothing to blend.
            let blends = |draws: fn(&AppearanceItem) -> bool| {
                node_appearances(n).any(|ap| ap.items.iter().any(|i| draws(i) && i.blend() != BlendMode::Normal))
            };
            let (own, own_written) = (blends(item_shows), blends(item_paints));
            let shown = self.blends_shown(n);
            let sole = if own && !shown.written { self.sole_blend(n) } else { None };
            return BlendsInside { any: own || shown.any, written: own_written || shown.written, sole, ..shown };
        };
        let live = !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        let changed = self.changed_paths.get() || live || !n.appearance.effects.is_empty() || n.extras().shaper.is_some();
        let previous = self.changed_paths.replace(changed);
        let found = self.blends_in_members(n, children, live);
        self.changed_paths.set(previous);
        found
    }

    /// The blend modes in the members of a container, with the brush tile rule for those members.
    fn blends_in_members(&self, n: &Node, children: &[Arc<Node>], live: bool) -> BlendsInside {
        let clip = if n.clips() { vectorcraft_doc::clipping_path_in(children) } else { None };
        // The guides in it are not written. A clipping path can be one, and stays.
        let in_file: Vec<Arc<Node>> =
            children.iter().enumerate().filter(|(i, c)| !c.is_guide() || clip == Some(*i)).map(|(_, c)| c.clone()).collect();
        // Its place among those written.
        let clip = clip.map(|at| children.iter().take(at).filter(|c| !c.is_guide()).count());
        let written = Node::children_blend(&in_file, &mut |c| self.blends_of(c).written);
        let mut found = BlendsInside { any: false, written, sole: None, knockout: false, masked: false };
        if !written {
            return found;
        }
        // Those that paint in the file, as the clipping path does with what it paints of its own
        // ([`Node::clip_paint`]). What is in a live object counts for the art made of it: a step of a
        // blend can paint where its keys don't.
        let mut blends = |c: &Arc<Node>| {
            let inner = self.blends_of(c);
            if live { inner.written } else { inner.any }
        };
        let paints = |(i, c): &(usize, &Arc<Node>)| {
            if clip == Some(*i) {
                return self.clip_regions.paints(c, self.opts.hidden_layers);
            }
            live || !paints_nothing(c)
        };
        let members: Vec<Arc<Node>> = in_file.iter().enumerate().filter(paints).map(|(_, c)| c.clone()).collect();
        found.any = Node::children_blend(&members, &mut blends);
        if !found.any {
            return found;
        }
        found.sole = self.sole_blend(n);
        for c in members.iter().filter(|c| c.visible && !c.isolate) {
            let masked = c.extras().mask.as_deref().is_some_and(|m| !m.disabled);
            if masked || c.is_container() || shows_searched_art(c) {
                let (inner, blends) = (self.blends_of(c), blends(c));
                found.knockout |= inner.knockout || (blends && written_as_knockout(c, false));
                found.masked |= inner.masked || (blends && masked);
            }
        }
        found
    }

    /// The blend modes in the art that `n` shows by name, as an instance, in the inline graphics of its
    /// type, as a placed document or with the brushes of its strokes, that reach the art below `n`
    /// ([`vectorcraft_doc::SymbolBoxes::shown_art_blends`]).
    fn blends_shown(&self, n: &Node) -> BlendsInside {
        let mut found = NO_BLENDS;
        let mut add = |inner: BlendsInside| {
            found.any |= inner.any;
            found.written |= inner.written;
            found.knockout |= inner.knockout;
            found.masked |= inner.masked;
        };
        for (index, look) in node_appearances(n).enumerate() {
            let mut strokes = open_brushed_strokes(look).peekable();
            let path = if index > 0 && n.appearance.effects.is_empty() && strokes.peek().is_some() { n.type_path_shape() } else { None };
            let owner = path.as_ref().unwrap_or(n);
            strokes.for_each(|s| add(self.brush_blends(owner, s)));
        }
        let by_kind = shows_symbols(n) || matches!(n.kind, NodeKind::PlacedDocument(_));
        if !by_kind || !self.symbol_lookup.shown_art_blends(n) {
            return found;
        }
        // The overrides of an instance can take the symbol's blend modes away: the art as written says.
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => add(self.symbol_blends(symbol, Some(n))),
            NodeKind::Text(t) => {
                let drawn = self.drawn_inline_runs(n.id, t).into_iter().filter_map(|run| t.runs.get(run)?.inline.as_ref());
                drawn.for_each(|g| add(self.symbol_blends(&g.symbol, None)));
            }
            NodeKind::PlacedDocument(p) => add(self.file_blends(p)),
            _ => {}
        }
        found
    }

    /// The runs of `t`, the type of object `id`, whose inline graphics are written if they have one, by
    /// index ([`Self::drawn_runs`]).
    fn drawn_inline_runs(&self, id: vectorcraft_doc::NodeId, t: &vectorcraft_doc::TextObject) -> Vec<usize> {
        self.drawn_runs(id, t).inlines
    }

    /// The runs of `t`, the type of object `id`, that are written, as [`Self::text_node`] lays the type
    /// out: not those past the end of its frame or path. The type is laid out for this once.
    pub(super) fn drawn_runs(&self, id: vectorcraft_doc::NodeId, t: &vectorcraft_doc::TextObject) -> DrawnRuns {
        if matches!(t.kind, vectorcraft_doc::TextKind::Point) {
            return DrawnRuns { inlines: (0..t.runs.len()).collect(), characters: (0..t.runs.len()).collect() };
        }
        if let Some((_, runs)) = self.type_runs.borrow().get(&id).filter(|(of, _)| of == t) {
            return runs.clone();
        }
        let db = vectorcraft_text::FontDb::global();
        let resolved = self.doc.inline_resolved(t);
        let lay = vectorcraft_text::laid_out(&db.font_heights_resolved(&resolved));
        let runs = DrawnRuns {
            inlines: lay.inlines.iter().map(|ig| ig.run).collect(),
            characters: lay.glyphs.iter().chain(&lay.ruby).map(|g| g.run).collect(),
        };
        self.type_runs.borrow_mut().insert(id, (t.clone(), runs.clone()));
        runs
    }

    /// The blend modes in the art of the file placed as `p`, which blends, that reach the art below it
    /// ([`Self::art_blends`]). When this document does not hold that art, some do, and what is around
    /// them is not known.
    fn file_blends(&self, p: &vectorcraft_doc::PlacedDocument) -> BlendsInside {
        if !self.doc.prepared_placement(&p.key) {
            return BlendsInside { any: true, written: true, ..NO_BLENDS };
        }
        // Another placement of the same file can have a size: the answer for this one is not kept.
        if p.width <= 0.0 || p.height <= 0.0 {
            return NO_BLENDS;
        }
        // A file whose frame has no size draws nothing.
        let art = || match p.mounted_art(self.doc) {
            Some((art, ..)) => Arc::new(art),
            None => Arc::new(Node::group(vectorcraft_doc::NodeId(u64::MAX), vec![])),
        };
        self.art_blends(ShownArt::of(ArtOf::File, &p.key), art)
    }

    /// The blend modes in the art of the brush that stroke `s` of `n` draws with, that of the tiles it
    /// draws together, that reach the art below the stroke ([`Self::art_blends`]).
    fn brush_blends(&self, n: &Node, s: &StrokeLayer) -> BlendsInside {
        let Some(name) = &s.brush else { return NO_BLENDS };
        let Some(brush) = self.brushes.stroke(self.doc, s) else { return NO_BLENDS };
        let all = brush.numbered_art();
        let found = self.brush_tiles_blend(name, s, &all);
        if !found.written || self.all_brush_tiles_count() || !matches!(&brush.kind, vectorcraft_brush::BrushKind::Pattern(_)) {
            return found;
        }
        let drawn = brush.drawn_art(n, s, || match &n.kind {
            NodeKind::Compound { children, .. } => {
                let paths: Vec<_> = visible_compound_paths(children).map(|(_, path)| path).collect();
                Some(doc_path(&paths))
            }
            _ => n.stroke_path(),
        });
        if drawn.len() == all.len() { found } else { self.brush_tiles_blend(name, s, &drawn) }
    }

    /// The blend modes in the brush art of fill or stroke `item` of `n` that reach the art below on the
    /// canvas and stay in the filter group of the item's own effects in SVG. The canvas draws brush art
    /// straight onto the art below beside the stroke's shadows and glows, and with a blur or Feather of radius
    /// 0. Every other raster effect makes a picture of the brush art, which blends with nothing below it.
    fn filtered_brush_blends(&self, n: &Node, item: &AppearanceItem) -> BlendsInside {
        use vectorcraft_effects::RasterFx;
        // The strokes of an instance only stain its art.
        let Some(stroke) = open_brushed_stroke(item).filter(|_| !matches!(n.kind, NodeKind::SymbolInstance { .. })) else { return NO_BLENDS };
        let effects = vectorcraft_effects::raster_effects(item.effects());
        let pictured = |f: &RasterFx| match f {
            RasterFx::GaussianBlur { radius, .. } | RasterFx::Feather { radius, .. } => *radius > 0.0,
            _ => f.mode().is_none(),
        };
        if effects.is_empty() || effects.iter().any(pictured) { NO_BLENDS } else { self.brush_blends(n, stroke) }
    }

    /// Whether the brush art of stroke `item` of `n` blends on the canvas with a shadow or outer glow of the
    /// stroke, which is below the art whatever is below `n`. The filter in SVG draws the art over it
    /// without the blend mode.
    fn brush_blends_with_own_shadow(&self, n: &Node, item: &AppearanceItem) -> bool {
        vectorcraft_effects::raster_effects(item.effects()).iter().any(has_halo) && self.filtered_brush_blends(n, item).any
    }

    /// The blend modes in the specified tiles that reach the art below the stroke.
    fn brush_tiles_blend(&self, name: &str, s: &StrokeLayer, tiles: &[(usize, &Node)]) -> BlendsInside {
        if tiles.is_empty() {
            return NO_BLENDS;
        }
        let numbers = tiles.iter().map(|(i, _)| *i).collect();
        // Each tile is drawn whatever its own visibility, its strokes without their own brushes, and
        // without the instances whose art draws with a brush.
        let art = || {
            let tiles = tiles.iter().filter_map(|(_, tile)| {
                let mut tile = vectorcraft_brush::drawn_tile(self.doc, tile)?;
                tile.visible = true;
                vectorcraft_brush::colorize(&mut tile, vectorcraft_brush::Colorization::None, &Paint::None);
                Some(Arc::new(tile))
            });
            Arc::new(Node::group(vectorcraft_doc::NodeId(u64::MAX), tiles.collect()))
        };
        self.art_blends(ShownArt::of(ArtOf::Brush(s.brush_placement.clone(), numbers), name), art)
    }

    /// The blend modes in the art of the symbol named `name`, as instance `inst` shows it or as an inline
    /// graphic does, that reach the art below ([`Self::art_blends`]).
    fn symbol_blends(&self, name: &str, inst: Option<&Node>) -> BlendsInside {
        let Some(s) = self.symbol_lookup.symbol(name) else { return NO_BLENDS };
        let shown = ShownArt::new(name, inst);
        let changed = inst.filter(|_| shown.sampled_paints.is_some() || !shown.overrides.is_empty());
        self.art_blends(shown, || match changed {
            Some(inst) => Arc::new(vectorcraft_brush::instance_art(&s.art, inst)),
            None => vectorcraft_doc::symbol_overrides::root_shown(&s.art),
        })
    }

    /// The blend modes in the art that is `shown`, which `art` makes, that reach the art below. During a
    /// search ([`Self::search_symbol_art`]) this is what the search has found so far.
    fn art_blends(&self, shown: ShownArt, art: impl FnOnce() -> Arc<Node>) -> BlendsInside {
        if let Some(known) = self.symbol_blends.borrow().get(&shown) {
            return *known;
        }
        if let Some(search) = self.blend_search.borrow_mut().as_mut() {
            return search.read(shown, art);
        }
        self.search_symbol_art(shown, art())
    }

    /// Finds the blend modes in `art`, which is `shown`, that reach the art below an object that shows it:
    /// those of a group that holds it alone. The art of the symbols, files and brushes it shows, at any
    /// depth, is searched with it ([`BlendSearch`]). The answer for each is complete, and kept for the
    /// rest of the export.
    fn search_symbol_art(&self, shown: ShownArt, art: Arc<Node>) -> BlendsInside {
        let mut search = BlendSearch::default();
        let start = search.add(shown, art);
        search.stack.push(start);
        *self.blend_search.borrow_mut() = Some(search);
        while let Some((index, art)) = self.next_symbol_art() {
            let found = self.blends_in(&Node::group(vectorcraft_doc::NodeId(u64::MAX), vec![art]));
            if let Some(search) = self.blend_search.borrow_mut().as_mut() {
                search.note(index, found);
            }
        }
        let BlendSearch { indices, arts, .. } = self.blend_search.take().unwrap_or_default();
        let found = |index: usize| arts.get(index).map_or(NO_BLENDS, |a| a.found);
        self.symbol_blends.borrow_mut().extend(indices.into_iter().map(|(shown, index)| (shown, found(index))));
        found(start)
    }

    /// The next symbol art that the search under way has to look at ([`BlendSearch::take_next`]).
    fn next_symbol_art(&self) -> Option<(usize, Arc<Node>)> {
        self.blend_search.borrow_mut().as_mut()?.take_next()
    }

    /// Whether blend detection counts every tile of a brush.
    fn all_brush_tiles_count(&self) -> bool {
        self.changed_paths.get() || self.blend_search.borrow().is_some()
    }

    /// [`Self::blends_in`] of `a`, kept for a container. What rests on symbol art that a search is not
    /// done with can lack blend modes, so the search keeps that ([`BlendSearch::inside`]).
    fn blends_of(&self, a: &Arc<Node>) -> BlendsInside {
        if !a.is_container() {
            return self.blends_in(a);
        }
        let address = Arc::as_ptr(a) as usize;
        let key = (address, self.all_brush_tiles_count());
        if let Some((_, known)) = self.blends_inside.borrow().get(&key) {
            return *known;
        }
        if let Some(known) = self.blend_search.borrow_mut().as_mut().and_then(|search| search.read_inside(address)) {
            return known;
        }
        let reads = self.blend_search.borrow().as_ref().map(|search| search.reads);
        let found = self.blends_in(a);
        if let Some(search) = self.blend_search.borrow_mut().as_mut().filter(|search| reads != Some(search.reads)) {
            search.inside.insert(address, (a.clone(), found));
        } else {
            self.blends_inside.borrow_mut().insert(key, (a.clone(), found));
        }
        found
    }

    /// The blend mode of the one fill or stroke that path `n` paints, or of the one member that
    /// group `n` paints or that one's own: [`BlendsInside::sole`]. `None` for other objects, and
    /// where an effect works on more than the blended paint.
    fn sole_blend(&self, n: &Node) -> Option<BlendMode> {
        if matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }) {
            let mut painted = n.appearance.items.iter().filter(|i| item_shows(i));
            let item = painted.next().filter(|_| painted.next().is_none())?;
            let mut effects = n.appearance.effects.iter().chain(item.effects());
            return (item.blend() != BlendMode::Normal && !effects.any(|e| e.visible)).then(|| item.blend());
        }
        let member = n.children()?.get(sole_member(n, &self.clip_regions)?)?;
        match member.blend {
            BlendMode::Normal if member.isolate => None,
            BlendMode::Normal => self.blends_of(member).sole,
            blend => Some(blend),
        }
    }

    /// Whether the art being written is an element of a knockout group that SVG isolates: nothing
    /// is below it to blend with.
    fn over_nothing(&self) -> bool {
        self.knockout && !self.knockout_through
    }

    /// Warns when SVG isolates `n` and the canvas doesn't, and something in it blends with the art
    /// below: for a knockout group, one in `n` or an object with an opacity mask in `n`, the warning
    /// names that. An `isolated` one has nothing below it ([`Writer::wrapped`]).
    pub(super) fn warn_lost_blends(&mut self, n: &Node, isolated: bool) {
        // SVG Tiny has no blend modes.
        if isolated || n.isolate || self.hidden || self.tiny() || self.over_nothing() {
            return;
        }
        let (found, isolates) = (self.blends_in(n), svg_isolates(n));
        let knockout = (found.any && written_as_knockout(n, self.knockout)) || (found.knockout && isolates);
        let masked = found.masked && isolates;
        if knockout {
            self.warn_blends(KNOCKOUT_BLENDS);
        }
        if masked {
            self.warn_blends(MASK_BLENDS);
        }
        // The knockout group that `n` is an element of tells what its elements lose
        // ([`Self::blending_children`]).
        if found.any && isolates && !knockout && !masked && !self.knockout && self.blends_in_clip(n) {
            self.warn_blends(GROUP_BLENDS);
        }
    }

    /// Warns about the fills and strokes of path, compound path or type `n` whose blend mode, or that of
    /// their brush art ([`Self::filtered_brush_blends`]), stays inside the filter group of their own effects
    /// ([`Self::filter_takes_blend`]). The lowest one, with nothing of `n` below it, loses nothing when `n`
    /// has nothing below it, and [`Self::warn_lost_blends`] tells what it loses when SVG isolates `n`. Its brush
    /// art still loses the blend with its own shadow ([`Self::brush_blends_with_own_shadow`]).
    fn warn_lost_item_blends(&mut self, n: &Node, isolated: bool) {
        if self.hidden || self.tiny() || !is_leaf_that_blends(n) || shapeless(n) || is_empty_type(n) {
            return;
        }
        let filtered = |i: &AppearanceItem| {
            let fx = vectorcraft_effects::raster_effects(i.effects());
            fx.iter().any(|f| !matches!(f, vectorcraft_effects::RasterFx::Pixel(_) | vectorcraft_effects::RasterFx::Rasterize(_)))
        };
        let lost = |i: &AppearanceItem| {
            (i.blend() != BlendMode::Normal && !self.filter_takes_blend(i) && filtered(i)) || self.filtered_brush_blends(n, i).any
        };
        let mut shown = n.appearance.items.iter().filter(|i| item_shows(i));
        let first = shown.next();
        let lowest = first.is_some_and(lost);
        let over_own_shadow = first.is_some_and(|i| self.brush_blends_with_own_shadow(n, i));
        if over_own_shadow || shown.any(lost) || (lowest && type_shows_below_items(n)) {
            self.warn_blends_of(EFFECT_BLENDS, false);
        } else if lowest && !(isolated || n.isolate || svg_isolates(n) || self.over_nothing()) {
            self.warn_blends(EFFECT_BLENDS);
        }
    }

    /// Whether some of the blend modes in `n`, which has some and which SVG isolates, are in the group
    /// that isolates it. The stroke and the background of a clipping path are written beside the
    /// clipped group, where they blend with the art below unless `n` is isolated for more than its
    /// clipping path.
    fn blends_in_clip(&self, n: &Node) -> bool {
        if n.opacity < 1.0 || n.blend != BlendMode::Normal || has_raster(&n.appearance.effects) {
            return true;
        }
        let Some((clip, rest)) = n.children().and_then(|children| vectorcraft_doc::split_clipping_path(children)) else { return true };
        let paint = clip.clip_paint();
        if paint.background.is_none() && paint.stroke.is_none() {
            return true;
        }
        let clipped: Vec<Arc<Node>> = paint.fill.map(Arc::new).into_iter().chain(rest.cloned()).collect();
        self.blends_in(&Node::group(n.id, clipped)).any
    }

    /// Gives warning `w` about the blend modes of the art being written, unless that is hidden. In a
    /// shared definition, the objects that show it give it ([`Self::shared_art`]).
    fn warn_blends(&mut self, w: &'static str) {
        self.warn_blends_of(w, self.lowest);
    }

    /// [`Self::warn_blends`] for art that is the lowest in the shared definition being written, or not
    /// ([`Writer::lowest`]).
    fn warn_blends_of(&mut self, w: &'static str, lowest: bool) {
        if self.hidden {
            return;
        }
        match &mut self.definition_blends {
            Some(found) if found.contains(&(w, lowest)) => {}
            Some(found) => found.push((w, lowest)),
            None => self.warn(w),
        }
    }

    /// Writes the art of shared definition `id`, a symbol or a pattern, for the object being written.
    /// The art is written once, for a hidden object or a visible one, so the warnings about its blend
    /// modes are kept for every object that shows it ([`Self::warn_shared_blends`], which takes
    /// `isolated`).
    pub(super) fn shared_art<T>(&mut self, id: &str, isolated: bool, write: impl FnOnce(&mut Self) -> T) -> T {
        let hidden = std::mem::take(&mut self.hidden);
        let lowest = std::mem::replace(&mut self.lowest, true);
        let enclosing = self.definition_blends.replace(vec![]);
        let art = write(self);
        (self.hidden, self.lowest) = (hidden, lowest);
        let found = std::mem::replace(&mut self.definition_blends, enclosing).unwrap_or_default();
        if !found.is_empty() {
            self.shared_blends.insert(id.to_string(), found);
            self.warn_shared_blends(id, isolated);
        }
        art
    }

    /// Gives the warnings about the blend modes in shared definition `id` for the object being
    /// written, which shows it. With nothing below it there (`isolated`), those of the lowest art are
    /// left out.
    pub(super) fn warn_shared_blends(&mut self, id: &str, isolated: bool) {
        for (w, lowest) in self.shared_blends.get(id).cloned().unwrap_or_default() {
            if !(lowest && isolated) {
                self.warn_blends_of(w, lowest && self.lowest);
            }
        }
    }

    /// Writes `part` of what a clipping path paints, whose parts share the masks in `shared`.
    fn clip_part(&mut self, part: &Node, shared: &mut SharedMasks) {
        std::mem::swap(&mut self.shared_masks, shared);
        self.node(part);
        std::mem::swap(&mut self.shared_masks, shared);
    }

    /// [`Writer::identified_elsewhere`] with the objects in `parts` of what a clipping group of type paints, which
    /// have their identity there. `parts` of other clipping paths (not `grouped`) add none.
    fn identified_with(&self, grouped: bool, parts: &[&Option<Arc<Node>>]) -> HashSet<vectorcraft_doc::NodeId> {
        let mut ids = self.identified_elsewhere.clone();
        for part in parts.iter().copied().flatten().filter(|_| grouped) {
            part.walk(&mut |n| {
                ids.insert(n.id);
            });
        }
        ids
    }

    /// The masks that the painted `parts` of a clipping path share, none of them defined yet.
    fn shared_masks_of<'n>(&mut self, parts: impl IntoIterator<Item = &'n Arc<Node>>) -> SharedMasks {
        if self.tiny() {
            return SharedMasks::new();
        }
        let mut shared = SharedMasks::new();
        for (id, users) in OpacityMask::shared_by(parts) {
            let art = users.first().and_then(|n| n.extras().mask.as_deref()).map(|m| m.art.clone());
            let painted: Vec<&Node> = users.iter().copied().chain(&art).map(|n| &**n).collect();
            let region = self.region_attrs(&painted);
            let (xf, anonymous, suppress_identity) = (self.xf, self.anonymous, self.suppress_identity);
            shared.insert(id, SharedMask { region, xf, anonymous, suppress_identity, id: None });
        }
        shared
    }

    /// [`Self::mask_def`] of a mask in [`Writer::shared_masks`], which is defined by the first
    /// object that uses it. Returns its id.
    fn shared_mask_def(&mut self, m: &OpacityMask, region: &str) -> String {
        let Some(shared) = self.shared_masks.get(&m.id()) else { return self.mask_def(m, region) };
        if let Some(id) = &shared.id {
            return id.clone();
        }
        let anonymous = std::mem::replace(&mut self.anonymous, shared.anonymous);
        let suppressed = std::mem::replace(&mut self.suppress_identity, shared.suppress_identity);
        let id = self.mask_def(m, region);
        (self.anonymous, self.suppress_identity) = (anonymous, suppressed);
        if let Some(shared) = self.shared_masks.get_mut(&m.id()) {
            shared.id = Some(id.clone());
        }
        id
    }

    /// The `<mask>` of opacity mask `m` over `region` ([`Self::region_attrs`]). Returns its id.
    /// A rectangle behind the art stands for no clip and for invert. Art that would blend with it goes
    /// in an isolated group (<https://www.w3.org/TR/compositing-1/#isolation>): on the canvas the art
    /// is a picture of its own. The mask's flags name that group, so import leaves it out.
    fn mask_def(&mut self, m: &OpacityMask, region: &str) -> String {
        let backdrop = !m.clip || m.invert;
        let drawn = m.drawn_art();
        let isolated = backdrop && self.blends_with_backdrop(&drawn);
        let mid = self.fresh_id("mask");
        // Mask art is a picture of its own: it takes no part in a knockout group around the object,
        // nor shares masks with the object.
        let knockout = std::mem::take(&mut self.knockout);
        let saved_levels = std::mem::take(&mut self.knockout_levels);
        let shared_masks = std::mem::take(&mut self.shared_masks);
        // Nothing is below the art on the canvas.
        self.wrapped = true;
        let in_mask = std::mem::replace(&mut self.canvas_space.in_mask, true);
        let mask_images = self.canvas_space.mask_images;
        let art = self.detached_picture(2 + usize::from(isolated), |w| w.node(&drawn));
        // This art always uses mask colors, so it adds no mask dependence to the enclosing definition.
        self.canvas_space.mask_images = mask_images;
        self.canvas_space.in_mask = in_mask;
        self.wrapped = false;
        self.shared_masks = shared_masks;
        self.knockout = knockout;
        self.knockout_levels = saved_levels;
        let inv = m.invert.then(|| {
            let fid = self.fresh_id("invert");
            self.def(1, &format!("<filter id=\"{fid}\" filterUnits=\"userSpaceOnUse\" color-interpolation-filters=\"sRGB\" {region}>"));
            self.def(2, "<feColorMatrix type=\"matrix\" values=\"-1 0 0 0 1 0 -1 0 0 1 0 0 -1 0 1 0 0 0 1 0\"/>");
            self.def(1, "</filter>");
            fid
        });
        // The mask's options, so import restores them (and its art without backdrop, filter and
        // isolated group).
        let flags = [(!m.clip).then_some("noclip"), m.invert.then_some("invert"), isolated.then_some("isolated")];
        let flags: Vec<&str> = flags.into_iter().flatten().collect();
        let data = if flags.is_empty() { String::new() } else { format!(" {MASK_FLAGS}=\"{}\"", flags.join(" ")) };
        self.def(1, &format!("<mask id=\"{mid}\" {MASK} {region}{data}>"));
        if let Some(fid) = &inv {
            self.def(1, &format!("<g filter=\"url(#{fid})\">"));
        }
        if backdrop {
            let c = if m.clip { "black" } else { "white" };
            self.def(1, &format!("<rect {region} fill=\"{c}\"/>"));
        }
        if isolated {
            let a = self.attrs(&vec![("isolation", "isolate".into())]);
            self.def(2, &format!("<g{a}>"));
        }
        self.defs.push_str(&art);
        if isolated {
            self.def(2, "</g>");
        }
        if inv.is_some() {
            self.def(1, "</g>");
        }
        self.def(1, "</mask>");
        mid
    }

    /// Some readers draw a masked group only inside the bounding box of its shapes, which leaves
    /// out a drop shadow, blur, glow or feather that paints past them. When `n`, written inside a
    /// `<g mask>`, holds one ([`Self::holds_raster`]), a hidden, unpainted rectangle over the
    /// mask's `region` makes that box cover what it paints.
    fn spanning_rect(&mut self, n: &Node, region: &str) {
        if self.holds_raster(n) {
            self.line(&format!("<rect {region} fill=\"none\" visibility=\"hidden\"/>"));
        }
    }

    /// Do `n`, its drawable type path, their fills and strokes, its members at any depth, its
    /// symbols' art or the art its live objects are written as have a visible raster effect
    /// (shadow, glow, blur, feather)?
    /// Fills and strokes that [`Self::shape`] doesn't write (hidden, unpainted or zero-width) are
    /// skipped.
    fn holds_raster(&self, n: &Node) -> bool {
        self.holds(&[n], self.opts.hidden_layers, |n| {
            node_appearances(n).any(|ap| has_raster(&ap.effects) || ap.items.iter().any(|i| item_paints(i) && has_raster(i.effects())))
        })
    }

    /// Can something in `nodes` blend with the art below them: an object, fill or stroke with a
    /// blend mode? Brush art and the inline art of type count as if they had one.
    fn holds_blend(&self, nodes: &[&Node]) -> bool {
        self.holds(nodes, self.opts.hidden_layers, |n| n.blend != BlendMode::Normal || blends_inside(n))
    }

    /// [`Self::holds_blend`] of `art`, but for what blends only inside something written as an
    /// isolated group ([`css::transparency`], [`Self::group_props`]), which doesn't reach the art
    /// below `art`. A knockout group is one when it is `art` itself, with nothing below it, and has no
    /// opacity mask, whose group can take its blend mode ([`Self::lifted`]). The blend modes in
    /// another one can reach the art below ([`Self::blending_knockout`]).
    fn blends_with_backdrop(&self, art: &Node) -> bool {
        let knocks_out = art.knocks_out(false) && art.extras().mask.as_deref().is_none_or(|m| m.disabled);
        let isolates = |n: &Node| n.isolate || knocks_out && std::ptr::eq(n, art);
        let found = |n: &Node| n.blend != BlendMode::Normal || !isolates(n) && blends_inside(n);
        self.holds_in(&[art], false, found, |n| !isolates(n), |n| n.visible || self.opts.hidden_layers)
    }

    /// Is `found` true of one of `nodes`, their members at any depth, their symbols' art or the
    /// art their live objects are written as? Include hidden art only with `hidden`.
    fn holds(&self, nodes: &[&Node], hidden: bool, found: impl Fn(&Node) -> bool) -> bool {
        self.holds_in(nodes, false, found, |_| true, |n| n.visible || hidden)
    }

    /// Whether the drawn art contains a node matching `found`, skipping transparent subtrees and what
    /// paints nothing.
    pub(super) fn holds_painted(&self, nodes: &[&Node], found: impl Fn(&Node) -> bool) -> bool {
        self.holds_in(nodes, true, found, |_| true, |n| !paints_nothing(n) && !shapeless(n) && super::glow::written_opacity(n.opacity) > 0.0)
    }

    /// Whether any part of the outline is lost on SVG import.
    pub(super) fn holds_dropped_outline(&self, n: &Node) -> bool {
        let shape = |c: &Node| matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        let eligible = |c: &Node| c.visible && !c.is_guide() && !shapeless(c) && (shape(c) || !paints_nothing(c));
        let dropped = |c: &Node| match &c.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => !self.writes_reopenable_shape(c),
            NodeKind::Image(im) => self.image_has_no_source(c, im),
            _ => false,
        };
        // A clip group's outline comes from the clip path that reopens. Type contributes glyphs.
        let enters = |c: &Node| !matches!(c.kind, NodeKind::Group { clip: true, .. } | NodeKind::Text(_));
        self.holds_in(&[n], true, dropped, enters, eligible)
    }

    /// Whether a native fill or stroke preserves the path on import, even at zero opacity.
    fn writes_reopenable_shape(&self, n: &Node) -> bool {
        let path = std::cell::OnceCell::new();
        n.appearance.items.iter().filter(|i| item_paints(i)).any(|i| {
            if !self.writes_reopenable_paint(i) {
                return false;
            }
            let AppearanceItem::Stroke(s) = i else { return true };
            if stroke::is_plain(s) && !stroke::trims_inner_lobes() {
                return self.num(s.width) != "0";
            }
            if self.brushes.stroke(self.doc, s).is_some() {
                return false;
            }
            let path = path.get_or_init(|| match &n.kind {
                NodeKind::Path { path, .. } => path.to_bezpath(),
                NodeKind::Compound { children, .. } => doc_path(&visible_compound_paths(children).map(|(_, p)| p).collect::<Vec<_>>()),
                _ => BezPath::new(),
            });
            let width = stroke::aligned_width(s, stroke::is_closed(path));
            self.num(width) != "0" && !stroke::writes_outline(path, s)
        })
    }

    /// Whether the paint can keep its geometry on SVG import.
    fn writes_reopenable_paint(&self, i: &AppearanceItem) -> bool {
        match i.paint() {
            Paint::Solid { .. } => true,
            Paint::Gradient(g) => g.contour().is_none() && pixel_gradient(i.paint(), i.is_fill()).is_none(),
            Paint::Pattern { pattern, xf } => {
                xf.inverse().is_finite()
                    && !self.writes_no_paint(i.paint())
                    && self.doc.pattern(pattern).is_some_and(|def| {
                        def.stand_in_paint(false, &|s| self.brushes.stroke(self.doc, s).is_some())
                            .is_some_and(|ink| !ink.paint.is_none() && super::glow::written_opacity(ink.opacity) > 0.0)
                    })
            }
            Paint::None => false,
        }
    }

    /// [`Self::holds`], looking at the members and the symbol art of the objects `enters` takes.
    /// Objects and their subtrees are visited only when `eligible` accepts the object. With `drawn`, the members
    /// of compound paths, which only give them their shape, are left out, a clipping path counts with what
    /// it paints ([`drawn_members`]), and the inline graphics that type draws are looked at too.
    /// An instance with overrides is looked at in the art it is written as
    /// ([`vectorcraft_brush::instance_art`]). The walk keeps its own stack, goes in the
    /// order the objects are written in, and looks at each shared symbol appearance at its shallowest
    /// visited depth.
    fn holds_in(
        &self,
        nodes: &[&Node],
        drawn: bool,
        found: impl Fn(&Node) -> bool,
        enters: impl Fn(&Node) -> bool,
        eligible: impl Fn(&Node) -> bool,
    ) -> bool {
        let mut stack: Vec<(std::sync::Arc<Node>, u32)> = vec![];
        let mut symbols = HashMap::new();
        // Whether `n` itself is one; else its members, symbol art or expanded art go on the stack.
        let mut visit = |n: &Node, nesting: u32, stack: &mut Vec<(std::sync::Arc<Node>, u32)>| {
            if !eligible(n) {
                return false;
            }
            if found(n) {
                return true;
            }
            // A live object is written as its expanded art ([`Self::node_body`]), which holds no
            // live objects.
            if vectorcraft_doc::live::is_live(n) {
                let g = vectorcraft_effects::expand_live_deep(Some(self.doc), n);
                if !vectorcraft_doc::live::is_live(&g) {
                    stack.push((std::sync::Arc::new(g), nesting));
                    return false;
                }
            }
            if !enters(n) {
                return false;
            }
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && nesting <= self.max_symbol_nest
                && let Some(s) = self.symbol_lookup.symbol(symbol)
            {
                let appearance = SymbolAppearance::of(n);
                // Resolved copies of a nested definition can retain its authored IDs even
                // when they paint differently. Only share visits with the same effective art.
                if appearance.is_none_or(|key| {
                    let shallowest = symbols.entry((symbol.clone(), key)).or_insert(u32::MAX);
                    if nesting >= *shallowest {
                        return false;
                    }
                    *shallowest = nesting;
                    true
                }) {
                    let art = if appearance == Some(SymbolAppearance::Base) {
                        vectorcraft_doc::symbol_overrides::root_shown(&s.art)
                    } else {
                        std::sync::Arc::new(vectorcraft_brush::instance_art(&s.art, n))
                    };
                    stack.push((art, nesting + 1));
                }
            }
            if let NodeKind::Text(t) = &n.kind
                && drawn
            {
                // Type without inline graphics isn't laid out for this.
                let runs = if t.runs.iter().any(|r| r.inline.is_some()) { self.drawn_inline_runs(n.id, t) } else { vec![] };
                for graphic in runs.into_iter().filter_map(|run| t.runs.get(run)?.inline.as_ref()) {
                    let kind = NodeKind::SymbolInstance { symbol: graphic.symbol.clone(), xf: Affine::IDENTITY };
                    stack.push((std::sync::Arc::new(Node::new(vectorcraft_doc::NodeId(u64::MAX), kind)), nesting));
                }
            }
            if drawn && n.clips() {
                stack.extend(drawn_members(n).into_iter().map(|member| (member, nesting)));
            } else if !(drawn && matches!(n.kind, NodeKind::Compound { .. })) {
                stack.extend(n.children().into_iter().flatten().map(|child| (child.clone(), nesting)));
            }
            false
        };
        for n in nodes {
            if visit(n, self.symbol_nest, &mut stack) {
                return true;
            }
            stack.reverse();
            while let Some((c, nesting)) = stack.pop() {
                let others = stack.len();
                if visit(&c, nesting, &mut stack) {
                    return true;
                }
                stack[others..].reverse();
            }
        }
        false
    }

    /// What `write` would write to the body.
    fn detached(&mut self, depth: usize, write: impl FnOnce(&mut Self)) -> String {
        let (body, saved) = (std::mem::take(&mut self.body), self.depth);
        self.depth = depth;
        write(self);
        self.depth = saved;
        std::mem::replace(&mut self.body, body)
    }

    /// Independent pictures, such as masks, start outside the body's filters and links and with no
    /// masks.
    fn detached_picture(&mut self, depth: usize, write: impl FnOnce(&mut Self)) -> String {
        let enclosing_filter = std::mem::take(&mut self.filter_context);
        let masks = std::mem::take(&mut self.masks);
        let links = std::mem::take(&mut self.links);
        let art = self.detached(depth, write);
        self.links = links;
        self.masks = masks;
        self.filter_context = enclosing_filter;
        art
    }

    /// The `x`, `y`, `width` and `height` of a mask or filter region over `nodes`, in the current
    /// user space: the box of everything they paint ([`Self::paint_reach`]), 2 larger on each
    /// side for antialiasing. It also covers [`BIG`] when none of them has a box, when one holds
    /// type (a reader sets live type in its own font, which can be wider, and type on a path is
    /// measured by its path), or when one nests deeper than [`MAX_REACH_DEPTH`]; those two count
    /// with their visual boxes, wherever they lie. The art of a symbol instance
    /// written in place keeps its strokes and effects at their own size while the instance scales
    /// its geometry, so the region also covers the geometry's box, placed, grown by the strokes'
    /// and effects' reach unscaled.
    fn region_attrs(&mut self, nodes: &[&Node]) -> String {
        let symbols = self.region_boxes.take().unwrap_or_else(|| self.symbol_lookup.unmeasured());
        let mut art_reach = std::mem::take(&mut self.art_reach);
        let region = self.region_of(&symbols, &mut art_reach, nodes);
        self.region_boxes = Some(symbols);
        self.art_reach = art_reach;
        region
    }

    /// The box of what each of `nodes` paints, as [`Self::paint_box`] measures it.
    fn paint_boxes(&mut self, nodes: &[&Node]) -> Vec<Option<Option<Rect>>> {
        let symbols = self.region_boxes.take().unwrap_or_else(|| self.symbol_lookup.unmeasured());
        let mut art_reach = std::mem::take(&mut self.art_reach);
        let boxes = nodes.iter().map(|n| self.paint_box(&symbols, &mut art_reach, n)).collect();
        self.region_boxes = Some(symbols);
        self.art_reach = art_reach;
        boxes
    }

    /// The box of what `n` paints in the current user space, as [`Self::region_attrs`] measures
    /// it: `Some(None)` when it has no box, `None` when the box can't be told (type, or nesting
    /// deeper than [`MAX_REACH_DEPTH`]). It has room for the live effects in brush art
    /// ([`vectorcraft_effects::BrushArtBaker::reach`]). The box of a piece of a mesh-warped image also
    /// holds the outline it can knock out ([`Self::outline_box`]).
    fn paint_box(&self, symbols: &vectorcraft_doc::SymbolBoxes, art_reach: &mut HashMap<String, PaintReach>, n: &Node) -> Option<Option<Rect>> {
        let knocked_out = self.outline_box(n);
        let Some(v) = n.visual_bounds_with(symbols) else { return Some(knocked_out) };
        let r = self.paint_reach(symbols, art_reach, n, v, 0)?.all + self.brush_effects.reach(symbols, &self.brushes, n);
        let g = n.geometric_bounds_with(symbols).unwrap_or(v);
        let stroke = [g.x0 - v.x0, g.y0 - v.y0, v.x1 - g.x1, v.y1 - g.y1].into_iter().fold(0.0, f64::max);
        let scaled = self.xf.transform_rect_bbox(v.inflate(r, r));
        let unscaled = self.xf.transform_rect_bbox(g).inflate(stroke + r, stroke + r);
        Some(craft_geom::union_opt(Some(scaled.union(unscaled)), knocked_out))
    }

    /// The box, in the current user space, of the knockout outline of piece `n` of a mesh-warped image
    /// ([`vectorcraft_effects::knockout_outline_box`]).
    fn outline_box(&self, n: &Node) -> Option<Rect> {
        vectorcraft_effects::knockout_outline_box(n).map(|b| self.xf.transform_rect_bbox(b)).filter(|b| b.is_finite())
    }

    /// [`Self::region_attrs`] with the document's symbol boxes and the symbols' art reach so far.
    fn region_of(&self, symbols: &vectorcraft_doc::SymbolBoxes, art_reach: &mut HashMap<String, PaintReach>, nodes: &[&Node]) -> String {
        let mut painted: Option<Rect> = None;
        let mut measured = true;
        for n in nodes {
            let b = self.paint_box(symbols, art_reach, n).unwrap_or_else(|| {
                measured = false;
                n.visual_bounds_with(symbols).map(|v| self.xf.transform_rect_bbox(v))
            });
            painted = craft_geom::union_opt(painted, b);
        }
        let b = match painted.map(|b| b.inflate(2.0, 2.0)).filter(|b| b.is_finite()) {
            Some(b) if measured => b,
            Some(b) => b.union(BIG),
            None => BIG,
        };
        format!("x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"", self.num(b.x0), self.num(b.y0), self.num(b.width()), self.num(b.height()))
    }

    /// How far what `n` paints reaches past its visual box `b`: the reach of its own raster effects
    /// and of those of its fills and strokes (measured as [`Self::open_filters`] measures them),
    /// how far brush art can paint past its brushed strokes ([`vectorcraft_brush::reach`], as the
    /// canvas allows for it), and the most that one of its members or its symbol's art, as placed,
    /// reaches past its own box, spread by its own effects. `art_reach` keeps each
    /// symbol's art reach by name once measured, so art used many times is measured once. An
    /// instance that enlarges its art strokes grows that reach by its stroke scale, and leaves room
    /// for the brushed strokes it draws ([`vectorcraft_brush::instance_reach`]), those that only the
    /// instance paints included. A live object is measured as the art it is written as:
    /// expanded on its own, as [`Self::node`] expands it, so with the same limits. `None` when `n`,
    /// its members or its symbol's art hold type, or nest deeper than [`MAX_REACH_DEPTH`].
    fn paint_reach(
        &self,
        symbols: &vectorcraft_doc::SymbolBoxes,
        art_reach: &mut HashMap<String, PaintReach>,
        n: &Node,
        b: Rect,
        depth: u32,
    ) -> Option<PaintReach> {
        use vectorcraft_effects::RasterFx;
        // Type draws past its measured box in a reader's own font.
        if matches!(n.kind, NodeKind::Text(_)) {
            return None;
        }
        // An Outer Glow's silhouette grows by a quarter of a pixel of the document's raster grid first.
        let grow = 18.0 / self.doc.raster_ppi();
        let reach = |effects: &[vectorcraft_doc::Effect]| -> f64 {
            vectorcraft_effects::raster_effects_of(effects, n.id.0)
                .iter()
                .map(|f| f.outset(b) + if matches!(f, RasterFx::OuterGlow { .. }) { grow } else { 0.0 })
                .sum()
        };
        let items = n.appearance.items.iter().map(|i| reach(i.effects())).fold(0.0, f64::max);
        let effects = reach(&n.appearance.effects) + items;
        // test-lint: allow brush-reach `paint_box` adds the live effects in the brush art of the whole object
        let own = PaintReach { all: effects + vectorcraft_brush::reach(symbols, n), effects };
        if vectorcraft_doc::live::is_live(n) {
            if depth >= MAX_REACH_DEPTH {
                return None;
            }
            let (g, _) = vectorcraft_effects::expand_painted(self.doc, || vectorcraft_effects::expand_live_deep(Some(self.doc), n));
            let Some(gb) = g.visual_bounds_with(symbols) else { return Some(own) };
            let past = [b.x0 - gb.x0, b.y0 - gb.y0, gb.x1 - b.x1, gb.y1 - b.y1].into_iter().fold(0.0, f64::max);
            let past = PaintReach { all: past, effects: past };
            return Some(own.plus(past).plus(self.paint_reach(symbols, art_reach, &g, gb, depth + 1)?));
        }
        let symbol = match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } => self.symbol_lookup.symbol(symbol).map(|s| (s, xf)),
            _ => None,
        };
        if n.children().is_none_or(|c| c.is_empty()) && symbol.is_none() {
            return Some(own);
        }
        if depth >= MAX_REACH_DEPTH {
            return None;
        }
        let mut inner = PaintReach::default();
        for c in n.children().into_iter().flatten() {
            if let Some(cb) = c.visual_bounds_with(symbols) {
                inner = inner.max(self.paint_reach(symbols, art_reach, c, cb, depth + 1)?);
            }
        }
        if let Some((s, xf)) = symbol {
            let art = match art_reach.get(&s.name) {
                Some(r) => *r,
                None => {
                    let r = match s.art.visual_bounds_with(symbols) {
                        Some(ab) => self.paint_reach(symbols, art_reach, &s.art, ab, depth + 1)?,
                        None => PaintReach::default(),
                    };
                    art_reach.insert(s.name.clone(), r);
                    r
                }
            };
            let art = if vectorcraft_doc::symbol_overrides::scales_art_strokes(n) { art.times(n.art_stroke_scale().max(1.0)) } else { art };
            // The art's reach, measured in symbol space, as far as the instance can stretch it.
            let [xx, xy, yx, yy, _, _] = xf.as_coeffs();
            let art = art.times(xx.hypot(xy).max(yx.hypot(yy)).max(1.0));
            // Brushed strokes that neither the art nor the instance paints draw nothing.
            let paints =
                art.all > art.effects || n.extras().symbol_overrides.iter().any(|o| [&o.fill, &o.stroke].into_iter().flatten().any(|p| !p.is_none()));
            // Where the art is written placed (through 9-slice guides, or with a contour gradient),
            // placing it can make its corners sharper, so the points brush art runs to there reach
            // farther than in the symbol: the room is measured at the corners as placed, and goes on top
            // of the reach of the art's effects.
            let brush = if paints { vectorcraft_brush::instance_reach(symbols, n, &s.name, *xf, Default::default()) } else { 0.0 };
            inner = inner.max(PaintReach { all: art.all.max(art.effects + brush), effects: art.effects });
        }
        Some(own.plus(inner))
    }

    /// The [`MIXES`] attribute of the element of `n`, when SVG isolates it and the canvas doesn't. A
    /// knockout group has its own mark ([`KnockoutMark`]) or comes back isolated.
    pub(super) fn mixes(&self, n: &Node) -> &'static str {
        if n.knocks_out(self.knockout) { "" } else { self.wrapper_mixes(n) }
    }

    /// The [`MIXES`] attribute of the groups around the element of `n` that hold its effects, when SVG
    /// isolates them and the canvas doesn't.
    pub(super) fn wrapper_mixes(&self, n: &Node) -> &'static str {
        let masked = n.extras().mask.as_deref().is_some_and(|m| !m.disabled);
        let is_isolated = masked || svg_isolates(n);
        // SVG Tiny has no blend modes.
        if is_isolated && !n.isolate && !self.tiny() && self.blends_in(n).written { MIXES_ATTR } else { "" }
    }

    /// The art that live object or distorted image `n` is written as, with the fills and strokes of
    /// the groups in it as elements ([`vectorcraft_effects::expand_painted`]).
    fn live_art(&mut self, n: &Node) -> Node {
        let expand = || vectorcraft_effects::expand_live_deep_placed(self.doc, n, self.instance_xf);
        let (art, painted) = vectorcraft_effects::expand_painted(self.doc, expand);
        if !painted {
            self.warn(vectorcraft_effects::GROUP_PAINT_LEFT_OUT);
        }
        art
    }

    /// Props of a group (or layer): a knockout group is isolated, a hidden one not displayed. Isolation
    /// would keep the elements of a knockout group written as [`BlendingKnockout`] says (`blending`)
    /// from blending with the art below the group.
    fn group_props(&self, n: &Node, blending: bool) -> Props {
        let mut p = css::transparency(n);
        if !blending && !n.isolate && n.knocks_out(self.knockout) {
            p.push(("isolation", "isolate".into()));
        }
        p
    }

    /// The children of group `n` over `fill`, as the elements of a knockout group when it is one: as
    /// `blending` says when they blend with the art below it ([`Self::blending_children`]), else as
    /// [`Self::children_over`] writes them.
    fn group_children(&mut self, n: &Node, children: &[Arc<Node>], blending: Option<&BlendingKnockout>, fill: Option<ClipFill>) {
        let knockout = n.knocks_out(self.knockout);
        let restores = !fills_its_clip(n);
        let unrestored = n.knockout == Knockout::Neutral && !self.knockout_restores;
        let enclosing = (self.knockout, self.knockout_restores, self.knockout_unrestored, self.knockout_isolates);
        (self.knockout, self.knockout_restores, self.knockout_unrestored, self.knockout_isolates) = (knockout, restores, unrestored, n.isolate);
        let through = std::mem::replace(&mut self.knockout_through, blending.is_some());
        match blending {
            Some(plan) => self.blending_children(children, plan, fill),
            None => self.children_over(children, fill),
        }
        self.knockout_through = through;
        (self.knockout, self.knockout_restores, self.knockout_unrestored, self.knockout_isolates) = enclosing;
    }

    /// Writes `fill`, the fill of the clipping path of clip group `n`, below the clipped art `rest`.
    /// One that the art knocks out ([`Self::knocks_out_fill`]) is returned instead, to be written as
    /// the lowest element of the knockout group. `shared` holds the masks of the clipping path's parts.
    /// The text of a hidden fill that the options keep is returned too, for
    /// [`Self::insert_after_tag`]: the start tag of the group stays the last thing written, where
    /// [`Self::mark_knockout`] marks it.
    fn clip_fill<'a>(&mut self, n: &Node, fill: Option<&'a Node>, rest: &[Arc<Node>], shared: &'a mut SharedMasks) -> (Option<ClipFill<'a>>, String) {
        let Some(node) = fill else { return (None, String::new()) };
        if self.knocks_out_fill(n, node, rest) {
            return (Some(ClipFill { node, shared }), String::new());
        }
        let at = self.body.len();
        self.clip_part(node, shared);
        (None, if node.visible { String::new() } else { self.body.split_off(at) })
    }

    /// Writes `text` below what follows the start tag whose `>` was at `end` of the body before
    /// [`Self::mark_knockout`] marked it.
    fn insert_after_tag(&mut self, end: usize, text: &str) {
        if text.is_empty() {
            return;
        }
        // The value of a mark has no `>`.
        if let Some(at) = self.body.get(end..).and_then(|rest| rest.find('>')).map(|at| end + at + 1) {
            let line_end = usize::from(self.body.get(at..).is_some_and(|rest| rest.starts_with('\n')));
            self.body.insert_str(at + line_end, text);
        }
    }

    /// Whether members `rest` of clip group `n` knock out more of `fill`, the fill of its clipping
    /// path, than they cover: one is drawn at less than the opacity of its knockout shape, or it can
    /// blend with what is below it.
    fn knocks_out_fill(&self, n: &Node, fill: &Node, rest: &[Arc<Node>]) -> bool {
        if !fill.visible || !n.knocks_out(self.knockout) || self.tiny() {
            return false;
        }
        let elements: Vec<&Node> = Node::knockout_elements(rest).into_iter().map(|c| &**c).collect();
        self.knockout_opacities(&elements).iter().any(Option::is_some) || self.holds_blend(&elements)
    }

    /// [`Self::blending_knockout`] for clip group `n` with the clipped art `rest` and the `fill` of its
    /// clipping path. SVG isolates `n` for its clipping path. Import lets the blend modes in it through to
    /// what `n` has below it ([`MIXES`]), so its elements blend again once the file is imported.
    fn clip_blending(&mut self, n: &Node, rest: &[Arc<Node>], fill: Option<&Arc<Node>>, isolated: bool, on_import: bool) -> Option<BlendingKnockout> {
        let on_import = on_import || !(isolated || n.isolate || self.over_nothing());
        let fill = fill.filter(|fill| self.knocks_out_fill(n, fill, rest));
        self.blending_knockout(n, rest, fill, isolated, on_import)
    }

    /// How the `children` of group `n` are written when it is a knockout group that isn't isolated
    /// and something in it blends: the blend modes of its elements then reach the art below the group
    /// (<https://www.w3.org/TR/compositing-1/#mixblendmode>), and masks hide the elements under each
    /// one that blends. Those in a mask of their own put their blend mode on its group. `None` for
    /// other groups, for one that SVG isolates (in a group around it when `wrapped`), and where that
    /// would look different: an element that blends over others and is partly transparent, or one that
    /// blends under an element that hides it, when its blend mode can't go on its mask's group or it
    /// shares a mask with others.
    ///
    /// `on_import`: once the file is imported, the elements blend with what the group around `n` isolates
    /// them from ([`Writer::blends_on_import`]). The group then only needs this where import can't make it
    /// again from the marks on its elements ([`Self::marks_restore`]): import keeps the isolation of an
    /// unmarked group.
    ///
    /// `fill`: the fill of the clipping path when it is the lowest element ([`Self::clip_fill`]).
    fn blending_knockout(
        &mut self,
        n: &Node,
        children: &[Arc<Node>],
        fill: Option<&Arc<Node>>,
        wrapped: bool,
        on_import: bool,
    ) -> Option<BlendingKnockout> {
        let isolated = !on_import && (wrapped || n.isolate || self.over_nothing());
        let isolated = isolated || n.opacity < 1.0 || n.blend != BlendMode::Normal;
        if isolated || !n.knocks_out(self.knockout) || self.tiny() || !self.blends_in(n).written {
            return None;
        }
        let elements: Vec<&Arc<Node>> = fill.into_iter().chain(Node::knockout_elements(children)).collect();
        if elements.iter().any(|c| c.knockout_outline().is_some()) {
            return None;
        }
        // What `blends_of` finds needs no other search, and an element without any holds no other
        // group that blends: the art of each is searched for symbols, brushes and inline art once.
        // Blend modes on art that paints nothing count: import would find them in a mask's group
        // around several elements, which has no mark.
        let inside = |c: &Arc<Node>| !c.isolate && (self.blends_of(c).written || self.holds_blend(&[c]));
        let blends: Vec<bool> = elements.iter().map(|c| !c.is_guide() && (c.blend != BlendMode::Normal || inside(c))).collect();
        let all: Vec<&Node> = elements.iter().map(|c| &***c).collect();
        if on_import && self.marks_restore(n, &all) {
            return None;
        }
        let opacities = self.knockout_opacities(&all);
        let plan = self.knockout_plan(&all, &blends, opacities)?;
        let enclosing = std::mem::replace(&mut self.knockout, true);
        let mut lifted: Vec<Option<Lifted>> = Vec::with_capacity(all.len());
        let mut fits = true;
        for ((c, own), blends) in all.iter().zip(&plan.own).zip(&blends) {
            // An element with an opacity mask puts its blend mode on that mask's group.
            let masked = c.extras().mask.as_deref().is_some_and(|m| !m.disabled);
            let isolated = *blends && (own.is_some() || (svg_isolates(c) && !masked));
            lifted.push(isolated.then(|| {
                let mut l = self.lifted(c);
                fits &= l.blend != BlendMode::Normal || own.is_none();
                if own.is_none() {
                    l.node.blend = l.blend;
                }
                l
            }));
        }
        self.knockout = enclosing;
        fits.then_some(BlendingKnockout { plan, lifted })
    }

    /// Whether import makes knockout group `n` again from the marks on its elements `all`
    /// ([`Self::mark_knockout`]) when its elements are written as an isolated group's. One that knocks out
    /// only because an unmarked group around it does has no marks unless an element over another blends.
    fn marks_restore(&self, n: &Node, all: &[&Node]) -> bool {
        let unmarked = n.knockout == Knockout::Neutral && !self.knockout_restores && !all.get(1..).is_some_and(|above| self.holds_blend(above));
        !unmarked && !fills_its_clip(n) && self.restores_elements(all)
    }

    /// Writes `n` when it is a mesh-warped image whose pieces all blend in one way
    /// ([`Self::evenly_blended`]). Returns whether it was written.
    #[inline(never)]
    fn blended_pieces(&mut self, n: &Node) -> bool {
        let Some(blended) = self.evenly_blended(n) else { return false };
        self.node_body(&blended);
        true
    }

    /// The pieces of a mesh-warped image `n`, a knockout group that isn't isolated, with the blend mode
    /// that all of them have on the group and none on the pieces. Only the top piece of a knockout group
    /// shows at a point, so the group then blends with the art below it as its pieces do, and no light
    /// line shows between them. `None` for other objects, for pieces whose blend modes differ or can't be
    /// on the group ([`vectorcraft_effects::blends_with_its_group`]), and for a group with fills, strokes
    /// or effects. SVG with editor markers keeps each piece's blend mode.
    fn evenly_blended(&self, n: &Node) -> Option<Node> {
        let plain = matches!(n.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. })
            && n.blend == BlendMode::Normal
            && !n.isolate
            && n.knocks_out(self.knockout)
            && n.appearance.items.is_empty()
            && n.appearance.effects.is_empty();
        if !plain || self.opts.editor_markers || self.tiny() || self.over_nothing() {
            return None;
        }
        let children = n.children()?;
        let pieces = Node::knockout_elements(children);
        if pieces.len() < 2 || pieces.iter().any(|c| c.knocked_out_outline().is_none()) || !self.blends_in(n).written {
            return None;
        }
        let mut mode = None;
        let children = self.without_even_blend(children, &mut mode)?;
        let mode = mode.filter(|mode| pieces.iter().all(|c| vectorcraft_effects::blends_with_its_group(c, *mode)))?;
        let mut out = n.clone();
        out.blend = mode;
        *out.children_mut()? = children;
        Some(out)
    }

    /// `children` with the blend mode `mode` taken out of each element of the knockout group they make
    /// ([`Self::lifted`]). The first element sets the mode. `None` when another one has a different mode or
    /// keeps a blend mode inside it.
    fn without_even_blend(&self, children: &[Arc<Node>], mode: &mut Option<BlendMode>) -> Option<Vec<Arc<Node>>> {
        let plain = |c: &Arc<Node>| {
            if !c.visible || c.is_ruler_guide() {
                return Some(c.clone());
            }
            if let Some(members) = c.children().filter(|_| c.passes_knockout_through()) {
                let members = self.without_even_blend(members, mode)?;
                let mut group = Node::clone(c);
                *group.children_mut()? = members;
                return Some(Arc::new(group));
            }
            let Lifted { node, blend, lost, .. } = self.lifted(c);
            (!lost && *mode.get_or_insert(blend) == blend).then(|| Arc::new(node))
        };
        children.iter().map(plain).collect()
    }

    /// The `children` of the knockout group being written, over `fill` as its lowest element, as `plan`
    /// says.
    fn blending_children(&mut self, children: &[Arc<Node>], plan: &BlendingKnockout, fill: Option<ClipFill>) {
        let elements = Node::knockout_elements(children);
        let hidden = self.kept_hidden(children);
        let around = self.flattened(children, &hidden);
        if plan.lifted.iter().flatten().any(|l| l.lost) {
            self.warn_blends(KNOCKOUT_BLENDS);
        }
        let all: Vec<&Node> = fill.iter().map(|f| f.node).chain(elements.iter().map(|c| &***c)).collect();
        let masked = !plan.plan.below.is_empty() || plan.plan.own.iter().any(Option::is_some);
        self.knockout_restores = self.knockout_restores && self.restores_elements(&all);
        self.knockout_restores &= masked || !self.knockout_unrestored || all.get(1..).is_some_and(|above| self.holds_blend(above));
        self.mark_knockout();
        if masked || plan.lifted.iter().any(Option::is_some) {
            self.masked_elements(&all, (&around, hidden), &plan.plan, &plan.lifted, false, fill);
        } else {
            self.plain_elements(&elements, &around, hidden, false, fill);
        }
    }

    /// Whether import can make the elements `all` of a knockout group again.
    fn restores_elements(&self, all: &[&Node]) -> bool {
        let min_extent = 2.0 * 10_f64.powi(-i32::from(self.decimals));
        !all.is_empty() && all.iter().all(|c| knockout_import(self, c, min_extent).0)
    }

    /// Children of the group being written. SVG has no knockout groups: in one, the elements below
    /// an element that paints less than its knockout shape are drawn through masks that hide them
    /// under it ([`Self::knockout_plan`]), and an element that paints as its shape is drawn over
    /// them. The masks share one copy of each element's knockout shape. A group whose masks would
    /// hold more than [`MAX_KNOCKOUT_MASK_SHAPES`] shapes is written as a plain group, with a
    /// warning. Hidden members that the options keep are written in their place and knock out
    /// nothing.
    pub(super) fn children(&mut self, children: &[Arc<Node>]) {
        self.children_over(children, None);
    }

    /// [`Self::children`] over `fill`, the fill of the clipping path they are in, as the lowest
    /// element of the knockout group. When the masks that would hide it can't be written, the fill
    /// shows through the elements, with a warning.
    fn children_over(&mut self, children: &[Arc<Node>], fill: Option<ClipFill>) {
        if self.knockout && self.tiny() {
            self.warn(TINY_MASKS);
        }
        if !self.knockout || self.tiny() {
            if let Some(fill) = fill {
                self.clip_part(fill.node, fill.shared);
            }
            // Without knockout masks, a wider overlap of partly transparent pieces would show.
            let pieces = if self.knockout { self.page_pieces(&children.iter().collect::<Vec<_>>()) } else { None };
            let children = pieces.as_ref().filter(|pieces| pieces.unread.is_some()).map_or(children, |pieces| pieces.wide.as_slice());
            for c in children {
                self.node(c);
            }
            return;
        }
        let elements = Node::knockout_elements(children);
        let mut hidden = self.kept_hidden(children);
        let around = self.flattened(children, &hidden);
        if let Some(pieces) = self.page_pieces(&elements) {
            self.knockout_restores = false;
            let over_fill = fill.is_some();
            if let Some(fill) = fill {
                self.fill_under_image(fill, &pieces);
            }
            if pieces.show_through {
                return self.warp_pieces(&elements, &pieces.wide, &around, hidden, over_fill);
            }
            let mut open = vec![];
            for (i, (c, around)) in pieces.wide.iter().zip(&around).enumerate() {
                self.hidden_up_to(&mut hidden, i, &mut open);
                self.member(around, &mut open, |w| w.knockout_element(c, over_fill || i > 0));
            }
            self.hidden_up_to(&mut hidden, elements.len(), &mut open);
            self.enter_groups(&mut open, &[]);
            return;
        }
        let all: Vec<&Node> = fill.iter().map(|f| f.node).chain(elements.iter().map(|c| &***c)).collect();
        // Blending in an element doesn't reach the elements below it: one drawn over them without
        // a mask is a group of its own when something in it can blend.
        let blends = all.get(1..).is_some_and(|above| self.holds_blend(above));
        self.knockout_restores = self.knockout_restores && self.restores_elements(&all);
        // Import puts what a marked page group holds in one layer. Without masks or isolated groups
        // around them, the layers of an unmarked one come back as they are.
        let page_layers = self.layer_nest == 0 && all.iter().any(|c| c.is_layer());
        // So does a group that knocks out only because an unmarked group around it does.
        let plain = (page_layers || self.knockout_unrestored) && !blends;
        // Drawing an element that paints as its knockout shape over those below knocks out as
        // much as the shape does.
        let opacities = self.knockout_opacities(&all);
        if opacities.iter().skip(1).all(Option::is_none) {
            self.knockout_restores &= !plain;
            self.mark_knockout();
            return self.plain_elements(&elements, &around, hidden, blends, fill);
        }
        let Some(plan) = self.knockout_plan(&all, &[], opacities) else {
            self.knockout_restores = false;
            // The elements can still fit in masks of their own.
            if let Some(fill) = fill {
                self.warn(KNOCKOUT_FILL);
                self.clip_part(fill.node, fill.shared);
                return self.children(children);
            }
            self.warn(KNOCKOUT_SIZE);
            return self.plain_elements(&elements, &around, hidden, false, None);
        };
        self.knockout_restores &= !plain || !plan.below.is_empty() || plan.own.iter().any(Option::is_some);
        self.mark_knockout();
        self.masked_elements(&all, (&around, hidden), &plan, &[], blends, fill);
    }

    /// The elements `all` of a knockout group and its `hidden` members, through the masks of `plan`.
    /// `lifted` holds, by element, what is written in its place ([`BlendingKnockout::lifted`]), and
    /// `around` what the flattened groups give it ([`Self::flattened`]). `blends`: whether an element
    /// over another without a mask can blend and is to be written in an isolated group
    /// ([`Self::knockout_element`]). `fill` is the lowest element when it is the fill of a clipping
    /// path; `around` and the numbers in `hidden` don't count it. A flattened group goes around each mask
    /// around lower elements that has only its members in it. One with members in such a mask and above
    /// it that does not go around it is written in parts, one inside each such mask and one above them.
    fn masked_elements<'n>(
        &mut self,
        all: &[&Node],
        (around, mut hidden): (&[Flattened<'n>], VecDeque<HiddenMember<'n>>),
        plan: &KnockoutPlan,
        lifted: &[Option<Lifted>],
        blends: bool,
        mut fill: Option<ClipFill>,
    ) {
        let fills = usize::from(fill.is_some());
        // The flattened groups that go around each mask around lower elements, the widest mask first.
        let outside: Vec<_> = plan.below.iter().map(|(count, _)| if fills == 0 { groups_around(around, &hidden, *count) } else { vec![] }).collect();
        let none = Flattened::default();
        let around = |i: usize| i.checked_sub(fills).and_then(|i| around.get(i)).unwrap_or(&none);
        hidden.iter_mut().for_each(|(below, _, _)| *below += fills);
        let lifted = |i: usize| lifted.get(i).and_then(Option::as_ref);
        // Is element `i` in a group of its own that isolates it?
        let wrapped = |i: usize| plan.own[i].is_some() && lifted(i).is_some();
        // The elements are written first, in paint order, so that each shape copies an element
        // with the symbol art count the element itself was written with
        // (`Self::symbol_nodes`): an instance left out of an element is left out of its shape.
        let outer = self.knockout_levels;
        let levels = |i: usize| plan.below.iter().filter(|(count, _)| i < *count).count();
        // The masks of the elements, then those around the elements below a run.
        let planned = || plan.own.iter().map(Option::as_ref).chain(plan.below.iter().map(|(_, m)| Some(m)));
        let shaped: HashSet<usize> = planned().flatten().flat_map(|m| &m.groups).flat_map(|(_, shapes)| shapes).copied().collect();
        let mut written = Vec::with_capacity(all.len());
        for (i, (c, own)) in all.iter().zip(&plan.own).enumerate() {
            let (before, masks, copies) = (self.symbol_nodes, self.masks.written.len(), self.masks.copies);
            self.knockout_levels = outer + levels(i);
            let around = around(i);
            let depth = self.depth + around.groups.len() + levels(i) + usize::from(own.is_some());
            let c = lifted(i).map_or(*c, |l| &l.node);
            self.wrapped = wrapped(i);
            // A shape that repeats this group takes the masks written with it, and none of the
            // group's own shapes are written again.
            let shapes = usize::from(shaped.contains(&i) && self.masks.copies_again.is_none());
            self.masks.shapes += shapes;
            let body = self.detached(depth, |w| match fill.take() {
                Some(fill) => w.clip_part(c, fill.shared),
                None => w.with_flattened(around, |w| w.knockout_element(c, i > 0 && own.is_none() && blends)),
            });
            self.masks.shapes -= shapes;
            written.push((before, body, masks..self.masks.written.len(), self.masks.copies - copies));
        }
        self.knockout_levels = outer;
        // Each mask covers what the group's elements paint.
        let region = self.region_attrs(all);
        let masks = MaskLog::masks(self, Masked::Knockout { elements: all.len(), region: region.clone() }, |w| {
            let after = w.symbol_nodes;
            let mut shapes: Vec<Option<String>> = vec![None; all.len()];
            for &j in planned().flatten().flat_map(|m| &m.groups).flat_map(|(_, shapes)| shapes) {
                if shapes[j].is_none() {
                    let (before, _, masks, copies) = &written[j];
                    (w.symbol_nodes, w.knockout_levels) = (*before, outer + levels(j));
                    let masks = w.masks.written.get(masks.clone()).unwrap_or_default().iter().cloned().collect();
                    shapes[j] = Some(w.knockout_shape(all[j], wrapped(j), masks, *copies));
                }
            }
            (w.symbol_nodes, w.knockout_levels) = (after, outer);
            planned().map(|mask| mask.map(|m| w.knockout_mask(m, &shapes, &region))).collect()
        });
        let (own, below) = masks.ids.split_at(all.len().min(masks.ids.len()));
        let mut groups = vec![];
        let mut open = Vec::with_capacity(plan.below.len());
        for (((count, _), mid), outside) in plan.below.iter().zip(below.iter().flatten()).zip(&outside) {
            self.enter_groups(&mut groups, outside);
            self.line(&format!("<g mask=\"url(#{mid})\">"));
            self.depth += 1;
            if let Some(c) = all.iter().take(*count).find(|c| self.holds_raster(c)) {
                self.spanning_rect(c, &region);
            }
            open.push((*count, outside));
        }
        for (i, ((c, mid), (_, body, ..))) in all.iter().zip(own).zip(written).enumerate() {
            while let Some((_, outside)) = open.pop_if(|(count, _)| *count == i) {
                if common_groups(&groups, next_groups(&hidden, i, around(i))) > outside.len() {
                    self.warn(SPLIT_GROUP);
                }
                self.enter_groups(&mut groups, outside);
                self.depth -= 1;
                self.line("</g>");
            }
            // The masks still open are also around the hidden members written here.
            self.knockout_levels = outer + open.len();
            self.hidden_up_to(&mut hidden, i, &mut groups);
            self.knockout_levels = outer;
            self.enter_groups(&mut groups, &around(i).groups);
            let Some(mid) = mid else {
                self.body.push_str(&body);
                continue;
            };
            let blend = lifted(i).map(|l| self.lifted_attrs(l.blend, l.mixes)).unwrap_or_default();
            self.line(&format!("<g mask=\"url(#{mid})\"{blend}>"));
            // An element that paints past its shapes starts its mask group with a spanning
            // rectangle (`Self::spanning_rect`).
            self.depth += 1;
            self.spanning_rect(c, &region);
            self.depth -= 1;
            self.body.push_str(&body);
            self.line("</g>");
        }
        self.hidden_up_to(&mut hidden, all.len(), &mut groups);
        self.enter_groups(&mut groups, &[]);
    }

    /// Marks the group being written with [`super::KNOCKOUT`] when import can restore its knockout
    /// from its elements. Its start tag is the last thing written.
    fn mark_knockout(&mut self) {
        let tag = self.body.trim_end();
        if self.knockout_restores && tag.ends_with('>') {
            let at = tag.len() - 1;
            self.body.insert_str(at, &KnockoutMark::Group { isolate: self.knockout_isolates }.attr());
            self.marked_knockouts = true;
        }
    }

    /// The hidden members of a knockout group made of `children` that the options keep, bottom
    /// first, each with the number of the group's elements ([`Node::knockout_elements`]) below it
    /// and what the flattened groups around it give it.
    fn kept_hidden<'n>(&self, children: &'n [Arc<Node>]) -> VecDeque<HiddenMember<'n>> {
        fn push<'n>(w: &Writer<'_>, children: &'n [Arc<Node>], around: &Flattened<'n>, elements: &mut usize, out: &mut VecDeque<HiddenMember<'n>>) {
            for c in children.iter().filter(|c| !c.is_ruler_guide()) {
                match c.children() {
                    _ if !c.visible => {
                        let mut around = around.clone();
                        around.url = around.url.filter(|_| !w.writes_nothing(c));
                        out.push_back((*elements, c, around));
                    }
                    Some(ch) if c.passes_knockout_through() => push(w, ch, &w.flattened_in(c, around), elements, out),
                    _ => *elements += 1,
                }
            }
        }
        let mut out = VecDeque::new();
        if self.opts.hidden_layers {
            push(self, children, &Flattened::default(), &mut 0, &mut out);
        }
        out
    }

    /// Writes the members from `hidden` ([`Self::kept_hidden`]) that have at most `elements`
    /// elements below them, and takes them out of it. `open` as in [`Self::enter_groups`].
    fn hidden_up_to<'n>(&mut self, hidden: &mut VecDeque<HiddenMember<'n>>, elements: usize, open: &mut Vec<HeldGroup<'n>>) {
        while let Some((_, n, around)) = hidden.pop_front_if(|(below, _, _)| *below <= elements) {
            self.member(&around, open, |w| w.node(n));
        }
    }

    /// Closes the flattened groups in `open` that are not in `groups`, and opens the others of
    /// `groups`: `open` then is `groups`. When import restores the knockout group around them, each has
    /// the mark that keeps its members elements of that group.
    fn enter_groups<'n>(&mut self, open: &mut Vec<HeldGroup<'n>>, groups: &[HeldGroup<'n>]) {
        let common = common_groups(open, groups);
        for group in open.drain(common..) {
            self.layer_nest -= usize::from(group.node.is_layer());
            self.depth -= 1;
            self.line("</g>");
        }
        for group in groups.iter().skip(common) {
            self.layer_nest += usize::from(group.node.is_layer());
            let id = self.id_attr(group.node);
            let mark = if self.knockout_restores { KnockoutMark::Neutral.attr() } else { String::new() };
            self.line(&format!("<g{id}{mark}>"));
            self.depth += 1;
            open.push(*group);
        }
    }

    /// Writes a member of a knockout group in the flattened groups `around` it. `open` as in
    /// [`Self::enter_groups`].
    fn member<'n>(&mut self, around: &Flattened<'n>, open: &mut Vec<HeldGroup<'n>>, write: impl FnOnce(&mut Self)) {
        self.enter_groups(open, &around.groups);
        self.with_flattened(around, write);
    }

    /// The `elements` of a knockout group, with what the flattened groups `around` each give it
    /// ([`Self::flattened`]), and its `hidden` members, in order and without masks, over `fill`.
    /// `blends`: whether an element over another can blend ([`Self::knockout_element`]).
    fn plain_elements<'n>(
        &mut self,
        elements: &[&Arc<Node>],
        around: &[Flattened<'n>],
        mut hidden: VecDeque<HiddenMember<'n>>,
        blends: bool,
        fill: Option<ClipFill>,
    ) {
        let over_fill = fill.is_some();
        if let Some(fill) = fill {
            self.clip_part(fill.node, fill.shared);
        }
        let mut open = vec![];
        for (i, (c, around)) in elements.iter().zip(around).enumerate() {
            self.hidden_up_to(&mut hidden, i, &mut open);
            self.member(around, &mut open, |w| w.knockout_element(c, (over_fill || i > 0) && blends));
        }
        self.hidden_up_to(&mut hidden, elements.len(), &mut open);
        self.enter_groups(&mut open, &[]);
    }

    /// Element `c` of a knockout group. With `blends`, it is written in an isolated group of its
    /// own when something in it can blend with the art below it ([`Self::holds_blend`]).
    fn knockout_element(&mut self, c: &Node, blends: bool) {
        if !(blends && self.holds_blend(&[c])) {
            return self.node(c);
        }
        let a = self.attrs(&vec![("isolation", "isolate".into())]);
        let data = if self.knockout_restores { KnockoutMark::Element.attr() } else { String::new() };
        self.line(&format!("<g{a}{data}>"));
        self.depth += 1;
        self.node(c);
        self.depth -= 1;
        self.line("</g>");
    }

    /// The opacity of each knockout element. Mesh-warped image pieces that can show what is below
    /// them keep their knockout opacity. Pieces that cover their whole knockout shape need no mask.
    fn knockout_opacities(&self, elements: &[&Node]) -> Vec<Option<f32>> {
        let pieces: Vec<&Node> = elements.iter().copied().filter(|c| c.knockout_outline().is_some()).collect();
        let unread = if pieces.is_empty() { None } else { vectorcraft_effects::unread_warp_pieces(self.doc, &pieces, None, self.links_images()) };
        let mut unread = unread.into_iter().flatten();
        elements.iter().map(|c| if c.knockout_outline().is_some() && unread.next() == Some(false) { None } else { knockout_opacity(c) }).collect()
    }

    /// Whether linked images are written as links to their files.
    fn links_images(&self) -> bool {
        self.opts.images == crate::ImageMode::Link
    }

    /// The masks of the elements of a knockout group. From the top down, the elements that paint
    /// as their knockout shapes are in no masks, and neighbors drawn at one opacity
    /// ([`knockout_opacity`]) form a run: each is masked by those above it in the run, and one
    /// mask of the run goes around all the elements below it when they overlap the run. An element
    /// with an opaque shape ([`Self::opaque_shape`]) fits in a run of any opacity, since a mask
    /// hides all the art under it at each one, and so does an element that paints as its shape
    /// where no shape above it in the run is partly transparent. Past [`MAX_KNOCKOUT_LEVELS`] of
    /// the masks around lower elements, with the ones around the group, a run that overlaps an
    /// element below it merges with the elements left into one run masked by 1 − their
    /// shapes, which hides too much where a shape is partly transparent, with a warning. A mask
    /// holds the shapes of the elements whose painted boxes overlap what it covers (all of them
    /// when a box can't be told). An element's own mask leaves out a piece of a mesh-warped image that
    /// covers that element with opaque pixels ([`vectorcraft_effects::ElementSeams`]). `None` when
    /// there are more than [`MAX_MASKED_ELEMENTS`] elements or the masks would hold more than
    /// [`MAX_KNOCKOUT_MASK_SHAPES`] shapes.
    ///
    /// `blends` tells which elements blend with the art below the group, or is empty when none is
    /// written so. Such an element hides all the art under it, so its shape must be opaque where it
    /// overlaps lower elements, and it takes no mask around several elements, which would isolate it.
    /// `None` when the group can't be written that way. `opacities` are those of the elements
    /// ([`Self::knockout_opacities`]).
    fn knockout_plan(&mut self, elements: &[&Node], blends: &[bool], mut opacities: Vec<Option<f32>>) -> Option<KnockoutPlan> {
        if elements.len() > MAX_MASKED_ELEMENTS {
            return None;
        }
        let boxes = self.paint_boxes(elements);
        let overlap = |i: usize, j: usize| match (boxes[i], boxes[j]) {
            (Some(None), _) | (_, Some(None)) => false,
            (Some(Some(a)), Some(Some(b))) => a.x0 <= b.x1 + 2.0 && b.x0 <= a.x1 + 2.0 && a.y0 <= b.y1 + 2.0 && b.y0 <= a.y1 + 2.0,
            _ => true,
        };
        for (i, o) in opacities.iter_mut().enumerate().filter(|(i, _)| blends.get(*i) == Some(&true)) {
            *o = (0..i).any(|j| overlap(i, j)).then_some(0.0);
        }
        let images = std::cell::RefCell::default();
        let partial: Vec<bool> = elements.iter().zip(&opacities).map(|(c, o)| o.is_some() && !self.opaque_shape(c, &images)).collect();
        if partial.iter().zip(blends).any(|(partial, blends)| *partial && *blends) {
            return None;
        }
        let seams = vectorcraft_effects::ElementSeams::new(self.doc, elements, None, self.links_images(), false);
        // Where the mask of element `k` leaves part of both pieces, the lower one shows through `j`. A
        // third piece does that along its edge only, while a held `j` leaves a light line along its own.
        let fades = |j: usize, k: usize| partial[k] && elements[k].knocked_out_outline().is_none() && overlap(j, k);
        let mut held = 0usize;
        // The mask over `below` of the elements `above` in its run, or of `all` of them merged. The
        // shapes are grouped by opacity. Past the filter limit, the partly transparent shapes
        // share their one opacity and the opaque shapes share the lowest of theirs, which hides
        // the most along their antialiased edges.
        let mut mask = |below: std::ops::Range<usize>, above: std::ops::Range<usize>, all: bool| {
            let mut shapes: Vec<usize> = above.filter(|&j| (all || opacities[j].is_some()) && below.clone().any(|i| overlap(i, j))).collect();
            if !all && below.len() == 1 {
                shapes = seams.masking(below.start, shapes, |j| blends.get(j) == Some(&true), fades);
            }
            held = held.checked_add(shapes.len()).filter(|&s| s <= MAX_KNOCKOUT_MASK_SHAPES)?;
            let groups: Vec<(f32, Vec<usize>)> = if all {
                vec![(0.0, shapes)]
            } else {
                let mut groups: Vec<(f32, Vec<usize>)> = Vec::new();
                for &j in &shapes {
                    let opacity = opacities[j]?;
                    if let Some((_, members)) = groups.iter_mut().find(|(o, _)| *o == opacity) {
                        members.push(j);
                    } else {
                        groups.push((opacity, vec![j]));
                        if groups.len() > MAX_KNOCKOUT_FILTERS {
                            break;
                        }
                    }
                }
                if groups.len() > MAX_KNOCKOUT_FILTERS {
                    let (clear, solid): (Vec<usize>, Vec<usize>) = shapes.into_iter().partition(|&j| partial[j]);
                    let lowest = |g: Vec<usize>| (g.iter().filter_map(|&j| opacities[j]).fold(1.0, f32::min), g);
                    vec![lowest(clear), lowest(solid)]
                } else {
                    groups
                }
            };
            let groups: Vec<_> = groups.into_iter().filter(|(_, shapes)| !shapes.is_empty()).collect();
            Some((!groups.is_empty()).then_some(KnockoutMask { groups }))
        };
        let mut plan = KnockoutPlan { own: elements.iter().map(|_| None).collect(), below: vec![] };
        let mut merged = false;
        let mut end = elements.len();
        while end > 0 {
            if opacities[end - 1].is_none() {
                end -= 1;
                continue;
            }
            // The run may reach down to `start`, `masked` is its lowest element that others are
            // masked by, and `shared` is the opacity of its partly transparent shapes.
            let (mut start, mut masked, mut shared) = (end, end, None);
            for (i, o) in opacities[..end].iter().enumerate().rev() {
                match *o {
                    None if shared.is_some() => break,
                    None => {}
                    Some(o) if partial[i] => {
                        if shared.is_some_and(|s: f32| s != o) {
                            break;
                        }
                        (shared, masked) = (Some(o), i);
                    }
                    Some(_) => masked = i,
                }
                start = i;
            }
            let full = self.knockout_levels + plan.below.len() >= MAX_KNOCKOUT_LEVELS;
            let nests = |start: usize| (start..end).any(|j| opacities[j].is_some() && (0..start).any(|i| overlap(i, j)));
            // Elements at the bottom of the run that need no masks of their own share the one
            // around the lower elements, unless that would be a level too many or one of them blends.
            let apart = blends.get(start..masked).is_some_and(|b| b.contains(&true));
            let (start, all) = if !apart && (!full || !nests(masked)) {
                (masked, false)
            } else if apart && !full || !nests(start) {
                (start, false)
            } else if !blends.is_empty() {
                return None;
            } else {
                merged = true;
                (0, true)
            };
            for (i, own) in plan.own.iter_mut().enumerate().take(end).skip(start) {
                *own = mask(i..i + 1, i + 1..end, all)?;
            }
            if let Some(m) = mask(0..start, start..end, all)? {
                if blends.iter().take(start).any(|b| *b) {
                    return None;
                }
                plan.below.push((start, m));
            }
            end = start;
        }
        if merged {
            self.warn(KNOCKOUT_LEVELS);
        }
        Some(plan)
    }

    /// Whether the knockout shape of `c`, an element drawn at a [`knockout_opacity`], is opaque
    /// wherever it paints: nothing in it is translucent, has an effect that paints, or is art that
    /// can be partly transparent, such as a pattern or a brush. Hidden art in `c` paints nothing,
    /// so it doesn't count, whether the options keep it or not. `images` keeps, by key, whether
    /// each of the document's images looked at can have transparent pixels.
    fn opaque_shape(&self, c: &Node, images: &std::cell::RefCell<HashMap<String, bool>>) -> bool {
        let clear = |e: &[vectorcraft_doc::Effect]| e.iter().any(|e| e.visible && !vectorcraft_effects::is_geometry_only(&e.id));
        let see_through = |p: &Paint| match p {
            Paint::None | Paint::Solid { .. } => false,
            Paint::Gradient(g) => {
                g.gradient.stops.iter().any(|s| s.opacity < 1.0) || g.freeform.iter().flat_map(|f| &f.points).any(|p| p.opacity < 1.0)
            }
            Paint::Pattern { .. } => true,
        };
        let paints_through = |p: &Paint, opacity: f32| see_through(p) || (opacity < 1.0 && !p.is_none());
        let see_through_style = |st: &vectorcraft_doc::CharStyle| {
            paints_through(&st.fill, st.fill_opacity) || (st.has_stroke() && paints_through(&st.stroke, st.stroke_opacity))
        };
        let translucent = |n: &Node| {
            let kind = match &n.kind {
                NodeKind::Text(t) => t.runs.iter().any(|r| r.inline.is_some() || see_through_style(&r.style)),
                NodeKind::Image(im) => {
                    let e = n.extras();
                    // An image that can't be read here can be partly transparent where the file is
                    // drawn, except a JPEG, which has no alpha. So can a linked file that shows a
                    // stand-in here.
                    let stand_in = || self.links_images() && vectorcraft_effects::shows_linked_stand_in(self.doc, im);
                    let faded = |b: &vectorcraft_doc::ImageBlob| {
                        b.mime != "image/jpeg" && b.alpha().is_none_or(|(_, _, alpha)| alpha.iter().any(|&a| a < 255))
                    };
                    let pixels = || match &im.pixels {
                        Some(b) => faded(b),
                        None => *images.borrow_mut().entry(im.key.clone()).or_insert_with(|| self.doc.images.get(&im.key).is_none_or(faded)),
                    };
                    e.color_mask.is_some() || e.colorize.is_some() || stand_in() || pixels()
                }
                _ => false,
            };
            kind || n.opacity < 1.0
                || n.extras().mask.as_deref().is_some_and(|m| !m.disabled)
                || node_appearances(n).any(|ap| {
                    clear(&ap.effects)
                        || ap.items.iter().filter(|i| item_paints(i)).any(|i| {
                            i.opacity() < 1.0
                                || clear(i.effects())
                                || see_through(i.paint())
                                || matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some())
                        })
                })
        };
        c.knockout_outline().is_none() && !self.holds(&[&shape_art(c)], false, translucent)
    }

    /// One copy of the knockout shape of `c` in the definitions: `c` at full object opacity
    /// without its own mask, or the triangle of a piece of a mesh-warped image
    /// ([`vectorcraft_effects::knockout_silhouette`]). When opacity and masking define the shape,
    /// it uses the art as painted. `masks` are the ones `c` itself was written with, which the shape
    /// uses again, `copies` the copies of symbol art it was written with, which the shape repeats
    /// ([`MaskLog`]), and `wrapped` whether it was written so ([`Writer::wrapped`]). Returns its id.
    fn knockout_shape(&mut self, c: &Node, wrapped: bool, mut masks: VecDeque<std::sync::Arc<WrittenMasks>>, copies: usize) -> String {
        if !c.knockout_shape && c.extras().mask.as_deref().is_some_and(|m| !m.disabled) {
            // The object's own mask comes before those of the art in it and still counts toward the symbol budget.
            if let Some(mask) = masks.pop_front() {
                self.symbol_nodes = self.symbol_nodes.saturating_add(mask.nodes);
            }
        }
        let silhouette = if c.knockout_shape { None } else { vectorcraft_effects::knockout_silhouette(c, vectorcraft_doc::color::Color::BLACK) };
        let shape = silhouette.unwrap_or_else(|| shape_art(c));
        // `c` may be a knockout group that its own opacity or mask isolates. Its shape, without them,
        // is written as if it had them, so that the art in it uses the same masks.
        let isolated = !c.knockout_shape && (c.opacity < 1.0 || c.extras().mask.as_deref().is_some_and(|m| !m.disabled));
        let anonymous = std::mem::replace(&mut self.anonymous, true);
        let art = self.detached_picture(2, |w| {
            (w.masks.again, w.masks.copies_again) = (masks, Some(copies));
            w.wrapped = wrapped || isolated;
            w.node(&shape);
        });
        self.anonymous = anonymous;
        let id = self.fresh_id("knockout-art");
        self.def(1, &format!("<g id=\"{id}\">"));
        self.defs.push_str(&art);
        self.def(1, "</g>");
        id
    }

    /// The filter that paints the knockout shapes of elements drawn at `opacity` black for a mask
    /// over `region`. The masked art shows through the elements again when they are drawn over it,
    /// so a shape of alpha s hides s × (1 − opacity) ÷ (1 − opacity × s) of it: the elements then
    /// leave 1 − s of it.
    fn knockout_filter(&mut self, region: &str, opacity: f32) -> String {
        let key = format!("{region} {opacity}");
        if let Some(f) = self.knockout_filters.get(&key) {
            return f.clone();
        }
        let f = self.fresh_id("knockout-shape");
        self.def(1, &format!("<filter id=\"{f}\" filterUnits=\"userSpaceOnUse\" {region}>"));
        self.def(2, "<feColorMatrix type=\"matrix\" values=\"0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0\"/>");
        if opacity > 0.0 {
            let o = f64::from(opacity);
            let hidden = |step: u32| {
                let s = f64::from(step) / f64::from(KNOCKOUT_TABLE_STEPS);
                fmt_num(s * (1.0 - o) / (1.0 - o * s), 4)
            };
            let table: Vec<String> = (0..=KNOCKOUT_TABLE_STEPS).map(hidden).collect();
            self.def(2, &format!("<feComponentTransfer><feFuncA type=\"table\" tableValues=\"{}\"/></feComponentTransfer>", table.join(" ")));
        }
        self.def(1, "</filter>");
        self.knockout_filters.insert(key, f.clone());
        f
    }

    /// The mask `mask` of a knockout group: white, then its knockout shapes (their ids by element,
    /// in `shapes`; [`Self::knockout_shape`]) painted black ([`Self::knockout_filter`]). `region`
    /// is the attributes of the mask's region ([`Self::region_attrs`]). Returns the mask id.
    fn knockout_mask(&mut self, mask: &KnockoutMask, shapes: &[Option<String>], region: &str) -> String {
        let filters: Vec<String> = mask.groups.iter().map(|(opacity, _)| self.knockout_filter(region, *opacity)).collect();
        let mid = self.fresh_id("knockout");
        let data = if self.knockout_restores { format!(" {MASK_FLAGS}=\"knockout\"") } else { String::new() };
        self.def(1, &format!("<mask id=\"{mid}\" {MASK} {region}{data}>"));
        self.def(2, &format!("<rect {region} fill=\"white\"/>"));
        for ((_, group), filter) in mask.groups.iter().zip(filters) {
            self.def(2, &format!("<g filter=\"url(#{filter})\">"));
            for id in group.iter().filter_map(|&j| shapes[j].as_deref()) {
                self.def(3, &format!("<use xlink:href=\"#{id}\"/>"));
            }
            self.def(2, "</g>");
        }
        self.def(1, "</mask>");
        mid
    }

    /// `elements` as they are written when they are the pieces of a mesh-warped image. With
    /// [`super::ExportOptions::editor_markers`] the pieces stay as they are: that SVG holds the
    /// document's own shapes.
    fn page_pieces(&self, elements: &[&std::sync::Arc<Node>]) -> Option<PagePieces> {
        if elements.is_empty() || !elements.iter().all(|c| c.knockout_outline().is_some()) {
            return None;
        }
        let pieces: Vec<&Node> = elements.iter().map(|c| &***c).collect();
        let unread = vectorcraft_effects::unread_warp_pieces(self.doc, &pieces, None, self.links_images());
        let show_through = vectorcraft_effects::warp_pieces_show_through(&pieces, unread.as_deref());
        let placed = self.outer_xf * self.xf;
        let widen = |c: &Node| if self.opts.editor_markers { None } else { vectorcraft_effects::page_warp_piece(c, placed, show_through) };
        let wide = elements.iter().map(|c| widen(c).map_or_else(|| (*c).clone(), std::sync::Arc::new)).collect();
        Some(PagePieces { wide, unread, show_through })
    }

    /// The decimal places for the pieces of a bent image written in a user space that `placed` puts
    /// on the page. Enlarged, they keep the page's precision, or their overlap could be rounded
    /// away.
    pub(super) fn placed_decimals(&self, placed: Affine) -> u8 {
        let extra = (max_stretch(placed).log10() - 1e-9).ceil().clamp(0.0, 6.0) as u8;
        self.decimals.max(self.opts.decimals.saturating_add(extra))
    }

    /// The pieces of a mesh-warped image that can show each other through (`cut`, written as `wide`,
    /// with the flattened groups `around` them as in [`Self::plain_elements`]) as the elements of a knockout group
    /// ([`vectorcraft_effects::warp_pieces_show_through`]). Each piece is drawn through one mask of
    /// where the pieces above it that reach what it paints don't cover (their triangles,
    /// [`vectorcraft_effects::knockout_silhouette`], black over white): only neighbors overlap, so
    /// each mask holds a few triangles and no mask nests in another. A piece above that overlaps it
    /// only over opaque pixels ([`vectorcraft_effects::WarpSeams`], told from `cut`) is left out of
    /// its mask, and so is one that knocks out by its own alpha ([`Node::knocked_out_outline`]). A
    /// piece is isolated from the pieces below it, and from the fill when `over_fill` is true, by its
    /// mask or by [`Self::knockout_element`]. The `hidden` pieces ([`Self::kept_hidden`]) are written
    /// in their place.
    fn warp_pieces<'n>(
        &mut self,
        cut: &[&Arc<Node>],
        wide: &[Arc<Node>],
        around: &[Flattened<'n>],
        mut hidden: VecDeque<HiddenMember<'n>>,
        over_fill: bool,
    ) {
        let silhouettes: Vec<Option<Node>> = wide
            .iter()
            .map(|c| c.knocked_out_outline().and_then(|_| vectorcraft_effects::knockout_silhouette(c, vectorcraft_doc::color::Color::BLACK)))
            .collect();
        let last_silhouette = silhouettes.iter().rposition(Option::is_some);
        let silhouette_boxes: Vec<Option<Rect>> =
            wide.iter().zip(&silhouettes).map(|(c, shape)| shape.as_ref().and_then(|_| self.outline_box(c))).collect();
        let cut: Vec<&Node> = cut.iter().map(|c| &***c).collect();
        let drawn: Vec<&Node> = wide.iter().map(|c| &**c).collect();
        let boxes = self.paint_boxes(&drawn);
        let seams = vectorcraft_effects::WarpSeams::new(self.doc, &cut, self.links_images()).drawn_as(&drawn);
        // An opaque piece needs no mask of the pieces that cover their outlines, which are most of a mesh.
        let uncovered = silhouette_boxes.iter().enumerate().map(|(j, b)| b.filter(|_| !seams.covers_outline(j)));
        let over_opaque = vectorcraft_effects::PieceBoxes::new(uncovered, 2.0);
        let over_others = vectorcraft_effects::PieceBoxes::new(silhouette_boxes.iter().copied(), 2.0);
        let mut open = vec![];
        for (i, (c, around)) in wide.iter().zip(around).enumerate() {
            self.hidden_up_to(&mut hidden, i, &mut open);
            self.enter_groups(&mut open, &around.groups);
            let outlines = if seams.paints_opaque(i) { &over_opaque } else { &over_others };
            let near = if last_silhouette.is_some_and(|last| i < last) {
                // A piece whose box can't be told can reach any other.
                match boxes[i] {
                    Some(None) => Some(vec![]),
                    Some(Some(reach)) if reach.is_finite() => outlines.above(i, Some(reach)),
                    _ => outlines.above(i, None),
                }
            } else {
                Some(vec![])
            };
            let Some(near) = near else {
                self.warn(KNOCKOUT_WARP_PIECES);
                self.with_flattened(around, |w| w.knockout_element(c, over_fill || i > 0));
                continue;
            };
            let above: Vec<&Node> = near.into_iter().filter_map(|j| silhouettes[j].as_ref().filter(|_| seams.shows_through(i, j))).collect();
            if above.is_empty() {
                self.with_flattened(around, |w| w.knockout_element(c, over_fill || i > 0));
                continue;
            }
            let region = self.region_attrs(&[c]);
            let mid = self.silhouette_mask(&above, &region);
            self.line(&format!("<g mask=\"url(#{mid})\">"));
            self.depth += 1;
            self.with_flattened(around, |w| w.node(c));
            self.depth -= 1;
            self.line("</g>");
        }
        self.hidden_up_to(&mut hidden, wide.len(), &mut open);
        self.enter_groups(&mut open, &[]);
    }

    /// The mask over `region` ([`Self::region_attrs`]) that hides what is under the black
    /// `silhouettes` of the pieces of a mesh-warped image, black in any document. Returns its id.
    fn silhouette_mask(&mut self, silhouettes: &[&Node], region: &str) -> String {
        let anonymous = std::mem::replace(&mut self.anonymous, true);
        // As in an opacity mask, their black is not drawn in inks.
        let in_mask = std::mem::replace(&mut self.canvas_space.in_mask, true);
        let mask_images = self.canvas_space.mask_images;
        let art: Vec<String> = silhouettes.iter().map(|a| self.detached_picture(2, |w| w.node(a))).collect();
        self.canvas_space.mask_images = mask_images;
        self.canvas_space.in_mask = in_mask;
        self.anonymous = anonymous;
        let mid = self.fresh_id("knockout");
        self.def(1, &format!("<mask id=\"{mid}\" {MASK} {region}>"));
        self.def(2, &format!("<rect {region} fill=\"white\"/>"));
        for a in art {
            self.defs.push_str(&a);
        }
        self.def(1, "</mask>");
        mid
    }

    /// The fill of a clipping path under the `pieces` of a mesh-warped image. All of them hide the fill
    /// below them when the image is partly transparent, else those that may show it: their image's
    /// alpha is unknown or does not fill their outline, or they blend with what is below.
    fn fill_under_image(&mut self, fill: ClipFill, pieces: &PagePieces) {
        let PagePieces { wide, unread, .. } = pieces;
        let blends = self.holds_blend(&wide.iter().map(|c| &**c).collect::<Vec<_>>());
        let shows = |i: usize| unread.as_ref().is_none_or(|unread| unread.get(i).copied().unwrap_or(true));
        let masking: Vec<&Node> =
            wide.iter().enumerate().filter(|(i, c)| shows(*i) || (blends && self.blends_with_backdrop(c))).map(|(_, c)| &**c).collect();
        self.fill_under_pieces(fill, &masking);
    }

    /// The fill of a clipping path under the `pieces` of a mesh-warped image that is, or can be,
    /// partly transparent. They knock out their whole triangles ([`Self::warp_pieces`]). One whose
    /// opacity defines its knockout shape knocks out as much as it covers. The fill is written
    /// without a mask, with a warning, when too many silhouettes can reach it.
    fn fill_under_pieces(&mut self, fill: ClipFill, pieces: &[&Node]) {
        let reach = self.paint_boxes(&[fill.node])[0].flatten().filter(|b| b.is_finite()).map(|b| b.inflate(2.0, 2.0));
        let overlaps =
            |c: &Node| reach.is_none_or(|a| self.outline_box(c).is_none_or(|b| a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1));
        let candidates: Vec<&Node> = pieces.iter().copied().filter(|c| !c.knockout_shape && overlaps(c)).take(MAX_KNOCKOUT_MASK_SHAPES + 1).collect();
        if candidates.len() > MAX_KNOCKOUT_MASK_SHAPES {
            self.warn(KNOCKOUT_FILL);
            return self.clip_part(fill.node, fill.shared);
        }
        let silhouettes: Vec<Node> =
            candidates.into_iter().filter_map(|c| vectorcraft_effects::knockout_silhouette(c, vectorcraft_doc::color::Color::BLACK)).collect();
        if silhouettes.is_empty() {
            return self.clip_part(fill.node, fill.shared);
        }
        let region = self.region_attrs(&[fill.node]);
        let mid = self.silhouette_mask(&silhouettes.iter().collect::<Vec<_>>(), &region);
        self.line(&format!("<g mask=\"url(#{mid})\">"));
        self.depth += 1;
        self.spanning_rect(fill.node, &region);
        self.clip_part(fill.node, fill.shared);
        self.depth -= 1;
        self.line("</g>");
    }

    /// An object, inside `<a>` when it links to a URL (Attributes panel).
    pub(super) fn node(&mut self, n: &Node) {
        // Guides are not written, not even as a link.
        if n.is_ruler_guide() {
            return;
        }
        if self.limit.is_some_and(|limit| self.body.len() + self.defs.len() > limit) {
            self.stopped = true;
            return;
        }
        // What paints nothing beside the one member a group paints leaves `wrapped` to that one
        // ([`sole_member`]).
        let kept = paints_nothing(n).then_some((self.wrapped, self.blends_on_import));
        // What is in an isolated object blends with nothing around it, in the file and on import.
        self.blends_on_import &= !n.isolate && n.opacity >= 1.0 && n.blend == BlendMode::Normal;
        let (hidden, lowest) = (self.hidden, self.lowest);
        self.hidden |= !n.visible || n.is_guide() || n.opacity <= 0.0;
        let layer = usize::from(n.is_layer());
        self.layer_nest += layer;
        // A link of the object's own wins over the one passed on by the group or layer around it.
        let passed = self.links.passed.take();
        let linkable = (n.visible || self.opts.hidden_layers) && !self.writes_nothing(n) && !self.anonymous;
        let own = self.own_link(n);
        if let Some(url) = own {
            self.links.find(url);
        }
        match own.or(passed.as_deref().filter(|_| linkable)) {
            Some(url) => self.linked(n, url, own.is_some()),
            None => self.node_body(n),
        }
        self.links.passed = passed;
        self.layer_nest -= layer;
        (self.hidden, self.lowest) = (hidden, lowest);
        if let Some(kept) = kept {
            (self.wrapped, self.blends_on_import) = kept;
        }
    }

    /// Whether `n` has no SVG output of its own, even when hidden objects are kept.
    /// Empty geometry, missing symbol instances and images with neither pixels nor a file to name
    /// qualify only without an enabled opacity mask or visible raster effect. A colorized image
    /// without pixels never names its file.
    fn writes_nothing(&self, n: &Node) -> bool {
        n.is_guide()
            || n.is_template()
            || (n.extras().mask.as_deref().is_none_or(|m| m.disabled)
                && !has_raster(&n.appearance.effects)
                && match &n.kind {
                    NodeKind::Path { path, .. } => path.is_empty(),
                    NodeKind::Compound { children, .. } => !children.iter().any(|c| c.visible && c.path_data().is_some_and(|p| !p.is_empty())),
                    NodeKind::SymbolInstance { symbol, .. } => self.symbol_lookup.symbol(symbol).is_none(),
                    NodeKind::Image(im) if !n.is_distorted_image() => self.image_has_no_source(n, im),
                    _ => false,
                })
    }

    /// Whether the image has no pixels or usable link to write.
    fn image_has_no_source(&self, n: &Node, im: &vectorcraft_doc::ImageObject) -> bool {
        let im = self.doc.shown_image(n, im);
        self.doc.image_blob(&im).is_none_or(|b| b.bytes.is_empty())
            && (im.link.is_none() || matches!(n.extras().colorize.as_deref(), Some(Paint::Solid { .. })))
    }

    /// The URL of `n` when it is written as a link. A hidden object that the options keep is written
    /// without its own, inside the link of the group or layer around it.
    fn own_link<'n>(&self, n: &'n Node) -> Option<&'n str> {
        n.url().filter(|_| n.visible && !self.writes_nothing(n) && !self.anonymous)
    }

    /// Object `n`, which links to `url`: its own link (`own`) or that of a group or layer around it.
    /// An `<a>` can't hold another one (<https://www.w3.org/TR/SVG2/linking.html#Links>), so where
    /// something in `n` links elsewhere, each object in `n` gets its own `<a>`: the innermost link is
    /// the one followed, as in PDF export. Inside an `<a>` already open around a symbol instance,
    /// placed file or other art written whole, that one is kept.
    fn linked(&mut self, n: &Node, url: &str, own: bool) {
        if let Some(open) = self.links.open.as_deref() {
            if own && open != url {
                self.warn(NESTED_LINKS);
            }
            return self.node_body(n);
        }
        if self.holds_other_link(n, url) {
            self.links.passed = Some(url.to_string());
            self.node_body(n);
            self.links.passed = None;
            return;
        }
        let start = self.body.len();
        let display = if n.visible { "" } else { " display=\"none\"" };
        self.line(&format!("<a xlink:href=\"{}\"{display}>", xml_attr_escape(url)));
        let art = self.body.len();
        self.links.open = Some(url.to_string());
        self.depth += 1;
        self.node_body(n);
        self.depth -= 1;
        self.links.open = None;
        // Remove the link wrapper if the object wrote nothing.
        if self.body.len() == art {
            self.body.truncate(start);
            return;
        }
        if !valid_xml_value(url) {
            self.warn("Link URLs containing invalid XML characters had those characters removed");
        }
        self.line("</a>");
    }

    /// Whether an object written in `n` links to something other than `url`. This skips objects that
    /// write nothing, art inside symbols and placed files, members of compound paths, and unpainted clips.
    fn holds_other_link(&self, n: &Node, url: &str) -> bool {
        if matches!(n.kind, NodeKind::Compound { .. }) || self.writes_nothing(n) {
            return false;
        }
        let clip_at = n.clipping_path_index();
        n.children().into_iter().flatten().enumerate().filter(|(_, c)| (c.visible || self.opts.hidden_layers) && !self.writes_nothing(c)).any(
            |(i, c)| {
                let other = self.own_link(c).is_some_and(|u| u != url);
                (other || self.holds_other_link(c, url)) && (clip_at != Some(i) || self.clip_regions.paints(c, self.opts.hidden_layers))
            },
        )
    }

    /// What the plain groups flattened by [`Node::knockout_elements`] give each element of a knockout
    /// group: the link of the innermost linked one, for an element without a link of its own, and the
    /// groups with attributes. Notes these links and those of the `hidden` members
    /// ([`Self::kept_hidden`]).
    fn flattened<'n>(&mut self, children: &'n [Arc<Node>], hidden: &VecDeque<HiddenMember<'n>>) -> Vec<Flattened<'n>> {
        fn push<'n>(w: &Writer<'_>, children: &'n [Arc<Node>], around: &Flattened<'n>, out: &mut Vec<Flattened<'n>>) {
            for c in children.iter().filter(|c| c.visible && !c.is_ruler_guide()) {
                match c.children() {
                    Some(ch) if c.passes_knockout_through() => push(w, ch, &w.flattened_in(c, around), out),
                    _ => {
                        let mut around = around.clone();
                        around.url = around.url.filter(|_| !w.writes_nothing(c) && c.url().is_none());
                        out.push(around);
                    }
                }
            }
        }
        let mut out = Vec::with_capacity(children.len());
        push(self, children, &Flattened::default(), &mut out);
        if self.anonymous {
            return out;
        }
        for url in out.iter().chain(hidden.iter().map(|(_, _, around)| around)).filter_map(|around| around.url) {
            self.links.find(url);
            if self.links.open.as_deref().is_some_and(|open| open != url) {
                self.warn(NESTED_LINKS);
            }
        }
        out
    }

    /// What `group`, a group that a knockout group flattens inside those of `around`, gives its members.
    /// Without identities in the file, no group is written for its attributes.
    fn flattened_in<'n>(&self, group: &'n Node, around: &Flattened<'n>) -> Flattened<'n> {
        let mut inner = around.clone();
        inner.url = group.url().or(around.url);
        if has_own_attributes(group) && !self.identity_hidden(group) {
            let shares_id = group.children().into_iter().flatten().any(|c| c.id == group.id);
            inner.groups.push(HeldGroup { node: group, shares_id });
        }
        inner
    }

    /// Writes a knockout group member with the link it inherits from a flattened group. The object ids
    /// that the groups `around` it share with their members identify those groups.
    fn with_flattened(&mut self, around: &Flattened<'_>, write: impl FnOnce(&mut Self)) {
        let mut shared = vec![];
        for group in around.groups.iter().filter(|group| group.shares_id) {
            if self.identified_elsewhere.insert(group.node.id) {
                shared.push(group.node.id);
            }
        }
        let passed = around.url.map(|url| self.links.passed.replace(url.to_string()));
        write(self);
        if let Some(passed) = passed {
            self.links.passed = passed;
        }
        for id in shared {
            self.identified_elsewhere.remove(&id);
        }
    }

    /// Group or layer `n` of `children`, which doesn't clip them. `isolated`: it has nothing below it
    /// ([`Writer::wrapped`]). `on_import`: what it blends with is back once the file is imported
    /// ([`Writer::blends_on_import`]).
    fn unclipped_group(&mut self, n: &Node, children: &[Arc<Node>], isolated: bool, on_import: bool) {
        let blending = self.blending_knockout(n, children, None, isolated, on_import);
        if blending.is_none() {
            self.warn_lost_blends(n, isolated);
        }
        let id = self.id_attr(n);
        let a = self.attrs(&self.group_props(n, blending.is_some()));
        self.line(&format!("<g{id}{a}>"));
        self.depth += 1;
        self.wrapped = blending.is_none() && member_over_nothing(n, isolated, &self.clip_regions);
        self.blends_on_import = self.wrapped && on_import && !n.knocks_out(self.knockout);
        // The elements of a knockout group don't blend with each other.
        self.lowest &= blending.is_some() || sole_member(n, &self.clip_regions).is_some();
        // A group's pieces can share its source id, as a type frame does with its effects wrapper.
        let shared_id = children.iter().any(|child| child.id == n.id) && self.identified_elsewhere.insert(n.id);
        self.group_children(n, children, blending.as_ref(), None);
        if shared_id {
            self.identified_elsewhere.remove(&n.id);
        }
        (self.wrapped, self.blends_on_import) = (false, false);
        self.depth -= 1;
        self.line("</g>");
    }

    /// The image `im` of `n`, which isn't distorted.
    fn image_node(&mut self, n: &Node, im: &vectorcraft_doc::ImageObject) {
        let shown = self.doc.shown_image(n, im);
        let im = &*shown;
        if let Some(Paint::Solid { color, swatch, .. }) = n.extras().colorize.as_deref()
            && let Some(blob) = self.doc.image_blob(im)
            && blob.gray_source().is_some()
        {
            self.colorized_image(n, im, *color, swatch.as_deref(), blob);
            return;
        }
        if matches!(n.extras().colorize.as_deref(), Some(Paint::Solid { .. })) && self.doc.image_blob(im).is_none_or(|b| b.bytes.is_empty()) {
            // Missing pixels cannot show the original file in place of a colorized image.
            self.warn(UNDECODED);
            return;
        }
        let id = self.id_attr(n);
        let m = self.matrix(self.xf * im.xf);
        let mut props = css::transparency(n);
        if n.extras().pixelated {
            props.push(("image-rendering", "pixelated".into()));
        }
        let a = self.attrs(&props);
        // A CMYK document draws every image's inks through its own profile.
        let embedded = n.extras().embedded_profile && self.doc.color_mode != vectorcraft_doc::ColorMode::Cmyk;
        let Some(ImageTag { name, size, aspect, href }) = self.placed_image_tag(im, embedded) else {
            // The image has neither pixels nor a file to name.
            self.warn(UNDECODED);
            return;
        };
        self.line(&format!("<{name}{id}{size} transform=\"{m}\"{aspect}{a} xlink:href=\"{href}\"/>"));
    }

    /// The compound path `n` as one shape of the paths its visible `children` have.
    fn compound_body(&mut self, n: &Node, children: &[Arc<Node>], rule: FillRule) {
        let paths: Vec<&PathData> = visible_compound_paths(children)
            .map(|(child, path)| {
                stroke::note_baked_lobe_fallback(child);
                path
            })
            .collect();
        if paths.is_empty() {
            return;
        }
        let d: Vec<String> = paths.iter().map(|p| self.path_d(p, self.xf)).collect();
        self.shape(n, &d.join(" "), None, &paths, rule, export_shape_bounds(n));
    }

    /// Write the path `n`.
    fn path_body(&mut self, n: &Node) {
        let NodeKind::Path { path, rule, live, clipping, .. } = &n.kind else { return };
        if path.is_empty() {
            return;
        }
        let xf = self.xf;
        let format_path = |writer: &Self| {
            #[cfg(test)]
            ART_PATH_FORMATS.with(|count| count.set(count.get() + 1));
            writer.path_d(path, xf)
        };
        let data = std::cell::OnceCell::new();
        let path_data = |writer: &Self| data.get_or_init(|| format_path(writer)).as_str();
        let dashed = n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.dash.as_ref().is_some_and(|d| d.is_dashed())));
        let editable = self.opts.editor_markers && live.is_none() && !clipping && n.appearance.effects.is_empty();
        // A native path shown in SVG Source must keep an editable d attribute.
        let basic = (!editable).then(|| self.basic_shape(path, xf, dashed)).flatten();
        let paint = ShapePaint { rule: *rule, bounds: export_shape_bounds(n), stroke_scale: None };
        self.shape_with_path_data(n, path_data, basic, &[path], paint);
    }

    pub(super) fn node_body(&mut self, n: &Node) {
        let in_mask = self.canvas_space.in_mask;
        // A knockout group can write the editing layer's children directly.
        self.canvas_space.in_mask = in_mask
            || self
                .doc
                .mask_edit
                .is_some_and(|edit| n.id == edit.layer || (self.knockout && self.doc.ancestry(n.id).is_some_and(|ids| ids.contains(&edit.layer))));
        let wrapped_layer = self.wrapped_layer;
        if n.is_layer() && (n.extras().mask.as_deref().is_some_and(|m| !m.disabled) || has_raster(&n.appearance.effects)) {
            self.wrapped_layer = Some(n.id);
        }
        self.write_node_body(n);
        self.wrapped_layer = wrapped_layer;
        self.canvas_space.in_mask = in_mask;
    }

    fn write_node_body(&mut self, n: &Node) {
        let isolated = std::mem::take(&mut self.wrapped);
        let on_import = std::mem::take(&mut self.blends_on_import);
        // Hidden layers and objects are left out, unless the options keep them (hidden). Template
        // layers never print.
        if !(n.visible || self.opts.hidden_layers) {
            return;
        }
        if !isolated && self.blended_pieces(n) {
            return;
        }
        stroke::note_baked_lobe_fallback(n);
        // As on the canvas, the mask applies to the object with its effects.
        if let Some(m) = n.extras().mask.as_deref()
            && !m.disabled
        {
            return self.masked(n, m, isolated, on_import);
        }
        if has_raster(&n.appearance.effects) {
            return self.filtered(n, isolated, on_import);
        }
        let lifted = self.with_sole_blend(n, isolated);
        let n = lifted.as_ref().unwrap_or(n);
        // A group gives its warnings as it is written, and so does a placed document, as a group.
        if is_leaf_that_blends(n) && svg_isolates(n) {
            self.warn_lost_blends(n, isolated);
        }
        self.warn_lost_item_blends(n, isolated);
        // Brush art can be over the object's other paint. Type writes its frame first ([`Self::text_node`]).
        self.lowest &= !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        match &n.kind {
            NodeKind::Layer { template: true, .. } => {}
            NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } => {
                self.unclipped_group(n, children, isolated, on_import);
            }
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                let Some((clip, rest)) = vectorcraft_doc::split_clipping_path(children) else { return };
                // The clipped members, bottom to top, wherever the clipping path sits among them.
                let rest: Vec<std::sync::Arc<Node>> = rest.cloned().collect();
                let (cid, has_region) = self.clip_path_def(clip);
                let id = self.id_attr(n);
                // The clipping path's fill paints behind the clipped art and its stroke over it,
                // outside the clip (the group then wraps both).
                let paint = clip.clip_paint_kept(self.opts.hidden_layers);
                let stroke = clip.strokes_over_clip(paint.stroke, || has_region);
                let (background, fill, stroke) = (paint.background.map(Arc::new), paint.fill.map(Arc::new), stroke.map(Arc::new));
                let blending = self.clip_blending(n, &rest, fill.as_ref(), isolated, on_import);
                let a = self.attrs(&self.group_props(n, blending.is_some()));
                self.warn_lost_blends(n, isolated);
                self.lowest &= sole_member(n, &self.clip_regions).is_some();
                let grouped = matches!(clip.kind, NodeKind::Group { .. }) && clip.clips_as_type();
                let (filled, drawn) = (self.identified_with(grouped, &[&fill]), self.identified_with(grouped, &[&fill, &stroke]));
                let mut shared = self.shared_masks_of([&background, &fill, &stroke].into_iter().flatten());
                let wrapped = background.is_some() || stroke.is_some();
                let mut wrapper = None;
                if wrapped {
                    self.line(&format!("<g{id}{a}>"));
                    wrapper = self.body.trim_end().len().checked_sub(1);
                    self.depth += 1;
                    if let Some(background) = &background {
                        // A single clipping object's background uses an identity wrapper when
                        // no character part owns its identity.
                        let owns_identity = !grouped && fill.is_none() && stroke.is_none();
                        if owns_identity {
                            let id = self.id_attr(clip);
                            self.line(&format!("<g{id}>"));
                            self.depth += 1;
                        }
                        let suppressed = self.suppress_identity;
                        self.suppress_identity |= !grouped;
                        let elsewhere = std::mem::replace(&mut self.identified_elsewhere, drawn);
                        let frames = std::mem::replace(&mut self.type_frames, true);
                        self.clip_part(background, &mut shared);
                        self.type_frames = frames;
                        self.identified_elsewhere = elsewhere;
                        self.suppress_identity = suppressed;
                        if owns_identity {
                            self.depth -= 1;
                            self.line("</g>");
                        }
                    }
                    // The group around it is what isolates: the art still blends with the paint in there.
                    let mixes = if self.blends_in(n).written && !self.tiny() { MIXES_ATTR } else { "" };
                    self.line(&format!("<g clip-path=\"url(#{cid})\"{mixes}>"));
                } else {
                    // A knockout group has no such mark from its id ([`Self::mixes`]).
                    let mixes = blending.as_ref().map_or("", |_| self.wrapper_mixes(n));
                    self.line(&format!("<g{id} clip-path=\"url(#{cid})\"{mixes}{a}>"));
                }
                self.depth += 1;
                let (element, hidden_fill) = self.clip_fill(n, fill.as_deref(), &rest, &mut shared);
                let start = self.body.trim_end().len().saturating_sub(1);
                self.wrapped = blending.is_none() && member_over_nothing(n, isolated, &self.clip_regions);
                self.blends_on_import = self.wrapped && on_import && !n.knocks_out(self.knockout);
                self.group_children(n, &rest, blending.as_ref(), element);
                self.insert_after_tag(start, &hidden_fill);
                (self.wrapped, self.blends_on_import) = (false, false);
                // The wrapper carries the isolation of the knockout group: mark that it is export's.
                if let Some(at) = wrapper
                    && self.body.get(start..).is_some_and(|art| art.starts_with(&KnockoutMark::Group { isolate: false }.attr()))
                {
                    self.body.insert_str(at, &KnockoutMark::Clip.attr());
                }
                self.depth -= 1;
                self.line("</g>");
                if let Some(stroke) = &stroke {
                    // One element keeps the clipping path's id, and one that of each object in a group of type.
                    let suppressed = self.suppress_identity;
                    self.suppress_identity |= !grouped && fill.is_some();
                    let elsewhere = std::mem::replace(&mut self.identified_elsewhere, filled);
                    self.clip_part(stroke, &mut shared);
                    self.identified_elsewhere = elsewhere;
                    self.suppress_identity = suppressed;
                }
                if wrapped {
                    self.depth -= 1;
                    self.line("</g>");
                }
            }
            NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => {}
            NodeKind::Path { .. } => self.path_body(n),
            NodeKind::Compound { children, rule } => self.compound_body(n, children, *rule),
            NodeKind::Text(t) => self.text_node(n, t, isolated),
            NodeKind::Image(im) if !n.is_distorted_image() => self.image_node(n, im),
            NodeKind::SymbolInstance { symbol, xf } => {
                let doc = self.doc;
                // The instances nested in an inline graphic's art are ordinary instances again.
                let inline = std::mem::take(&mut self.inline_graphic);
                let Some(sym) = self.symbol_lookup.symbol(symbol) else { return };
                if self.symbol_nest > self.max_symbol_nest {
                    self.warn(NESTED_SYMBOLS);
                    self.art_cut = true;
                    return;
                }
                self.symbol_reach = self.symbol_reach.max(self.symbol_nest + 1);
                // Whether the symbol's art has nothing below it.
                let isolated = isolated || n.isolate || self.over_nothing();
                'instance_art: {
                    let id = self.id_attr(n);
                    let a = self.attrs(&css::transparency(n));
                    // A scaled instance of a symbol with 9-slice guides is written as its placed art,
                    // as the canvas draws it, instead of one `<use>` transform. The scale counts the
                    // transforms of the instances it sits in. The placed art of all such instances in
                    // the export holds at most `MAX_SYMBOL_NODES` objects: an instance that would take
                    // it past that is left out, as the canvas leaves it out. One left out for its text
                    // is not placed and takes nothing from that number.
                    if let Some(map) = doc.symbol_slice_map(symbol, self.xf * *xf).filter(|_| inline.is_none()) {
                        if !self.symbol_copy_fits() {
                            break 'instance_art;
                        }
                        let stained = vectorcraft_brush::instance_art(&sym.art, n);
                        let most = map.most_placed(&stained, doc);
                        let Some(art) = vectorcraft_doc::charge_symbol_art(&mut self.symbol_nodes, most, || {
                            let a = map.place(&stained, doc);
                            let c = a.count_with_masks() as u64;
                            (a, c)
                        }) else {
                            self.warn("symbol instances that exceeded the object limit were left out");
                            break 'instance_art;
                        };
                        let Some(copy) = self.start_symbol_copy(&art) else { break 'instance_art };
                        let saved = (self.xf, self.instance_xf, self.stroke_instance_xf, self.stroke_space);
                        (self.xf, self.instance_xf, self.stroke_instance_xf, self.stroke_space) =
                            (Affine::IDENTITY, Affine::IDENTITY, Affine::IDENTITY, StrokeSpace::Placed);
                        self.line(&format!("<g{id}{a}>"));
                        self.depth += 1;
                        let knockout = std::mem::take(&mut self.knockout);
                        self.symbol_nest += 1;
                        (self.wrapped, self.blends_on_import) = (isolated, on_import);
                        self.node(&art);
                        (self.wrapped, self.blends_on_import) = (false, false);
                        self.symbol_nest -= 1;
                        self.knockout = knockout;
                        self.depth -= 1;
                        self.line("</g>");
                        self.end_symbol_copy(copy);
                        (self.xf, self.instance_xf, self.stroke_instance_xf, self.stroke_space) = saved;
                        break 'instance_art;
                    }
                    let m = self.xf * *xf;
                    let stroke_xf = self.stroke_instance_xf * *xf;
                    // The type inside the instances around it is sized by them too.
                    let inline = inline.map(|scale| scale * self.stroke_instance_xf.determinant().abs().sqrt());
                    if let Some((def, exact)) = self.symbol_use(sym, n, m, stroke_xf, inline, isolated) {
                        let matrix = if exact { exact_matrix(m) } else { self.matrix(m) };
                        let tr = if m == Affine::IDENTITY { String::new() } else { format!(" transform=\"{matrix}\"") };
                        self.line(&format!("<use{id} xlink:href=\"#{def}\"{tr}{a}/>"));
                        break 'instance_art;
                    }
                    // An instance of its own: the (stained) art moved by the instance, its pattern
                    // paints and unlinked masks left in place as on the canvas.
                    let Some(copy) = self.start_symbol_copy(&sym.art) else { break 'instance_art };
                    let mut art = vectorcraft_brush::instance_art(&sym.art, n);
                    let moved = self.instance_xf * *xf;
                    let saved = (self.xf, self.instance_xf, self.stroke_instance_xf, self.stroke_space);
                    self.stroke_space = StrokeSpace::Placed;
                    // `stroke_xf` and `moved` are the same: both start again in symbol defs and in
                    // pattern tiles.
                    if let Some(stroke_scale) = inline {
                        // As the canvas does, the art is placed before it is written: its strokes and
                        // dashes scale with the type.
                        if saved.2.determinant().abs() > 1e-12 {
                            InlinePlacement { xf: stroke_xf, stroke_scale }.place(&mut art);
                            self.xf = saved.0 * saved.2.inverse();
                            (self.instance_xf, self.stroke_instance_xf) = (Affine::IDENTITY, Affine::IDENTITY);
                        } else {
                            // Nothing leads back to the page from instances that flatten the type.
                            InlinePlacement { xf: *xf, stroke_scale }.place(&mut art);
                        }
                    } else {
                        self.xf = saved.0 * *xf;
                        self.instance_xf = moved;
                        self.stroke_instance_xf = stroke_xf;
                        if moved.determinant().abs() > 1e-12 {
                            if placed_first(&art, stroke_xf) {
                                art.transform(stroke_xf, false);
                                self.xf = saved.0 * saved.2.inverse();
                                (self.instance_xf, self.stroke_instance_xf) = (Affine::IDENTITY, Affine::IDENTITY);
                            } else {
                                pin_to_page(&mut art, moved.inverse(), Default::default());
                            }
                        }
                    }
                    self.line(&format!("<g{id}{a}>"));
                    self.depth += 1;
                    // The symbol's art is the instance's own picture, outside any knockout around it.
                    let knockout = std::mem::take(&mut self.knockout);
                    self.symbol_nest += 1;
                    (self.wrapped, self.blends_on_import) = (isolated, on_import);
                    self.node(&art);
                    (self.wrapped, self.blends_on_import) = (false, false);
                    self.symbol_nest -= 1;
                    self.knockout = knockout;
                    self.depth -= 1;
                    self.line("</g>");
                    self.end_symbol_copy(copy);
                    (self.xf, self.instance_xf, self.stroke_instance_xf, self.stroke_space) = saved;
                }
            }
            // Live blends/envelopes/meshes (and distorted images) export their evaluated
            // (expanded) form.
            NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_)
            | NodeKind::Intertwine { .. }
            | NodeKind::Image(_) => {
                let written = vectorcraft_effects::WrittenArt { hidden: self.opts.hidden_layers, masks: !self.tiny(), ..Default::default() };
                let (mut g, undistorted) = vectorcraft_effects::expand_finding_undistorted(self.doc, n, written, || self.live_art(n));
                if undistorted {
                    self.warn(vectorcraft_effects::REPEATER_UNDISTORTED);
                }
                if vectorcraft_doc::live::draws_as_one_element(n) {
                    g.knockout = vectorcraft_doc::live::group_knockout(n, self.knockout);
                }
                g.stand_in_for(n);
                (self.wrapped, self.blends_on_import) = (isolated, on_import);
                match self.links.passed.take() {
                    Some(url) => self.linked(&g, &url, false),
                    None => self.node_body(&g),
                }
            }
        }
    }

    /// How much is written to the definitions, and the images and the style declarations (CSS
    /// classes or style entities) made so far. A knockout shape uses those its element was written
    /// with, so they count as often as they are written.
    fn shared_len(&self) -> usize {
        self.defs.len() + self.images.made + self.class_text
    }

    /// Whether the copies of symbol art are still below [`MAX_SYMBOL_TEXT`].
    fn symbol_text_left(&self) -> bool {
        #[cfg(test)]
        let limit = SYMBOL_TEXT_LIMIT.get();
        #[cfg(not(test))]
        let limit = MAX_SYMBOL_TEXT;
        self.symbol_text.saturating_add(self.symbol_objects) < limit
    }

    /// Whether [`Self::start_symbol_copy`] starts another copy. If not, the export warns, but not for
    /// a knockout shape: its element gave the warning, unless it left the instance out for the number
    /// of its objects ([`Self::symbol_nodes`]).
    fn symbol_copy_fits(&mut self) -> bool {
        if let Some(left) = self.masks.copies_again {
            return left > 0;
        }
        let fits = self.symbol_text_left();
        if !fits {
            self.warn(SYMBOL_TEXT);
        }
        fits
    }

    /// Starts a copy of `art`, a symbol's art that is written again for an instance. `None`, with a
    /// warning, once the copies have reached [`MAX_SYMBOL_TEXT`]: the instance is then left out.
    /// A knockout shape holds the copies its element holds ([`MaskLog::copies_again`]) instead:
    /// none are written after the first one left out, so their number tells which. Each object of
    /// the art counts as a byte besides the text it writes, as hidden ones write none. What knockout
    /// shapes will repeat counts when it is first written.
    fn start_symbol_copy(&mut self, art: &Node) -> Option<SymbolCopy> {
        if !self.symbol_copy_fits() {
            return None;
        }
        if let Some(left) = &mut self.masks.copies_again {
            *left = left.saturating_sub(1);
        }
        self.masks.copies += 1;
        let times = self.masks.shapes + usize::from(self.masks.copies_again.is_none());
        self.symbol_objects = self.symbol_objects.saturating_add(art.count_with_masks().saturating_mul(times));
        Some(SymbolCopy { counted: self.symbol_text, body: self.body.len(), shared: self.shared_len(), times })
    }

    /// Counts the text written since `copy` started. The text of the copies in it is part of that
    /// text and counts once. Their objects were counted when they started.
    fn end_symbol_copy(&mut self, copy: SymbolCopy) {
        let written = self.body.len().saturating_sub(copy.body).saturating_mul(copy.times);
        let written = written.saturating_add(self.shared_len().saturating_sub(copy.shared));
        self.symbol_text = self.symbol_text.max(copy.counted.saturating_add(written));
    }

    /// The reusable SVG definition for this symbol's base, sampled Lab or stroke-scaled art, which
    /// instance `inst` can `<use>` with transform `xf` (the `<use>`'s own: the instance's
    /// transform after those of the instances it sits in), written on first use. Instances whose
    /// appearance ([`SymbolAppearance::of`]) or transform ([`Reuse`]) prevents reuse get their own
    /// art. When trimming, check stroke placement even when writing into a transformed definition.
    /// `inline` is what the strokes in the art of an inline graphic scale by: art with strokes of its
    /// own is shared only where the `<use>` scales them by as much. `isolated`: the instance's art has
    /// nothing below it. The flag is set for a bent image at a size or turn of its own, whose
    /// transform is written exactly: rounded, it would move the image and change the overlap of its
    /// pieces.
    fn symbol_use(
        &mut self,
        sym: &vectorcraft_doc::Symbol,
        inst: &Node,
        xf: Affine,
        stroke_xf: Affine,
        inline: Option<f64>,
        isolated: bool,
    ) -> Option<(String, bool)> {
        // SVG Tiny has no `<symbol>`.
        if self.tiny() {
            return None;
        }
        let appearance = SymbolAppearance::of(inst)?;
        let modified_art = || (appearance != SymbolAppearance::Base).then(|| vectorcraft_brush::instance_art(&sym.art, inst));
        let has_placements = *self.symbol_has_placements.entry(sym.name.clone()).or_insert_with(|| has_symbol_placements(&sym.art));
        let nesting = (appearance != SymbolAppearance::Base && has_placements).then_some(self.symbol_nest);
        let key = SymbolKey { name: sym.name.clone(), appearance, nesting };
        let trim = stroke::trims_inner_lobes();
        let mut painted = None;
        if !self.symbols.contains_key(&key) {
            painted = modified_art();
            let lookup = &self.symbol_lookup;
            let find = |name: &str| lookup.symbol(name);
            let art = painted.as_ref().unwrap_or(&sym.art);
            let reuse = Reuse::of(self.doc, &find, art);
            let nested_strokes = if trim { nested_strokes(self.doc, &find, art) } else { NestedStrokes::default() };
            let warp_pieces = !self.opts.editor_markers && holds_warp_pieces(self.doc, &find, vec![art]);
            self.symbols.insert(key.clone(), SymbolDef { reuse, nested_strokes, warp_pieces, written: HashMap::new() });
        }
        let def = self.symbols.get(&key)?;
        if !def.reuse.allows(xf) {
            return None;
        }
        // Strokes keep the definition from scaling, so a `<use>` of it leaves their weights alone.
        if !def.reuse.scales && inline.is_some_and(|k| (k - 1.0).abs() > 1e-9) {
            return None;
        }
        if trim {
            // The canvas decides the lobes of strokes that scale with the art at their placed size,
            // so the def stands for them only under placements that keep stroke weights.
            let resized = !preserves_stroke_width(stroke_xf);
            let stretched = !is_similarity(stroke_xf);
            let nested = &def.nested_strokes;
            let own_strokes_change =
                if inline.is_some() { (!def.reuse.scales && stretched) || (nested.own_lobes && resized) } else { !def.reuse.allows(stroke_xf) };
            let inline_widths_reverse = nested.inline_uneven_width && stroke_xf.determinant() < 0.0;
            if own_strokes_change || inline_widths_reverse || (resized && (nested.ordinary || nested.inline_lobes || (stretched && nested.inline))) {
                return None;
            }
        }
        let placed = self.outer_xf * xf;
        let own_placement = def.warp_pieces && !keeps_page_axes(placed);
        let (def_xf, placement) = self.symbol_placement(&key, own_placement.then_some(placed))?;
        let scales = self.symbols.get(&key)?.reuse.scales && placement.is_none() && !preserves_stroke_width(xf);
        let least_page_scale = if has_placements { 0.0 } else { 1.0 };
        let place = self.symbol_place(placed, def_xf, scales, least_page_scale);
        let sizes = ImageSizes::of(place.drawn * place.page * def_xf, place.page * def_xf);
        let text_left = self.symbol_text_left();
        let at = self.art_position(text_left);
        let defs = self.symbols.get_mut(&key)?.written.entry(placement).or_default();
        let active = self.filter_context.active;
        let variant = usize::from(active);
        let nest = self.pattern_nest;
        let in_link = self.links.open.is_some();
        let in_mask = self.canvas_space.in_mask;
        let in_context = |w: &WrittenSymbol| w.serves(nest, in_link, in_mask);
        let serves = |w: &WrittenSymbol| in_context(w) && w.art.serves(at);
        // A `<use>` that would take the placed 9-slice art past `MAX_SYMBOL_NODES` gives way to
        // the instance's own art, which leaves out the instances that don't fit.
        if let Some(written) = written_symbol(defs, variant, &sizes, text_left, at, serves) {
            self.canvas_space.images.count(&written.sampled);
            let other_size = !written.sampled.serves(&sizes);
            let nodes = written.nodes;
            if nodes > 0 && vectorcraft_doc::charge_symbol_art(&mut self.symbol_nodes, nodes, || ((), nodes)).is_none() {
                return None;
            }
            if written.filter_dependent {
                self.filter_context.note_filter_dependent_art();
            }
            self.pattern_reach = self.pattern_reach.max(self.pattern_nest + written.nesting.levels);
            self.canvas_space.mask_images += usize::from(written.in_mask.is_some());
            self.links.find_all(written.links.as_ref());
            let drops = written.links.as_ref().zip(self.links.open.as_deref()).is_some_and(|(links, open)| links.differ_from(open));
            let (id, art) = (written.id.clone(), written.art);
            self.note_art_nesting(art, at);
            if drops {
                self.warn(NESTED_LINKS);
            }
            if other_size {
                self.warn(SHARED_IMAGE_SIZE);
            }
            self.warn_shared_blends(&id, isolated);
            return Some((id, own_placement));
        }
        // With no more definitions to write for other depths, an instance for which all of them nest too
        // deep has its own art, which counts toward `MAX_SYMBOL_TEXT`.
        if ArtNesting::none_fits(defs.iter().flatten().filter(|w| in_context(w)).map(|w| &w.art), at) {
            return None;
        }
        // A knockout shape shares its element's definitions, so they are no copies it repeats. Where
        // the element took the one written for use in a live filter or inside an `<a>`, the shape's own
        // holds the same copies and uses its masks. The element did not take one that lacks nested art which
        // fits here.
        let same_context = |w: &&WrittenSymbol| w.nesting.serves(nest) && w.in_mask.is_none_or(|m| m == in_mask);
        let same = || defs[1 - variant].iter().chain(&defs[variant]).filter(same_context);
        let fits = |w: &&WrittenSymbol| w.art.serves(at);
        let taken = || same().filter(fits);
        let first = self.masks.copies_again.and_then(|_| taken().find(|w| w.sampled.serves(&sizes)).or_else(|| taken().next()));
        let again = first.map(|w| (w.copies, VecDeque::from(w.masks.clone())));
        let resized = text_left && same().any(|w| !w.sampled.serves(&sizes));
        // Nested instances multiply the appearances a symbol is defined with, and the sizes and turns
        // a bent image or the image of a gradient is defined for, as they multiply its copies. The
        // first base definition can serve multiple instances when their contexts match.
        let copy = if appearance == SymbolAppearance::Base && placement.is_none() && !resized {
            None
        } else {
            let start = MaskLog { copies_again: again.as_ref().map(|_| 1), shapes: usize::from(again.is_some()), ..MaskLog::default() };
            let masks = std::mem::replace(&mut self.masks, start);
            let copy = self.start_symbol_copy(&sym.art);
            self.masks = masks;
            Some(copy?)
        };
        // The art in symbol space, as its own picture: no knockout or knockout masks around it,
        // and no object ids (every instance shows it).
        let mut suggested_id = sanitize_id(&sym.name);
        match appearance {
            SymbolAppearance::Base => {}
            SymbolAppearance::Sampled(_) => suggested_id.push_str("-repeater"),
            SymbolAppearance::Scaled(bits) => suggested_id.push_str(&format!("-stroke-{bits:x}")),
        }
        let id = self.unique_id(&suggested_id);
        let saved = (self.xf, self.instance_xf, std::mem::take(&mut self.knockout), std::mem::take(&mut self.names), self.anonymous);
        let saved_levels = std::mem::take(&mut self.knockout_levels);
        let saved_stroke_xf = std::mem::replace(&mut self.stroke_instance_xf, Affine::IDENTITY);
        let saved_stroke_space = std::mem::take(&mut self.stroke_space);
        let saved_outer_xf = std::mem::replace(&mut self.outer_xf, def_xf);
        let saved_place = std::mem::replace(&mut self.canvas_space.place, place);
        let saved_group_xf = std::mem::replace(&mut self.group_xf, Affine::IDENTITY);
        let images = self.canvas_space.images;
        let mask_images = self.canvas_space.mask_images;
        let saved_decimals = self.decimals;
        self.decimals = self.placed_decimals(def_xf);
        (self.xf, self.instance_xf, self.anonymous) = (Affine::IDENTITY, Affine::IDENTITY, false);
        self.symbol_nest += 1;
        let before = self.symbol_nodes;
        let painted = painted.or_else(modified_art);
        let enclosing_filter = std::mem::replace(&mut self.filter_context, FilterContext { active, symbol_depends_on_filter: Some(false) });
        let log = again.map_or_else(MaskLog::default, |(copies, masks)| MaskLog {
            again: masks,
            copies_again: Some(copies),
            shapes: 1,
            ..MaskLog::default()
        });
        let enclosing_masks = std::mem::replace(&mut self.masks, log);
        let base = vectorcraft_doc::symbol_overrides::root_shown(&sym.art);
        let reach = std::mem::replace(&mut self.pattern_reach, self.pattern_nest);
        let enclosing_links = self.links.found.take();
        let around = self.start_art_nesting();
        let art = self.shared_art(&id, isolated, |w| w.detached(3, |w| w.node(painted.as_ref().unwrap_or(&base))));
        let art_nesting = self.end_art_nesting(around, at);
        let nesting = PatternNesting { at: self.pattern_nest, levels: self.pattern_reach - self.pattern_nest };
        self.pattern_reach = self.pattern_reach.max(reach);
        let links = std::mem::replace(&mut self.links.found, enclosing_links);
        self.links.find_all(links.as_ref());
        let MaskLog { written: masks, copies, .. } = std::mem::replace(&mut self.masks, enclosing_masks);
        let filter_dependent = self.filter_context.symbol_depends_on_filter == Some(true);
        self.filter_context = enclosing_filter;
        if filter_dependent {
            self.filter_context.note_filter_dependent_art();
        }
        let nodes = self.symbol_nodes.saturating_sub(before);
        self.symbol_nest -= 1;
        (self.xf, self.instance_xf, self.knockout, self.names, self.anonymous) = saved;
        self.knockout_levels = saved_levels;
        (self.outer_xf, self.decimals) = (saved_outer_xf, saved_decimals);
        self.canvas_space.place = saved_place;
        self.group_xf = saved_group_xf;
        self.stroke_instance_xf = saved_stroke_xf;
        self.stroke_space = saved_stroke_space;
        // Restore the base symbol's name on import. Modified art has its own name.
        let name = if appearance != SymbolAppearance::Base || id == sym.name {
            String::new()
        } else if valid_xml_value(&sym.name) {
            format!(" data-name=\"{}\"", xml_attr_escape(&sym.name))
        } else {
            self.warn("Symbol names containing invalid XML characters were left out of SVG name attributes");
            String::new()
        };
        self.def(1, &format!("<symbol id=\"{id}\"{name} overflow=\"visible\">"));
        self.defs.push_str(&art);
        self.def(1, "</symbol>");
        if let Some(copy) = copy {
            self.end_symbol_copy(copy);
        }
        if let Some(defs) = self.symbols.get_mut(&key).and_then(|def| def.written.get_mut(&placement)) {
            let in_mask = (self.canvas_space.mask_images > mask_images).then_some(in_mask);
            let sampled = self.canvas_space.images.sampled_since(images, &sizes);
            let id = id.clone();
            defs[variant].push(WrittenSymbol {
                id,
                filter_dependent,
                nodes,
                nesting,
                in_link,
                links,
                sampled,
                in_mask,
                copies,
                masks,
                art: art_nesting,
            });
        }
        Some((id, own_placement))
    }

    /// Where the art of a symbol's definition written for `def_xf` is drawn, for an instance that `placed`
    /// maps to the space [`Self::outer_xf`] maps to. When `scales` is true, instances can share
    /// definitions made for powers of two of the symbol's own size where the axes are nearly
    /// perpendicular. Instances whose own transform preserves lengths keep the surrounding canvas
    /// and page scales. `least_page_scale` keeps a leaf symbol's rounded page sampling at its own size or
    /// larger and lets a containing symbol pass its full scale to nested instances. Leaning placements
    /// keep their affine transform for sampling. In the SVG the editor reads back, all instances share
    /// one definition at the symbol's own size.
    fn symbol_place(&self, placed: Affine, def_xf: Affine, scales: bool, least_page_scale: f64) -> ArtPlace {
        if self.opts.editor_markers {
            return ArtPlace::default();
        }
        let ArtPlace { page, shown, drawn, shown_drawn } = self.canvas_space.place;
        let (page, shown, canvas) = (page * placed, shown * placed, drawn * page * placed);
        // Rounding up a tile's pixel dimensions can make a turned symbol lean slightly.
        let leans = |a| DrawnSize::of(a).lean.abs() > 0.05;
        if scales && ![page, canvas, shown].into_iter().any(leans) {
            // The size of a symbol around this one is rounded up already. Twice the step of the size
            // shown covers that, and the rounding does not add up from symbol to symbol.
            let step = |sampled, shown, least: f64, slack| {
                let [[x, y], [across, down]] = [sampled, shown].map(|space| drawn_lengths(space).map(|s| size_step(s.max(least), slack)));
                Affine::scale_non_uniform(x.min(across * 2.0), y.min(down * 2.0))
            };
            // A freeform gradient uses the edge colors of its size on the canvas, including at smaller sizes.
            let (sampled, canvas) = (step(page, shown, least_page_scale, 1e-6), step(canvas, shown_drawn * shown, 0.0, 0.05));
            return ArtPlace { page: sampled, shown, drawn: canvas * sampled.inverse(), shown_drawn };
        }
        let back = Some(def_xf.inverse()).filter(|back| back.is_finite()).unwrap_or_default();
        ArtPlace { page: page * back, shown: shown * back, drawn, shown_drawn }
    }

    /// The size and turn that the definition of symbol `key` for the instance being written is written
    /// for, as a transform and as its key. `placed` is how the page shows an instance that holds a bent
    /// image at a size or turn of its own: the pieces of the image are written for them. Past
    /// [`MAX_PLACED_SYMBOLS`] or [`MAX_SYMBOL_TEXT`], further sizes and turns share the definition
    /// written for the symbol's own.
    fn symbol_placement(&mut self, key: &SymbolKey, placed: Option<Affine>) -> Option<(Affine, SymbolPlacement)> {
        let written = &self.symbols.get(key)?.written;
        let (variant, nest, in_link) = (usize::from(self.filter_context.active), self.pattern_nest, self.links.open.is_some());
        let in_mask = self.canvas_space.in_mask;
        // A knockout shape takes the def its element used, or writes its own like it, also past the
        // limit.
        let shape = self.masks.copies_again.is_some();
        let usable = |defs: &[Vec<WrittenSymbol>; 2]| {
            let serves = |w: &WrittenSymbol| w.serves(nest, in_link, in_mask);
            defs[variant].iter().any(serves) || defs[1 - variant].iter().any(|w| (shape || !w.filter_dependent) && serves(w))
        };
        let mut found = (Affine::IDENTITY, None);
        let mut shares = false;
        if let Some(placed) = placed {
            let [a, b, c, d, ..] = placed.as_coeffs();
            // Rounded, so that transforms composed in another order give the same def. What is as good
            // as zero is measured against the same axis's other part: the axes can differ in scale.
            let rounded = |v: f64, other: f64| if v.abs() > other.abs() * 1e-9 { (v as f32).to_bits() } else { 0 };
            let own = Some([rounded(a, b), rounded(b, a), rounded(c, d), rounded(d, c)]);
            let defs = written.get(&own);
            let known = defs.is_some();
            if defs.is_some_and(usable) || ((known || self.placed_symbols < MAX_PLACED_SYMBOLS) && self.symbol_text_left()) {
                self.placed_symbols += u32::from(!known);
                found = (Affine::new([a, b, c, d, 0.0, 0.0]), own);
            } else {
                shares = true;
            }
        }
        // Past `MAX_SYMBOL_TEXT` only the base art still gets the def for the symbol's own size. Art
        // with another appearance shares a def it has: that one, or else one for another size.
        if found.1.is_none() && key.appearance != SymbolAppearance::Base && !self.symbol_text_left() {
            let had = written.iter().filter(|(_, defs)| usable(defs)).map(|(size, _)| *size).min();
            shares = had.is_some_and(|size| shares || size.is_some());
            if let Some(Some(size)) = had {
                let [a, b, c, d] = size.map(|v| f64::from(f32::from_bits(v)));
                found = (Affine::new([a, b, c, d, 0.0, 0.0]), Some(size));
            }
        }
        if shares {
            self.warn("some symbol instances that hold bent images share a definition at another size or turn, so faint lines can show");
        }
        Some(found)
    }
}

/// The definition among `defs`, a symbol's at one placement, that an instance drawn at `sizes` uses: one
/// of the regular definitions or those for live filters (`variant`), else one of the others that no
/// filter changes. `serves` tells which of them fit where the instance is. Once there are
/// [`MAX_IMAGE_SIZES`] of these, there is no room for more text (`text_left`), or one sampled for the
/// requested size lacks nested art that an instance `at` its position can have, another one can stand in:
/// one that lacks no such art comes before one that does, and then the better sampling counts.
fn written_symbol<'w>(
    defs: &'w [Vec<WrittenSymbol>; 2],
    variant: usize,
    sizes: &ImageSizes,
    text_left: bool,
    at: ArtPosition,
    serves: impl Fn(&WrittenSymbol) -> bool,
) -> Option<&'w WrittenSymbol> {
    let fitting = || defs[variant].iter().chain(defs[1 - variant].iter().filter(|w| !w.filter_dependent)).filter(|w| serves(w));
    let sampled = || fitting().filter(|w| w.sampled.serves(sizes));
    let stand_in = || {
        let full = !text_left || sampled().next().is_some() || fitting().count() >= MAX_IMAGE_SIZES;
        let rank = |w: &WrittenSymbol| (w.art.is_whole(at), w.sampled.serves(sizes));
        full.then(|| fitting().max_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.sampled.fallback_cmp(&b.sampled, sizes))))?
    };
    sampled().find(|w| w.art.is_whole(at)).or_else(stand_in)
}

/// How many times its own size along x and along y `a` draws a symbol at. 1 stands for a length that is
/// not finite.
fn drawn_lengths(a: Affine) -> [f64; 2] {
    DrawnSize::of(a).lengths.map(|s| if s.is_finite() { s } else { 1.0 })
}

/// Rounds a drawn length up to a power of two, allowing `slack` in the base-two exponent.
/// Canvas sizes allow for tiles rounded up to whole pixels. Page sizes allow for floating-point error.
fn size_step(length: f64, slack: f64) -> f64 {
    2f64.powf((length.log2() - slack).ceil().clamp(-60.0, 60.0))
}

/// The visible, nonempty member paths that SVG paints as a compound path.
pub(super) fn visible_compound_paths(children: &[Arc<Node>]) -> impl Iterator<Item = (&Node, &PathData)> {
    children.iter().filter(|child| child.visible).filter_map(|child| Some((child.as_ref(), child.path_data().filter(|p| !p.is_empty())?)))
}

/// A shape's paths as one path (document space).
pub(super) fn doc_path(paths: &[&PathData]) -> BezPath {
    let mut bp = BezPath::new();
    for p in paths {
        bp.extend(p.to_bezpath());
    }
    bp
}

fn painted_item(i: &AppearanceItem) -> bool {
    i.visible() && !i.paint().is_none() && !matches!(i, AppearanceItem::Stroke(s) if s.width <= 0.0)
}

/// Paint that imports without rasterization or a generated opacity mask.
fn knockout_item(i: &AppearanceItem) -> bool {
    pixel_gradient(i.paint(), i.is_fill()).is_none()
        && !matches!(i.paint(), Paint::Gradient(g) if g.contour().is_some())
        && match i {
            AppearanceItem::Fill(_) => true,
            AppearanceItem::Stroke(s) => {
                s.brush.is_none()
                    && matches!(s.align, StrokeAlign::Center | StrokeAlign::Inside)
                    && s.start_arrow.is_none()
                    && s.end_arrow.is_none()
                    && s.path_gradient().is_none()
            }
        }
}

/// Whether the element can recover its knockout shape, and whether it is certain to import as an
/// object. Compute both together so that nested groups need only one walk of their art.
fn knockout_import(w: &Writer, n: &Node, min_extent: f64) -> (bool, bool) {
    // Paths must retain extent on both axes after coordinate rounding.
    let has_extent = |n: &Node| {
        let [_, b, c, ..] = w.xf.as_coeffs();
        let bounds = if b == 0.0 && c == 0.0 {
            n.geometric_bounds().map(|r| w.xf.transform_rect_bbox(r))
        } else {
            n.path_data().and_then(|p| p.transformed(w.xf).bounds())
        };
        bounds.is_some_and(|b| b.width() > min_extent && b.height() > min_extent)
    };
    // Hidden objects, template layers and guides paint nothing.
    if !n.visible || n.is_guide() || matches!(n.kind, NodeKind::Layer { template: true, .. }) {
        return (true, false);
    }
    // Object opacity is written with three decimal places.
    let own = n.opacity >= 0.0005 && n.extras().mask.as_ref().is_none_or(|m| m.disabled) && (n.opacity >= 1.0 || !n.knockout_shape);
    if !own || !n.appearance.effects.is_empty() {
        return (false, false);
    }
    let no_effects = n.appearance.items.iter().all(|i| i.effects().is_empty());
    let mut painted = n.appearance.items.iter().filter(|i| painted_item(i));
    match &n.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => {
            // A native painted fill with extent survives import; missing patterns, raster paints
            // and effects can leave no object.
            let survives = matches!(n.kind, NodeKind::Path { .. })
                && n.appearance.items.iter().any(|i| match i {
                    AppearanceItem::Fill(f) if f.visible && f.opacity > 0.0 && f.effects.is_empty() => match &f.paint {
                        Paint::Solid { .. } => true,
                        Paint::Gradient(g) => pixel_gradient(&f.paint, true).is_none() && !g.has_only_transparent_stops(),
                        _ => false,
                    },
                    _ => false,
                })
                && has_extent(n);
            (no_effects && painted.all(knockout_item), survives)
        }
        NodeKind::Image(im) => {
            let shown = w.doc.shown_image(n, im);
            // An external file can differ from its stored pixels. SVG images can import as editable art.
            let raster = w.doc.image_blob(&shown).is_some_and(|b| {
                !b.bytes.is_empty()
                    && !(shown.link.is_some() && w.opts.images == crate::ImageMode::Link)
                    && matches!(b.mime.as_str(), "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp" | "image/tiff")
                    && vectorcraft_doc::cmyk::image_format(&b.bytes).is_some()
            });
            (no_effects && !n.is_distorted_image() && n.extras().colorize.is_none() && raster, false)
        }
        NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } => {
            let mut opaque_members = true;
            let mut survivors = 0;
            let clip_at = if *clip { vectorcraft_doc::clipping_path_in(children) } else { None };
            if *clip && clip_at.is_none() {
                return (false, false);
            }
            let clipping = clip_at.and_then(|at| children.get(at));
            for (_, c) in children.iter().enumerate().filter(|(i, c)| c.visible && clip_at != Some(*i)) {
                let (safe, survives) = knockout_import(w, c, min_extent);
                opaque_members &= c.opacity >= 1.0 && safe;
                survivors += usize::from(survives);
            }
            let keeps_group = if let Some(clip) = clipping {
                // The imported clip group always contains its clipping path. If export adds an
                // outer wrapper for paint outside the clip, that paint must also fold safely. Paint
                // that is not displayed, such as the frame of hidden type, is in no knockout shape.
                let paint = w.clip_regions.paint_of(clip, false);
                let mut displayed = [&paint.background, &paint.stroke].into_iter().flatten().filter(|c| c.visible);
                displayed.all(|c| c.opacity >= 1.0 && knockout_import(w, c, min_extent).0)
            } else {
                // A group that keeps its members includes their opacity and masks in its shape.
                survivors >= 2
            };
            let survives = survivors > 0 && clipping.is_none_or(|c| matches!(c.kind, NodeKind::Path { guide: false, .. }) && has_extent(c));
            (no_effects && painted.next().is_none() && (keeps_group || clipping.is_none() && opaque_members), survives)
        }
        _ => (false, false),
    }
}

/// The art of `n`'s knockout shape: `n` at full object opacity without its own mask, unless those
/// define the shape.
fn shape_art(n: &Node) -> Node {
    if n.knockout_shape {
        return n.clone();
    }
    let mut s = n.clone().with_mask(None);
    s.opacity = 1.0;
    s
}

/// The opacity that a mask of `n`'s knockout shape allows for: `None` when `n` paints as its shape
/// does and needs no mask, including when its opacity and mask define the shape. Otherwise it is
/// 0 for mesh-warped image pieces and enabled opacity masks, or the object opacity, which fades
/// `n` with its effects ([`Writer::filtered`]).
fn knockout_opacity(n: &Node) -> Option<f32> {
    if n.knockout_shape {
        return None;
    }
    if n.knockout_outline().is_some() {
        return Some(0.0);
    }
    if n.extras().mask.as_deref().is_some_and(|m| !m.disabled) {
        return Some(0.0);
    }
    (n.opacity < 1.0).then_some(n.opacity.max(0.0))
}

#[cfg(test)]
mod path_format_tests {
    use super::*;
    use craft_geom::shapes;
    use vectorcraft_color::Color;
    use vectorcraft_doc::Appearance;

    fn inline_refs(names: &[&str]) -> Node {
        use vectorcraft_doc::{CharStyle, InlineArt, TextObject, TextRun};

        let style = CharStyle::default();
        let mut text = TextObject::point(craft_geom::Point::ZERO, "", style.clone());
        text.runs = names
            .iter()
            .map(|name| TextRun::inline(InlineArt { symbol: (*name).into(), scale: 1.0, baseline_shift: 0.0, bounds: None }, style.clone()))
            .collect();
        Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(text)))
    }

    /// In an instance's art, a graph's copy of a design keeps its unlinked mask over it, and an
    /// unlinked mask outside a graph is held where it lies on the page.
    #[test]
    fn unlinked_masks_of_graph_design_copies_move_with_an_instance() {
        use std::sync::Arc;
        use vectorcraft_doc::{NodeId, OpacityMask};

        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        for in_graph in [true, false] {
            let mut mask = OpacityMask::new(square(3), true);
            mask.linked = false;
            let mut copy = square(2);
            copy.extras_mut().mask = Some(Box::new(mask));
            copy.extras_mut().graph_design_art = true;
            let mut art = Node::group(NodeId(1), vec![Arc::new(copy)]);
            art.extras_mut().graph = in_graph.then(Box::default);
            pin_to_page(&mut art, Affine::translate((-40.0, 0.0)), Default::default());
            let mask = &art.children().unwrap()[0].extras().mask.as_ref().unwrap().art;
            let x = if in_graph { 0.0 } else { -40.0 };
            assert_eq!(mask.geometric_bounds(), Some(Rect::new(x, 0.0, x + 10.0, 10.0)), "in a graph {in_graph}");
        }
    }

    /// Symbols in one another's art are written down to [`MAX_SYMBOL_NEST`], with `<use>` and as copies,
    /// which a scaled instance around a stroke needs. An export without the innermost art says so.
    #[test]
    fn symbols_nested_up_to_the_limit_are_written_and_deeper_ones_reported() {
        let limit = MAX_SYMBOL_NEST as usize + 1;
        for (scale, levels) in [(1.0, 9), (1.0, 10), (1.0, limit), (1.0, limit + 1), (1.1, 10), (1.1, 40)] {
            let written = levels <= limit;
            let mut doc = Document::new(100.0, 100.0);
            let look = Appearance::basic(Paint::solid(Color::rgb8(18, 171, 52)), Paint::solid(Color::BLACK), 2.0);
            let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
            for level in 0..levels {
                let symbol = format!("Level {level}");
                doc.symbols.push(vectorcraft_doc::Symbol { name: symbol.clone(), art: std::sync::Arc::new(art), dynamic: false });
                art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol, xf: Affine::scale(scale) });
            }
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), usize::MAX, art).unwrap();
            let (svg, warnings) = vectorcraft_doc::depth::with_deep_stack(|| crate::export_with_report(&doc, &crate::ExportOptions::default()));
            assert_eq!(svg.contains("#12ab34"), written, "{levels} levels at {scale}: {svg}");
            let want: &[&str] = if written { &[] } else { &[NESTED_SYMBOLS] };
            assert_eq!(warnings, want, "{levels} levels at {scale}");
        }
    }

    /// Thirty nested instances with eight blurs each take a file past the depth that import reads. It is
    /// then written with fewer symbols inside one another, says so, and opens.
    #[test]
    fn nested_symbols_with_many_filters_are_written_as_deep_as_import_reads() {
        for (blurs, written) in [(0, true), (8, false)] {
            let mut doc = Document::new(100.0, 100.0);
            let look = Appearance::basic(Paint::solid(Color::rgb8(18, 171, 52)), Paint::None, 0.0);
            let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
            for level in 0..30 {
                let symbol = format!("Level {level}");
                doc.symbols.push(vectorcraft_doc::Symbol { name: symbol.clone(), art: std::sync::Arc::new(art), dynamic: false });
                art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol, xf: Affine::IDENTITY });
                let blur = vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1.0}), visible: true };
                art.appearance.effects = vec![blur; blurs];
            }
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), usize::MAX, art).unwrap();
            let (svg, warnings) = vectorcraft_doc::depth::with_deep_stack(|| crate::export_with_report(&doc, &crate::ExportOptions::default()));
            assert_eq!(svg.contains("#12ab34"), written, "{blurs} blurs: {svg}");
            assert_eq!(warnings.iter().any(|w| w == NESTED_SYMBOLS), !written, "{blurs} blurs: {warnings:?}");
            let opened = crate::import_with_report(&svg).map(|_| ()).map_err(|e| e.to_string());
            assert_eq!(opened, Ok(()), "{blurs} blurs: the file opens");
        }
    }

    /// Twenty-one nested symbols with two instances of the next one each draw over a million squares, more
    /// than import reads. The file is then written with fewer symbols inside one another, and opens, also when
    /// an instance of each symbol stands on the page, the innermost first, whose definitions the others share.
    #[test]
    fn nested_symbols_with_too_many_objects_are_written_as_deep_as_import_reads() {
        for each_on_page in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let layer = doc.layers[0].id;
            let look = Appearance::basic(Paint::solid(Color::rgb8(18, 171, 52)), Paint::None, 0.0);
            let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
            for level in 0..21 {
                let symbol = format!("Level {level}");
                doc.symbols.push(vectorcraft_doc::Symbol { name: symbol.clone(), art: std::sync::Arc::new(art), dynamic: false });
                let mut instance = |x: f64| {
                    let kind = NodeKind::SymbolInstance { symbol: symbol.clone(), xf: Affine::translate((x, 0.0)) };
                    Node::new(doc.alloc_id(), kind)
                };
                let (two, alone) = ([instance(0.0), instance(20.0)], instance(0.0));
                if each_on_page {
                    doc.insert(Some(layer), usize::MAX, alone).unwrap();
                }
                art = Node::group(doc.alloc_id(), two.map(std::sync::Arc::new).to_vec());
            }
            doc.insert(Some(layer), usize::MAX, art).unwrap();
            let (svg, warnings) = vectorcraft_doc::depth::with_deep_stack(|| crate::export_with_report(&doc, &crate::ExportOptions::default()));
            assert_eq!(warnings, [NESTED_SYMBOLS], "each on the page: {each_on_page}");
            let opened = crate::import_with_report(&svg).map(|_| ()).map_err(|e| e.to_string());
            assert_eq!(opened, Ok(()), "each on the page: {each_on_page}");
        }
    }

    /// Fourteen nested symbols with two instances of the next one each draw 16,384 squares painted with a
    /// pattern. Import reads the tile again for each of them, which is too much for a tile of 16,000 objects,
    /// although the elements that are drawn are few enough. The file is then written with fewer symbols
    /// inside one another, and opens.
    #[test]
    fn nested_symbols_with_too_large_patterns_are_written_as_deep_as_import_reads() {
        for (in_tile, cut) in [(200, false), (16_000, true)] {
            let mut doc = Document::new(100.0, 100.0);
            let tile = (0..in_tile).map(|i| {
                let (x, y) = (f64::from(i % 100), f64::from(i / 100));
                let look = Appearance::basic(Paint::solid(Color::rgb8(18, 171, 52)), Paint::None, 0.0);
                std::sync::Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, y, x + 0.5, y + 0.5)), look))
            });
            let tile = tile.collect();
            doc.patterns.push(vectorcraft_doc::PatternDef::new("Dots", tile));
            let look = Appearance::basic(Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY }, Paint::None, 0.0);
            let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
            for level in 0..14 {
                let symbol = format!("Level {level}");
                doc.symbols.push(vectorcraft_doc::Symbol { name: symbol.clone(), art: std::sync::Arc::new(art), dynamic: false });
                let two = [0.0, 20.0].map(|x| {
                    let kind = NodeKind::SymbolInstance { symbol: symbol.clone(), xf: Affine::translate((x, 0.0)) };
                    std::sync::Arc::new(Node::new(doc.alloc_id(), kind))
                });
                art = Node::group(doc.alloc_id(), two.to_vec());
            }
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), usize::MAX, art).unwrap();
            let (svg, warnings) = vectorcraft_doc::depth::with_deep_stack(|| crate::export_with_report(&doc, &crate::ExportOptions::default()));
            let want: &[&str] = if cut { &[NESTED_SYMBOLS] } else { &[] };
            assert_eq!(warnings, want, "{in_tile} objects in the tile");
            let opened = crate::import_with_report(&svg).map(|_| ()).map_err(|e| e.to_string());
            assert_eq!(opened, Ok(()), "{in_tile} objects in the tile");
        }
    }

    /// A file that is refused when it is opened, also with fewer nested symbols, comes with a warning.
    #[test]
    fn nested_symbols_with_too_many_objects_at_any_depth_are_reported() {
        let mut doc = Document::new(100.0, 100.0);
        let look = Appearance::basic(Paint::solid(Color::rgb8(18, 171, 52)), Paint::None, 0.0);
        let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
        for level in 0..12 {
            let symbol = format!("Level {level}");
            doc.symbols.push(vectorcraft_doc::Symbol { name: symbol.clone(), art: std::sync::Arc::new(art), dynamic: false });
            let instances = (0..8).map(|i| {
                let kind = NodeKind::SymbolInstance { symbol: symbol.clone(), xf: Affine::translate((f64::from(i) * 20.0, 0.0)) };
                std::sync::Arc::new(Node::new(doc.alloc_id(), kind))
            });
            let instances = instances.collect();
            art = Node::group(doc.alloc_id(), instances);
        }
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, art).unwrap();
        let (svg, warnings) = vectorcraft_doc::depth::with_deep_stack(|| crate::export_with_report(&doc, &crate::ExportOptions::default()));
        assert_eq!(warnings, [UNREADABLE_SYMBOLS]);
        assert!(crate::import_with_report(&svg).is_err(), "the file opens");
    }

    /// A symbol whose art is cut off in the innermost of too many nested symbols is written whole for an
    /// instance that stands on the page.
    #[test]
    fn a_symbol_cut_off_in_nested_symbols_is_whole_on_the_page() {
        for on_page in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let look = Appearance::basic(Paint::solid(Color::rgb8(18, 171, 52)), Paint::None, 0.0);
            let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
            for level in 0..MAX_SYMBOL_NEST + 2 {
                let symbol = format!("Level {level}");
                doc.symbols.push(vectorcraft_doc::Symbol { name: symbol.clone(), art: std::sync::Arc::new(art), dynamic: false });
                art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol, xf: Affine::IDENTITY });
            }
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), usize::MAX, art).unwrap();
            if on_page {
                let second = NodeKind::SymbolInstance { symbol: "Level 1".into(), xf: Affine::IDENTITY };
                let second = Node::new(doc.alloc_id(), second);
                doc.insert(Some(layer), usize::MAX, second).unwrap();
            }
            let (svg, warnings) = vectorcraft_doc::depth::with_deep_stack(|| crate::export_with_report(&doc, &crate::ExportOptions::default()));
            assert_eq!(svg.contains("#12ab34"), on_page, "{svg}");
            assert_eq!(warnings, [NESTED_SYMBOLS]);
        }
    }

    /// A pattern tile without the symbol that is nested too deep in it is written whole for an object that
    /// stands on the page.
    #[test]
    fn a_pattern_cut_off_in_nested_symbols_is_whole_on_the_page() {
        for on_page in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let square = || shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            let dot = Node::path(doc.alloc_id(), square(), Appearance::basic(Paint::solid(Color::rgb8(18, 171, 52)), Paint::None, 0.0));
            doc.symbols.push(vectorcraft_doc::Symbol { name: "Dot".into(), art: std::sync::Arc::new(dot), dynamic: false });
            let tile = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY });
            doc.patterns.push(vectorcraft_doc::PatternDef::new("Dots", vec![std::sync::Arc::new(tile)]));
            let look = Appearance::basic(Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY }, Paint::None, 0.0);
            let mut art = Node::path(doc.alloc_id(), square(), look.clone());
            for level in 0..=MAX_SYMBOL_NEST {
                let symbol = format!("Level {level}");
                doc.symbols.push(vectorcraft_doc::Symbol { name: symbol.clone(), art: std::sync::Arc::new(art), dynamic: false });
                art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol, xf: Affine::IDENTITY });
            }
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), usize::MAX, art).unwrap();
            if on_page {
                let filled = Node::path(doc.alloc_id(), square(), look);
                doc.insert(Some(layer), usize::MAX, filled).unwrap();
            }
            let (svg, warnings) = vectorcraft_doc::depth::with_deep_stack(|| crate::export_with_report(&doc, &crate::ExportOptions::default()));
            let tiles = svg.matches("<pattern ").count();
            assert_eq!((svg.contains("#12ab34"), tiles), (on_page, 1 + usize::from(on_page)), "{svg}");
            assert_eq!(warnings, [NESTED_SYMBOLS]);
        }
    }

    /// Inline graphics nested past their limit stay left out where a symbol in them was written before for
    /// type on the page, in which it is not that deep. The export warns of them, except of a graphic whose
    /// symbol is missing.
    #[test]
    fn inline_graphics_past_the_limit_stay_left_out_when_a_symbol_is_shared() {
        use craft_svg::tree::usvg::roxmltree::{Document as Xml, Node as Element, ParsingOptions};

        /// How many shapes `e` shows in the color of the innermost graphic, references followed.
        fn shown<'a, 'i>(xml: &'a Xml<'i>, e: Element<'a, 'i>) -> usize {
            let own = usize::from(e.attribute("fill") == Some("#12ab34"));
            let target = e.attribute(("http://www.w3.org/1999/xlink", "href")).and_then(|href| href.strip_prefix('#'));
            let used = target.filter(|_| e.has_tag_name("use")).and_then(|id| xml.descendants().find(|d| d.attribute("id") == Some(id)));
            let inside =
                e.children().filter(|c| !c.has_tag_name("defs") && !c.has_tag_name("symbol")).chain(used.into_iter().flat_map(|u| u.children()));
            own + inside.map(|c| shown(xml, c)).sum::<usize>()
        }

        // The type on the page is at depth 0, and the type in symbol 5 is at depth 8 when symbol 12 is on the page.
        for (on_page, missing, want, warned) in [
            (vec!["5"], None, 1, false),
            (vec!["7"], None, 1, false),
            (vec!["8"], None, 0, true),
            (vec!["12"], None, 0, true),
            (vec!["5", "12"], None, 1, true),
            (vec!["12"], Some("4"), 0, false),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            let look = Appearance::basic(Paint::solid(Color::rgb8(18, 171, 52)), Paint::None, 0.0);
            let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
            for level in 0..=12 {
                let name = level.to_string();
                doc.symbols.push(vectorcraft_doc::Symbol { name: name.clone(), art: std::sync::Arc::new(art), dynamic: false });
                art = inline_refs(&[name.as_str()]);
                art.id = doc.alloc_id();
            }
            let layer = doc.layers[0].id;
            for name in &on_page {
                let mut text = inline_refs(&[*name]);
                text.id = doc.alloc_id();
                doc.insert(Some(layer), usize::MAX, text).unwrap();
            }
            doc.symbols.retain(|s| missing != Some(s.name.as_str()));
            let (svg, warnings) = vectorcraft_doc::depth::with_deep_stack(|| crate::export_with_report(&doc, &crate::ExportOptions::default()));
            let xml = Xml::parse_with_options(&svg, ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
            assert_eq!(shown(&xml, xml.root_element()), want, "{on_page:?} without {missing:?}: {svg}");
            let about = warnings.iter().filter(|w| *w == NESTED_SYMBOLS).count();
            assert_eq!(about, usize::from(warned), "{on_page:?} without {missing:?}: {warnings:?}");
        }
    }

    #[test]
    fn reuse_scans_shared_inline_definitions_once_per_depth() {
        let mut doc = Document::new(100.0, 100.0);
        for level in 0..MAX_SYMBOL_NEST {
            let next = (level + 1).to_string();
            let art = if level + 1 == MAX_SYMBOL_NEST {
                Node::path(
                    doc.alloc_id(),
                    shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
                    Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
                )
            } else {
                inline_refs(&[next.as_str(); 3])
            };
            doc.symbols.push(vectorcraft_doc::Symbol { name: level.to_string(), art: std::sync::Arc::new(art), dynamic: false });
        }
        let lookups = std::cell::Cell::new(0);
        let find = |name: &str| {
            lookups.set(lookups.get() + 1);
            doc.symbols.iter().find(|symbol| symbol.name == name)
        };
        let reuse = Reuse::of(&doc, &find, &inline_refs(&["0", "0", "missing", "missing"]));
        assert!(reuse.allows(Affine::scale(2.0)), "shallow shared art remains reusable");
        assert!(lookups.get() <= doc.symbols.len() + 1, "shared and missing definitions need only one lookup per depth");

        doc.symbols.push(vectorcraft_doc::Symbol { name: "deep".into(), art: std::sync::Arc::new(inline_refs(&["0"])), dynamic: false });
        let reuse = Reuse::of(&doc, &|name| doc.symbols.iter().find(|symbol| symbol.name == name), &inline_refs(&["0", "deep"]));
        assert!(!reuse.allows(Affine::IDENTITY), "a shallow visit must not hide a deeper branch that exceeds the limit");
    }

    #[test]
    fn inline_graphics_keep_nested_ordinary_symbol_scaling_restrictions() {
        use vectorcraft_doc::{Symbol, SymbolNineSlice};

        let mut doc = Document::new(100.0, 100.0);
        let panel = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 30.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let holder = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::IDENTITY });
        let mut stroked = panel.clone();
        stroked.id = doc.alloc_id();
        stroked.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0).into();
        for (name, art) in [("Panel", panel), ("Holder", holder), ("Stroke", stroked)] {
            doc.symbols.push(Symbol { name: name.into(), art: std::sync::Arc::new(art), dynamic: false });
        }
        doc.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let find = |name: &str| doc.symbols.iter().find(|symbol| symbol.name == name);
        let scale = Affine::scale(2.0);
        let direct = inline_refs(&["Panel", "Stroke"]);
        assert!(Reuse::of(&doc, &find, &direct).allows(scale));
        let nested = inline_refs(&["Holder"]);
        let reuse = Reuse::of(&doc, &find, &nested);
        assert!(reuse.allows(Affine::IDENTITY));
        assert!(!reuse.allows(scale), "scaling must preserve the fixed corners of the nested ordinary symbol");
    }

    #[test]
    fn glyph_stroke_requests_fallback_when_scaled_width_overflows() {
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 0.5, 0.5));
        let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
        assert!(glyph_stroke_plan(&path, FillRule::NonZero, &stroke, OutlineScale { scale: f64::MAX, even: false }).is_none());
    }

    #[test]
    fn evenly_enlarged_glyphs_keep_plain_strokes_native() {
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let plain = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
        let dash = vectorcraft_doc::Dash { pattern: vec![3.0, 2.0], offset: 0.0, align_corners: true };
        let fitted = StrokeLayer { dash: Some(dash), ..plain.clone() };
        stroke::with_trim_inner_lobes(false, || {
            let planned =
                |stroke: &StrokeLayer, even| glyph_stroke_plan(&path, FillRule::NonZero, stroke, OutlineScale { scale: 4.0, even }).is_some();
            assert!(!planned(&plain, true), "a plain stroke scaled evenly stays a stroke");
            assert!(planned(&fitted, true), "fitted dashes are outlined at the size they are shown at");
            assert!(planned(&plain, false), "a stretched stroke is outlined");
        });
    }

    #[test]
    fn a_contour_stroke_of_an_enlarged_glyph_keeps_its_area() {
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 0.01, 0.01)).to_bezpath();
        let contour = vectorcraft_color::Gradient { kind: vectorcraft_color::GradientKind::Contour, ..Default::default() };
        let stroke = StrokeLayer::new(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(contour))), 0.002);
        let region = contour_stroke_region(&path, FillRule::NonZero, &stroke, Some(OutlineScale { scale: 1000.0, even: true })).unwrap();
        // Shown, a 10 pt square under a 2 pt stroke with mitered corners: 12 by 12 outside, 8 by 8 inside.
        let area = craft_geom::kurbo::Shape::area(&region).abs() * 1e6;
        assert!((area - 80.0).abs() < 0.1, "{area}");
    }

    /// The canvas decides in text space which inner lobes to trim, where one of tiny type is too
    /// short to trim.
    #[test]
    fn an_enlarged_glyph_stroke_keeps_the_lobes_the_canvas_keeps() {
        let arc = BezPath::from_svg("M30 0 C30 16.57 16.57 30 0 30 C-16.57 30 -30 16.57 -30 0 C-30 -16.57 -16.57 -30 0 -30").unwrap();
        let paints_lobe = |size: f64| {
            let path = PathData::from_bezpath(&(Affine::scale(size) * &arc));
            let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 150.0 * size);
            let shown = OutlineScale { scale: 4.0 / size, even: false };
            let plan = stroke::with_trim_inner_lobes(true, || glyph_stroke_plan(&path, FillRule::NonZero, &stroke, shown));
            let Some(StrokePlan::Written { stroke: Written { shape: WrittenShape::Fill(outlines), .. }, .. }) = plan else {
                panic!("a stretched stroke is outlined")
            };
            // The lobe past the arc's center shows in the quarter between the caps.
            craft_geom::kurbo::Shape::winding(&outlines[0], craft_geom::Point::new(14.0 * size, -14.0 * size)) != 0
        };
        assert!(!paints_lobe(1.0), "type at its size loses the lobe");
        assert!(paints_lobe(5e-6), "tiny type keeps it");
    }

    fn export_paths(paths: [(PathData, Appearance); 2]) -> Result<(String, usize), String> {
        let mut doc = Document::new(200., 200.);
        let layer = Some(doc.layers[0].id);
        for (path, appearance) in paths {
            let node = Node::path(doc.alloc_id(), path, appearance);
            doc.insert(layer, usize::MAX, node).map_err(|error| error.to_string())?;
        }
        ART_PATH_FORMATS.with(|count| count.set(0));
        let svg = crate::export(&doc, &crate::ExportOptions::default());
        Ok((svg, ART_PATH_FORMATS.with(std::cell::Cell::get)))
    }

    #[test]
    fn basic_shape_elements_do_not_format_unused_path_data() -> Result<(), String> {
        let fill = Appearance::default_art();
        let (svg, formats) = export_paths([
            (shapes::rectangle(Rect::new(10., 10., 80., 50.)), fill.clone()),
            (shapes::ellipse(Rect::new(100., 10., 180., 60.)), fill),
        ])?;
        assert!(svg.contains("<rect ") && svg.contains("<ellipse ") && !svg.contains("<path "));
        assert_eq!(formats, 0, "Neither primitive uses path data");
        Ok(())
    }

    #[test]
    fn generic_paths_and_masks_still_format_their_path_data() -> Result<(), String> {
        let mut curve = shapes::ellipse(Rect::new(10., 10., 80., 50.));
        curve.subpaths[0].anchors[0].h_out.y += 5.;
        let mut outline = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.);
        outline.stroke_mut().ok_or("Missing stroke")?.align = StrokeAlign::Outside;
        let (svg, formats) = export_paths([(curve, Appearance::default_art()), (shapes::rectangle(Rect::new(100., 10., 180., 60.)), outline)])?;
        assert!(svg.contains("<path ") && svg.contains("<mask "));
        assert!(svg.contains("M100 10 L180 10 L180 60 L100 60 Z"), "The mask needs the rectangle's full path");
        assert_eq!(formats, 2);
        Ok(())
    }

    /// The objects looked at for blend modes in an export of masked groups `depth` deep, each holding
    /// a square and the next one.
    fn blend_visits(depth: usize) -> Result<usize, String> {
        let mut doc = Document::new(100., 100.);
        let layer = Some(doc.layers[0].id);
        let square = |doc: &mut Document| Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(10., 10., 50., 50.)), Appearance::default_art());
        let mut art = square(&mut doc);
        art.blend = BlendMode::Multiply;
        for _ in 0..depth {
            let (beside, mask) = (square(&mut doc), square(&mut doc));
            let group = Node::group(doc.alloc_id(), vec![beside.into(), art.into()]);
            art = group.with_mask(Some(Box::new(OpacityMask::new(mask, false))));
        }
        doc.insert(layer, usize::MAX, art).map_err(|error| error.to_string())?;
        BLEND_VISITS.with(|count| count.set(0));
        let svg = crate::export(&doc, &crate::ExportOptions::default());
        assert_eq!(svg.matches("<g mask=").count(), depth, "{svg}");
        Ok(BLEND_VISITS.with(std::cell::Cell::get))
    }

    /// The search for blend modes looks at each group once, not again for each group around it.
    #[test]
    fn nested_masked_groups_are_searched_for_blend_modes_once() -> Result<(), String> {
        let [few, more, most] = [blend_visits(6)?, blend_visits(12)?, blend_visits(18)?];
        assert!(few > 0 && more > few);
        assert_eq!(most - more, more - few, "six more groups take as many visits at any depth");
        Ok(())
    }

    /// The objects an export of `doc` looks at when searching named art for blend modes.
    fn symbol_blend_visits(doc: &Document) -> usize {
        SYMBOL_BLEND_VISITS.with(|count| count.set(0));
        crate::export(doc, &crate::ExportOptions::default());
        SYMBOL_BLEND_VISITS.with(std::cell::Cell::get)
    }

    /// Open and closed paths can share the search of a Pattern brush without blend modes.
    #[test]
    fn a_pattern_brush_without_blends_is_searched_once_for_different_paths() {
        use vectorcraft_brush::{Brush, BrushKind, PatternBrush, store};

        let visits = |second_closed| {
            let mut doc = Document::new(100.0, 100.0);
            let tile = shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0));
            let side = Node::path(doc.alloc_id(), tile.clone(), Appearance::default_art());
            let start = Node::path(doc.alloc_id(), tile, Appearance::default_art());
            let kind = BrushKind::Pattern(PatternBrush { side, start: Some(start), ..Default::default() });
            store(&mut doc, &[Brush { name: "Ink".into(), kind }]);
            let layer = Some(doc.layers[0].id);
            for (closed, x) in [(true, 10.0), (second_closed, 50.0)] {
                let mut path = shapes::rectangle(Rect::new(x, 10.0, x + 30.0, 40.0));
                path.subpaths[0].closed = closed;
                let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
                look.stroke_mut().unwrap().brush = Some("Ink".into());
                let stroke = Node::path(doc.alloc_id(), path, look);
                let mask = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
                let stroke = stroke.with_mask(Some(Box::new(OpacityMask::new(mask, false))));
                doc.insert(layer, usize::MAX, stroke).unwrap();
            }
            symbol_blend_visits(&doc)
        };
        let closed = visits(true);
        assert!(closed > 0, "the brush art is searched");
        assert_eq!(visits(false), closed, "the open path shares the brush search with the closed path");
    }

    /// The objects looked at for blend modes in an export of a translucent instance of the last of
    /// `levels` symbols. The art of the first is two Multiply squares, and that of each other one is two
    /// instances of the one before. Every instance paints both members of its symbol's art red.
    fn overridden_symbol_visits(levels: usize) -> Result<usize, String> {
        let mut doc = Document::new(100., 100.);
        let layer = Some(doc.layers[0].id);
        let red = |path| SymbolOverride { path, fill: Some(Paint::solid(Color::rgb8(255, 0, 0))), ..Default::default() };
        let mut member = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(10., 10., 50., 50.)), Appearance::default_art());
        member.blend = BlendMode::Multiply;
        for level in 0..levels {
            let mut beside = member.clone();
            beside.id = doc.alloc_id();
            let art = Node::group(doc.alloc_id(), vec![member.into(), beside.into()]);
            let name = format!("Level {level}");
            doc.symbols.push(vectorcraft_doc::Symbol { name: name.clone(), art: art.into(), dynamic: true });
            member = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: name, xf: Affine::IDENTITY });
            member.extras_mut().symbol_overrides = vec![red(vec![0]), red(vec![1])];
        }
        member.opacity = 0.5;
        doc.insert(layer, usize::MAX, member).map_err(|error| error.to_string())?;
        Ok(symbol_blend_visits(&doc))
    }

    /// The art that instances with overrides show is searched once for each symbol, though every symbol
    /// holds two of them and each is a copy with the overrides of the instance around it. Import reads the
    /// 65,536 squares that sixteen symbols draw, so the file is written once, and not again with fewer symbols
    /// inside one another.
    #[test]
    fn nested_overridden_instances_are_searched_for_blend_modes_once() -> Result<(), String> {
        let (few, many) = (overridden_symbol_visits(10)?, overridden_symbol_visits(16)?);
        assert!(few > 10, "each symbol's art is looked at: {few}");
        assert!(many < 2 * few, "{few} visits for 10 symbols and {many} for 16");
        Ok(())
    }

    /// The objects looked at for blend modes in an export of a translucent instance of a symbol that shows
    /// each of `levels` others in turn. The art of the first of those is a Multiply square, and
    /// that of each other one is an instance of the one before.
    fn symbol_of_every_level_visits(levels: usize) -> Result<usize, String> {
        let mut doc = Document::new(100., 100.);
        let layer = Some(doc.layers[0].id);
        let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(10., 10., 50., 50.)), Appearance::default_art());
        art.blend = BlendMode::Multiply;
        let mut members = vec![];
        for level in 0..levels {
            let name = format!("Level {level}");
            doc.symbols.push(vectorcraft_doc::Symbol { name: name.clone(), art: art.into(), dynamic: false });
            art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: name, xf: Affine::IDENTITY });
            let mut member = art.clone();
            member.id = doc.alloc_id();
            members.push(Arc::new(member));
        }
        let all = Node::group(doc.alloc_id(), members);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "All".into(), art: all.into(), dynamic: false });
        let mut top = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "All".into(), xf: Affine::IDENTITY });
        top.opacity = 0.5;
        doc.insert(layer, usize::MAX, top).map_err(|error| error.to_string())?;
        Ok(symbol_blend_visits(&doc))
    }

    /// A symbol that shows many others is not looked at again for each of them that turns out to blend.
    #[test]
    fn a_symbol_of_every_level_is_searched_for_blend_modes_after_them() -> Result<(), String> {
        let (few, many) = (symbol_of_every_level_visits(30)?, symbol_of_every_level_visits(60)?);
        assert!(few > 30, "each symbol's art is looked at: {few}");
        assert!(many < 3 * few, "{few} visits for 30 symbols and {many} for 60");
        Ok(())
    }

    /// The objects looked at for blend modes in an export of `instances` translucent instances of a symbol.
    /// Its art is a square, which each instance gives another blend mode, and a group of `members`
    /// squares. With `nested`, that group also holds an instance of a third symbol whose art blends, and
    /// the export has one translucent instance of a symbol that holds the `instances`.
    fn shared_group_visits(members: usize, instances: usize, nested: bool) -> Result<usize, String> {
        let mut doc = Document::new(100., 100.);
        let layer = Some(doc.layers[0].id);
        let square = |doc: &mut Document| Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(10., 10., 50., 50.)), Appearance::default_art());
        let mut squares: Vec<Node> = (0..members).map(|_| square(&mut doc)).collect();
        squares.last_mut().ok_or("No members")?.blend = BlendMode::Multiply;
        let instance = |doc: &mut Document, symbol: &str| {
            let mut n = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
            n.opacity = 0.5;
            n
        };
        if nested {
            let mut dot = square(&mut doc);
            dot.blend = BlendMode::Multiply;
            doc.symbols.push(vectorcraft_doc::Symbol { name: "Dot".into(), art: dot.into(), dynamic: false });
            squares.push(instance(&mut doc, "Dot"));
        }
        let shared = Node::group(doc.alloc_id(), squares.into_iter().map(Arc::new).collect());
        let beside = square(&mut doc);
        let art = Node::group(doc.alloc_id(), vec![beside.into(), shared.into()]);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Badge".into(), art: art.into(), dynamic: true });
        let mut shown = vec![];
        for blend in BlendMode::ALL.into_iter().filter(|b| *b != BlendMode::Normal).take(instances) {
            let mut n = instance(&mut doc, "Badge");
            n.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], blend: Some(blend), ..Default::default() }];
            shown.push(n);
        }
        if nested {
            let all = Node::group(doc.alloc_id(), shown.into_iter().map(Arc::new).collect());
            doc.symbols.push(vectorcraft_doc::Symbol { name: "All".into(), art: all.into(), dynamic: false });
            shown = vec![instance(&mut doc, "All")];
        }
        for n in shown {
            doc.insert(layer, usize::MAX, n).map_err(|error| error.to_string())?;
        }
        Ok(symbol_blend_visits(&doc))
    }

    /// A group that the art of many instances shares is searched once, whatever they override beside it.
    #[test]
    fn a_group_that_overridden_instances_share_is_searched_for_blend_modes_once() -> Result<(), String> {
        for nested in [false, true] {
            let fifty_more = |instances| Ok::<_, String>(shared_group_visits(60, instances, nested)? - shared_group_visits(10, instances, nested)?);
            let (one, many) = (fifty_more(1)?, fifty_more(15)?);
            assert!(one >= 50, "nested {nested}: the members are looked at: {one}");
            assert_eq!(many, one, "nested {nested}: 50 more members take as many visits for 15 instances as for one");
        }
        Ok(())
    }

    /// The objects looked at for blend modes in an export of `copies` half-opaque groups, each around the
    /// same placed file, whose art is a Multiply square.
    fn placed_file_visits(copies: usize) -> Result<usize, String> {
        use vectorcraft_doc::{ImageBlob, LinkInfo, PlacedDocument, placed_document};

        let mut doc = Document::new(100., 100.);
        let layer = Some(doc.layers[0].id);
        let page = Rect::new(0., 0., 100., 100.);
        let mut square = Node::path(doc.alloc_id(), shapes::rectangle(page), Appearance::default_art());
        square.blend = BlendMode::Multiply;
        let art = Node::group(doc.alloc_id(), vec![square.into()]);
        let p = PlacedDocument {
            link: LinkInfo::new("/art/card.vectorcraft"),
            key: "svg-blend-visits".into(),
            bounding: false,
            page_box: Default::default(),
            width: 100.,
            height: 100.,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", b"svg-blend-visits".to_vec());
        placed_document::prime(&p, blob.bytes.clone(), (Document::new(100., 100.), art, page));
        doc.images.insert(p.key.clone(), blob);
        for _ in 0..copies {
            let placed = Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(p.clone())));
            let mut group = Node::group(doc.alloc_id(), vec![placed.into()]);
            group.opacity = 0.5;
            doc.insert(layer, usize::MAX, group).map_err(|error| error.to_string())?;
        }
        Ok(symbol_blend_visits(&doc))
    }

    /// The art of a placed file is searched once, however many objects show it.
    #[test]
    fn a_file_placed_many_times_is_searched_for_blend_modes_once() -> Result<(), String> {
        let (one, many) = (placed_file_visits(1)?, placed_file_visits(12)?);
        assert!(one > 0, "the file's art is looked at");
        assert_eq!(many, one, "12 copies take as many visits as one");
        Ok(())
    }
}

/// Tests for the limit on the text that copies of symbol art add to one file.
#[cfg(test)]
mod symbol_copy_tests {
    use super::*;
    use craft_geom::shapes;
    use vectorcraft_color::Color;
    use vectorcraft_doc::{Appearance, Dash, NodeId, Symbol};

    #[test]
    fn a_size_step_is_a_power_of_two_that_covers_the_instance() {
        let steps = |a: [f64; 4]| drawn_lengths(Affine::new([a[0], a[1], a[2], a[3], 5.0, 7.0])).map(|s| size_step(s, 0.05));
        assert_eq!(steps([0.6, 0.8, -0.8, 0.6]), [1.0, 1.0], "a turn");
        assert_eq!(steps([0.25, 0.0, 0.0, 3.0]), [0.25, 4.0]);
        assert_eq!(steps([0.0, 0.0, 0.0, 1.0]), [2f64.powi(-60), 1.0], "a flat instance");
        assert_eq!(steps([10_000.0, 0.0, 0.0, 1.0]), [16_384.0, 1.0]);
        assert_eq!(steps([2.003, 0.0, 0.0, 2.2]), [2.0, 4.0], "a tile's pixels rounded up");
        assert_eq!(size_step(1.03, 0.05), 1.0, "canvas scale");
        assert_eq!(size_step(1.03, 1e-6), 2.0, "page scale");
        assert_eq!(steps([1.0, 0.0, 1.0, 1.0]), [1.0, 2.0], "a slant lengthens only the y axis");
        assert_eq!(steps([f64::NAN, 0.0, 0.0, f64::INFINITY]), [1.0, 1.0]);
    }

    fn square(doc: &mut Document) -> Node {
        let ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), ap)
    }

    fn placed(id: NodeId, symbol: &str, xf: Affine) -> Node {
        Node::new(id, NodeKind::SymbolInstance { symbol: symbol.into(), xf })
    }

    /// [`placed`] at half opacity: a knockout group hides what is below it through a mask with its
    /// shape, which an opaque element doesn't need ([`knockout_opacity`]).
    fn see_through(id: NodeId, symbol: &str, xf: Affine) -> Node {
        let mut n = placed(id, symbol, xf);
        n.opacity = 0.5;
        n
    }

    fn add_symbol(doc: &mut Document, name: &str, art: Node) {
        doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    }

    /// A document with an instance of the last of the symbols "S0", a stroked square, and "S1" to
    /// "S`levels`", whose art is four instances of the symbol before it, made by `member` from
    /// the level, the member's number and an instance where the symbol has it.
    fn nested(levels: usize, member: impl Fn(usize, usize, &mut Node)) -> Document {
        let mut doc = Document::new(300.0, 200.0);
        let art = square(&mut doc);
        add_symbol(&mut doc, "S0", art);
        for level in 1..=levels {
            let mut members = vec![];
            for i in 0..4 {
                let mut n = placed(doc.alloc_id(), &format!("S{}", level - 1), Affine::IDENTITY);
                member(level, i, &mut n);
                members.push(Arc::new(n));
            }
            let art = Node::group(doc.alloc_id(), members);
            add_symbol(&mut doc, &format!("S{level}"), art);
        }
        add_instance(&mut doc, &format!("S{levels}"), Affine::IDENTITY);
        doc
    }

    fn add_instance(doc: &mut Document, symbol: &str, xf: Affine) {
        let n = placed(doc.alloc_id(), symbol, xf);
        doc.insert(Some(doc.layers[0].id), usize::MAX, n).unwrap();
    }

    /// The SVG of `doc` with at most `limit` bytes of copied symbol art, and whether it warns that
    /// some was left out.
    fn export_within(limit: usize, doc: &Document) -> (String, bool) {
        let (out, warned) = export_images_within(limit, doc, crate::ImageMode::Embed);
        (out.svg, warned)
    }

    /// [`export_within`] with its images written as `images` says.
    fn export_images_within(limit: usize, doc: &Document, images: crate::ImageMode) -> (crate::Output, bool) {
        export_options_within(limit, doc, &crate::ExportOptions { images, ..Default::default() })
    }

    /// [`export_within`] with the export options `opts`.
    fn export_options_within(limit: usize, doc: &Document, opts: &crate::ExportOptions) -> (crate::Output, bool) {
        let whole = SYMBOL_TEXT_LIMIT.replace(limit);
        let out = crate::export_full(doc, opts, None);
        SYMBOL_TEXT_LIMIT.set(whole);
        let warned = out.warnings.iter().any(|w| w == SYMBOL_TEXT);
        (out, warned)
    }

    /// An instance uses a definition that lacks nested art only where no other one is written, also when the
    /// other one is sampled for another size and when the file takes more definitions.
    #[test]
    fn a_symbol_definition_without_its_nested_art_is_used_last() {
        /// The id of a definition, where its art is cut, and the scale that it is sampled for.
        type Def<'a> = (&'a str, Option<(u32, u32)>, f64);
        let sizes = ImageSizes::of(Affine::IDENTITY, Affine::IDENTITY);
        let written = |id: &str, cut_at: Option<(u32, u32)>, scale: f64| WrittenSymbol {
            id: id.into(),
            filter_dependent: false,
            nodes: 0,
            nesting: PatternNesting { at: 0, levels: 0 },
            in_link: false,
            links: None,
            sampled: crate::export::SampledFor { canvas: None, page: Some(crate::export::DrawnSize::of(Affine::scale(scale))) },
            in_mask: None,
            copies: 0,
            masks: vec![],
            art: ArtNesting { cut_at, ..Default::default() },
        };
        let used = |ids: &[Def<'_>], text_left: bool, any_art: bool| {
            let defs: [Vec<WrittenSymbol>; 2] = [ids.iter().map(|(id, cut_at, scale)| written(id, *cut_at, *scale)).collect(), vec![]];
            let at = ArtPosition { any_art, ..Default::default() };
            written_symbol(&defs, 0, &sizes, text_left, at, |w| w.art.serves(at)).map(|w| w.id.clone())
        };
        let cut_at = Some((MAX_SYMBOL_NEST, 0));
        let (cut, whole, whole_for_another_size) = (("cut", cut_at, 1.0), ("whole", None, 1.0), ("whole for another size", None, 4.0));
        for text_left in [false, true] {
            for other in [whole, whole_for_another_size] {
                assert_eq!(used(&[cut, other], text_left, true).as_deref(), Some(other.0), "after the cut one, text left: {text_left}");
                assert_eq!(used(&[other, cut], text_left, true).as_deref(), Some(other.0), "before the cut one, text left: {text_left}");
            }
            assert_eq!(used(&[cut], text_left, true).as_deref(), Some("cut"), "text left: {text_left}");
            assert_eq!(used(&[cut], text_left, false), None, "text left: {text_left}");
        }
        // While the file takes more definitions, one is written for a size that none is sampled for.
        assert_eq!(used(&[whole_for_another_size], true, true), None);
        assert_eq!(used(&[whole_for_another_size], false, true).as_deref(), Some("whole for another size"));
    }

    /// At the text limit, an instance in too many others for its symbol's definition is left out.
    #[test]
    fn symbols_stay_within_their_depth_at_the_text_limit() {
        use craft_svg::tree::usvg::roxmltree::{Document as Xml, Node as Element, ParsingOptions};

        /// How many `<use>` elements are in one another in `e`, references followed.
        fn nested_uses<'a, 'i>(xml: &'a Xml<'i>, e: Element<'a, 'i>) -> usize {
            let target = e.attribute(("http://www.w3.org/1999/xlink", "href")).and_then(|href| href.strip_prefix('#'));
            let used = target.filter(|_| e.has_tag_name("use")).and_then(|id| xml.descendants().find(|d| d.attribute("id") == Some(id)));
            let own = usize::from(used.is_some());
            let drawn = e.children().filter(|c| !c.has_tag_name("defs") && !c.has_tag_name("symbol"));
            own + drawn.chain(used.into_iter().flat_map(|u| u.children())).map(|c| nested_uses(xml, c)).max().unwrap_or(0)
        }

        let mut doc = Document::new(100.0, 100.0);
        let look = Appearance::basic(Paint::solid(Color::rgb8(18, 171, 52)), Paint::None, 0.0);
        let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
        for level in 1..=60 {
            let name = format!("Level {level}");
            doc.symbols.push(Symbol { name: name.clone(), art: std::sync::Arc::new(art), dynamic: false });
            art = placed(doc.alloc_id(), &name, Affine::IDENTITY);
        }
        add_instance(&mut doc, "Level 40", Affine::IDENTITY);
        add_instance(&mut doc, "Level 60", Affine::IDENTITY);
        let (svg, warned) = vectorcraft_doc::depth::with_deep_stack(|| export_within(0, &doc));
        let xml = Xml::parse_with_options(&svg, ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
        assert_eq!((nested_uses(&xml, xml.root_element()), warned), (40, true), "{svg}");
    }

    /// At the text limit, a scaled instance uses the base definition's gradient image.
    #[test]
    fn symbol_instances_share_a_gradient_image_at_the_text_limit() {
        use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};

        let mut doc = Document::new(300.0, 200.0);
        doc.raster_effects_ppi = 72.0;
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let gradient = Gradient { dither: true, ..Gradient::new(GradientKind::Linear, stops) };
        let fill = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
        let art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill, Paint::None, 0.0));
        add_symbol(&mut doc, "Mark", art);
        add_instance(&mut doc, "Mark", Affine::IDENTITY);
        add_instance(&mut doc, "Mark", Affine::translate((20.0, 0.0)) * Affine::scale(4.0));

        let (out, _) = export_options_within(0, &doc, &crate::ExportOptions::default());
        assert_eq!(out.svg.matches("<use ").count(), 2);
        assert_eq!(out.svg.matches("<symbol ").count(), 1);
        assert!(out.warnings.iter().any(|w| w == SHARED_IMAGE_SIZE), "{:?}", out.warnings);
    }

    /// Scaled instances of stroked art can't share a definition, so five levels of four write the
    /// innermost square 4^5 times. With a small limit the file holds the copies that fit and a
    /// warning, and a later instance that shares a definition is still written.
    #[test]
    fn nested_copies_of_symbol_art_stop_at_the_limit() {
        let scale = |_, i: usize, n: &mut Node| {
            if let NodeKind::SymbolInstance { xf, .. } = &mut n.kind {
                *xf = Affine::translate((i as f64 * 3.0, 0.0)) * Affine::scale(1.1);
            }
        };
        let mut doc = nested(5, scale);
        add_instance(&mut doc, "S0", Affine::translate((200.0, 100.0)));
        let (svg, warned) = export_within(MAX_SYMBOL_TEXT, &doc);
        assert_eq!(svg.matches("<rect").count(), 1024 + 1);
        assert_eq!((svg.matches("<symbol ").count(), svg.matches("<use ").count()), (2, 2));
        assert!(!warned);

        let limit = 20_000;
        assert!(svg.len() > 2 * limit);
        let (svg, warned) = export_within(limit, &doc);
        assert!(warned);
        assert!(svg.len() < 2 * limit, "{}", svg.len());
        let squares = svg.matches("<rect").count();
        assert!(squares > 2 && squares < 1024, "{squares}");
        assert_eq!((svg.matches("<symbol ").count(), svg.matches("<use ").count()), (2, 2));
    }

    /// Three levels of four instances that scale their art's strokes by different primes, so the
    /// innermost square is drawn at 4^3 scales.
    fn nested_scales() -> Document {
        const SCALES: [[f64; 4]; 3] = [[2.0, 3.0, 5.0, 7.0], [11.0, 13.0, 17.0, 19.0], [23.0, 29.0, 31.0, 37.0]];
        nested(3, |level, i, n| n.scale_art_strokes(SCALES[level - 1][i]))
    }

    /// Instances that scale their art's strokes share a definition for each scale, and nested ones
    /// multiply their scales, so the innermost square is defined 4^3 times. Those definitions stop
    /// at the same limit.
    #[test]
    fn nested_definitions_of_scaled_strokes_stop_at_the_limit() {
        let doc = nested_scales();
        let (svg, warned) = export_within(MAX_SYMBOL_TEXT, &doc);
        assert_eq!(svg.matches("<rect").count(), 64);
        assert_eq!(svg.matches("<symbol ").count(), 1 + 4 + 16 + 64);
        assert!(!warned);

        let (svg, warned) = export_within(2_000, &doc);
        assert!(warned);
        let (squares, symbols) = (svg.matches("<rect").count(), svg.matches("<symbol ").count());
        assert!((1..64).contains(&squares) && symbols < 85, "{squares} squares, {symbols} symbols");
    }

    /// CSS classes and style entities hold the declarations of the copies outside their elements,
    /// and each scale of a stroke has its own. With a long dash list the declarations reach a limit
    /// that the rest of the elements stays well under. With a class, each element also has its list as
    /// an attribute, for readers that skip `<style>`.
    #[test]
    fn style_declarations_of_symbol_copies_count_toward_the_limit() {
        let mut doc = nested_scales();
        for item in &mut Arc::make_mut(&mut doc.symbols[0].art).appearance.items {
            if let AppearanceItem::Stroke(s) = item {
                s.dash = Some(Dash { pattern: [1.0, 2.0].repeat(500), ..Default::default() });
            }
        }
        // The length of each dash list in the file.
        let dashes = |svg: &str| -> Vec<usize> {
            svg.split("stroke-dasharray:").skip(1).map(|rest| rest.find([';', '"', '}']).unwrap_or(rest.len())).collect()
        };
        let limit = 100_000;
        for styling in [crate::Styling::InternalCss, crate::Styling::StyleEntities] {
            let opts = crate::ExportOptions { styling, ..Default::default() };
            let (whole, warned) = export_options_within(MAX_SYMBOL_TEXT, &doc, &opts);
            let lists = dashes(&whole.svg);
            assert_eq!((lists.len(), warned), (64, false), "{styling:?}");
            let listed: usize = lists.iter().sum();
            let attributes: Vec<usize> =
                whole.svg.split("stroke-dasharray=\"").skip(1).map(|rest| rest.find('"').expect("the end of the list")).collect();
            assert_eq!(attributes.len(), if styling == crate::Styling::InternalCss { 64 } else { 0 }, "{styling:?}");
            let rest = whole.svg.len() - listed - attributes.iter().sum::<usize>();
            assert!(listed > 2 * limit && rest < limit / 2, "{styling:?}: {listed} and {rest} of {}", whole.svg.len());

            let (out, warned) = export_options_within(limit, &doc, &opts);
            assert!(warned, "{styling:?}");
            let kept = dashes(&out.svg).len();
            assert!((1..64).contains(&kept) && out.svg.len() < limit * 3 / 2, "{styling:?}: {kept} lists, {} bytes", out.svg.len());
        }
    }

    /// Hidden objects write nothing, but copying them takes time: they count toward the limit. Of
    /// four instances whose art holds 3,000 hidden squares, the first is written and reaches a
    /// limit of 3,000 bytes.
    #[test]
    fn hidden_objects_in_symbol_art_count_toward_the_limit() {
        let mut doc = Document::new(300.0, 200.0);
        let shown = square(&mut doc);
        let mut hidden = square(&mut doc);
        hidden.visible = false;
        let hidden = Arc::new(hidden);
        let mut members = vec![hidden; 3_000];
        members.push(Arc::new(shown));
        let art = Node::group(doc.alloc_id(), members);
        add_symbol(&mut doc, "Mark", art);
        for i in 0..4 {
            add_instance(&mut doc, "Mark", Affine::translate((f64::from(i) * 30.0, 0.0)) * Affine::scale(2.0));
        }
        let (svg, warned) = export_within(MAX_SYMBOL_TEXT, &doc);
        assert_eq!((svg.matches("<rect").count(), warned), (4, false));
        let (svg, warned) = export_within(3_000, &doc);
        assert_eq!((svg.matches("<rect").count(), warned), (1, true));
    }

    /// An instance in bent art that paints an object of its symbol with a pattern of images, or with a contour
    /// gradient, can draw a bent image. One that paints it with a plain color cannot.
    #[test]
    fn bent_instances_hold_the_images_that_their_overrides_paint() {
        use vectorcraft_color::{ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop};
        use vectorcraft_doc::{Effect, ImageObject, PatternDef};

        let mut doc = Document::new(100.0, 100.0);
        let art = square(&mut doc);
        add_symbol(&mut doc, "Mark", art);
        let im =
            ImageObject { key: "pic".into(), width: 4, height: 4, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let image = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(im)));
        doc.patterns.push(PatternDef::new("Pictures", vec![Arc::new(image)]));
        let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
        let contour = Paint::Gradient(Box::new(GradientPaint { contour: Some(ContourGradient::default()), ..GradientPaint::new(gradient) }));
        let pattern = Paint::Pattern { pattern: "Pictures".into(), xf: Affine::IDENTITY };
        let id = doc.alloc_id();
        let holds = |bent: bool, fill: Option<&Paint>, stroke: Option<&Paint>| {
            let mut n = placed(id, "Mark", Affine::IDENTITY);
            n.extras_mut().symbol_overrides = vec![SymbolOverride { fill: fill.cloned(), stroke: stroke.cloned(), ..Default::default() }];
            if bent {
                n.appearance.effects.push(Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 20}), visible: true });
            }
            let find = |name: &str| doc.symbols.iter().find(|s| s.name == name);
            holds_warp_pieces(&doc, &find, vec![&n])
        };
        for paint in [&pattern, &contour] {
            assert!(holds(true, Some(paint), None), "fill {paint:?}");
            assert!(holds(true, None, Some(paint)), "stroke {paint:?}");
            assert!(!holds(false, Some(paint), None), "without a warp {paint:?}");
        }
        assert!(!holds(true, Some(&Paint::solid(Color::BLACK)), None));
    }

    /// A contour gradient is drawn as pixels at each instance's own size: those images count toward
    /// the limit, in the file or next to it. The first of four instances reaches a limit that the
    /// text of all four stays under.
    #[test]
    fn images_made_for_symbol_copies_count_toward_the_limit() {
        use vectorcraft_color::{ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop};

        let mut doc = Document::new(1000.0, 300.0);
        doc.raster_effects_ppi = 300.0;
        let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]);
        let contour = Some(ContourGradient { direction: ContourDirection::Inward, distance: 50.0, ..Default::default() });
        let paint = Paint::Gradient(Box::new(GradientPaint { contour, ..GradientPaint::new(gradient) }));
        let art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(paint, Paint::None, 0.0));
        add_symbol(&mut doc, "Mark", art);
        for i in 0..4 {
            add_instance(&mut doc, "Mark", Affine::translate((f64::from(i) * 240.0, 0.0)) * Affine::scale(20.0 + f64::from(i)));
        }
        let limit = 1_500;
        let hrefs =
            |svg: &str| -> Vec<usize> { svg.split("href=\"data:").skip(1).map(|rest| rest.split('"').next().unwrap_or_default().len()).collect() };
        let (whole, warned) = export_images_within(MAX_SYMBOL_TEXT, &doc, crate::ImageMode::Embed);
        let images = hrefs(&whole.svg);
        assert_eq!((images.len(), warned), (4, false));
        assert!(images[0] > limit, "one image is past the limit: {images:?}");
        let (out, warned) = export_images_within(limit, &doc, crate::ImageMode::Embed);
        assert_eq!((hrefs(&out.svg).len(), warned), (1, true));

        let (whole, warned) = export_images_within(MAX_SYMBOL_TEXT, &doc, crate::ImageMode::Link);
        assert_eq!((whole.linked.len(), warned), (4, false));
        assert!(whole.linked[0].bytes.len() > limit, "one file is past the limit");
        let (out, warned) = export_images_within(limit, &doc, crate::ImageMode::Link);
        assert_eq!((out.linked.len(), warned), (1, true));
    }

    /// A `size` × `size` pixel PNG in shades of gray that compress badly.
    fn gray_noise(size: u32) -> vectorcraft_doc::ImageBlob {
        let mut seed = 1_u32;
        let image = image::GrayImage::from_fn(size, size, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Luma([(seed >> 24) as u8])
        });
        // Through the image crate, so a gray image stays gray (colorizing reads gray images only).
        let mut png = vec![];
        image::DynamicImage::ImageLuma8(image).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        vectorcraft_doc::ImageBlob::png(png)
    }

    fn image_object(key: &str, size: u32) -> vectorcraft_doc::ImageObject {
        let placement = Default::default();
        vectorcraft_doc::ImageObject { key: key.into(), width: size, height: size, xf: Affine::IDENTITY, link: None, placement, pixels: None }
    }

    /// SVG Tiny has no symbols and holds a colorized image in its color, so each color in copied art
    /// is an image of its own. The first of four reaches a limit that the text of all four stays
    /// under, in the file or next to it.
    #[test]
    fn colorized_images_in_symbol_copies_count_toward_the_limit() {
        let mut doc = Document::new(300.0, 200.0);
        doc.images.insert("noise".into(), gray_noise(64));
        for i in 0..4_u8 {
            let mut art = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image_object("noise", 64))));
            art.extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb8(60 * i, 0, 200))));
            let name = format!("Mark {i}");
            add_symbol(&mut doc, &name, art);
            add_instance(&mut doc, &name, Affine::translate((f64::from(i) * 70.0, 0.0)));
        }
        let limit = 3_000;
        for images in [crate::ImageMode::Embed, crate::ImageMode::Link] {
            let opts = crate::ExportOptions { profile: crate::Profile::Tiny12, images, ..Default::default() };
            let drawn = |out: &crate::Output| out.svg.matches("<image").count();
            let (whole, warned) = export_options_within(MAX_SYMBOL_TEXT, &doc, &opts);
            assert_eq!((drawn(&whole), warned), (4, false), "{images:?}");
            if images == crate::ImageMode::Link {
                assert!(whole.svg.len() < limit, "the text stays under the limit: {}", whole.svg.len());
                assert_eq!(whole.linked.len(), 4);
                assert!(whole.linked[0].bytes.len() > limit, "one file is past the limit");
            }
            let (out, warned) = export_options_within(limit, &doc, &opts);
            assert_eq!((drawn(&out), warned), (1, true), "{images:?}");
        }
    }

    /// A symbol that holds the pieces of a bent image has a definition for each size on the page.
    /// The first of four sizes reaches the limit. The others share the definition at the symbol's own
    /// size, so no instance is left out.
    #[test]
    fn definitions_of_bent_images_for_a_size_of_their_own_stop_at_the_limit() {
        let mut doc = Document::new(300.0, 200.0);
        doc.images.insert("noise".into(), gray_noise(8));
        let im = image_object("noise", 8);
        let photo = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(im.clone())));
        let art = vectorcraft_doc::live::mesh_warp_image(&photo, &im, &|p| p, 4, false, false);
        add_symbol(&mut doc, "Mark", art);
        for i in 0..4 {
            add_instance(&mut doc, "Mark", Affine::translate((f64::from(i) * 60.0, 0.0)) * Affine::scale(2.0 + f64::from(i)));
        }
        add_instance(&mut doc, "Mark", Affine::translate((0.0, 100.0)));
        let drawn = |svg: &str| (svg.matches("<symbol ").count(), svg.matches("xlink:href=\"#Mark").count());
        let opts = crate::ExportOptions::default();
        for (limit, symbols) in [(MAX_SYMBOL_TEXT, 5), (1, 2)] {
            let (out, warned) = export_options_within(limit, &doc, &opts);
            assert_eq!((drawn(&out.svg), warned), ((symbols, 5), false), "{limit}: {}", out.svg);
            let shared = out.warnings.iter().any(|w| w.contains("share a definition at another size"));
            assert_eq!(shared, symbols < 5, "{limit}: {:?}", out.warnings);
        }
    }

    /// Instances that scale the strokes of the art have definitions of their own, also at the
    /// symbol's own size. Past the limit they share the one the first of them wrote, and the export
    /// warns of faint lines. One with another stroke scale has none and is left out.
    #[test]
    fn bent_images_with_scaled_strokes_share_a_definition_past_the_limit() {
        let mut doc = Document::new(300.0, 200.0);
        doc.images.insert("noise".into(), gray_noise(8));
        let im = image_object("noise", 8);
        let photo = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(im.clone())));
        let art = vectorcraft_doc::live::mesh_warp_image(&photo, &im, &|p| p, 4, false, false);
        add_symbol(&mut doc, "Mark", art);
        for (x, size, strokes) in [(0.0, 2.0, 2.0), (60.0, 3.0, 2.0), (120.0, 1.0, 2.0), (180.0, 2.0, 3.0)] {
            let mut n = placed(doc.alloc_id(), "Mark", Affine::translate((x, 0.0)) * Affine::scale(size));
            n.scale_art_strokes(strokes);
            doc.insert(Some(doc.layers[0].id), usize::MAX, n).unwrap();
        }
        let drawn = |svg: &str| (svg.matches("<symbol ").count(), svg.matches("xlink:href=\"#Mark").count());
        let opts = crate::ExportOptions::default();
        for (limit, expected) in [(MAX_SYMBOL_TEXT, (4, 4)), (1, (1, 3))] {
            let (out, warned) = export_options_within(limit, &doc, &opts);
            assert_eq!((drawn(&out.svg), warned), (expected, limit == 1), "{limit}: {}", out.svg);
            let shared = out.warnings.iter().any(|w| w.contains("share a definition at another size"));
            assert_eq!(shared, limit == 1, "{limit}: {:?}", out.warnings);
        }
    }

    /// A knockout shape uses the definitions its element was written with, so they count once: here
    /// one with nearly all the text of a copy. A limit of one and a half times that definition holds
    /// a copy in a knockout group and one after it.
    #[test]
    fn a_definition_in_a_copy_counts_once_with_a_knockout_shape() {
        let mut doc = Document::new(300.0, 200.0);
        let mut squares = vec![];
        for _ in 0..60 {
            squares.push(Arc::new(square(&mut doc)));
        }
        let art = Node::group(doc.alloc_id(), squares);
        add_symbol(&mut doc, "Big", art);
        // At twice its size, the stroked parent can't share a definition, while the art in it is
        // back at its own size.
        let members = vec![Arc::new(square(&mut doc)), Arc::new(placed(doc.alloc_id(), "Big", Affine::scale(0.5)))];
        let art = Node::group(doc.alloc_id(), members);
        add_symbol(&mut doc, "Parent", art);
        let below = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
        let below = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), below);
        let top = see_through(doc.alloc_id(), "Parent", Affine::translate((10.0, 10.0)) * Affine::scale(2.0));
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(below), Arc::new(top)]);
        group.knockout = vectorcraft_doc::Knockout::On;
        doc.insert(Some(doc.layers[0].id), usize::MAX, group).unwrap();
        add_instance(&mut doc, "Parent", Affine::translate((200.0, 100.0)) * Affine::scale(2.0));

        let (svg, warned) = export_within(MAX_SYMBOL_TEXT, &doc);
        // The definition, used by the element, its shape and the copy after the group.
        assert_eq!((svg.matches("<symbol ").count(), svg.matches("xlink:href=\"#Big\"").count(), warned), (1, 3, false), "{svg}");
        let from = svg.find("<symbol ").expect("a definition");
        let definition = svg[from..].find("</symbol>").expect("its end");
        assert!(definition > 3_000, "{definition}");
        assert!(!export_within(definition * 3 / 2, &doc).1);
        assert!(export_within(definition, &doc).1);
    }

    /// The objects of a copy nested in another add to the text of the outer one: here 3,000 hidden
    /// squares and the text of 40 squares, which together reach a limit that neither reaches.
    #[test]
    fn objects_of_a_nested_copy_add_to_the_text_around_it() {
        let mut doc = Document::new(300.0, 200.0);
        let shown = square(&mut doc);
        let mut hidden = square(&mut doc);
        hidden.visible = false;
        let hidden = Arc::new(hidden);
        let mut members = vec![hidden; 3_000];
        members.push(Arc::new(shown));
        let art = Node::group(doc.alloc_id(), members);
        add_symbol(&mut doc, "Child", art);
        let mut members = vec![Arc::new(placed(doc.alloc_id(), "Child", Affine::scale(2.0)))];
        for _ in 0..40 {
            members.push(Arc::new(square(&mut doc)));
        }
        let art = Node::group(doc.alloc_id(), members);
        add_symbol(&mut doc, "Parent", art);
        add_instance(&mut doc, "Parent", Affine::scale(2.0));
        let alone = export_within(MAX_SYMBOL_TEXT, &doc).0;
        assert_eq!(alone.matches("<rect").count(), 41);
        let mark = square(&mut doc);
        add_symbol(&mut doc, "Mark", mark);
        add_instance(&mut doc, "Mark", Affine::translate((200.0, 100.0)) * Affine::scale(2.0));
        let (svg, warned) = export_within(3_000 + alone.len() / 2, &doc);
        assert_eq!((svg.matches("<rect").count(), warned), (41, true), "{}", alone.len());
    }

    /// An instance written in a knockout group is written in its knockout shape too, also when it
    /// reached the limit itself. One left out of the group is left out of both. Two instances that
    /// are the group's own elements and two in one translucent group behave the same.
    #[test]
    fn a_knockout_shape_holds_the_copies_its_element_holds() {
        for grouped in [false, true] {
            let mut doc = Document::new(300.0, 200.0);
            let art = square(&mut doc);
            add_symbol(&mut doc, "Mark", art);
            let below = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
            let below = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), below);
            let mut tops = vec![];
            for x in [10.0, 60.0] {
                tops.push(Arc::new(see_through(doc.alloc_id(), "Mark", Affine::translate((x, 10.0)) * Affine::scale(2.0))));
            }
            if grouped {
                let mut top = Node::group(doc.alloc_id(), tops);
                (top.opacity, top.knockout) = (0.5, vectorcraft_doc::Knockout::Off);
                tops = vec![Arc::new(top)];
            }
            tops.insert(0, Arc::new(below));
            let mut group = Node::group(doc.alloc_id(), tops);
            group.knockout = vectorcraft_doc::Knockout::On;
            doc.insert(Some(doc.layers[0].id), usize::MAX, group).unwrap();
            let strokes = |svg: &str| svg.matches("stroke=\"").count();
            let (svg, warned) = export_within(MAX_SYMBOL_TEXT, &doc);
            assert_eq!((strokes(&svg), warned), (4, false), "grouped: {grouped}, {svg}");
            let (svg, warned) = export_within(1, &doc);
            assert_eq!((strokes(&svg), warned), (2, true), "grouped: {grouped}, {svg}");

            // The text of a shape counts: the first copy reaches a limit nearly twice as high as
            // without knockout.
            let enough = |doc: &Document| (1..5_000).find(|limit| !export_within(*limit, doc).1).expect("a limit that holds both copies");
            let knockout = enough(&doc);
            let id = doc.layers[0].children().expect("a layer has children")[0].id;
            doc.node_mut(id).expect("the group").knockout = vectorcraft_doc::Knockout::Off;
            let plain = enough(&doc);
            assert!(knockout * 2 > plain * 3, "grouped: {grouped}, {knockout} with knockout, {plain} without");
        }
    }

    /// Adds the symbol "Mark", a clear contour gradient under a square with `mask` as its opacity mask, and
    /// returns [`filtered_mark`].
    fn add_mark(doc: &mut Document, mask: Node) -> Node {
        use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};

        let clear = |at, color| GradientStop { opacity: 0.0, ..GradientStop::new(at, color) };
        let gradient = Gradient::new(GradientKind::Contour, vec![clear(0.0, Color::BLACK), clear(1.0, Color::WHITE)]);
        let filled = |doc: &mut Document, size: f64, paint| {
            Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, size, size)), Appearance::basic(paint, Paint::None, 0.0))
        };
        let contour = filled(doc, 50.0, Paint::Gradient(Box::new(GradientPaint::new(gradient))));
        let masked = filled(doc, 30.0, Paint::solid(Color::BLACK)).with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        let art = Node::group(doc.alloc_id(), vec![Arc::new(contour), Arc::new(masked)]);
        add_symbol(doc, "Mark", art);
        filtered_mark(doc)
    }

    /// A knockout group with an SVG filter, a white square under a see-through instance of "Mark". The symbol
    /// is written once for the filter and once for the knockout shape of the instance, which uses the masks
    /// of the first.
    fn filtered_mark(doc: &mut Document) -> Node {
        let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
        let below = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), white);
        let mark = see_through(doc.alloc_id(), "Mark", Affine::IDENTITY);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(below), Arc::new(mark)]);
        group.knockout = vectorcraft_doc::Knockout::On;
        let xml = r##"<filter id="f" filterUnits="objectBoundingBox" primitiveUnits="objectBoundingBox" x="0" y="0" width="1" height="1"><feFlood flood-color="#ff0000" x="0" y="0" width="1" height="1"/></filter>"##;
        group.appearance.effects.push(vectorcraft_doc::Effect { id: "svg.filter".into(), params: serde_json::json!({ "xml": xml }), visible: true });
        group
    }

    /// The masks of a symbol that is used as deep as symbols may nest lack the symbol in them. The
    /// definitions written there serve no instance on the page, neither as they are nor by their masks.
    #[test]
    fn masks_without_their_nested_symbol_are_not_used_where_it_fits() {
        const DEEPEST: u32 = 3;
        // How often a masked object uses a mask without art.
        let empty = |svg: &str| -> usize {
            let masks = svg.split("<mask id=\"").skip(1).filter_map(|m| m.split("</mask>").next()?.split_once('"'));
            masks.filter(|(_, art)| !art.contains("<use")).map(|(id, _)| svg.matches(&format!("mask=\"url(#{id})\"")).count()).sum()
        };
        let written = |deep: bool, page: Option<bool>| {
            let mut doc = Document::new(300.0, 200.0);
            let art = square(&mut doc);
            add_symbol(&mut doc, "Square", art);
            let mask = placed(doc.alloc_id(), "Square", Affine::IDENTITY);
            let mut nested = add_mark(&mut doc, mask);
            for level in 0..DEEPEST {
                let name = format!("Level {level}");
                add_symbol(&mut doc, &name, nested);
                nested = placed(doc.alloc_id(), &name, Affine::IDENTITY);
            }
            let on_page = page.map(|knocked| if knocked { filtered_mark(&mut doc) } else { placed(doc.alloc_id(), "Mark", Affine::IDENTITY) });
            let layer = doc.layers[0].id;
            for n in deep.then_some(nested).into_iter().chain(on_page) {
                doc.insert(Some(layer), usize::MAX, n).unwrap();
            }
            let limits = super::super::Limits { bytes: None, symbols: DEEPEST };
            let svg = super::super::write(&doc, &doc, &Default::default(), None, "", (None, None), limits).0.svg;
            // Only the square has a stroke.
            let counts = (svg.matches("<symbol ").count(), svg.matches("stroke=\"").count(), empty(&svg));
            (svg, counts)
        };
        let (svg, (symbols, squares, cut)) = written(true, None);
        assert_eq!((symbols, squares), (DEEPEST as usize + 2, 0), "{svg}");
        assert!(cut > 0, "{svg}");
        for knocked in [false, true] {
            let (svg, (_, squares, none_cut)) = written(false, Some(knocked));
            assert_eq!((squares, none_cut), (1, 0), "on the page alone, in a knockout group: {knocked}, {svg}");
            let (svg, (_, squares, still_cut)) = written(true, Some(knocked));
            assert_eq!((squares, still_cut), (1, cut), "after the deep one, in a knockout group: {knocked}, {svg}");
        }
    }

    /// A mask holds as many patterns in one another as tiles may nest. In a tile, which is one more, its symbol is
    /// written again with the innermost pattern as one color, though a definition on the page uses that mask.
    #[test]
    fn a_definition_counts_the_patterns_in_the_masks_that_it_uses_again() {
        use vectorcraft_doc::pattern::{MAX_TILE_DEPTH, NESTED_WARNING, pattern_paint};
        for (on_page, in_tile) in [(true, false), (false, true), (true, true)] {
            let mut doc = Document::new(300.0, 200.0);
            let filled = |doc: &mut Document, size: f64, paint| {
                Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, size, size)), Appearance::basic(paint, Paint::None, 0.0))
            };
            let mut paint = Paint::solid(Color::BLACK);
            for level in 0..MAX_TILE_DEPTH {
                let name = format!("Dots {level}");
                let art = filled(&mut doc, 10.0, paint);
                doc.patterns.push(vectorcraft_doc::PatternDef::new(&name, vec![Arc::new(art)]));
                paint = pattern_paint(&name);
            }
            let mask = filled(&mut doc, 30.0, paint);
            let group = add_mark(&mut doc, mask);
            let mark = placed(doc.alloc_id(), "Mark", Affine::IDENTITY);
            let mut tile = vectorcraft_doc::PatternDef::new("Marks", vec![Arc::new(mark)]);
            tile.tile = Rect::new(0.0, 0.0, 50.0, 50.0);
            doc.patterns.push(tile);
            let fill = filled(&mut doc, 100.0, pattern_paint("Marks"));
            let layer = doc.layers[0].id;
            for n in on_page.then_some(group).into_iter().chain(in_tile.then_some(fill)) {
                doc.insert(Some(layer), usize::MAX, n).unwrap();
            }
            let limits = super::super::Limits { bytes: None, symbols: MAX_SYMBOL_NEST };
            let out = super::super::write(&doc, &doc, &Default::default(), None, "", (None, None), limits).0;
            let cut = out.warnings.iter().any(|w| w == NESTED_WARNING);
            assert_eq!(cut, in_tile, "on the page: {on_page}, in a tile: {in_tile}, {:?}", out.warnings);
        }
    }

    /// In a live SVG filter, art with a clear contour gradient has a definition of its own, so the
    /// knockout shape of an instance there, which the filter doesn't run on, writes another. That
    /// one holds the same copies, whose text counts, and uses the masks of the first: those of its
    /// knockout group and its masked object aren't written again.
    #[test]
    fn a_definition_written_for_a_knockout_shape_holds_the_copies_of_the_first() {
        use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};

        let mut doc = Document::new(300.0, 200.0);
        let art = square(&mut doc);
        add_symbol(&mut doc, "Square", art);
        let knockout = |doc: &mut Document, top: Node| {
            let below = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
            let below = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), below);
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(below), Arc::new(top)]);
            group.knockout = vectorcraft_doc::Knockout::On;
            group
        };
        let clear = |at, color| GradientStop { opacity: 0.0, ..GradientStop::new(at, color) };
        let gradient = Gradient::new(GradientKind::Contour, vec![clear(0.0, Color::BLACK), clear(1.0, Color::WHITE)]);
        let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
        let contour = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::basic(paint, Paint::None, 0.0));
        let copy = |doc: &mut Document| placed(doc.alloc_id(), "Square", Affine::translate((10.0, 10.0)) * Affine::scale(2.0));
        let top = see_through(doc.alloc_id(), "Square", Affine::translate((10.0, 10.0)) * Affine::scale(2.0));
        let inner = knockout(&mut doc, top);
        let mask = OpacityMask::new(copy(&mut doc), true);
        let fill = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let masked = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), fill).with_mask(Some(Box::new(mask)));
        let art = Node::group(doc.alloc_id(), vec![Arc::new(contour), Arc::new(inner), Arc::new(masked)]);
        add_symbol(&mut doc, "Mark", art);
        let mark = see_through(doc.alloc_id(), "Mark", Affine::IDENTITY);
        let mut group = knockout(&mut doc, mark);
        let xml = r##"<filter id="f" filterUnits="objectBoundingBox" primitiveUnits="objectBoundingBox" x="0" y="0" width="1" height="1"><feFlood flood-color="#ff0000" x="0" y="0" width="1" height="1"/></filter>"##;
        let filter = vectorcraft_doc::Effect { id: "svg.filter".into(), params: serde_json::json!({ "xml": xml }), visible: true };
        group.appearance.effects.push(filter);
        let id = group.id;
        doc.insert(Some(doc.layers[0].id), usize::MAX, group).unwrap();
        // A copy after the group, which is left out unless the limit holds all of the group's.
        add_instance(&mut doc, "Square", Affine::translate((200.0, 100.0)) * Affine::scale(2.0));

        let drawn = |svg: &str| (svg.matches("<symbol ").count(), svg.matches("stroke=\"").count());
        let enough = |doc: &Document| (1..5_000).find(|limit| !export_within(*limit, doc).1).expect("a limit that holds every copy");
        // The first definition writes the square in its knockout group, in that group's shape and in
        // the mask, the second one only in its group.
        let (svg, warned) = export_within(MAX_SYMBOL_TEXT, &doc);
        assert_eq!((drawn(&svg), warned), ((2, 3 + 1 + 1), false), "{svg}");
        // The square in the group reaches the limit: the mask and the copy after it lose theirs.
        let (svg, warned) = export_within(1, &doc);
        assert_eq!((drawn(&svg), warned), ((2, 2 + 1), true), "{svg}");
        let filtered = enough(&doc);

        // Without the filter, the element and its shape share one definition.
        doc.node_mut(id).expect("the group").appearance.effects.clear();
        let (svg, warned) = export_within(MAX_SYMBOL_TEXT, &doc);
        assert_eq!((drawn(&svg), warned), ((1, 3 + 1), false), "{svg}");
        let shared = enough(&doc);
        assert!(filtered * 6 > shared * 7, "{filtered} with two definitions, {shared} with one");
    }

    /// A knockout shape uses the CSS class or style entity of its element, so the declarations count
    /// once while the elements that use them count twice.
    #[test]
    fn style_declarations_shared_with_a_knockout_shape_count_once() {
        let mut doc = Document::new(300.0, 200.0);
        let mut art = square(&mut doc);
        for item in &mut art.appearance.items {
            if let AppearanceItem::Stroke(s) = item {
                s.dash = Some(Dash { pattern: [1.0, 2.0].repeat(500), ..Default::default() });
            }
        }
        add_symbol(&mut doc, "Mark", art);
        let below = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
        let below = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), below);
        let top = see_through(doc.alloc_id(), "Mark", Affine::translate((10.0, 10.0)) * Affine::scale(2.0));
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(below), Arc::new(top)]);
        group.knockout = vectorcraft_doc::Knockout::On;
        doc.insert(Some(doc.layers[0].id), usize::MAX, group).unwrap();
        // A copy after the group, which is left out once those of the group reach the limit.
        add_instance(&mut doc, "Mark", Affine::translate((200.0, 100.0)) * Affine::scale(2.0));

        // The dash list alone is this long. With a class, the element and its shape also have it as
        // an attribute, for readers that skip `<style>`.
        let list = "1 2 ".repeat(500).len() - 1;
        for (styling, lists) in [(crate::Styling::InternalCss, 3), (crate::Styling::StyleEntities, 1)] {
            let opts = crate::ExportOptions { styling, ..Default::default() };
            assert!(export_options_within(list * lists, &doc, &opts).1, "{styling:?}");
            let (out, warned) = export_options_within(list * lists + list / 2, &doc, &opts);
            assert!(!warned && out.svg.matches("stroke-dasharray:").count() == 1, "{styling:?}: {}", out.svg);
        }
    }

    /// The placed art of scaled instances of a symbol with 9-slice guides counts toward the same
    /// limit. The first of four reaches it and is the only one drawn.
    #[test]
    fn nine_slice_copies_stop_at_the_limit() {
        let mut doc = Document::new(300.0, 200.0);
        let art = square(&mut doc);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(art)]);
        add_symbol(&mut doc, "Panel", art);
        doc.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
        for i in 0..4 {
            add_instance(&mut doc, "Panel", Affine::translate((f64::from(i) * 30.0, 0.0)) * Affine::scale(2.0));
        }
        // The guides cut the square's edges, so it is written as a polygon.
        let drawn = |svg: &str| (svg.matches("<polygon ").count(), svg.matches("stroke=\"").count(), svg.matches("<symbol ").count());
        for (limit, copies) in [(MAX_SYMBOL_TEXT, 4), (1, 1)] {
            let (svg, warned) = export_within(limit, &doc);
            assert_eq!((drawn(&svg), warned), ((copies, copies, 0), copies < 4), "{limit}: {svg}");
        }
    }
}

/// Tests for stroke placement and fallback reporting.
#[cfg(test)]
mod stroke_placement_tests {
    use super::*;

    /// A mirrored stroke's ramp across it, with more Smooth midpoints between two spot inks than one
    /// gradient draws Smooth, has the ink mixes of the canvas in reverse.
    #[test]
    fn a_reversed_ramp_of_two_spot_inks_keeps_their_smooth_midpoints() {
        use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientSpread, GradientStop, MidpointCurve, Swatch};

        let inks = [("Flame Ink", Color::rgb(1.0, 0.4, 0.0)), ("Midnight Ink", Color::rgb(0.0, 0.1, 0.4))];
        let mut doc = Document::new(100.0, 100.0);
        for (name, color) in inks {
            doc.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
        }
        let stops = [0, 1, 0, 1].into_iter().zip([0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0]).map(|(ink, at)| {
            let (name, color): (&str, Color) = inks[ink];
            GradientStop { swatch: Some(name.into()), midpoint: 0.8, ..GradientStop::new(at, color) }
        });
        let ramp = Gradient {
            midpoints: MidpointCurve::Smooth,
            spread: GradientSpread::Repeat,
            repeats: 100,
            ..Gradient::new(GradientKind::Linear, stops.collect())
        };
        let mixed = vectorcraft_doc::inks::shown_gradient(&doc, &ramp).unwrap();
        let mut look = vectorcraft_doc::Appearance::basic(Paint::None, Paint::Gradient(Box::new(GradientPaint::new(ramp))), 20.0);
        let stroke = look.stroke_mut().unwrap();
        stroke.gradient_mode = vectorcraft_doc::StrokeGradientMode::Across;
        stroke.profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 0.2), (1.0, 1.0, 0.2)] });

        let mut reflected = reflected_width_appearance(&doc, &look, false).unwrap();
        let Paint::Gradient(reversed) = &reflected.stroke_mut().unwrap().paint else { panic!("the stroke keeps its gradient") };
        let canvas = mixed.unrolled();
        // Halfway between two stops of the first run and of the 51st.
        for at in [0.5 / 300.0, 150.5 / 300.0] {
            let (got, want) = (reversed.gradient.sample(1.0 - at).0.to_rgb(), canvas.sample(at).0.to_rgb());
            assert_eq!(got.len(), want.len());
            assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.02), "at {at}: {got:?} is not {want:?}");
        }
    }

    #[test]
    fn svg_reports_baked_fallbacks_in_emitted_compound_geometry() {
        check_compound_warnings(false, &[(true, false, true), (false, false, false), (true, true, false)]);
    }

    #[test]
    fn svg_reports_baked_fallbacks_in_compound_clips() {
        // A compound used as a clip takes every member's geometry, including hidden members.
        check_compound_warnings(true, &[(true, false, true), (false, false, true), (true, true, false)]);
    }

    fn check_compound_warnings(as_clip: bool, cases: &[(bool, bool, bool)]) {
        use std::sync::Arc;

        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;

        for &(visible, empty, warns) in cases {
            let mut doc = Document::new(100.0, 100.0);
            let rect = shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0));
            let mut affected = Node::path(doc.alloc_id(), if empty { PathData::default() } else { rect.clone() }, Appearance::default());
            affected.visible = visible;
            affected.extras_mut().baked_stroke_lobes = true;
            let control = Node::path(doc.alloc_id(), rect.clone(), Appearance::default());
            let mut compound =
                Node::new(doc.alloc_id(), NodeKind::Compound { children: vec![Arc::new(affected), Arc::new(control)], rule: FillRule::NonZero });
            let art = if as_clip {
                let content = Node::path(doc.alloc_id(), rect, Appearance::default_art());
                Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(compound), Arc::new(content)], clip: true })
            } else {
                compound.appearance = Appearance::default_art().into();
                compound
            };
            doc.insert(Some(doc.layers[0].id), 0, art).unwrap();
            let (svg, warnings) = crate::export_with_report(&doc, &crate::ExportOptions::default());
            assert!(svg.contains("<path "), "compound geometry is written");
            assert_eq!(
                warnings.iter().filter(|w| *w == stroke::STROKE_OUTLINE_LOBES).count(),
                usize::from(warns),
                "clip={as_clip}, visible={visible}, empty={empty}"
            );
        }
    }

    #[test]
    fn nearly_flat_symbol_placement_keeps_the_native_stroke() {
        use std::sync::Arc;
        use vectorcraft_color::Color;
        use vectorcraft_doc::{Appearance, Symbol};
        use vectorcraft_effects::stroke::with_trim_inner_lobes;

        let mut doc = Document::new(400.0, 400.0);
        let arc = BezPath::from_svg("M30 0 C30 16.57 16.57 30 0 30 C-16.57 30 -30 16.57 -30 0 C-30 -16.57 -16.57 -30 0 -30").unwrap();
        let ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 150.0);
        let art = Node::path(doc.alloc_id(), PathData::from_bezpath(&arc), ap);
        doc.symbols.push(Symbol { dynamic: false, name: "Arc".into(), art: Arc::new(art) });
        let shift = Affine::translate((200.0, 200.0));
        let flat = shift * Affine::scale_non_uniform(1e-13, 1.0);
        let opts = crate::ExportOptions::default();
        for (xf, trim, native, fallback) in [(flat, true, true, true), (flat, false, true, false), (shift, true, false, false)] {
            let mut doc = doc.clone();
            let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Arc".into(), xf });
            doc.insert(Some(doc.layers[0].id), 0, instance).unwrap();
            let out = with_trim_inner_lobes(trim, || crate::export_full(&doc, &opts, None));
            assert_eq!(out.svg.contains("stroke-width=\"150\""), native);
            assert_eq!(out.warnings.iter().any(|w| w.contains("nearly flat")), fallback, "{:?}", out.warnings);
        }
    }

    #[test]
    fn stretched_inline_placed_documents_are_written_in_place() {
        use craft_geom::Point;
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, CharStyle, ImageBlob, InlineArt, LinkInfo, PlacedDocument, Symbol, TextObject, TextRun};

        fn load(_: &PlacedDocument, bytes: &Arc<Vec<u8>>) -> Option<(Document, Node, Rect)> {
            let mut doc = Document::new(300.0, 300.0);
            let arc = BezPath::from_svg(std::str::from_utf8(bytes).ok()?).ok()?;
            let ap = Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 150.0);
            let art = Node::path(doc.alloc_id(), PathData::from_bezpath(&arc), ap);
            Some((doc, art, Rect::new(0.0, 0.0, 300.0, 300.0)))
        }
        vectorcraft_doc::placed_document::set_loader(load);
        let mut doc = Document::new(600.0, 400.0);
        let key = "inline-placed-arc";
        doc.images.insert(
            key.into(),
            ImageBlob::new("application/json", b"M270 150 C270 216 216 270 150 270 C84 270 30 216 30 150 C30 84 84 30 150 30".to_vec()),
        );
        let placed = PlacedDocument {
            link: LinkInfo::new("synthetic.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 300.0,
            height: 300.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let art = Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)));
        doc.symbols.push(Symbol { dynamic: false, name: "File".into(), art: Arc::new(art) });
        let style = CharStyle { size: 300.0, ..Default::default() };
        let mut t = TextObject::point(Point::ZERO, "", style.clone());
        t.runs = vec![TextRun::inline(InlineArt::new("File"), style)];
        let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        doc.symbols.push(Symbol { dynamic: false, name: "Label".into(), art: Arc::new(text) });

        let svg_at = |xf, trim| {
            let mut doc = doc.clone();
            let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Label".into(), xf });
            doc.insert(Some(doc.layers[0].id), 0, instance).unwrap();
            let opts = crate::ExportOptions { outline_text: true, ..Default::default() };
            stroke::with_trim_inner_lobes(trim, || crate::export(&doc, &opts))
        };
        let shift = Affine::translate((180.0, 220.0));
        let stretch = shift * Affine::scale_non_uniform(1.0, 0.125);
        let off = svg_at(stretch, false);
        assert!(off.contains("xlink:href=\"#Label\"") && off.contains("stroke-width="), "{off}");
        let on = svg_at(stretch, true);
        assert!(!on.contains("xlink:href=\"#Label\"") && !on.contains("stroke-width="), "{on}");
        assert!(on.contains("<path "), "{on}");
        assert!(svg_at(shift, true).contains("xlink:href=\"#Label\""));
    }

    /// Repeated inline references visit each symbol's art once per placement mode.
    #[test]
    fn nested_stroke_scan_visits_shared_inline_art_once() {
        use craft_geom::Point;
        use std::sync::Arc;
        use vectorcraft_doc::{CharStyle, InlineArt, NodeId, Symbol, TextObject, TextRun};

        let depth = 6;
        let symbols: Vec<_> = (0..=depth)
            .map(|i| {
                let style = CharStyle::default();
                let mut text = TextObject::point(Point::ZERO, "", style.clone());
                if i < depth {
                    text.runs = vec![TextRun::inline(InlineArt::new(format!("Symbol {}", i + 1)), style); 4];
                }
                let art = Arc::new(Node::new(NodeId(i as u64 + 1), NodeKind::Text(Box::new(text))));
                Symbol { name: format!("Symbol {i}"), art, dynamic: false }
            })
            .collect();
        let find = |name: &str| symbols.iter().find(|s| s.name == name);
        stroke::with_trim_inner_lobes(true, || {
            NESTED_STROKE_VISITS.set(0);
            let nested = nested_strokes(&Document::new(100.0, 100.0), &find, &symbols[0].art);
            assert!(!nested.ordinary && !nested.inline);
            assert_eq!(NESTED_STROKE_VISITS.get(), symbols.len());
        });
    }
}

#[cfg(test)]
mod drawn_member_tests {
    use super::*;
    use vectorcraft_color::Color;
    use vectorcraft_doc::{Appearance, NodeId};

    /// The fill of a clipping path is below the clipped art and its stroke above, wherever the path is in
    /// the group.
    #[test]
    fn the_stroke_of_a_clipping_path_is_drawn_over_the_art() {
        let square = |id| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::WHITE), 2.0);
            Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), look)
        };
        let mut n = Node::group(NodeId(3), vec![Arc::new(square(1)), Arc::new(square(2))]);
        n.set_clips(true);
        let members = drawn_members(&n);
        assert_eq!((members.len(), members.iter().position(|m| m.id == NodeId(2))), (3, Some(1)));
    }
}

#[cfg(test)]
mod clip_region_tests {
    use super::*;
    use vectorcraft_color::Color;
    use vectorcraft_doc::{Appearance, NodeId};

    /// The strokes of two clipping squares count as paint of the clip group while the squares overlap.
    /// Apart, the square that is clipped is all the group paints. Later checks take what is kept of the
    /// region, as the one that the writer of the clip has found.
    #[test]
    fn strokes_of_clipping_pieces_apart_are_no_paint_of_the_group() {
        let square = |id: u64, x: f64, fill: Paint, stroke: Paint| {
            let look = Appearance::basic(fill, stroke, 2.0);
            Arc::new(Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0)), look))
        };
        let black = || Paint::solid(Color::BLACK);
        for (second, sole) in [(20.0, None), (100.0, Some(1))] {
            let mut clip = Node::group(NodeId(1), vec![square(2, 0.0, Paint::None, black()), square(3, second, Paint::None, black())]);
            clip.extras_mut().clip_pieces = true;
            clip.extras_mut().clip_intersect = true;
            let mut group = Node::group(NodeId(4), vec![Arc::new(clip), square(5, 0.0, black(), Paint::None)]);
            group.set_clips(true);
            let regions = ClipRegions::default();
            assert_eq!(sole_member(&group, &regions), sole, "second square from {second}");
            let clip = group.clipping_path().unwrap();
            assert_eq!(regions.0.borrow().len(), 1, "second square from {second}: the check keeps its result");
            regions.note(clip, second > 40.0);
            assert_eq!(sole_member(&group, &regions).is_some(), second < 40.0, "second square from {second}: the kept result is used");
        }
    }
}

#[cfg(test)]
mod placed_art_tests {
    use super::*;
    use vectorcraft_color::Color;
    use vectorcraft_doc::{Appearance, ImageBlob, LinkInfo, NodeId, PlacedDocument};
    use vectorcraft_effects::REPEATER_UNDISTORTED;

    /// A document prepared for export that places a file with a red square, of which baking made
    /// `baked` blue ones.
    fn with_placed_file(baked: Option<usize>) -> Document {
        let square = |color| {
            let look = Appearance::basic(Paint::solid(color), Paint::None, 0.0);
            Arc::new(Node::path(NodeId(0), craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), look))
        };
        let p = PlacedDocument {
            link: LinkInfo::new("squares.vectorcraft"),
            key: "svg-baked-too-large".into(),
            bounding: false,
            page_box: Default::default(),
            width: 100.0,
            height: 100.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", vec![48]);
        let art = Node::group(NodeId(0), vec![square(Color::rgb8(255, 0, 0))]);
        let read = (Document::new(100.0, 100.0), art, Rect::new(0.0, 0.0, 100.0, 100.0));
        vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), read);
        let mut d = Document::new(100.0, 100.0);
        d.images.insert(p.key.clone(), blob);
        let (key, layer) = (p.key.clone(), d.layers[0].id);
        let placed = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p)));
        d.insert(Some(layer), 0, placed).unwrap();
        let mut d = d.with_placed_art().into_owned();
        if let Some(n) = baked {
            d.bake_placed_art(&key, Node::group(NodeId(0), vec![square(Color::rgb8(0, 0, 255)); n]));
        }
        d
    }

    /// A placement whose baked art makes more objects than an expansion may is written as the file has
    /// it, with a warning.
    #[test]
    fn a_placed_file_whose_baked_art_does_not_fit_is_written_as_the_file_has_it() {
        let written = |d: &Document, room| {
            let limits = || super::super::Limits { bytes: None, symbols: super::MAX_SYMBOL_NEST };
            let write = || super::super::write(d, d, &Default::default(), None, "", (None, None), limits()).0;
            let out = vectorcraft_doc::live::with_generation_budget(room, write);
            let warned = out.warnings.iter().any(|w| w == REPEATER_UNDISTORTED);
            (out.svg, warned)
        };
        let (own, baked) = (with_placed_file(None), with_placed_file(Some(200)));
        let (plain, warned) = written(&own, 1_000);
        assert!(plain.contains("#ff0000") && !warned);
        let (all, warned) = written(&baked, 1_000);
        assert!(all.contains("#0000ff") && !all.contains("#ff0000") && !warned);
        assert_eq!(written(&baked, 150), (plain, true));
    }
}
