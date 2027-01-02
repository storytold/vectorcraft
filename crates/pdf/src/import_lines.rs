//! What a file's lines of type were, beyond what each line says on its own (#508). An editor
//! writes what PDF text can't say as more art next to the text, and the type it wrapped in a
//! frame as lines:
//! - a stroke added to a type object (above or below its characters) comes as the outline of each
//!   glyph stroked, one path per glyph, right after the type (or right before it): it is the
//!   type's stroke again, so the type stays one object;
//! - type filled and stroked (text rendering modes 2 and 6) at less than full opacity, or in a blend
//!   mode, comes as the type filled and the same type stroked. At one opacity for both it is one
//!   type object at that opacity, its stroke replacing the fill below it. At two opacities it is one
//!   type object with a fill and a stroke that keep them where the stroke is opaque or the file lets
//!   the fill show through it. A see-through stroke that replaces the fill is an object of its own in
//!   a knockout group with the filled type;
//! - area type comes as a line of point type per line, each wrapped line ending in a space. Lines
//!   in a row sharing an edge (left or right) or a center, a font, size and leading (and paragraph
//!   spacing) are one area type object again, with that alignment or justified, where laying its
//!   text out in the frame breaks it where the file does. Carried fonts are used for this check;
//! - point type of several lines comes as a line each too, none of them wrapped. Such lines in a
//!   row, stepping down evenly, are one point type object again, a paragraph per line (#12833).
//! - vertical type in fonts with horizontal writing comes glyph by glyph: a character in the form its font
//!   has for vertical type is read as vertical type, and every other one as level type. A column of both is
//!   one vertical type object again ([`columns`]).
//! - see-through or blended type over other type of its text object replaces it with text knockout on:
//!   the type objects that are left apart then are in one knockout group ([`knockout`]).
//!
//! Other lines stay objects of their own.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use craft_geom::shapes;
use kurbo::{Affine, BezPath, Join, Point, Rect, Shape, Stroke, StrokeOpts};
use vectorcraft_color::{BlendMode, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, FileFont, FileFonts, FillLayer, Justify, Knockout, LineJoin, Node, NodeId, NodeKind, OrientedBox,
    StrokeLayer, TextKind, TextObject, TextRun,
};
use vectorcraft_text::{PositionedGlyph, TextLayout};

use self::columns::join_columns;
use self::knockout::{FilledStrokes, knock_out_text_objects, lines_that_knock_out};
use crate::import::OutlinedLines;
use crate::import_text::{LineFacts, OutlineArea, median, outlines_glyph, same_opacity};

mod columns;
mod knockout;

/// Which page each imported object is on, and which are clipped to it.
#[derive(Default)]
pub(crate) struct PageArt {
    /// The first id of each page's objects, in the order the pages are read.
    pub starts: Vec<NodeId>,
    /// The groups that each clip one object to the page it reaches past.
    pub clips: HashSet<NodeId>,
    /// Ink of round strokes on skewed text, measured before line reconstruction.
    pub round_strokes: HashMap<NodeId, Rect>,
}

impl PageArt {
    /// The page of object `id`.
    fn page(&self, id: NodeId) -> usize {
        self.starts.partition_point(|start| *start <= id)
    }
}

/// Rebuild the type among `nodes` (and in their groups) from what its lines tell (`lines`), each
/// page's apart: a layer holds the art of every page. `outlined`: the paths that are outlines of
/// strokes. `ids`: the ids of the groups made, `None` when there is no room for another object.
pub(crate) fn rebuild(
    nodes: &mut Vec<Arc<Node>>,
    lines: &HashMap<NodeId, LineFacts>,
    pages: &PageArt,
    outlined: &OutlinedLines,
    ids: &mut dyn FnMut() -> Option<NodeId>,
) {
    if !lines.is_empty() || !outlined.is_empty() {
        rebuild_in(nodes, lines, pages, outlined, ids, false);
    }
}

/// [`rebuild`] for nodes that knock each other out (`knockout`: they are in a knockout group) or
/// not.
fn rebuild_in(
    nodes: &mut Vec<Arc<Node>>,
    lines: &HashMap<NodeId, LineFacts>,
    pages: &PageArt,
    outlined: &OutlinedLines,
    ids: &mut dyn FnMut() -> Option<NodeId>,
    knockout: bool,
) {
    for n in nodes.iter_mut() {
        let inside = n.knockout.resolve(knockout);
        // The containing page lifts this wrapper before matching its enclosed text to other lines.
        if pages.clips.contains(&n.id) && n.children().and_then(|children| children.last()).is_some_and(|art| art.children().is_none()) {
            continue;
        }
        if n.children().is_some_and(|c| !c.is_empty())
            && let Some(children) = Arc::make_mut(n).children_mut()
        {
            rebuild_in(children, lines, pages, outlined, ids, inside);
        }
    }
    let mut rest = std::mem::take(nodes).into_iter().peekable();
    while let Some(first) = rest.next() {
        let page = pages.page(first.id);
        let mut art = vec![first];
        while let Some(n) = rest.next_if(|n| pages.page(n.id) == page) {
            art.push(n);
        }
        rebuild_page(&mut art, lines, pages, outlined, ids, knockout);
        nodes.append(&mut art);
    }
}

/// [`rebuild_in`] for `nodes` of one page, their groups rebuilt.
fn rebuild_page(
    nodes: &mut Vec<Arc<Node>>,
    lines: &HashMap<NodeId, LineFacts>,
    pages: &PageArt,
    outlined: &OutlinedLines,
    ids: &mut dyn FnMut() -> Option<NodeId>,
    knockout: bool,
) {
    // Near the page's edge type can lie within the page while its stroke or its next line reaches
    // past it, or each has a clip of its own: they are matched without their clips.
    let mut clips = PageClips::lift(nodes, &pages.clips);
    join_strokes(nodes, lines, outlined, knockout, &mut clips);
    // The lines that paint nothing were kept for the type to find. Without bounds they reach past
    // no page, so none has a clip.
    nodes.retain(|n| !outlined.contains_key(&n.id) || n.geometric_bounds().is_some());
    // In a knockout group the stroked type hides the fill below it, which a stroke of the same
    // object lets show through.
    let mut strokes = if knockout { FilledStrokes::default() } else { join_fills_and_strokes(nodes, lines, &mut clips, ids) };
    if !pages.round_strokes.is_empty() {
        for node in nodes.iter_mut() {
            // The type in a knockout group made of these lines.
            if node.knockout == Knockout::On
                && let Some(elements) = Arc::make_mut(node).children_mut()
            {
                elements.iter_mut().for_each(|n| set_round_stroke(n, lines, pages));
            }
            set_round_stroke(node, lines, pages);
        }
    }
    let knocked_out = if knockout { HashSet::new() } else { lines_that_knock_out(nodes, lines, &strokes) };
    // Columns come first, because the level characters of a column step down as the lines of a paragraph do.
    let mut joined = join_columns(nodes, lines, &knocked_out, &mut clips);
    joined.extend(join_paragraphs(nodes, lines, &knocked_out, &mut clips));
    if !knockout {
        knock_out_text_objects(nodes, lines, &joined, &mut strokes, &mut clips, ids);
    }
    take_strokes_apart(nodes, &strokes.parts, &mut clips, ids);
    clips.restore(nodes);
}

/// Gives type whose characters have a stroke that a round pen draws in the file ([`round_stroke`]) that
/// stroke as the object's own.
fn set_round_stroke(node: &mut Arc<Node>, lines: &HashMap<NodeId, LineFacts>, pages: &PageArt) {
    if let NodeKind::Text(text) = &node.kind
        && pages.round_strokes.contains_key(&node.id)
        && let Some(stroke) = lines.get(&node.id).and_then(|facts| round_stroke(text, facts))
        && !has_color_glyphs(text)
    {
        let node = Arc::make_mut(node);
        if let NodeKind::Text(text) = &mut node.kind {
            let cleared = StrokeLayer::new(Paint::None, 0.0);
            for run in &mut text.runs {
                run.style.set_stroke_layer(&cleared);
            }
            let at = node.appearance.contents_at();
            node.appearance.items.insert(at, AppearanceItem::Stroke(stroke));
        }
    }
}

/// The groups that clip objects to their page, taken off them: each by the object it clips.
struct PageClips(HashMap<NodeId, Arc<Node>>);

impl PageClips {
    /// Put the object of each group of `page_clips` among `nodes` in the group's place.
    fn lift(nodes: &mut [Arc<Node>], page_clips: &HashSet<NodeId>) -> Self {
        let mut clips = HashMap::new();
        for n in nodes.iter_mut().filter(|n| page_clips.contains(&n.id)) {
            // The clipping path, then the object.
            let art = Arc::make_mut(n).children_mut().filter(|c| c.len() == 2).and_then(Vec::pop);
            if let Some(art) = art {
                clips.insert(art.id, std::mem::replace(n, art));
            }
        }
        Self(clips)
    }

    /// Object `from` is now part of object `into`: its clip is that one's, unless that has one.
    fn join(&mut self, from: NodeId, into: NodeId) {
        if let Some(clip) = self.0.remove(&from) {
            self.0.entry(into).or_insert(clip);
        }
    }

