use super::actual_text::Waiting;
use super::cid::{CidText, FontInfo, Undecided};
use super::entry::max_kept_length;
use super::layer_clips::SharedClip;
use super::reshaped::CarriedType;
use super::stretched::same_ctm;
use super::{
    Affine, Arc, BezPath, BlendMode, CellBlends, Colors, Dash, Families, FillRule, FontNames, FunctionBudget, HashMap, HashSet, ImageBlob, LineCap,
    LineFacts, LineJoin, LumaData, MaskSpec, Node, NodeId, Paint, PathData, PathEl, PatternDef, Rect, Scan, StrokeLayer, StrokeProps, TextAs,
    TextLine, TextShow, TypeStroke,
};
use crate::import_fonts::{FileFontGlyphs, FileProgram};
use crate::import_forms::FormSearch;
use crate::import_reach::GlyphInk;
use crate::import_scan::{ImageScope, hash128};
use kurbo::{Line, Point, Vec2};
use vectorcraft_doc::miter_limit_in_range;
use vectorcraft_doc::source::Room;
use vectorcraft_doc::stroke_geometry::stretched::{HAIRLINE, stretch};

/// Decoded RGBA pixels, width, height and hayro's scale factors.
pub(super) type Decoded = (Vec<u8>, u32, u32, (f32, f32));

pub(super) enum FrameKind {
    Root,
    /// A clip group whose clip path node is stored here, with the innermost optional content group open
    /// where the clip starts.
    Clip(Box<Node>, Option<usize>),
    /// A clip that was redundant (covers the page); children go straight to the parent.
    Skip,
    /// A clip of a `.ai` page that covers the artboard. Art past the artboard opens there, so the
    /// clip is kept round the art it cuts ([`Builder::pop_covering`]).
    Covering(Box<(BezPath, FillRule)>),
    /// A clip to the path of the clip right around it, which cuts nothing more. An unpainted path
    /// when nothing is drawn in it ([`crate::unpainted`]).
    Repeated(Box<(BezPath, FillRule)>),
    Group {
        opacity: f32,
        blend: BlendMode,
        mask: Option<Arc<MaskSpec>>,
        isolate: bool,
        knockout: bool,
    },
}

pub(super) struct Frame {
    pub(super) kind: FrameKind,
    pub(super) children: Vec<Arc<Node>>,
    /// The first optional content group entered inside (where the frame's art goes).
    pub(super) group: Option<usize>,
    /// The group each child was drawn in, where the frame's art goes when the frame dissolves
    /// into its parent (a layer's form drawing its sublayers' forms).
    pub(super) child_groups: Vec<Option<usize>>,
    /// Where the first `measured` of `children` paint ([`Builder::art_below`]).
    pub(super) painted: Painted,
    pub(super) measured: usize,
    /// When its art is left out, as there is no room for the clip round it ([`Builder::clip_frame`]): what
    /// [`Builder::free_or_apart`] was as it began.
    pub(super) no_room: Option<usize>,
    /// The opacity and the soft mask of the transparency group are part of its shape
    /// ([`Builder::alpha_is_shape`]).
    pub(super) alpha_is_shape: bool,
    /// The first art in it, which was this many of `children`, was that of one transparency group that added
    /// nothing and left its art here.
    pub(super) from_group: Option<usize>,
}

impl Frame {
    /// An empty frame whose art is kept.
    pub(super) fn new(kind: FrameKind) -> Self {
        Self {
            kind,
            children: vec![],
            group: None,
            child_groups: vec![],
            painted: Painted::default(),
            measured: 0,
            no_room: None,
            alpha_is_shape: false,
            from_group: None,
        }
    }

    /// Is all the art in it that of one transparency group that added nothing ([`Self::from_group`])?
    pub(super) fn is_one_group(&self) -> bool {
        !self.children.is_empty() && self.from_group == Some(self.children.len())
    }
}

/// Boxes that hold all of some art.
#[derive(Clone, Default)]
pub(super) struct Painted(Vec<Rect>);

impl Painted {
    /// How many boxes there are at most. The last one then takes in the art after it.
    const MAX: usize = 64;

    pub(super) fn add(&mut self, r: Rect) {
        match self.0.get_mut(Self::MAX - 1) {
            Some(last) => *last = last.union(r),
            None => self.0.push(r),
        }
    }

    pub(super) fn extend(&mut self, other: &Self) {
        other.0.iter().for_each(|r| self.add(*r));
    }

    /// May some of the art be in `r`?
    pub(super) fn meets(&self, r: Rect) -> bool {
        self.0.iter().any(|a| a.x0 < r.x1 && r.x0 < a.x1 && a.y0 < r.y1 && r.y0 < a.y1)
    }
}

/// What a copy of a soft mask holds: its objects, with those of the masks in its art, and their points.
#[derive(Clone, Copy)]
pub(super) struct MaskCopy {
    pub(super) objects: usize,
    pub(super) points: usize,
    /// The points that a copy has of its own from the start: mesh points, type with the stops of its
    /// gradients, stops that color an image, one for each subpath and one for each 256 anchors of a path.
    /// The anchors, and the stops of the fills and strokes of an object, are shared until a copy changes.
    pub(super) unshared: usize,
    /// How deep its objects nest, 1 for art that is one object. The art of a mask is one deeper than the
    /// object it masks.
    pub(super) depth: usize,
}

/// The text object that an object drawn through a soft mask is of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum OfText {
    /// It is no line of type.
    No,
    /// A line of type that is of several text objects, or whose text objects are not known.
    Untold,
    /// A line of type of the text object with this number, with text knockout on.
    Object(usize),
    /// A line of type with text knockout off, whose glyphs are an element each.
    Apart(crate::import_text::ApartLine),
}

impl OfText {
    /// May the two be one element, in which nothing shows through? The type of one text object is, with text
    /// knockout on (ISO 32000-1, 9.3.8), and so are the fill and the stroke of a glyph by one operator
    /// (11.7.4.4).
    pub(super) fn may_be_with(self, other: Self) -> bool {
        match (self, other) {
            (Self::Object(a), Self::Object(b)) => a == b,
            (Self::Apart(a), Self::Apart(b)) => a.parted && b.parted && a.first <= b.last && b.first <= a.last,
            // The other line may have the fills of the strokes among glyphs with text knockout on.
            (Self::Apart(line), Self::Untold) | (Self::Untold, Self::Apart(line)) => line.parted,
            (Self::Apart(_), _) | (_, Self::Apart(_)) => false,
            _ => self != Self::No && other != Self::No,
        }
    }
}

/// The objects drawn one after another through a soft mask of the graphics state that get one mask
/// together ([`Builder::push_masked`]).
#[derive(Default)]
pub(super) struct MaskedRun {
    pub(super) art: Vec<Arc<Node>>,
    /// Boxes that hold all the first `measured` of `art` paint, each with the text object it is of.
    boxes: Vec<(Rect, OfText)>,
    measured: usize,
}

impl MaskedRun {
    /// How many boxes there are at most. The last one then takes in the art after it.
    pub(super) const MAX_BOXES: usize = 1024;

    /// The objects not measured yet.
    pub(super) fn unmeasured(&self) -> &[Arc<Node>] {
        self.art.get(self.measured..).unwrap_or_default()
    }

    /// Takes the boxes of all the objects not measured yet.
    pub(super) fn measure(&mut self, boxes: Vec<(Rect, OfText)>) {
        self.measured = self.art.len();
        for (r, text) in boxes {
            match self.boxes.get_mut(Self::MAX_BOXES - 1) {
                Some((last, of)) => {
                    *last = last.union(r);
                    if *of != text {
                        *of = OfText::No;
                    }
                }
                None => self.boxes.push((r, text)),
            }
        }
    }

    /// May an object that is of `text` and paints in `r` paint over a measured one that is not of its text
    /// object? Not where they only touch, within a hundredth of a point.
    pub(super) fn meets(&self, r: Rect, text: OfText) -> bool {
        let over = |a: &Rect| a.x0 + 0.01 < r.x1 && r.x0 + 0.01 < a.x1 && a.y0 + 0.01 < r.y1 && r.y0 + 0.01 < a.y1;
        self.boxes.iter().any(|(a, of)| over(a) && !of.may_be_with(text))
    }
}

/// A convex polygon in opaque colors, as its corners: nothing below shows through it.
pub(super) struct Cover(Vec<Point>);

impl Cover {
    /// How many anchors a path that is looked at has at most: enough for a circle drawn as lines.
    pub(super) const MAX_ANCHORS: usize = 64;

    /// The convex polygon that `path` is. `None`: it is not one, or has too many anchors to be read.
    pub(super) fn new(path: &PathData) -> Option<Self> {
        let [outline] = path.subpaths.as_slice() else { return None };
        if outline.anchors.is_empty() || outline.anchors.len() > Self::MAX_ANCHORS {
            return None;
        }
        let mut corners: Vec<Point> = outline.anchors.iter().map(|a| a.p).collect();
        let middle = (corners.iter().fold(Vec2::ZERO, |sum, p| sum + p.to_vec2()) / corners.len() as f64).to_point();
        // Every convex polygon holds the middle of its corners.
        if !craft_geom::hit::polygon_covers_rect(&path.to_bezpath(), Rect::from_points(middle, middle), 0.0) {
            return None;
        }
        if sides(&corners).map(|(a, b)| (b - a).cross(middle - a)).sum::<f64>() < 0.0 {
            corners.reverse();
        }
        Some(Self(corners))
    }

    /// How many corners a test ([`Self::hides`]) reads.
    pub(super) fn corners(&self) -> usize {
        self.0.len()
    }

    /// Does the polygon cover all of `r`, but for a hundredth of a point?
    pub(super) fn hides(&self, r: Rect) -> bool {
        let r = r.inflate(-0.01, -0.01);
        let all = [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)];
        sides(&self.0).all(|(a, b)| all.iter().all(|p| (b - a).cross(*p - a) >= 0.0))
    }
}

/// The sides of the polygon of `corners`, each from a corner to the next.
fn sides(corners: &[Point]) -> impl Iterator<Item = (Point, Point)> {
    corners.iter().copied().zip(corners.iter().copied().cycle().skip(1))
}

/// The transparency groups open now, as far as knockout goes.
#[derive(Clone, Default)]
pub(super) struct OpenGroups {
    /// For each group, outermost first: whether it is a knockout group, and whether it is in one.
    groups: Vec<(bool, bool)>,
    /// The interpreter asked about a group in a knockout group ([`Self::ask`]) and has not begun it.
    asked: bool,
    /// The groups drawn without a layer that have a frame of their own: how many clips were open round
    /// each.
    pub(super) layerless: Vec<usize>,
    /// How many groups are open up to the outermost one that composites its art together
    /// ([`Self::set_whole`]). `None`: none of them does.
    whole: Option<usize>,
}

impl OpenGroups {
    /// The groups for a reading of its own whose art goes in the innermost group: one that is no
    /// knockout group, in a knockout group if these are.
    pub(super) fn inside(&self) -> Self {
        Self { groups: vec![(false, self.in_knockout())], ..Self::default() }
    }

    pub(super) fn push(&mut self) {
        self.asked = false;
        let inside = self.in_knockout();
        self.groups.push((false, inside));
    }

    pub(super) fn pop(&mut self) {
        self.groups.pop();
        self.whole = self.whole.filter(|open| *open <= self.groups.len());
    }

    /// The innermost group composites its art together, so it stays one object, on one layer.
    pub(super) fn set_whole(&mut self) {
        self.whole = self.whole.or(Some(self.groups.len()));
    }

    /// Is one of the groups a knockout group or one that [`Self::set_whole`] was told of?
    pub(super) fn is_whole(&self) -> bool {
        self.whole.is_some()
    }

    /// The innermost group is a knockout group.
    pub(super) fn set_knockout(&mut self) {
        if let Some((knockout, _)) = self.groups.last_mut() {
            *knockout = true;
            self.set_whole();
        }
    }

    /// Is the innermost group a knockout group, so that what is drawn now is an element of it?
    pub(super) fn draws_elements(&self) -> bool {
        self.groups.last().is_some_and(|(knockout, _)| *knockout)
    }

    /// Is the innermost group a knockout group in another one?
    pub(super) fn draws_elements_inside(&self) -> bool {
        self.groups.last().is_some_and(|(knockout, inside)| *knockout && *inside)
    }

    /// Is one of the groups a knockout group?
    pub(super) fn in_knockout(&self) -> bool {
        self.groups.last().is_some_and(|(knockout, inside)| *knockout || *inside)
    }

