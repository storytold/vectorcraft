//! The type of one text object with text knockout on, whose glyphs replace each other where they
//! overlap (PDF Reference 1.7, section 5.2.7). Type objects of it that paint over each other and show
//! what is below them go in one knockout group, after the lines are joined.

use std::cell::{Cell, OnceCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use kurbo::{BezPath, Shape, Stroke, StrokeOpts};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Knockout, Node, NodeId, NodeKind, OrientedBox, TextObject};
use vectorcraft_text::PositionedGlyph;

use super::{MAX_LINES_BETWEEN, OPAQUE, PageClips, box_round, clear, fill_under_stroke, half_width, overprints, pen, stroke_reach};
use crate::import_text::LineFacts;

/// How many boxes of glyphs and pairs of them are looked at for each glyph of the type that is compared, and
/// at the least in all. Type compared past it counts as overlapping: in one group, type of a text object that
/// is apart draws as it does without the group.
const LOOKS_PER_GLYPH: usize = 512;
const MIN_LOOKS: usize = 1 << 16;

/// How many looks are left ([`LOOKS_PER_GLYPH`]).
struct Looks(Cell<usize>);

impl Looks {
    fn of(elements: &[Option<Element<'_>>]) -> Self {
        let art = elements.iter().flatten().flat_map(|(_, art)| art);
        let glyphs: usize = art.filter_map(|a| a.ink.as_ref()).map(|ink| ink.each.len()).sum();
        Self(Cell::new(glyphs.saturating_mul(LOOKS_PER_GLYPH).max(MIN_LOOKS)))
    }

    /// Takes `count` looks. `false`: there are not so many left, and none after this.
    fn take(&self, count: usize) -> bool {
        let left = self.0.get().checked_sub(count);
        self.0.set(left.unwrap_or(0));
        left.is_some()
    }
}

/// The type objects that have a fill and a stroke of their own, each drawn by the file as two lines.
#[derive(Default)]
pub(super) struct FilledStrokes {
    /// Those whose stroke replaces the fill, which no one object draws: the id of the stroked type of
    /// each, which is taken off it later.
    pub parts: HashMap<NodeId, NodeId>,
    /// All of them.
    pub all: HashSet<NodeId>,
}

impl FilledStrokes {
    /// Adds `n`, an element of a knockout group, to `art`: as the type filled and the type stroked where
    /// its fill is see-through and the opacity is not that of the object. The opacity of a fill lessens
    /// what an object knocks out, and that of the object does not. `ids`: the id of the type stroked.
    /// Without room for it `n` stays one object.
    fn push_elements(&mut self, n: Arc<Node>, ids: &mut dyn FnMut() -> Option<NodeId>, art: &mut Vec<Arc<Node>>) {
        let both = if let Some(stroke) = self.parts.remove(&n.id) {
            fill_under_stroke(&n, stroke)
        } else if self.has_faint_fill(&n) {
            with_character_fill(&n).and_then(|filled| fill_under_stroke(&filled, ids()?))
        } else {
            None
        };
        match both {
            Some(both) => art.extend(both),
            None => art.push(n),
        }
    }

    /// Is `n` one of the objects, with a fill at an opacity of its own?
    fn has_faint_fill(&self, n: &Node) -> bool {
        self.all.contains(&n.id)
            && matches!(n.appearance.items.as_slice(), [AppearanceItem::Fill(fill), AppearanceItem::Stroke(_)] if fill.opacity < OPAQUE)
    }
}

/// The type `n`, whose own fill is below its own stroke, with that fill on its characters and its opacity on
/// the object. The stroke keeps the opacity it has.
fn with_character_fill(n: &Node) -> Option<Node> {
    let mut filled = n.clone();
    let AppearanceItem::Fill(fill) = filled.appearance.items.remove(0) else { return None };
    filled.opacity *= fill.opacity;
    let NodeKind::Text(t) = &mut filled.kind else { return None };
    t.runs.iter_mut().for_each(|r| r.style.fill = fill.paint.clone());
    Some(filled)
}

/// Boxes round what glyphs paint, and the box round all of them.
struct Boxes {
    each: Vec<OrientedBox>,
    around: OrientedBox,
}

impl Boxes {
    /// `None`: there are none.
    fn of(each: Vec<OrientedBox>) -> Option<Self> {
        let around = each.iter().copied().reduce(box_round)?;
        Some(Self { each, around })
    }