    /// Put the objects among `nodes` back in their groups.
    fn restore(mut self, nodes: &mut [Arc<Node>]) {
        if self.0.is_empty() {
            return;
        }
        for n in nodes.iter_mut() {
            let Some(clip) = self.0.remove(&n.id) else { continue };
            let art = std::mem::replace(n, clip);
            if let Some(children) = Arc::make_mut(n).children_mut() {
                children.push(art);
            }
        }
    }
}

/// The path the line `n` goes along and its stroke, when `n` is nothing else (no fill, mask or
/// blending, fully opaque, not hidden). Type has a stroke of one weight: a line drawn as its own outline
/// (`outlined`) has the stroke of its mean weight.
fn line_of<'a>(n: &Node, outlined: &'a OutlinedLines) -> Option<(Cow<'a, BezPath>, StrokeLayer)> {
    let NodeKind::Path { path, clipping: false, guide: false, live: None, .. } = &n.kind else { return None };
    if !n.visible || n.extras().mask.is_some() || n.opacity < 0.999 || n.blend != BlendMode::Normal || n.isolate {
        return None;
    }
    match (outlined.get(&n.id), n.appearance.items.as_slice()) {
        // The paint is where the outline is now: a page moved after it was read takes its
        // gradients along. So is its overprint, which goes where the page's can't be read.
        (Some((along, st)), [AppearanceItem::Fill(f)]) => {
            Some((Cow::Borrowed(along), StrokeLayer { paint: f.paint.clone(), overprint: f.overprint, ..st.clone() }))
        }
        (None, [AppearanceItem::Stroke(st)]) => Some((Cow::Owned(path.to_bezpath()), st.clone())),
        _ => None,
    }
}

/// The stroke paths `nodes` draw when they are the outlines of the glyphs whose ink boxes are
/// `ink` and areas `areas`, stroked one by one alike ([`line_of`]).
fn outline_stroke(nodes: &[Arc<Node>], ink: &[Rect], areas: &[OutlineArea], outlined: &OutlinedLines) -> Option<AppearanceItem> {
    let (_, stroke) = line_of(nodes.first()?, outlined)?;
    // An outline is filled with the paint as strokes draw it.
    let drawn = |st: &StrokeLayer| StrokeLayer { paint: st.paint.stroke_as_fill(), ..st.clone() };
    let first = drawn(&stroke);
    let on_glyph = |n: &Node, ink: Rect, area: &OutlineArea| {
        line_of(n, outlined).is_some_and(|(along, st)| drawn(&st) == first && outlines_glyph(&along, ink, area))
    };
    let one_each = nodes.len() == ink.len() && ink.len() == areas.len();
    (one_each && nodes.iter().zip(ink.iter().zip(areas)).all(|(n, (ink, area))| on_glyph(n, *ink, area))).then_some(AppearanceItem::Stroke(stroke))
}

/// Each type object among `nodes` whose glyphs' outlines are stroked by the paths right after it
/// (or right before it) takes that stroke above (or below) its characters, and the paths go. The
/// stroke keeps its own opacity: see-through type gets a fill of its own at its opacity
/// ([`with_own_fill`]). The paths stay where it can't, where the type is blended or masked, and in
/// a `knockout` group where the type or the stroke is see-through. A path's clip to the page
/// (`clips`) goes to the type.
fn join_strokes(nodes: &mut Vec<Arc<Node>>, lines: &HashMap<NodeId, LineFacts>, outlined: &OutlinedLines, knockout: bool, clips: &mut PageClips) {
    let mut i = 0;
    while i < nodes.len() {
        let (ink, areas) = nodes
            .get(i)
            .filter(|n| matches!(n.kind, NodeKind::Text(_)) && n.appearance.items.is_empty())
            .filter(|n| n.visible && n.blend == BlendMode::Normal && n.extras().mask.is_none())
            .and_then(|n| lines.get(&n.id))
            .map_or((&[][..], &[][..]), |f| (f.ink.as_slice(), f.ink_areas.as_slice()));
        let k = ink.len();
        if k > 0 {
            let faded = nodes.get(i).is_some_and(|n| n.opacity < OPAQUE);
            let own = |n: &Arc<Node>| if faded { with_own_fill(n).map(Arc::new) } else { Some(n.clone()) };
            let stroke_of =
                |paths: &[Arc<Node>]| outline_stroke(paths, ink, areas, outlined).filter(|s| !knockout || (!faded && s.opacity() >= OPAQUE));
            if let Some(stroke) = nodes.get(i + 1..i + 1 + k).and_then(stroke_of) {
                if let Some(mut t) = nodes.get(i).and_then(own) {
                    Arc::make_mut(&mut t).appearance.items.push(stroke);
                    let into = t.id;
                    nodes.splice(i..i + 1 + k, [t]).skip(1).for_each(|path| clips.join(path.id, into));
                }
            } else if let Some(stroke) = i.checked_sub(k).and_then(|from| nodes.get(from..i)).and_then(stroke_of)
                && let Some(mut t) = nodes.get(i).and_then(own)
            {
                let ap = &mut Arc::make_mut(&mut t).appearance;
                ap.items.insert(0, stroke);
                ap.set_contents_at(1);
                let into = t.id;
                nodes.splice(i - k..=i, [t]).take(k).for_each(|path| clips.join(path.id, into));
                i -= k;
            }
        }
        i += 1;
    }
}

/// Opacity from here on counts as full.
const OPAQUE: f32 = 0.999;

/// Does `xf` slant type, so that the pen of a stroke on its characters leans too?
pub(crate) fn slants(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    (a * c + b * d).abs() > 1e-3
}

/// The uniform character stroke of an opaque skewed line whose pen is round in the PDF.
pub(crate) fn round_stroke(text: &TextObject, facts: &LineFacts) -> Option<StrokeLayer> {
    if facts.over.is_some() || facts.leaning_pen || !matches!(text.kind, TextKind::Point) || text.vertical || !slants(text.xf) {
        return None;
    }
    let (first, rest) = text.runs.split_first()?;
    let simple = |run: &TextRun| {
        run.style.has_stroke() && matches!(run.style.stroke, Paint::Solid { .. }) && !run.style.overprint_stroke && run.inline.is_none()
    };
    if !simple(first) {
        return None;
    }
    let stroke = first.style.stroke_layer();
    if rest.is_empty() {
        return Some(stroke);
    }
    let flat_fill = |run: &TextRun| matches!(run.style.fill, Paint::None | Paint::Solid { .. }) && !run.style.overprint_fill;
    (flat_fill(first)
        && rest.iter().all(|run| simple(run) && flat_fill(run) && run.style.fill == first.style.fill && run.style.stroke_layer() == stroke))
    .then_some(stroke)
}

/// The page's art bounds include round text strokes that line reconstruction has yet to move
/// to the appearance stack. Each enclosing clipping group still limits that extra ink.
pub(crate) fn page_art_bounds(node: &Node, round_strokes: &HashMap<NodeId, Rect>) -> Option<Rect> {
    let shown = node.visual_bounds();
    craft_geom::union_opt(shown, pending_round_bounds(node, round_strokes, shown))
}

/// Extra ink that can extend the already measured bounds in `shown`.
pub(crate) fn pending_round_bounds(node: &Node, round_strokes: &HashMap<NodeId, Rect>, shown: Option<Rect>) -> Option<Rect> {
    if round_strokes.is_empty() {
        return None;
    }
    let mut bounds = None;
    let mut work = vec![(node, None::<Rect>)];
    while let Some((node, within)) = work.pop() {
        if !node.visible {
            continue;
        }
        let restricted = |r: Rect| within.map_or(r, |clip| clip.intersect(r));
        if let Some(ink) = round_strokes.get(&node.id).copied().map(restricted).filter(|r| r.area() > 0.0) {
            bounds = craft_geom::union_opt(bounds, Some(ink));
        }
        let clip = node.clipping_path();
        let inside = match clip {
            Some(clip) => {
                let Some(ink) = clip.geometric_bounds().map(restricted).filter(|r| r.area() > 0.0) else { continue };
                // Everything under this clip is already inside the measured box. A parent clip
                // can decide whether it cuts the art without walking the enclosed subtree again.
                if shown.is_some_and(|bounds| bounds.union(ink) == bounds) {
                    continue;
                }
                Some(ink)
            }
            None => within,
        };
        let children = node.children_over_clipping_path().skip(usize::from(clip.is_some()));
        work.extend(children.map(|child| (&**child, inside)));
    }
    bounds
}

/// How many type objects stroked type looks back past for the filled type it goes over: a `TJ`
/// whose kerning starts new lines fills all of them before it strokes the first.
const MAX_LINES_BETWEEN: usize = 64;

/// Type `n` with nothing set on the object but its opacity and blend mode: what it looks like is its
/// characters' paint at that opacity in that mode.
fn bare_type(n: &Node) -> Option<&TextObject> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let bare = n.visible
        && !n.isolate
        && n.knockout == Knockout::Neutral
        && !n.knockout_shape
        && *n.appearance == Appearance::default()
        && n.extras().mask.is_none();
    (bare && !t.runs.is_empty() && t.runs.iter().all(|r| r.inline.is_none())).then_some(t)
}