    /// Are these the groups of a reading whose art goes in a knockout group outside it ([`Self::inside`])?
    pub(super) fn read_in_knockout(&self) -> bool {
        self.groups.first().is_some_and(|(_, inside)| *inside)
    }

    /// The interpreter is about to draw a transparency group (`Device::knockout_erase_wanted`).
    pub(super) fn ask(&mut self) {
        self.asked = self.draws_elements();
    }

    /// Is the clip that begins now the box of the group asked about ([`Self::ask`])? The interpreter
    /// then draws it straight onto its parent: it tells a group with a layer before its box.
    pub(super) fn begins_layerless(&mut self) -> bool {
        std::mem::take(&mut self.asked)
    }
}

/// A clip group, or a group of [`Builder::plain_groups`], whose art is on layers that don't all show
/// alike ([`Builder::note_mixed`]).
pub(super) struct MixedClip {
    /// The group each object in it was drawn in.
    pub(super) drawn: Vec<Option<usize>>,
    /// How many such clip groups are nested in it.
    pub(super) depth: usize,
    /// Every way its art shows, also inside the groups nested in it, each once.
    pub(super) ways: Vec<Shows>,
}

/// A clip group that stayed whole because a group open round it may composite its art together
/// ([`OpenGroups::is_whole`]), with art of another optional content group in it than the one it starts in.
pub(super) struct WholeClip {
    /// The group each object in it was drawn in.
    pub(super) drawn: Vec<Option<usize>>,
    /// The innermost group open where the clip starts.
    pub(super) opened: Option<usize>,
    /// How many such clip groups are nested in it.
    pub(super) depth: usize,
}

/// Where the art of a layer shows, the most first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Shows {
    /// On screen and in prints.
    Printed,
    /// On screen: the layer doesn't print.
    OnScreen,
    /// The layer is hidden.
    Nowhere,
}

/// A dissolving frame's `children`, each with the group it was drawn in (`groups`, else the
/// `group` of [`Builder::shown_group`]).
pub(super) fn grouped(
    children: Vec<Arc<Node>>,
    groups: Vec<Option<usize>>,
    group: Option<usize>,
) -> impl Iterator<Item = (Arc<Node>, Option<usize>)> {
    children.into_iter().zip(groups.into_iter().map(move |g| g.or(group)).chain(std::iter::repeat(group)))
}

/// Glyphs drawn consecutively with the same paint, merged into one path.
pub(super) struct GlyphRun {
    pub(super) path: BezPath,
    pub(super) paint: Paint,
    pub(super) opacity: f32,
    pub(super) stroke: Option<StrokeProps>,
    /// The matrix the glyphs are drawn under, which applies to their stroke's line.
    pub(super) ctm: Affine,
    pub(super) overprint: bool,
    pub(super) text: GlyphText,
}

/// The text-showing operator (`Tj`, `TJ`, `'` or `"`) that shows a glyph kept as an outline
/// ([`Builder::glyph_text`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct GlyphText {
    /// The operator's number, told from those of all other operators.
    pub(super) operator: usize,
    /// The number of its text object, whose glyphs are one element of the page. `None`: text
    /// knockout is off.
    pub(super) object: Option<usize>,
    /// Each outlined glyph is its own element, with its fill and stroke together. Text knockout is
    /// off and its fill or stroke is see-through, blended, or under any soft mask.
    pub(super) apart: bool,
    /// Its fill or stroke composites with what is below it through opacity, blend mode, or a
    /// partially transparent soft mask, regardless of text knockout. A constant zero mask draws nothing.
    pub(super) see_through: bool,
    /// Only the opacity of its stroke is see-through: it has no fill or an opaque one, and no blend
    /// mode or partially transparent soft mask.
    pub(super) stroke_alone: bool,
    /// It both fills and strokes its glyphs.
    pub(super) fill_stroke: bool,
    /// The glyph is of a span with replacement text.
    pub(super) spanned: bool,
    /// The glyph is of a span with replacement text, which drew another one of the same text object at its
    /// place before: this one replaces that one (ISO 32000-1, 9.3.8).
    pub(super) replaces: bool,
}

impl GlyphText {
    /// Do glyphs of these operators composite where they overlap? At least one must be
    /// see-through, and glyphs in the same text object with text knockout on form one element
    /// (ISO 32000-1, 9.3.8).
    pub(super) fn composites_with(self, other: Self) -> bool {
        (self.see_through || other.see_through) && (self.object.is_none() || self.object != other.object)
    }

    /// Is a stroke of this operator over a `fill` of the same outline one element with it? It is when
    /// one operator does both (ISO 32000-1, 11.7.4.4) and where their text object is one element.
    fn strokes(self, fill: Self) -> bool {
        self.operator == fill.operator || (self.object.is_some() && self.object == fill.object)
    }
}

/// The text-showing operators that the interpreter is in ([`Builder::glyph_text`]).
#[derive(Default)]
pub(super) struct ShownText {
    /// The open operators, each with its number and that of its text object. One is within another
    /// where a glyph's own content, or the cell of the pattern that paints it, shows text.
    pub(super) open: Vec<(TextShow, usize, usize)>,
    /// How many operators began on the page.
    pub(super) operators: usize,
    /// How many text objects began or ended on the page.
    pub(super) objects: usize,
    /// The number of the text object that text drawn now is of.
    pub(super) object: usize,
}

impl ShownText {
    /// A text object begins or ends: text after that is of another one.
    pub(super) fn next_object(&mut self) {
        self.objects += 1;
        self.object = self.objects;
    }

    /// A text-showing operator begins.
    pub(super) fn begin(&mut self, show: TextShow) {
        self.operators += 1;
        self.open.push((show, self.operators, self.object));
    }
}

impl GlyphRun {
    /// Is `g` drawn alike, down to its stroke, so that one path can hold both?
    pub(super) fn draws_as(&self, g: &Self) -> bool {
        self.paint == g.paint
            && self.opacity == g.opacity
            && self.overprint == g.overprint
            && same_stroke(self.stroke.as_ref(), g.stroke.as_ref())
            && same_ctm(self.ctm, g.ctm, g.stroke.is_some())
    }

    /// A box round all it paints: a stroke's sharpest join and square cap included, as wide as its
    /// matrix makes the line in any direction.
    pub(super) fn reach(&self) -> Rect {
        let stroke = self.stroke.as_ref().map_or(0.0, |p| {
            let join = if p.line_join == kurbo::Join::Miter { miter_limit_in_range(p.miter_limit as f64) } else { 1.0 };
            let most = stretch(self.ctm).unwrap_or_else(|| mean_scale(self.ctm));
            line_width(p, most) / 2.0 * join.max(std::f64::consts::SQRT_2)
        });
        kurbo::Shape::bounding_box(&self.path).inflate(stroke, stroke)
    }

    /// The box of what the glyphs and the stroke over them paint. The stroke is measured with its joins,
    /// caps and miter limit, as the document measures a path's ([`StrokeLayer::bounds_on`]), at the one
    /// weight type has ([`type_stroke`]). Where the file's pen isn't a circle in the document, the box
    /// holds what the file's stroke paints too ([`Self::ink`]). A dashed stroke counts as a solid one.
    pub(super) fn painted_box(&self) -> Rect {
        let glyphs = kurbo::Shape::bounding_box(&self.path);
        let Some(p) = &self.stroke else { return glyphs };
        let scale = mean_scale(self.ctm);
        let painted = glyphs.union(stroke_layer(Paint::None, 1.0, p, (scale, scale), true).bounds_on(&self.path, glyphs));
        if keeps_circles(self.ctm) { painted } else { painted.union(self.ink().bounds()) }
    }

    /// The most elements of the outline of a glyph whose stroke is outlined ([`Self::ink`]).
    const MAX_INK_ELEMENTS: usize = 256;

    /// What the glyphs, or the stroke over them, paint; a dashed stroke counts as a solid one, or as
    /// anything within its reach where the caps of the dashes may stick out of that.
    pub(super) fn ink(&self) -> GlyphInk {
        let within = |p: &StrokeProps| {
            p.dash_array.is_empty() || p.line_cap == kurbo::Cap::Butt || (p.line_cap == kurbo::Cap::Round && p.line_join == kurbo::Join::Round)
        };
        let outlined = self.stroke.as_ref().is_none_or(within) && self.path.elements().len() <= Self::MAX_INK_ELEMENTS;
        let outline = outlined.then(|| match &self.stroke {
            None => Some(self.path.clone()),
            Some(p) => {
                let solid = StrokeProps { dash_array: Default::default(), ..p.clone() };
                stroke_outline(&(self.ctm.inverse() * &self.path), self.ctm, &solid, true)
            }
        });
        GlyphInk::new(self.reach(), outline.flatten())
    }
}

/// Which ways the contours of glyphs wind round the area that the glyphs fill. In a counter they wind round
/// nothing, so it does not count.
#[derive(Clone, Copy, Default)]
struct Turns {
    forward: bool,
    back: bool,
}

impl Turns {
    /// The most lines that [`Self::of`] looks at for each element of an outline, counted each time it looks at
    /// them, so that the work for a file grows with the length of its outlines only. A letter drawn with few long
    /// curves needs the most: an O of 12 elements about 3,500, an at or a copyright sign about 5,500.
    const MAX_WORK: usize = 1 << 13;

    /// The longest outline that [`Self::of`] looks at, in path elements.
    const MAX_LENGTH: usize = 1 << 10;

    /// Those of the glyph with this outline, told on both sides of each part of its lines between the points
    /// where others cross them. The lines are within 0.0005 of the glyph's size of its curves. Both ways for an
    /// outline with too many lines to look at.
    fn of(path: &BezPath) -> Self {
        let both = Self { forward: true, back: true };
        let bounds = path.control_box();
        let size = bounds.width().max(bounds.height());
        if size == 0.0 {
            return Self::default();
        }
        if !size.is_finite() {
            return both;
        }
        let length = path.elements().len();
        if length > Self::MAX_LENGTH {
            return both;
        }
        let lines = closed_lines(path, size * 5e-4);
        let (mut turns, mut work) = (Self::default(), length * Self::MAX_WORK);
        // Each line is looked at with all of them twice or more.
        if 2 * lines.len().saturating_mul(lines.len()) > work {
            return both;
        }
        for (i, line) in lines.iter().enumerate() {
            let mut cuts = vec![0.0, 1.0];
            cuts.extend(lines.iter().filter_map(|other| crossed_at(line, other)));
            cuts.sort_by(f64::total_cmp);
            let Some(left) = work.checked_sub(cuts.len().saturating_mul(lines.len())) else { return both };
            work = left;
            for part in cuts.windows(2) {
                for winding in windings_beside(&lines, i, (part[0] + part[1]) / 2.0) {
                    turns = turns.and(Self { forward: winding > 0, back: winding < 0 });
                }
            }
            if !turns.one_way() {
                break;
            }
        }
        turns
    }

    /// These and `other`.
    fn and(self, other: Self) -> Self {
        Self { forward: self.forward || other.forward, back: self.back || other.back }
    }

    fn one_way(self) -> bool {
        !(self.forward && self.back)
    }
}

/// The contours of `path` as lines within `tolerance` of its curves, each contour closed as a fill closes it.
fn closed_lines(path: &BezPath, tolerance: f64) -> Vec<Line> {
    let mut lines: Vec<Line> = vec![];
    let (mut start, mut at) = (Point::ZERO, Point::ZERO);
    // A line too short to have a direction, as rounding leaves at the end of a circle, joins the one before it.
    let shortest = tolerance * 1e-6;
    let mut add = |from: Point, to: Point| match lines.last_mut() {
        Some(last) if last.p1 == from && from.distance(to) <= shortest => last.p1 = to,
        _ if from != to => lines.push(Line::new(from, to)),
        _ => {}
    };
    kurbo::flatten(path.iter(), tolerance, |el| match el {
        PathEl::MoveTo(p) => {
            add(at, start);
            (start, at) = (p, p);
        }
        PathEl::ClosePath => {
            add(at, start);
            at = start;
        }
        PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => {
            add(at, p);
            at = p;
        }
    });
    add(at, start);
    lines
}

/// How far along `line`, from 0 to 1, `other` crosses it between its ends.
fn crossed_at(line: &Line, other: &Line) -> Option<f64> {
    let (d, e, between) = (line.p1 - line.p0, other.p1 - other.p0, other.p0 - line.p0);
    let det = d.cross(e);
    if det == 0.0 {
        return None;
    }
    let (along, across) = (between.cross(e) / det, between.cross(d) / det);
    ((1e-9..=1.0 - 1e-9).contains(&along) && (0.0..=1.0).contains(&across)).then_some(along)
}