    /// Does one of these boxes, `reach` larger on each side, overlap one of `other`, `other_reach` larger?
    /// Without `looks` left to tell, they do.
    fn meet(&self, reach: f64, other: &Self, other_reach: f64, looks: &Looks) -> bool {
        let apart = |a: OrientedBox, b: OrientedBox| clear(Some(larger(a, reach)), Some(larger(b, other_reach)));
        if apart(self.around, other.around) {
            return false;
        }
        if !looks.take(self.each.len() + other.each.len()) {
            return true;
        }
        let near: Vec<OrientedBox> = self.each.iter().copied().filter(|&a| !apart(a, other.around)).collect();
        let others: Vec<OrientedBox> = other.each.iter().copied().filter(|&b| !apart(self.around, b)).collect();
        if !looks.take(near.len().saturating_mul(others.len())) {
            return true;
        }
        near.iter().any(|&a| others.iter().any(|&b| !apart(a, b)))
    }
}

/// `b` with its sides `reach` further out.
fn larger(b: OrientedBox, reach: f64) -> OrientedBox {
    OrientedBox { rect: b.rect.inflate(reach, reach), ..b }
}

/// What a type object paints.
struct TypeArt<'a> {
    node: &'a Node,
    text: &'a TextObject,
    /// The ink of its glyphs, strokes left out. `None`: it has none, or no paint ([`has_paint`]). Where only
    /// some glyphs have paint, the boxes of all of them count: a group with type that is apart draws the same.
    ink: Option<Boxes>,
    /// Some glyphs with paint draw art that `ink` doesn't tell ([`LineFacts::has_type3`]).
    unknown: bool,
    /// How far its strokes reach past the ink, by half their width.
    reach: f64,
    /// How far the corners of its strokes may reach past the ink.
    corners: f64,
    /// How far its paint that shows what is below it reaches past the ink. `None`: all of it is opaque.
    shows: Option<f64>,
    /// The ink with the strokes as their joins draw them ([`drawn_boxes`]).
    drawn: OnceCell<Option<Boxes>>,
}

impl TypeArt<'_> {
    fn drawn(&self) -> Option<&Boxes> {
        self.drawn.get_or_init(|| drawn_boxes(self.node, self.text)).as_ref()
    }

    /// Does it paint something?
    fn paints(&self) -> bool {
        self.unknown || self.ink.is_some()
    }

    /// Does this type show some of what `below`, drawn before it, paints? Without `looks` left to tell, it does,
    /// and so it does where one of them draws art whose place is unknown.
    fn shows_through_to(&self, below: &Self, looks: &Looks) -> bool {
        if !looks.take(1) {
            return true;
        }
        if self.unknown || below.unknown {
            return self.shows.is_some() && self.paints() && below.paints();
        }
        let Some((reach, (ink, under))) = self.shows.zip(self.ink.as_ref().zip(below.ink.as_ref())) else { return false };
        if ink.meet(reach, under, below.reach, looks) {
            return true;
        }
        let (corners, under_corners) = (if reach > 0.0 { self.corners } else { 0.0 }, below.corners);
        if (corners <= reach && under_corners <= below.reach) || !ink.meet(corners, under, under_corners, looks) {
            return false;
        }
        // Only a mitered corner may be over the other type.
        let drawn = if reach > 0.0 { self.drawn() } else { Some(ink) };
        drawn.zip(below.drawn()).is_some_and(|(drawn, under)| drawn.meet(0.0, under, 0.0, looks))
    }
}