/// `t` without its characters' paint, runs that differed only in it joined.
fn unpainted(t: &TextObject) -> TextObject {
    let plain = CharStyle::default();
    let mut runs = vec![];
    for r in &t.runs {
        let style = CharStyle {
            fill: Paint::None,
            overprint_fill: false,
            stroke: Paint::None,
            stroke_width: plain.stroke_width,
            stroke_cap: plain.stroke_cap,
            stroke_join: plain.stroke_join,
            stroke_miter_limit: plain.stroke_miter_limit,
            stroke_dash: None,
            stroke_align: plain.stroke_align,
            overprint_stroke: false,
            ..r.style.clone()
        };
        push_run(&mut runs, &r.text, style);
    }
    TextObject { runs, ..t.clone() }
}

/// The one solid stroke type `n` is drawn with, without a fill.
fn stroked_only(n: &Node) -> Option<StrokeLayer> {
    let t = bare_type(n)?;
    let stroke = t.runs.first()?.style.stroke_layer();
    let alike = |s: &CharStyle| s.fill.is_none() && s.has_stroke() && s.stroke_layer() == stroke;
    (matches!(stroke.paint, Paint::Solid { .. }) && !stroke.overprint && t.runs.iter().all(|r| alike(&r.style))).then_some(stroke)
}

/// Are the characters set in `s` filled in a solid color, without a stroke or overprint?
fn filled_solid(s: &CharStyle) -> bool {
    matches!(s.fill, Paint::Solid { .. }) && !s.overprint_fill && !s.has_stroke()
}

/// See-through type `n`, filled in one solid color, as an object at full opacity that looks the
/// same: its characters have no paint, and the object's own fill has the opacity. `None` when it
/// isn't such type ([`bare_type`]) or draws color glyphs, which paint themselves.
fn with_own_fill(n: &Node) -> Option<Node> {
    let t = bare_type(n)?;
    let fill = &t.runs.first()?.style.fill;
    let one = t.runs.iter().all(|r| filled_solid(&r.style) && r.style.fill == *fill);
    (one && !has_color_glyphs(t)).then_some(())?;
    let mut own = Node { opacity: 1.0, ..n.clone() };
    own.appearance.items.push(AppearanceItem::Fill(FillLayer { opacity: n.opacity, ..FillLayer::new(fill.clone()) }));
    own.kind = NodeKind::Text(Box::new(unpainted(t)));
    Some(own)
}

/// Are `a` and `b` the same type but for their characters' paint?
fn same_type(a: &TextObject, b: &TextObject) -> bool {
    a.xf == b.xf && {
        let bare = unpainted(a);
        bare == (TextObject { cached_bounds: bare.cached_bounds, ..unpainted(b) })
    }
}

/// Does `n` show nothing of what is below it, as far as its opacity and blend mode tell?
fn hides(n: &Node) -> bool {
    n.opacity >= OPAQUE && n.blend == BlendMode::Normal
}

/// Type `below`, filled in solid colors, and the same type drawn over it with `stroke` alone at
/// `opacity` in the same blend mode ([`same_type`]), as one object that looks as the file draws them
/// one over the other: its stroke has that opacity, over its characters' fill, or over a fill of its
/// own with the opacity of `below` where that is less than full ([`with_own_fill`]). A stroke that
/// `replaces` the fill below it ([`stroke_replaces_fill`]) at the same opacity is opaque over an opaque
/// fill, and the object has the opacity. The object's stroke has a round pen, also on slanted type,
/// whose characters' stroke leans with them: a pen that leans in the file is for the caller to leave
/// out ([`LineFacts::leaning_pen`]). `None` when no one object looks as they do, as where a see-through
/// stroke replaces a fill at another opacity, or a blended one doesn't replace the fill: an object's
/// blend mode applies to its fill and stroke together.
fn filled_and_stroked(below: &Node, opacity: f32, stroke: &StrokeLayer, replaces: bool) -> Option<Node> {
    let t = bare_type(below)?;
    if !replaces && below.blend != BlendMode::Normal {
        return None;
    }
    // An object's opacity applies to its fill and stroke together, so no fill shows through the stroke.
    let together = replaces && same_opacity(below.opacity, opacity);
    if replaces && !together && opacity < OPAQUE {
        return None;
    }
    let (object, opacity) = if together { (below.opacity, 1.0) } else { (1.0, opacity) };
    let mut n = if together || below.opacity >= OPAQUE {
        (!has_color_glyphs(t)).then(|| Node { opacity: object, ..below.clone() })?
    } else {
        with_own_fill(below)?
    };
    n.appearance.items.push(AppearanceItem::Stroke(StrokeLayer { opacity, ..stroke.clone() }));
    Some(n)
}

/// Does the see-through stroke of the line `above` replace the same type filled as the line `below`,
/// where they overlap, instead of compositing with it? The fill and stroke of one operator are a
/// knockout group, whatever the text knockout (PDF Reference 1.7, section 7.6.3, "Special
/// Path-Painting Considerations"), and so are the glyphs of a text object with text knockout on.
/// `off_line`: the stroke is one taken off the line `below` ([`LineFacts::over`]).
fn stroke_replaces_fill(below: &LineFacts, above: &LineFacts, off_line: bool) -> bool {
    (off_line && above.strokes_own_fills)
        || (above.fill_stroke.is_some() && above.fill_stroke == below.fill_stroke)
        || same_knockout_object(below, above)
}

/// Are the lines `a` and `b` of one text object with text knockout on?
fn same_knockout_object(a: &LineFacts, b: &LineFacts) -> bool {
    a.knockout_object.is_some() && a.knockout_object == b.knockout_object
}

/// The box round `b` whose sides are at `angle`, in its own turned frame.
fn box_at(b: OrientedBox, angle: f64) -> Rect {
    if b.angle == angle {
        return b.rect;
    }
    let frame = OrientedBox { angle, rect: Rect::ZERO };
    (frame.to_doc().inverse() * b.to_doc()).transform_rect_bbox(b.rect)
}

/// The box round both `a` and `b`, at the angle of the one that makes it smaller.
fn box_round(a: OrientedBox, b: OrientedBox) -> OrientedBox {
    let at = |angle| OrientedBox { angle, rect: box_at(a, angle).union(box_at(b, angle)) };
    let (first, second) = (at(a.angle), at(b.angle));
    if second.rect.area() < first.rect.area() { second } else { first }
}

/// The box round the ink of the glyphs of a line, strokes left out: along its baseline where the line tells
/// that ([`LineFacts::ink_turned`]), else upright. Replacement text that the file's glyphs don't draw counts
/// as it is laid out ([`LineFacts::undrawn_ink`]).
fn ink_box(facts: &LineFacts) -> Option<OrientedBox> {
    let upright = |ink: &[Rect]| ink.iter().copied().reduce(|a, b| a.union(b)).map(OrientedBox::aligned);
    let drawn = facts.ink_turned.iter().copied().reduce(box_round).or_else(|| upright(&facts.ink));
    drawn.into_iter().chain(upright(&facts.undrawn_ink)).reduce(box_round)
}

/// The box round what type `t`, which tells `facts`, draws: its ink, with its characters' strokes to half
/// their width.
fn drawn_box(t: &TextObject, facts: &LineFacts) -> Option<OrientedBox> {
    let width = t.runs.iter().filter(|r| r.style.has_stroke()).map(|r| r.style.stroke_width).fold(0.0, f64::max);
    let reach = width / 2.0 * t.xf.determinant().abs().sqrt();
    ink_box(facts).map(|b| OrientedBox { rect: b.rect.inflate(reach, reach), ..b })
}

/// Is the stroked type `t`, which tells `facts`, over the box `drawn` round what a line draws
/// ([`drawn_box`])?
fn strokes_over(drawn: Option<OrientedBox>, t: &TextObject, facts: &LineFacts) -> bool {
    let strokes = drawn_box(t, facts);
    drawn.is_some() && strokes.is_some() && !clear(drawn, strokes)
}

/// Does the see-through stroked type `t`, which tells `above`, replace some of what the type `filled`,
/// which tells `below` and is not the same type, draws? It does where it is over that line and both are of
/// one text object with text knockout on, and where its operators filled its glyphs, which are among those
/// of `below`.
fn replaces_some_fills(filled: &TextObject, below: &LineFacts, t: &TextObject, above: &LineFacts) -> bool {
    if same_knockout_object(below, above) {
        return strokes_over(drawn_box(filled, below), t, above);
    }
    let at_one_place = |a: &Rect, b: &Rect| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-3);
    // Both lines have their glyphs in the order drawn.
    let mut filled = below.ink.iter();
    above.strokes_own_fills && !above.ink.is_empty() && above.ink.iter().all(|glyph| filled.any(|fill| at_one_place(fill, glyph)))
}

/// Is type `t` painted without overprint, and some of it filled?
fn fills(t: &TextObject) -> bool {
    t.runs.iter().all(|r| !r.style.overprint_fill && !r.style.overprint_stroke) && t.runs.iter().any(|r| !r.style.fill.is_none())
}