/// How often the closed contours made of `lines` wind round the points just beside the line at `index`, on each
/// side of it, at `along` of its length from 0 to 1.
fn windings_beside(lines: &[Line], index: usize, along: f64) -> [i32; 2] {
    let line = &lines[index];
    let d = line.p1 - line.p0;
    // The ray that counts the lines goes across the line: to the right, or down for a line that is wider
    // than high. With x and y exchanged, the contours wind the other way.
    let wide = d.x.abs() > d.y.abs();
    let turned = |p: Point| if wide { Point::new(p.y, p.x) } else { p };
    let up = |from: Point, to: Point| if (to.y > from.y) != wide { 1 } else { -1 };
    let p = turned(line.p0.lerp(line.p1, along));
    let mut past = 0;
    for (_, other) in lines.iter().enumerate().filter(|(i, _)| *i != index) {
        let (a, b) = (turned(other.p0), turned(other.p1));
        if (a.y <= p.y) != (b.y <= p.y) && a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) > p.x {
            past += up(a, b);
        }
    }
    [past, past + up(turned(line.p0), turned(line.p1))]
}

/// Glyphs kept as outlines that are one element of the page: in text knockout a later one replaces an
/// earlier one where they overlap.
pub(super) struct TextElement {
    /// Tells it from the others: they are in the order of their numbers.
    id: usize,
    /// The glyphs, those next to each other that are drawn alike in one path.
    pub(super) runs: Vec<GlyphRun>,
    /// The first path element of the last text object in the last path, where that path holds glyphs of
    /// other text objects before it: nothing shows below any of them, so they are one path until a glyph
    /// of that text object needs another ([`KeptGlyphs::part`]).
    mixed: Option<usize>,
    /// Its paths may have glyphs of several text objects.
    multiple_objects: bool,
    /// Which ways the glyphs filled in the last path turn.
    turns: Turns,
    /// They are of a line of type: under a soft mask each path is masked on its own.
    pub(super) line: bool,
    /// What filled the outline of this one's first glyph before it.
    below: Option<Fill>,
}

impl TextElement {
    /// The text object that all its glyphs are of, if they are of one with text knockout on.
    pub(super) fn object(&self) -> Option<usize> {
        let object = self.runs.first()?.text.object?;
        (!self.multiple_objects && self.runs.iter().all(|r| r.text.object == Some(object))).then_some(object)
    }
}

/// A glyph filled, kept as an outline.
#[derive(Clone, Copy)]
struct Fill {
    /// The [`TextElement::id`] of its element. One merged into another ([`KeptGlyphs::merge_from`])
    /// stands for it.
    element: usize,
    text: GlyphText,
}

/// The glyphs kept as outlines that are still to be written, so that the strokes of a
/// text-showing operator, which the reader draws after all its fills, still find them.
#[derive(Default)]
pub(super) struct KeptGlyphs {
    pub(super) elements: Vec<TextElement>,
    /// The warning for the last line of type kept as outlines.
    pub(super) outline_note: Option<&'static str>,
    /// The number the next element started has: at least two more than the last one's, so that a part of
    /// that one has a number between the two.
    started: usize,
    /// The glyph that last filled each outline ([`outline_key`]).
    fills: HashMap<u128, Fill>,
    /// The index of the last element with a stroke, or that is a glyph of its own
    /// ([`GlyphText::apart`]).
    closed_at: usize,
    /// Type was drawn since the last glyph.
    closed: bool,
    /// How many paths the elements hold.
    paths: usize,
    /// How long the outlines of all the glyphs are, in path elements.
    length: usize,
    /// Which ways each outline that [`Self::turns_of`] looked at turns, by its [`shape_key`].
    looked_at: std::cell::RefCell<HashMap<(u128, Vec<bool>), Turns>>,
}

impl KeptGlyphs {
    /// Can `g` be kept too, in the last path or (`apart`) in one of its own? The paths are at most
    /// `objects`, what is left of the import's objects, as each comes in as one. The outlines, and
    /// so the glyphs, are at most [`max_kept_length`] long, but for a first glyph longer than that.
    pub(super) fn has_room(&self, g: &GlyphRun, apart: bool, objects: usize) -> bool {
        let parted = usize::from(self.elements.last().is_some_and(|e| e.mixed.is_some()));
        (!apart || self.paths.saturating_add(parted) < objects)
            && (self.length == 0 || self.length.saturating_add(g.path.elements().len()) <= max_kept_length())
    }

    /// Does [`Self::join`] put `g` in the last path?
    pub(super) fn shares_path(&self, g: &GlyphRun, composites: bool) -> bool {
        self.elements.last().is_some_and(|e| self.path_for(e, g, self.turns_of(g), composites))
    }

    /// Which ways `g` turns ([`Turns::of`]), kept for the same glyph there and in other places.
    fn turns_of(&self, g: &GlyphRun) -> Turns {
        *self.looked_at.borrow_mut().entry(shape_key(&g.path)).or_insert_with(|| Turns::of(&g.path))
    }

    /// [`Self::shares_path`] for the last element `e`, when `g` turns as `turns` says.
    fn path_for(&self, e: &TextElement, g: &GlyphRun, turns: Turns, composites: bool) -> bool {
        let fits = match (composites, g.stroke.is_some()) {
            (true, _) => e.turns.and(turns).one_way(),
            (false, false) => e.turns.one_way() && turns.one_way(),
            (false, true) => true,
        };
        fits && e.runs.last().is_some_and(|r| r.draws_as(g))
    }

    /// Glyph `g` starts an element, of a `line` of type or not.
    pub(super) fn start(&mut self, g: GlyphRun, line: bool) {
        let (id, turns) = (self.started, Turns::default());
        self.elements.push(TextElement { id, runs: vec![], mixed: None, multiple_objects: false, turns, line, below: None });
        self.started += 2;
        self.join(g, false);
    }

    /// The glyphs of the last text object in the last path of the element at `at` become an element of
    /// their own after it, where that path holds others too. Gives the index of the element they are in.
    fn part(&mut self, at: usize) -> usize {
        let Some(e) = self.elements.get_mut(at) else { return at };
        let (Some(from), Some(run)) = (e.mixed.take(), e.runs.last_mut()) else { return at };
        let path = BezPath::from_vec(run.path.elements().get(from..).unwrap_or_default().to_vec());
        run.path.truncate(from);
        let (paint, stroke) = (run.paint.clone(), run.stroke.clone());
        let own = GlyphRun { path, paint, opacity: run.opacity, stroke, ctm: run.ctm, overprint: run.overprint, text: run.text };
        let part = TextElement { id: e.id + 1, runs: vec![own], mixed: None, multiple_objects: false, turns: e.turns, line: e.line, below: None };
        self.started = self.started.max(part.id + 2);
        self.paths += 1;
        self.elements.insert(at + 1, part);
        at + 1
    }

    /// Glyph `g` goes into the last element. When what is below it shows (`composites`), it doesn't
    /// share a path with a glyph whose contours turn the opposite way (another font's): the path
    /// would have a hole where they overlap. An opaque one is turned round in the path they share.
    /// A filled glyph whose own outer contours turn both ways has a path to itself.
    pub(super) fn join(&mut self, g: GlyphRun, composites: bool) {
        let turns = self.turns_of(&g);
        let shares = self.elements.last().is_some_and(|e| self.path_for(e, &g, turns, composites));
        let mut at = self.elements.len().saturating_sub(1);
        if !shares {
            at = self.part(at);
        }
        let Some(e) = self.elements.last_mut() else { return };
        self.closed = false;
        self.length = self.length.saturating_add(g.path.elements().len());
        if g.stroke.is_none() {
            let below = self.fills.insert(outline_key(&g.path), Fill { element: e.id, text: g.text });
            if e.runs.is_empty() {
                e.below = below;
            }
        }
        if g.stroke.is_some() || g.text.apart {
            self.closed_at = at;
        }
        match e.runs.last_mut() {
            Some(r) if shares => {
                if r.text.object != g.text.object {
                    e.mixed = Some(r.path.elements().len());
                    e.multiple_objects = true;
                }
                r.text = GlyphText { spanned: r.text.spanned || g.text.spanned, replaces: r.text.replaces || g.text.replaces, ..g.text };
                let both = e.turns.and(turns);
                if g.stroke.is_some() || both.one_way() {
                    e.turns = both;
                    r.path.extend(g.path.iter());
                } else {
                    r.path.extend(g.path.reverse_subpaths().iter());
                }
            }
            _ => {
                self.paths += 1;
                e.turns = turns;
                e.runs.push(g);
            }
        }
    }

    /// Type is drawn after the glyphs kept so far: a glyph drawn like the last of them after it is
    /// an element of its own.
    pub(super) fn close(&mut self) {
        self.closed = true;
    }

    /// Is `g` drawn like the last glyph, with no type drawn between the two? When what is below it
    /// shows (`composites`), or it can't be in the path of that glyph ([`Self::shares_path`]), it is of the
    /// same text object too: a see-through glyph over glyphs of another text object shows them, also one
    /// after `g` in the element of `g`.
    pub(super) fn continues(&self, g: &GlyphRun, composites: bool) -> bool {
        let same = |r: &GlyphRun| r.text.object == g.text.object || (!composites && self.shares_path(g, false));
        !self.closed && self.last().is_some_and(|r| r.draws_as(g) && same(r))
    }

    fn last(&self) -> Option<&GlyphRun> {
        self.elements.last()?.runs.last()
    }

    /// Is `g` of the text object of the last glyph, whose text is one element?
    pub(super) fn same_object(&self, g: &GlyphRun) -> bool {
        g.text.object.is_some() && self.last().is_some_and(|r| r.text.object == g.text.object)
    }

    /// The element whose fill of the same outline glyph `g` strokes, as the operator that filled it
    /// or in the same text object ([`GlyphText::strokes`]). An operator draws no stroke between its
    /// fills, so it is none before the last element with a stroke, nor before a glyph that is an
    /// element of its own.
    pub(super) fn filled(&self, g: &GlyphRun) -> Option<usize> {
        let fill = self.fills.get(&outline_key(&g.path)).filter(|f| g.stroke.is_some() && g.text.strokes(f.text))?;
        // A glyph that went to an element of its text object ([`Self::part`]) is in the one numbered next.
        let after = self.elements.binary_search_by_key(&(fill.element + 1), |e| e.id).ok();
        let own = after.filter(|&at| self.elements[at].runs.first().is_some_and(|r| r.text.object == fill.text.object));
        let at = own.or_else(|| self.elements.partition_point(|e| e.id <= fill.element).checked_sub(1))?;
        (at >= self.closed_at).then_some(at)
    }

    /// The element of the glyph that `g` strokes, as the operator that filled it, where each of the
    /// operator's glyphs is an element of its own ([`GlyphText::apart`]).
    pub(super) fn filled_apart(&self, g: &GlyphRun) -> Option<usize> {
        if g.stroke.is_none() || !g.text.apart {
            return None;
        }
        let fill = self.fills.get(&outline_key(&g.path)).filter(|f| f.text.operator == g.text.operator)?;
        self.elements.binary_search_by_key(&fill.element, |e| e.id).ok()
    }

    /// Glyph `g`, a stroke, goes over the glyph that is the element at `at` ([`Self::filled_apart`]), in a
    /// path of its own. The operator's next stroke of the same outline goes over the glyph it filled there
    /// before that one.
    pub(super) fn stroke_apart(&mut self, at: usize, g: GlyphRun) {
        let Some(e) = self.elements.get_mut(at) else { return };
        match e.below.filter(|f| f.text.operator == g.text.operator) {
            Some(below) => self.fills.insert(outline_key(&g.path), below),
            None => self.fills.remove(&outline_key(&g.path)),
        };
        self.length = self.length.saturating_add(g.path.elements().len());
        self.closed_at = self.closed_at.max(at);
        self.paths += 1;
        e.runs.push(g);
    }

    /// The elements from the one at `at` on become one, less the glyphs of other text objects before
    /// the last one in it. An operator strokes its glyphs after it filled them all, so those filled after
    /// the glyph a stroke goes over are of its operator too.
    pub(super) fn merge_from(&mut self, at: usize) {
        let at = self.part(at);
        let mut later = self.elements.split_off(at.saturating_add(1).min(self.elements.len()));
        if let Some(e) = self.elements.last_mut() {
            for l in &mut later {
                e.runs.append(&mut l.runs);
                (e.turns, e.mixed) = (l.turns, l.mixed);
                e.multiple_objects |= l.multiple_objects;
            }
        }
    }
}