/// The upright box round each glyph of the type object `n`, whose type is `t`, with its strokes, corners included.
/// `None`: it lays out no glyph with an outline.
fn drawn_boxes(n: &Node, t: &TextObject) -> Option<Boxes> {
    let of_run = |s: &CharStyle| s.has_stroke().then(|| pen(s.stroke_width, s.stroke_join, s.stroke_miter_limit));
    let runs: Vec<_> = t.runs.iter().map(|r| of_run(&r.style)).collect();
    let of_item = |i: &AppearanceItem| if let AppearanceItem::Stroke(s) = i { Some(pen(s.width, s.join, s.miter_limit)) } else { None };
    let strokes: Vec<_> = n.appearance.items.iter().filter_map(of_item).collect();
    let drawn = |g: &PositionedGlyph| {
        let mut outline = g.outline.clone();
        outline.apply_affine(t.xf);
        let stroked = |along: &BezPath, pen: &Stroke| kurbo::stroke(along.iter(), pen, &StrokeOpts::default(), 0.05);
        // The characters' stroke leans and stretches with the type, and the object's own does not.
        let character = runs.get(g.run).and_then(Option::as_ref).map(|pen| {
            let mut stroke = stroked(&g.outline, pen);
            stroke.apply_affine(t.xf);
            stroke.bounding_box()
        });
        let own = strokes.iter().map(|pen| stroked(&outline, pen).bounding_box());
        OrientedBox::aligned(character.into_iter().chain(own).fold(outline.bounding_box(), |a, b| a.union(b)))
    };
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    Boxes::of(laid.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).map(drawn).collect())
}

/// The type of one object, or of the objects of a knockout group, with the text object it is all of.
type Element<'a> = (usize, Vec<TypeArt<'a>>);

/// What tells which text object type is of and what it paints.
struct Told<'a> {
    lines: &'a HashMap<NodeId, LineFacts>,
    /// The lines of each object that lines joined in.
    joined: &'a HashMap<NodeId, Vec<NodeId>>,
    strokes: &'a FilledStrokes,
}

impl Told<'_> {
    /// `n` as type of one text object with text knockout on: a type object, or a knockout group of such
    /// objects with nothing else set on it. `None`: it is something else.
    fn element<'a>(&self, n: &'a Node) -> Option<Element<'a>> {
        let NodeKind::Group { children, clip: false } = &n.kind else { return self.type_art(n).map(|(object, art)| (object, vec![art])) };
        let plain = n.visible
            && n.knockout == Knockout::On
            && !n.isolate
            && !n.knockout_shape
            && n.opacity >= OPAQUE
            && n.blend == BlendMode::Normal
            && *n.appearance == Appearance::default()
            && n.extras().mask.is_none();
        if !plain {
            return None;
        }
        let of: Vec<(usize, TypeArt<'a>)> = children.iter().map(|c| self.type_art(c)).collect::<Option<_>>()?;
        let object = of.first()?.0;
        of.iter().all(|(other, _)| *other == object).then(|| (object, of.into_iter().map(|(_, art)| art).collect()))
    }

    /// The type object `n` and the text object its lines are of. `None`: it is no such type, it overprints
    /// what is below it, or it has something set on it that an element of a knockout group composites
    /// differently.
    fn type_art<'a>(&self, n: &'a Node) -> Option<(usize, TypeArt<'a>)> {
        let NodeKind::Text(text) = &n.kind else { return None };
        let items = &n.appearance.items;
        let bare = n.visible
            && !n.isolate
            && !n.knockout_shape
            && (n.knockout == Knockout::Neutral || self.strokes.parts.contains_key(&n.id))
            && n.extras().mask.is_none()
            && !overprints(n)
            && text.runs.iter().all(|r| r.inline.is_none())
            // Another see-through stroke is a path of the file, which no text object has.
            && (self.strokes.all.contains(&n.id) || !items.iter().any(is_see_through));
        if !bare {
            return None;
        }
        let own = [n.id];
        let ids = self.joined.get(&n.id).map_or(&own[..], Vec::as_slice);
        let lines: Vec<&LineFacts> = ids.iter().map(|id| self.lines.get(id)).collect::<Option<_>>()?;
        let object = lines.first()?.knockout_object?;
        if lines.iter().any(|line| line.knockout_object != Some(object)) {
            return None;
        }
        let ink = lines.iter().flat_map(|line| {
            let upright = if line.ink_turned.is_empty() { line.ink.as_slice() } else { &[] };
            line.ink_turned.iter().copied().chain(upright.iter().chain(&line.undrawn_ink).copied().map(OrientedBox::aligned))
        });
        let painted = has_paint(n, text);
        let unknown = painted && lines.iter().any(|line| line.has_type3);
        let reach = stroke_reach(n, text);
        let shows = if n.opacity < OPAQUE || n.blend != BlendMode::Normal {
            Some(reach)
        } else {
            items.iter().filter(|i| is_see_through(i)).map(half_width).reduce(f64::max)
        };
        let corners = text.char_paint_reach().max(n.appearance.outset());
        let ink = if painted { Boxes::of(ink.collect()) } else { None };
        Some((object, TypeArt { node: n, text, ink, unknown, reach, corners, shows, drawn: OnceCell::new() }))
    }
}