/// Is type `t` drawn with strokes alone, none of which overprints? Characters without paint may be among
/// those stroked.
fn strokes(t: &TextObject) -> bool {
    t.runs.iter().all(|r| r.style.fill.is_none() && !r.style.overprint_stroke) && t.runs.iter().any(|r| r.style.has_stroke())
}

/// What becomes of stroked type drawn over filled type.
enum Pair {
    /// This object draws both ([`filled_and_stroked`]).
    One(Arc<Node>),
    /// The stroke replaces the fill below it, which no one object does. This object has both until the
    /// lines of type are joined, and is taken apart into a group then ([`take_strokes_apart`]).
    Parts(Arc<Node>),
    /// The stroke replaces the fill below it: both go in one knockout group as they are.
    Group,
}

/// What the filled type `below` and the type `above`, drawn over it with strokes alone ([`strokes`]),
/// become, at least one of them see-through or blended. `stroke`: the one stroke of `above`, when an
/// object's own stroke can draw it. `None`: they stay apart.
fn pair(below: &Node, above: &Node, stroke: Option<&StrokeLayer>, lines: &HashMap<NodeId, LineFacts>) -> Option<Pair> {
    if below.opacity >= OPAQUE && hides(above) {
        return None;
    }
    let (under, over) = (lines.get(&below.id)?, lines.get(&above.id)?);
    let filled = bare_type(below).filter(|t| fills(t))?;
    let stroked = bare_type(above)?;
    let whole = same_type(filled, stroked);
    let off_line = over.over == Some(below.id);
    let replaces = if whole || off_line { stroke_replaces_fill(under, over, off_line) } else { replaces_some_fills(filled, under, stroked, over) };
    let shows_fill = replaces && !hides(above);
    if whole
        && below.blend == above.blend
        && let Some(stroke) = stroke
        && filled.runs.iter().all(|r| filled_solid(&r.style))
    {
        if let Some(one) = filled_and_stroked(below, above.opacity, stroke, replaces) {
            return Some(Pair::One(Arc::new(one)));
        }
        if shows_fill {
            // The knockout tells it from a line that one object draws.
            let mut both = Node { knockout: Knockout::On, ..below.clone() };
            both.appearance.items.push(AppearanceItem::Stroke(StrokeLayer { opacity: above.opacity, ..stroke.clone() }));
            return Some(Pair::Parts(Arc::new(both)));
        }
    }
    shows_fill.then_some(Pair::Group)
}

/// Does the line `below` take the stroke of the line `above`, drawn right after it, as its own or as its
/// part of a knockout group ([`join_fills_and_strokes`])?
pub(crate) fn takes_stroke(below: &Node, above: &Node, lines: &HashMap<NodeId, LineFacts>) -> bool {
    if lines.get(&above.id).is_none_or(|over| over.leaning_pen) {
        return false;
    }
    stroked_only(above).and_then(|stroke| pair(below, above, Some(&stroke), lines)).is_some_and(|pair| matches!(pair, Pair::One(_) | Pair::Parts(_)))
}

/// Does type `t` draw glyphs that are images or layers of their own, whatever their characters'
/// paint?
fn has_color_glyphs(t: &TextObject) -> bool {
    vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).glyphs.iter().any(|g| g.image.is_some() || g.colour.is_some())
}

/// The area type `n` paints, its strokes included (`None`: not known, or not a line).
fn painted_area(n: &Node, lines: &HashMap<NodeId, LineFacts>) -> Option<OrientedBox> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let facts = lines.get(&n.id)?;
    // Some glyph drew something its line doesn't tell (a Type 3 glyph's art).
    if facts.ink.len() < t.runs.iter().flat_map(|r| r.text.chars()).filter(|c| !c.is_whitespace()).count() {
        return None;
    }
    let reach = t.char_paint_reach().max(n.appearance.outset());
    ink_box(facts).map(|b| OrientedBox { rect: b.rect.inflate(reach, reach), ..b })
}

/// The box round the painted areas `a` and `b` ([`painted_area`]), when both are known.
fn both_areas(a: Option<OrientedBox>, b: Option<OrientedBox>) -> Option<OrientedBox> {
    a.zip(b).map(|(a, b)| box_round(a, b))
}

/// Are the painted areas `a` and `b` ([`painted_area`]) both known and clear of each other? Two boxes at
/// different angles are when the whole of one is past a side of the other.
fn clear(a: Option<OrientedBox>, b: Option<OrientedBox>) -> bool {
    a.zip(b).is_some_and(|(a, b)| {
        [a.angle, b.angle].into_iter().any(|angle| {
            let (a, b) = (box_at(a, angle), box_at(b, angle));
            a.x1 <= b.x0 || b.x1 <= a.x0 || a.y1 <= b.y0 || b.y1 <= a.y0
        })
    })
}

/// Does type `n` overprint in some of its paint?
fn overprints(n: &Node) -> bool {
    let NodeKind::Text(t) = &n.kind else { return false };
    t.runs.iter().any(|r| r.style.overprint_fill || r.style.overprint_stroke) || n.appearance.items.iter().any(AppearanceItem::overprint)
}

/// A knockout group of lines of type while the lines after it are looked at.
struct TypeGroup {
    /// The lowest filled line in it. The others, if any, are of its text object.
    fill: NodeId,
    /// The box round what its lines draw ([`drawn_box`]).
    drawn: Option<OrientedBox>,
    /// What it holds, bottom first. Its node is empty until all lines are looked at.
    art: VecDeque<Arc<Node>>,
}

/// The knockout groups made, by the id of each.
type TypeGroups = HashMap<NodeId, TypeGroup>;

/// The type that stroked type goes over ([`fill_below`]).
#[derive(Default)]
struct Below {
    /// The place of the same type filled, and the object that has both ([`Pair::One`], [`Pair::Parts`]).
    own: Option<(usize, Pair)>,
    /// The places of the lines that go in one knockout group with the stroked type, the last one first.
    /// `own` is among them if it is known. Empty: there is no such group.
    group: Vec<usize>,
}

/// The type among `kept`, each with the area it paints ([`painted_area`]), that the stroked type `n`,
/// which paints `area`, goes over. Type drawn between them has to be clear of `n`, which would otherwise
/// go below it. The lowest line of a group is filled type that `n` goes over. Lines above it that aren't
/// clear of `n` go in the group too when they are strokes taken off the same line, or filled or stroked
/// type of its text object with text knockout on, which is one such group in the file. `groups`: the
/// groups made. `stroked`: the box round what each object made that has a stroke of its own draws.
fn fill_below(
    kept: &[(Arc<Node>, Option<OrientedBox>)],
    n: &Node,
    area: Option<OrientedBox>,
    lines: &HashMap<NodeId, LineFacts>,
    groups: &TypeGroups,
    stroked: &HashMap<NodeId, Option<OrientedBox>>,
) -> Option<Below> {
    let facts = lines.get(&n.id)?;
    let t = bare_type(n).filter(|t| strokes(t))?;
    let stroke = if facts.leaning_pen { None } else { stroked_only(n) };
    // The area of `n` and the lines that go with it.
    let mut area = area;
    let mut along = vec![];
    let mut own = None;
    // How many of `along` are in the group.
    let mut grouped = 0;
    for (i, (below, under)) in kept.iter().enumerate().rev().take(MAX_LINES_BETWEEN + 1) {
        let made = groups.get(&below.id);
        let line = lines.get(made.map_or(&below.id, |made| &made.fill));
        let one_object = line.is_some_and(|line| same_knockout_object(line, facts));
        let clear_of_area = clear(*under, area);
        let found = match made {
            _ if (own.is_some() || grouped > 0) && (!one_object || clear_of_area) => None,
            // Each stroke taken off the line replaces its own glyph's fill, and with text knockout on the
            // strokes before it too. With text knockout off, strokes of different glyphs that overlap
            // replace each other in the group as well: `Builder::overlaps_note` warns of such overlaps.
            Some(made) if facts.over == Some(made.fill) => line.is_some_and(|line| stroke_replaces_fill(line, facts, true)).then_some(Pair::Group),
            Some(made) => (one_object && strokes_over(made.drawn, t, facts)).then_some(Pair::Group),
            None => match stroked.get(&below.id) {
                // A line that has its own stroke is one element with `n` in the file all the same.
                Some(&drawn) => (one_object && !hides(n) && strokes_over(drawn, t, facts)).then_some(Pair::Group),
                // One object with both would be below the lines that go with `n`.
                None => pair(below, n, stroke.as_ref().filter(|_| along.is_empty()), lines),
            },
        };
        match found {
            Some(Pair::Group) => {
                grouped = along.len() + 1;
                if !one_object {
                    along.push(i);
                    break;
                }
            }
            Some(both) => {
                own = Some((i, both));
                if !one_object {
                    break;
                }
            }
            None if clear_of_area => continue,
            None => {
                let off_one_line = line.is_some_and(|line| line.over.is_some() && line.over == facts.over);
                // In the group an overprinting line would replace the paint below it.
                if overprints(below) || (!one_object && !off_one_line) {
                    break;
                }
            }
        }
        along.push(i);
        area = both_areas(area, *under);
    }
    along.truncate(grouped);
    Some(Below { own, group: along })
}