/// [`outline_key`] of `path` from its start on, without the rounding of its place on the page: a glyph has the
/// same one in most places. Beside it is the way that each contour turns, which the key of a very thin outline
/// does not tell.
fn shape_key(path: &BezPath) -> (u128, Vec<bool>) {
    let contours = path.elements().chunk_by(|_, next| !matches!(next, PathEl::MoveTo(_)));
    (key_from_start(path), contours.map(|contour| kurbo::Shape::area(&contour) > 0.0).collect())
}

/// [`outline_key`] of `path` from its start on, with its points rounded to a small part of its size.
fn key_from_start(path: &BezPath) -> u128 {
    let bounds = path.control_box();
    let unit = bounds.width().max(bounds.height()).log2().floor().exp2() / f64::from(1 << 24);
    let Some(PathEl::MoveTo(start)) = path.elements().first().copied().filter(|_| unit.is_normal()) else { return outline_key(path) };
    // Adding zero turns a negative zero into a positive one.
    let near = |p: Point| (((p - start) / unit).round() + Vec2::new(0.0, 0.0)).to_point();
    let elements = path.elements().iter().map(|e| match *e {
        PathEl::MoveTo(p) => PathEl::MoveTo(near(p)),
        PathEl::LineTo(p) => PathEl::LineTo(near(p)),
        PathEl::QuadTo(a, p) => PathEl::QuadTo(near(a), near(p)),
        PathEl::CurveTo(a, b, p) => PathEl::CurveTo(near(a), near(b), near(p)),
        PathEl::ClosePath => PathEl::ClosePath,
    });
    outline_key(&elements.collect())
}

/// Tells the outline `path` from others: glyphs of one font drawn at one place have the same.
fn outline_key(path: &BezPath) -> u128 {
    let point = |p: kurbo::Point| [p.x.to_bits(), p.y.to_bits()];
    let elements: Vec<(u8, [[u64; 2]; 3])> = path
        .elements()
        .iter()
        .map(|e| match *e {
            PathEl::MoveTo(p) => (0, [point(p), [0; 2], [0; 2]]),
            PathEl::LineTo(p) => (1, [point(p), [0; 2], [0; 2]]),
            PathEl::QuadTo(a, p) => (2, [point(a), point(p), [0; 2]]),
            PathEl::CurveTo(a, b, p) => (3, [point(a), point(b), point(p)]),
            PathEl::ClosePath => (4, [[0; 2]; 3]),
        })
        .collect();
    hash128(&elements)
}

/// Can the ink of one of `runs` lie over that of one before it? Each is compared to the box round
/// all those before it, so runs further apart than their boxes are told and work stays linear.
pub(super) fn may_overlap(runs: &[GlyphRun]) -> bool {
    let mut before: Option<Rect> = None;
    runs.iter().any(|r| {
        let b = r.reach();
        let over = before.is_some_and(|a| a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1);
        before = Some(before.map_or(b, |a| a.union(b)));
        over
    })
}

/// A stroke over a glyph filled before it (fill and stroke rendering), held with the stroke pass
/// it is part of ([`Builder::hold_stroke`]): the glyph's font, placement, opacity and text, the
/// stroke, whether it overprints, the glyph's outline as drawn (kept as for a line of type kept
/// as outlines; none for a glyph that shows nothing), which glyph it is if it is one of an ActualText
/// span, its operator ([`StrokeOver::operator`](crate::import_text::StrokeOver::operator)), whether no type of
/// that span shows it ([`TextLine::strokes_apart`]), and the first glyph filled so it may go over, as its
/// line's place among the parked lines and the open one and its index in the line's filled glyphs.
pub(super) struct HeldStroke {
    pub(super) font: u128,
    pub(super) at: super::Placement,
    pub(super) opacity: f32,
    pub(super) text: String,
    pub(super) stroke: TypeStroke,
    pub(super) overprint: bool,
    pub(super) glyph: Option<GlyphRun>,
    pub(super) actual: Option<crate::import_text::SpanGlyphId>,
    pub(super) operator: Option<usize>,
    pub(super) apart: bool,
    pub(super) first: (usize, usize),
}

impl HeldStroke {
    /// What it is matched to a glyph filled before it by.
    pub(super) fn over(&self) -> crate::import_text::StrokeOver<'_> {
        let (font, at, opacity, actual, operator) = (self.font, self.at, self.opacity, self.actual, self.operator);
        crate::import_text::StrokeOver { font, at, opacity, text: &self.text, actual, operator }
    }
}

/// A swatch made for a tiling pattern: the art its reading drew (as its paints), its name, and the
/// [`Builder::enlarged`] the art was drawn for when that shaped it.
pub(super) struct PatternReading {
    pub(super) paints: Vec<Paint>,
    pub(super) name: String,
    pub(super) size: Option<f64>,
    /// How often the pattern was read and drew this art.
    pub(super) times: u32,
    /// The blend mode that all of the art has ([`Builder::tiling`]), or Normal.
    pub(super) blend: BlendMode,
    /// Whether the objects painted with the swatch have that blend mode rather than its art.
    pub(super) lifted: bool,
}

impl PatternReading {
    /// Is its art as it would be drawn for a pattern shown `enlarged` times larger?
    pub(super) fn fits(&self, enlarged: f64) -> bool {
        self.size.is_none_or(|s| s == enlarged)
    }

    /// The blend mode of an object painted with the swatch.
    pub(super) fn object_blend(&self) -> BlendMode {
        if self.lifted { self.blend } else { BlendMode::Normal }
    }
}

/// A run of Type 3 glyph graphics preserved inside a named group.
#[derive(Clone, Debug)]
pub(super) struct Type3Run {
    pub(super) nodes: Vec<Arc<Node>>,
    pub(super) group: Option<usize>,
}

/// The type and the glyphs kept as outlines that are still open ([`Builder::take_type`]).
pub(super) struct OpenType {
    glyphs: KeptGlyphs,
    text: Option<TextLine>,
    text_glyphs: Vec<GlyphRun>,
    parked: Vec<(TextLine, Vec<GlyphRun>)>,
    held: Vec<HeldStroke>,
    lost: Option<crate::import_text::LostFills>,
    fill_pass: crate::import_text::FillPass,
    /// The glyphs of a span that wait for its end, and the changes among them.
    waiting: Waiting,
    /// How many of the import's objects are set aside for all of it.
    objects: usize,
}

impl Builder<'_> {
    /// Take the open type aside, with none open in its place ([`Self::give_back_type`]). What is drawn
    /// until then has only the objects that the type can't need ([`Self::open_type_objects`]).
    pub(super) fn take_type(&mut self) -> OpenType {
        let objects = self.open_type_objects().min(self.objects_left);
        self.objects_left -= objects;
        OpenType {
            objects,
            waiting: self.actual.take_waiting(),
            glyphs: std::mem::take(&mut self.glyphs),
            text: self.text.take(),
            text_glyphs: std::mem::take(&mut self.text_glyphs),
            parked: std::mem::take(&mut self.parked),
            held: std::mem::take(&mut self.held),
            lost: self.lost.take(),
            fill_pass: std::mem::take(&mut self.fill_pass),
        }
    }

    /// The most objects the open type can come in as: a path for each one kept, and for each line of
    /// type one object, or a path for each of its glyphs when it is kept as outlines
    /// ([`Self::text_glyphs`]). The strokes held with a line or for its glyphs, and the glyphs that
    /// wait for the end of their span, count one each.
    pub(super) fn open_type_objects(&self) -> usize {
        let parked = self.parked.iter().map(|(line, glyphs)| (line, glyphs.len()));
        let lines = parked.chain(self.text.as_ref().map(|line| (line, self.text_glyphs.len())));
        let lines: usize = lines.map(|(line, glyphs)| line.held.len().saturating_add(glyphs.max(1))).sum();
        [self.glyphs.paths, self.held.len(), self.actual.waiting_len()].into_iter().fold(lines, usize::saturating_add)
    }

    /// Go on with the type `t` taken aside ([`Self::take_type`]).
    pub(super) fn give_back_type(&mut self, t: OpenType) {
        self.objects_left += t.objects;
        self.actual.give_back_waiting(t.waiting);
        (self.glyphs, self.text, self.text_glyphs, self.parked, self.held, self.lost, self.fill_pass) =
            (t.glyphs, t.text, t.text_glyphs, t.parked, t.held, t.lost, t.fill_pass);
    }
}

/// The node of a filled path, its outline, the optional content group it was drawn in, and the opacity
/// that the file fills it with.
pub(super) type LastFill = (NodeId, BezPath, Option<usize>, f32);

/// Builder state a nested interpretation (soft mask, pattern cell) starts afresh and gives back.
pub(super) struct Saved {
    pub(super) stack: Vec<Frame>,
    pub(super) root_groups: Vec<Option<usize>>,
    pub(super) blend: BlendMode,
    pub(super) mask: Option<Arc<MaskSpec>>,
    pub(super) masked: MaskedRun,
    pub(super) page: Rect,
    pub(super) type3_run: Option<Type3Run>,
    pub(super) clip_pair: crate::unpainted::ClipPair,
    pub(super) open_groups: OpenGroups,
    /// `None` for the reading of a type 3 glyph, which draws on the page.
    pub(super) last_fill: Option<LastFill>,
}