/// Does the type object `n`, whose type is `t`, have a fill or a stroke? Paint at an opacity of 0 counts: it
/// replaces what is below it in its text object. Invisible type (text rendering mode 3) has neither.
fn has_paint(n: &Node, t: &TextObject) -> bool {
    n.appearance.items.iter().any(|i| !i.paint().is_none()) || t.runs.iter().any(|r| !r.style.fill.is_none() || r.style.has_stroke())
}

/// Does `item` show what is below it?
fn is_see_through(item: &AppearanceItem) -> bool {
    item.opacity() < OPAQUE || item.blend() != BlendMode::Normal
}

/// How many of `elements` in a row go in one knockout group, from the first on: each that shows an earlier
/// one of its text object goes in one with that and all between them. 1: it stays as it is. An element is
/// compared with the [`MAX_LINES_BETWEEN`] before it, up to one that is not of its text object.
fn group_sizes(elements: &[Option<Element<'_>>]) -> Vec<usize> {
    let looks = Looks::of(elements);
    let mut starts: Vec<usize> = Vec::with_capacity(elements.len());
    for (at, element) in elements.iter().enumerate() {
        starts.push(at);
        let Some((object, art)) = element else { continue };
        let art: Vec<&TypeArt<'_>> = art.iter().filter(|a| a.shows.is_some()).collect();
        let mut lowest = at;
        for (i, below) in elements.iter().enumerate().take(at).rev().take(MAX_LINES_BETWEEN) {
            let Some((_, below)) = below.as_ref().filter(|(other, _)| other == object) else { break };
            if art.iter().any(|a| below.iter().any(|b| a.shows_through_to(b, &looks))) {
                lowest = i;
            }
        }
        while starts.last().is_some_and(|start| *start > lowest) {
            starts.pop();
        }
    }
    let ends = starts.iter().skip(1).copied().chain(std::iter::once(elements.len()));
    starts.iter().zip(ends).map(|(start, end)| end - start).collect()
}

/// May type `n` show what is below it?
fn may_show(n: &Arc<Node>) -> bool {
    n.opacity < OPAQUE || n.blend != BlendMode::Normal || n.knockout == Knockout::On || n.appearance.items.iter().any(is_see_through)
}

/// The lines among `nodes`, not joined yet, that go in a knockout group with others of their text object
/// ([`knock_out_text_objects`]). Joined with a line of another text object they could not.
pub(super) fn lines_that_knock_out(nodes: &[Arc<Node>], lines: &HashMap<NodeId, LineFacts>, strokes: &FilledStrokes) -> HashSet<NodeId> {
    if !nodes.iter().any(may_show) {
        return HashSet::new();
    }
    let told = Told { lines, joined: &HashMap::new(), strokes };
    let elements: Vec<Option<Element<'_>>> = nodes.iter().map(|n| told.element(n)).collect();
    let mut rest = nodes.iter();
    let mut found = HashSet::new();
    for size in group_sizes(&elements) {
        let members = rest.by_ref().take(size).map(|n| n.id);
        if size > 1 {
            found.extend(members);
        } else {
            members.for_each(drop);
        }
    }
    found
}

/// The type among `nodes` of one text object with text knockout on that shows other type of it below goes
/// in one knockout group with that, in the order drawn. The art of a knockout group of such type goes in
/// it too. `lines`: what the lines tell. `joined`: the lines of each object that lines joined in.
/// `strokes`: the objects with a fill and a stroke of their own. Their clips to the page (`clips`) go to the
/// group. `ids`: the id of a new group. Without room for one the type stays apart.
pub(super) fn knock_out_text_objects(
    nodes: &mut Vec<Arc<Node>>,
    lines: &HashMap<NodeId, LineFacts>,
    joined: &HashMap<NodeId, Vec<NodeId>>,
    strokes: &mut FilledStrokes,
    clips: &mut PageClips,
    ids: &mut dyn FnMut() -> Option<NodeId>,
) {
    if !nodes.iter().any(may_show) {
        return;
    }
    let sizes = {
        let told = Told { lines, joined, strokes };
        let elements: Vec<Option<Element<'_>>> = nodes.iter().map(|n| told.element(n)).collect();
        group_sizes(&elements)
    };
    let mut rest = std::mem::take(nodes).into_iter();
    for size in sizes {
        let members: Vec<Arc<Node>> = rest.by_ref().take(size).collect();
        let has_faint_fill = |n: &Arc<Node>| n.children().is_some_and(|c| c.iter().any(|c| strokes.has_faint_fill(c)));
        if size < 2 && !members.iter().any(has_faint_fill) {
            nodes.extend(members);
            continue;
        }
        // The type joins a group made before, if one is among it.
        let made = members.iter().find(|n| n.children().is_some()).map(|n| n.id);
        let Some(id) = made.or_else(&mut *ids) else {
            nodes.extend(members);
            continue;
        };
        let mut art = vec![];
        for member in members {
            if member.id != id {
                clips.join(member.id, id);
            }
            match member.children() {
                Some(children) => children.iter().for_each(|c| strokes.push_elements(c.clone(), ids, &mut art)),
                None => strokes.push_elements(member, ids, &mut art),
            }
        }
        let mut group = Node::group(id, art);
        group.knockout = Knockout::On;
        nodes.push(Arc::new(group));
    }
}

#[cfg(test)]
mod tests {
    use super::{Boxes, Looks, TypeArt, group_sizes};
    use kurbo::{Point, Rect};
    use std::cell::{Cell, OnceCell};
    use vectorcraft_doc::{CharStyle, Node, NodeId, NodeKind, OrientedBox, TextObject};

    /// Boxes 10 wide and 12 apart from `x` on.
    fn row(x: f64, count: usize) -> Boxes {
        let at = |i: usize| x + 12.0 * i as f64;
        Boxes::of((0..count).map(|i| OrientedBox::aligned(Rect::new(at(i), 0.0, at(i) + 10.0, 10.0))).collect()).unwrap()
    }

    /// Glyphs in the gaps of others are apart, though the boxes round them all overlap, up to the reach of
    /// their strokes. Once the looks are spent they count as overlapping, unless the boxes round all of them
    /// are apart.
    #[test]
    fn glyphs_between_others_are_apart_while_looks_are_left() {
        let at = |i: usize| 10.5 + 12.0 * i as f64;
        let narrow = Boxes::of((0..3).map(|i| OrientedBox::aligned(Rect::new(at(i), 0.0, at(i) + 1.0, 10.0))).collect()).unwrap();
        let meets = |reach: f64, looks: usize| row(0.0, 4).meet(reach, &narrow, 0.0, &Looks(Cell::new(looks)));
        assert_eq!([(0.0, 100), (1.0, 100), (0.0, 8), (0.0, 3)].map(|(reach, looks)| meets(reach, looks)), [false, true, true, true]);
        assert!(!row(0.0, 4).meet(0.0, &row(48.0, 4), 0.0, &Looks(Cell::new(0))));
    }

    /// See-through type is compared with the 64 type objects of its text object before it. One further down
    /// that it is over stays out of a group with it.
    #[test]
    fn type_is_compared_with_the_64_objects_before_it() {
        let text = TextObject::point(Point::ZERO, "A", CharStyle::default());
        let node = Node::new(NodeId(1), NodeKind::Text(Box::new(text.clone())));
        let element = |x: f64, shows: Option<f64>| {
            let ink = Some(row(x, 1));
            Some((0, vec![TypeArt { node: &node, text: &text, ink, unknown: false, reach: 0.0, corners: 0.0, shows, drawn: OnceCell::new() }]))
        };
        let sizes = |between: usize| {
            let clear = (1..=between).map(|i| element(20.0 * i as f64, None));
            let elements: Vec<_> = std::iter::once(element(0.0, None)).chain(clear).chain([element(5.0, Some(0.0))]).collect();
            group_sizes(&elements)
        };
        assert_eq!([sizes(63), sizes(64)], [vec![65], vec![1; 66]]);
    }
}