/// Makes the knockout group `id` in `groups` of the lines `members`, bottom first, in the order they are
/// drawn. The art of those that are such groups goes in it, and so do the fill and the stroke of an object
/// that has both until the lines are joined (`parts`, [`Pair::Parts`]). Their clips to the page (`clips`) go
/// to it. `stroked`: as in [`fill_below`].
fn group_lines(
    id: NodeId,
    members: impl Iterator<Item = Arc<Node>>,
    lines: &HashMap<NodeId, LineFacts>,
    stroked: &HashMap<NodeId, Option<OrientedBox>>,
    groups: &mut TypeGroups,
    parts: &mut HashMap<NodeId, NodeId>,
    clips: &mut PageClips,
) {
    let mut art = VecDeque::new();
    let (mut lowest, mut drawn) = (None, None::<OrientedBox>);
    for member in members {
        clips.join(member.id, id);
        let (fill, box_of) = if let Some(mut made) = groups.remove(&member.id) {
            // The fewer of the two are moved, as a group can take in one line after another.
            if art.len() < made.art.len() {
                while let Some(below) = art.pop_back() {
                    made.art.push_front(below);
                }
                art = made.art;
            } else {
                art.append(&mut made.art);
            }
            (Some(made.fill), made.drawn)
        } else {
            let text = bare_type(&member);
            let own = || {
                let line = lines.get(&member.id)?;
                text.map_or_else(|| ink_box(line), |t| drawn_box(t, line))
            };
            let box_of = stroked.get(&member.id).copied().unwrap_or_else(own);
            let fill = (!text.is_some_and(strokes)).then_some(member.id);
            match parts.remove(&member.id).and_then(|stroke| fill_under_stroke(&member, stroke)) {
                Some(both) => art.extend(both),
                None => art.push_back(member),
            }
            (fill, box_of)
        };
        lowest = lowest.or(fill);
        drawn = drawn.into_iter().chain(box_of).reduce(box_round);
    }
    if let Some(fill) = lowest {
        groups.insert(id, TypeGroup { fill, drawn, art });
    }
}

/// Type filled and the same type stroked over it among `nodes`, at least one of them see-through or
/// blended, become one object where the filled one was, or a knockout group where the stroke replaces
/// the fill and no one object does that ([`Pair`]). So do the strokes taken off a line
/// ([`LineFacts::over`]) and those that replace the fills of some of its glyphs
/// ([`replaces_some_fills`]). A stroke over several lines of its text object is in one group with them,
/// in which a line and its stroke stay one object ([`Pair::One`]) where they can. The stroked type's
/// clip to the page (`clips`) goes to the object or group. `ids`: the id of a new group. Without room
/// for one the lines stay apart.
/// → the objects that have both, and by the id of each of [`Pair::Parts`] that of the stroked type taken off
/// it later.
fn join_fills_and_strokes(
    nodes: &mut Vec<Arc<Node>>,
    lines: &HashMap<NodeId, LineFacts>,
    clips: &mut PageClips,
    ids: &mut dyn FnMut() -> Option<NodeId>,
) -> FilledStrokes {
    let mut parts = HashMap::new();
    if !nodes.iter().any(|n| !hides(n) && lines.contains_key(&n.id)) {
        return FilledStrokes::default();
    }
    let mut kept: Vec<(Arc<Node>, Option<OrientedBox>)> = Vec::with_capacity(nodes.len());
    let mut groups = TypeGroups::new();
    let mut stroked = HashMap::new();
    for n in nodes.drain(..) {
        let area = painted_area(&n, lines);
        let Below { own, group } = fill_below(&kept, &n, area, lines, &groups, &stroked).unwrap_or_default();
        // The places of the lines of the group, the last one first.
        let mut places = vec![];
        if let Some((i, pair)) = own
            && let Some((below, under)) = kept.get_mut(i)
        {
            if matches!(pair, Pair::Parts(_)) {
                parts.insert(below.id, n.id);
            }
            if let Pair::One(both) | Pair::Parts(both) = pair {
                *below = both;
            }
            *under = both_areas(*under, area);
            clips.join(n.id, below.id);
            stroked.insert(below.id, bare_type(&n).zip(lines.get(&n.id)).and_then(|(t, line)| drawn_box(t, line)));
        } else {
            places.push(kept.len());
            kept.push((n, area));
        }
        if group.is_empty() {
            continue;
        }
        places.extend(group);
        // The lines join a group made before, if one is among them.
        let made = places.iter().rev().filter_map(|&at| kept.get(at)).map(|(n, _)| n.id).find(|id| groups.contains_key(id));
        let Some(id) = made.or_else(&mut *ids) else { continue };
        let Some(lowest) = places.pop() else { continue };
        // Taken out from the last one on, so that the places of the others stay.
        let mut above: Vec<(Arc<Node>, Option<OrientedBox>)> = places.into_iter().map(|at| kept.remove(at)).collect();
        above.reverse();
        let Some((below, under)) = kept.get_mut(lowest) else { continue };
        *under = above.iter().fold(*under, |all, (_, area)| both_areas(all, *area));
        let mut group = Node::group(id, vec![]);
        group.knockout = Knockout::On;
        let lowest = std::mem::replace(below, Arc::new(group));
        let members = std::iter::once(lowest).chain(above.into_iter().map(|(n, _)| n));
        group_lines(id, members, lines, &stroked, &mut groups, &mut parts, clips);
    }
    nodes.extend(kept.into_iter().map(|(mut n, _)| {
        if let Some(made) = groups.remove(&n.id)
            && let Some(children) = Arc::make_mut(&mut n).children_mut()
        {
            *children = made.art.into();
        }
        n
    }));
    FilledStrokes { parts, all: stroked.into_keys().collect() }
}

/// The objects among `nodes` that have both a fill and a stroke that replaces it ([`Pair::Parts`]), as
/// knockout groups of the type filled and the type stroked. `parts`: the id of the stroked type of each.
/// The object's clip to the page (`clips`) goes to the group. `ids`: the id of a group. The two stay apart
/// without room for one, in one clip.
fn take_strokes_apart(nodes: &mut Vec<Arc<Node>>, parts: &HashMap<NodeId, NodeId>, clips: &mut PageClips, ids: &mut dyn FnMut() -> Option<NodeId>) {
    if parts.is_empty() {
        return;
    }
    for n in std::mem::take(nodes) {
        let Some(both) = parts.get(&n.id).and_then(|&stroke| fill_under_stroke(&n, stroke)) else {
            nodes.push(n);
            continue;
        };
        if let Some(id) = ids() {
            clips.join(n.id, id);
            let mut group = Node::group(id, both.to_vec());
            group.knockout = Knockout::On;
            nodes.push(Arc::new(group));
        } else if let Some(mut clip) = clips.0.remove(&n.id) {
            if let Some(children) = Arc::make_mut(&mut clip).children_mut() {
                children.extend(both);
            }
            nodes.push(clip);
        } else {
            nodes.extend(both);
        }
    }
}

/// The type `n` filled, and the same type with the stroke of `n` at that stroke's opacity (its id:
/// `stroke`), which goes over it. The characters have the stroke where they stand upright. On slanted
/// type it is the object's own, whose pen is round.
fn fill_under_stroke(n: &Node, stroke: NodeId) -> Option<[Arc<Node>; 2]> {
    let mut fill = Node { knockout: Knockout::Neutral, ..n.clone() };
    let Some(AppearanceItem::Stroke(layer)) = fill.appearance.items.pop() else { return None };
    let mut over = Node { id: stroke, opacity: layer.opacity, ..fill.clone() };
    let layer = StrokeLayer { opacity: 1.0, ..layer };
    let NodeKind::Text(t) = &n.kind else { return None };
    let mut t = unpainted(t);
    if slants(t.xf) {
        over.appearance.items.push(AppearanceItem::Stroke(layer));
    } else {
        t.runs.iter_mut().for_each(|r| r.style.set_stroke_layer(&layer));
    }
    over.kind = NodeKind::Text(Box::new(t));
    Some([Arc::new(fill), Arc::new(over)])
}

/// `n` as type that can be part of a longer type object: point type that isn't hidden, with what its line
/// told, its characters and appearance items painted in plain colors or unpainted (a gradient or pattern
/// is placed in each line's own space). The strokes over another line ([`LineFacts::over`]) are no part of
/// a longer object.
fn part<'a>(n: &'a Node, lines: &'a HashMap<NodeId, LineFacts>) -> Option<(&'a TextObject, &'a LineFacts)> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let point = matches!(t.kind, TextKind::Point) && n.visible && n.extras().mask.is_none() && !t.runs.is_empty();
    let plain = |p: &Paint| matches!(p, Paint::None | Paint::Solid { .. });
    (point && t.runs.iter().all(|r| plain(&r.style.fill) && plain(&r.style.stroke)) && n.appearance.items.iter().all(|i| plain(i.paint())))
        .then_some(())?;
    let facts = lines.get(&n.id)?;
    facts.over.is_none().then_some((t, facts))
}