pub(super) struct Builder<'p> {
    pub(super) colors: Colors<'p>,
    pub(super) next: u64,
    /// The first id of the import.
    pub(super) first: u64,
    /// The memory for objects past those of one chunk of the file; `None` for a file of one chunk.
    pub(super) room: Option<Room>,
    /// The most path elements of the outlines made of lines ([`Self::outlined`]).
    pub(super) most_outlined: usize,
    /// The memory for those past one chunk's.
    pub(super) outline_room: Room,
    /// What [`Self::objects_left`] and [`Self::split_objects_left`] started with, together.
    pub(super) most_objects: usize,
    pub(super) stack: Vec<Frame>,
    /// The optional content group of each child of the root frame.
    pub(super) root_groups: Vec<Option<usize>>,
    /// The objects of the page read last and their groups, in painting order, when it paints in more
    /// than one group ([`Builder::end_page`]).
    pub(super) drawn: Vec<(Option<usize>, NodeId)>,
    /// The clips of the pages read round art of another optional content group than the one they start
    /// in, in the order they end.
    pub(super) shared_clips: Vec<SharedClip>,
    pub(super) blend: BlendMode,
    pub(super) page: Rect,
    /// The boxes of a `.ai` page: a clip to one that covers the artboard states the page, not art.
    /// Empty for a plain PDF.
    pub(super) page_boxes: Vec<Rect>,
    /// The area the interpreter draws ([`Builder::place_page`]).
    pub(super) view: Rect,
    /// The area where the art read now can show: that of the page, or the cell of a pattern.
    pub(super) seen: Rect,
    /// The crop box of the page, which viewers show ([`Builder::place_page`]).
    pub(super) crop_box: Rect,
    /// For each clip open now, the area it and those around it leave of `view`, and whether it is a
    /// clip to one of `page_boxes`, which has no frame.
    pub(super) clips: Vec<(Rect, bool)>,
    /// Finds the unpainted paths among the clips.
    pub(super) clip_pair: crate::unpainted::ClipPair,
    /// Several pages are read. Each page of a file with several artboards also draws the art of
    /// its neighbors.
    pub(super) shared_pages: bool,
    /// The artboards take the bounds of their art ([`super::CropTo::Bounding`]), a clip's box included.
    pub(super) fits_art: bool,
    /// The text-showing operators read now.
    pub(super) shown: ShownText,
    /// The glyphs kept as outlines since anything else was written ([`Builder::write_glyphs`]).
    pub(super) glyphs: KeptGlyphs,
    pub(super) type3_run: Option<Type3Run>,
    /// What size type in each Type 3 font is.
    pub(super) type3_sizes: super::type3_size::Type3Sizes,
    pub(super) text: Option<TextLine>,
    /// The glyphs of the open line of type (`text`) that show, each as the outline it would be
    /// kept as: what the line becomes when its type wouldn't draw as the file does
    /// ([`super::reshaped`]).
    pub(super) text_glyphs: Vec<GlyphRun>,
    /// Lines of type a text-showing operator's fill pass finished (a `TJ`'s kerning starts a new
    /// line part way through) that its stroke pass may still go over, oldest first, each with
    /// its [`text_glyphs`](Self::text_glyphs): written before the open line, in this order
    /// ([`Builder::park_text`]).
    pub(super) parked: Vec<(TextLine, Vec<GlyphRun>)>,
    /// The strokes of a text-showing operator's stroke pass over glyphs it filled on the
    /// [`parked`](Self::parked) lines and the open one, held until the pass ends to be matched to
    /// the glyphs it strokes ([`Builder::settle_strokes`]).
    pub(super) held: Vec<HeldStroke>,
    /// The glyphs of the lines a fill pass finished beyond the most kept for their stroke pass that
    /// a stroke may still have gone over, until the first stroke after them
    /// ([`Builder::hold_stroke`]), a boundary of stroke passes ([`Builder::end_fills`]) or
    /// anything else drawn ([`Builder::flush_text`]).
    pub(super) lost: Option<crate::import_text::LostFills>,
    /// The glyphs filled last, for a see-through stroke pass over them, until anything else is
    /// drawn ([`Builder::flush_text`]).
    pub(super) fill_pass: crate::import_text::FillPass,
    pub(super) text_as: TextAs,
    /// Fonts the file embeds are kept (ImportOptions::embedded_fonts).
    pub(super) embedded_fonts: bool,
    /// The strokes of paths are kept within a document's ranges ([`crate::ImportOptions::strokes_in_range`]).
    pub(super) strokes_in_range: bool,
    pub(super) actual: super::actual_text::ActualText,
    pub(super) images: HashMap<String, ImageBlob>,
    /// The images made for the transfer functions of masks, and how many functions are left to read.
    pub(super) mapped_images: crate::import_transfer::MappedImages,
    pub(super) transfers_left: usize,
    pub(super) image_keys: HashMap<u128, (String, u32, u32)>,
    /// The scale factors of each decoded raster by its key: drawn again, it is placed from them
    /// without its pixels being decoded and converted again.
    pub(super) raster_scales: HashMap<u128, (f32, f32)>,
    /// The images kept with their CMYK samples ([`crate::import_image`]).
    pub(super) cmyk_keys: HashSet<u128>,
    /// These keys identify retained gray and RGB JPEG images.
    pub(super) jpeg_keys: HashSet<u128>,
    /// The file's PDF/X output intent profile of CMYK, which DeviceCMYK images are tagged with
    /// ([`crate::import_image::output_intent_cmyk`]).
    pub(super) intent_cmyk: Option<Vec<u8>>,
    /// Whether this app wrote the file ([`crate::file_info::written_here`]).
    pub(super) written_here: bool,
    /// The clip to the box of a layer's form comes next ([`Scan::layer_forms`]).
    pub(super) layer_begins: bool,
    /// Images in a Separation space, by key: the paint of their ink, or `None` when they open in
    /// RGB (an ink that can't be told, tints that can't be read).
    pub(super) separation_paints: HashMap<u128, Option<Paint>>,
    /// Mixed DeviceN resources declined in ordinary or unsupported drawing contexts.
    pub(super) mixed_raster_declines: HashSet<(u128, bool)>,
    /// The fill overprint (`/op`) and overprint mode (`/OPM`) the interpreter reported last. It
    /// reports them before each image it draws, and an image paints with the fill's overprint.
    pub(super) fill_overprint: (bool, u8),
    /// The blend mode before each open group of a path that is filled and stroked.
    pub(super) fill_stroke_blends: Vec<BlendMode>,
    /// These mask keys identify images whose decoded alpha is opaque.
    pub(super) opaque: HashSet<u128>,
    pub(super) warnings: Vec<String>,
    /// Fonts by cache key → base font name and whether the file carries its glyphs (from
    /// [`scan_page`]).
    pub(super) fonts: FontNames,
    pub(super) font_names: HashMap<u128, FontInfo>,
    pub(super) families: Option<Families>,
    /// Families from loaded and installed fonts, used to interpret embedded font names.
    pub(super) installed_families: Option<Families>,
    pub(super) missing_fonts: Vec<String>,
    /// The glyphs drawn in fonts the file carries for families that aren't available, for the
    /// fonts kept with the document ([`crate::import_fonts`]).
    pub(super) file_glyphs: FileFontGlyphs,
    /// The lines of type in those fonts whose letters reorder and join, and the fonts to set them in.
    pub(super) carried: CarriedType,
    /// Font (cache key) → its program, with its font among `file_glyphs`; `None`: its type takes the
    /// font it names.
    pub(super) file_fonts: HashMap<u128, Option<FileProgram>>,
    /// Font (cache key) → its characters by glyph, for CID-keyed fonts embedded without a
    /// ToUnicode map.
    pub(super) cid_text: HashMap<u128, Option<Arc<CidText>>>,
    /// Font (cache key) → the character of each glyph its embedded font program maps
    /// ([`font_chars`]), for glyphs the file's ToUnicode map doesn't name (#708).
    pub(super) font_chars: HashMap<u128, Option<Arc<HashMap<u32, char>>>>,
    /// Font (cache key) → the installed face that draws its glyphs, once they tell it
    /// ([`Builder::told_face`]); `None`: its glyphs differ, so it stays outlines.
    pub(super) matched: HashMap<u128, Option<Arc<vectorcraft_text::FontFace>>>,
    /// Font (cache key) whose glyphs so far leave its face open → what those compared tell.
    pub(super) undecided: HashMap<u128, Undecided>,
    /// Font (cache key) → the installed face that its type is set in so far ([`Builder::settle_face`]).
    pub(super) settled: HashMap<u128, Arc<vectorcraft_text::FontFace>>,
    /// Whether a glyph was placed by the cell that another face than the one of its type gives it in a column.
    pub(super) cells_moved: bool,
    /// Whether this is the second reading of the pages, which a third one never follows.
    pub(super) again: bool,
    /// (Font, glyph) → the character its outline matches in the installed face, for glyphs no
    /// mapping names ([`Builder::identified_char`]).
    pub(super) identified: HashMap<(u128, u32), Option<char>>,
    /// The forms that the glyphs draw their characters in ([`Builder::glyph_form`]).
    pub(super) forms: FormSearch,
    /// Per font: the id of the installed face of its type, and the version of it that the type names, when it
    /// isn't the one its family and style resolve to (see `CharStyle::font_version`).
    pub(super) versions: HashMap<u128, (u32, Option<String>)>,
    /// The soft mask of the graphics state, the art drawn through it so far, and the masks read.
    pub(super) mask: Option<Arc<MaskSpec>>,
    pub(super) masked: MaskedRun,
    /// The masks read that are not only black and white, by their art ([`Builder::note_gray`]).
    pub(super) gray_masks: HashSet<NodeId>,
    /// What a copy of each mask holds, by its art ([`Builder::fresh_mask`]).
    pub(super) mask_copies: HashMap<NodeId, MaskCopy>,
    /// (Each with the [`enlarged`](Self::enlarged) its art was drawn for when that shaped it.)
    pub(super) masks: HashMap<u128, (Arc<MaskSpec>, Option<f64>)>,
    /// Pattern swatches made, and per (pattern, stroke, white) the readings that made them.
    pub(super) patterns: Vec<PatternDef>,
    pub(super) pattern_keys: HashMap<(u128, bool, bool), Vec<PatternReading>>,
    /// The swatches of `patterns` whose cells blend with what is below the pattern.
    pub(super) cell_blends: CellBlends,
    /// The swatches of `patterns` whose art hides what is below each of its objects.
    pub(super) opaque_cells: HashSet<String>,
    /// Per function-based shading (and the inks it paints with): what it comes in as, read once.
    pub(super) function_paints: HashMap<(u128, Option<Vec<String>>), Paint>,
    /// What is left of the import's function evaluations for those shadings.
    pub(super) function_budget: FunctionBudget,
    /// What is left of the import's objects ([`super::entry::max_objects`]).
    pub(super) objects_left: usize,
    /// How many of the import's objects went to art kept apart from the open frames: soft masks, the cells of
    /// patterns, and the letters of a span that wait for its end.
    pub(super) objects_apart: usize,
    /// How many more anchors the copies of clipping paths may hold ([`Builder::clip_elements`],
    /// [`Builder::pop_clip`], [`Builder::split_mixed`]).
    pub(super) clip_anchors_left: usize,
    /// How many more points the copies of soft masks may hold ([`Builder::fresh_mask`]).
    pub(super) mask_points_left: usize,
    /// How many more objects and points may be made only to mask objects that overlap one by one
    /// ([`Builder::push_masked`]), apart from those of the art and of one mask on each run of it.
    pub(super) split_objects_left: usize,
    pub(super) split_points_left: usize,
    /// How many more corners of opaque polygons may be read ([`Builder::shows_below`]).
    pub(super) cover_corners_left: usize,
    /// How many more open frames may be looked through ([`Builder::art_below`]).
    pub(super) below_frames_left: usize,
    /// How many more steps may be taken to tell whether glyphs overlap ([`super::overlap`]).
    pub(super) overlap_work_left: usize,
    /// How many more pairs of lines of glyphs may be compared ([`Builder::under_strokes`]).
    pub(super) line_pairs_left: usize,
    /// Remaining work for measuring earlier art and comparing runs when a redraw replaces a glyph.
    pub(super) replaced_looks_left: usize,
    /// The text object of each outline or knockout group from a span with replacement text, and
    /// whether it contains type or a glyph drawn for the first time at its position in that object.
    pub(super) span_art: HashMap<NodeId, (usize, bool)>,
    pub(super) open_groups: OpenGroups,
    /// The groups with nothing of their own that are among the art of the open knockout groups because
    /// their objects may show through each other, and the optional content group of each object
    /// ([`Builder::knockout_elements`]).
    pub(super) plain_groups: HashMap<NodeId, Vec<Option<usize>>>,
    /// The art of the opacity masks that bound the shape of what is painted: the image mask of an area
    /// filled with a pattern ([`Builder::fill_stencil`]), and the color key, the explicit mask or, under
    /// `/AIS`, the soft mask of an image ([`Builder::placed_image_mask`]). Any other soft mask is an opacity,
    /// but for the objects of [`Self::alpha_shapes`].
    pub(super) stencil_masks: HashSet<NodeId>,
    /// What the graphics state gives for `/AIS`: whether the constant alpha and the soft mask of what is
    /// drawn next are part of its shape and not of its opacity (ISO 32000-1, 11.6.4.3).
    pub(super) alpha_is_shape: bool,
    /// The objects and groups drawn in a knockout group with [`Self::alpha_is_shape`]: where they are
    /// see-through, they leave as much of the art below them in the group
    /// ([`Builder::shape_element`]).
    pub(super) alpha_shapes: HashSet<NodeId>,
    /// The knockout groups that stay one element of the knockout group round them for their blend mode
    /// ([`Builder::keep_mixed_blends`]).
    pub(super) whole_blends: HashSet<NodeId>,
    /// The page as walked by [`scan_page`], and how far the interpreter is through it.
    pub(super) scan: Scan<'p>,
    pub(super) scans_repeatable: bool,
    pub(super) tag_at: usize,
    /// The fills and strokes of paths drawn so far ([`Scan::paints`]).
    pub(super) paint_at: usize,
    pub(super) aligned: bool,
    /// Whether optional content groups become layers.
    pub(super) route: bool,
    /// Some groups are hidden or don't print: art in marked content whose group can't be told
    /// (once the scan and the interpreter part) is [`UNSORTED`] rather than the page's.
    pub(super) unsure: bool,
    /// The marked-content sequences open, and the forms and images with a group of their own: the
    /// group each marks, and the innermost group marked at or around it (kept per level, so art
    /// drawn deep in sequences finds its group at once).
    pub(super) marked: Vec<(Option<usize>, Option<usize>)>,
    /// The clip groups, and those of [`Self::plain_groups`], with art on layers that don't all show
    /// alike ([`Shows`]), until they reach the page ([`Builder::split_mixed`]).
    pub(super) mixed: HashMap<NodeId, MixedClip>,
    /// The clip groups in the open groups that go on whole, until the last group round them that may
    /// composite their art together ends ([`Builder::emit_apart`]).
    pub(super) whole_clips: HashMap<NodeId, WholeClip>,
    pub(super) nested: u32,
    /// The active resource scope for diagnostics while importing nested artwork.
    pub(super) image_scope: Option<ImageScope>,
    /// Reading an alpha soft mask's art: images are read white with their own alpha and patterns
    /// as white swatches of their own, so the mask's luminance is their alpha, as whitened vector
    /// art's is (cairo, and so Inkscape, rasterizes masks into such images).
    pub(super) white_images: bool,
    /// Reading the art of a soft mask whose colors are then changed object by object: an alpha mask turns
    /// white, the cells of its patterns too, and a transfer function maps each color outside the cells. The
    /// cells keep their blend modes there: a blend of changed and unchanged colors is not what the file draws.
    pub(super) keeps_cells: bool,
    /// The last filled path: its node and its outline (a stroke of the same outline joins it). None for
    /// one with the blend mode of a pattern's cell, which a stroke of its own blends with.
    pub(super) last_fill: Option<LastFill>,
    /// What each line of type made tells beyond its text object ([`crate::import_lines`]).
    pub(super) lines: HashMap<NodeId, LineFacts>,
    /// Which page each object is on, and which are clipped to it.
    pub(super) pages: crate::import_lines::PageArt,
    /// Lines wider in one direction than in another are drawn as their outlines
    /// ([`crate::ImportOptions::line_outlines`]).
    pub(super) line_outlines: bool,
    /// The path elements of the outlines made of lines so far.
    pub(super) outlined: usize,
    /// How many times larger than drawn the art read now is shown: more than 1 in the cell of a
    /// tiling pattern that is placed enlarged.
    pub(super) enlarged: f64,
    /// Whether the art read now depends on [`enlarged`](Self::enlarged).
    pub(super) sized: bool,
    /// Each path that is the outline of a line, as the line it is of.
    pub(super) outlined_lines: OutlinedLines,
}

/// The path a line goes along, and its stroke of the mean weight, by the path made of the line's
/// outline.
pub(crate) type OutlinedLines = HashMap<NodeId, (BezPath, StrokeLayer)>;

pub(super) fn blend(b: craft::pdf::interpret::BlendMode) -> BlendMode {
    use craft::pdf::interpret::BlendMode as H;
    match b {
        H::Normal => BlendMode::Normal,
        H::Multiply => BlendMode::Multiply,
        H::Screen => BlendMode::Screen,
        H::Overlay => BlendMode::Overlay,
        H::Darken => BlendMode::Darken,
        H::Lighten => BlendMode::Lighten,
        H::ColorDodge => BlendMode::ColorDodge,
        H::ColorBurn => BlendMode::ColorBurn,
        H::HardLight => BlendMode::HardLight,
        H::SoftLight => BlendMode::SoftLight,
        H::Difference => BlendMode::Difference,
        H::Exclusion => BlendMode::Exclusion,
        H::Hue => BlendMode::Hue,
        H::Saturation => BlendMode::Saturation,
        H::Color => BlendMode::Color,
        H::Luminosity => BlendMode::Luminosity,
    }
}

pub(super) fn fill_rule(r: craft::pdf::interpret::FillRule) -> FillRule {
    match r {
        craft::pdf::interpret::FillRule::NonZero => FillRule::NonZero,
        craft::pdf::interpret::FillRule::EvenOdd => FillRule::EvenOdd,
    }
}

/// `p` with every subpath closed: how a fill reads it.
pub(crate) fn closed_subpaths(p: &BezPath) -> BezPath {
    let mut out = BezPath::new();
    let mut open = false;
    for el in p.elements() {
        if open && matches!(el, PathEl::MoveTo(_)) {
            out.push(PathEl::ClosePath);
        }
        out.push(*el);
        open = !matches!(el, PathEl::ClosePath);
    }
    if open {
        out.push(PathEl::ClosePath);
    }
    out
}

/// Do a fill of `fill` and a stroke of `stroke` paint one object's outline? Applications write the
/// fill without closing the path (filling closes it) and the stroke closed.
pub(super) fn same_outline(fill: &BezPath, stroke: &BezPath) -> bool {
    fill.elements() == stroke.elements() || closed_subpaths(fill).elements() == closed_subpaths(stroke).elements()
}

pub(super) fn mean_scale(a: Affine) -> f64 {
    a.determinant().abs().sqrt()
}

/// Width in the document of the stroke `p` drawn at `scale`, as the file sets it: `0 w` becomes a
/// [`HAIRLINE`]. In PDF it is the thinnest line the device can draw (ISO 32000-1, 8.4.3.2), not no
/// line.
pub(super) fn line_width(p: &StrokeProps, scale: f64) -> f64 {
    if p.line_width == 0.0 { HAIRLINE } else { p.line_width as f64 * scale }
}

/// Do strokes `a` and `b` draw alike: both unstroked, or the same width, caps, joins, miter limit
/// and dashes ([`stroke_layer`] takes all of them)?
pub(super) fn same_stroke(a: Option<&StrokeProps>, b: Option<&StrokeProps>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.line_width == b.line_width
                && a.line_cap == b.line_cap
                && a.line_join == b.line_join
                && a.miter_limit == b.miter_limit
                && a.dash_array == b.dash_array
                && a.dash_offset == b.dash_offset
        }
        _ => false,
    }
}

pub(super) fn line_cap(cap: kurbo::Cap) -> LineCap {
    match cap {
        kurbo::Cap::Butt => LineCap::Butt,
        kurbo::Cap::Round => LineCap::Round,
        kurbo::Cap::Square => LineCap::Square,
    }
}

/// The stroke `p` in `paint`, its weight and its dashes each so many times larger (`scales`), its
/// numbers within the ranges a document takes ([`StrokeLayer::keep_in_range`]): the reader gives a
/// miter limit or a dash phase too large for its 32-bit numbers as an infinite one. Unless
/// `in_range` ([`crate::ImportOptions::strokes_in_range`]), the weight and dashes stay as the file
/// sets them, but an infinite phase still gives a solid stroke.
pub(super) fn stroke_layer(paint: Paint, opacity: f32, p: &StrokeProps, scales: (f64, f64), in_range: bool) -> StrokeLayer {
    let (weight, scale) = scales;
    let mut st = StrokeLayer::new(paint, line_width(p, weight));
    st.opacity = opacity;
    st.cap = line_cap(p.line_cap);
    st.join = match p.line_join {
        kurbo::Join::Miter => LineJoin::Miter,
        kurbo::Join::Round => LineJoin::Round,
        kurbo::Join::Bevel => LineJoin::Bevel,
    };
    st.miter_limit = miter_limit_in_range(p.miter_limit as f64);
    // (Every stroke keeps its own copy: a dash array has a few entries, and one with thousands is cut.)
    let dash = Dash {
        pattern: p.dash_array.iter().take(MAX_DASH_ENTRIES).map(|v| *v as f64 * scale).collect(),
        offset: p.dash_offset as f64 * scale,
        align_corners: false,
    };
    // An invalid dash array (a negative value, or all zeros) strokes solid, and so does a phase
    // too large for the reader's numbers, also when the caller keeps the stroke in range.
    st.dash = (dash.offset.is_finite() && dash.is_dashed()).then_some(dash);
    if in_range {
        st.keep_in_range();
    }
    st
}

/// `opacity`, a `ca` or `CA` value as the reader gives it, within 0 to 1: the reader passes one of a
/// shading, a tiling pattern or a transparency group on unchecked, an infinite one included.
pub(super) fn opacity_in_range(opacity: f32) -> f32 {
    if opacity.is_nan() { 1.0 } else { opacity.clamp(0.0, 1.0) }
}

/// Does `a` draw a circle as a circle, its axes within a fifth of a percent of each other?
fn keeps_circles(a: Affine) -> bool {
    let [a, b, c, d, ..] = a.as_coeffs();
    // The sum and the difference of the ellipse's axes, in either order.
    let (p, q) = ((a + d).hypot(b - c), (a - d).hypot(b + c));
    p.min(q) <= p.max(q) * 1e-3
}

/// The stroke `p` draws type with in `paint` under `ctm` (user space to the document): width, cap,
/// join, miter limit and dashes as [`stroke_layer`] takes them (#7741). Type has a stroke of one
/// weight, the mean one under a matrix that stretches. A hairline has device width, the same in
/// every direction.
pub(super) fn type_stroke(paint: Paint, p: &StrokeProps, ctm: Affine) -> TypeStroke {
    let scale = mean_scale(ctm);
    // Always within the ranges a document takes: type that is scaled keeps them, as its transform
    // scales it.
    let st = stroke_layer(paint, 1.0, p, (scale, scale), true);
    let round_pen = p.line_width == 0.0 || keeps_circles(ctm);
    TypeStroke { paint: st.paint, width: st.width, cap: st.cap, join: st.join, miter_limit: st.miter_limit, dash: st.dash, round_pen, opacity: None }
}

/// The most entries of a dash array kept (an even count keeps it a pattern of dashes and gaps).
const MAX_DASH_ENTRIES: usize = 64;
/// Most dash periods [`stroke_outline`] cuts a stroke into.
const MAX_OUTLINE_DASHES: f64 = 1e5;

/// The area stroke `p` paints along `path` (in its own space, before `transform`), in the document:
/// where a shading painting the stroke shows. Caps, joins and the miter limit are as
/// [`stroke_layer`] takes them; the width and dashes are the file's, also past the ranges a
/// document takes for a stroke. `None` when it paints nothing or the requested dash fidelity
/// exceeds the bound.
pub(super) fn stroke_outline(path: &BezPath, transform: Affine, p: &StrokeProps, allow_solid_dash_fallback: bool) -> Option<BezPath> {
    stroke_area(path, transform, p, allow_solid_dash_fallback).filter(|area| !area.elements().is_empty())
}

/// [`stroke_outline`], as an empty path where the stroke paints nothing, such as where the path is within a
/// gap of the dashes. `None` when the requested dash fidelity exceeds the bound, or `transform` has no area.
pub(super) fn stroke_area(path: &BezPath, transform: Affine, p: &StrokeProps, allow_solid_dash_fallback: bool) -> Option<BezPath> {
    let scale = mean_scale(transform);
    if !(scale.is_finite() && scale > 1e-9) {
        return None;
    }
    let width = line_width(p, scale).min(vectorcraft_effects::stroke::MAX_IMPORT_OUTLINE_WIDTH);
    let mut style =
        kurbo::Stroke::new(width / scale).with_join(p.line_join).with_caps(p.line_cap).with_miter_limit(miter_limit_in_range(p.miter_limit as f64));
    if !allow_solid_dash_fallback && p.dash_array.len() > MAX_DASH_ENTRIES {
        return None;
    }
    let dashes: Vec<f64> = p.dash_array.iter().take(MAX_DASH_ENTRIES).map(|v| *v as f64).collect();
    let dash = Dash { pattern: dashes.clone(), offset: p.dash_offset as f64, align_corners: false };
    // A dash pattern far finer than the path would cut it into countless pieces. Preserve the
    // existing solid approximation for shading meshes; an editable stroke can retain its dashes.
    let period: f64 = dashes.iter().sum();
    if dash.offset.is_finite() && dash.is_dashed() {
        // The outline expander skips zero-length dash segments. A live stroke preserves their
        // round or square caps, including dots in an otherwise positive dash pattern.
        if !allow_solid_dash_fallback && dashes.contains(&0.0) {
            return None;
        }
        if period > 0.0 && kurbo::Shape::perimeter(path, 1e-3) / period < MAX_OUTLINE_DASHES {
            style = style.with_dashes(dash.offset, dashes);
        } else if !allow_solid_dash_fallback {
            return None;
        }
    }
    // To a hundredth of a point in the document, within reason at extreme scales.
    let tolerance = (0.01 / scale).clamp(1e-4, 1.0);
    let mut out = vectorcraft_effects::stroke::expand(path, &style, tolerance);
    out.apply_affine(transform);
    Some(out)
}

pub(crate) fn round3(v: f32) -> f32 {
    (v * 1000.0).round() / 1000.0
}

/// The paints of `nodes`' leaves, in order, colorized images' colors included: what tells two
/// readings of a pattern cell apart.
pub(super) fn paints(nodes: &[Arc<Node>]) -> Vec<Paint> {
    let mut out = vec![];
    for n in nodes {
        n.walk(&mut |c| {
            out.extend(c.appearance.items.iter().map(|i| i.paint().clone()));
            out.extend(c.extras().colorize.as_deref().cloned());
        });
    }
    out
}

/// Does `b` overlap or touch `page`?
pub(super) fn touches(b: Rect, page: Rect) -> bool {
    b.x0 <= page.x1 && b.x1 >= page.x0 && b.y0 <= page.y1 && b.y1 >= page.y0
}