/// `n` as a line that can be part of a longer type object ([`part`]): horizontal type.
fn line<'a>(n: &'a Node, lines: &'a HashMap<NodeId, LineFacts>) -> Option<(&'a TextObject, &'a LineFacts)> {
    part(n, lines).filter(|(t, _)| !t.vertical)
}

/// Does `t`, the type of `n`, have the angle, the size, the paragraph settings and the look (opacity, blending,
/// appearance) of `t0`, the type of `head`?
fn same_look(n: &Node, t: &TextObject, head: &Node, t0: &TextObject) -> bool {
    let size = |t: &TextObject| t.runs.first().map_or(0.0, |r| r.style.size);
    let lin = |t: &TextObject| {
        let [a, b, c, d, ..] = t.xf.as_coeffs();
        [a, b, c, d]
    };
    n.opacity == head.opacity
        && n.knockout_shape == head.knockout_shape
        && n.blend == head.blend
        && n.knockout == head.knockout
        && n.appearance == head.appearance
        && (size(t) - size(t0)).abs() <= size(t0) * 0.01
        && t.para == t0.para
        && lin(t).iter().zip(lin(t0)).all(|(a, b)| (a - b).abs() < 1e-6)
}

/// What lines of one type object share: where they start, their middle or where they end. In the
/// order they are tried when lines (all as long) share more than one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    Left,
    Center,
    Right,
}

impl Edge {
    const ALL: [Edge; 3] = [Edge::Left, Edge::Center, Edge::Right];

    /// Where the edge of a line from `span.0` to `span.1` along the baseline is.
    fn of(self, span: (f64, f64)) -> f64 {
        match self {
            Edge::Left => span.0,
            Edge::Center => (span.0 + span.1) / 2.0,
            Edge::Right => span.1,
        }
    }

    /// Do lines `a` and `b` share this edge, within `tol`?
    fn shared(self, a: (f64, f64), b: (f64, f64), tol: f64) -> bool {
        (self.of(a) - self.of(b)).abs() <= tol
    }

    /// The alignment of ragged type whose lines share this edge, and of justified type whose
    /// paragraphs' last lines do.
    fn justify(self) -> (Justify, Justify) {
        match self {
            Edge::Left => (Justify::Left, Justify::JustifyLeft),
            Edge::Center => (Justify::Center, Justify::JustifyCenter),
            Edge::Right => (Justify::Right, Justify::JustifyRight),
        }
    }
}

/// Lines of type in a row that may be one type object.
struct Block {
    /// The edge they share.
    edge: Edge,
    /// The step from a wrapped line's baseline to the next (`None`: no line was wrapped).
    leading: Option<f64>,
    /// The step from the baseline of a line ending a paragraph to the next (`None`: none does).
    para: Option<f64>,
    /// Each line's baseline below the first (text space).
    ys: Vec<f64>,
    /// Where each line starts and ends along the baseline, from the first line's start.
    spans: Vec<(f64, f64)>,
    /// The line after them is like them, shares an edge with the last one and is no further from
    /// it than they are from each other: the last one may belong with it instead.
    next_takes_last: bool,
}

/// The lines from `nodes`' first on that share an edge, its angle, font and size, its look
/// (opacity, blending, appearance) and steps down by one leading after a wrapped line and by
/// another (the leading and paragraph spacing) after a line ending a paragraph: the block they
/// make (`None`: the first isn't a line). `knocked_out`: the lines whose knockout group ends it ([`joinable`]).
fn block(nodes: &[Arc<Node>], lines: &HashMap<NodeId, LineFacts>, knocked_out: &HashSet<NodeId>) -> Option<Block> {
    let (head, (t0, f0)) = nodes.first().and_then(|n| Some((n, line(n, lines)?)))?;
    let st = t0.first_style();
    let size = st.size;
    let inv = t0.xf.inverse();
    let tol = size * 0.02;
    let first = (0.0, f0.length);
    let (mut ys, mut spans, mut wraps) = (vec![0.0], vec![first], f0.wraps);
    let mut edges = Edge::ALL.to_vec();
    let (mut leading, mut para): (Option<f64>, Option<f64>) = (None, None);
    let mut next_takes_last = false;
    let mut runs = t0.runs.len();
    let mut joins = joinable(head, lines, knocked_out);
    for n in nodes.iter().skip(1).take_while(|n| joins(n)) {
        let Some((t, f)) = line(n, lines) else { break };
        if !wraps && leading.is_none() && runs + t.runs.len() > MAX_POINT_RUNS {
            break;
        }
        let s = t.first_style();
        // Lines that weren't wrapped are told apart by how they are painted too (filled, stroked or
        // both), and unpainted ones (the text of a scanned page) stay where they are. Characters
        // without paint under the object's own fill and stroke are painted.
        let paints = |s: &CharStyle| (!s.fill.is_none(), s.has_stroke());
        let unpainted = paints(&s) == (false, false) && head.appearance.items.is_empty();
        if !wraps && leading.is_none() && (paints(&s) != paints(&st) || unpainted) {
            break;
        }
        let alike = same_look(n, t, head, t0) && s.font_family == st.font_family && s.font_style == st.font_style;
        let at = inv * (t.xf * Point::ZERO);
        let step = at.y - ys.last().copied().unwrap_or_default();
        if !alike || !(step > size * 0.5 && step < size * 4.0) {
            break;
        }
        let span = (at.x, at.x + f.length);
        let shared: Vec<Edge> = edges.iter().copied().filter(|e| e.shared(first, span, tol)).collect();
        let slot = if wraps { &mut leading } else { &mut para };
        if shared.is_empty() || slot.is_some_and(|s| (s - step).abs() > size * 0.01) {
            let last = spans.last().copied().unwrap_or(first);
            next_takes_last = slot.is_none_or(|s| step <= s + size * 0.01) && Edge::ALL.iter().any(|e| e.shared(last, span, tol));
            break;
        }
        slot.get_or_insert(step);
        edges = shared;
        ys.push(at.y);
        spans.push(span);
        wraps = f.wraps;
        runs += t.runs.len();
    }
    Some(Block { edge: edges.first().copied()?, leading, para, ys, spans, next_takes_last })
}

/// How far a line's characters' tracking may stray (thousandths of an em) and still be one
/// value: placing each glyph where the file put it (#722) tracks characters a little apart where
/// the file's widths are rounded, or it moved a glyph a hair (`TJ`).
pub(crate) const EVEN_TRACKING: f64 = 10.0;

/// How far the tracking of a wrapped line's spaces may stray (thousandths of an em, a fiftieth of
/// an em) and still be one value: each space the file draws beside a wider gap is tracked apart.
const SPACE_TRACKING_TOLERANCE: f64 = 20.0;

/// A line's spacing: the tracking after its letters, and how much more its spaces take (word
/// spacing, `Tw`; `None` when it has none). `None` when its letters are tracked apart (set by
/// hand), or its spaces more than `slack` apart.
fn line_spacing(t: &TextObject, slack: f64) -> Option<(f64, Option<f64>)> {
    // The tracking of the runs with characters that are spaces (`true`) or that aren't.
    let tracking = |space: bool| -> Vec<f64> {
        t.runs.iter().filter(|r| r.text.chars().any(|c| c.is_whitespace() == space)).map(|r| r.style.tracking).collect()
    };
    let letters = tracking(false);
    let one = median(letters.clone())?;
    letters.iter().all(|x| (x - one).abs() <= EVEN_TRACKING).then_some(())?;
    let spaces = tracking(true);
    let word = match median(spaces.clone()) {
        Some(s) => {
            spaces.iter().all(|x| (x - s).abs() <= slack).then_some(())?;
            Some(s - one)
        }
        None => None,
    };
    Some((one, word))
}

/// The one word spacing (thousandths of an em past the letters' tracking) of lines spaced
/// `words` (`None`: no spaces): 0 for lines without.
fn one_word_spacing(words: &[Option<f64>]) -> Option<f64> {
    let w: Vec<f64> = words.iter().flatten().copied().collect();
    let Some(one) = median(w.clone()) else { return Some(0.0) };
    w.iter().all(|x| (x - one).abs() <= EVEN_TRACKING).then_some(if one.abs() <= EVEN_TRACKING { 0.0 } else { one })
}