/// Visual bounds of `nodes`; `None` when one has none.
pub(super) fn bounds(nodes: &[Arc<Node>]) -> Option<Rect> {
    nodes.iter().try_fold(None, |acc, n| n.visual_bounds().map(|b| Some(acc.map_or(b, |a: Rect| a.union(b)))))?
}

/// `img`, 8 bits of gray or RGB with or without alpha, as a PNG with fast compression, which keeps
/// opening a file with large images quick. A large one is written a band of rows at a time, so its
/// compressed pixels are held once.
pub(super) fn png(img: craft_image_codecs::Image) -> Option<Vec<u8>> {
    use vectorcraft_doc::png_rows::{LARGE_IMAGE_BYTES, Samples, png_by_rows};
    if img.data().len() >= LARGE_IMAGE_BYTES {
        let samples = Samples { width: img.width(), height: img.height(), layout: img.layout(), sample: img.sample_type(), data: img.data() };
        let png = png_by_rows(samples, None).ok()?;
        // The samples go before the PNG is put together.
        drop(img);
        return png.into_file(None).ok();
    }
    let opts = craft_image_codecs::EncodeOptions { png_compression: craft_image_codecs::PngCompression::Fast, ..Default::default() };
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &opts).ok()
}

pub(super) fn rgba_png(rgba: Vec<u8>, w: u32, h: u32) -> Option<Vec<u8>> {
    let img = craft_image_codecs::Image::from_raw(w, h, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, rgba).ok()?;
    png(img)
}

/// 8-bit samples `px` of `w` × `h` pixels in channel layout `layout` as a PNG.
pub(super) fn samples_png(px: Vec<u8>, w: u32, h: u32, layout: craft_image_codecs::ChannelLayout) -> Option<Vec<u8>> {
    let img = craft_image_codecs::Image::from_raw(w, h, layout, craft_image_codecs::SampleType::U8, px).ok()?;
    png(img)
}

pub(super) fn gray_png(gray: Vec<u8>, w: u32, h: u32) -> Option<Vec<u8>> {
    let img = craft_image_codecs::Image::from_raw(w, h, craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, gray).ok()?;
    png(img)
}

pub(super) fn resize_alpha(a: &LumaData, w: u32, h: u32) -> Vec<u8> {
    if a.width == w && a.height == h {
        return a.data.clone();
    }
    match image::GrayImage::from_raw(a.width, a.height, a.data.clone()) {
        Some(g) => image::imageops::resize(&g, w, h, image::imageops::FilterType::Triangle).into_raw(),
        None => vec![255; w as usize * h as usize],
    }
}

#[cfg(test)]
mod glyph_run_tests {
    use super::*;

    /// A half-opaque square glyph 10 wide at `x`, of text that is filled and stroked.
    fn glyph(x: f64, stroke: Option<StrokeProps>) -> GlyphRun {
        let path = kurbo::Shape::to_path(&Rect::new(x, 0.0, x + 10.0, 10.0), 0.1);
        let text = GlyphText { fill_stroke: true, ..Default::default() };
        GlyphRun { path, paint: Paint::None, opacity: 0.5, stroke, ctm: Affine::IDENTITY, overprint: false, text }
    }

    /// [`glyph`] as the text-showing operator with this number shows it.
    fn glyph_of(operator: usize, x: f64, stroke: Option<StrokeProps>) -> GlyphRun {
        let mut g = glyph(x, stroke);
        g.text.operator = operator;
        g
    }

    /// Where each glyph of the elements starts, and whether it is a stroke.
    fn starts(kept: &KeptGlyphs) -> Vec<Vec<(f64, bool)>> {
        let start = |r: &GlyphRun| (kurbo::Shape::bounding_box(&r.path).x0, r.stroke.is_some());
        kept.elements.iter().map(|e| e.runs.iter().map(start).collect()).collect()
    }

    /// A line that its matrix makes wider across than down reaches as far as its widest part.
    #[test]
    fn a_stretched_stroke_overlaps_as_far_as_its_widest_part() {
        let line = StrokeProps { line_width: 2.0, line_join: kurbo::Join::Round, ..StrokeProps::default() };
        let pair = |ctm: Affine| [0.0, 16.0].map(|x| GlyphRun { ctm, ..glyph(x, Some(line.clone())) });
        assert!(!may_overlap(&pair(Affine::IDENTITY)), "1.4 pt round each, 6 pt apart");
        assert!(may_overlap(&pair(Affine::scale_non_uniform(4.0, 0.25))), "4 pt wide on each side, of mean weight 2");
    }

    /// Opaque glyphs drawn alike share a path that has no hole where two overlap, whichever way the
    /// contours of each turn. A third one that turns as the first does is not turned round.
    #[test]
    fn opaque_glyphs_that_turn_opposite_ways_fill_the_area_where_they_overlap() {
        for reversed in [[false, false, false], [false, true, false], [true, false, true], [false, true, true]] {
            let mut kept = KeptGlyphs::default();
            for (i, (x, reversed)) in [0.0, 6.0, 12.0].into_iter().zip(reversed).enumerate() {
                let mut g = glyph(x, None);
                g.opacity = 1.0;
                if reversed {
                    g.path = g.path.reverse_subpaths();
                }
                if i == 0 {
                    kept.start(g, false);
                } else {
                    kept.join(g, false);
                }
            }
            assert_eq!(starts(&kept), [vec![(0.0, false)]], "{reversed:?}: one path");
            let path = &kept.elements[0].runs[0].path;
            // One glyph is from 0 to 10, the next from 6 to 16 and the last from 12 to 22.
            let around = [3.0, 8.0, 11.0, 14.0, 20.0, 23.0].map(|x| kurbo::Shape::winding(path, kurbo::Point::new(x, 5.0)).abs());
            assert_eq!(around, [1, 2, 1, 2, 1, 0], "{reversed:?}");
        }
    }

    /// `outline` with the outline of `rect` after it, turned the other way than [`glyph`] turns.
    fn with_reversed(mut outline: BezPath, rect: Rect) -> BezPath {
        outline.extend(kurbo::Shape::to_path(&rect, 0.1).reverse_subpaths().iter());
        outline
    }

    /// A glyph whose area turns both ways has a path to itself: in one path with the glyph before it or after
    /// it, a part of it would cancel out where they overlap. That is so for contours apart, whichever has the
    /// larger area, for one that starts in another and goes past it, for one contour that crosses itself, and
    /// for two counters that overlap. No part of it is turned round. Glyphs of other text objects are not in
    /// its element.
    #[test]
    fn a_glyph_whose_contours_turn_both_ways_shares_no_path() {
        let square = || glyph(6.0, None).path;
        let bow_tie = BezPath::from_svg("M6 0 L26 20 L26 0 L6 20 Z").unwrap();
        let two_counters = with_reversed(with_reversed(square(), Rect::new(8.0, 2.0, 12.0, 8.0)), Rect::new(10.0, 2.0, 14.0, 8.0));
        let outlines = [
            ("a larger contour apart", with_reversed(square(), Rect::new(30.0, 0.0, 50.0, 20.0))),
            ("a smaller contour apart", with_reversed(square(), Rect::new(30.0, 0.0, 35.0, 20.0))),
            ("a thin contour apart", with_reversed(square(), Rect::new(30.0, 0.0, 30.001, 10.0))),
            ("a contour past the other", with_reversed(square(), Rect::new(10.0, 2.0, 20.0, 8.0))),
            ("a bow tie", bow_tie),
            ("counters that overlap", two_counters),
        ];
        for ((name, outline), composites) in outlines.iter().flat_map(|o| [(o, false), (o, true)]) {
            let case = format!("{name}, composites: {composites}");
            let both = || {
                let mut g = glyph(6.0, None);
                g.path = outline.clone();
                g
            };
            let mut kept = KeptGlyphs::default();
            kept.start(glyph(0.0, None), false);
            for g in [both(), glyph(12.0, None), glyph(18.0, None)] {
                kept.join(g, composites);
            }
            assert_eq!(starts(&kept), [vec![(0.0, false), (6.0, false), (12.0, false)]], "{case}");
            assert_eq!(kept.elements[0].runs[1].path, both().path, "{case}");
            let mut other = both();
            other.text.object = Some(2);
            assert!(!kept.continues(&other, composites), "{case}: an element of its own");
            other.path = glyph(24.0, None).path;
            assert_eq!(kept.continues(&other, composites), !composites, "{case}: it turns one way");
        }
    }

    /// Round letters wind one way, whichever way it is, also with a counter and with a stem that overlaps the
    /// bowl. An outline with more crossings than there is work for counts as one that turns both ways.
    #[test]
    fn letters_with_curves_wind_one_way_and_a_grid_of_many_bars_counts_as_both() {
        let circle = |r: f64| kurbo::Shape::to_path(&kurbo::Circle::new((20.0, 20.0), r), 0.01);
        let mut letter = circle(10.0);
        letter.extend(circle(6.0).reverse_subpaths().iter());
        letter.extend(kurbo::Shape::to_path(&Rect::new(27.0, 5.0, 31.0, 40.0), 0.1).iter());
        let [turns, back] = [Turns::of(&letter), Turns::of(&letter.reverse_subpaths())];
        assert!(turns.one_way() && back.one_way());
        assert!(!turns.and(back).one_way(), "they wind opposite ways");
        let moved = Affine::translate((345.678, -90.12)) * letter.clone();
        assert_eq!(shape_key(&letter), shape_key(&moved), "the letter in another place");
        assert_ne!(shape_key(&letter), shape_key(&letter.reverse_subpaths()));

        // Two bars so thin that their heights round to nothing, one up and one down from its start.
        let kept = KeptGlyphs::default();
        let [up, down] = [0.03125, -0.03125].map(|height| {
            let mut bar = glyph(0.0, None);
            bar.path = BezPath::from_svg(&format!("M0 0 L2097152 0 L2097152 {height} L0 {height} Z")).unwrap();
            kept.turns_of(&bar)
        });
        assert!(up.one_way() && down.one_way() && !up.and(down).one_way(), "the thin bars wind opposite ways");

        let grid = |bars: i32| {
            let mut path = BezPath::new();
            for at in (0..bars).map(|i| f64::from(i) * 2.0) {
                let far = f64::from(bars) * 2.0;
                for bar in [Rect::new(at, -1.0, at + 1.0, far), Rect::new(-1.0, at, far, at + 1.0)] {
                    path.extend(kurbo::Shape::to_path(&bar, 0.1).iter());
                }
            }
            path
        };
        assert!(Turns::of(&grid(5)).one_way());
        assert!(!Turns::of(&grid(100)).one_way());
    }

    /// Letters drawn with four long curves for each contour, as many fonts draw an O and a copyright sign, are
    /// not too long to look at: they share the path of the glyphs beside them.
    #[test]
    fn round_letters_of_few_long_curves_share_a_path() {
        // A circle round (20, 20), as four curves.
        let ring = |r: f64| {
            let k = r * 0.5523;
            let at = |x: f64, y: f64| Point::new(20.0 + x, 20.0 + y);
            let mut path = BezPath::new();
            path.move_to(at(r, 0.0));
            path.curve_to(at(r, k), at(k, r), at(0.0, r));
            path.curve_to(at(-k, r), at(-r, k), at(-r, 0.0));
            path.curve_to(at(-r, -k), at(-k, -r), at(0.0, -r));
            path.curve_to(at(k, -r), at(r, -k), at(r, 0.0));
            path.close_path();
            path
        };
        let mut o = ring(10.0);
        o.extend(ring(6.0).reverse_subpaths().iter());
        let mut sign = ring(10.0);
        sign.extend(ring(8.0).reverse_subpaths().iter());
        sign.extend(ring(6.0).iter());
        for (name, letter) in [("an O", o), ("a sign in a ring", sign)] {
            for path in [letter.clone(), letter.reverse_subpaths()] {
                let mut kept = KeptGlyphs::default();
                kept.start(glyph(0.0, None), false);
                kept.join(GlyphRun { path, ..glyph(0.0, None) }, false);
                kept.join(glyph(40.0, None), false);
                assert_eq!(starts(&kept), [vec![(0.0, false)]], "{name}: one path");
            }
        }
    }

    /// A contour in another one that turns the other way is a counter: glyphs with one share a path, in
    /// which the counter stays a hole, also when the glyph is turned round.
    #[test]
    fn opaque_glyphs_with_counters_share_a_path_and_keep_the_counters() {
        for reversed in [false, true] {
            let mut ring = glyph(8.0, None);
            ring.path = with_reversed(ring.path, Rect::new(12.0, 2.0, 16.0, 8.0));
            if reversed {
                ring.path = ring.path.reverse_subpaths();
            }
            let mut kept = KeptGlyphs::default();
            kept.start(glyph(0.0, None), false);
            kept.join(ring, false);
            assert_eq!(starts(&kept), [vec![(0.0, false)]], "reversed: {reversed}");
            let path = &kept.elements[0].runs[0].path;
            let filled = [5.0, 9.0, 11.0, 14.0, 17.0].map(|x| kurbo::Shape::winding(path, kurbo::Point::new(x, 5.0)) != 0);
            assert_eq!(filled, [true, true, true, false, true], "reversed: {reversed}");
        }
    }

    /// A stroke is measured by the corners it paints: as far as half its width, though its miter limit
    /// would let sharper ones reach farther. One that its matrix makes 8 pt wide across and 1 pt down has
    /// the mean weight as type, 2.83 pt, which reaches farther down than the file's.
    #[test]
    fn a_stroked_glyph_is_measured_by_what_its_stroke_paints() {
        let line = StrokeProps { line_width: 2.0, line_join: kurbo::Join::Miter, miter_limit: 10.0, ..StrokeProps::default() };
        let painted = |ctm: Affine| GlyphRun { ctm, ..glyph(0.0, Some(line.clone())) }.painted_box();
        let mean = std::f64::consts::SQRT_2;
        for (ctm, want) in
            [(Affine::IDENTITY, Rect::new(-1.0, -1.0, 11.0, 11.0)), (Affine::scale_non_uniform(4.0, 0.5), Rect::new(-4.0, -mean, 14.0, 10.0 + mean))]
        {
            let b = painted(ctm);
            let off = [b.x0 - want.x0, b.y0 - want.y0, b.x1 - want.x1, b.y1 - want.y1].iter().fold(0.0f64, |most, v| most.max(v.abs()));
            assert!(off < 0.02, "{ctm:?}: {b:?}");
        }
        assert_eq!(glyph(0.0, None).painted_box(), Rect::new(0.0, 0.0, 10.0, 10.0));
    }

    /// Two glyphs drawn alike whose contours turn opposite ways would cancel out where they overlap
    /// in one path: see-through ones stay two. Those that turn the same way are one.
    #[test]
    fn see_through_glyphs_that_turn_opposite_ways_do_not_share_a_path() {
        let runs = |reversed: bool, composites: bool| {
            let mut second = glyph(5.0, None);
            if reversed {
                second.path = second.path.reverse_subpaths();
            }
            let mut kept = KeptGlyphs::default();
            kept.start(glyph(0.0, None), false);
            kept.join(second, composites);
            assert_eq!(kept.elements.len(), 1);
            kept.elements.remove(0).runs
        };
        assert_eq!(runs(false, true).len(), 1);
        assert_eq!(runs(true, true).len(), 2);
        assert_eq!(runs(true, false).len(), 1);
        assert!(may_overlap(&runs(true, true)));
        assert!(!may_overlap(&[glyph(0.0, None), glyph(10.0, None)]), "side by side");
    }

    /// An operator that fills three lines and then strokes them makes one element of them, from the
    /// line its first stroke goes over on. A line filled before the operator stays apart, and no
    /// stroke goes over it once the operator's strokes are drawn.
    #[test]
    fn the_strokes_of_an_operator_join_all_the_lines_it_filled() {
        let stroke = |operator, x| glyph_of(operator, x, Some(StrokeProps::default()));
        let mut kept = KeptGlyphs::default();
        for (operator, x) in [(1, 0.0), (2, 20.0), (2, 40.0), (2, 60.0)] {
            kept.start(glyph_of(operator, x, None), true);
        }
        assert_eq!(kept.filled(&stroke(2, 80.0)), None, "no glyph is filled there");
        assert_eq!(kept.filled(&glyph_of(2, 20.0, None)), None, "a fill goes over none");
        assert_eq!(kept.filled(&stroke(2, 0.0)), None, "filled by the operator before it");
        assert_eq!(kept.filled(&stroke(2, 20.0)), Some(1));
        kept.merge_from(1);
        kept.join(stroke(2, 20.0), true);
        assert_eq!(kept.filled(&stroke(2, 60.0)), Some(1), "the lines after it are in its element");
        assert_eq!(kept.filled(&stroke(1, 0.0)), None, "before the last element with a stroke");
        kept.start(glyph_of(3, 100.0, None), true);
        assert_eq!(kept.filled(&stroke(2, 60.0)), Some(1), "not in the element started since");
        assert_eq!(kept.filled(&stroke(3, 100.0)), Some(2));
        kept.elements.pop();
        assert_eq!(starts(&kept), [vec![(0.0, false)], vec![(20.0, false), (40.0, false), (60.0, false), (20.0, true)]]);
    }

    /// Opaque glyphs of two text objects are one path. The next glyph of the second object that needs a
    /// path of its own takes those of that object along, and the first object stays below both.
    #[test]
    fn opaque_glyphs_of_a_text_object_part_from_those_of_the_one_before() {
        let opaque = |object, x| {
            let mut g = glyph_of(object, x, None);
            (g.opacity, g.text.object) = (1.0, Some(object));
            g
        };
        let mut kept = KeptGlyphs::default();
        kept.start(opaque(1, 0.0), false);
        for (object, x) in [(1, 20.0), (2, 40.0), (2, 60.0)] {
            assert!(kept.continues(&opaque(object, x), false), "{x}");
            kept.join(opaque(object, x), false);
        }
        assert_eq!(starts(&kept), [vec![(0.0, false)]]);
        assert!(!kept.has_room(&opaque(2, 70.0), true, 2) && kept.has_room(&opaque(2, 70.0), true, 3), "the first path is parted");
        let mut over = opaque(2, 65.0);
        over.opacity = 0.5;
        assert!(kept.same_object(&over));
        kept.join(over, true);
        assert_eq!(starts(&kept), [vec![(0.0, false)], vec![(40.0, false), (65.0, false)]]);
        assert_eq!(kept.paths, 3);
        for (object, x) in [(1, 20.0), (2, 40.0)] {
            let mut stroke = opaque(object, x);
            stroke.stroke = Some(StrokeProps::default());
            assert_eq!(kept.filled(&stroke), Some(object - 1), "{x}");
        }
        kept.start(glyph_of(3, 100.0, None), false);
        assert_eq!(kept.filled(&glyph_of(3, 100.0, Some(StrokeProps::default()))), Some(2), "numbered after the part");
    }

    /// A stroke goes in one element with the fill of another operator in the text object they share, when
    /// text knockout makes that object one element, but not past a glyph that is an element of its own.
    #[test]
    fn a_stroke_is_matched_to_a_fill_of_its_operator_or_of_its_text_object() {
        let of = |operator, object, stroke| {
            let mut g = glyph_of(operator, 0.0, stroke);
            g.text = GlyphText { operator, object, ..GlyphText::default() };
            g
        };
        let stroke = |operator, object| of(operator, object, Some(StrokeProps::default()));
        let mut kept = KeptGlyphs::default();
        kept.start(of(1, Some(7), None), true);
        assert_eq!(kept.filled(&stroke(1, Some(7))), Some(0), "one operator");
        assert_eq!(kept.filled(&stroke(2, Some(7))), Some(0), "one text object");
        assert_eq!(kept.filled(&stroke(2, Some(8))), None, "another text object");
        assert_eq!(kept.filled(&stroke(2, None)), None, "text knockout is off for the stroke");
        let mut apart = glyph_of(3, 40.0, None);
        apart.text.apart = true;
        kept.start(apart, true);
        assert_eq!(kept.filled(&stroke(4, Some(7))), None, "a glyph of its own is between the two");
    }

    /// Where each glyph is an element of its own, the strokes of an operator go over one glyph each, also
    /// when it drew a glyph twice in one place, and none goes over a glyph of the operator before it.
    #[test]
    fn the_strokes_of_an_operator_go_over_a_glyph_each_with_text_knockout_off() {
        let glyph_off = |operator, x, stroke| {
            let mut g = glyph_of(operator, x, stroke);
            g.text.apart = true;
            g
        };
        let mut kept = KeptGlyphs::default();
        for (operator, shown) in [(1, &[0.0, 20.0, 0.0][..]), (2, &[0.0, 20.0][..])] {
            for &x in shown {
                kept.start(glyph_off(operator, x, None), true);
            }
            for &x in shown {
                let g = glyph_off(operator, x, Some(StrokeProps::default()));
                let at = kept.filled_apart(&g).expect("a glyph filled there");
                kept.stroke_apart(at, g);
            }
            let left = shown.iter().filter_map(|&x| kept.filled_apart(&glyph_off(operator, x, Some(StrokeProps::default()))));
            assert_eq!(left.count(), 0, "each glyph has its stroke");
        }
        assert_eq!(starts(&kept), [0.0, 20.0, 0.0, 0.0, 20.0].map(|x| vec![(x, false), (x, true)]));
        assert_eq!(kept.filled_apart(&glyph_off(2, 40.0, Some(StrokeProps::default()))), None, "no glyph is filled there");
    }

    #[test]
    fn strokes_with_text_knockout_off_stay_apart_from_glyphs_that_another_operator_filled() {
        let mut kept = KeptGlyphs::default();
        kept.start(glyph_of(1, 0.0, None), true);
        kept.join(glyph_of(1, 20.0, None), false);
        assert_eq!(kept.elements.len(), 1);
        assert_eq!(kept.elements[0].runs.len(), 1);

        for x in [0.0, 20.0] {
            let mut stroke = glyph_of(2, x, Some(StrokeProps::default()));
            stroke.text.apart = true;
            assert_eq!(kept.filled_apart(&stroke), None);
        }
    }
}

#[cfg(test)]
mod stroke_outline_tests {
    use super::*;

    /// A dash pattern far finer than the path strokes it solid instead of cutting it into
    /// millions of pieces; one in reason dashes it.
    #[test]
    fn a_raw_zero_length_dash_declines_lossy_outline_expansion() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((0.0, 100.0));
        let props = StrokeProps { line_width: 8.0, line_cap: kurbo::Cap::Round, dash_array: [0.0, 8.0, 4.0, 8.0].into(), ..StrokeProps::default() };
        assert!(stroke_outline(&path, Affine::IDENTITY, &props, false).is_none());
    }
    #[test]
    fn a_dash_far_finer_than_the_path_strokes_solid() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((1000.0, 0.0));
        let props = |dash: f32| StrokeProps { line_width: 2.0, dash_array: [dash; 4].into(), ..StrokeProps::default() };
        let solid = stroke_outline(&path, Affine::IDENTITY, &props(1e-6), true).unwrap();
        assert!(solid.elements().len() < 20, "{} elements", solid.elements().len());
        let dashed = stroke_outline(&path, Affine::IDENTITY, &props(10.0), true).unwrap();
        assert!(dashed.elements().len() > 100, "dashed: {} elements", dashed.elements().len());
    }

    /// An outline has the file's own weight, also past the widest stroke a document takes, up to the
    /// widest an importer outlines.
    #[test]
    fn an_outline_has_the_files_weight() {
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((1000.0, 0.0));
        for (line_width, want) in [(8_000_000.0, 8_000_000.0), (1e18, 1e8)] {
            let props = StrokeProps { line_width, ..StrokeProps::default() };
            let height = kurbo::Shape::bounding_box(&stroke_outline(&line, Affine::IDENTITY, &props, true).unwrap()).height();
            assert!((height - want).abs() < 1.0, "{line_width}: {height}");
        }
    }

    /// The miter limit of an outline is kept in range, as a stroke's is: a limit the reader gives as
    /// infinite cuts the corner of a line 2 points wide that nearly turns back on itself, whose
    /// miter is 700 times as long as the line is wide.
    #[test]
    fn an_outlines_miter_limit_is_kept_in_range() {
        let mut corner = BezPath::new();
        corner.move_to((1000.0, 1000.0 / 700.0));
        corner.line_to((0.0, 0.0));
        corner.line_to((1000.0, -1000.0 / 700.0));
        let props = StrokeProps { line_width: 2.0, line_join: kurbo::Join::Miter, miter_limit: f32::INFINITY, ..StrokeProps::default() };
        let left = kurbo::Shape::bounding_box(&stroke_outline(&corner, Affine::IDENTITY, &props, true).unwrap()).x0;
        assert!((-2.0..=0.0).contains(&left), "{left}");
    }
}