/// Lines `texts` of block `b` (`head` is the first one's node) as one area type object, aligned on
/// the edge they share or justified, when laying it out breaks its lines where the file does.
fn area_type(head: &Node, texts: &[(&TextObject, &LineFacts)], b: &Block) -> Option<TextObject> {
    let (first, _) = texts.first()?;
    let size = first.first_style().size;
    let leading = b.leading?;
    let space = b.para.map_or(0.0, |p| p - leading);
    (space > -size * 0.01).then_some(())?;
    let (ragged, justified) = b.edge.justify();
    // Each line's tracking and word spacing. A justified line spaces its words out (word spacing,
    // `Tw`), which justification does again (#722); word spacing the same on every line is the
    // type's own.
    // A wrapped line's spaces may each be tracked apart, within a fiftieth of an em of each other.
    let spacings: Vec<(f64, Option<f64>)> =
        texts.iter().map(|(t, f)| line_spacing(t, if f.wraps { SPACE_TRACKING_TOLERANCE } else { EVEN_TRACKING })).collect::<Option<_>>()?;
    let trackings: Vec<f64> = spacings.iter().map(|(t, _)| *t).collect();
    let words: Vec<Option<f64>> = spacings.iter().map(|(_, w)| *w).collect();
    let wrapped: Vec<f64> = texts.iter().filter(|(_, f)| f.wraps).map(|(_, f)| f.length).collect();
    let longest = |v: &[f64]| v.iter().copied().fold(0.0, f64::max);
    let mut tries = vec![];
    // Wrapped lines all as long: justified (a paragraph's last line aligned on the edge the lines
    // share), tracked and word spaced as the lines that end paragraphs are (the others are spaced out).
    let full = longest(&wrapped);
    let ends: Vec<usize> = texts.iter().enumerate().filter(|(_, (_, f))| !f.wraps).map(|(i, _)| i).collect();
    let end_words: Vec<Option<f64>> = ends.iter().filter_map(|i| words.get(*i).copied()).collect();
    if wrapped.len() >= 2
        && wrapped.iter().all(|l| (full - l).abs() <= size * 0.02)
        && let Some(word) = one_word_spacing(&end_words)
    {
        let tracking =
            median(ends.iter().filter_map(|i| trackings.get(*i).copied()).collect()).or_else(|| trackings.iter().copied().reduce(f64::min))?;
        tries.push((justified, full, tracking, word));
    }
    // Every line spaced alike: ragged.
    if let Some(word) = one_word_spacing(&words) {
        let all: Vec<f64> = texts.iter().map(|(_, f)| f.length).collect();
        tries.push((ragged, longest(&all) + size * 0.02, median(trackings)?, word));
    }
    tries.into_iter().find_map(|(justify, width, tracking, word)| {
        let spacing = AreaSpacing { leading, space: space.max(0.0), tracking, word };
        laid_out(head, texts, b, justify, width, &spacing)
    })
}

/// How the lines of area type are spaced.
struct AreaSpacing {
    /// The step from one line's baseline to the next.
    leading: f64,
    /// The extra step before a paragraph.
    space: f64,
    /// The tracking of its characters (thousandths of an em).
    tracking: f64,
    /// How much more its spaces are tracked.
    word: f64,
}

/// The leading to set on the characters of lines `texts`, set in `size` and stepping down by
/// `step`: `None` (Auto) when it is Auto's (120% of the size) for all of them.
fn set_leading(texts: &[(&TextObject, &LineFacts)], size: f64, step: f64) -> Option<f64> {
    let explicit = (step - size * 1.2).abs() > size * 1e-3 || texts.iter().any(|(t, _)| t.runs.iter().any(|r| (r.style.size - size).abs() > 1e-9));
    explicit.then_some((step * 1000.0).round() / 1000.0)
}

/// Append `text` set in `style` to `runs`, in the last run when it has that style. A glyph chosen for a
/// character is for one character of its run.
fn push_run(runs: &mut Vec<TextRun>, text: &str, style: CharStyle) {
    match runs.last_mut() {
        Some(last) if last.style == style && style.glyph_alternate.is_none() => last.text.push_str(text),
        _ => runs.push(TextRun { text: text.to_string(), style, inline: None }),
    }
}

/// Append `end` (a space or a line break) set in `style`, without the glyph it may have for a character,
/// to `runs` after those of `line`, unless an ActualText goes on to the next line, or the line's own
/// text ends in it.
fn end_line(runs: &mut Vec<TextRun>, line: (&TextObject, &LineFacts), end: &str, style: CharStyle) {
    if !line.1.runs_on && !line.0.runs.last().is_some_and(|r| r.text.ends_with(end)) {
        push_run(runs, end, CharStyle { glyph_alternate: None, ..style });
    }
}

/// The first of lines `texts` with the text `runs` of all of them, and the fonts the file carries
/// that draw them. `None` when they use more than `MAX_FILE_FONTS` distinct carried fonts.
pub(crate) fn joined(texts: &[(&TextObject, &LineFacts)], runs: Vec<TextRun>) -> Option<TextObject> {
    let (first, _) = texts.first()?;
    let mut t = (*first).clone();
    t.runs = runs;
    let mut fonts: Vec<FileFont> = vec![];
    for f in texts.iter().flat_map(|(t, _)| t.file_fonts_in_use()) {
        if !fonts.contains(f) {
            if fonts.len() == vectorcraft_doc::text::MAX_FILE_FONTS {
                return None;
            }
            fonts.push(f.clone());
        }
    }
    t.file_fonts = (!fonts.is_empty()).then(|| {
        let resources = fonts
            .iter()
            .filter_map(|font| {
                texts
                    .iter()
                    .find_map(|(line, _)| {
                        line.file_fonts_in_use().iter().any(|f| f.key == font.key).then(|| line.file_fonts.as_ref()?.face(&font.key)).flatten()
                    })
                    .map(|face| (font.key.clone(), face))
            })
            .collect();
        let mut kept = FileFonts::new(fonts, &t.plain_text());
        kept.bind(resources);
        Box::new(kept)
    });
    Some(t)
}

/// Does `laid`, the layout of `t`, set lines `texts` of block `b` where the file has them, `left`
/// being where its own x = 0 is from the first line's start? `full`: the wrapped lines are
/// justified, and end where the file's do too.
fn lays_out_alike(t: &TextObject, laid: &TextLayout, texts: &[(&TextObject, &LineFacts)], b: &Block, left: f64, full: bool) -> bool {
    let tol = t.first_style().size * 0.05;
    let plain = t.plain_text();
    !laid.overflow
        && laid.lines.len() == texts.len()
        && laid.lines.iter().zip(texts).zip(b.ys.iter().zip(&b.spans)).all(|((l, (line, f)), (y, span))| {
            let text = plain.get(l.start..l.end).unwrap_or_default();
            text.trim() == line.plain_text().trim()
                && (l.baseline - y).abs() <= tol
                && (l.x0 + left - span.0).abs() <= tol
                && (!full || !f.wraps || (l.x1 + left - span.1).abs() <= tol)
        })
}

/// The area type of lines `texts` (block `b`; `head` is the first one's node): `width` wide,
/// aligned `justify` and spaced `spacing`; `None` when it doesn't lay out as the lines did, or isn't
/// drawn as they are ([`drawn_alike`]).
fn laid_out(head: &Node, texts: &[(&TextObject, &LineFacts)], b: &Block, justify: Justify, width: f64, spacing: &AreaSpacing) -> Option<TextObject> {
    let (first, _) = texts.first()?;
    let size = first.first_style().size;
    let leading = set_leading(texts, size, spacing.leading);
    let mut runs: Vec<TextRun> = vec![];
    for (k, (t, f)) in texts.iter().enumerate() {
        let mut style = CharStyle::default();
        for r in &t.runs {
            style = r.style.clone();
            style.tracking = if r.text.trim().is_empty() { spacing.tracking + spacing.word } else { spacing.tracking };
            style.leading = leading;
            push_run(&mut runs, &r.text, style.clone());
        }
        // A wrapped line's space, or the end of a paragraph.
        if k + 1 < texts.len() {
            if f.wraps {
                style.tracking = spacing.tracking + spacing.word;
                end_line(&mut runs, (t, f), " ", style);
            } else {
                end_line(&mut runs, (t, f), "\n", style);
            }
        }
    }
    let mut t = joined(texts, runs)?;
    t.para.justify = justify;
    t.para.space_before = spacing.space;
    let last = b.ys.last().copied()?;
    let db = vectorcraft_text::FontDb::global();
    // The frame's left side puts the edge the lines share where the file has it.
    let edge = b.edge.of(b.spans.first().copied()?);
    let left = match b.edge {
        Edge::Left => edge,
        Edge::Center => edge - width / 2.0,
        Edge::Right => edge - width,
    };
    t.xf *= Affine::translate((left, 0.0));
    // The frame's top puts the first baseline where the file has it.
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, width, last + spacing.leading.max(size) + size)) };
    let top = -vectorcraft_text::layout(db, &t).lines.first()?.baseline;
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, top, width, last + spacing.leading.max(size))) };
    let laid = vectorcraft_text::layout(db, &t);
    let justified = justify == b.edge.justify().1;
    let same = lays_out_alike(&t, &laid, texts, b, left, justified) && drawn_alike(head, &t, glyphs_by_line(&laid));
    t.cached_bounds = Some(laid.bounds);
    same.then_some(t)
}

/// The furthest apart (in ems) the baselines of lines that weren't wrapped may be and still be
/// read as one point type object: further apart, they are labels one below another.
const MAX_POINT_LEADING: f64 = 2.0;

/// The most style runs a point type object made by joining lines may hold: the PDF export goes
/// through an object's glyphs once per run.
const MAX_POINT_RUNS: usize = 512;

/// The glyphs of each line of `laid`.
fn glyphs_by_line(laid: &TextLayout) -> impl Iterator<Item = &[PositionedGlyph]> {
    laid.lines.iter().map(move |l| laid.glyphs.get(l.glyph_start..l.glyph_end).unwrap_or_default())
}

/// Do the glyphs of one of `lines` reach down into those of the next ones, with their run and object strokes
/// (miter spikes included)?
fn lines_overlap<'a>(lines: impl IntoIterator<Item = &'a [PositionedGlyph]>, runs: &[Option<Stroke>], strokes: &[Stroke]) -> bool {
    let ink = |g: &PositionedGlyph| {
        let character = runs.get(g.run).and_then(Option::as_ref);
        let drawn = character.into_iter().chain(strokes).map(|s| kurbo::stroke(g.outline.iter(), s, &StrokeOpts::default(), 0.05).bounding_box());
        drawn.fold(g.outline.bounding_box(), |a, b| a.union(b))
    };
    let mut lowest = f64::NEG_INFINITY;
    lines.into_iter().any(|glyphs| {
        let ink = glyphs.iter().filter(|g| !g.outline.elements().is_empty()).map(ink).reduce(|a, b| a.union(b));
        let Some(ink) = ink else { return false };
        let overlaps = ink.y0 < lowest;
        lowest = lowest.max(ink.y1);
        overlaps
    })
}

/// A pen that draws a stroke `width` wide with `join` between its segments.
fn pen(width: f64, join: LineJoin, miter_limit: f64) -> Stroke {
    let join = match join {
        LineJoin::Miter => Join::Miter,
        LineJoin::Round => Join::Round,
        LineJoin::Bevel => Join::Bevel,
    };
    Stroke::new(width).with_join(join).with_miter_limit(miter_limit)
}

/// Is one object `t` whose lines have the glyphs `lines` drawn as its lines are (`head` is the first one's
/// node)? Not when they overlap and are stroked, see-through or blended.
fn drawn_alike<'a>(head: &Node, t: &TextObject, lines: impl IntoIterator<Item = &'a [PositionedGlyph]>) -> bool {
    let of_run = |s: &CharStyle| s.has_stroke().then(|| pen(s.stroke_width, s.stroke_join, s.stroke_miter_limit));
    let runs: Vec<_> = t.runs.iter().map(|r| of_run(&r.style)).collect();
    // Imported type starts with no appearance items; [`join_strokes`] and
    // [`join_fills_and_strokes`] add a stroke, or a fill and a stroke.
    let of_item = |i: &AppearanceItem| if let AppearanceItem::Stroke(s) = i { Some(pen(s.width, s.join, s.miter_limit)) } else { None };
    let strokes: Vec<_> = head.appearance.items.iter().filter_map(of_item).collect();
    let composited = head.opacity < 0.999 || head.blend != BlendMode::Normal || !head.appearance.items.is_empty() || runs.iter().any(Option::is_some);
    !(composited && lines_overlap(lines, &runs, &strokes))
}

/// Lines `texts` of block `b` (`head` is the first one's node) as one point type object, a
/// paragraph per line, aligned on the edge they share: each line keeps its characters' own
/// spacing. `None` when they don't step down evenly, a layout doesn't set them where the file
/// does, or one object isn't drawn as they are ([`drawn_alike`]).
fn point_type(head: &Node, texts: &[(&TextObject, &LineFacts)], b: &Block) -> Option<TextObject> {
    let (first, _) = texts.first()?;
    let size = first.first_style().size;
    if let (Some(leading), Some(para)) = (b.leading, b.para) {
        ((leading - para).abs() <= size * 0.01).then_some(())?;
    }
    // The steps' mean: the file rounds each of them.
    let step = b.ys.last()? / (texts.len().checked_sub(1).filter(|n| *n > 0)? as f64);
    (step <= size * MAX_POINT_LEADING).then_some(())?;
    let leading = set_leading(texts, size, step);
    let mut runs: Vec<TextRun> = vec![];
    for (k, (t, f)) in texts.iter().enumerate() {
        let mut style = CharStyle::default();
        for r in &t.runs {
            style = CharStyle { leading, ..r.style.clone() };
            push_run(&mut runs, &r.text, style.clone());
        }
        if k + 1 < texts.len() {
            // Point type breaks its lines only at line breaks, and the replacement has none here.
            if f.runs_on {
                return None;
            }
            end_line(&mut runs, (t, f), "\n", style);
        }
    }
    let mut t = joined(texts, runs)?;
    t.para.justify = b.edge.justify().0;
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    // The anchor puts the edge the lines share where the file has it.
    let left = match b.edge {
        Edge::Left => 0.0,
        Edge::Center | Edge::Right => median(laid.lines.iter().zip(&b.spans).map(|(l, span)| span.0 - l.x0).collect())?,
    };
    t.xf *= Affine::translate((left, 0.0));
    let same = lays_out_alike(&t, &laid, texts, b, left, false) && drawn_alike(head, &t, glyphs_by_line(&laid));
    t.cached_bounds = Some(laid.bounds);
    same.then_some(t)
}

/// The type object the first lines of `nodes` (block `b`) make together, and how many they are:
/// area type when they were wrapped in a frame, else point type with at most `MAX_POINT_RUNS` runs.
/// Wrapped lines sharing their left edge that a frame doesn't break alike stay lines; a shared
/// center or right edge tells that they may be one object still.
fn join(nodes: &[Arc<Node>], lines: &HashMap<NodeId, LineFacts>, b: &mut Block) -> Option<(usize, TextObject)> {
    let count = b.ys.len();
    let texts: Vec<(&TextObject, &LineFacts)> = nodes.get(..count)?.iter().map(|n| line(n, lines)).collect::<Option<_>>()?;
    let head = nodes.first()?;
    if count > 1
        && let Some(area) = area_type(head, &texts, b)
    {
        return Some((count, area));
    }
    if b.leading.is_some() && b.edge == Edge::Left {
        return None;
    }
    let count = if b.next_takes_last { count - 1 } else { count };
    let texts = texts.get(..count)?;
    if texts.iter().map(|(t, _)| t.runs.len()).sum::<usize>() > MAX_POINT_RUNS {
        return None;
    }
    b.ys.truncate(count);
    b.spans.truncate(count);
    Some((count, point_type(head, texts, b)?))
}

/// Tells of each line after `head` in turn whether it may be joined with those before it. It may not where the
/// lines would then be of more than one text object and one of them goes in a knockout group with others of its
/// text object (`knocked_out`), which such lines can't. Nor may it where `head` is a knockout group of a fill and
/// a stroke and the line touches one before it: joined lines have every stroke over every fill.
fn joinable<'a>(head: &Node, lines: &'a HashMap<NodeId, LineFacts>, knocked_out: &'a HashSet<NodeId>) -> impl FnMut(&Node) -> bool + use<'a> {
    let object = |id: NodeId| lines.get(&id).and_then(|line| line.knockout_object);
    let first = object(head.id);
    let mut knocks_out = knocked_out.contains(&head.id);
    let mut mixed = false;
    let parts = head.knockout == Knockout::On;
    let mut painted = if parts { painted_area(head, lines) } else { None };
    move |n| {
        knocks_out |= knocked_out.contains(&n.id);
        mixed |= object(n.id) != first;
        if parts {
            let area = painted_area(n, lines);
            if !clear(painted, area) {
                return false;
            }
            painted = both_areas(painted, area);
        }
        !(knocks_out && mixed)
    }
}

/// Lines of type in a row among `nodes` that were one type object in the file's editor become one
/// again (see [`join`]). A line's clip to the page (`clips`) goes to that object. `knocked_out`: the lines
/// that go in a knockout group with others of their text object ([`lines_that_knock_out`]).
/// → by the id of each such object, those of its lines.
fn join_paragraphs(
    nodes: &mut Vec<Arc<Node>>,
    lines: &HashMap<NodeId, LineFacts>,
    knocked_out: &HashSet<NodeId>,
    clips: &mut PageClips,
) -> HashMap<NodeId, Vec<NodeId>> {
    let mut lines_of = HashMap::new();
    let old = std::mem::take(nodes);
    nodes.reserve(old.len());
    let mut rest = old.as_slice();
    while let Some(head) = rest.first() {
        // How many nodes are done: one that isn't a line, or the lines of a block.
        let mut done = 1;
        if let Some(mut b) = block(rest, lines, knocked_out) {
            let count = b.ys.len();
            if let Some((joined, text)) = join(rest, lines, &mut b) {
                let mut head = head.clone();
                Arc::make_mut(&mut head).kind = NodeKind::Text(Box::new(text));
                rest.iter().take(joined).skip(1).for_each(|line| clips.join(line.id, head.id));
                lines_of.insert(head.id, rest.iter().take(joined).map(|line| line.id).collect());
                nodes.push(head);
                rest = rest.get(joined..).unwrap_or_default();
                continue;
            }
            // Lines that don't make area type: none of them starts it either. The last of lines
            // that weren't wrapped may start the next object.
            done = if b.leading.is_some() { count } else { count.max(2) - 1 };
        }
        let (kept, after) = rest.split_at_checked(done).unwrap_or((rest, &[]));
        nodes.extend_from_slice(kept);
        rest = after;
    }
    lines_of
}
