//! Text as editable point type: glyphs drawn one after another on the same baseline make one
//! point text object of their Unicode text, a run per font, size and paint (a gap wider than a
//! fifth of the smaller size beside it reads as a space; a glyph the file raised or lowered off the
//! baseline, text rise, is baseline shift). Each glyph stays where the file drew it: the kerning
//! and tracking the type takes put it there (#722). Where the font would join letters that the file draws
//! with a glyph each, ligatures are off ([`letters_apart`]). Fonts are named from the file's base font name (its
//! subset prefix dropped, the family matched against the fonts available); a font that isn't
//! available keeps its name. Where the file carries that font, its glyphs make a font kept with the
//! document ([`crate::import_fonts`]) that draws the type as the file did until its text is
//! edited ([`keep_file_fonts`]); otherwise the text shows in the fallback font until it is.
//!
//! Glyphs that the file sets vertically, one below another, make a column of vertical type. They can
//! have different sizes, and baseline shift keeps a glyph where the file set it beside the others.
//!
//! Glyphs each turned a little further along a curve (type set on a path: apps write each glyph
//! with its own placement) make one type-on-a-path object, its path through the glyphs' baseline.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape, Vec2};
use vectorcraft_color::Paint;
use vectorcraft_doc::{
    CharStyle, Dash, FileFont, FileFonts, LineCap, LineJoin, Node, NodeId, NodeKind, OrientedBox, ParaDirection, TextKind, TextObject, TextRun,
};
use vectorcraft_text::{FontMatch, PositionedGlyph, TextLayout, ligatures_suppressed_by};

use crate::import_fonts::FileProgram;
use crate::import_forms::{DrawnForm, forms_in_place, set_forms, unchecked_forms};
use crate::import_lines::EVEN_TRACKING;
use crate::import_reach::GlyphInk;
use crate::import_syllables;

/// One glyph's placement: its baseline origin, advance direction, size and horizontal scale.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Placement {
    pub origin: Point,
    /// Unit vector along the baseline.
    pub dir: Vec2,
    /// Font size in points (the em's height).
    pub size: f64,
    /// Width of the em ÷ its height, in percent.
    pub h_scale: f64,
    /// How far the em leans along the baseline per unit of its height (a text matrix with a
    /// shear: faux italic, or type slanted as a whole); 0 when it stands square on the baseline.
    pub slant: f64,
}

impl Placement {
    /// Where a glyph drawn with `m` (glyph space, 1000 units per em, y up → document) sits;
    /// `None` when it is mirrored, degenerate or not finite (those keep their outlines).
    pub fn of(m: Affine) -> Option<Self> {
        let origin = m * Point::ORIGIN;
        let ex = m * Point::new(1000.0, 0.0) - origin;
        let ey = m * Point::new(0.0, 1000.0) - origin;
        let w = ex.hypot();
        // Upright in y-down document space: x to the right of up.
        let upright = ex.cross(ey) < 0.0;
        if !(w.is_finite() && w > 0.01) {
            return None;
        }
        let dir = ex / w;
        // The em's height is across the baseline; what's left of `ey` along it is a slant.
        let up = Vec2::new(dir.y, -dir.x);
        let size = ey.dot(up);
        let slant = ey.dot(dir) / size;
        (origin.is_finite() && size.is_finite() && slant.is_finite() && size > 0.01 && size < 1e5 && upright).then_some(Self {
            origin,
            dir,
            size,
            h_scale: w / size * 100.0,
            slant,
        })
    }

    pub fn up(&self) -> Vec2 {
        Vec2::new(self.dir.y, -self.dir.x)
    }

    /// Is a glyph placed with `other` drawn where this one is, the same size, width, slant and
    /// direction (a stroke the reader draws over a glyph it filled has the very same placement;
    /// the tolerances only allow for rounding)?
    pub fn same_as(&self, other: &Placement) -> bool {
        (self.origin - other.origin).hypot() < self.size * 1e-3
            && (self.size - other.size).abs() <= self.size * 1e-3
            && (self.h_scale - other.h_scale).abs() < 0.05
            && (self.slant - other.slant).abs() < 1e-3
            && self.dir.dot(other.dir) > 1.0 - 1e-6
    }
}

/// A glyph set vertically (WMode 1: no horizontal advance, or the form its font has for vertical type)
/// and the top center of its em box: a column of them is vertical type.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Upright {
    pub top: Point,
    /// The horizontal advance and the depth of the vertical cell in points. A WMode 1 glyph has
    /// no horizontal advance and its cell is one em deep.
    pub advance: Option<Vec2>,
}

impl Upright {
    /// How far down the cell of a glyph of `size` points goes, to where the next one starts.
    fn depth(&self, size: f64) -> f64 {
        self.advance.map_or(size, |advance| advance.y)
    }
}

/// A stroke on type: its paint and width, and the cap, join, miter limit and dashes the file
/// strokes the glyphs with (#7741).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TypeStroke {
    pub paint: Paint,
    pub width: f64,
    pub cap: LineCap,
    pub join: LineJoin,
    pub miter_limit: f64,
    /// `None`: a solid stroke.
    pub dash: Option<Dash>,
    /// The file's pen is a circle in the document: the matrix its line width is under (the CTM,
    /// without the text matrix) neither shears it nor stretches it one way.
    pub round_pen: bool,
    /// The opacity of a stroke over a glyph of an ActualText span, where it isn't the fill's
    /// ([`TextLine::split_strokes`]).
    pub opacity: Option<f32>,
}

/// Overlaps every other area but [`NOWHERE`].
const EVERYWHERE: Rect = Rect::new(f64::MIN, f64::MIN, f64::MAX, f64::MAX);

/// Overlaps no other area, and is nothing in a union.
const NOWHERE: Rect = Rect::new(f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);

/// Round every page, with room to be made larger or turned.
const PAST_ANY_PAGE: Rect = Rect::new(-1e9, -1e9, 1e9, 1e9);

impl TypeStroke {
    /// How far the stroke of glyphs whose ink is `ink` may reach (document space): around it, half the
    /// stroke's width, times the miter limit where its corners are mitered. [`EVERYWHERE`] when the pen
    /// isn't [round](Self::round_pen), [`NOWHERE`] for glyphs without ink.
    fn reach(&self, ink: Rect) -> Rect {
        if ink == NOWHERE {
            return NOWHERE;
        }
        if !self.round_pen {
            return EVERYWHERE;
        }
        self.reach_on_type(ink)
    }

    /// How far the stroke of type whose ink is `ink` may reach as the document draws it: with one
    /// width in every direction, whatever the file's pen.
    fn reach_on_type(&self, ink: Rect) -> Rect {
        // The corner of a square cap at the end of a dash is the farthest otherwise.
        let corner = if self.join == LineJoin::Miter { self.miter_limit.max(std::f64::consts::SQRT_2) } else { std::f64::consts::SQRT_2 };
        let around = self.width / 2.0 * corner;
        ink.inflate(around, around)
    }

    /// The most elements of the outline of a glyph whose stroke is outlined ([`ink`](Self::ink)).
    const MAX_INK_ELEMENTS: usize = 256;

    /// What the stroke of a glyph paints whose outline is `glyph` (document space), of type drawn
    /// through `xf`: anything within its [reach](Self::reach) where its own outline isn't known, or the
    /// caps of its dashes may stick out of it. Other dashed strokes count as solid. Slanted type slants
    /// its stroke too, which then reaches farther.
    fn ink(&self, glyph: &BezPath, xf: Affine) -> GlyphInk {
        let [a, b, c, d, ..] = xf.as_coeffs();
        let square = a.hypot(b).max(c.hypot(d)) * 1e-6;
        if (a - d).abs() > square || (b + c).abs() > square {
            let most = a.hypot(b).hypot(c.hypot(d));
            let slanted = Self { width: self.width * most, ..self.clone() };
            return GlyphInk::new(slanted.reach(glyph.bounding_box()), None);
        }
        let within = self.cap == LineCap::Butt || (self.cap == LineCap::Round && self.join == LineJoin::Round);
        let outlined = self.round_pen && (within || self.dash.is_none()) && glyph.elements().len() <= Self::MAX_INK_ELEMENTS;
        let outline = outlined.then(|| {
            let join = match self.join {
                LineJoin::Miter => kurbo::Join::Miter,
                LineJoin::Round => kurbo::Join::Round,
                LineJoin::Bevel => kurbo::Join::Bevel,
            };
            let width = self.width.min(vectorcraft_effects::stroke::MAX_IMPORT_OUTLINE_WIDTH);
            let style = kurbo::Stroke::new(width).with_join(join).with_miter_limit(self.miter_limit);
            vectorcraft_effects::stroke::expand(glyph, &style, 0.01)
        });
        GlyphInk::new(self.reach(glyph.bounding_box()), outline)
    }
}

/// What a run of type is drawn with: its font (cache key, family and style), size, horizontal
/// scale, fill and stroke.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Look {
    pub font: u128,
    pub family: String,
    pub style: String,
    /// The installed version of the font when it isn't the one family and style resolve to.
    pub version: Option<String>,
    pub size: f64,
    pub h_scale: f64,
    pub fill: Option<Paint>,
    pub stroke: Option<TypeStroke>,
    /// The fill, the stroke overprints.
    pub overprint_fill: bool,
    pub overprint_stroke: bool,
}

impl Look {
    /// Take the family, style and version of `other` if it is in the same font of the file.
    pub fn take_face(&mut self, other: &Look) {
        if self.font == other.font {
            self.family.clone_from(&other.family);
            self.style.clone_from(&other.style);
            self.version.clone_from(&other.version);
        }
    }

    /// Can a glyph drawn with `other` join a run drawn with this? Only a run drawn alike: fill,
    /// stroke and overprints. A glyph filled only never joins a run whose glyphs were also stroked
    /// over: it takes a stroke only when one is drawn over it later
    /// ([`TextLine::stroke_filled`]), which then joins it to the run before if that is stroked
    /// alike (fill and stroke rendering draws each glyph twice), and a glyph filled only after
    /// one filled and stroked stays unstroked (#8300). Invisible text (neither fill nor stroke)
    /// joins only invisible text.
    pub fn takes(&self, other: &Look) -> bool {
        self.font == other.font
            && (self.size - other.size).abs() <= self.size * 0.01
            && (self.h_scale - other.h_scale).abs() < 0.5
            && self.fill == other.fill
            && self.overprint_fill == other.overprint_fill
            && self.stroke == other.stroke
            && self.overprint_stroke == other.overprint_stroke
    }

    /// The opacity of its stroke where that isn't the line's ([`TypeStroke::opacity`]).
    fn stroke_opacity(&self) -> Option<f32> {
        self.stroke.as_ref().and_then(|stroke| stroke.opacity)
    }

    fn style(&self) -> CharStyle {
        let default = CharStyle::default();
        let (stroke, stroke_width, stroke_cap, stroke_join, stroke_miter_limit, stroke_dash) = match self.stroke.clone() {
            Some(s) => (s.paint, s.width, s.cap, s.join, s.miter_limit, s.dash),
            None => (Paint::None, 0.0, default.stroke_cap, default.stroke_join, default.stroke_miter_limit, None),
        };
        CharStyle {
            font_family: self.family.clone(),
            font_style: self.style.clone(),
            font_version: self.version.clone(),
            size: round(self.size),
            h_scale: round(self.h_scale),
            fill: self.fill.clone().unwrap_or(Paint::None),
            stroke,
            stroke_width,
            stroke_cap,
            stroke_join,
            stroke_miter_limit,
            stroke_dash,
            overprint_fill: self.overprint_fill,
            overprint_stroke: self.overprint_stroke,
            ..default
        }
    }
}

/// A gap between adjacent glyphs on a line.
#[derive(Clone, Copy, Debug)]
struct Gap {
    /// Byte offset in the line's text of the glyph after the gap.
    at: usize,
    /// From the end of the glyph before to the start of the next (points).
    width: f64,
    /// The smaller of the two glyphs' sizes (points): a word gap beside a much larger glyph is
    /// narrow for the large size (#3623).
    em: f64,
    /// Along the line, not turned along a curve.
    on_line: bool,
}

/// The spacing a line's letters share (letter-spaced type), in ems: the gap a third of the way up
/// from the narrowest, of three or more along the line. Never below zero, and none at all past
/// half an em: glyphs set wider apart than that are words or columns, not tracked letters.
fn common_gap(gaps: &[Gap]) -> f64 {
    let mut widths: Vec<f64> = gaps.iter().filter(|g| g.on_line).map(|g| g.width / g.em).filter(|w| w.is_finite()).collect();
    if widths.len() < 3 {
        return 0.0;
    }
    let pivot = widths.len() / 3;
    let (_, common, _) = widths.select_nth_unstable_by(pivot, f64::total_cmp);
    if *common > 0.5 { 0.0 } else { common.max(0.0) }
}

impl Gap {
    /// A gap wider than a fifth of an em, past the spacing the line's letters share (`common`), reads
    /// as a space (one set at exactly a fifth still counts, whatever the rounding).
    fn reads_as_space(&self, common: f64) -> bool {
        self.width / self.em - common > 0.199
    }
}

/// The letter spacing (ems) of a line of `text` with these `gaps`, `drawn` when it draws spaces
/// between its words. It is read only in text left in the file's order.
fn letter_spacing(gaps: &[Gap], drawn: bool, text: &str) -> f64 {
    let common = if vectorcraft_text::logical_order(text).is_some() { 0.0 } else { common_gap(gaps) };
    // Evenly spaced glyphs alone could be letters set apart or words of one letter each: the
    // shared spacing is letter spacing only on a line that also shows where its words break,
    // with spaces it draws or with gaps wider than the rest.
    if drawn || gaps.iter().any(|gap| gap.reads_as_space(common)) { common } else { 0.0 }
}

/// What a glyph adds to its line.
#[derive(Clone, Copy, Debug)]
pub(crate) enum TextContent<'a> {
    /// The characters the glyph itself stands for.
    Mapped(&'a str),
    /// Replacement text in logical order, or the first part of it.
    Actual(&'a str),
    /// A later part of replacement text: no space is read from the gap before it, since the
    /// replacement holds its own.
    Divided(&'a str),
    /// No text: a glyph whose characters another glyph of its span took.
    Pen,
}

impl<'a> TextContent<'a> {
    fn text(self) -> &'a str {
        match self {
            Self::Mapped(text) | Self::Actual(text) | Self::Divided(text) => text,
            Self::Pen => "",
        }
    }

    fn authored(self) -> bool {
        !matches!(self, Self::Mapped(_))
    }

    /// Replacement text, which starts a run of its own.
    fn replaces(self) -> bool {
        matches!(self, Self::Actual(_) | Self::Divided(_))
    }

    /// A gap before the glyph may read as a space.
    fn reads_gap(self) -> bool {
        matches!(self, Self::Mapped(_) | Self::Actual(_))
    }
}

/// A line of type being gathered: runs of glyphs on one baseline.
#[derive(Clone)]
pub(crate) struct TextLine {
    /// The first glyph's placement.
    at: Placement,
    opacity: f32,
    /// Where the next glyph would start without spacing.
    next: Point,
    /// The last glyph's origin.
    last: Point,
    /// Where the last glyph that isn't a space ends.
    visible: Point,
    /// The last glyph added to horizontal type set [`visible`](Self::visible).
    sets_visible: bool,
    /// Where [`visible`](Self::visible) was before that glyph, if it has no text and no advance.
    visible_before: Option<Point>,
    /// The last glyph's baseline direction.
    last_dir: Vec2,
    /// The last glyph's size (points).
    last_size: f64,
    /// Each glyph's origin, indexed by its slot or pen.
    baseline: Vec<Point>,
    /// Indices of attached marks, whose origins are off the baseline.
    baseline_marks: Vec<usize>,
    /// Runs of glyphs drawn alike: their look, how far the file raised them off the line's
    /// baseline (points, up; text rise, `Ts`) or set them to the right of a column's center line,
    /// their text.
    runs: Vec<(Look, f64, String)>,
    /// Where the last glyph's text starts in the last run (bytes): a stroke over that glyph
    /// alone restyles only its text ([`stroke_last`](Self::stroke_last)).
    last_start: usize,
    /// The bytes of text the horizontal glyphs added to `runs` so far (counted as they come: a
    /// sum over the runs for each glyph is quadratic when every glyph is a run).
    text_bytes: usize,
    /// Where the file put each character of the runs' text, in order: the first character of each
    /// glyph has its glyph's [`Slot`]; a space read from a gap and the other characters of a
    /// glyph of several have none.
    slots: Vec<Option<Slot>>,
    /// Original ToUnicode text of a retained horizontal ligature, keyed by its glyph index.
    file_glyph_text: HashMap<usize, String>,
    /// The forms its glyphs draw their characters in ([`note_form`](Self::note_form)), in order: each with
    /// how many characters the line had before the first one of them. `None` where the line has no place for
    /// them ([`note_span_form`](Self::note_span_form)).
    forms: Vec<(Option<usize>, Arc<DrawnForm>)>,
    /// Where the last ActualText replacement added to the line starts in [`slots`](Self::slots)
    /// ([`place_actual`](Self::place_actual)).
    actual_slot: Option<usize>,
    /// First painted matches whose provisional slots came from blank or invisible glyphs.
    actual_starts: Vec<(usize, usize)>,
    /// Per character: authored logical order must survive visual-to-logical reconstruction.
    authored: Vec<bool>,
    /// The glyphs filled without a stroke, in drawing order, for a stroke drawn over them later
    /// ([`stroke_filled`](Self::stroke_filled)), those of an ActualText span among them.
    filled: Vec<Filled>,
    /// The strokes over those of ActualText spans that show something: the index of the glyph, and of
    /// the stroke's outline among those kept for the line ([`note_span_stroke`](Self::note_span_stroke)).
    span_strokes: Vec<(usize, usize)>,
    /// The glyphs of ActualText spans, and the others from the first of those on, in drawing order.
    pens: Vec<SpanPen>,
    /// How many of those spans were placed since the line started ([`start_span`](Self::start_span)).
    spans: usize,
    /// The last strokes over those glyphs that aren't at the line's opacity
    /// ([`note_stroke`](Self::note_stroke)).
    strokes_over: Vec<GlyphInk>,
    /// Those noted before them, some as boxes round more than one.
    strokes_before: Vec<GlyphInk>,
    /// The box round each of all those strokes, with the character of its glyph
    /// ([`Filled::character`]).
    stroke_inks: Vec<(usize, Rect)>,
    /// Whether there were any, also over a glyph that shows nothing.
    strokes_noted: bool,
    /// The first character of the first glyph with text of its own whose stroke, at the line's opacity, meets one
    /// of those: that stroke and the ones after it are noted too ([`note_raised`](Self::note_raised)). The
    /// [stroked glyphs that show nothing](Self::stroked_blanks) right before it count with it.
    raised: Option<usize>,
    /// How many characters the line had as each stroke noted so went over its last glyph.
    raised_ends: Vec<usize>,
    /// The characters of the glyphs stroked last, next to each other, that have text of their own and show
    /// nothing, while there is no [`raised`](Self::raised) one
    /// ([`note_blank_stroke`](Self::note_blank_stroke)).
    stroked_blanks: Option<std::ops::Range<usize>>,
    /// What the last of them paint where replacement text that its glyphs don't draw is laid out
    /// ([`laid_strokes`](Self::laid_strokes)). `None`: not told since the last stroke.
    laid_over: Option<LaidOver>,
    /// The strokes over some characters of another line: how many characters that line has before
    /// the first of them, without the spaces read from its gaps ([`LineStrokes::finish`]). `None` for
    /// a line with all the text of its own.
    over_from: Option<usize>,
    /// How many characters of a line whose strokes come off it, or of such strokes, end in a space its
    /// font draws, which isn't trimmed off the end ([`drawn_end`](Self::drawn_end)); 0 for others.
    drawn_to: usize,
    /// The opacities, other than the line's, of strokes over glyphs of an ActualText span that show
    /// nothing in the font of the line and hold none of its text: the line has none of these strokes.
    blank_strokes: Vec<f32>,
    /// The [`letter_spacing`] of that line, so that the same gaps read as spaces here.
    letter_spacing: Option<f64>,
    /// The first of [`filled`](Self::filled) a stroke may still be drawn over: a stroke matches
    /// glyphs in the order they were filled, and each at most once.
    stroked: usize,
    /// Glyphs stroked so far that are still to be restyled: a stroke pass over a word restyles it
    /// once, as a whole ([`flush_stroke`](Self::flush_stroke)).
    pending: Option<PendingStroke>,
    /// The last glyph's placement.
    last_at: Placement,
    /// The last glyph was drawn before a boundary of stroke passes ([`end_fills`](Self::end_fills)):
    /// no stroke drawn since goes over it, not even as the glyph just drawn
    /// ([`stroke_last`](Self::stroke_last)).
    last_closed: bool,
    /// The first glyph was set vertically ([`Upright`]).
    upright: Option<Upright>,
    /// The glyphs make a column (vertical type), each below the last.
    column: bool,
    /// Each glyph's ink box as drawn (document space), in drawing order; glyphs without ink are
    /// left out ([`TextLine::add_ink`]).
    pub ink: Vec<Rect>,
    /// The box round each glyph of `ink` along the baseline, where that is at an angle to the page's axes
    /// ([`turned_box`]).
    ink_turned: Vec<OrientedBox>,
    /// The area inside each glyph of `ink`.
    pub ink_areas: Vec<OutlineArea>,
    /// The last character of the line (its index) as each glyph of `ink` was added: the glyph's own,
    /// or for one with no text, the last of the replacement text it shares.
    ink_chars: Vec<usize>,
    /// Each run of replacement text on the line, against what its glyphs draw
    /// ([`note_span_glyph`](Self::note_span_glyph)).
    replaced: Vec<ReplacedRun>,
    /// The glyphs don't [draw](ReplacedRun::draws) all the text of one before the last of them.
    undrawn: bool,
    /// The gaps between adjacent glyphs that may read as spaces ([`finish`](Self::finish)
    /// decides).
    gaps: Vec<Gap>,
    /// The spaces the file draws between two glyphs that aren't spaces: their byte offset in the
    /// text before the spaces read from gaps go in, and the gaps on both sides of it plus its
    /// advance (points).
    drawn_spaces: Vec<(usize, f64)>,
    /// A space the file drew after a glyph that isn't one, until the next glyph comes: its byte
    /// offset, and the gap before it plus its advance (points).
    drawn_space: Option<(usize, f64)>,
    /// The strokes of its glyphs' outlines drawn between them, one per glyph with ink so far
    /// (written right after the line).
    pub held: Vec<Node>,
    /// A glyph of the line is drawn in a font the file carries for a family that isn't available
    /// ([`keep_file_fonts`]).
    pub file_font: bool,
    /// How many characters of whitespace the glyphs after the last one that shows something draw.
    end_spaces: usize,
    /// How many of [`end_spaces`](Self::end_spaces) are before [`visible`](Self::visible).
    visible_spaces: usize,
    /// The line's text ends in a part of an ActualText that another line or style goes on with.
    pub runs_on: bool,
    /// Whether this line holds Type 3 font glyphs.
    pub has_type3: bool,
    /// A glyph of the line differs from the one its font keeps for the same character ([`crate::import_fonts::FileFontGlyphs::conflicts`]).
    pub file_conflict: bool,
    /// The font programs of its glyphs with ink, including invisible glyphs and ones the kept font
    /// cannot draw ([`Self::note_file_glyph`]). Their licenses count when the line comes in as type
    /// or may become type on a second reading.
    pub programs: HashSet<FileProgram>,
    /// At least one glyph has both a paint operation and an outline.
    pub has_painted_ink: bool,
    /// Its glyphs are strokes over glyphs filled before them on another line, the fills or the
    /// strokes see-through ([`FillPass::stroke`]). The caller adds only such glyphs to it, and none
    /// to another line, so that the line has the text of the type it goes over.
    pub over_fill: bool,
    /// The number of the operator of the glyph added next, if that fills and strokes its glyphs
    /// ([`StrokeOver::operator`]).
    pub operator: Option<usize>,
    /// Its glyphs are strokes over glyphs of an ActualText span whose text no stroke has: it comes in
    /// as their outlines. The caller adds only such glyphs to it, and it takes no text, which would
    /// be drawn in their place.
    pub textless: bool,
    /// The outlines, by their index among those kept for the line, of the strokes over glyphs of an
    /// ActualText span whose text is on an earlier line, where that text doesn't show them.
    pub strokes_apart: Vec<usize>,
}

/// A run of replacement text: how far the glyphs of its ActualText span draw its own characters.
#[derive(Clone, Copy, Debug)]
struct ReplacedRun {
    /// Its index in [`TextLine::runs`] as it was added.
    run: usize,
    /// The index of its first character on the line.
    start: usize,
    /// Its text up to this byte offset is drawn by the glyphs so far.
    drawn: usize,
    /// How many characters that is.
    passed: usize,
    /// How many of its characters come before those that the glyph noted last draws; `None` when that
    /// draws none of them.
    last: Option<usize>,
    /// They drew no other character, whitespace aside.
    alike: bool,
    /// The whitespace they drew so far is the text's own, each character of it.
    spaces_alike: bool,
    /// The whitespace the glyph noted last draws, if it draws no other character.
    space: Option<char>,
    /// The whitespace the last such glyph with an outline draws, and its advance (points).
    inked_space: Option<(char, f64)>,
    /// Its text past this byte offset is whitespace.
    letters: usize,
}

impl ReplacedRun {
    /// Whether the glyphs draw all of its text, and no other, whitespace aside.
    fn draws(&self) -> bool {
        self.alike && self.drawn >= self.letters
    }
}

/// What the strokes over a line's replacement text paint ([`TextLine::laid_strokes`]), and the line they
/// were told for.
#[derive(Clone, Debug)]
struct LaidOver {
    /// How many glyphs and characters the line had: those after replacement text may space it otherwise.
    added: usize,
    /// How many replacements it had, and whether the glyphs of the last one draw its text.
    replaced: (usize, bool),
    strokes: Vec<GlyphInk>,
}

/// Where the file put a glyph and how many characters it shows. `advance` is the advance in
/// points for a single mapped horizontal character.
#[derive(Clone, Copy, Debug)]
struct Slot {
    glyph: usize,
    advance: Option<f64>,
    characters: usize,
}

/// A glyph filled without a stroke: its font and placement, and where its text is in the line's
/// runs (the run's index, the text's byte offset in it and its length) and in the line (`character`,
/// the index of the last character so far, as in `ink_chars`). A glyph of an ActualText span has
/// `actual`: `Some(true)` for a glyph whose run holds a part of the replacement text, `Some(false)`
/// for the glyphs after it, which add no text (`len` 0 for both), which `glyph` of the font it is, and
/// as `part` the index among the line's filled glyphs of the one with the part, if there is one.
/// `blank`: that glyph is one that shows nothing in the font of the line. `operator`: the number of the
/// operator that fills it, if that strokes it too ([`StrokeOver::operator`]).
#[derive(Clone, Copy, Debug)]
struct Filled {
    font: u128,
    at: Placement,
    run: usize,
    start: usize,
    len: usize,
    character: usize,
    actual: Option<bool>,
    glyph: SpanGlyphId,
    blank: bool,
    part: Option<usize>,
    operator: Option<usize>,
}

impl Filled {
    /// Which glyph of its font it is, for one of an ActualText span.
    fn span_glyph(&self) -> Option<SpanGlyphId> {
        self.actual.map(|_| self.glyph)
    }
}

/// Which glyph of its font a glyph of an ActualText span is: a span's replacement text doesn't tell
/// one of its glyphs from another. None for a glyph of a Type 3 font.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SpanGlyphId(pub Option<u32>);

/// The text a glyph on a line has.
#[derive(Clone, Copy, Debug)]
enum PenText {
    /// The characters it stands for ([`TextContent::Mapped`]).
    Mapped,
    /// Replacement text, or the first part of it ([`TextContent::Actual`]).
    Actual,
    /// A later part of replacement text ([`TextContent::Divided`]).
    Divided,
}

/// A glyph of an ActualText span on a line, or one after it, as it was added.
#[derive(Clone, Copy, Debug)]
struct SpanPen {
    /// Its span, or the last one before it, by how many were placed on the line before that
    /// ([`TextLine::start_span`]).
    span: usize,
    /// Its index in the line's baseline.
    glyph: usize,
    /// How many characters the line had before it.
    before: usize,
    /// How many bytes of text it has, and which text that is; `None` for one without text.
    part: Option<(usize, PenText)>,
    at: Placement,
    /// How far the next glyph of a horizontal line is (points).
    advance: f64,
    /// Where it is in a vertical column, if it is set in one.
    top: Option<Upright>,
    /// The characters of whitespace it draws, if it shows nothing ([`TextLine::note_spaces`]).
    spaces: Option<usize>,
    /// Its index in the line's ink.
    ink: Option<usize>,
}

/// A line of the strokes over some glyphs of another ([`TextLine::stroked_piece`]).
struct Piece {
    line: TextLine,
    /// How many characters the other line has before the first one of this.
    from: usize,
    /// The index each glyph of the baseline has on the other line, in order.
    glyphs: Vec<usize>,
}

impl Piece {
    /// Add the glyph `pen` of line `of`, with `content`, stroked as `look` at `opacity`. `false`: the
    /// line doesn't take it.
    fn push(&mut self, of: &TextLine, look: &Look, opacity: f32, pen: &SpanPen, content: TextContent<'_>) -> bool {
        let taken = match pen.top {
            Some(top) => self.line.push_upright_content(look, pen.at, opacity, top, content),
            None => self.line.push_content(look, pen.at, opacity, pen.advance, content),
        };
        if !taken {
            return false;
        }
        // A column takes a wider step than one glyph set vertically does.
        self.line.column = of.column;
        // The first glyph with text places the line, whatever came before it.
        if self.line.baseline.len() == 1 {
            self.glyphs.clear();
            self.from = pen.before;
        }
        self.glyphs.push(pen.glyph);
        self.line.note_spaces(pen.spaces);
        if let Some(i) = pen.ink
            && let Some((ink, area)) = of.ink.get(i).zip(of.ink_areas.get(i))
        {
            self.line.ink.push(*ink);
            self.line.ink_turned.extend(of.turned_ink().get(i));
            self.line.ink_areas.push(area.clone());
            self.line.ink_chars.push(self.line.authored.len().saturating_sub(1));
        }
        true
    }

    /// The line, with each character where line `of` has it.
    fn placed_as(mut self, of: &TextLine) -> TextLine {
        let glyph = |glyph: usize| self.glyphs.binary_search(&glyph).ok();
        for (slot, placed) in self.line.slots.iter_mut().zip(of.slots.iter().skip(self.from)) {
            *slot = placed.and_then(|slot| Some(Slot { glyph: glyph(slot.glyph)?, ..slot }));
        }
        let to = self.from.saturating_add(self.line.slots.len());
        let first = of.actual_starts.partition_point(|(index, _)| *index < self.from);
        let starts = of.actual_starts.iter().skip(first).take_while(|(index, _)| *index < to);
        self.line.actual_starts = starts.filter_map(|&(index, at)| Some((index.saturating_sub(self.from), glyph(at)?))).collect();
        let forms = of.forms.iter().filter_map(|(before, form)| Some(((*before)?, form))).filter(|(before, _)| (self.from..to).contains(before));
        self.line.forms = forms.map(|(before, form)| (Some(before.saturating_sub(self.from)), form.clone())).collect();
        (self.line.file_font, self.line.has_type3) = (of.file_font, of.has_type3);
        self.line.over_from = Some(self.from);
        self.line.drawn_to = self.line.drawn_end();
        self.line
    }
}

/// Whether a fill and a stroke at opacities `a` and `b` are drawn at one opacity.
pub(crate) fn same_opacity(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.001
}

/// A stroke drawn over a glyph filled before it, as it is matched to that glyph ([`TextLine::fills_at`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct StrokeOver<'a> {
    pub font: u128,
    pub at: Placement,
    pub opacity: f32,
    pub text: &'a str,
    /// Which glyph it is over, if it is one of an ActualText span.
    pub actual: Option<SpanGlyphId>,
    /// The number of its operator, if that fills its glyphs too: the stroke goes over one of those alone.
    /// `None` too for a glyph of an ActualText span, which leaves out a glyph drawn just as one before it at
    /// its place, whichever operator draws it.
    pub operator: Option<usize>,
}

impl StrokeOver<'_> {
    /// Whether it may be drawn over a glyph `fill` filled (its font, placement, which glyph it is if it is
    /// one of an ActualText span, and its text) by `operator`, on a line that is `opaque` or not.
    fn may_stroke(&self, fill: (u128, Placement, Option<SpanGlyphId>, Option<&str>), operator: Option<usize>, opaque: bool) -> bool {
        let (font, at, actual, text) = fill;
        if self.operator.is_some() && self.operator != operator {
            return false;
        }
        if self.actual.is_some() {
            let same = |a: f64, b: f64| a.to_bits() == b.to_bits();
            return actual == self.actual
                && font == self.font
                && same(at.origin.x, self.at.origin.x)
                && same(at.origin.y, self.at.origin.y)
                && at.same_as(&self.at);
        }
        actual.is_none() && self.opacity >= 0.999 && opaque && font == self.font && at.same_as(&self.at) && text == Some(self.text)
    }
}

/// The glyphs a stroke could still go over on lines of type finished before their stroke pass
/// could end: lines beyond the most a fill pass keeps for its stroke pass. A stroke of an operator that
/// fills its glyphs too is over one of them when they are of that operator. One of an operator that only
/// strokes is matched to a glyph by its font, place and text, so the first stroke of a stroke pass over
/// such a line, over a glyph finished so, may match one of the glyphs kept instead. The
/// first [`MAX_LOST_FILLS`](Self::MAX_LOST_FILLS) are kept, those finished first: a stroke pass
/// starts over the first glyph of the operator that filled it, which is among them unless more glyphs
/// than that were finished so before the operator, since the last stroke or anything else drawn
/// (#8549). A stroke over a glyph not kept matches none; where the first glyph isn't kept and is drawn
/// again where it was drawn, the first stroke may be matched to the copy, as well as it can be, not
/// exactly.
#[derive(Clone, Debug, Default)]
pub(crate) struct LostFills {
    fills: Vec<LostFill>,
    /// The last operator that fills and strokes among those that filled the glyphs, the ones not kept
    /// too. The strokes of one before it are drawn before its fills.
    operator: Option<usize>,
}

/// A glyph of [`LostFills`].
#[derive(Clone, Debug)]
struct LostFill {
    font: u128,
    at: Placement,
    /// Which glyph it is, if it is one of an ActualText span.
    actual: Option<SpanGlyphId>,
    text: Option<String>,
    /// Its line is opaque.
    opaque: bool,
}

impl LostFills {
    /// The most glyphs kept, for bounded work and memory on hostile input: those after them
    /// are not kept.
    pub const MAX_LOST_FILLS: usize = 4096;

    /// Add the glyphs `line` filled that a stroke may still go over, while there is room.
    pub fn add(&mut self, line: &TextLine) {
        let opaque = line.opacity >= 0.999;
        let filled = line.filled.get(line.stroked..).unwrap_or_default();
        self.operator = filled.iter().rev().find_map(|g| g.operator).or(self.operator);
        for g in filled {
            if self.fills.len() >= Self::MAX_LOST_FILLS {
                return;
            }
            self.fills.push(LostFill { font: g.font, at: g.at, actual: g.span_glyph(), text: line.glyph_text(g).map(str::to_string), opaque });
        }
    }

    /// Whether `stroke` may be drawn over one of the glyphs ([`TextLine::fills_at`]). It is where its
    /// operator filled some of them: their stroke pass starts over the first.
    pub fn may_stroke(&self, stroke: StrokeOver<'_>) -> bool {
        if stroke.operator.is_some() {
            return stroke.operator == self.operator;
        }
        self.fills.iter().any(|g| stroke.may_stroke((g.font, g.at, g.actual, g.text.as_deref()), None, g.opaque))
    }
}

/// The glyphs filled since the last stroke on type, in drawing order, on lines finished or open: a
/// stroke over one of them where the fill or the stroke is see-through can't join it on its line
/// ([`TextLine::stroke_filled`]), and goes on a line of strokes over fills
/// ([`TextLine::over_fill`]) that takes no other glyph. A stroke pass draws the glyphs of its fill
/// pass in order, so each stroke is matched to the glyphs after the one matched last.
#[derive(Clone, Debug, Default)]
pub(crate) struct FillPass {
    /// Each glyph's font, placement, opacity and text.
    fills: Vec<(u128, Placement, f32, String)>,
    /// The operator for a dedicated fill-and-stroke pass, if it has one.
    operator: Option<usize>,
    /// The first glyph the next stroke may be drawn over.
    next: usize,
    /// A stroke was drawn since the glyphs were filled: the next fill starts another pass.
    stroked: bool,
}

impl FillPass {
    /// The most glyphs kept, for bounded memory: past them the pass starts over.
    const MAX_FILLS: usize = 1 << 16;

    /// Forget the glyphs: something else is drawn over them.
    pub fn clear(&mut self) {
        self.fills.clear();
        self.operator = None;
        (self.next, self.stroked) = (0, false);
    }

    /// Note glyph `text` filled in `font` at `at` at `opacity`.
    pub fn fill(&mut self, operator: Option<usize>, font: u128, at: Placement, opacity: f32, text: &str) {
        if self.stroked || self.fills.len() >= Self::MAX_FILLS || operator.is_some_and(|op| Some(op) != self.operator) {
            self.clear();
        }
        self.operator = operator;
        self.fills.push((font, at, opacity, text.to_string()));
    }

    /// Whether glyph `text` stroked in `font` at `at` at `opacity` goes over one of the glyphs
    /// with the same text, either of the two see-through. A stroke over none of them is type of
    /// its own: no later stroke goes back over them.
    pub fn stroke(&mut self, operator: Option<usize>, font: u128, at: Placement, opacity: f32, text: &str) -> bool {
        if operator.is_some_and(|op| Some(op) != self.operator) {
            return false;
        }
        self.stroked = true;
        let rest = self.fills.get(self.next..).unwrap_or_default();
        let over = rest.iter().position(|(f, a, _, t)| *f == font && a.same_as(&at) && t == text);
        let Some((i, fill)) = over.and_then(|i| Some((i, rest.get(i)?.2))) else {
            self.clear();
            return false;
        };
        self.next = self.next.saturating_add(i).saturating_add(1);
        opacity < 0.999 || fill < 0.999
    }
}

/// Glyphs next to each other in one run that a stroke is drawn over, not yet restyled
/// ([`TextLine::stroke_filled`]): the run's index, the text's byte range in it, and the stroke.
#[derive(Clone, Debug)]
struct PendingStroke {
    run: usize,
    start: usize,
    end: usize,
    stroke: TypeStroke,
    overprint: bool,
}

/// What an outline encloses, each of its parts closed.
#[derive(Clone, Debug)]
pub(crate) struct OutlineArea {
    /// The area of its parts, one that turns the other way (a counter) taken off.
    net: f64,
    /// The area of each of its parts, whichever way it turns, the smallest first.
    parts: Vec<f64>,
}

impl OutlineArea {
    pub fn of(path: &BezPath) -> Self {
        let area = |part: &[PathEl]| {
            let mut part: BezPath = part.iter().copied().collect();
            part.close_path();
            part.area()
        };
        let parts = path.elements().chunk_by(|_, next| !matches!(next, PathEl::MoveTo(_))).filter(|part| part.len() > 1);
        let mut parts: Vec<f64> = parts.map(area).collect();
        let net = parts.iter().sum::<f64>().abs();
        parts.iter_mut().for_each(|part| *part = part.abs());
        parts.sort_by(f64::total_cmp);
        Self { net, parts }
    }
}

/// The box round `outline` along `dir`, a unit vector, when `dir` is at an angle to the page's axes: the
/// upright box round a glyph on such a baseline also takes in what is beside the glyph.
fn turned_box(outline: &BezPath, dir: Vec2) -> Option<OrientedBox> {
    if dir.x.abs().min(dir.y.abs()) < 1e-6 {
        return None;
    }
    let turned = OrientedBox { angle: -dir.atan2().to_degrees(), rect: Rect::ZERO };
    let mut along = outline.clone();
    along.apply_affine(turned.to_doc().inverse());
    Some(OrientedBox { rect: along.bounding_box(), ..turned })
}

/// Whether `path` is the outline of the glyph whose ink box is `ink` and whose area is `area`
/// ([`TextLine::add_ink`]), all in document space: another shape, such as a frame around the glyph
/// or a line across it, can have its box. The area may be off by what rounded coordinates make of
/// it, and be less where the file merges parts of the glyph that overlap, which `area` counts twice.
/// The parts of a stroked path may turn either way.
pub(crate) fn outlines_glyph(path: &BezPath, ink: Rect, area: &OutlineArea) -> bool {
    let b = path.bounding_box();
    let tol = 0.01 * (ink.width() + ink.height()) + 0.01;
    if ![(b.x0, ink.x0), (b.y0, ink.y0), (b.x1, ink.x1), (b.y1, ink.y1)].iter().all(|(a, c)| (a - c).abs() <= tol) {
        return false;
    }
    let rounding = 0.02 * (ink.area() + path.perimeter(0.1));
    let drawn = OutlineArea::of(path);
    (0.75 * area.net - rounding..=area.net + rounding).contains(&drawn.net)
        || (drawn.parts.len() == area.parts.len() && drawn.parts.iter().zip(&area.parts).all(|(a, b)| (a - b).abs() <= rounding))
}

/// What a finished line of type tells beyond its text object (see [`crate::import_lines`]).
#[derive(Clone, Debug, Default)]
pub(crate) struct LineFacts {
    /// Some characters are drawn in a different form from the file.
    pub lost_forms: bool,
    /// The forms of its characters that [`draws_forms`](crate::import_forms::draws_forms) has yet to look for, once
    /// the line is in its final order.
    pub unchecked_forms: Vec<Arc<DrawnForm>>,
    /// [`TextLine::ink`].
    pub ink: Vec<Rect>,
    /// The box of what its glyphs and the strokes over them paint, including strokes taken off the line
    /// ([`TextLine::split_strokes`]) and the ink of invisible glyphs (text rendering mode 3).
    /// Of a glyph within the page's crop box it may tell more.
    /// `None` for a line whose text isn't all [drawn by outlines](TextLine::outlines_draw_text), for
    /// slanted type whose strokes stay on its characters, and for a line without ink.
    pub painted: Option<Rect>,
    /// [`TextLine::turned_ink`].
    pub ink_turned: Vec<OrientedBox>,
    /// [`TextLine::undrawn_ink`].
    pub undrawn_ink: Vec<Rect>,
    /// [`TextLine::ink_areas`].
    pub ink_areas: Vec<OutlineArea>,
    /// Horizontal point type: it ended in a space (as a line an editor wrapped in a frame does), or
    /// it [runs on](Self::runs_on).
    pub wraps: bool,
    /// Point type: the next line, or the next piece of a column, goes on with the ActualText it ends
    /// in, which holds what is between them and has no line break there.
    pub runs_on: bool,
    /// Horizontal point type: how long the file set it, from its first glyph's origin to the end
    /// of its last glyph that isn't a space (points, along the baseline).
    pub length: f64,
    /// Set in a font the file carries for a family that isn't available: what its spacing is
    /// measured from, to measure it again once that font is kept ([`keep_file_fonts`]).
    pub respace: Option<Box<Spacing>>,
    /// Slanted type stroked with a pen that isn't round ([`TypeStroke::round_pen`]), as a sheared
    /// CTM slants both: only its characters' stroke, which leans with them, draws it. An object's
    /// own stroke has a round pen.
    pub leaning_pen: bool,
    /// Horizontal type in an available font with a character that may be drawn out of reading order:
    /// what its spacing is measured from, for [`in_reading_order`].
    pub as_drawn: Option<Box<Spacing>>,
    /// The text object (`BT` to `ET`) all its glyphs are of, by the same number as every other line
    /// of it on the page, where text knockout (`/TK`) is on: its glyphs replace each other where
    /// they overlap. `None`: they are of more than one, or text knockout is off.
    pub knockout_object: Option<usize>,
    /// What shows its glyphs, when text knockout is off for all of them: each glyph is an element of its
    /// own.
    pub apart: Option<ApartLine>,
    /// The numbers of the text-showing operators of its first and its last glyph, when all of its
    /// operators fill and stroke (text rendering modes 2 and 6).
    pub fill_stroke: Option<(usize, usize)>,
    /// Each of its operators that strokes fills its glyphs too, whatever the others do.
    pub strokes_own_fills: bool,
    /// How many characters the line has before each of the spaces read from its gaps, in order,
    /// without those spaces.
    pub read_spaces: Vec<usize>,
    /// Strokes taken off a line ([`TextLine::split_strokes`]): the type they are over.
    pub over: Option<NodeId>,
    /// Those over some characters of that line alone: how many characters it has before the first of
    /// them, without the spaces read from its gaps.
    pub over_from: Option<usize>,
}

/// The operators that show a line of type with text knockout off ([`LineFacts::apart`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ApartLine {
    /// The numbers of the text-showing operators of its first and its last glyph.
    pub first: usize,
    pub last: usize,
    /// This line has fills or strokes from an operator that puts the corresponding strokes or fills on another line.
    pub parted: bool,
}

/// The strokes taken off a line ([`TextLine::split_strokes`]).
#[derive(Default)]
pub(crate) struct LineStrokes {
    /// The strokes, each at the opacity of its line, and the layer they are on, the lowest first.
    lines: Vec<(usize, TextLine)>,
    /// The opacities of the strokes that are off the line: of each layer taken off, and of the strokes
    /// over glyphs that show nothing ([`TextLine::blank_strokes`]).
    opacities: Vec<f32>,
    /// They are over some characters of the line alone: the line with its strokes.
    of: Option<Box<(TextLine, StrokeLayers)>>,
}

/// The layers the strokes taken off a line are on, over it and over each other.
#[derive(Clone, Debug)]
struct StrokeLayers {
    /// The opacity of each, the lowest first.
    opacities: Vec<f32>,
    /// The one the stroke of each run of the line is on; `None` for a stroke that stays on the line.
    runs: Vec<Option<usize>>,
}

impl LineStrokes {
    /// The opacities of the strokes that are off the line. A stroke over spaces that show nothing has
    /// no line here, but is off the line too.
    pub fn opacities(&self) -> &[f32] {
        &self.opacities
    }

    /// Whether there are no separate stroke lines.
    pub(crate) fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The strokes, finished ([`TextLine::finish`]), over the line that came in as `t` and told
    /// `facts`. Those over some of its characters alone are set where it draws them
    /// ([`DrawnLine::place`]). Where one of them can't be, those of its layer are one object with
    /// all the text of the line, which is set as the line is: each layer makes at most one.
    pub fn finish(self, t: &TextObject, facts: &LineFacts) -> Vec<(TextObject, f32, LineFacts)> {
        // Only type of a text object with text knockout on is compared by its undrawn ink.
        let compared = facts.knockout_object.is_some();
        let Some(of) = self.of else { return self.lines.into_iter().filter_map(|(_, line)| line.finish_told(compared)).collect() };
        let (of, layers) = *of;
        // The line knows which of its text the glyphs draw and where it is laid out, which its pieces don't.
        let undrawn = if compared { of.undrawn_text() } else { vec![] };
        let line = DrawnLine::of(t, facts);
        // The layer that is one object, and where the objects of the layer finished last start.
        let mut whole = None;
        let mut last = (None, 0);
        let mut finished: Vec<(TextObject, f32, LineFacts)> = vec![];
        for (layer, stroke) in self.lines {
            if whole == Some(layer) {
                continue;
            }
            if last.0 != Some(layer) {
                last = (Some(layer), finished.len());
            }
            let opacity = stroke.opacity;
            let Some(from) = stroke.over_from else {
                finished.extend(stroke.finish_told(compared));
                continue;
            };
            let to = stroke.runs.iter().fold(from, |to, (.., text)| to.saturating_add(text.chars().count()));
            let Some((mut stroke, _, mut told)) = stroke.finish() else { continue };
            if let Some(back) = line.place(&mut stroke, from) {
                if let Some(spacing) = &mut told.respace {
                    spacing.back = back;
                }
                told.over_from = Some(from);
                let first = undrawn.partition_point(|(chars, _)| chars.end <= from);
                told.undrawn_ink = undrawn.iter().skip(first).take_while(|(chars, _)| chars.start < to).map(|(_, ink)| *ink).collect();
                finished.push((stroke, opacity, told));
                continue;
            }
            finished.truncate(last.1);
            finished.extend(of.stroked_whole(&layers, layer).finish_told(compared));
            whole = Some(layer);
        }
        finished
    }
}

/// Where the type of a finished line draws its characters ([`LineStrokes::finish`]).
struct DrawnLine<'a> {
    t: &'a TextObject,
    chars: Vec<DrawnChar>,
    glyphs: Vec<DrawnGlyph>,
    /// [`LineFacts::read_spaces`].
    read_spaces: &'a [usize],
}

/// A glyph of a finished line: the byte offset of its first character, which glyph of which font it
/// is, and its origin in the type's own space.
#[derive(Clone, Copy, Debug)]
struct DrawnGlyph {
    byte: usize,
    id: (u32, u32),
    at: Point,
}

/// The glyphs `laid` out, in the order of their characters.
fn drawn_glyphs(laid: &TextLayout) -> Vec<DrawnGlyph> {
    let mut glyphs: Vec<DrawnGlyph> =
        laid.glyphs.iter().map(|g| DrawnGlyph { byte: g.byte, id: (g.font_id, g.gid), at: g.xf * Point::ORIGIN }).collect();
    glyphs.sort_by_key(|g| g.byte);
    glyphs
}

/// A character of a finished line: its byte offset in the text, and how it is spaced and raised.
#[derive(Clone, Copy, Debug)]
struct DrawnChar {
    byte: usize,
    c: char,
    tracking: f64,
    kerning: Option<f64>,
    shift: f64,
}

impl DrawnChar {
    fn style(&self, style: &CharStyle) -> CharStyle {
        CharStyle { tracking: self.tracking, kerning: self.kerning, baseline_shift: self.shift, ..style.clone() }
    }

    /// Is it spaced and raised as `style` is?
    fn is_set_as(&self, style: &CharStyle) -> bool {
        style.tracking == self.tracking && style.kerning == self.kerning && style.baseline_shift == self.shift
    }
}

impl<'a> DrawnLine<'a> {
    fn of(t: &'a TextObject, facts: &'a LineFacts) -> Self {
        let mut chars = vec![];
        let mut byte = 0usize;
        for run in &t.runs {
            let st = &run.style;
            for c in run.text.chars() {
                chars.push(DrawnChar { byte, c, tracking: st.tracking, kerning: st.kerning, shift: st.baseline_shift });
                byte = byte.saturating_add(c.len_utf8());
            }
        }
        let glyphs = drawn_glyphs(&vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t));
        Self { t, chars, glyphs, read_spaces: &facts.read_spaces }
    }

    /// Set `stroke`, whose first character is number `from` of the line, where the line draws its
    /// characters, spaced and raised as they are there. Returns the transform from where it was set
    /// before to its own space now. `None` when it doesn't draw the line's glyphs in their places:
    /// type on a path, text with a direction of its own, and characters that take another shape
    /// beside others (joined letters, a ligature).
    fn place(&self, stroke: &mut TextObject, from: usize) -> Option<Affine> {
        let point = |t: &TextObject| matches!(t.kind, TextKind::Point) && t.para.direction.is_none();
        if !point(self.t) || !point(stroke) || self.t.vertical != stroke.vertical {
            return None;
        }
        let start = from.saturating_add(self.read_spaces.partition_point(|at| *at <= from));
        let text = stroke.plain_text();
        let chars = self.chars.get(start..start.saturating_add(text.chars().count()))?;
        if !chars.iter().map(|drawn| drawn.c).eq(text.chars()) {
            return None;
        }
        let first = chars.first()?.byte;
        let after = |byte: usize| self.glyphs.partition_point(|g| g.byte < byte);
        let below = self.glyphs.get(after(first)..after(first.saturating_add(text.len())))?;
        let mut runs: Vec<TextRun> = Vec::with_capacity(stroke.runs.len());
        let mut line = chars.iter();
        for run in &stroke.runs {
            let mut started = false;
            for (c, drawn) in run.text.chars().zip(line.by_ref()) {
                match runs.last_mut() {
                    Some(last) if started && drawn.is_set_as(&last.style) => last.text.push(c),
                    _ => runs.push(TextRun { text: c.to_string(), style: drawn.style(&run.style), inline: None }),
                }
                started = true;
            }
        }
        stroke.runs = runs;
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), stroke);
        stroke.cached_bounds = Some(laid.bounds);
        let over = drawn_glyphs(&laid);
        let moved = below.first()?.at - over.first()?.at;
        let near = stroke.first_style().size.abs() * 1e-3;
        let alike =
            |(a, b): (&DrawnGlyph, &DrawnGlyph)| a.byte == b.byte.saturating_add(first) && a.id == b.id && (a.at - b.at - moved).hypot() <= near;
        if below.len() != over.len() || !below.iter().zip(&over).all(alike) {
            return None;
        }
        let before = std::mem::replace(&mut stroke.xf, self.t.xf * Affine::translate(moved));
        // Its gradients and patterns stay where they are on the page.
        let back = stroke.xf.inverse() * before;
        if !back.is_finite() {
            return None;
        }
        for run in &mut stroke.runs {
            run.style.transform_placed_paints(back);
        }
        Some(back)
    }
}

/// The most a glyph on a curve turns from the one before it (about 20°).
const CURVE_TURN_COS: f64 = 0.94;

/// How far above its origin the cell of a WMode 1 glyph starts, in ems: the default of a font's `DW2`
/// (ISO 32000-1 §9.7.4.3), and where layout starts the em box of a font without vertical metrics.
const EM_TOP: f64 = 0.88;

/// How far below the foot of the last cell of a column the cell of a glyph that goes on with it may start (in
/// ems). A cell that starts above that foot is at a distance below 0.
pub(crate) const COLUMN_GAP: std::ops::Range<f64> = -0.3..1.2;

/// A gap between two cells of a column that is longer than this (in ems) reads as a space.
pub(crate) const COLUMN_SPACE: f64 = 0.9;

/// Where a level line ends ([`TextLine::level_step`]).
#[derive(Clone, Copy)]
struct LevelEnd {
    /// The origin of its last glyph.
    last: Point,
    /// Where the next glyph starts when nothing spaces the two.
    next: Point,
    /// The direction of its last glyph.
    dir: Vec2,
}

/// How a glyph continues a level line ([`TextLine::level_step`]).
#[derive(Clone, Copy)]
struct LevelStep {
    /// From the end of the last glyph to the start of this one (points along the line).
    gap: f64,
    /// How far above the baseline this glyph is set (points). Zero on the baseline and on a curve.
    shift: f64,
    /// The glyph is on the straight line. Otherwise it is turned along a curve.
    on_line: bool,
}

/// How a glyph continues a column ([`TextLine::column_step`]).
#[derive(Clone, Copy)]
struct ColumnStep {
    /// From the foot of the last glyph's cell to the top of this one's (points down the column).
    gap: f64,
    /// How far to the right of the column's center line this glyph is set (points).
    shift: f64,
    /// Where the next glyph's origin is when nothing spaces the two and its cell starts as far above
    /// it as the first one's does.
    next: Point,
}

impl TextLine {
    pub fn new(at: Placement, opacity: f32) -> Self {
        Self {
            at,
            opacity,
            next: at.origin,
            last: at.origin,
            visible: at.origin,
            sets_visible: false,
            visible_before: None,
            last_dir: at.dir,
            last_size: at.size,
            baseline: vec![],
            baseline_marks: vec![],
            runs: vec![],
            last_start: 0,
            text_bytes: 0,
            slots: vec![],
            file_glyph_text: HashMap::new(),
            forms: vec![],
            actual_slot: None,
            actual_starts: vec![],
            authored: vec![],
            filled: vec![],
            span_strokes: vec![],
            pens: vec![],
            spans: 0,
            strokes_over: vec![],
            strokes_before: vec![],
            stroke_inks: vec![],
            strokes_noted: false,
            raised: None,
            raised_ends: vec![],
            stroked_blanks: None,
            laid_over: None,
            over_from: None,
            drawn_to: 0,
            blank_strokes: vec![],
            letter_spacing: None,
            stroked: 0,
            pending: None,
            last_at: at,
            last_closed: false,
            upright: None,
            column: false,
            ink: vec![],
            ink_turned: vec![],
            ink_areas: vec![],
            ink_chars: vec![],
            replaced: vec![],
            undrawn: false,
            gaps: vec![],
            drawn_spaces: vec![],
            drawn_space: None,
            held: vec![],
            file_font: false,
            end_spaces: 0,
            visible_spaces: 0,
            runs_on: false,
            has_type3: false,
            file_conflict: false,
            programs: HashSet::new(),
            has_painted_ink: false,
            over_fill: false,
            operator: None,
            textless: false,
            strokes_apart: vec![],
        }
    }

    /// A line that takes and refuses the glyphs drawn next as this one would
    /// ([`probe_glyph`](Self::probe_glyph)), without its text or what the glyphs before drew.
    pub fn probe(&self) -> Self {
        Self {
            next: self.next,
            last: self.last,
            visible: self.visible,
            last_dir: self.last_dir,
            last_size: self.last_size,
            baseline: self.baseline.last().copied().into_iter().collect(),
            runs: self.runs.last().map(|(look, shift, _)| (look.clone(), *shift, String::new())).into_iter().collect(),
            text_bytes: self.text_bytes,
            authored: self.authored.last().copied().into_iter().collect(),
            last_at: self.last_at,
            upright: self.upright,
            column: self.column,
            ..Self::new(self.at, self.opacity)
        }
    }

    /// Add a glyph of an ActualText span to a [`probe`](Self::probe): whether it is drawn unlike
    /// the glyphs before it (another look, or raised differently). `None`: it starts another line.
    /// A `blank` glyph, which shows no look, is never unlike them.
    pub fn probe_glyph(&mut self, look: &Look, at: Placement, opacity: f32, advance: f64, upright: Option<Upright>, blank: bool) -> Option<bool> {
        let before = self.runs.len();
        // The first character of a line that has none yet places the line.
        let content = if blank || !self.authored.is_empty() { TextContent::Pen } else { TextContent::Actual("x") };
        let taken = match upright {
            Some(upright) => self.push_upright_content(look, at, opacity, upright, content),
            None => self.push_content(look, at, opacity, advance, content),
        };
        let unlike = before > 0 && self.runs.len() > before;
        if unlike && blank {
            self.runs.pop();
        }
        taken.then_some(unlike && !blank)
    }

    /// The glyph just added draws the character at `index` (counted in characters) of the last
    /// ActualText replacement added to the line: that character is placed where the file put the
    /// glyph, as a mapped glyph's is, so spacing within the span (a `TJ` adjustment) is kept. Only
    /// horizontal type places its characters one by one: on a vertical line, which records no
    /// replacement start, this does nothing. The first match replaces the provisional slot if a
    /// blank or invisible glyph took the replacement before the first painted character.
    pub fn place_actual(&mut self, index: usize) {
        let (Some(start), Some(glyph)) = (self.actual_slot, self.baseline.len().checked_sub(1)) else { return };
        let Some(i) = start.checked_add(index) else { return };
        match self.slots.get_mut(i) {
            Some(slot @ None) => *slot = Some(Slot { glyph, advance: None, characters: 1 }),
            Some(Some(slot)) if slot.glyph != glyph => self.actual_starts.push((i, glyph)),
            _ => {}
        }
    }

    /// Use the first painted glyph's position on a straight line and return the advance before it.
    fn apply_actual_starts(&mut self) -> f64 {
        let mut advance = 0.0;
        for (index, glyph) in std::mem::take(&mut self.actual_starts) {
            if let Some(Some(slot)) = self.slots.get_mut(index) {
                if index == 0
                    && let (Some(before), Some(after)) = (self.baseline.get(slot.glyph), self.baseline.get(glyph))
                {
                    advance = (*after - *before).dot(self.at.dir);
                }
                slot.glyph = glyph;
            }
        }
        advance
    }

    /// Horizontal type whose characters are all read glyph by glyph from the font's mappings (none
    /// from the file's own ActualText).
    pub fn mapped(&self) -> bool {
        self.upright.is_none() && !self.column && !self.has_actual_text()
    }

    /// Record the program of a glyph with ink, and whether the glyph conflicts with its kept font
    /// or the characters it must draw.
    pub fn note_file_glyph(&mut self, program: FileProgram, outline: &BezPath, conflict: bool) {
        self.file_font = true;
        self.file_conflict |= conflict;
        if !outline.elements().is_empty() {
            self.programs.insert(program);
        }
    }

    pub fn remember_file_glyph_text(&mut self, text: String) {
        if text.chars().nth(1).is_some()
            && let Some(glyph) = self.baseline.len().checked_sub(1)
        {
            self.file_glyph_text.insert(glyph, text);
        }
    }

    /// Set the runs in the font of `look` in the face it names ([`Look::take_face`]), and make each form the one
    /// of that face with `take_form`.
    pub fn take_face(&mut self, look: &Look, take_form: impl Fn(&mut Arc<DrawnForm>)) {
        for (run, ..) in &mut self.runs {
            run.take_face(look);
        }
        for (_, form) in &mut self.forms {
            take_form(form);
        }
    }

    /// Whether the line holds any characters: without, its first one places it.
    pub fn has_text(&self) -> bool {
        !self.authored.is_empty()
    }

    /// Whether the line holds replacement characters from an ActualText span.
    pub fn has_actual_text(&self) -> bool {
        self.authored.contains(&true)
    }

    /// The glyph just added, if it is one of [`pens`](Self::pens).
    fn last_pen(&mut self) -> Option<&mut SpanPen> {
        let glyphs = self.baseline.len();
        self.pens.last_mut().filter(|pen| pen.glyph.saturating_add(1) == glyphs)
    }

    /// Note the ink of the glyph just added, whose `outline` is in document space.
    pub fn add_ink(&mut self, outline: &BezPath) {
        let index = self.ink.len();
        if let Some(pen) = self.last_pen() {
            pen.ink = Some(index);
        }
        self.ink.push(outline.bounding_box());
        self.ink_turned.extend(turned_box(outline, self.at.dir));
        self.ink_areas.push(OutlineArea::of(outline));
        self.ink_chars.push(self.authored.len().saturating_sub(1));
        let advance = (self.next - self.last).hypot();
        if let Some(replaced) = self.replaced.last_mut()
            && self.authored.last().copied().unwrap_or(false)
            && let Some(space) = replaced.space
        {
            replaced.inked_space = Some((space, advance));
        }
    }

    /// The box round each glyph of [`ink`](Self::ink) along the baseline of the line. None when the
    /// baseline is along one of the page's axes, or is a curve: the upright boxes tell then.
    fn turned_ink(&self) -> &[OrientedBox] {
        if self.curved() || self.ink_turned.len() != self.ink.len() { &[] } else { &self.ink_turned }
    }

    /// Note that the glyph of an ActualText span just added, with `text` of the replacement or none,
    /// `draws` these characters itself.
    pub fn note_span_glyph(&mut self, text: &str, draws: &str) {
        if !text.is_empty() {
            let start = self.authored.len().saturating_sub(text.chars().count());
            let run = self.runs.len().saturating_sub(1);
            self.undrawn |= self.replaced.last().is_some_and(|before| !before.draws());
            let letters = text.trim_end().len();
            let (drawn, passed, last) = (0, 0, None);
            let own = ReplacedRun { run, start, drawn, passed, last, alike: true, spaces_alike: true, space: None, inked_space: None, letters };
            self.replaced.push(own);
        } else if !self.authored.last().copied().unwrap_or(false) {
            return;
        }
        let Some(replaced) = self.replaced.last_mut() else { return };
        replaced.space = draws.chars().next().filter(|_| draws.trim().is_empty());
        replaced.last = None;
        if !replaced.alike {
            return;
        }
        let text = self.runs.get(replaced.run).map_or("", |(.., text)| text.as_str());
        let mut rest = text.get(replaced.drawn..).unwrap_or_default();
        let mut first = None;
        for c in draws.chars() {
            // A character that shows is drawn past whitespace no glyph drew.
            let next = if c.is_whitespace() { rest } else { rest.trim_start() };
            if let Some(after) = next.strip_prefix(c) {
                replaced.spaces_alike &= next.len() == rest.len();
                let skipped = rest.get(..rest.len().saturating_sub(next.len())).unwrap_or_default();
                let before = replaced.passed.saturating_add(skipped.chars().count());
                first.get_or_insert(before);
                replaced.passed = before.saturating_add(1);
                rest = after;
            } else if c.is_whitespace() {
                replaced.spaces_alike = false;
            } else {
                replaced.alike = false;
                break;
            }
        }
        replaced.drawn = text.len().saturating_sub(rest.len());
        replaced.last = first.filter(|_| replaced.alike);
    }

    /// Note that the glyph just added draws its characters in `form`.
    pub fn note_form(&mut self, form: Option<Arc<DrawnForm>>) {
        self.forms.extend(form.map(|form| (self.authored.len().checked_sub(form.characters()), form)));
    }

    /// [`note_form`](Self::note_form) for the glyph of an ActualText span that
    /// [`note_span_glyph`](Self::note_span_glyph) was told of. The line has a place for its characters where the
    /// replacement text has them.
    pub fn note_span_form(&mut self, form: Option<Arc<DrawnForm>>) {
        let replaced = self.replaced.last().filter(|_| self.authored.last() == Some(&true));
        let before = replaced.and_then(|replaced| Some(replaced.start.saturating_add(replaced.last?)));
        self.forms.extend(form.map(|form| (before, form)));
    }

    /// The paint the last glyph is filled with.
    pub fn last_fill(&self) -> Option<&Paint> {
        self.runs.last()?.0.fill.as_ref()
    }

    /// Adds a glyph in a vertical form if it continues this column or this level line
    /// ([`push_content`](Self::push_content)). It returns false if the glyph starts another line.
    pub fn push_upright(&mut self, look: &Look, at: Placement, opacity: f32, upright: Upright, text: &str) -> bool {
        let added = self.push_upright_content(look, at, opacity, upright, TextContent::Mapped(text));
        self.note_mapped(added, text);
        added
    }

    pub fn push_upright_content(&mut self, look: &Look, at: Placement, opacity: f32, upright: Upright, content: TextContent<'_>) -> bool {
        let pen = matches!(content, TextContent::Pen);
        if self.textless && !pen {
            return false;
        }
        self.flush_stroke();
        if let Some(advance) = upright.advance {
            self.level_first_glyph(at, opacity, pen);
            if self.upright.is_none() && !self.column && self.has_text() {
                return self.push_content(look, at, opacity, advance.x, content);
            }
        }
        let text = content.text();
        if !text.is_empty() && self.authored.is_empty() && self.upright.is_some() {
            // Suppressed vertical glyphs likewise provide no text anchor.
            self.at = at;
            self.opacity = opacity;
            self.runs.clear();
            self.baseline.clear();
            self.baseline_marks.clear();
            self.slots.clear();
            self.pens.clear();
            self.column = false;
        }
        let step = self.column_step(at, opacity, upright);
        let Some((last, last_shift, run)) = self.runs.last_mut() else {
            self.runs.push((look.clone(), 0.0, text.to_string()));
            self.last_start = 0;
            self.record_upright_glyph(look, at, upright, content);
            let next = at.origin - self.at.up() * upright.depth(at.size);
            (self.upright, self.next, self.last, self.last_at) = (Some(upright), next, at.origin, at);
            self.last_closed = false;
            return true;
        };
        let Some(ColumnStep { gap, shift, next }) = step else { return false };
        self.column = true;
        // Letter-spaced Japanese is common: a gap reads as a space only when a whole em of the smaller of
        // the two glyphs is left out (the tracking set in `finish` keeps narrower gaps).
        let em = self.last_at.size.min(at.size);
        if content.reads_gap() && gap > em * COLUMN_SPACE && !run.is_empty() && !run.ends_with(is_space) && !text.starts_with(is_space) {
            run.push(' ');
            self.slots.push(None);
            // The space is in the run of the glyph before it, whose stroke may be raised.
            let raised = self.raised_ends.last() == Some(&self.authored.len());
            self.authored.push(false);
            if raised {
                self.raised_ends.push(self.authored.len());
            }
        }
        if last.takes(look) && (*last_shift - shift).abs() < 1e-3 && (pen || (!content.replaces() && !self.authored.last().copied().unwrap_or(false)))
        {
            self.last_start = run.len();
            run.push_str(text);
        } else {
            self.runs.push((look.clone(), shift, text.to_string()));
            self.last_start = 0;
        }
        self.record_upright_glyph(look, at, upright, content);
        self.next = next;
        self.last = at.origin;
        self.last_at = at;
        self.last_closed = false;
        true
    }

    /// How a glyph at `at`, set vertically as `upright`, continues this column. `None`: it starts another
    /// line.
    fn column_step(&self, at: Placement, opacity: f32, upright: Upright) -> Option<ColumnStep> {
        let first = self.upright?;
        let size = self.at.size.max(at.size);
        let down = -self.at.up();
        // How much further down the cell of this glyph starts from its origin than the first one's does:
        // the cell of a smaller glyph starts nearer to it.
        let lower = ((upright.top - at.origin) - (first.top - self.at.origin)).dot(down);
        let gap = (at.origin - self.next).dot(down) + lower;
        let beside = (upright.top - first.top).dot(self.at.dir);
        // Only glyphs set vertically (WMode 1, or in a form for vertical type) come here, so a second one
        // below the first, where its cell ends or letter-spaced up to another em, makes a column.
        let follows = self.column || (gap > -size * 0.05 && gap < size);
        let in_column =
            follows && opacity == self.opacity && at.dir.dot(self.at.dir) > 0.9995 && beside.abs() < size * 0.6 && COLUMN_GAP.contains(&(gap / size));
        // Within a hair of the center line (rounding in the file) is on it.
        let shift = if beside.abs() > size * 0.01 { beside } else { 0.0 };
        let next = at.origin + down * (upright.depth(at.size) + lower);
        in_column.then_some(ColumnStep { gap, shift, next })
    }

    /// Records an upright glyph and the characters it represents in the column.
    fn record_upright_glyph(&mut self, look: &Look, at: Placement, top: Upright, content: TextContent<'_>) {
        self.record_filled(look, at, content);
        self.record_pen(at, 0.0, Some(top), content);
        let glyph = self.baseline.len();
        self.baseline.push(at.origin);
        let characters = content.text().chars().count();
        if characters != 0 {
            let slot = (!content.authored()).then_some(Slot { glyph, advance: None, characters });
            self.slots.push(slot);
            self.slots.extend(std::iter::repeat_n(None, characters - 1));
            self.authored.extend(std::iter::repeat_n(content.authored(), characters));
        }
    }

    /// Add glyph `text` drawn with `look` at `at` (advancing `advance` points) at `opacity` if
    /// it continues this line; `false`: it starts another.
    pub fn push(&mut self, look: &Look, at: Placement, opacity: f32, advance: f64, text: &str) -> bool {
        let added = self.push_content(look, at, opacity, advance, TextContent::Mapped(text));
        self.note_mapped(added, text);
        added
    }

    /// [`note_spaces`](Self::note_spaces) for a glyph that stands for `text` itself, if it was `added`.
    fn note_mapped(&mut self, added: bool, text: &str) {
        if added && !text.is_empty() {
            self.note_spaces(text.trim().is_empty().then(|| text.chars().count()));
        }
    }

    /// The glyph just added shows nothing and draws `spaces` characters of whitespace, or shows
    /// something (`None`).
    pub fn note_spaces(&mut self, spaces: Option<usize>) {
        if let Some(pen) = self.last_pen() {
            pen.spaces = spaces;
        }
        self.end_spaces = spaces.map_or(0, |n| self.end_spaces.saturating_add(n));
        if spaces.is_some()
            && let Some(before) = self.visible_before.take()
        {
            // Nothing is drawn there and the pen stays: the length ends where it did.
            self.visible = before;
        } else if self.sets_visible {
            self.visible_spaces = self.end_spaces;
        }
    }

    pub fn push_content(&mut self, look: &Look, at: Placement, opacity: f32, advance: f64, content: TextContent<'_>) -> bool {
        self.flush_stroke();
        let text = content.text();
        let pen = matches!(content, TextContent::Pen);
        self.level_first_glyph(at, opacity, pen);
        if self.column || self.upright.is_some() || (self.textless && !pen) {
            return false;
        }
        if !pen && self.text_bytes == 0 && !self.baseline.is_empty() {
            // A line containing only suppressed glyphs has no text anchor yet. Its first
            // real character starts at its own origin, including after a line flush. The strokes
            // of the suppressed glyphs still go over them (`filled`).
            self.at = at;
            self.opacity = opacity;
            self.next = at.origin;
            self.last = at.origin;
            self.last_dir = at.dir;
            self.last_size = at.size;
            self.baseline.clear();
            self.baseline_marks.clear();
            self.runs.clear();
            self.pens.clear();
        }
        let bytes = self.text_bytes;
        let glyph = self.baseline.len();
        let step = self.level_step(at, opacity, LevelEnd { last: self.last, next: self.next, dir: self.last_dir });
        if let Some((last, last_shift, run)) = self.runs.last_mut() {
            let Some(LevelStep { gap, shift, on_line }) = step else { return false };
            if content.reads_gap() && !run.is_empty() && !run.ends_with(is_space) && !text.starts_with(is_space) {
                self.gaps.push(Gap { at: bytes, width: gap, em: self.last_size.min(at.size), on_line });
            }
            // A space the file draws between two glyphs spans the gaps on both sides of it.
            let drawn = if pen { None } else { self.drawn_space.take() };
            if on_line && !pen {
                let mut chars = text.chars();
                if chars.next().is_some_and(is_space) && chars.next().is_none() && !run.ends_with(is_space) {
                    self.drawn_space = Some((bytes, gap + advance));
                } else if let Some((b, before)) = drawn.filter(|_| !text.starts_with(is_space)) {
                    self.drawn_spaces.push((b, before + gap));
                }
            }
            if last.takes(look)
                && (*last_shift - shift).abs() < 1e-3
                && (pen || (!content.replaces() && !self.authored.last().copied().unwrap_or(false)))
            {
                self.last_start = run.len();
                run.push_str(text);
            } else {
                self.runs.push((look.clone(), shift, text.to_string()));
                self.last_start = 0;
            }
        } else {
            self.runs.push((look.clone(), 0.0, text.to_string()));
            self.last_start = 0;
        }
        self.record_filled(look, at, content);
        self.record_pen(at, advance, None, content);
        self.text_bytes = self.text_bytes.saturating_add(text.len());
        if !pen {
            if content.replaces() {
                self.actual_slot = Some(self.slots.len());
            }
            let characters = text.chars().count();
            let one = characters == 1 && !content.authored();
            self.slots.push(Some(Slot { glyph, advance: one.then_some(advance), characters: if content.authored() { 1 } else { characters } }));
            self.slots.extend(std::iter::repeat_n(None, characters.saturating_sub(1)));
            self.authored.extend(text.chars().map(|_| content.authored()));
        }
        // Pen-only glyphs retain a baseline but no character slot: later text still points
        // to its own glyph, even after several suppressed glyphs or a style change.
        self.next = at.origin + at.dir * advance;
        self.visible_before = (pen && advance.abs() <= at.size * 1e-3).then_some(self.visible);
        self.sets_visible = pen || !text.trim().is_empty();
        if self.sets_visible {
            self.visible = self.next;
        }
        self.last = at.origin;
        self.last_at = at;
        self.last_closed = false;
        self.last_dir = at.dir;
        self.last_size = at.size;
        self.baseline.push(at.origin);
        true
    }

    /// How a glyph at `at` continues this level line, which ends at `end`. `None`: it starts another line.
    fn level_step(&self, at: Placement, opacity: f32, end: LevelEnd) -> Option<LevelStep> {
        let size = self.at.size.max(at.size);
        // How far the glyph sits above the line's baseline. The file raises a superscript or
        // lowers a subscript (text rise, `Ts`) with the glyphs turned exactly as the rest of
        // the line (`level`): it stays on the line, shifted off its baseline. Up to half an em
        // when it follows on from the glyph before (no wider gap than a space reads from):
        // further apart, it is type of its own (the next cell of a table's row, its baseline a
        // little higher).
        let above = (at.origin - self.at.origin).dot(self.at.up());
        let level = at.dir.dot(self.at.dir) > 1.0 - 1e-9 && !self.turned(end.dir);
        // Slanted type leans along the line as it rises. That is no part of the gap before the glyph:
        // the type's own slant draws it.
        let lean = if level { self.at.slant * (at.origin - end.last).dot(self.at.up()) } else { 0.0 };
        let gap = (at.origin - end.next).dot(end.dir) - lean;
        let alike = opacity == self.opacity && (at.slant - self.at.slant).abs() < 1e-3;
        let on_line = alike
            && at.dir.dot(self.at.dir) > 0.9995
            && (above.abs() < size * 0.15 || (level && above.abs() < size * 0.5 && gap <= size * 0.2))
            // Proportional widths close CJK marks up by up to half an em.
            && gap > -size * 0.6
            && gap < size * 3.0;
        // Or on a curve: turned a little from the glyph before it, and starting about where
        // that one ends.
        let turn = at.dir.dot(end.dir);
        let on_curve = alike && turn > CURVE_TURN_COS && turn < 0.99999 && (at.origin - end.next).hypot() < size * 0.6;
        // Within a hair of the baseline (rounding in the file) is on it; a glyph turned a
        // little (type on a path) sits on the curve, not shifted off it.
        let shift = if on_line && level && above.abs() > size * 0.01 { above } else { 0.0 };
        (on_line || on_curve).then_some(LevelStep { gap, shift, on_line })
    }

    /// Records a leading vertical form as horizontal when the next glyph continues a level line after it. A next
    /// glyph that is lower by 0.15 of the size or more, and half the size or more from the end of the first one,
    /// starts a line of its own.
    fn level_first_glyph(&mut self, at: Placement, opacity: f32, pen: bool) {
        let Some(advance) = self.upright.and_then(|upright| upright.advance) else { return };
        if self.column || self.baseline.len() != 1 || !self.has_text() || (self.textless && !pen) {
            return;
        }
        let end = self.at.origin + self.at.dir * advance.x;
        let Some(step) = self.level_step(at, opacity, LevelEnd { last: self.at.origin, next: end, dir: self.at.dir }) else { return };
        // In a column whose cells are shorter than half an em, the next glyph is as little below the first
        // one as a subscript is. A subscript is near the end of the first one.
        let size = self.at.size.max(at.size);
        if step.shift <= -size * 0.15 && (at.origin - end).hypot() >= size * 0.5 {
            return;
        }
        self.upright = None;
        self.next = end;
        self.visible = end;
        self.sets_visible = true;
        self.visible_before = None;
        self.visible_spaces = self.end_spaces;
        self.last_dir = self.at.dir;
        self.last_size = self.at.size;
        self.text_bytes = self.runs.iter().map(|(.., text)| text.len()).sum();
        if let Some(slot) = self.slots.first_mut() {
            if self.authored.first() == Some(&true) {
                self.actual_slot = Some(0);
                *slot = Some(Slot { glyph: 0, advance: None, characters: 1 });
            } else if let Some(slot) = slot {
                slot.advance = (slot.characters == 1).then_some(advance.x);
            }
        }
        if let Some(pen) = self.pens.first_mut() {
            pen.top = None;
            pen.advance = advance.x;
        }
    }

    /// Does a mark at `at` of the last letter of this line stay on it ([`push_mark`](Self::push_mark))? Not on
    /// a curve, and not where it is set another way than the line.
    pub fn takes_mark(&self, at: Placement, opacity: f32) -> bool {
        let size = self.at.size.max(at.size);
        let above = (at.origin - self.at.origin).dot(self.at.up()).abs();
        self.has_text()
            && !self.column
            && self.upright.is_none()
            && opacity == self.opacity
            && at.dir.dot(self.at.dir) > 1.0 - 1e-9
            && (at.slant - self.at.slant).abs() < 1e-3
            && above < size * 1.5
            && !self.curved()
    }

    /// Add a glyph without text or advance at `at` that is a mark of the letter before it, such as the dots
    /// of an Arabic letter that its font draws apart. The line goes on from where it was before it. `false`:
    /// it doesn't stay on the line ([`takes_mark`](Self::takes_mark)).
    pub fn push_mark(&mut self, look: &Look, at: Placement, opacity: f32) -> bool {
        self.flush_stroke();
        if !self.takes_mark(at, opacity) {
            return false;
        }
        if let Some((last, shift, _)) = self.runs.last()
            && !last.takes(look)
        {
            self.runs.push((look.clone(), *shift, String::new()));
            self.last_start = 0;
        }
        self.record_filled(look, at, TextContent::Pen);
        self.record_pen(at, 0.0, None, TextContent::Pen);
        self.visible_before = None;
        self.sets_visible = false;
        self.last_at = at;
        self.last_closed = false;
        self.baseline_marks.push(self.baseline.len());
        self.baseline.push(at.origin);
        true
    }

    /// Note glyph `content` just added to the last run, filled without a stroke, for a stroke
    /// drawn over it later: a glyph of an ActualText span too, whose text is a part of the
    /// replacement or none.
    fn record_filled(&mut self, look: &Look, at: Placement, content: TextContent<'_>) {
        if look.fill.is_none() || look.stroke.is_some() {
            return;
        }
        let (run, start) = (self.runs.len().saturating_sub(1), self.last_start);
        let (start, len, actual) = match content {
            TextContent::Mapped(text) if !text.is_empty() => (start, text.len(), None),
            TextContent::Mapped(_) => return,
            TextContent::Actual(_) | TextContent::Divided(_) => (0, 0, Some(true)),
            TextContent::Pen => (0, 0, Some(false)),
        };
        // Its characters are not on the line yet.
        let character = self.authored.len().saturating_add(content.text().chars().count()).saturating_sub(1);
        let part = match actual {
            Some(true) => Some(self.filled.len()),
            Some(false) => self.filled.last().and_then(|before| before.part),
            None => None,
        };
        let operator = self.operator.filter(|_| actual.is_none());
        let glyph = SpanGlyphId::default();
        self.filled.push(Filled { font: look.font, at, run, start, len, character, actual, glyph, blank: false, part, operator });
    }

    /// Note that a stroke goes over the glyph of an ActualText span at `index` of
    /// [`filled`](Self::filled), and has the outline at index `outline` of those kept for the line. Where
    /// the text of another glyph draws this one, gives the outline of the stroke on that text, if it has
    /// one yet.
    pub fn note_span_stroke(&mut self, index: usize, outline: usize) -> Option<Option<usize>> {
        self.span_strokes.push((index, outline));
        self.part_stroke(index)
    }

    /// The strokes over glyphs of ActualText spans that have no part of the replacement text, in the
    /// order drawn: the outline of each, and that of the stroke on the text that draws the glyph, if it
    /// has one ([`note_span_stroke`](Self::note_span_stroke)).
    pub fn strokes_by_type(&self) -> impl Iterator<Item = (usize, Option<usize>)> {
        self.span_strokes.iter().filter_map(|&(index, outline)| Some((outline, self.part_stroke(index)?)))
    }

    /// The outline of the stroke on the text that draws the glyph at `index` of [`filled`](Self::filled),
    /// if it has one. `None` for a glyph with text of its own, or that no text on the line draws.
    fn part_stroke(&self, index: usize) -> Option<Option<usize>> {
        let part = self.filled.get(index)?.part.filter(|part| *part != index)?;
        // Strokes go over the glyphs in the order those were filled.
        let stroke = self.span_strokes.binary_search_by_key(&part, |(index, _)| *index).ok();
        Some(stroke.and_then(|at| self.span_strokes.get(at)).map(|(_, outline)| *outline))
    }

    /// The glyph of an ActualText span just added, filled without a stroke, is `glyph` of its font, and
    /// is `blank` when it shows nothing.
    pub fn note_filled_glyph(&mut self, glyph: SpanGlyphId, blank: bool) {
        if let Some(filled) = self.filled.last_mut().filter(|filled| filled.actual.is_some()) {
            (filled.glyph, filled.blank) = (glyph, blank);
        }
    }

    /// The reader fills a whole Tj/TJ before replaying its glyphs as strokes. A replay
    /// must neither consume the replacement nor rewind the pen. Only the style of a glyph that took
    /// a part of the replacement belongs to it; suppressed glyphs have no text to restyle. The stroke
    /// goes over the next glyph of the span filled in `font`, a Type 3 one, at `at`, not stroked yet
    /// ([`stroke_filled_at`](Self::stroke_filled_at)).
    pub fn stroke_actual(&mut self, font: u128, at: Placement, opacity: f32, stroke: TypeStroke, overprint: bool) -> bool {
        let over = StrokeOver { font, at, opacity, text: "", actual: Some(SpanGlyphId(None)), operator: None };
        let Some(index) = self.next_filled(0, over) else { return false };
        self.stroke_filled_at(index, opacity, stroke, overprint)
    }

    /// Note glyph `content`, which the line takes next at `at` (advancing `advance` points, or in a
    /// column at `top`), for the strokes that come off the line
    /// ([`stroked_piece`](Self::stroked_piece)). None does before the first glyph of an ActualText
    /// span.
    fn record_pen(&mut self, at: Placement, advance: f64, top: Option<Upright>, content: TextContent<'_>) {
        let text = match content {
            TextContent::Mapped(_) => Some(PenText::Mapped),
            TextContent::Actual(_) => Some(PenText::Actual),
            TextContent::Divided(_) => Some(PenText::Divided),
            TextContent::Pen => None,
        };
        let part = text.map(|text| (content.text().len(), text)).filter(|(len, _)| *len > 0);
        if content.authored() || (part.is_some() && !self.pens.is_empty()) {
            let (span, glyph, before) = (self.spans, self.baseline.len(), self.slots.len());
            self.pens.push(SpanPen { span, glyph, before, part, at, advance, top, spaces: None, ink: None });
        }
    }

    /// The glyphs of another ActualText span come next.
    pub fn start_span(&mut self) {
        self.spans = self.spans.saturating_add(1);
    }

    /// The most layers [`split_strokes`](Self::split_strokes) makes of a line's strokes, for bounded
    /// work on hostile input: all the text of the line may be laid out for each.
    const MAX_SPLIT_STROKES: usize = 8;

    /// Take the strokes that have an opacity of their own ([`TypeStroke::opacity`]) off the line:
    /// layers over it, each at one opacity. One that goes over all the text of the line is a line of
    /// that text in the same places: [`crate::import_lines`] makes one object of the two where that
    /// looks the same. Any other has only the characters it goes over, a line for those next to each
    /// other ([`stroked_pieces`](Self::stroked_pieces)), where they can be set as this line is
    /// ([`LineStrokes::finish`]). See-through strokes of one layer that touch across characters
    /// without them are one object with all the text.
    ///
    /// Strokes that may touch stay in the order the file draws them: a stroke goes on the first layer
    /// at its opacity that isn't below a stroke it may reach ([`TypeStroke::reach`]). So does a stroke
    /// at the opacity of an opaque line that may reach one taken off before it, unless it would then
    /// cover what the line paints after it
    /// ([`strokes_clear_of_later_runs`](Self::strokes_clear_of_later_runs)). Strokes at one opacity
    /// that touch, with none at another between them, share a layer whatever the file's text knockout
    /// (`TK`), as other type at one opacity does.
    ///
    /// Of at most [`MAX_SPLIT_STROKES`](Self::MAX_SPLIT_STROKES) layers, one is kept for each opacity
    /// to come, so a stroke past the others goes on the last layer at its opacity whatever it touches.
    /// One at the line's opacity with no such layer, or at a further opacity, stays on the line, at the
    /// line's opacity.
    pub fn split_strokes(&mut self) -> LineStrokes {
        self.flush_stroke();
        let own = |(look, _, text): &(Look, f64, String)| look.stroke_opacity().filter(|_| !text.is_empty());
        // The first opacities the strokes have of their own.
        let mut opacities: Vec<f32> = vec![];
        for opacity in self.runs.iter().filter_map(own) {
            if opacities.len() < Self::MAX_SPLIT_STROKES && !opacities.contains(&opacity) {
                opacities.push(opacity);
            }
        }
        if opacities.is_empty() {
            return LineStrokes::default();
        }
        // Each layer taken off: its opacity and how far its strokes reach.
        let mut over: Vec<(f32, Rect)> = vec![];
        // The layer over the line that the stroke of each run goes on.
        let mut goes_on: Vec<Option<usize>> = Vec::with_capacity(self.runs.len());
        let inks = self.run_inks();
        let reaches: Vec<Rect> =
            self.runs.iter().zip(&inks).map(|((look, ..), ink)| look.stroke.as_ref().map_or(NOWHERE, |stroke| stroke.reach(*ink))).collect();
        let clear = self.strokes_clear_of_later_runs(&inks, &reaches);
        for ((run, reach), clear) in self.runs.iter().zip(reaches).zip(clear) {
            let own = own(run);
            let above = over.iter().rposition(|(_, all)| all.overlaps(reach));
            // A stroke at the line's opacity leaves it only to go over one taken off before it.
            if own.is_none() && !(clear && above.is_some()) {
                goes_on.push(None);
                continue;
            }
            let (opacity, from) = (own.unwrap_or(self.opacity), above.unwrap_or(0));
            let mut found = over.iter().skip(from).position(|(o, _)| *o == opacity).map(|i| from.saturating_add(i));
            if found.is_none() {
                let last = over.iter().rposition(|(o, _)| *o == opacity);
                let to_come = opacities.iter().filter(|o| !over.iter().any(|(p, _)| p == *o)).count();
                let left = Self::MAX_SPLIT_STROKES.saturating_sub(over.len());
                if left == 0 || ((last.is_some() || own.is_none()) && left <= to_come) {
                    found = last;
                } else {
                    found = Some(over.len());
                    over.push((opacity, reach));
                }
            }
            if let Some((_, all)) = found.and_then(|i| over.get_mut(i)) {
                *all = all.union(reach);
            }
            goes_on.push(found);
        }
        let layers = StrokeLayers { opacities: over.into_iter().map(|(opacity, _)| opacity).collect(), runs: goes_on };
        self.drawn_to = self.drawn_end();
        let runs = self.runs.iter().zip(&inks).zip(&layers.runs);
        let mut shown_on = runs.filter(|(((.., text), ink), _)| shows_stroke(text, **ink)).map(|(_, on)| *on);
        let first = shown_on.next().flatten();
        // A stroke that stays on the line shows at its opacity, also where one over a blank glyph has it.
        let stays = |opacity: f32| self.runs.iter().zip(&layers.runs).any(|(run, on)| on.is_none() && own(run) == Some(opacity));
        let blank = self.blank_strokes.iter().copied().filter(|&opacity| !stays(opacity));
        let opacities = layers.opacities.iter().copied().chain(blank).collect();
        let strokes = match first.filter(|_| shown_on.all(|on| on == first)) {
            Some(layer) => LineStrokes { lines: vec![(layer, self.stroked_whole(&layers, layer))], opacities, of: None },
            None => {
                let lines = self.stroked_pieces(&layers, &inks);
                LineStrokes { lines, opacities, of: Some(Box::new((self.clone(), layers.clone()))) }
            }
        };
        for ((look, ..), on) in self.runs.iter_mut().zip(&layers.runs) {
            if on.is_some() {
                (look.stroke, look.overprint_stroke) = (None, false);
            }
        }
        strokes
    }

    /// Whether the stroke of each run, at the line's opacity and `reaches` far, may go over the rest of
    /// the line: it reaches no glyph filled after it, whose runs' ink is `inks`, and no later stroke
    /// that stays on the line. None may on a see-through line, where the object's opacity makes a stroke
    /// replace the fill below it. The later glyphs with text of their own are clear of strokes noted by
    /// [`note_raised`](Self::note_raised): a later glyph covered by such a stroke starts another line,
    /// including a glyph of a Type 3 font.
    fn strokes_clear_of_later_runs(&self, inks: &[Rect], reaches: &[Rect]) -> Vec<bool> {
        let opaque = self.opacity >= 0.999;
        // What the runs after this one paint on the line, and what those of replacement text do and the
        // strokes that stay there.
        let (mut later, mut replaced) = (NOWHERE, NOWHERE);
        let runs = self.runs.iter().zip(self.raised_runs()).zip(inks.iter().zip(reaches));
        let clear = runs.rev().map(|(((look, ..), (own, raised)), (ink, reach))| {
            let stroked = look.stroke.as_ref().is_some_and(|stroke| stroke.opacity.is_none());
            let clear = opaque && stroked && !reach.overlaps(if raised { replaced } else { later });
            if look.fill.is_some() {
                later = later.union(*ink);
                if !own {
                    replaced = replaced.union(*ink);
                }
            }
            if stroked && !clear {
                (later, replaced) = (later.union(*reach), replaced.union(*reach));
            }
            clear
        });
        let mut clear: Vec<bool> = clear.collect();
        clear.reverse();
        clear
    }

    /// For each run, whether its glyphs have text of their own, and whether each of them has a stroke that
    /// [`note_raised`](Self::note_raised) noted before the glyphs after the run were added.
    fn raised_runs(&self) -> Vec<(bool, bool)> {
        let mut end = 0usize;
        let run = |(.., text): &(Look, f64, String)| {
            let start = end;
            end = end.saturating_add(text.chars().count());
            let own = self.authored.get(start..end).is_some_and(|authored| !authored.contains(&true));
            let first = self.raised.is_some_and(|first| first <= start);
            (own, own && first && self.raised_ends.binary_search(&end).is_ok())
        };
        self.runs.iter().map(run).collect()
    }

    /// The ink of each run's text (document space): [`EVERYWHERE`] for a run whose ink isn't known,
    /// [`NOWHERE`] for one of spaces, unless its font [draws them](draws_spaces). Replacement text
    /// has the ink of the file's glyphs only where they draw its characters: others, such as a `W` for
    /// an `i`, may be wider, and have the ink they are [laid out with](Self::laid_inks). Where a glyph
    /// drew a space with an outline, that goes for the spaces too, each of them: two spaces for one, in
    /// a font kept with the document, may have ink anywhere within the line's largest em, an advance and
    /// the glyphs' ink for each from there, and that of other spaces isn't known.
    fn run_inks(&self) -> Vec<Rect> {
        let undrawn = self.undrawn_runs();
        let mut inks = self.ink.iter().zip(&self.ink_chars).peekable();
        let mut replaced = self.replaced.iter().peekable();
        let mut end = 0usize;
        let mut laid: Option<Vec<Rect>> = None;
        // The largest em on the line: its tracking may come from there.
        let em = self.runs.iter().map(|(look, ..)| look.size.abs() * (look.h_scale.abs() / 100.0).max(1.0)).fold(0.0, f64::max);
        let run_ink = |(i, (look, _, text)): (usize, &(Look, f64, String))| {
            let replaces = !text.is_empty() && self.authored.get(end).copied().unwrap_or(false);
            end = end.saturating_add(text.chars().count());
            let mut ink: Option<Rect> = None;
            while let Some((glyph, _)) = inks.next_if(|(_, at)| **at < end) {
                ink = Some(ink.map_or(*glyph, |all| all.union(*glyph)));
            }
            let own = replaced.next_if(|run| run.start < end);
            let rest = |run: &ReplacedRun| text.get(run.drawn..).unwrap_or_default();
            let blank = text.chars().all(is_space);
            // Where the glyphs draw other spaces than the text has, or another number of them, and the font
            // draws those of the text, the glyphs' ink doesn't tell where they are.
            let spaces_drawn = own.is_some_and(|run| run.alike && run.spaces_alike && rest(run).is_empty());
            let inked_space = own.and_then(|run| run.inked_space);
            let mut around = 0.0;
            if replaces && !spaces_drawn && ink.is_some() && (blank || inked_space.is_some()) {
                let spaces: String = text.chars().filter(|c| c.is_whitespace()).collect();
                if draws_spaces(self.file_font, look, &spaces) {
                    // Another kind of space, or that of an installed font, may have ink of any size.
                    let kept = self.file_font && !vectorcraft_text::FontDb::global().overrides_file_font(&look.family, &look.style);
                    let same = inked_space.filter(|(space, _)| kept && spaces.chars().all(|c| c == *space));
                    let (Some(ink), Some((space, advance))) = (ink, same) else {
                        return EVERYWHERE;
                    };
                    around = spaces.matches(space).count() as f64 * (em + advance + ink.width().max(ink.height()));
                }
            }
            if blank {
                return ink.filter(|_| draws_spaces(self.file_font, look, text)).map_or(NOWHERE, |ink| ink.inflate(around, around));
            }
            if undrawn.get(i).copied().unwrap_or(false) {
                return laid.get_or_insert_with(|| self.laid_inks()).get(i).map_or(EVERYWHERE, |ink| ink.inflate(around, around));
            }
            ink.map_or(EVERYWHERE, |ink| ink.inflate(around, around))
        };
        self.runs.iter().enumerate().map(run_ink).collect()
    }

    /// The ink of each painted run of replacement text that the file's glyphs don't draw, as the type is
    /// [laid out](Self::laid_inks): [`PAST_ANY_PAGE`] where that isn't known.
    pub fn undrawn_ink(&self) -> Vec<Rect> {
        self.undrawn_text().into_iter().map(|(_, ink)| ink).collect()
    }

    /// [`Self::undrawn_ink`], each with the characters of the line that the run holds.
    fn undrawn_text(&self) -> Vec<(std::ops::Range<usize>, Rect)> {
        let painted = |look: &Look| look.fill.is_some() || look.stroke.is_some();
        let mut end = 0usize;
        let run = |(undrawn, (look, _, text)): (bool, &(Look, f64, String))| {
            let start = end;
            end = end.saturating_add(text.chars().count());
            (undrawn && painted(look) && !text.chars().all(is_space)).then_some(start..end)
        };
        let undrawn: Vec<Option<std::ops::Range<usize>>> = self.undrawn_runs().into_iter().zip(&self.runs).map(run).collect();
        if undrawn.iter().all(Option::is_none) {
            return vec![];
        }
        let laid = self.laid_inks();
        let ink = |i: usize| laid.get(i).copied().filter(|ink| *ink != EVERYWHERE).unwrap_or(PAST_ANY_PAGE);
        undrawn.into_iter().enumerate().filter_map(|(i, chars)| Some((chars?, ink(i)))).collect()
    }

    /// Whether glyphs with outlines draw all of the line's text, so that their ink is where the type
    /// paints: none is of a Type 3 font, and no run holds replacement text that they don't draw.
    pub fn outlines_draw_text(&self) -> bool {
        !self.has_type3 && !self.undrawn_runs().contains(&true)
    }

    /// Which runs hold replacement text that the file's glyphs don't draw.
    fn undrawn_runs(&self) -> Vec<bool> {
        let mut replaced = self.replaced.iter().peekable();
        let mut end = 0usize;
        let undrawn = |(.., text): &(Look, f64, String)| {
            let replaces = !text.is_empty() && self.authored.get(end).copied().unwrap_or(false);
            end = end.saturating_add(text.chars().count());
            let own = replaced.next_if(|run| run.start < end);
            replaces && !own.is_some_and(ReplacedRun::draws)
        };
        self.runs.iter().map(undrawn).collect()
    }

    /// How many characters the line has up to the last one with ink, where that one is a space its font
    /// [draws](draws_spaces), and 0 otherwise ([`drawn_to`](Self::drawn_to)).
    fn drawn_end(&self) -> usize {
        let Some(&last) = self.ink_chars.last() else { return 0 };
        let mut from = 0usize;
        for (look, _, text) in &self.runs {
            if let Some(c) = text.chars().nth(last.saturating_sub(from)) {
                let drawn = c.is_whitespace() && draws_spaces(self.file_font, look, c.encode_utf8(&mut [0; 4]));
                return if drawn { last.saturating_add(1) } else { 0 };
            }
            from = from.saturating_add(text.chars().count());
        }
        0
    }

    /// The ink of each run (document space) as the line's type is laid out, spacing included:
    /// [`EVERYWHERE`] for a run that lays out without ink. None where that isn't known: the font isn't
    /// kept with the document yet, or the type has the characters in another order.
    fn laid_inks(&self) -> Vec<Rect> {
        let mut inks = vec![NOWHERE; self.runs.len()];
        let known = self.each_laid_glyph(|run, outline, _| {
            if let Some(all) = inks.get_mut(run) {
                *all = all.union(outline.map_or(EVERYWHERE, Shape::bounding_box));
            }
        });
        if !known {
            return vec![];
        }
        inks.into_iter().map(|ink| if ink == NOWHERE { EVERYWHERE } else { ink }).collect()
    }

    /// Lay out the line's type, spacing included, and call `with` for each glyph that shows, with the
    /// run each character it stands for is of and its outline (document space; `None` for a picture or
    /// a glyph in colors), and the matrix the type is drawn through. `false` where the layout isn't
    /// known ([`laid_inks`](Self::laid_inks)).
    fn each_laid_glyph(&self, mut with: impl FnMut(usize, Option<&BezPath>, Affine)) -> bool {
        if self.file_font {
            return false;
        }
        let Some((t, ..)) = self.clone().finish() else { return false };
        let set = t.plain_text();
        if !shown(&set).eq(self.runs.iter().flat_map(|(.., text)| shown(text))) {
            return false;
        }
        // Where each character that shows is in the type (bytes), and which run of the line it is of:
        // the type's own runs are split and joined by its spacing.
        let of = self.runs.iter().enumerate().flat_map(|(i, (.., text))| shown(text).map(move |_| i));
        let chars: Vec<(usize, usize)> = set.char_indices().filter(|(_, c)| !c.is_whitespace()).map(|(byte, _)| byte).zip(of).collect();
        for g in &vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).glyphs {
            let outline = if g.image.is_some() || g.colour.is_some() {
                None
            } else if g.outline.elements().is_empty() {
                continue;
            } else {
                Some(t.xf * &g.outline)
            };
            let (from, to) = (g.byte, g.byte.saturating_add(g.len.max(1)));
            let first = chars.partition_point(|(byte, _)| *byte < from);
            for (_, run) in chars.iter().skip(first).take_while(|(byte, _)| *byte < to) {
                with(*run, outline.as_ref(), t.xf);
            }
        }
        true
    }

    /// What the strokes with an opacity of their own paint over replacement text that the file's glyphs
    /// don't draw, where the line's type is laid out: an `A` in place of an `i` is wider. Those of the
    /// last glyphs, as in [`note_stroke`](Self::note_stroke), with a box round the others, or one that
    /// may paint anywhere where the layout isn't known. None on a line that comes in as outlines, whose
    /// strokes are over the file's glyphs. The work comes off `pairs_left` too ([`GlyphInk::meets`]):
    /// without enough left, they may paint anywhere.
    fn laid_strokes(&self, pairs_left: &mut usize) -> Vec<GlyphInk> {
        /// What laying out a character and outlining its stroke counts as, in pairs of lines.
        const PAIRS_FOR_CHARACTER: usize = 1024;
        let undrawn = self.undrawn || self.replaced.last().is_some_and(|run| !run.draws());
        if !undrawn || self.file_conflict {
            return vec![];
        }
        let anywhere = || vec![GlyphInk::new(EVERYWHERE, None)];
        let Some(left) = pairs_left.checked_sub(self.runs.len().saturating_add(self.authored.len())) else {
            return anywhere();
        };
        *pairs_left = left;
        // One still to be restyled ([`pending`](Self::pending)) is at the line's opacity.
        let strokes: Vec<Option<&TypeStroke>> = self
            .runs
            .iter()
            .zip(self.undrawn_runs())
            .map(|((look, _, text), undrawn)| {
                let letters = undrawn && shown(text).next().is_some();
                look.stroke.as_ref().filter(|stroke| letters && stroke.opacity.is_some())
            })
            .collect();
        if strokes.iter().all(Option::is_none) {
            return vec![];
        }
        let Some(left) = pairs_left.checked_sub(self.authored.len().saturating_mul(PAIRS_FOR_CHARACTER)) else {
            return anywhere();
        };
        *pairs_left = left;
        let mut inks = vec![];
        // Whether each stroke is over a glyph.
        let mut shows: Vec<bool> = strokes.iter().map(Option::is_none).collect();
        let known = self.each_laid_glyph(|run, outline, xf| {
            if let Some(stroke) = strokes.get(run).copied().flatten() {
                inks.push(outline.map_or_else(|| GlyphInk::new(EVERYWHERE, None), |outline| stroke.ink(outline, xf)));
                if let Some(shows) = shows.get_mut(run) {
                    *shows = true;
                }
            }
        });
        if !known || shows.contains(&false) {
            return anywhere();
        }
        // One box round those before the last ones.
        let mut last = inks.split_off(inks.len().saturating_sub(Self::MAX_STROKES_OVER));
        let others = inks.iter().fold(NOWHERE, |all, ink: &GlyphInk| all.union(ink.bounds()));
        if others != NOWHERE {
            last.push(GlyphInk::new(others, None));
        }
        last
    }

    /// The line with its strokes on one `layer` alone ([`split_strokes`](Self::split_strokes)).
    fn stroked_whole(&self, layers: &StrokeLayers, layer: usize) -> Self {
        let mut line = self.clone();
        line.opacity = layers.opacities.get(layer).copied().unwrap_or(self.opacity);
        for ((look, ..), on) in line.runs.iter_mut().zip(&layers.runs) {
            (look.fill, look.overprint_fill) = (None, false);
            if *on != Some(layer) {
                (look.stroke, look.overprint_stroke) = (None, false);
            }
        }
        line
    }

    /// Which of `layers` are see-through and have strokes that touch though they aren't next to each
    /// other: objects of their own would show through each other there. `inks` is what each run paints
    /// ([`run_inks`](Self::run_inks)), with half the width of its stroke around it, and the strokes of
    /// its glyphs where their mitered corners reach farther ([`stroke_inks`](Self::stroke_inks)). The
    /// mitered stroke of replacement text that the glyphs don't draw counts as far as it may
    /// [reach](TypeStroke::reach_on_type). Where a run's ink isn't known, the strokes of its glyphs count
    /// alone, and those of replacement text the glyphs don't draw count as clear of the others.
    fn layers_that_touch(&self, layers: &StrokeLayers, inks: &[Rect]) -> Vec<bool> {
        let mut touch = vec![false; layers.opacities.len()];
        // What the strokes of each layer before this run paint.
        let mut all = vec![NOWHERE; layers.opacities.len()];
        let mut strokes = self.stroke_inks.iter().peekable();
        let mut end = 0usize;
        let mut painted = |look: &Look, text: &str, ink: Rect, undrawn: bool| {
            end = end.saturating_add(text.chars().count());
            let mut own = NOWHERE;
            while let Some((_, stroke)) = strokes.next_if(|(at, _)| *at < end) {
                own = own.union(*stroke);
            }
            match &look.stroke {
                Some(stroke) if ink != EVERYWHERE && ink != NOWHERE => {
                    let around = ink.inflate(stroke.width / 2.0, stroke.width / 2.0);
                    // The stroke of text the file's glyphs don't draw isn't over those glyphs, and where
                    // its corners are isn't known here.
                    match (undrawn, stroke.join) {
                        (true, LineJoin::Miter) => stroke.reach_on_type(ink),
                        (true, _) => around,
                        (false, _) => around.union(own),
                    }
                }
                Some(_) if ink == EVERYWHERE && !undrawn => own,
                _ => NOWHERE,
            }
        };
        let runs = self.runs.iter().zip(&layers.runs).zip(inks).zip(self.undrawn_runs());
        let runs = runs.map(|((((look, _, text), on), ink), undrawn)| (*on, painted(look, text, *ink, undrawn), text.is_empty()));
        let runs: Vec<(Option<usize>, Rect)> = runs.filter(|(.., empty)| !empty).map(|(on, paint, _)| (on, paint)).collect();
        for piece in runs.chunk_by(|a, b| a.0 == b.0) {
            let Some(layer) = piece.first().and_then(|(on, _)| *on) else { continue };
            let paint = piece.iter().fold(NOWHERE, |paint, (_, run)| paint.union(*run));
            if let (Some(touch), Some(all), Some(opacity)) = (touch.get_mut(layer), all.get_mut(layer), layers.opacities.get(layer)) {
                *touch |= *opacity < 0.999 && all.overlaps(paint);
                *all = all.union(paint);
            }
        }
        touch
    }

    /// The characters next to each other whose strokes are on the same one of `layers`, as lines of
    /// those characters and those strokes alone ([`split_strokes`](Self::split_strokes)), each with its
    /// layer, the lowest layer first. A layer whose strokes would show through each other so
    /// ([`layers_that_touch`](Self::layers_that_touch)) is one line with all the text. The work is in
    /// proportion to the length of the line. Whitespace that shows no stroke ([`shows_stroke`]) makes no
    /// line alone.
    fn stroked_pieces(&self, layers: &StrokeLayers, inks: &[Rect]) -> Vec<(usize, Self)> {
        let touch = self.layers_that_touch(layers, inks);
        let whole = |layer: usize| touch.get(layer).copied().unwrap_or(false);
        let runs = self.runs.iter().zip(&layers.runs).zip(inks).filter(|(((.., text), _), _)| !text.is_empty());
        let runs: Vec<(Option<usize>, &Look, &str, bool)> =
            runs.map(|(((look, _, text), on), ink)| (*on, look, text.as_str(), shows_stroke(text, *ink))).collect();
        let text: String = runs.iter().map(|(_, _, text, _)| *text).collect();
        let common = letter_spacing(&self.gaps, !self.drawn_spaces.is_empty(), &text);
        let one_line = (0..layers.opacities.len()).filter(|layer| whole(*layer));
        let mut lines: Vec<(usize, Self)> = one_line.map(|layer| (layer, self.stroked_whole(layers, layer))).collect();
        let mut to = 0usize;
        for piece in runs.chunk_by(|a, b| a.0 == b.0) {
            let from = to;
            to = to.saturating_add(piece.iter().map(|(_, _, text, _)| text.chars().count()).sum());
            let Some(layer) = piece.first().and_then(|(on, ..)| *on) else { continue };
            let Some(opacity) = layers.opacities.get(layer).copied() else { continue };
            if !whole(layer) && piece.iter().any(|(.., shows)| *shows) {
                let piece = self.stroked_piece(opacity, from..to, piece.iter().map(|&(_, look, text, _)| (look, text)));
                lines.extend(piece.into_iter().map(|line| (layer, line)));
            }
        }
        for (_, line) in &mut lines {
            line.letter_spacing = Some(common);
        }
        lines.sort_by_key(|(layer, _)| *layer);
        lines
    }

    /// The strokes at `opacity` over the characters `chars` of the line, which make up `runs`: the
    /// glyphs drawn there ([`SpanPen`]) are set on a line of their own as they were on this one. A
    /// glyph that line doesn't take starts another.
    fn stroked_piece<'a>(&self, opacity: f32, chars: std::ops::Range<usize>, mut runs: impl Iterator<Item = (&'a Look, &'a str)>) -> Vec<Self> {
        let first = self.pens.partition_point(|pen| pen.before < chars.start);
        let pens = self.pens.get(first..).unwrap_or_default().iter().skip_while(|pen| pen.part.is_none());
        // The glyphs without text after the last character are of its span, or lead the next one.
        let mut span = None;
        let pens = pens.take_while(|pen| {
            if pen.before < chars.end {
                span = Some(pen.span);
                return true;
            }
            pen.before == chars.end && pen.part.is_none() && span == Some(pen.span)
        });
        let mut lines: Vec<Piece> = vec![];
        // The look of the run read last, what is left of its text, and how many characters of the line
        // are before that.
        let (mut look, mut rest, mut at): (Option<Look>, &str, usize) = (None, "", chars.start);
        'pens: for pen in pens {
            let mut content = TextContent::Pen;
            if let Some((len, of)) = pen.part {
                // No glyph has the space read from a gap in a column.
                while rest.is_empty() || at < pen.before {
                    let mut left = rest.chars();
                    if left.next().is_some() {
                        rest = left.as_str();
                        at = at.saturating_add(1);
                    } else if let Some((next, text)) = runs.next() {
                        look = Some(Look { fill: None, overprint_fill: false, ..next.clone() });
                        rest = text;
                    } else {
                        break 'pens;
                    }
                }
                let (own, after) = rest.split_at_checked(len).unwrap_or((rest, ""));
                rest = after;
                at = at.saturating_add(own.chars().count());
                content = match of {
                    PenText::Mapped => TextContent::Mapped(own),
                    PenText::Actual => TextContent::Actual(own),
                    PenText::Divided => TextContent::Divided(own),
                };
            }
            let Some(look) = &look else { break };
            if !lines.last_mut().is_some_and(|piece| piece.push(self, look, opacity, pen, content)) {
                let mut piece = Piece { line: Self::new(pen.at, opacity), from: pen.before, glyphs: vec![] };
                piece.push(self, look, opacity, pen, content);
                lines.push(piece);
            }
        }
        let ends_line = chars.end == self.slots.len();
        let last = lines.len().saturating_sub(1);
        let finished = lines.into_iter().enumerate().map(|(i, piece)| {
            let mut line = piece.placed_as(self);
            line.runs_on = self.runs_on && ends_line && i == last;
            line
        });
        finished.collect()
    }

    /// The most strokes noted one by one ([`note_stroke`](Self::note_stroke)), for bounded work for
    /// each glyph: those of the last glyphs, which are next to the ones drawn next. As many are kept of
    /// those before them, where one more goes into a box with the one that it makes the least larger.
    const MAX_STROKES_OVER: usize = 64;

    /// Note a stroke at `opacity` over the glyph of an ActualText span on the line that was stroked last
    /// ([`stroke_filled_at`](Self::stroke_filled_at)), which paints `ink`, or nothing: type drawn after
    /// the span is over it ([`covers`](Self::covers)). A stroke at the line's own opacity is on the
    /// characters.
    pub fn note_stroke(&mut self, opacity: f32, ink: impl FnOnce() -> Option<GlyphInk>) {
        if !same_opacity(opacity, self.opacity) {
            self.note_ink_over(ink);
        }
    }

    /// Note a stroke that comes in over the line at any opacity, as [`note_stroke`](Self::note_stroke)
    /// does.
    pub fn note_ink_over(&mut self, ink: impl FnOnce() -> Option<GlyphInk>) {
        (self.strokes_noted, self.laid_over) = (true, None);
        let Some(ink) = ink() else { return };
        if let Some(glyph) = self.stroked.checked_sub(1).and_then(|i| self.filled.get(i)) {
            self.stroke_inks.push((glyph.character, ink.bounds()));
        }
        if self.strokes_over.len() >= Self::MAX_STROKES_OVER {
            let ink = self.strokes_over.remove(0);
            let first = ink.bounds();
            let growth = |b: Rect| b.union(first).area() - b.area();
            // The box of a glyph that paints nothing is empty, and may be at the page's origin.
            if first.area() > 0.0 {
                if self.strokes_before.len() < Self::MAX_STROKES_OVER {
                    self.strokes_before.push(ink);
                } else if let Some(near) = self.strokes_before.iter_mut().min_by(|a, b| growth(a.bounds()).total_cmp(&growth(b.bounds()))) {
                    *near = GlyphInk::new(near.bounds().union(first), None);
                }
            }
        }
        self.strokes_over.push(ink);
    }

    /// Note the stroke at the line's opacity over the glyph stroked last, which paints `ink` within `reach`,
    /// when that glyph has text of its own and the stroke meets one noted before it, or one noted here
    /// did: it comes off the line to go over that one ([`split_strokes`](Self::split_strokes)), so a glyph
    /// drawn after it that it covers starts another line. `pairs_left`: as for [`covers`](Self::covers).
    pub fn note_raised(&mut self, reach: Rect, ink: impl Fn() -> GlyphInk, pairs_left: &mut usize) {
        if !self.strokes_noted {
            return;
        }
        let Some(chars) = self.stroked_chars() else { return };
        if self.raised.is_none() {
            if !self.covers(reach, &ink, pairs_left) {
                return;
            }
            let blanks = self.stroked_blanks.take().filter(|blanks| blanks.end == chars.start);
            self.raised = Some(blanks.map_or(chars.start, |blanks| blanks.start));
        }
        self.note_raised_end(chars.end);
        self.note_ink_over(|| Some(ink()));
    }

    /// Note the stroke at the line's opacity over the glyph stroked last, when that glyph has text of its own
    /// and shows nothing, such as a space: it goes with the strokes next to it that
    /// [`note_raised`](Self::note_raised) notes.
    pub fn note_blank_stroke(&mut self) {
        let Some(chars) = self.stroked_chars() else { return };
        if self.raised.is_some() {
            self.note_raised_end(chars.end);
        } else {
            let before = self.stroked_blanks.take().filter(|blanks| blanks.end == chars.start);
            self.stroked_blanks = Some(before.map_or(chars.start, |blanks| blanks.start)..chars.end);
        }
    }

    /// Note that every glyph up to character `end` with a stroke to raise has it, if the line ends there.
    fn note_raised_end(&mut self, end: usize) {
        if end == self.authored.len() {
            self.raised_ends.push(end);
        }
    }

    /// The characters of the glyph stroked last, if it has text of its own.
    fn stroked_chars(&self) -> Option<std::ops::Range<usize>> {
        let glyph = self.stroked.checked_sub(1).and_then(|i| self.filled.get(i)).filter(|g| g.actual.is_none())?;
        let end = glyph.character.saturating_add(1);
        Some(end.saturating_sub(self.glyph_text(glyph).map_or(1, |text| text.chars().count()))..end)
    }

    /// Whether a stroke that comes off the line as an object over it
    /// ([`split_strokes`](Self::split_strokes)) paints where a glyph drawn after it does, which paints
    /// `ink`, all of it within `reach`: over the file's glyphs, or over the replacement text as it is
    /// [laid out](Self::laid_strokes). `pairs_left`: see [`GlyphInk::meets`].
    pub fn covers(&mut self, reach: Rect, ink: impl FnOnce() -> GlyphInk, pairs_left: &mut usize) -> bool {
        let added = self.pens.len().saturating_add(self.authored.len());
        if self.laid_over.as_ref().is_none_or(|laid| laid.added != added) {
            let replaced = (self.replaced.len(), self.replaced.last().is_some_and(ReplacedRun::draws));
            // Without a stroke over replacement text, glyphs with text of their own put none there.
            let none = self.laid_over.as_ref().is_some_and(|laid| laid.strokes.is_empty() && laid.replaced == replaced);
            let strokes = if none { vec![] } else { self.laid_strokes(pairs_left) };
            self.laid_over = Some(LaidOver { added, replaced, strokes });
        }
        let strokes = self.strokes_over.iter().chain(&self.strokes_before).chain(self.laid_over.iter().flat_map(|laid| &laid.strokes));
        let mut near = strokes.filter(|stroke| stroke.near(reach)).peekable();
        if near.peek().is_none() {
            return false;
        }
        let ink = ink();
        near.any(|stroke| stroke.meets(&ink, pairs_left))
    }

    /// Whether any stroke was noted ([`note_stroke`](Self::note_stroke)).
    pub fn has_strokes_over(&self) -> bool {
        self.strokes_noted
    }

    /// Has the baseline turned (more than about 3° from the first glyph to the last)?
    fn curved(&self) -> bool {
        self.turned(self.last_dir)
    }

    /// Is direction `dir` turned more than about 3° from the first glyph?
    fn turned(&self, dir: Vec2) -> bool {
        dir.dot(self.at.dir) < 0.9986
    }

    /// Which glyph origins belong to the baseline path.
    fn on_baseline(glyphs: usize, marks: &[usize]) -> impl Iterator<Item = bool> + '_ {
        let mut marks = marks.iter().copied().peekable();
        (0..glyphs).map(move |glyph| marks.next_if_eq(&glyph).is_none())
    }

    /// A smooth path through the glyphs' baseline origins and the end of the last glyph, an em
    /// further (Catmull-Rom through the points, as cubic Béziers).
    fn baseline_path(&self) -> Option<BezPath> {
        let on_baseline = Self::on_baseline(self.baseline.len(), &self.baseline_marks);
        let mut pts: Vec<_> = self.baseline.iter().copied().zip(on_baseline).filter_map(|(point, on)| on.then_some(point)).collect();
        // On past the end of the last glyph by an em, so rounding in the spacing doesn't push it
        // off the end of the path (where type on a path stops).
        pts.push(self.next);
        pts.push(self.next + self.last_dir * self.at.size);
        let first = *pts.first()?;
        // Finite placements far out can still overflow once an em is added: no path then.
        if pts.len() < 3 || !pts.iter().all(|p| p.is_finite()) {
            return None;
        }
        let mut bp = BezPath::new();
        bp.move_to(first);
        for (i, seg) in pts.windows(2).enumerate() {
            let &[p1, p2] = seg else { continue };
            let p0 = *pts.get(i.wrapping_sub(1)).unwrap_or(&p1);
            let p3 = *pts.get(i + 2).unwrap_or(&p2);
            bp.curve_to(p1 + (p2 - p0) / 6.0, p2 - (p3 - p1) / 6.0, p2);
        }
        Some(bp)
    }

    /// A stroke (`stroke`: paint, width, cap, join, miter limit and dashes) over glyph `text`
    /// drawn at `at` in `font` at `opacity`, which `overprint`s or not, after the glyph was filled
    /// (fill and stroke rendering): that glyph is stroked. `false`: no glyph on the line was
    /// filled so.
    ///
    /// The reader fills all the glyphs a text-showing operator (`Tj`, `TJ`, `'`, `"`) draws
    /// before it strokes them (#8015), or fills and strokes glyph by glyph: either way each
    /// stroke is matched to the next glyph filled with the same placement (where, how large, how
    /// wide, slanted and turned), in the same font with the same text, in order. Only that
    /// glyph's text takes the stroke; strokes over glyphs next to each other in a run gather and
    /// restyle their text as one run, so a word filled whole and stroked whole stays one run. The
    /// glyphs around them keep their own stroke or none (#7741).
    ///
    /// Only opaque type takes its stroke: the file composites a translucent fill and stroke
    /// apiece, darker where they overlap, while the characters' fill and stroke share the object's
    /// opacity. Translucent fill and stroke come out as lines of their own, as do a fill and
    /// stroke at different opacities; [`crate::import_lines`] makes one object of them, with a fill
    /// and a stroke that have opacities of their own, where that looks the same.
    pub fn stroke_filled(&mut self, over: StrokeOver<'_>, stroke: TypeStroke, overprint: bool) -> bool {
        let StrokeOver { font, at, opacity, text, .. } = over;
        // A stroke at another opacity than the fill's (`CA` and `ca` differ), or over a
        // translucent fill, is type of its own.
        let opaque = opacity >= 0.999 && self.opacity >= 0.999;
        let Some(index) = self.next_filled(0, over) else {
            // Stroked text of its own (stroke rendering): no later stroke goes back over the
            // glyphs filled before it, so no stroke looks through them again.
            self.stroked = self.filled.len();
            // Nor does a translucent stroke join the glyph just filled.
            return opaque && self.stroke_last(font, at, text, stroke, overprint);
        };
        self.stroke_filled_at(index, opacity, stroke, overprint)
    }

    /// A stroke at `opacity` over the glyph filled at `index` in [`filled`](Self::filled), not
    /// stroked yet ([`next_filled`](Self::next_filled), [`last_filled`](Self::last_filled)): that
    /// glyph is stroked as [`stroke_filled`](Self::stroke_filled) strokes the glyph it finds, and no
    /// later stroke goes over the glyphs filled before it. `false`: there is no such glyph.
    /// A glyph of an ActualText span restyles its replacement's run at once, if it holds it, and
    /// the stroke keeps an opacity that isn't the line's.
    pub fn stroke_filled_at(&mut self, index: usize, opacity: f32, stroke: TypeStroke, overprint: bool) -> bool {
        if index < self.stroked || index >= self.filled.len() {
            return false;
        }
        if let Some(g) = self.filled.get(index).copied()
            && let Some(owner) = g.actual
        {
            self.flush_stroke();
            let own = (!same_opacity(opacity, self.opacity)).then_some(opacity);
            if let Some((look, ..)) = self.runs.get_mut(g.run).filter(|_| owner) {
                (look.stroke, look.overprint_stroke) = (Some(TypeStroke { opacity: own, ..stroke }), overprint);
                self.laid_over = None;
            }
            if let Some(opacity) = own.filter(|_| !owner && g.blank)
                && self.blank_strokes.len() < Self::MAX_SPLIT_STROKES
                && !self.blank_strokes.contains(&opacity)
            {
                self.blank_strokes.push(opacity);
            }
            self.stroked = index.saturating_add(1);
            return true;
        }
        let continues = self
            .pending
            .as_ref()
            .zip(self.filled.get(index))
            .is_some_and(|(p, g)| p.run == g.run && p.end == g.start && p.stroke == stroke && p.overprint == overprint);
        if continues {
            let end = self.filled.get(index).map(|g| g.start.saturating_add(g.len));
            if let (Some(p), Some(end)) = (&mut self.pending, end) {
                p.end = end;
            }
        } else {
            // Restyling what was gathered can move this glyph's text to another run: look it up after.
            self.flush_stroke();
            if let Some(g) = self.filled.get(index) {
                self.pending = Some(PendingStroke { run: g.run, start: g.start, end: g.start.saturating_add(g.len), stroke, overprint });
            }
        }
        self.stroked = index.saturating_add(1);
        true
    }

    /// The first glyph from index `from` of [`filled`](Self::filled) on, not stroked yet, that
    /// `stroke` may be drawn over ([`fills_at`](Self::fills_at)). `None` for a translucent fill or
    /// stroke.
    pub fn next_filled(&self, from: usize, stroke: StrokeOver<'_>) -> Option<usize> {
        let from = from.max(self.stroked);
        let i = self.filled.get(from..)?.iter().position(|g| self.fills(g, stroke))?;
        Some(from.saturating_add(i))
    }

    /// The last glyph before index `before` of [`filled`](Self::filled), not stroked yet, that
    /// `stroke` may be drawn over ([`fills_at`](Self::fills_at)).
    pub fn last_filled(&self, before: usize, stroke: StrokeOver<'_>) -> Option<usize> {
        let rest = self.filled.get(self.stroked..before.min(self.filled.len()))?;
        let i = rest.iter().rposition(|g| self.fills(g, stroke))?;
        Some(self.stroked.saturating_add(i))
    }

    /// Whether the glyph filled at `index` in [`filled`](Self::filled), not stroked yet, is one
    /// `stroke` may be drawn over: opaque, in the same font, with the same placement and text, and
    /// filled by the operator of a stroke that has one. With `actual`, a stroke over that glyph
    /// of an ActualText span instead: the same glyph of the span filled in the same font at the same
    /// origin and placed the same, at any opacity ([`stroke_actual`](Self::stroke_actual)): the
    /// span's replacement text goes with the glyph filled first, so a stroke kept apart from its
    /// fill here would be type with no text. A stroke at another opacity than the line comes off it,
    /// with the text, as the line is finished ([`split_strokes`](Self::split_strokes)).
    pub fn fills_at(&self, index: usize, stroke: StrokeOver<'_>) -> bool {
        index >= self.stroked && self.filled.get(index).is_some_and(|g| self.fills(g, stroke))
    }

    /// How many glyphs the line filled for a stroke drawn over them later, stroked or not
    /// ([`filled`](Self::filled)).
    pub fn filled_len(&self) -> usize {
        self.filled.len()
    }

    /// [`fills_at`](Self::fills_at) for glyph `g`.
    fn fills(&self, g: &Filled, stroke: StrokeOver<'_>) -> bool {
        stroke.may_stroke((g.font, g.at, g.span_glyph(), self.glyph_text(g)), g.operator, self.opacity >= 0.999)
    }

    /// The text of filled glyph `g` in the line's runs.
    fn glyph_text(&self, g: &Filled) -> Option<&str> {
        self.runs.get(g.run).and_then(|(.., t)| t.get(g.start..g.start.saturating_add(g.len)))
    }

    /// Whether a stroke drawn later may still be drawn over a glyph of the line (fill and stroke
    /// rendering): an opaque glyph filled and not stroked yet, or a filled glyph of an
    /// ActualText span ([`stroke_actual`](Self::stroke_actual)).
    pub fn awaits_stroke(&self) -> bool {
        self.filled.get(self.stroked..).is_some_and(|rest| rest.iter().any(|g| g.actual.is_some() || self.opacity >= 0.999))
    }

    /// No stroke drawn from now on goes over a glyph the line filled so far: a stroke pass does
    /// not go back past a stroke of its own (one over no glyph filled) or the start or end of an
    /// ActualText span ([`stroke_filled`](Self::stroke_filled)). Nor does one restyle the glyph
    /// drawn last ([`stroke_last`](Self::stroke_last)).
    pub fn end_fills(&mut self) {
        self.stroked = self.filled.len();
        self.last_closed = true;
    }

    /// Restyle the glyphs gathered for a stroke ([`stroke_filled`](Self::stroke_filled)): their
    /// text becomes a run of its own with the stroke, unless the run is stroked so already, and the
    /// text before and after it in the run keeps its stroke. Text that comes right after a run
    /// drawn alike joins it, a run made up of it whole too: fill and stroke rendering glyph by
    /// glyph fills each glyph as a run of its own ([`Look::takes`]) before its stroke (#8300).
    fn flush_stroke(&mut self) {
        let Some(PendingStroke { run, start, end, stroke, overprint }) = self.pending.take() else { return };
        let last = run.saturating_add(1) == self.runs.len();
        let previous = run.checked_sub(1).and_then(|i| self.runs.get(i)).map(|(l, sh, t)| (l.clone(), *sh, t.len()));
        let Some((look, shift, text)) = self.runs.get_mut(run) else { return };
        if look.stroke.as_ref() == Some(&stroke) && look.overprint_stroke == overprint {
            return;
        }
        if !(start < end && end <= text.len() && text.is_char_boundary(start) && text.is_char_boundary(end)) {
            return;
        }
        let tail = text.split_off(end);
        let glyphs = text.split_off(start);
        let head = std::mem::take(text);
        let mut own = look.clone();
        (own.stroke, own.overprint_stroke) = (Some(stroke), overprint);
        let (old, shift) = (look.clone(), *shift);
        // The stroked text joins the run before when nothing is left before it in its own run and
        // that run is drawn alike.
        let joins = match &previous {
            Some((l, sh, _)) => head.is_empty() && *l == own && (sh - shift).abs() < 1e-3,
            None => false,
        };
        let joined_at = previous.as_ref().map_or(0, |(.., len)| *len);
        let mut pieces = vec![];
        if !head.is_empty() {
            pieces.push((old.clone(), shift, head.clone()));
        }
        // Where each part of the run's text goes: its run and how far its new run's text starts
        // before it (bytes), for the head, the stroked glyphs and the tail.
        let head_at = (run, 0usize);
        let glyphs_at = if joins {
            (run.saturating_sub(1), joined_at)
        } else {
            pieces.push((own, shift, glyphs.clone()));
            (run.saturating_add(pieces.len()).saturating_sub(1), 0)
        };
        if !tail.is_empty() {
            pieces.push((old, shift, tail));
        }
        let tail_at = run.saturating_add(pieces.len()).saturating_sub(1);
        let count = pieces.len();
        if joins && let Some((.., t)) = run.checked_sub(1).and_then(|i| self.runs.get_mut(i)) {
            t.push_str(&glyphs);
        }
        self.runs.splice(run..run.saturating_add(1), pieces);
        let moved = |r: usize, at: usize| -> (usize, usize) {
            if r > run {
                (r.saturating_add(count).saturating_sub(1), at)
            } else if r < run {
                (r, at)
            } else if at < start {
                (head_at.0, at)
            } else if at < end {
                (glyphs_at.0, at.saturating_sub(start).saturating_add(glyphs_at.1))
            } else {
                (tail_at, at.saturating_sub(end))
            }
        };
        let from = self.stroked.min(self.filled.len());
        for g in self.filled.iter_mut().skip(from) {
            (g.run, g.start) = moved(g.run, g.start);
        }
        if last {
            self.last_start = moved(run, self.last_start).1;
        }
    }

    /// A stroke over glyph `glyph` just drawn at `at` in `font`, which `overprint`s or not: that
    /// glyph is stroked. `false`: it isn't that glyph (another place, font or text).
    ///
    /// The glyph's run can hold glyphs before it, filled alike and not stroked
    /// ([`Look::takes`]): then the glyph's text becomes a run of its own with this stroke, and
    /// the glyphs before it stay unstroked (#7741). The line's text is the same either way, so
    /// the characters' slots, gaps and authored flags, kept along the whole line, still line up.
    ///
    /// Not a glyph drawn before a boundary of stroke passes ([`end_fills`](Self::end_fills)):
    /// a stroke after the end of an ActualText span would otherwise stroke the span's replacement
    /// text, and one after its start a glyph filled before the span (#8543).
    fn stroke_last(&mut self, font: u128, at: Placement, glyph: &str, stroke: TypeStroke, overprint: bool) -> bool {
        if self.last_closed {
            return false;
        }
        self.flush_stroke();
        let start = self.last_start;
        let last_at = self.last_at;
        // The glyph just filled, in the same font and placement, with the same text.
        let Some((look, shift, text)) =
            self.runs.last_mut().filter(|(l, _, t)| l.font == font && last_at.same_as(&at) && t.get(start..) == Some(glyph))
        else {
            return false;
        };
        let same = look.stroke.as_ref() == Some(&stroke) && look.overprint_stroke == overprint;
        // Only the last glyph's text in the run (`start` within it, on a character boundary):
        // split it off. A run of that glyph alone is stroked whole, as before.
        if !same && start > 0 && start < text.len() && text.is_char_boundary(start) {
            let tail = text.split_off(start);
            let mut own = look.clone();
            (own.stroke, own.overprint_stroke) = (Some(stroke), overprint);
            let shift = *shift;
            self.runs.push((own, shift, tail));
            self.last_start = 0;
            return true;
        }
        (look.stroke, look.overprint_stroke) = (Some(stroke), overprint);
        true
    }

    /// [`Self::finish`], with its [`Self::undrawn_ink`] where type is `compared` by it.
    pub fn finish_told(self, compared: bool) -> Option<(TextObject, f32, LineFacts)> {
        let undrawn_ink = if compared { self.undrawn_ink() } else { vec![] };
        self.finish().map(|(t, opacity, facts)| (t, opacity, LineFacts { undrawn_ink, ..facts }))
    }

    /// The distance along `at` from its origin to the baseline of the first glyph after leading spaces
    /// in `t`, using `slots` in drawing order. Returns `None` if there are no leading spaces or no glyph position.
    fn after_first_spaces(slots: &[Option<Slot>], baseline: &[Point], at: Placement, t: &TextObject) -> Option<f64> {
        let spaces = t.runs.iter().flat_map(|run| run.text.chars()).take_while(|&c| vectorcraft_text::is_line_space(c)).count();
        let slot = slots.get(spaces).copied().flatten().filter(|_| spaces > 0)?;
        Some((*baseline.get(slot.glyph)? - at.origin).dot(at.dir))
    }

    /// Sets the line where most of its characters are, and makes the shifts of its runs the baseline
    /// shifts of the others (a line starting with a raised footnote mark keeps the baseline of its text).
    fn settle_shifts(&mut self, on_path: bool) {
        if on_path {
            // Type on a path sits on its curve: no glyph is shifted off it.
            for (_, shift, _) in &mut self.runs {
                *shift = 0.0;
            }
            return;
        }
        if self.upright.is_some() {
            column_baseline_shifts(&mut self.runs);
        }
        let base = most_common_shift(&self.runs);
        if base == 0.0 {
            return;
        }
        match &mut self.upright {
            // A baseline shift moves the characters of a column to the right.
            Some(first) => first.top += self.at.dir * base,
            // Up the slant the type leans by (a sheared text matrix), as the file raises it.
            None => self.at.origin += (self.at.up() + self.at.dir * self.at.slant) * base,
        }
        for (_, shift, _) in &mut self.runs {
            *shift -= base;
        }
    }

    /// The point type object, its opacity and what else the line tells.
    pub fn finish(mut self) -> Option<(TextObject, f32, LineFacts)> {
        self.flush_stroke();
        let ink_turned = self.turned_ink().to_vec();
        let mut facts =
            LineFacts { ink: std::mem::take(&mut self.ink), ink_turned, ink_areas: std::mem::take(&mut self.ink_areas), ..LineFacts::default() };
        // Turned along a curve: type on a path through the glyphs.
        let path = if self.curved() { self.baseline_path() } else { None };
        let actual_advance = if path.is_none() && self.upright.is_none() { self.apply_actual_starts() } else { 0.0 };
        if path.is_none()
            && let Some((.., last)) = self.runs.last()
        {
            facts.runs_on = self.runs_on && !last.ends_with('\n');
            // Only horizontal type is read as lines that wrap in a frame.
            facts.wraps = self.upright.is_none() && (facts.runs_on || last.ends_with(' '));
        }
        if !self.authored.last().copied().unwrap_or(false)
            && let Some((.., last)) = self.runs.last_mut()
        {
            // Trim only ordinary trailing spaces, never authored replacement characters nor a stroked
            // space its font draws.
            let trim = last
                .chars()
                .rev()
                .zip(self.authored.iter().enumerate().rev())
                .take_while(|(c, (i, authored))| c.is_whitespace() && !**authored && *i >= self.drawn_to)
                .map(|(c, _)| c.len_utf8())
                .sum::<usize>();
            last.truncate(last.len().saturating_sub(trim));
        }
        self.runs.retain(|(.., t)| !t.is_empty());
        let kept = self.drawn_to > 0 || self.authored.contains(&true);
        if self.runs.iter().all(|(.., t)| t.is_empty()) || (!kept && self.runs.iter().all(|(.., t)| t.trim().is_empty())) {
            return None;
        }
        // The spaces trimmed off the end have no place either.
        let chars: usize = self.runs.iter().map(|(.., t)| t.chars().count()).sum();
        self.slots.truncate(chars);
        self.authored.truncate(chars);
        self.settle_shifts(path.is_some());
        // Type on a path and vertical type don't lean (below).
        facts.leaning_pen = path.is_none()
            && self.upright.is_none()
            && self.at.slant.abs() > 1e-3
            && self.runs.iter().any(|(look, ..)| look.stroke.as_ref().is_some_and(|s| !s.round_pen));
        let mut runs = self.runs.into_iter().map(|(look, shift, text)| {
            let style = CharStyle { baseline_shift: round(shift), ..look.style() };
            TextRun { text, style, inline: None }
        });
        let first = runs.next()?;
        let mut t = TextObject::point(Point::ORIGIN, &first.text, first.style);
        t.runs.extend(runs);
        let common = self.letter_spacing.unwrap_or_else(|| letter_spacing(&self.gaps, !self.drawn_spaces.is_empty(), &t.plain_text()));
        let mut spaces = vec![];
        for gap in &self.gaps {
            if !gap.reads_as_space(common) {
                continue;
            }
            // After the earlier spaces, at the end of the run before it (the run it follows).
            let at = gap.at + spaces.len();
            let mut offset = 0;
            let Some(i) = t.runs.iter().position(|run| {
                offset += run.text.len();
                at <= offset
            }) else {
                break;
            };
            // The characters before it, in the runs before and in its own.
            let earlier: usize = t.runs.iter().take(i).map(|r| r.text.chars().count()).sum();
            let Some(run) = t.runs.get_mut(i) else { break };
            let at = at - (offset - run.text.len());
            let Some(head) = run.text.get(..at) else { continue };
            // A space read from a gap has no slot of its own.
            let char_at = earlier + head.chars().count();
            if char_at <= self.slots.len() {
                self.slots.insert(char_at, None);
                self.authored.insert(char_at, false);
            }
            run.text.insert(at, ' ');
            facts.read_spaces.push(char_at.saturating_sub(spaces.len()));
            spaces.push((gap.at, gap.width, gap.on_line));
        }
        // Each by its offset in the text with the spaces in.
        let mut gaps: Vec<(usize, f64)> = spaces.iter().enumerate().filter(|(_, s)| s.2).map(|(i, s)| (s.0 + i, s.1)).collect();
        gaps.extend(self.drawn_spaces.iter().map(|&(b, width)| (b + spaces.iter().filter(|s| s.0 < b).count(), width)));
        gaps.sort_by_key(|&(b, _)| b);
        let after_spaces = Self::after_first_spaces(&self.slots, &self.baseline, self.at, &t);
        let order = if self.upright.is_none() {
            line_to_logical(&mut t, &self.authored, &mut self.slots, self.file_font, &self.file_glyph_text)
        } else {
            None
        };
        let angle = self.at.dir.atan2();
        // The spaces drawn at the left of a right-to-left line are those at its end, which take no room.
        let ends_there = path.is_none() && t.para.direction == Some(ParaDirection::RightToLeft);
        let after_spaces = after_spaces.filter(|_| ends_there);
        let origin = self.at.origin + self.at.dir * after_spaces.unwrap_or(actual_advance);
        // The glyphs' tops lean along the baseline (+x), up being -y in the type's own space.
        t.xf = Affine::translate(origin.to_vec2()) * Affine::rotate(angle) * Affine::skew(-self.at.slant, 0.0);
        // Keep one distance per glyph for its slot or pen. On a path, an attached mark shares
        // the distance of its letter and uses no curve segment.
        let (along, path_length): (Vec<f64>, _) = match &path {
            Some(bp) => {
                use kurbo::ParamCurveArclen;
                let lengths = bp.segments().scan(0.0, |distance, seg| {
                    *distance += seg.arclen(1e-3);
                    Some(*distance)
                });
                let mut positions = std::iter::once(0.0).chain(lengths);
                let mut distance = 0.0;
                let along = Self::on_baseline(self.baseline.len(), &self.baseline_marks)
                    .map(|on| {
                        if on {
                            distance = positions.next().unwrap_or(distance);
                        }
                        distance
                    })
                    .collect();
                // The next segment ends at the end of the last glyph.
                (along, positions.next())
            }
            None => {
                let direction = if self.upright.is_some() { -self.at.up() } else { self.at.dir };
                (self.baseline.iter().map(|p| (*p - origin).dot(direction)).collect(), None)
            }
        };
        let start = match self.upright {
            // Vertical point type (a column, or a single upright glyph) is anchored at the top
            // centre of its first em box.
            Some(u) if path.is_none() => {
                t.vertical = true;
                t.xf = Affine::translate(u.top.to_vec2()) * Affine::rotate(angle);
                -self.at.up()
            }
            _ => self.at.dir,
        };
        // A horizontal line is measured to its last glyph that isn't a space (the spaces after it
        // were dropped), a column to the end of its last glyph.
        let mut length = (if t.vertical { self.next } else { self.visible } - origin).dot(start);
        if path.is_none() && !t.vertical {
            // Less how far the type's slant leans a last glyph that the file raised.
            length -= self.at.slant * (self.visible - origin).dot(self.at.up());
            facts.length = length;
        }
        if let Some(path) = &path {
            t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(path), start: 0.0, end: None };
            t.xf = Affine::IDENTITY;
        }
        place_paints(&mut t);
        let (forms, apart) = placed_forms(self.forms, &facts.read_spaces, order.as_deref());
        facts.lost_forms = !set_forms(&mut t, &forms);
        // The spaces read from gaps or drawn between glyphs keep their own place only in a line
        // left in the file's order (not along a path).
        let total: usize = t.runs.iter().map(|r| r.text.len()).sum();
        let gaps: Vec<(usize, f64)> =
            if path.is_none() && t.para.direction.is_none() { gaps.into_iter().filter(|(b, _)| *b < total).collect() } else { vec![] };
        let keeps_end = self.drawn_to > 0 || self.authored.last() == Some(&true);
        let undrawn = if after_spaces.is_some() {
            t.runs.iter().rev().flat_map(|run| run.text.chars().rev()).take_while(|&c| vectorcraft_text::is_line_space(c)).count()
        } else if keeps_end {
            undrawn_end(&t, self.end_spaces, self.visible_spaces)
        } else {
            0
        };
        let s = Spacing {
            undrawn,
            runs: t.runs.clone(),
            slots: std::mem::take(&mut self.slots),
            along: t.para.direction.is_none().then_some(along),
            slant: if path.is_some() || t.vertical { 0.0 } else { self.at.slant },
            size: self.at.size,
            length: path_length.unwrap_or(length),
            gaps,
            syllables: None,
            forms,
            back: Affine::IDENTITY,
        };
        let parted = space_line(&mut t, &s);
        // A form without a place may still be one that the line draws. A line with letters set apart may not draw a
        // form that its font gives with the ligatures. Each form then needs a glyph of its own.
        facts.unchecked_forms =
            if parted || !apart.is_empty() { s.forms.values().cloned().chain(apart).collect() } else { unchecked_forms(&t, &s.forms) };
        // Set in a font the file carries for a family that isn't available: spaced again once that
        // font is kept with the document ([`keep_file_fonts`]).
        if self.file_font {
            facts.respace = Some(Box::new(s));
        } else if !t.vertical && s.along.is_some() && import_syllables::may_move(&t.plain_text()) {
            facts.as_drawn = Some(Box::new(s));
        }
        Some((t, self.opacity, facts))
    }
}

/// The shift that most characters of `runs` have. A tie keeps the first glyph's ("m²" sits on the m's
/// baseline).
fn most_common_shift(runs: &[(Look, f64, String)]) -> f64 {
    let mut shifts: Vec<(f64, usize, usize)> = runs.iter().enumerate().map(|(i, (_, shift, text))| (*shift, i, text.chars().count())).collect();
    shifts.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Shifts a hair apart are one: the first glyph's of them.
    let alike = shifts.chunk_by(|a, b| b.0 - a.0 < 1e-3);
    let counted = alike.filter_map(|same| Some((same.iter().map(|s| s.2).sum::<usize>(), same.iter().min_by_key(|s| s.1)?)));
    counted.max_by(|(n, first), (m, other)| n.cmp(m).then(other.1.cmp(&first.1))).map_or(0.0, |(_, first)| first.0)
}

/// Turns how far the glyphs of a column are to the right of its center line into the baseline shifts that
/// set them there. A column sets characters of every size on one baseline, which the center of a smaller
/// one is nearer to.
fn column_baseline_shifts(runs: &mut [(Look, f64, String)]) {
    let db = vectorcraft_text::FontDb::global();
    let center = |look: &Look| {
        let face = db.face_version(&look.family, &look.style, look.version.as_deref());
        look.size * face.map_or(EM_TOP - 0.5, |face| face.ideographic_centre())
    };
    let Some(first) = runs.first().map(|(look, ..)| center(look)) else { return };
    for (look, shift, _) in runs {
        let off = *shift + first - center(look);
        *shift = if off.abs() > look.size * 0.01 { off } else { 0.0 };
    }
}

/// The `forms` of a line ([`TextLine::forms`]), each by the index its first character has in the type made of
/// the line: with the spaces read from its gaps ([`LineFacts::read_spaces`]), and in logical `order`
/// ([`to_logical`]). The second list has those without a place of their own there.
fn placed_forms(
    forms: Vec<(Option<usize>, Arc<DrawnForm>)>,
    read_spaces: &[usize],
    order: Option<&[usize]>,
) -> (BTreeMap<usize, Arc<DrawnForm>>, Vec<Arc<DrawnForm>>) {
    let (mut placed, mut apart) = (BTreeMap::new(), vec![]);
    if forms.is_empty() {
        return (placed, apart);
    }
    let read: Option<HashMap<usize, usize>> = order.map(|order| order.iter().enumerate().map(|(read, drawn)| (*drawn, read)).collect());
    let place = |before: usize, form: &DrawnForm| {
        let drawn = before.saturating_add(read_spaces.partition_point(|space| *space <= before));
        match &read {
            // A ligature's characters are turned around too, so the first one may be drawn last.
            Some(read) => (drawn..drawn.saturating_add(form.characters())).filter_map(|i| read.get(&i)).min().copied(),
            None => Some(drawn),
        }
    };
    for (before, form) in forms {
        match before.and_then(|before| place(before, &form)) {
            Some(first) => apart.extend(placed.insert(first, form)),
            None => apart.push(form),
        }
    }
    (placed, apart)
}

/// Gives the characters of `t`, painted as on the page, the same paint in the type's own space,
/// where the gradients and patterns of characters are placed.
fn place_paints(t: &mut TextObject) {
    let to_type = t.xf.inverse();
    if t.xf == Affine::IDENTITY || !to_type.is_finite() {
        return;
    }
    for run in &mut t.runs {
        run.style.transform_placed_paints(to_type);
    }
}

/// Type `t`, spaced from `s` with its characters in the order the file draws them, with the
/// characters of each syllable in reading order ([`import_syllables::reading_order`]) and each
/// syllable where the file put it. `None` when there is no certain other order, or when a syllable
/// to reorder is drawn in more than one look.
pub(crate) fn in_reading_order(t: &TextObject, s: Spacing) -> Option<TextObject> {
    let s = reordered(s)?;
    let mut t = t.clone();
    space_line(&mut t, &s);
    Some(t)
}

/// Type `t`, spaced from `s` with its characters in the order the file draws them, as it is once the
/// fonts the file carries are kept with the document as `kept`, whose blobs are among `images`
/// ([`keep_file_fonts`]), with the characters of each syllable in reading order. `None` when no kept
/// font is for it or its fonts are not all bound, or when a sign has to move and its place is not
/// certain, its syllable is drawn in more than one look, or the line's placement doesn't support it.
/// The caller compares the glyphs with the ones the file drew.
pub(crate) fn in_kept_fonts(
    t: &TextObject,
    s: &Spacing,
    kept: &HashMap<(String, String), String>,
    images: &HashMap<String, vectorcraft_doc::ImageBlob>,
) -> Option<TextObject> {
    let fonts = kept_fonts(s, kept);
    if fonts.is_empty() {
        return None;
    }
    let read = if s.in_reading_order() {
        None
    } else if !t.vertical && matches!(t.kind, TextKind::Point) && s.along.is_some() {
        Some(reordered(s.clone())?)
    } else {
        return None;
    };
    let mut t = t.clone();
    set_in_file_fonts(&mut t, read.as_ref().unwrap_or(s), fonts, images).then_some(t)
}

/// Are `a` and `b` one look, apart from the features and the glyph choice that give each character its form?
fn alike_but_for_forms(a: &CharStyle, b: &CharStyle) -> bool {
    let usual = |style: &CharStyle| CharStyle { features: vec![], glyph_alternate: None, ..style.clone() };
    usual(a) == usual(b)
}

/// `s` with the characters of each syllable in reading order, for [`in_reading_order`]. `None` also when one of the
/// two parts of a vowel sign has a glyph of its own choice, which the character for the whole sign does not have.
fn reordered(mut s: Spacing) -> Option<Spacing> {
    let (chars, runs): (Vec<char>, Vec<usize>) =
        s.runs.iter().enumerate().flat_map(|(run, r)| r.text.chars().map(move |c| (c, run)).collect::<Vec<_>>()).unzip();
    if chars.len() != s.slots.len() {
        return None;
    }
    let glyphs = s.glyph_characters();
    let read = import_syllables::reading_order(&chars, &glyphs)?;
    // The first character of the glyph that draws each character.
    let mut drawn_in = vec![None; chars.len()];
    for (first, &n) in glyphs.iter().enumerate() {
        drawn_in.iter_mut().skip(first).take(n).for_each(|of| *of = Some(first));
    }
    for moved in read.moved {
        let one_look =
            |w: &[usize]| w[0] == w[1] || s.runs.get(w[0]).zip(s.runs.get(w[1])).is_some_and(|(a, b)| alike_but_for_forms(&a.style, &b.style));
        if !runs.get(moved.clone())?.windows(2).all(one_look) {
            return None;
        }
        // The syllable stands where its leftmost glyph does.
        let slots = s.slots.get_mut(moved)?;
        let leftmost = slots.first().copied().flatten().map(|slot| Slot { advance: None, characters: slots.len(), ..slot });
        slots.fill(None);
        if let Some(first) = slots.first_mut() {
            *first = leftmost;
        }
    }
    // The runs in reading order, and the run that the last one is from.
    let mut read_runs: Vec<TextRun> = Vec::with_capacity(s.runs.len());
    let mut from = None;
    let mut slots = Vec::with_capacity(s.slots.len());
    let mut forms = BTreeMap::new();
    let mut read_in = Vec::with_capacity(s.slots.len());
    // The bytes read so far, and how many fewer the text takes than it did as drawn.
    let (mut bytes, mut fewer) = (0, 0);
    let mut gaps = s.gaps.iter_mut().map(|(at, _)| at).peekable();
    for (i, slot) in read.order.into_iter().zip(&s.slots) {
        while let Some(at) = gaps.next_if(|at| **at < bytes) {
            *at = at.saturating_sub(fewer);
        }
        let c = *chars.get(i)?;
        bytes += c.len_utf8();
        // The two parts of a vowel sign are written as the one character for it.
        if slot.is_none()
            && let Some(TextRun { text, style, .. }) = read_runs.last_mut()
            && let Some(left) = text.chars().next_back()
            && let Some(whole) = import_syllables::whole_vowel(left, c)
        {
            let right = &s.runs.get(*runs.get(i)?)?.style;
            if style.glyph_alternate.is_some() || right.glyph_alternate.is_some() {
                return None;
            }
            text.pop();
            text.push(whole);
            fewer += left.len_utf8() + c.len_utf8() - whole.len_utf8();
            continue;
        }
        let run = *runs.get(i)?;
        match read_runs.last_mut() {
            Some(last) if from == Some(run) => last.text.push(c),
            _ => {
                let TextRun { style, inline, .. } = s.runs.get(run)?;
                read_runs.push(TextRun { text: c.to_string(), style: style.clone(), inline: inline.clone() });
            }
        }
        from = Some(run);
        if let Some(form) = s.forms.remove(&i) {
            forms.insert(slots.len(), form);
        }
        slots.push(*slot);
        read_in.push(*drawn_in.get(i)?);
    }
    for at in gaps {
        *at = at.saturating_sub(fewer);
    }
    s.runs = read_runs;
    s.slots = slots;
    s.forms = forms;
    s.syllables = Some(
        read_in
            .chunk_by(|a, b| a.is_some() && a == b)
            .flat_map(|glyph| (0..glyph.len()).map(|i| if i == 0 && glyph[0].is_some() { glyph.len() } else { 0 }))
            .collect(),
    );
    Some(s)
}

/// What a line's spacing is measured from: where the file put its glyphs. Kept with a line set in
/// a font the file carries for a family that isn't available ([`LineFacts::respace`]), to be
/// measured again against that font once it is kept with the document ([`keep_file_fonts`]).
#[derive(Clone, Debug)]
pub(crate) struct Spacing {
    /// How many characters of whitespace the line's text ends with that [`length`](Self::length)
    /// leaves out: no glyph drew them, as a part of an ActualText may hold, or it ends before them.
    undrawn: usize,
    /// The line's runs, unspaced.
    pub(crate) runs: Vec<TextRun>,
    /// Where the file put each character ([`TextLine::slots`]).
    slots: Vec<Option<Slot>>,
    /// How far along the line, column, or path the file put each glyph. Reordered text has no
    /// per-glyph positions.
    along: Option<Vec<f64>>,
    /// The type's slant ([`Placement::slant`]; 0 on a path and in a column, which don't lean).
    slant: f64,
    size: f64,
    /// How long the file set the line (points): along its path, to the end of a column, or to
    /// the last glyph of a horizontal line that isn't a space.
    length: f64,
    /// The spaces read from gaps or drawn between glyphs: byte offset, width (points).
    gaps: Vec<(usize, f64)>,
    /// The characters of some syllables are not in the order the file draws them, and each of those
    /// syllables has one slot, at its first character ([`in_reading_order`]): how many characters the
    /// glyph that starts at each character shows, as [`glyph_characters`](Self::glyph_characters).
    syllables: Option<Vec<usize>>,
    /// The forms that the file draws characters in, each by the index of its first character in
    /// [`runs`](Self::runs).
    forms: BTreeMap<usize, Arc<DrawnForm>>,
    /// From where the file set the type to where it was set over a stand-in for its font
    /// ([`DrawnLine::place`]).
    back: Affine,
}

impl Spacing {
    /// How many characters the glyph that starts at each character shows, 0 where no glyph starts.
    fn glyph_characters(&self) -> Vec<usize> {
        self.syllables.clone().unwrap_or_else(|| self.slots.iter().map(|slot| slot.map_or(0, |slot| slot.characters)).collect())
    }

    /// Whether the characters are certain to be in reading order in the order the file draws them.
    pub(crate) fn in_reading_order(&self) -> bool {
        if !self.runs.iter().any(|r| import_syllables::may_move(&r.text)) {
            return true;
        }
        let chars = self.characters();
        chars.len() == self.slots.len() && import_syllables::drawn_in_reading_order(&chars, &self.glyph_characters())
    }

    /// Whether each sign drawn before its consonant comes after a letter it can belong to.
    pub(crate) fn signs_follow_letters(&self) -> bool {
        import_syllables::signs_follow_letters(&self.characters(), &self.glyph_characters())
    }

    fn characters(&self) -> Vec<char> {
        self.runs.iter().flat_map(|r| r.text.chars()).collect()
    }
}

/// How much of the whitespace `t` ends with its length leaves out ([`Spacing::undrawn`]), when its
/// glyphs draw `end` characters of it and `visible` of them before a horizontal line's length ends:
/// a column, and type on a path, is measured to the end of its last glyph. Whitespace the file's
/// mappings give at the end was dropped, so only that of an ActualText is left, or a stroked space its
/// font draws ([`TextLine::drawn_to`]). A right-to-left line ends at the left, where its length takes in a
/// no-break space.
fn undrawn_end(t: &TextObject, end: usize, visible: usize) -> usize {
    let measured = if t.vertical || matches!(t.kind, TextKind::OnPath { .. }) { end } else { visible };
    let right_to_left = t.para.direction == Some(ParaDirection::RightToLeft);
    let left_out = |c: char| if right_to_left { vectorcraft_text::is_line_space(c) } else { c.is_whitespace() };
    t.plain_text().chars().rev().take_while(|&c| left_out(c)).count().saturating_sub(measured)
}

/// Space `t` (whose runs are `s`'s, unspaced) as the file did ([`Spacing`]): each glyph where the
/// file put it (#722) with the kerning (the font's, or none) and tracking (one value for the line,
/// or each character its own) that place them there ([`place_each`], or [`place_syllables`] for a
/// line whose syllables are put in reading order); else tracking that makes the line as long as in
/// the file (the PDF placed each glyph, the layout sets them by their advances), spread over the
/// gaps between characters or shaped vertical clusters. A column that this doesn't draw as the file does
/// gets spacing of its own where it needs some ([`place_in_column`]). Its ligatures are the file's too:
/// those of a font kept with the document ([`drawn_ligatures`]), and in horizontal type none of an installed
/// font where the file draws each letter with a glyph of its own ([`letters_apart`]). Its bounds are laid
/// out too. It returns whether it set such letters apart.
fn space_line(t: &mut TextObject, s: &Spacing) -> bool {
    let db = vectorcraft_text::FontDb::global();
    t.runs = s.runs.clone();
    let on_path = !matches!(t.kind, TextKind::Point);
    // Measured as point type: type on a path stops at the path's end, which tracking moves.
    let point = |t: &TextObject| TextObject { kind: TextKind::Point, ..t.clone() };
    let glyphs = s.glyph_characters();
    // The glyphs also follow reordered text, even when its spacing is measured for the whole line.
    if t.file_fonts.is_some()
        && let Some(runs) = drawn_ligatures(&point(t), &glyphs)
    {
        t.runs = runs;
    }
    let mut laid = vectorcraft_text::layout(db, &point(t));
    let mut apart = None;
    if !t.vertical
        && let Some((runs, unjoined, letters)) = letters_apart(t, &glyphs, &laid, &s.forms)
    {
        t.runs = runs;
        laid = unjoined;
        apart = Some(letters);
    }
    let parted = apart.is_some();
    let place = |along: &Vec<f64>| {
        if s.syllables.is_some() {
            place_syllables(&point(t), s, along, &laid)
        } else {
            place_each(&point(t), &s.slots, along, s.slant, s.size, &laid)
        }
    };
    if !t.vertical
        && let Some((runs, placed)) = s.along.as_ref().and_then(place)
    {
        t.runs = match apart {
            Some(apart) => apart.left_to_tracking(runs),
            None => runs,
        };
        t.cached_bounds = Some(if on_path { vectorcraft_text::layout(db, t).bounds } else { placed.bounds });
        return parted;
    }
    if t.vertical
        && t.file_fonts.is_some()
        && let Some((runs, placed)) = place_vertical_file_glyphs(t, s, &laid)
    {
        t.runs = runs;
        t.cached_bounds = Some(placed.bounds);
        return parted;
    }
    let plain = t.plain_text();
    let undrawn = s.undrawn.checked_sub(1).and_then(|last| plain.char_indices().rev().nth(last)).map_or(plain.len(), |(byte, _)| byte);
    let natural: f64 = laid.glyphs.iter().filter(|g| g.byte < undrawn).map(|g| g.advance).sum();
    // A retained vertical ligature takes one tracking step for its entire cluster.
    let positions = if t.vertical && t.file_fonts.is_some() {
        laid.glyphs.chunk_by(|a, b| a.byte == b.byte).filter(|cluster| cluster[0].byte < undrawn).count()
    } else {
        plain.chars().count().saturating_sub(s.undrawn)
    };
    // Tracked: laid out again for its bounds.
    let mut spaced = None;
    if positions > 1 && s.length.is_finite() && (s.length - natural).abs() > s.size * 0.01 {
        let (tracking, spaces) = spacing(&laid, &s.gaps, s.length - natural, positions, s.size, spacing_em(t, s.size));
        t.runs = tracked(std::mem::take(&mut t.runs), tracking, &spaces);
        spaced = Some(vectorcraft_text::layout(db, t));
    }
    if t.vertical
        && t.file_fonts.is_none()
        && let Some((runs, placed)) = place_in_column(t, s, &laid, spaced.as_ref().unwrap_or(&laid))
    {
        t.runs = runs;
        spaced = Some(placed);
    } else if on_path && spaced.is_none() {
        spaced = Some(vectorcraft_text::layout(db, t));
    }
    t.cached_bounds = Some(spaced.unwrap_or(laid).bounds);
    if let Some(apart) = apart {
        t.runs = apart.left_to_tracking(std::mem::take(&mut t.runs));
    }
    parted
}

/// Spaces `t`, vertical type whose characters have no tracking, as [`space_line`] does, from glyphs that the
/// file draws one by one. `glyphs`: the bytes of each one's characters in the text of `t`, and how far down the
/// column from the first one's origin its own is. The characters that belong to none of them are spaces.
/// `length`: from the top of the first glyph's cell to the foot of the last one's.
pub(crate) fn space_column(t: &mut TextObject, glyphs: &[(std::ops::Range<usize>, f64)], length: f64) {
    let chars: Vec<usize> = t.plain_text().char_indices().map(|(byte, _)| byte).collect();
    let index = |byte: usize| chars.partition_point(|&start| start < byte);
    let mut slots = vec![None; chars.len()];
    for (glyph, (bytes, _)) in glyphs.iter().enumerate() {
        let (start, end) = (index(bytes.start), index(bytes.end));
        if let Some(slot) = slots.get_mut(start) {
            *slot = Some(Slot { glyph, advance: None, characters: end.saturating_sub(start) });
        }
    }
    let drawn = glyphs.last().map_or(0, |(bytes, _)| index(bytes.end));
    let s = Spacing {
        undrawn: chars.len().saturating_sub(drawn),
        runs: t.runs.clone(),
        slots,
        along: Some(glyphs.iter().map(|(_, along)| *along).collect()),
        slant: 0.0,
        size: t.first_style().size,
        length,
        gaps: vec![],
        syllables: None,
        forms: BTreeMap::new(),
        back: Affine::IDENTITY,
    };
    space_line(t, &s);
}

/// The runs of column `t` that draw its glyphs where the file does, with spacing of its own after some of
/// them ([`place_syllables`]), and their layout. `laid` is its layout without any spacing. `None` when
/// `spaced`, the layout of `t` as it is, has them there already, and when they can't be placed so.
fn place_in_column(t: &TextObject, s: &Spacing, laid: &TextLayout, spaced: &TextLayout) -> Option<(Vec<TextRun>, TextLayout)> {
    let unspaced = TextObject { runs: s.runs.clone(), ..t.clone() };
    let chars: Vec<usize> = unspaced.plain_text().char_indices().map(|(byte, _)| byte).collect();
    if chars.len() != s.slots.len() {
        return None;
    }
    let along = column_pens(&unspaced, s, laid, &chars)?;
    let in_place = |(slot, pen): (&Option<Slot>, Option<(f64, f64)>)| {
        let want = slot.and_then(|slot| along.get(slot.glyph));
        want.zip(pen).is_none_or(|(want, (pen, _))| (pen - want).abs() <= s.size * 0.01)
    };
    if s.slots.iter().zip(pens(spaced, &chars)).all(in_place) {
        return None;
    }
    place_syllables(&unspaced, s, &along, laid)
}

/// Where the pen has to be for each glyph that the file placed in column `t`, down the column from where it
/// is for the first one. `s` has the glyphs' origins, and `laid`, the layout of `t` without any spacing, how
/// far below the pen it draws them. `chars` is where each character of `t` starts. `None` when the layout of
/// an installed font sets a glyph on its side, which the file sets upright.
fn column_pens(t: &TextObject, s: &Spacing, laid: &TextLayout, chars: &[usize]) -> Option<Vec<f64>> {
    let plain = t.plain_text();
    let mut along = s.along.clone()?;
    let (mut first_top, mut first_extra) = (None, None);
    let mut pen = 0.0;
    for glyphs in laid.glyphs.chunk_by(|a, b| a.byte == b.byte) {
        let g = glyphs.first()?;
        let slot = s.slots.get(chars.binary_search(&g.byte).ok()?)?;
        // The cell of a smaller glyph starts nearer to its origin.
        let top = EM_TOP * t.runs.get(g.run)?.style.size;
        let mut below = top - *first_top.get_or_insert(top);
        if g.upright {
            // The cells of some glyphs start higher or lower than that in the font, or are longer than an em.
            let extra = (g.xf * Point::ORIGIN).y - pen - top;
            below += extra - *first_extra.get_or_insert(extra);
        } else if t.file_fonts.is_none() && slot.is_some() && !plain.get(g.byte..)?.starts_with(char::is_whitespace) {
            return None;
        }
        if let Some(slot) = slot {
            *along.get_mut(slot.glyph)? -= below;
        }
        pen += glyphs.iter().map(|g| g.advance).sum::<f64>();
    }
    Some(along)
}

/// The runs of type `t` that put each shaped cluster with a slot at its first character where the file
/// did, `along` the line or down the column, and their layout. `laid` is the layout of `t`. The characters
/// of a cluster share one tracking, so the cluster stays whole. `None` when the clusters can't be placed so.
fn place_syllables(t: &TextObject, s: &Spacing, along: &[f64], laid: &TextLayout) -> Option<(Vec<TextRun>, TextLayout)> {
    let chars: Vec<usize> = t.plain_text().char_indices().map(|(byte, _)| byte).collect();
    if chars.len() != s.slots.len() {
        return None;
    }
    let shifts: Vec<f64> = t.runs.iter().flat_map(|r| r.text.chars().map(|_| r.style.baseline_shift)).collect();
    // Each cluster's characters, advance, and place along the line if it has one.
    let mut clusters: Vec<(std::ops::Range<usize>, f64, Option<f64>)> = vec![];
    for glyphs in laid.glyphs.chunk_by(|a, b| a.byte == b.byte) {
        let first = glyphs.first()?;
        let start = chars.binary_search(&first.byte).ok()?;
        let end = chars.partition_point(|&byte| byte < first.byte + first.len);
        let want = match s.slots.get(start)? {
            Some(slot) => Some(*along.get(slot.glyph)? - s.slant * shifts.get(start)?),
            None => None,
        };
        clusters.push((start..end, glyphs.iter().map(|g| g.advance).sum(), want));
    }
    // The spacing most clusters take after them; a file's rounded widths add none.
    let steps = clusters.windows(2).filter_map(|w| Some(w[1].2? - w[0].2? - w[0].1)).collect();
    let line = median(steps).filter(|step| step.abs() > s.size * 0.002).unwrap_or(0.0);
    let mut own = vec![line; chars.len()];
    let mut pen = 0.0;
    let mut before = None;
    for (cluster, advance, want) in &clusters {
        if let (Some(want), Some(before)) = (want, before.replace(cluster.clone())) {
            let off = want - pen;
            if !off.is_finite() {
                return None;
            }
            if off.abs() > s.size * 0.01 {
                own.get_mut(before)?.fill(line + off);
                pen = *want;
            }
        }
        pen += advance + line;
    }
    let probe = TextObject { runs: restyled(t, None, &own), ..t.clone() };
    let placed = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &probe);
    let got = pens(&placed, &chars);
    let ok = clusters.iter().all(|(cluster, _, want)| {
        want.is_none_or(|want| got.get(cluster.start).copied().flatten().is_some_and(|(pen, _)| (pen - want).abs() <= s.size * 0.02))
    });
    ok.then_some((probe.runs, placed))
}

/// Restores the recorded origins of a retained vertical line whose glyph clusters match its slots.
fn place_vertical_file_glyphs(t: &TextObject, s: &Spacing, laid: &TextLayout) -> Option<(Vec<TextRun>, TextLayout)> {
    let chars: Vec<_> = t.plain_text().char_indices().map(|(byte, _)| byte).collect();
    if chars.len() != s.slots.len() {
        return None;
    }
    let along = column_pens(t, s, laid, &chars)?;
    let mut targets = Vec::new();
    for glyphs in laid.glyphs.chunk_by(|a, b| a.byte == b.byte) {
        let start = chars.binary_search(&glyphs[0].byte).ok()?;
        let slot = s.slots[start]?;
        let target = *along.get(slot.glyph)?;
        let advance = glyphs.iter().map(|g| g.advance).sum::<f64>();
        targets.push((start, target, advance));
    }
    if targets.len() != s.slots.iter().flatten().count() {
        return None;
    }
    let mut tracking = vec![0.0; chars.len()];
    let end = (chars.len(), s.length, 0.0);
    for (&(start, target, advance), &(next, stop, _)) in targets.iter().zip(targets.iter().skip(1).chain(std::iter::once(&end))) {
        let gap = stop - target - advance;
        if !gap.is_finite() {
            return None;
        }
        tracking.get_mut(start..next)?.fill(gap);
    }
    let probe = TextObject { runs: restyled(t, None, &tracking), ..t.clone() };
    let placed = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &probe);
    let tolerance = s.size * 0.02;
    let actual = pens(&placed, &chars);
    let matches = targets.iter().all(|&(start, want, _)| actual[start].is_some_and(|(got, _)| (got - want).abs() <= tolerance));
    let length = placed.glyphs.iter().map(|g| g.advance).sum::<f64>();
    (matches && (length - s.length).abs() <= tolerance).then_some((probe.runs, placed))
}

/// The type among `nodes` (and in their groups) set in fonts the file carries for families that
/// aren't available, now kept with the document as `kept` (family and style → the font's blob):
/// drawn in them while its text is the file's ([`vectorcraft_doc::FileFonts`]), and spaced again
/// from where the file put each glyph, measured against the file's own widths (not the stand-in's,
/// which differ, #3756).
pub(crate) fn keep_file_fonts(
    nodes: &mut [Arc<Node>],
    lines: &HashMap<NodeId, LineFacts>,
    kept: &HashMap<(String, String), String>,
    images: &HashMap<String, vectorcraft_doc::ImageBlob>,
) {
    if kept.is_empty() {
        return;
    }
    for n in nodes.iter_mut() {
        if n.children().is_some_and(|c| !c.is_empty())
            && let Some(children) = Arc::make_mut(n).children_mut()
        {
            keep_file_fonts(children, lines, kept, images);
        }
        let Some(s) = lines.get(&n.id).and_then(|f| f.respace.as_deref()) else { continue };
        let fonts = kept_fonts(s, kept);
        if fonts.is_empty() {
            continue;
        }
        if let NodeKind::Text(t) = &mut Arc::make_mut(n).kind {
            set_in_file_fonts(t, s, fonts, images);
        }
    }
    set_strokes_on_lines(nodes, lines);
}

/// The object `n` is, or the one it clips: type that reaches past its page is in a clip group.
fn unclipped(n: &Node) -> &Node {
    match &n.kind {
        NodeKind::Group { children, clip: true } if children.len() == 2 => children.last().map_or(n, Arc::as_ref),
        _ => n,
    }
}

/// The type `n` is, or the type it clips ([`unclipped`]).
fn unclipped_type(n: &mut Node) -> Option<&mut TextObject> {
    match &mut n.kind {
        NodeKind::Text(t) => Some(t),
        NodeKind::Group { children, clip: true } if children.len() == 2 => match &mut Arc::make_mut(children.last_mut()?).kind {
            NodeKind::Text(t) => Some(t),
            _ => None,
        },
        _ => None,
    }
}

/// Set the strokes over some characters of a line among `nodes`, which come right after it, where the
/// line draws those characters now that the fonts of either are the file's ([`keep_file_fonts`]),
/// also where the line or a stroke is clipped to its page. One that can't be set so goes where the
/// file put its glyphs.
fn set_strokes_on_lines(nodes: &mut [Arc<Node>], lines: &HashMap<NodeId, LineFacts>) {
    let in_file_fonts = |n: &Node| matches!(&n.kind, NodeKind::Text(t) if t.file_fonts.is_some());
    let mut rest = nodes;
    while let Some((line, after)) = std::mem::take(&mut rest).split_first_mut() {
        let line = unclipped(line);
        let count = after.iter().take_while(|n| lines.get(&unclipped(n).id).is_some_and(|f| f.over == Some(line.id))).count();
        let (strokes, others) = after.split_at_mut(count);
        rest = others;
        if !in_file_fonts(line) && !strokes.iter().any(|n| in_file_fonts(unclipped(n))) {
            continue;
        }
        let (NodeKind::Text(t), Some(facts), false) = (&line.kind, lines.get(&line.id), strokes.is_empty()) else { continue };
        let drawn = DrawnLine::of(t, facts);
        for n in strokes {
            let Some((from, told)) = lines.get(&unclipped(n).id).and_then(|f| Some((f.over_from?, f))) else { continue };
            if let Some(stroke) = unclipped_type(Arc::make_mut(n)) {
                let mut set = stroke.clone();
                if drawn.place(&mut set, from).is_some() {
                    *stroke = set;
                } else if stroke.file_fonts.is_none()
                    && let Some(s) = told.respace.as_deref()
                {
                    // It was set on the line before the line was spaced again.
                    stroke.xf *= s.back;
                    space_line(stroke, s);
                }
            }
        }
    }
}

/// The fonts of `kept` that the type spaced from `s` is set in, each once.
fn kept_fonts(s: &Spacing, kept: &HashMap<(String, String), String>) -> Vec<FileFont> {
    let mut fonts: Vec<FileFont> = vec![];
    let mut listed = HashSet::new();
    for r in &s.runs {
        let (family, style) = (&r.style.font_family, &r.style.font_style);
        if listed.insert((family, style))
            && let Some(key) = kept.get(&(family.clone(), style.clone()))
        {
            fonts.push(FileFont { family: family.clone(), style: style.clone(), key: key.clone() });
        }
    }
    fonts
}

/// Set `t` in `fonts`, whose blobs are among `images`, while its text is the file's, and space it as
/// the file did ([`space_line`]). Returns whether binding was complete.
fn set_in_file_fonts(t: &mut TextObject, s: &Spacing, fonts: Vec<FileFont>, images: &HashMap<String, vectorcraft_doc::ImageBlob>) -> bool {
    let text: String = s.runs.iter().map(|r| r.text.as_str()).collect();
    t.file_fonts = Some(Box::new(FileFonts::new(fonts, &text)));
    // The spacing's runs may read in another order than those `t` was made with.
    t.runs.clone_from(&s.runs);
    // A blob reference is not ownership until its actual document resource is bound.
    let complete = vectorcraft_text::FontDb::global().bind_file_fonts(t, |key| images.get(key));
    t.xf *= s.back;
    space_line(t, s);
    complete
}

/// Where along the line (points) layout `laid` puts each character at a byte offset of `chars`
/// (in order), and its advance: `None` for one inside another's cluster. Text in the file's order
/// (left to right).
fn pens(laid: &TextLayout, chars: &[usize]) -> Vec<Option<(f64, f64)>> {
    let mut at = vec![None; chars.len()];
    let mut pen = 0.0;
    for g in &laid.glyphs {
        if let Some(slot) = chars.binary_search(&g.byte).ok().and_then(|i| at.get_mut(i)) {
            slot.get_or_insert((pen, g.advance));
        }
        pen += g.advance;
    }
    at
}

/// `t`'s runs with kerning `kern` and each character's tracking from `own` (points, one per
/// character, in thousandths of each run's em as its Horizontal Scale draws it), characters alike
/// kept in one run.
fn restyled(t: &TextObject, kern: Option<f64>, own: &[f64]) -> Vec<TextRun> {
    let mut out: Vec<TextRun> = Vec::with_capacity(t.runs.len());
    // The run of `t` the last character came from.
    let mut from = None;
    let mut k = 0;
    for (i, r) in t.runs.iter().enumerate() {
        // A PDF scales its character spacing by its horizontal scaling (ISO 32000-1 §9.4.4), as
        // layout scales tracking ([`vectorcraft_text::spacing_scale`]).
        let em = (r.style.size * vectorcraft_text::spacing_scale(&r.style, t.vertical)).max(1e-3);
        for c in r.text.chars() {
            let tracking = own.get(k).map_or(0.0, |e| (e / em * 1000.0).clamp(-1000.0, 10000.0));
            k += 1;
            // Hundredths of a thousandth of an em: no drift along a line, no noise in the panels.
            let tracking = (tracking * 100.0).round() / 100.0;
            match out.last_mut() {
                Some(last) if from == Some(i) && last.style.tracking == tracking => last.text.push(c),
                last => {
                    let style = CharStyle { tracking, kerning: kern, ..r.style.clone() };
                    // A glyph chosen for a character is for one character of its run.
                    match last {
                        Some(last) if last.style == style && last.inline == r.inline && style.glyph_alternate.is_none() => last.text.push(c),
                        _ => out.push(TextRun { text: c.to_string(), style, inline: r.inline.clone() }),
                    }
                }
            }
            from = Some(i);
        }
    }
    out
}

/// The runs of `t` that put its glyphs where the file did (#722), and their layout: with the
/// font's kerning or none, whichever the file's spacing follows, and tracking that is the same
/// after every character when the file spaced them evenly, else each character's own (word
/// spacing, `TJ` adjustments, character tightening, spaces read from gaps), measured from the
/// file's widths (not the font's advances, which may be a hair off them) and kept on course where
/// the differences add up ([`on_course`]).
///
/// The file put the glyph of each character with a [`Slot`] `along` the line (points from its
/// origin, or along its path), where a character shifted off the baseline by its baseline shift
/// draws that shift times `slant` further along (the type's skew leans it so, as the file's text
/// rise did). `None` when the font laid out isn't the file's (its advances differ from the file's):
/// spacing measured against a stand-in's widths would keep the stand-in's differences once the
/// font is installed; or when the glyphs can't be placed so (the layout joins characters the file
/// drew apart). `auto` is the layout of `t` as it is: untracked, with the font's kerning.
fn place_each(t: &TextObject, slots: &[Option<Slot>], along: &[f64], slant: f64, size: f64, auto: &TextLayout) -> Option<(Vec<TextRun>, TextLayout)> {
    let chars: Vec<usize> = t
        .runs
        .iter()
        .scan(0, |off, r| {
            let base = *off;
            *off += r.text.len();
            Some(r.text.char_indices().map(move |(i, _)| base + i).collect::<Vec<_>>())
        })
        .flatten()
        .collect();
    if chars.len() < 2 || chars.len() != slots.len() || t.runs.iter().any(|r| r.inline.is_some()) {
        return None;
    }
    // Each character's baseline shift, which the type's slant draws `slant` times as far along.
    let shifts: Vec<f64> = t.runs.iter().flat_map(|r| r.text.chars().map(move |_| r.style.baseline_shift)).collect();
    // Each character's target: where the file put it, if it put it anywhere.
    let target: Vec<Option<(f64, Option<f64>)>> =
        slots.iter().zip(&shifts).map(|(s, shift)| s.and_then(|s| Some((*along.get(s.glyph)? - slant * shift, s.advance)))).collect();
    if target.first().is_none_or(Option::is_none) || target.iter().flatten().any(|(d, _)| !d.is_finite()) {
        return None;
    }
    let db = vectorcraft_text::FontDb::global();
    // Character `b` comes right after `a`, and so do their glyphs: the glyphs of an ActualText span
    // that took no text may be between them.
    let next = |a: usize, b: usize| {
        let glyph = |i: usize| slots.get(i).copied().flatten().map(|s| s.glyph);
        b == a + 1 && glyph(a).zip(glyph(b)).is_some_and(|(a, b)| b == a + 1)
    };
    // Each glyph takes enough spacing to put the next one the file placed at its target. Glyphs
    // between them take the line's spacing. The last glyph takes the rest on every character it draws.
    let spacing = |pens: &[Option<(f64, f64)>]| -> Option<Vec<f64>> {
        // How far each character the file placed is from where the layout puts it.
        let placed: Vec<(usize, f64)> =
            target.iter().zip(pens).enumerate().filter_map(|(i, (t, p))| Some((i, t.as_ref()?.0 - p.as_ref()?.0))).collect();
        // The last character the file placed, and whether more of an ActualText comes after it. The
        // space before it is then the line's spacing or a gap, which the rest doesn't take.
        let last = placed.last()?.0;
        let more = slots.get(last).copied().flatten().is_some_and(|s| last + s.characters < chars.len());
        let mut steps: Vec<f64> = placed.windows(2).filter(|w| next(w[0].0, w[1].0)).map(|w| w[1].1 - w[0].1).collect();
        if more && last.checked_sub(1).is_some_and(|before| next(before, last)) {
            let step = steps.pop();
            // With no other to compare it with, one too wide for a word's letters is a gap.
            steps.extend(step.filter(|step| steps.is_empty() && step.abs() <= size * 0.2));
        }
        let line = median(steps).unwrap_or(0.0);
        let mut own = vec![line; chars.len()];
        for w in placed.windows(2) {
            let ((a, da), (b, db)) = (w[0], w[1]);
            let (count, last) = (a + 1..b).filter(|&i| pens[i].is_some()).fold((0usize, a), |(count, _), i| (count + 1, i));
            own[last..b].fill(db - da - line * count as f64);
        }
        // After the last character the file placed, spacing changes nothing but the rest of an
        // ActualText: the line's.
        let tail = if last > 0 && !more { own.get(last - 1).copied().unwrap_or(line) } else { line };
        for e in own.get_mut(last..).into_iter().flatten() {
            *e = tail;
        }
        Some(own)
    };
    // Evenly spaced: one tracking value for the line. (A file rounds its widths to thousandths of
    // an em: a hair either way is even.)
    let even = |own: &[f64]| {
        let line = median(own.to_vec())?;
        own.iter().all(|e| (e - line).abs() <= size * 0.002).then(|| vec![line; own.len()])
    };
    let changes = |own: &[f64]| own.windows(2).filter(|w| (w[1] - w[0]).abs() > size * 1e-4).count();
    // Each glyph's own advance (the font's, unkerned) tells whether the layout's font is the
    // file's, whether the font kerned any of the line's pairs, and where the glyphs go unkerned
    // (the same glyphs, each on its own advance: no layout needed to tell).
    let mut faces: Vec<std::sync::Arc<vectorcraft_text::FontFace>> = vec![];
    let mut unkerned_pens = vec![None; chars.len()];
    let mut pen = 0.0;
    let mut kerned_any = false;
    for g in &auto.glyphs {
        let face = match faces.iter().find(|f| f.id() == g.font_id) {
            Some(f) => f.clone(),
            None => {
                let f = db.face_by_id(g.font_id)?;
                faces.push(f.clone());
                f
            }
        };
        let style = &t.runs.get(g.run)?.style;
        let own = face.advance(g.gid) * style.size / face.units_per_em().max(1e-9) * style.h_scale / 100.0;
        kerned_any |= (own - g.advance).abs() > size * 1e-6;
        if let Some(slot) = chars.binary_search(&g.byte).ok().and_then(|i| unkerned_pens.get_mut(i)) {
            slot.get_or_insert((pen, own));
        }
        pen += own;
    }
    let same_font = unkerned_pens.iter().zip(&target).all(|(n, t)| match t {
        Some((_, Some(adv))) => n.is_some_and(|(_, a): (f64, f64)| (a - adv).abs() <= size * 0.01),
        _ => true,
    });
    if !same_font {
        return None;
    }
    // Where the glyphs go on the file's own widths: each character's pen moved by how much wider
    // the file says the characters before it are than the font's advances (a file gives widths to
    // the thousandth of an em, so a font of 2048 units an em is a hair off), where the file gives
    // a character's width and the layout sets it as a glyph of its own. Spacing measured from them
    // is the file's (its `Tc`, `Tw`, `TJ`): measured from the installed font's advances, each
    // character would also take its own hair of tracking (a run each), and keep it once a font
    // rounded otherwise is installed.
    let end = pen;
    let mut wider = 0.0;
    let mut drift = Vec::with_capacity(chars.len());
    for (i, t) in target.iter().enumerate() {
        drift.push(wider);
        let (Some(Some((start, _))), Some((_, Some(width)))) = (unkerned_pens.get(i), t) else { continue };
        let next = match unkerned_pens.get(i + 1) {
            Some(n) => n.map(|(p, _)| p),
            None => Some(end),
        };
        if let Some(next) = next {
            wider += width - (next - start);
        }
    }
    let by_file =
        |pens: &[Option<(f64, f64)>]| -> Vec<Option<(f64, f64)>> { pens.iter().zip(&drift).map(|(p, d)| p.map(|(x, a)| (x + d, a))).collect() };
    // The font's kerning when the file followed it (or there is none to follow), else none.
    let kerned_pens = pens(auto, &chars);
    let kerned = spacing(&by_file(&kerned_pens))?;
    let (kern, own) = match even(&kerned) {
        Some(own) => (None, own),
        // Without kerning the line lays out the same.
        None if !kerned_any => (None, kerned),
        None => {
            let unkerned = spacing(&by_file(&unkerned_pens))?;
            match even(&unkerned) {
                Some(own) => (Some(0.0), own),
                None if changes(&unkerned) < changes(&kerned) => (Some(0.0), unkerned),
                None => (None, kerned),
            }
        }
    };
    let own = on_course(own, if kern.is_some() { &unkerned_pens } else { &kerned_pens }, &target, size);
    let runs = restyled(t, kern, &own);
    // Laid out so, are they where the file put them? (A ligature the layout forms where the file
    // drew two glyphs moves those after it.)
    let mut probe = t.clone();
    probe.runs = runs;
    let check = vectorcraft_text::layout(db, &probe);
    let got = pens(&check, &chars);
    let ok = got.iter().zip(&target).all(|(g, t)| match t {
        Some((d, _)) => g.is_some_and(|(p, _)| (p - d).abs() <= size * 0.02),
        None => true,
    });
    ok.then_some((probe.runs, check))
}

/// The runs of `t` with the ligatures set as the file drew them, where the glyph that starts at each
/// character shows `glyphs` characters ([`Spacing::glyph_characters`]). The characters of each glyph
/// the file drew for several characters list standard ligatures (`liga`), so letterspacing does not
/// turn them off. Standalone glyphs and inserted spaces turn ligatures off. Adjacent file ligatures
/// alternate between standard and discretionary ligatures. Each lookup can match only the characters of its own file glyph.
/// `None` when nothing changes, or `t` has inline graphics.
fn drawn_ligatures(t: &TextObject, glyphs: &[usize]) -> Option<Vec<TextRun>> {
    if t.runs.iter().any(|r| r.inline.is_some()) {
        return None;
    }
    let db = vectorcraft_text::FontDb::global();
    let file_fonts = t.file_fonts.as_ref()?;
    let retained: Vec<_> = file_fonts
        .fonts
        .iter()
        .filter(|font| {
            file_fonts.face(&font.key).and_then(|face| db.face_by_id(face.id())).is_some_and(|face| face.has_substitution_feature(*b"liga"))
        })
        .collect();
    if retained.is_empty() {
        return None;
    }
    let file_chars = t.runs.iter().flat_map(|r| {
        let file_font = retained.iter().any(|font| font.family == r.style.font_family && font.style == r.style.font_style);
        r.text.chars().map(move |_| file_font)
    });
    let characters: usize = t.runs.iter().map(|r| r.text.chars().count()).sum();
    if characters != glyphs.len() {
        return None;
    }
    use vectorcraft_text::{FILE_DISCRETIONARY_LIGATURE, FILE_LIGATURE, FILE_NO_LIGATURE};
    let mut features = vec![None; characters];
    let mut ligature_end = 0;
    let mut discretionary = false;
    for (i, (&shown, file_font)) in glyphs.iter().zip(file_chars).enumerate() {
        if !file_font {
            ligature_end = 0;
            discretionary = false;
            continue;
        }
        if shown > 0 {
            let ligature = shown > 1;
            discretionary = ligature && ligature_end != 0 && i == ligature_end && !discretionary;
            ligature_end = if ligature { i + shown } else { 0 };
        }
        let feature = if i >= ligature_end {
            FILE_NO_LIGATURE
        } else if discretionary {
            FILE_DISCRETIONARY_LIGATURE
        } else {
            FILE_LIGATURE
        };
        features[i] = Some(feature);
    }
    if features.iter().all(Option::is_none) {
        return None;
    }
    Some(with_features(&t.runs, |i, list| list.extend(features.get(i).copied().flatten().map(str::to_owned))))
}

/// `runs`, which have no inline graphics, with the OpenType features of each character as `set` changes
/// them, given the character's index in the line. Characters alike are in one run.
fn with_features(runs: &[TextRun], set: impl Fn(usize, &mut Vec<String>)) -> Vec<TextRun> {
    let mut out: Vec<TextRun> = Vec::with_capacity(runs.len());
    let chars = runs.iter().flat_map(|r| r.text.chars().map(move |c| (c, &r.style)));
    for (i, (c, style)) in chars.enumerate() {
        let mut style = style.clone();
        set(i, &mut style.features);
        match out.last_mut() {
            // A glyph chosen for a character is for one character of its run.
            Some(last) if last.style == style && style.glyph_alternate.is_none() => last.text.push(c),
            _ => out.push(TextRun { text: c.to_string(), style, inline: None }),
        }
    }
    out
}

/// The feature tag that turns a character's ligatures off.
const NO_LIGATURES: &str = "-liga";

/// The letters of a line that the file draws one by one and the line's fonts join ([`letters_apart`]).
struct LettersApart {
    /// The characters of each ligature that the fonts make of them.
    joined: Vec<std::ops::Range<usize>>,
    /// Whether each character of the line has [`NO_LIGATURES`] for that.
    off: Vec<bool>,
}

impl LettersApart {
    /// `runs`, the line with its spacing, without the [`NO_LIGATURES`] that these letters gave it when their
    /// letterspacing turns every one of the ligatures off, also if it changes by [`EVEN_TRACKING`].
    fn left_to_tracking(&self, runs: Vec<TextRun>) -> Vec<TextRun> {
        let tracking: Vec<f64> = runs.iter().flat_map(|r| r.text.chars().map(|_| r.style.tracking)).collect();
        let turned_off =
            |i: usize| tracking.get(i).is_some_and(|t| ligatures_suppressed_by(t - EVEN_TRACKING) && ligatures_suppressed_by(t + EVEN_TRACKING));
        if !self.joined.iter().all(|letters| letters.clone().any(turned_off)) {
            return runs;
        }
        with_features(&runs, |i, list| {
            if self.off.get(i) == Some(&true) {
                list.retain(|tag| tag != NO_LIGATURES);
            }
        })
    }
}

/// The characters of each cluster of `laid` that shows several letters with fewer glyphs than the file
/// draws them with. `chars` are the characters of the line, each with its byte offset, and the glyph that
/// starts at each of them shows `glyphs` characters. A mark or a joiner counts with its letter: a glyph of a
/// cluster is not counted when it has no width or no advance, when it is the font's glyph for one of the
/// cluster's marks, or when the font classes it as a mark. Clusters with a virama are left out: the features of
/// their script join their letters, whether ligatures are on or off.
fn joined_letters(chars: &[(usize, char)], glyphs: &[usize], laid: &TextLayout) -> Vec<std::ops::Range<usize>> {
    let db = vectorcraft_text::FontDb::global();
    let at = |byte: usize| chars.partition_point(|(start, _)| *start < byte);
    let joined = |cluster: &[PositionedGlyph]| {
        let first = cluster.first()?;
        let letters = at(first.byte)..at(first.byte + first.len);
        let text = chars.get(letters.clone())?;
        let drawn_by = text.iter().zip(glyphs.get(letters.clone())?);
        let drawn = drawn_by.filter(|((_, c), shown)| **shown > 0 && !vectorcraft_text::is_mark(*c)).count();
        if drawn < 2 || text.iter().any(|(_, c)| import_syllables::virama(*c)) {
            return None;
        }
        // Some fonts give a mark a width and an advance, or draw it with a glyph that no character has.
        let face = db.face_by_id(first.font_id)?;
        let marks: HashSet<u32> = text.iter().filter(|(_, c)| vectorcraft_text::is_mark(*c)).map(|(_, c)| face.glyph_for(*c)).collect();
        let is_mark = |gid: u32| marks.contains(&gid) || vectorcraft_text::is_gdef_mark(&face, gid);
        let set = cluster.iter().filter(|glyph| glyph.width > 0.0 && glyph.advance > 0.0 && !is_mark(glyph.gid)).count().max(1);
        (drawn > set).then_some(letters)
    };
    laid.glyphs.chunk_by(|a, b| a.byte == b.byte).filter_map(joined).collect()
}

/// Whether each character of a line is one of several letters that one glyph of the file shows, or a mark
/// on one of them, where the glyph that starts at each of `chars` shows `glyphs` characters. The glyph of an
/// ActualText counts as one character's there, and the letters after it have none.
fn letters_in_ligatures(chars: &[(usize, char)], glyphs: &[usize]) -> Vec<bool> {
    let mut shared = vec![false; chars.len()];
    // The first character of the last letter's glyph that is not marked as shared yet.
    let mut unmarked = None;
    for (i, (&(_, c), &shown)) in chars.iter().zip(glyphs).enumerate() {
        if vectorcraft_text::is_mark(c) {
            // A mark is with its letter, also where it has a glyph of its own.
            shared[i] = i > 0 && shared[i - 1];
        } else if shown > 0 || c.is_whitespace() {
            unmarked = (shown > 0).then_some(i);
        } else if let Some(from) = &mut unmarked {
            // The glyph shows this letter too, and the marks before it.
            shared[*from..=i].fill(true);
            *from = i + 1;
        }
    }
    shared
}

/// The runs of horizontal line `t` with its ligatures turned off where the file draws each letter with a
/// glyph of its own and the font joins them, and their layout as point type. The glyph that starts at each
/// character shows `glyphs` characters ([`Spacing::glyph_characters`]), and `laid` is the layout of `t` as
/// point type. In a font that draws none of the line's ligatures in the file, ligatures are off for the whole
/// line; else for the words that have such letters, except for the letters of the ligatures drawn. They stay on
/// for the characters of those `forms` ([`Spacing::forms`]) that the font gives with its ligatures. `None` when
/// no letters are to be set apart, also where the font joins them in any case, as Arabic fonts do with some.
/// Fonts kept with the document have features of their own for this ([`drawn_ligatures`]), and the ligatures of
/// a font that is not installed are not known.
fn letters_apart(
    t: &TextObject,
    glyphs: &[usize],
    laid: &TextLayout,
    forms: &BTreeMap<usize, Arc<DrawnForm>>,
) -> Option<(Vec<TextRun>, TextLayout, LettersApart)> {
    let chars: Vec<(usize, char)> = t.plain_text().char_indices().collect();
    if chars.len() != glyphs.len() || t.runs.iter().any(|r| r.inline.is_some()) {
        return None;
    }
    let all = joined_letters(&chars, glyphs, laid);
    if all.is_empty() {
        return None;
    }
    let db = vectorcraft_text::FontDb::global();
    let installed = |(family, style): (&str, &str)| {
        let kept = t.file_fonts.as_ref().is_some_and(|kept| kept.fonts.iter().any(|font| font.family == family && font.style == style));
        !kept && db.resolve(family, style).is_some_and(|(_, found)| found != FontMatch::Missing)
    };
    // The font of each character, and whether it already has its ligatures off.
    let fonts: Vec<((&str, &str), bool)> = t
        .runs
        .iter()
        .flat_map(|r| {
            let font = (r.style.font_family.as_str(), r.style.font_style.as_str());
            let already = r.style.features.iter().any(|tag| tag == NO_LIGATURES);
            r.text.chars().map(move |_| (font, already))
        })
        .collect();
    // The fonts that join such letters: whether each is an installed one.
    let mut joining: HashMap<(&str, &str), bool> = HashMap::new();
    let mut in_word = vec![false; chars.len()];
    let mut joined = vec![];
    for letters in &all {
        let font = fonts.get(letters.start)?.0;
        if *joining.entry(font).or_insert_with(|| installed(font)) {
            in_word.get_mut(letters.clone())?.fill(true);
            joined.push(letters.clone());
        }
    }
    // From the letters to the words they are in.
    let mut start = 0;
    for word in chars.chunk_by(|(_, a), (_, b)| a.is_whitespace() == b.is_whitespace()) {
        let word = in_word.get_mut(start..start + word.len())?;
        start += word.len();
        let joins = word.contains(&true);
        word.fill(joins);
    }
    let shared = letters_in_ligatures(&chars, glyphs);
    let ligated: HashSet<(&str, &str)> = fonts.iter().zip(&shared).filter(|(_, shared)| **shared).map(|((font, _), _)| *font).collect();
    let mut off: Vec<bool> = fonts
        .iter()
        .enumerate()
        .map(|(i, (font, already))| !already && !shared[i] && joining.get(font) == Some(&true) && (in_word[i] || !ligated.contains(font)))
        .collect();
    if !off.contains(&true) {
        return None;
    }
    let set = |off: &[bool]| {
        let runs = with_features(&t.runs, |i, list| {
            if off.get(i) == Some(&true) {
                list.insert(0, NO_LIGATURES.to_owned());
            }
        });
        let apart = TextObject { runs, kind: TextKind::Point, ..t.clone() };
        let placed = vectorcraft_text::layout(db, &apart);
        (apart.runs, placed)
    };
    let (mut runs, mut placed) = set(&off);
    let drawn = |layout: &TextLayout| forms_in_place(layout, chars.iter().map(|(byte, _)| *byte), forms);
    let kept = drawn(&placed);
    let set_apart = |form: &std::ops::Range<usize>| joined.iter().any(|letters| letters.start < form.end && form.start < letters.end);
    let lost: Vec<_> = drawn(laid).into_iter().filter(|form| !kept.contains(form) && !set_apart(form)).collect();
    if !lost.is_empty() {
        for form in lost {
            off.get_mut(form)?.fill(false);
        }
        (runs, placed) = set(&off);
    }
    (joined_letters(&chars, glyphs, &placed).len() < all.len()).then_some((runs, placed, LettersApart { joined, off }))
}

/// `own` (each character's spacing, points, measured from the file's widths) kept on course: laid
/// out from `pens` (where each character goes untracked), the glyphs land within a hundredth of an
/// em of `target` (where the file put them). The font's advances may each be a little off the
/// file's widths (by up to the 1% that still counts as the same font), and a line spaced evenly to
/// a hair takes the same value after every character: small differences that add up along a line.
/// Only characters with a pen contribute spacing to the positions that follow. Each stretch
/// takes a share of the difference on every character, including those joined into a ligature.
/// A stretch ends when no single share can keep all its glyphs within tolerance.
fn on_course(mut own: Vec<f64>, pens: &[Option<(f64, f64)>], target: &[Option<(f64, Option<f64>)>], size: f64) -> Vec<f64> {
    let tolerance = size * 0.01;
    // How much further along than `own` lays it out each glyph the file placed must go.
    let mut at = 0.0;
    let mut count = 0usize;
    let mut behind = vec![];
    for (i, ((p, t), e)) in pens.iter().zip(target).zip(&own).enumerate() {
        if let Some((p, _)) = p {
            if let Some((t, _)) = t {
                behind.push((i, count, t - p - at));
            }
            at += e;
            count += 1;
        }
    }
    if behind.iter().all(|(_, _, d)| d.abs() <= tolerance) {
        return own;
    }
    // The character the stretch starts at, how far the shares before it moved it, the last glyph
    // the stretch keeps on course, and the shares (lowest, highest) that keep each since on it.
    let (mut from, mut moved, mut last) = ((0, 0), 0.0, (0, 0));
    let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
    for &(i, count, d) in &behind {
        if i <= from.0 {
            continue;
        }
        let course = |before: usize, moved: f64| {
            let n = (count - before).max(1) as f64;
            ((d - moved - tolerance) / n, (d - moved + tolerance) / n)
        };
        let (l, h) = course(from.1, moved);
        if l > hi || h < lo {
            // No share keeps this glyph on course too: the stretch ends at the last one it does.
            let share = (lo + hi) / 2.0;
            for e in own.get_mut(from.0..last.0).into_iter().flatten() {
                *e += share;
            }
            moved += share * (last.1 - from.1) as f64;
            from = last;
            (lo, hi) = course(from.1, moved);
        } else {
            (lo, hi) = (lo.max(l), hi.min(h));
        }
        last = (i, count);
    }
    // The last stretch takes its share after the characters past the last glyph the file placed
    // too (it changes nothing there).
    if lo.is_finite() && hi.is_finite() {
        let share = (lo + hi) / 2.0;
        for e in own.get_mut(from.0..).into_iter().flatten() {
            *e += share;
        }
    }
    own
}

/// The middle value of `v` (the upper one of an even count).
pub(crate) fn median(mut v: Vec<f64>) -> Option<f64> {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied()
}

/// The tracking (thousandths of an em) that sets a line of `chars` characters, laid out untracked
/// as `laid`, `extra` points longer, as the file set it: the same after every character, except
/// the spaces read from gaps or drawn between glyphs (`gaps`: byte offset, gap in points) where
/// that would put the glyphs after them more than a tenth of an em off (a barcode's digits, set in
/// groups apart). Those take their own tracking, given with their byte offsets. `em`: the em the
/// tracking is thousandths of, in points ([`spacing_em`]).
fn spacing(laid: &TextLayout, gaps: &[(usize, f64)], extra: f64, positions: usize, size: f64, em: f64) -> (f64, Vec<(usize, f64)>) {
    let pairs = positions.saturating_sub(1).max(1) as f64;
    // The advance of the first glyph laid out at each byte offset.
    let space: HashMap<usize, f64> = laid.glyphs.iter().rev().map(|g| (g.byte, g.advance)).collect();
    // The space and the character before it take `need` (the gap less the space) between them;
    // tracking gives them twice its share.
    let needs: Vec<(usize, f64)> = gaps.iter().filter_map(|&(b, gap)| Some((b, gap - space.get(&b)?))).collect();
    let mut own: Vec<(usize, f64)> = vec![];
    let mut taken: HashSet<usize> = HashSet::new();
    let mut tracking = extra / pairs;
    // Each space taken apart changes the others' share: until no more are.
    loop {
        let more: Vec<(usize, f64)> =
            needs.iter().filter(|(b, need)| !taken.contains(b) && (need - 2.0 * tracking).abs() > size * 0.1).copied().collect();
        if more.is_empty() {
            break;
        }
        taken.extend(more.iter().map(|(b, _)| *b));
        own.extend(more);
        let rest = pairs - 2.0 * own.len() as f64;
        tracking = if rest >= 1.0 { (extra - own.iter().map(|(_, need)| need).sum::<f64>()) / rest } else { 0.0 };
    }
    own.sort_by_key(|(b, _)| *b);
    let thousandths = |pts: f64| (pts / em.max(1e-3) * 1000.0).clamp(-1000.0, 10000.0).round();
    (thousandths(tracking), own.into_iter().map(|(b, need)| (b, thousandths(need - tracking))).collect())
}

/// The em the tracking of type `t` set `size` points is thousandths of, in points: the size as its
/// first run's Horizontal Scale draws it in horizontal type ([`vectorcraft_text::spacing_scale`]),
/// as a PDF scales its character spacing by its horizontal scaling (ISO 32000-1 §9.4.4).
fn spacing_em(t: &TextObject, size: f64) -> f64 {
    size * t.runs.first().map_or(1.0, |r| vectorcraft_text::spacing_scale(&r.style, t.vertical))
}

/// `runs` with tracking `tracking`, and each space at a byte offset of `spaces` (in order) a run
/// of its own with the tracking given with it.
fn tracked(runs: Vec<TextRun>, tracking: f64, spaces: &[(usize, f64)]) -> Vec<TextRun> {
    let mut out = Vec::with_capacity(runs.len() + 2 * spaces.len());
    let mut off = 0;
    for r in runs {
        let style = CharStyle { tracking, ..r.style };
        let end = off + r.text.len();
        let mut from = 0;
        for &(b, own) in spaces.iter().filter(|(b, _)| (off..end).contains(b)) {
            let at = b - off;
            let len = r.text.get(at..).and_then(|t| t.chars().next()).map_or(1, char::len_utf8);
            let (Some(before), Some(space)) = (r.text.get(from..at), r.text.get(at..at + len)) else { continue };
            if !before.is_empty() {
                out.push(TextRun { text: before.to_string(), style: style.clone(), inline: None });
            }
            out.push(TextRun { text: space.to_string(), style: CharStyle { tracking: own, ..style.clone() }, inline: None });
            from = at + len;
        }
        if let Some(rest) = r.text.get(from..).filter(|t| !t.is_empty()) {
            out.push(TextRun { text: rest.to_string(), style, inline: None });
        }
        off = end;
    }
    out
}

/// A space a file draws as a glyph: U+0020, the no-break spaces (U+00A0, U+202F) or one of the
/// fixed-width spaces U+2000 to U+200A (en, em, thin, hair and the others).
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\u{a0}' | '\u{2000}'..='\u{200a}' | '\u{202f}')
}

/// Whether the spaces of `text`, whose glyphs have ink in the file, have it in the font `look` is set
/// in too: one kept with the document (`file_font`) has the file's glyphs, an installed one its own.
pub(crate) fn draws_spaces(file_font: bool, look: &Look, text: &str) -> bool {
    let db = vectorcraft_text::FontDb::global();
    (file_font && !db.overrides_file_font(&look.family, &look.style))
        || db.face_version(&look.family, &look.style, look.version.as_deref()).is_some_and(|face| {
            let mut glyphs = text.chars().map(|c| face.glyph_for(c)).filter(|glyph| *glyph != 0);
            glyphs.any(|glyph| !db.outline(&face, glyph).elements().is_empty())
        })
}

/// Whether a run of `text` whose ink is `ink` ([`TextLine::run_inks`]) shows a stroke: spaces do where
/// their font draws them, also where their ink isn't known, and other whitespace only where it is.
fn shows_stroke(text: &str, ink: Rect) -> bool {
    !text.trim().is_empty() || (!text.is_empty() && ink != NOWHERE && (ink != EVERYWHERE || text.chars().all(is_space)))
}

/// The characters of `text` that show something: all but whitespace.
fn shown(text: &str) -> impl Iterator<Item = char> {
    text.chars().filter(|c| !c.is_whitespace())
}

fn round(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// Lower-case letters and digits only (`"Source Sans 3"` → `"sourcesans3"`).
fn norm(s: &str) -> String {
    s.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect()
}

/// `"TimesNewRoman"` → `"Times New Roman"`, `"SourceSans3"` → `"Source Sans 3"`.
fn spaced(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    let mut prev: Option<char> = None;
    for c in s.chars() {
        if let Some(p) = prev
            && ((p.is_ascii_lowercase() && c.is_ascii_uppercase()) || (p.is_ascii_alphabetic() && c.is_ascii_digit()))
        {
            out.push(' ');
        }
        out.push(c);
        prev = Some(c);
    }
    out
}

/// `name` without a PostScript name's trailing `PSMT`, `MT` or `PS`.
fn strip_ps(name: &str) -> &str {
    ["PSMT", "MT", "PS"].iter().find_map(|s| name.strip_suffix(s).filter(|r| !r.is_empty())).unwrap_or(name)
}

/// The families available, by [`norm`]ed name.
pub(crate) struct Families(HashMap<String, String>);

impl Families {
    pub fn available() -> Self {
        Self(vectorcraft_text::FontDb::global().families().into_iter().map(|f| (norm(&f), f)).collect())
    }

    /// The available families, excluding only those provided solely by a document's own font files.
    pub fn installed() -> Self {
        let db = vectorcraft_text::FontDb::global();
        if !db.has_document_faces() {
            return Self::available();
        }
        let names = db.families().into_iter().filter(|f| db.has_installed_family(f) || db.composite_font(f).is_some());
        Self(names.map(|f| (norm(&f), f)).collect())
    }

    /// Just the families `names`, for tests that mustn't depend on the fonts installed.
    #[cfg(test)]
    pub fn of(names: &[&str]) -> Self {
        Self(names.iter().map(|f| (norm(f), f.to_string())).collect())
    }

    /// The family and style of a font with base (PostScript) name `name`, or of weight `weight`
    /// and slant `italic` when the name has no style; whether the family is available.
    pub fn resolve(&self, name: &str, weight: Option<u32>, italic: bool) -> (String, String, bool) {
        let name = crate::import_scan::without_subset_tag(name);
        // LibHaru can repeat the style (DejaVuSans-Bold,Bold). Look up the face without
        // the repetition, but keep the comma style if the face itself names a family.
        let (name, family_style) = match name.rsplit_once(',') {
            Some((face, style)) if face.rsplit_once('-').is_some_and(|(_, suffix)| suffix.eq_ignore_ascii_case(style)) && is_style(style) => {
                (face, style)
            }
            _ => (name, ""),
        };
        // An installed face of that exact PostScript name: its own family and style.
        if let Some((family, style)) = vectorcraft_text::FontDb::global().by_postscript_name(name) {
            return (family, style, true);
        }
        // The longest part of the name before a hyphen (or the comma of `Arial,Bold`, ISO 32000-1
        // §9.6.3) that names an available family, the rest its style: a family can hold hyphens
        // (`Noto-Sans-Bold` is Noto Sans, Bold). The name is the file's: a few cuts from its end are
        // enough for any family, and each costs a pass over the name.
        let cuts = std::iter::once(name.len()).chain(name.rmatch_indices(['-', ',']).map(|(i, _)| i).take(16));
        for cut in cuts {
            let (fam, style) = (name.get(..cut).unwrap_or(name), name.get(cut + 1..).unwrap_or(family_style));
            if let Some(f) = [fam, strip_ps(fam)].iter().find_map(|f| self.0.get(&norm(f)).cloned()) {
                return (f, style_of(style, weight, italic), true);
            }
        }
        // Not available: split at a comma, or before the first part that is a style
        // (`Helvetica-BoldOblique`, `Noto-Sans-Bold`, `AGaramondPro-Bold-SC700`); otherwise the
        // whole name is the family (`Noto-Sans`, `MS-PGothic`).
        let (fam, style) = match name.split_once(',') {
            Some(split) => split,
            None => match style_split(name) {
                Some(i) => (name.get(..i).unwrap_or(name), name.get(i + 1..).unwrap_or("")),
                None => (name, ""),
            },
        };
        let family = spaced(strip_ps(fam)).split(['-', ' ']).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
        (family, style_of(style, weight, italic), false)
    }
}

/// The style a PostScript name's `style` part names, or the one of weight `weight` and slant
/// `italic` when the part names none (`Roman`, `Book`…).
fn style_of(style: &str, weight: Option<u32>, italic: bool) -> String {
    match spaced(strip_ps(style)).as_str() {
        "" | "Roman" | "Book" | "Normal" | "Plain" => match (weight.is_some_and(|w| w >= 600) || style.contains("Bold"), italic) {
            (true, true) => "Bold Italic".to_string(),
            (true, false) => "Bold".to_string(),
            (false, true) => "Italic".to_string(),
            (false, false) => "Regular".to_string(),
        },
        s => s.to_string(),
    }
}

/// Where a PostScript font name splits into family and style: the offset of the hyphen before its
/// first part that names a style ([`is_style`]; a trailing `PSMT`, `MT` or `PS` ignored), as a
/// family can hold hyphens. `28-Days-Later-Regular` splits at 13, before `Regular`;
/// `Black-Ops-One` has no such hyphen.
pub fn style_split(name: &str) -> Option<usize> {
    let style_at = |i: usize| name.get(i + 1..).and_then(|rest| rest.split('-').next()).is_some_and(|part| is_style(strip_ps(part)));
    name.match_indices('-').map(|(i, _)| i).find(|&i| style_at(i))
}

/// Whether `s` is made of style words and their usual abbreviations (`BoldOblique`, `SemiboldIt`,
/// `XBold`, `W6`), any case: the last part of a font name that names its style.
fn is_style(s: &str) -> bool {
    const WORDS: &str = "bd bk black blk bold book cn cnd compressed con condensed demi ex expanded ext extended extra hairline heavy hv it ita italic light lt md \
                         med medium narrow normal obl oblique plain reg regular rg roman sb semi slanted smb super th thin ul ultra w wide x xb xl";
    let s = s.to_ascii_lowercase();
    let s = s.as_bytes();
    // Which starts of `s` the words and digit runs before them reach (a word break, so
    // `XBold` is X, Bold even though `xb` also starts it).
    let mut reached = vec![false; s.len() + 1];
    if let Some(r) = reached.first_mut() {
        *r = !s.is_empty();
    }
    for i in 0..s.len() {
        if !reached.get(i).copied().unwrap_or(false) {
            continue;
        }
        let rest = s.get(i..).unwrap_or_default();
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let ends = WORDS.split_ascii_whitespace().filter(|w| rest.starts_with(w.as_bytes())).map(|w| i + w.len());
        for end in ends.chain((digits > 0).then_some(i + digits)) {
            if let Some(r) = reached.get_mut(end) {
                *r = true;
            }
        }
    }
    reached.last().copied().unwrap_or(false)
}

/// The parts of the line `chars` (each with the index of its run) that stay as they are when the line is
/// put in logical order: each character that a glyph's own mapping gave, and each run of `authored`
/// characters, the replacement text of one ActualText span, which is in logical order already.
fn ordered_units(chars: &[(char, usize)], authored: &[bool]) -> Vec<std::ops::Range<usize>> {
    let mut units: Vec<std::ops::Range<usize>> = Vec::with_capacity(chars.len());
    let mut last = None;
    for (i, &(_, run)) in chars.iter().enumerate() {
        let span = authored.get(i).copied().unwrap_or(false).then_some(run);
        match units.last_mut() {
            Some(unit) if span.is_some() && span == last => unit.end = i + 1,
            _ => units.push(i..i + 1),
        }
        last = span;
    }
    units
}

/// Puts the text of line `t` in logical order ([`to_logical`]), and its `slots` with it. In a `file_font` the
/// characters of each glyph stay as the font's map gives them.
fn line_to_logical(
    t: &mut TextObject,
    authored: &[bool],
    slots: &mut Vec<Option<Slot>>,
    file_font: bool,
    file_glyph_text: &HashMap<usize, String>,
) -> Option<Vec<usize>> {
    if file_font {
        return to_logical(t, authored, Some(slots), file_glyph_text);
    }
    let order = to_logical(t, authored, None, file_glyph_text)?;
    if order.len() == slots.len() {
        *slots = slots_in_order(slots, &order);
    }
    Some(order)
}

/// The `slots` of a line's characters in the `order` they are read in, which has for each character the index
/// it had as drawn. The slot of a glyph is at the character of it that is read first.
fn slots_in_order(slots: &[Option<Slot>], order: &[usize]) -> Vec<Option<Slot>> {
    let mut read_at = vec![usize::MAX; slots.len()];
    for (read, &drawn) in order.iter().enumerate() {
        if let Some(at) = read_at.get_mut(drawn) {
            *at = read;
        }
    }
    let mut ordered = vec![None; slots.len()];
    for (drawn, slot) in slots.iter().enumerate() {
        if let Some(slot) = slot
            && let Some(first) = read_at.iter().skip(drawn).take(slot.characters).min()
            && let Some(place) = ordered.get_mut(*first)
        {
            *place = Some(*slot);
        }
    }
    ordered
}

/// Hebrew or Arabic comes from a PDF in visual order (each glyph where it is drawn): put `t`'s text
/// back in logical order, with the paragraph direction that shows it as drawn and its brackets as they are
/// typed. The replacement text of an ActualText span is `authored`: it moves whole. A bracket without a
/// partner is settled last, by where the line as it is read has it. It returns the index that each character
/// of the text had before, or `None` when the text has no right-to-left letters.
fn to_logical(
    t: &mut TextObject,
    authored: &[bool],
    slots: Option<&mut Vec<Option<Slot>>>,
    file_glyph_text: &HashMap<usize, String>,
) -> Option<Vec<usize>> {
    let plain = t.plain_text();
    let (_, right_to_left) = vectorcraft_text::logical_order(&plain)?;
    let mut chars: Vec<(char, usize)> = t.runs.iter().enumerate().flat_map(|(i, r)| r.text.chars().map(move |c| (c, i))).collect();
    let units = ordered_units(&chars, authored);
    let unit_text = |unit: &std::ops::Range<usize>| -> String { chars.get(unit.clone()).unwrap_or_default().iter().map(|(c, _)| c).collect() };
    let texts: Vec<String> = units.iter().map(unit_text).collect();
    // Without right-to-left units, a span of left-to-right text has a few right-to-left letters.
    let read = vectorcraft_text::reading_order(&texts).unwrap_or_else(|| vectorcraft_text::ReadingOrder {
        order: (0..units.len()).collect(),
        right_to_left,
        turned: vec![],
    });
    let mut order: Vec<usize> = read.order.iter().filter_map(|&unit| units.get(unit)).flat_map(Clone::clone).collect();
    let mut turned = vec![false; chars.len()];
    for (unit, right_to_left) in units.iter().zip(read.turned) {
        if let Some(turned) = turned.get_mut(unit.start) {
            *turned = right_to_left && authored.get(unit.start) != Some(&true);
        }
    }
    let direction = if read.right_to_left { ParaDirection::RightToLeft } else { ParaDirection::LeftToRight };
    let mut unpaired = crate::import::type_pairs(&mut chars, &turned, authored);
    if let Some(slots) = slots
        && slots.len() == chars.len()
        && order.len() == chars.len()
    {
        order = reorder_file_glyphs(slots, order, &mut chars, &mut unpaired, file_glyph_text);
    }
    crate::import::type_unpaired(&mut chars, &order, &unpaired, direction);
    let mut runs: Vec<(usize, String)> = Vec::with_capacity(t.runs.len());
    for &(c, i) in order.iter().filter_map(|&k| chars.get(k)) {
        match runs.last_mut() {
            Some((run, text)) if *run == i => text.push(c),
            _ => runs.push((i, c.to_string())),
        }
    }
    let runs = runs.into_iter().filter_map(|(i, text)| Some(TextRun { text, style: t.runs.get(i)?.style.clone(), inline: None })).collect();
    t.runs = runs;
    t.para.direction = Some(direction);
    Some(order)
}

/// Keep each file glyph together while applying the logical order to its characters. Those that its character
/// map gives are typed already, so none of them stays `unpaired`.
fn reorder_file_glyphs(
    slots: &mut Vec<Option<Slot>>,
    order: Vec<usize>,
    chars: &mut [(char, usize)],
    unpaired: &mut [bool],
    file_glyph_text: &HashMap<usize, String>,
) -> Vec<usize> {
    let mut glyph_start = vec![None; slots.len()];
    for (i, slot) in slots.iter().enumerate() {
        if let Some(slot) = slot
            && let Some(members) = glyph_start.get_mut(i..i.saturating_add(slot.characters))
        {
            members.fill(Some(i));
        }
    }
    let mut logical_position = vec![0; slots.len()];
    for (position, &i) in order.iter().enumerate() {
        logical_position[i] = position;
    }
    let mut emitted = vec![false; slots.len()];
    let mut reordered = Vec::with_capacity(slots.len());
    let mut indices = Vec::with_capacity(slots.len());
    for i in order {
        let Some(start) = glyph_start[i] else {
            reordered.push(None);
            indices.push(i);
            continue;
        };
        if !std::mem::replace(&mut emitted[start], true)
            && let Some(slot) = slots[start]
        {
            let offset = indices.len();
            reordered.push(Some(slot));
            reordered.extend(std::iter::repeat_n(None, slot.characters.saturating_sub(1)));
            indices.extend(start..start + slot.characters);
            if let Some(text) = file_glyph_text.get(&slot.glyph) {
                for (index, character) in (start..start + slot.characters).zip(text.chars()) {
                    chars[index].0 = character;
                    unpaired[index] = false;
                }
            } else {
                indices[offset..].sort_unstable_by_key(|&j| logical_position[j]);
            }
        }
    }
    *slots = reordered;
    indices
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import_forms::{FormSearch, draws_forms};

    #[test]
    fn replacement_text_moves_whole_among_the_letters_of_its_line() {
        let mut text = TextObject::point(Point::ORIGIN, "(א(ב", CharStyle::default());
        to_logical(&mut text, &[false, false, true, true], None, &HashMap::new());
        assert_eq!(text.plain_text(), "(בא)", "only the bracket of the ordinary stretch is turned");
    }

    /// Each span is a run of its own, and the last one drawn, on the right, is read first.
    #[test]
    fn spans_next_to_each_other_are_read_from_the_right() {
        let read = |runs: &[(&str, bool)]| {
            let mut text = TextObject::point(Point::ORIGIN, "", CharStyle::default());
            text.runs = runs.iter().map(|(run, _)| TextRun { text: (*run).into(), style: CharStyle::default(), inline: None }).collect();
            let authored: Vec<bool> = runs.iter().flat_map(|(run, authored)| run.chars().map(|_| *authored)).collect();
            to_logical(&mut text, &authored, None, &HashMap::new());
            (text.plain_text(), text.para.direction)
        };
        let right_to_left = Some(ParaDirection::RightToLeft);
        assert_eq!(read(&[("םו", false), ("לש", true), ("בא", true), (" ", false), ("ג", true)]), ("ג באלשום".into(), right_to_left));
        assert_eq!(read(&[("12", true), (" ", false), ("ב", true), ("א", false)]), ("אב 12".into(), right_to_left));
        assert_eq!(read(&[("PDF ", false), ("שלום עולם", true)]), ("שלום עולם PDF".into(), right_to_left), "all its letters count");
        assert_eq!(read(&[("ab א", true), (" c", false)]), ("ab א c".into(), Some(ParaDirection::LeftToRight)));
    }

    /// `visual` as a line of type is read, its characters at `authored` from an ActualText.
    fn read(visual: &str, authored: &[usize]) -> String {
        let mut text = TextObject::point(Point::ORIGIN, visual, CharStyle::default());
        let flags: Vec<bool> = (0..visual.chars().count()).map(|i| authored.contains(&i)).collect();
        to_logical(&mut text, &flags, None, &HashMap::new());
        text.plain_text()
    }

    /// A bracket without a partner is the one that the layout draws as the file does, in the line as it is
    /// read: with the number on the right, only a line that is read from the right is drawn so.
    #[test]
    fn an_unpaired_bracket_is_typed_as_the_line_draws_it() {
        assert_eq!(read("Aא(1", &[]), "1)אA");
        assert_eq!(read("Aא«1", &[]), "1»אA");
        assert_eq!(read("(א", &[]), "א)");
        assert_eq!(read(")א(", &[]), ")א(");
        assert_eq!(read("A(א", &[0]), "A(א");
        // On the right of right-to-left authored text it is read first.
        assert_eq!(read("שלום(", &[0, 1, 2, 3]), ")שלום");
        // As drawn, the two would make a pair in the line as it is read, and as typed they don't.
        assert_eq!(read("אA)A(", &[]), ")A)Aא");
        assert_eq!(read("א)A(A", &[]), "A(A(א");
    }

    #[test]
    fn paired_brackets_stay_a_pair() {
        assert_eq!(read("Aא(1)", &[]), "(1)אA");
        // The line has more right-to-left letters, so it is read from the right.
        assert_eq!(read("Aאב «1» 2", &[]), "2 «1» באA");
        assert_eq!(read("Aאב »1« 2", &[]), "2 »1« באA");
        assert_eq!(read("A(אbב)", &[0, 3]), "A(אbב)");
        assert_eq!(read("abc (םולש)", &[0, 1, 2, 3]), "abc (שלום)");
        // The word between them is authored, and they are drawn around it.
        assert_eq!(read("(שלום)", &[1, 2, 3, 4]), "(שלום)");
        // The first one is authored too.
        assert_eq!(read("A (א) ב", &[0, 1, 2, 3, 6]), "A (א) ב");
    }

    /// The character map of a glyph gives its bracket as it is typed.
    #[test]
    fn a_retained_ligature_keeps_its_unpaired_bracket() {
        let mut text = TextObject::point(Point::ORIGIN, "(אב", CharStyle::default());
        let mut slots = vec![Some(Slot { glyph: 0, advance: None, characters: 2 }), None, Some(Slot { glyph: 1, advance: None, characters: 1 })];
        to_logical(&mut text, &[false; 3], Some(&mut slots), &HashMap::from([(0, "א)".into())]));
        assert_eq!(text.plain_text(), "בא)");
    }

    #[test]
    fn a_retained_mixed_direction_ligature_keeps_its_cmap_order() {
        let mut text = TextObject::point(Point::ORIGIN, "A1א", CharStyle::default());
        let mut slots = vec![Some(Slot { glyph: 0, advance: None, characters: 1 }), Some(Slot { glyph: 1, advance: None, characters: 2 }), None];
        let cmap = HashMap::from([(1, "א1".into())]);
        to_logical(&mut text, &[false; 3], Some(&mut slots), &cmap);
        assert_eq!(text.plain_text(), "Aא1");
        assert_eq!(slots[1].map(|slot| (slot.glyph, slot.characters)), Some((1, 2)));
        assert!(slots[2].is_none());
    }

    /// The slot of a glyph with two letters is at the letter that is read first, whichever side they are read from.
    #[test]
    fn a_ligature_has_its_slot_at_the_letter_read_first() {
        let slot = |glyph, characters| Some(Slot { glyph, advance: None, characters });
        let drawn = [slot(0, 1), slot(1, 2), None, slot(2, 1)];
        for (order, want) in [
            ([0, 1, 2, 3], [Some(0), Some(1), None, Some(2)]),
            ([3, 1, 2, 0], [Some(2), Some(1), None, Some(0)]),
            ([3, 2, 1, 0], [Some(2), Some(1), None, Some(0)]),
        ] {
            let read: Vec<Option<usize>> = slots_in_order(&drawn, &order).iter().map(|slot| slot.map(|slot| slot.glyph)).collect();
            assert_eq!(read, want, "{order:?}");
        }
    }

    /// In a line that is read from the right, the letters that the file draws one by one stay apart and the
    /// ligature that it draws stays whole, each at its place in reading order.
    #[test]
    fn letters_drawn_one_by_one_stay_apart_in_a_right_to_left_line() {
        let style = CharStyle { font_family: "Source Serif 4".into(), ..CharStyle::default() };
        // From the left: one glyph for each character, except for "fi", which is one glyph.
        let mut line = TextObject::point(Point::ORIGIN, "office fit לודג םלוע םולש", style);
        let mut slots = drawn(&line).slots;
        let ligature = "office ".len();
        slots[ligature] = Some(Slot { glyph: ligature, advance: None, characters: 2 });
        slots[ligature + 1] = None;
        line_to_logical(&mut line, &[false; 25], &mut slots, false, &HashMap::new()).expect("the line has right-to-left letters");
        assert_eq!(line.plain_text(), "שלום עולם גדול office fit");
        let spacing = Spacing { slots, ..drawn(&line) };
        space_line(&mut line, &spacing);
        let runs: Vec<(&str, String)> = line.runs.iter().map(|run| (run.text.as_str(), run.style.features.join(" "))).collect();
        assert_eq!(runs, [("שלום עולם גדול ", String::new()), ("office", "-liga".into()), (" fit", String::new())]);
    }

    /// The layout of `text` in a font with ligatures, with the OpenType features `features`.
    fn laid_out(text: &str, features: &str) -> TextLayout {
        let features = features.split_whitespace().map(str::to_string).collect();
        let style = CharStyle { font_family: "Source Serif 4".into(), features, ..CharStyle::default() };
        vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &TextObject::point(Point::ORIGIN, text, style))
    }

    /// A mark counts with its letter, whichever glyph of the file draws it: letters that the font joins are
    /// found with a mark below them too, and the mark below a ligature of the file is in that ligature. It makes
    /// no difference whether the font gives the mark a width.
    #[test]
    fn a_mark_counts_with_its_letter_in_a_ligature() {
        // The text, how many characters the glyph that starts at each character shows in the file, the features,
        // the characters that the font joins, and those in a ligature of the file.
        type Row = (&'static str, &'static [usize], &'static str, &'static str, &'static str);
        let rows: [Row; _] = [
            ("fit", &[1, 1, 1], "", "fi", ""),
            ("fi\u{331}t", &[1, 1, 1, 1], "", "fi\u{331}", ""),
            ("fi\u{331}t", &[1, 2, 0, 1], "", "fi\u{331}", ""),
            ("fi\u{331}t", &[1, 1, 1, 1], "-liga", "", ""),
            ("fi\u{331}t", &[2, 0, 1, 1], "", "", "fi\u{331}"),
            ("fi\u{331}t", &[3, 0, 0, 1], "", "", "fi\u{331}"),
            ("ffi\u{331}t", &[4, 0, 0, 0, 1], "", "", "ffi\u{331}"),
            ("f\u{331}it", &[3, 0, 0, 1], "", "", "f\u{331}i"),
            ("fi\u{331} t", &[3, 0, 0, 0, 0], "", "", "fi\u{331}"),
            ("ti\u{331}", &[1, 1, 1], "", "", ""),
        ];
        for (text, glyphs, features, joined, in_ligature) in rows {
            let chars: Vec<(usize, char)> = text.char_indices().collect();
            let shared = letters_in_ligatures(&chars, glyphs);
            let shared: String = chars.iter().zip(shared).filter(|(_, shared)| *shared).map(|((_, c), _)| *c).collect();
            assert_eq!(shared, in_ligature, "the letters of {text:?} in a ligature, drawn as {glyphs:?}");

            let laid = laid_out(text, features);
            let marks = laid.glyphs.iter().filter(|glyph| glyph.width == 0.0).count();
            assert_eq!(marks, text.matches('\u{331}').count(), "the glyphs of {text:?} without a width are those of its marks");
            let face = vectorcraft_text::FontDb::global().face_by_id(laid.glyphs[0].font_id).expect("the font of the text");
            let (space, other_mark) = (face.glyph_for(' '), face.glyph_for('\u{323}'));
            assert_ne!(other_mark, face.glyph_for('\u{331}'), "two marks with a glyph each");
            let with_marks = |change: &dyn Fn(&mut PositionedGlyph)| {
                let mut laid = laid.clone();
                laid.glyphs.iter_mut().filter(|glyph| glyph.width == 0.0).for_each(change);
                laid
            };
            let layouts = [
                ("a mark without a width", laid.clone()),
                ("a mark with an advance", with_marks(&|glyph| (glyph.width, glyph.advance) = (3.0, 3.0))),
                ("another glyph for the mark", with_marks(&|glyph| (glyph.width, glyph.advance, glyph.gid) = (3.0, 3.0, other_mark))),
                ("an advance without a width", with_marks(&|glyph| (glyph.advance, glyph.gid) = (3.0, space))),
                // A joiner is drawn with the glyph of a space.
                ("a space without an advance", with_marks(&|glyph| (glyph.width, glyph.gid) = (3.0, space))),
            ];
            for (mark, laid) in layouts {
                let found = joined_letters(&chars, glyphs, &laid);
                let found: String = found.into_iter().flat_map(|letters| chars[letters].iter().map(|(_, c)| *c)).collect();
                assert_eq!(found, joined, "the joined letters of {text:?} drawn as {glyphs:?} with {features:?} and {mark}");
            }
        }
    }

    /// The font joins the letters around a virama with its ligatures off too, so they are not letters to set apart.
    #[test]
    fn letters_joined_by_a_virama_are_no_ligature() {
        let mut laid = laid_out("fi", "");
        assert_eq!(laid.glyphs.len(), 1, "one glyph for two letters");
        // How many ligatures there are in `text` when that glyph shows all of it.
        let mut joined = |text: &str, glyphs: &[usize]| {
            laid.glyphs[0].len = text.len();
            let chars: Vec<(usize, char)> = text.char_indices().collect();
            joined_letters(&chars, glyphs, &laid).len()
        };
        assert_eq!(joined("कष", &[1, 1]), 1);
        assert_eq!(joined("क\u{94d}ष", &[1, 1, 1]), 0);
    }

    /// A glyph of two bars that cross is outlined by the bars, by their merged outline and by that
    /// outline left open, but not by a frame around it or a line across it, which have the same box.
    #[test]
    fn a_glyphs_outline_has_its_area_as_well_as_its_box() {
        let path = |parts: &[&[(f64, f64)]], close: bool| {
            let mut path = BezPath::new();
            for part in parts {
                for (i, &p) in part.iter().enumerate() {
                    if i == 0 { path.move_to(p) } else { path.line_to(p) }
                }
                if close {
                    path.close_path();
                }
            }
            path
        };
        let bars = path(&[&[(4.0, 0.0), (6.0, 0.0), (6.0, 10.0), (4.0, 10.0)], &[(0.0, 3.0), (10.0, 3.0), (10.0, 5.0), (0.0, 5.0)]], true);
        let merged: &[(f64, f64)] = &[
            (4.0, 0.0),
            (6.0, 0.0),
            (6.0, 3.0),
            (10.0, 3.0),
            (10.0, 5.0),
            (6.0, 5.0),
            (6.0, 10.0),
            (4.0, 10.0),
            (4.0, 5.0),
            (0.0, 5.0),
            (0.0, 3.0),
            (4.0, 3.0),
        ];
        let (ink, area) = (bars.bounding_box(), OutlineArea::of(&bars));
        assert!((area.net - 40.0).abs() < 1e-9, "{area:?}");
        // A ring whose counter turns the other way, and one whose counter turns the same way.
        let outer: &[(f64, f64)] = &[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let ring = path(&[outer, &[(2.0, 2.0), (2.0, 8.0), (8.0, 8.0), (8.0, 2.0)]], true);
        let turned = path(&[outer, &[(2.0, 2.0), (8.0, 2.0), (8.0, 8.0), (2.0, 8.0)]], true);
        let ring_area = OutlineArea::of(&ring);
        assert!((ring_area.net - 64.0).abs() < 1e-9, "{ring_area:?}");
        assert!(outlines_glyph(&turned, ink, &ring_area));
        assert!(!outlines_glyph(&ink.to_path(0.1), ink, &ring_area), "a frame");
        // A frame with a line across it has two parts, of 100 and 0; a ring with two corners cut off
        // has two that add up to as much, 91 and 9.
        let crossed = path(&[outer, &[(0.0, 0.0), (10.0, 10.0)]], true);
        let cut: &[(f64, f64)] = &[(3.0, 0.0), (10.0, 0.0), (10.0, 7.0), (7.0, 10.0), (0.0, 10.0), (0.0, 3.0)];
        let cut = path(&[cut, &[(4.0, 4.0), (4.0, 7.0), (7.0, 7.0), (7.0, 4.0)]], true);
        assert!(!outlines_glyph(&crossed, ink, &OutlineArea::of(&cut)), "a crossed frame");
        let away = Affine::translate((300.0, 200.0));
        for (name, shape, same) in [
            ("bars", bars.clone(), true),
            ("merged", path(&[merged], true), true),
            ("merged, open", path(&[merged], false), true),
            ("frame", ink.to_path(0.1), false),
            ("line", path(&[&[(0.0, 0.0), (10.0, 10.0)]], false), false),
        ] {
            assert_eq!(outlines_glyph(&shape, ink, &area), same, "{name}");
            assert_eq!(outlines_glyph(&(away * shape), ink + Vec2::new(300.0, 200.0), &area), same, "{name}, away from the origin");
        }
    }

    /// The spacing of `t`, drawn with a glyph for each character, on a line of no known length.
    fn drawn(t: &TextObject) -> Spacing {
        Spacing {
            undrawn: 0,
            runs: t.runs.clone(),
            slots: (0..t.plain_text().chars().count()).map(|glyph| Some(Slot { glyph, advance: None, characters: 1 })).collect(),
            along: None,
            slant: 0.0,
            size: 12.0,
            length: f64::NAN,
            gaps: vec![],
            syllables: None,
            forms: BTreeMap::new(),
            back: Affine::IDENTITY,
        }
    }

    #[test]
    fn spacing_in_a_file_font_restores_the_files_stroke_origin() {
        use vectorcraft_doc::{FILE_FONT_MIME, ImageBlob};
        use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

        let family = "PDF Stroke Origin Test".to_string();
        let style = "Regular".to_string();
        let info = FileFontInfo { family: family.clone(), style: style.clone(), ..Default::default() };
        let glyph = FileGlyph { ch: 'x', outline: Rect::new(0.0, 0.0, 500.0, 600.0).to_path(0.1), advance: 600.0 };
        let blob = ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &[glyph]).unwrap());
        let fonts = vec![FileFont { family: family.clone(), style: style.clone(), key: "stroke-font".into() }];
        let mut stroke = TextObject::point(Point::new(20.0, 100.0), "x", CharStyle { font_family: family, font_style: style, ..Default::default() });
        let original = stroke.xf;
        let spacing = Spacing { back: Affine::translate((45.0, 12.0)), ..drawn(&stroke) };
        stroke.xf *= spacing.back.inverse();

        assert!(set_in_file_fonts(&mut stroke, &spacing, fonts, &HashMap::from([("stroke-font".into(), blob)])));
        assert_eq!(stroke.xf * Point::ORIGIN, original * Point::ORIGIN);
    }

    /// Strokes over some characters of a line go where the line draws those once one of the two is in
    /// the file's font, also past a stroke over all its characters, where they are clipped to their
    /// page, and only on their own line.
    #[test]
    fn strokes_are_set_on_a_line_spaced_again() {
        let style = CharStyle { tracking: 200.0, ..CharStyle::default() };
        let line = TextObject::point(Point::new(20.0, 100.0), "ABC", style.clone());
        let origins = |t: &TextObject| -> Vec<Point> {
            let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
            laid.glyphs.iter().map(|g| t.xf * g.xf * Point::ORIGIN).collect()
        };
        let there = origins(&line);
        for (kept, clipped) in [(true, false), (true, true), (false, false)] {
            let mut line = line.clone();
            line.file_fonts = kept.then(|| Box::new(FileFonts::new(vec![], "ABC")));
            let whole = TextObject::point(Point::new(20.0, 100.0), "ABC", style.clone());
            let own = TextObject::point(Point::new(300.0, 100.0), "C", CharStyle::default());
            let node = |id: u64, t: &TextObject| {
                let of = |id: u64| Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t.clone()))));
                // The clipping object, then the type.
                let group = NodeKind::Group { children: vec![of(id + 20), of(id)], clip: true };
                if clipped { Arc::new(Node::new(NodeId(id + 10), group)) } else { of(id) }
            };
            let mut nodes = vec![node(1, &line), node(2, &whole), node(3, &own), node(4, &own)];
            let over = |over, over_from| LineFacts { over, over_from, ..LineFacts::default() };
            let lines = HashMap::from([
                (NodeId(1), LineFacts::default()),
                (NodeId(2), over(Some(NodeId(1)), None)),
                (NodeId(3), over(Some(NodeId(1)), Some(2))),
                (NodeId(4), over(Some(NodeId(9)), Some(2))),
            ]);
            set_strokes_on_lines(&mut nodes, &lines);
            let first = |n: &Arc<Node>| if let NodeKind::Text(t) = &unclipped(n).kind { origins(t)[0] } else { panic!("{:?}", n.kind) };
            let apart = first(&nodes[2]).distance(there[2]);
            let near = if kept { apart < 0.01 } else { apart > 1.0 };
            assert!(near, "{apart} points from the C of the line, kept: {kept}, clipped: {clipped}");
            assert_eq!(first(&nodes[1]), there[0]);
            assert!(first(&nodes[3]).distance(there[2]) > 1.0, "the stroke of another line");
        }
    }

    /// The left and right parts of the Bengali vowel sign O, drawn on both sides of Ka, are read as
    /// the one character for it (U+09CB), before the second Ka.
    #[test]
    fn a_vowel_drawn_in_two_parts_is_read_as_one_character() {
        let t = TextObject::point(Point::ORIGIN, "\u{09C7}\u{0995}\u{09BE}\u{0995}", CharStyle::default());
        let read = in_reading_order(&t, drawn(&t)).expect("the signs belong to the first Ka");
        assert_eq!(read.plain_text(), "\u{0995}\u{09CB}\u{0995}");
    }

    /// The spaces after vowels drawn in two parts keep the spacing of their own: each is a run apart,
    /// at its place in the shorter text.
    #[test]
    fn spaces_after_vowels_drawn_in_two_parts_keep_their_spacing() {
        let t = TextObject::point(Point::ORIGIN, "\u{09C7}\u{0995}\u{09BE} \u{09C7}\u{0995}\u{09BE} \u{0995}", CharStyle::default());
        let spacing = Spacing { length: 1000.0, gaps: vec![(9, 30.0), (19, 30.0)], ..drawn(&t) };
        let read = in_reading_order(&t, spacing).expect("the signs belong to the Ka between them");
        let runs: Vec<&str> = read.runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(runs, ["\u{0995}\u{09CB}", " ", "\u{0995}\u{09CB}", " ", "\u{0995}"]);
    }

    /// A vowel sign in one color and its consonant in another make no syllable of one look, so the
    /// line has no reading order that keeps both. In one color they have.
    #[test]
    fn a_syllable_drawn_in_two_colors_has_no_reading_order() {
        let mut t = TextObject::point(Point::ORIGIN, "\u{093F}\u{0915}", CharStyle::default());
        let read = in_reading_order(&t, drawn(&t)).expect("the sign belongs to the Ka");
        assert_eq!(read.plain_text(), "\u{0915}\u{093F}");
        let run = |text: &str, fill| TextRun { text: text.into(), style: CharStyle { fill, ..CharStyle::default() }, inline: None };
        let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        t.runs = vec![run("\u{093F}", CharStyle::default().fill), run("\u{0915}", red)];
        assert_eq!(in_reading_order(&t, drawn(&t)), None);
    }

    /// A syllable in one look is put in reading order also where its characters have different features or a
    /// glyph of their own. Each character keeps its form, and the sign for a vowel drawn in two parts has that of
    /// the left part.
    #[test]
    fn the_characters_of_a_syllable_keep_their_forms_in_reading_order() {
        let chosen = || {
            let db = vectorcraft_text::FontDb::global();
            let face = db.face("Source Sans 3", "Regular").expect("a bundled face");
            CharStyle { glyph_alternate: Some(face.choice('\u{0915}', 5)), ..CharStyle::default() }
        };
        let plain = CharStyle::default;
        let set = || CharStyle { features: vec!["ss01".into()], ..CharStyle::default() };
        for (drawn_runs, read_runs) in [
            (vec![("\u{093F}", plain()), ("\u{0915}", set())], vec![("\u{0915}", set()), ("\u{093F}", plain())]),
            (vec![("\u{093F}", set()), ("\u{0915}\u{0915}", plain())], vec![("\u{0915}", plain()), ("\u{093F}", set()), ("\u{0915}", plain())]),
            (vec![("\u{093F}", plain()), ("\u{0915}", chosen())], vec![("\u{0915}", chosen()), ("\u{093F}", plain())]),
            (vec![("\u{09C7}", plain()), ("\u{0995}", set()), ("\u{09BE}", plain())], vec![("\u{0995}", set()), ("\u{09CB}", plain())]),
        ] {
            let mut t = TextObject::point(Point::ORIGIN, "", CharStyle::default());
            t.runs = drawn_runs.iter().map(|(text, style)| TextRun::new(*text, style.clone())).collect();
            let read = in_reading_order(&t, drawn(&t)).expect("the signs belong to the first consonant");
            let forms = |style: &CharStyle| (style.features.clone(), style.glyph_alternate.clone());
            let found: Vec<_> = read.runs.iter().map(|run| (run.text.as_str(), forms(&run.style))).collect();
            let wanted: Vec<_> = read_runs.iter().map(|(text, style)| (*text, forms(style))).collect();
            assert_eq!(found, wanted);
        }
    }

    /// A vowel drawn in two parts has no reading order when a glyph is chosen for its left or its right part. The
    /// one character for both has no such glyph. A glyph chosen for the consonant between them stays.
    #[test]
    fn a_vowel_with_a_glyph_chosen_for_one_part_has_no_reading_order() {
        let face = vectorcraft_text::FontDb::global().face("Source Sans 3", "Regular").expect("a bundled face");
        let parts = ['\u{09C7}', '\u{0995}', '\u{09BE}'];
        for (chosen, read) in [(0, None), (1, Some("\u{0995}\u{09CB}")), (2, None)] {
            let mut t = TextObject::point(Point::ORIGIN, "", CharStyle::default());
            let style = |i: usize, c: char| CharStyle { glyph_alternate: (i == chosen).then(|| face.choice(c, 5)), ..CharStyle::default() };
            t.runs = parts.iter().enumerate().map(|(i, &c)| TextRun::new(c.to_string(), style(i, c))).collect();
            assert_eq!(in_reading_order(&t, drawn(&t)).map(|t| t.plain_text()).as_deref(), read, "a glyph for character {chosen}");
        }
    }

    /// Of the whitespace a line ends with, what no glyph draws isn't measured, nor in horizontal type
    /// what is drawn past its length. Glyphs outside an ActualText span count like those in one.
    #[test]
    fn end_whitespace_outside_a_lines_length_is_undrawn() {
        use TextContent::{Actual, Divided, Mapped, Pen};
        let look = Look {
            font: 1,
            family: "Source Sans 3".into(),
            style: "Regular".into(),
            version: None,
            size: 20.0,
            h_scale: 100.0,
            fill: Some(Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 0.0))),
            stroke: None,
            overprint_fill: false,
            overprint_stroke: false,
        };
        // Glyphs given as the text they take and whether they show nothing. They advance one em
        // each, but those that show nothing start `gap` points on and advance `space`.
        let spaced = |upright: bool, (gap, space): (f64, f64), glyphs: &[(TextContent<'_>, bool)]| {
            let at = |along: f64| {
                let origin = if upright { Point::new(100.0, along) } else { Point::new(along, 100.0) };
                Placement { origin, dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 }
            };
            let mut line = TextLine::new(at(0.0), 1.0);
            line.file_font = true;
            let mut along = 0.0;
            for (i, &(content, blank)) in glyphs.iter().enumerate() {
                let (before, advance) = if blank { (gap, space) } else { (0.0, 20.0) };
                along += before;
                let (at, top) = (at(along), Upright { top: at(along).origin, advance: None });
                along += advance;
                let added = match (content, upright) {
                    (Mapped(text), true) => line.push_upright(&look, at, 1.0, top, text),
                    (Mapped(text), false) => line.push(&look, at, 1.0, advance, text),
                    (_, true) => line.push_upright_content(&look, at, 1.0, top, content),
                    (_, false) => line.push_content(&look, at, 1.0, advance, content),
                };
                assert!(added, "glyph {i} goes on the line");
                if !matches!(content, Mapped(_)) {
                    line.note_spaces(blank.then_some(1));
                }
            }
            let (.., facts) = line.finish().expect("a line of type");
            let spacing = facts.respace.expect("its spacing");
            (spacing.undrawn, spacing.length)
        };
        let undrawn = |upright: bool, glyphs: &[(TextContent<'_>, bool)]| spaced(upright, (0.0, 20.0), glyphs).0;
        // Two of the three spaces are drawn by no glyph.
        let one_of_three = [(Actual("a   "), false), (Pen, true)];
        assert_eq!((undrawn(true, &one_of_three), undrawn(false, &one_of_three)), (2, 2));
        // The length of a horizontal line ends before spaces that take text of their own.
        let after_a_plain_space = [(Mapped("a"), false), (Mapped(" "), true), (Actual(" "), true)];
        assert_eq!((undrawn(true, &after_a_plain_space), undrawn(false, &after_a_plain_space)), (0, 2));
        // The space drawn before `b` is none of those after it.
        let after_plain_ink = [(Actual("a "), false), (Pen, true), (Mapped("b"), false), (Actual("   "), true)];
        assert_eq!((undrawn(true, &after_plain_ink), undrawn(false, &after_plain_ink)), (2, 3));
        // It ends after a later glyph without text.
        let two_of_two = [(Actual("a"), false), (Actual("  "), true), (Pen, true)];
        assert_eq!((undrawn(true, &two_of_two), undrawn(false, &two_of_two)), (0, 0));
        // A glyph that shows something ends no line with the whitespace it takes: the space before
        // it is still within the length.
        let inked_space = [(Actual("a "), false), (Pen, true), (Actual(" "), false)];
        assert_eq!(undrawn(false, &inked_space), 1);
        // A blank glyph without an advance is no part of the length, right after the ink or a gap on.
        for gap in [0.0, 1.5] {
            let still = |glyphs: &[(TextContent<'_>, bool)]| spaced(false, (gap, 0.0), glyphs);
            assert_eq!(still(&[(Actual("a"), false), (Divided(" "), true)]), (1, 20.0), "its own space, {gap}");
            assert_eq!(still(&[(Actual("a "), false), (Pen, true)]), (1, 20.0), "a space the glyph before took, {gap}");
            assert_eq!(still(&[(Mapped("a"), false), (Mapped(" "), true), (Actual(" "), true)]), (2, 20.0), "after a mapped space, {gap}");
        }
    }

    /// The look of 20 point type filled in black, in font 1, and a stroke in black 1 point wide.
    fn filled_and_stroke() -> (Look, TypeStroke) {
        let black = Paint::solid(vectorcraft_color::Color::BLACK);
        let look = Look {
            font: 1,
            family: "Source Sans 3".into(),
            style: "Regular".into(),
            version: None,
            size: 20.0,
            h_scale: 100.0,
            fill: Some(black.clone()),
            stroke: None,
            overprint_fill: false,
            overprint_stroke: false,
        };
        let (cap, join) = (LineCap::Butt, LineJoin::Miter);
        (look, TypeStroke { paint: black, width: 1.0, cap, join, miter_limit: 10.0, dash: None, round_pen: true, opacity: None })
    }

    /// The glyph that feature `tag` gives for `c` in the font of [`filled_and_stroke`], with the font's id.
    fn glyph_of(c: char, tag: [u8; 4]) -> Option<(u32, u32)> {
        let (look, _) = filled_and_stroke();
        let face = vectorcraft_text::FontDb::global().face(&look.family, &look.style)?;
        let given = face.feature_glyphs(&[face.glyph_for(c)]).glyphs.into_iter().find(|g| g.features == [(tag, 1)])?;
        Some((face.id(), given.gid))
    }

    /// The form that feature `tag` gives the character `draws` in that font.
    fn form_of(draws: &str, tag: [u8; 4]) -> Option<Arc<DrawnForm>> {
        let db = vectorcraft_text::FontDb::global();
        let (font, gid) = glyph_of(draws.chars().next()?, tag)?;
        let face = db.face_by_id(font)?;
        let k = 1000.0 / face.units_per_em();
        let outline = Affine::new([k, 0.0, 0.0, -k, 0.0, 0.0]) * db.outline(&face, gid).as_ref().clone();
        FormSearch::new().find((1, gid), &face, draws, || outline)
    }

    /// The form of an old style figure when `draws` is a digit.
    fn old_style(draws: &str) -> Option<Arc<DrawnForm>> {
        if draws.starts_with(|c: char| c.is_ascii_digit()) { form_of(draws, *b"onum") } else { None }
    }

    /// The text that `line` makes, and the stretches of it set in old style figures.
    fn with_old_style(line: TextLine) -> (String, Vec<String>) {
        in_old_style(&line.finish().expect("a line of type").0)
    }

    /// The characters of `text`, and the stretches of them set in old style figures.
    fn in_old_style(text: &TextObject) -> (String, Vec<String>) {
        let mut stretches: Vec<String> = vec![];
        let mut open = false;
        for run in &text.runs {
            let old_style = run.style.features == ["onum"];
            match stretches.last_mut().filter(|_| open && old_style) {
                Some(stretch) => stretch.push_str(&run.text),
                None if old_style => stretches.push(run.text.clone()),
                None => {}
            }
            open = old_style;
        }
        (text.plain_text(), stretches)
    }

    /// The form of a glyph goes to the characters it draws: those of the replacement text for a glyph of
    /// a span, its own for any other. That holds in a column too, and for a part of a line.
    #[test]
    fn the_form_of_a_glyph_is_set_on_the_characters_it_draws() {
        use TextContent::{Actual, Pen};
        let (look, stroke) = filled_and_stroke();
        let at = |x: f64, y: f64| Placement { origin: Point::new(x, y), dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
        for column in [false, true] {
            let mut line = TextLine::new(at(0.0, 0.0), 1.0);
            for (i, (content, draws)) in [(Actual("No 19"), "N"), (Pen, "o"), (Pen, "1"), (Pen, "9")].into_iter().enumerate() {
                let along = 20.0 * i as f64;
                let taken = if column {
                    let top = Upright { top: Point::new(0.0, along - 18.0), advance: None };
                    line.push_upright_content(&look, at(0.0, along), 1.0, top, content)
                } else {
                    line.push_content(&look, at(along, 0.0), 1.0, 20.0, content)
                };
                assert!(taken, "{draws}, in a column: {column}");
                line.note_span_glyph(content.text(), draws);
                line.note_span_form(old_style(draws));
            }
            let taken = if column {
                line.push_upright(&look, at(0.0, 80.0), 1.0, Upright { top: Point::new(0.0, 62.0), advance: None }, "8")
            } else {
                line.push(&look, at(80.0, 0.0), 1.0, 20.0, "8")
            };
            assert!(taken, "the glyph after the span, in a column: {column}");
            line.note_form(old_style("8"));
            assert_eq!(with_old_style(line), ("No 198".to_string(), vec!["198".to_string()]), "in a column: {column}");
        }
        // The strokes over the second span are a line of its characters alone.
        let mut line = TextLine::new(at(0.0, 0.0), 1.0);
        for (i, draws) in ["1", "9"].into_iter().enumerate() {
            let place = at(20.0 * i as f64, 0.0);
            assert!(line.push_content(&look, place, 1.0, 20.0, Actual(draws)), "{draws}");
            line.note_span_glyph(draws, draws);
            line.note_span_form(old_style(draws));
            line.add_ink(&Rect::new(place.origin.x, -14.0, place.origin.x + 18.0, 0.0).to_path(0.1));
        }
        assert!(line.stroke_actual(1, at(20.0, 0.0), 0.5, stroke, false));
        let strokes = line.split_strokes().lines;
        let told: Vec<(String, Vec<String>)> = strokes.into_iter().map(|(_, line)| with_old_style(line)).collect();
        assert_eq!(told, [("9".to_string(), vec!["9".to_string()])]);
    }

    /// A glyph of an ActualText span whose character the line does not have at its place sets no other character
    /// in its form. That form is lost unless the line draws it with a glyph that no other form needs.
    #[test]
    fn a_form_without_its_character_in_the_replacement_text_is_lost() {
        use TextContent::{Actual, Mapped, Pen};
        let (look, _) = filled_and_stroke();
        let at = |x: f64| Placement { origin: Point::new(x, 100.0), dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
        type Row = (&'static [TextContent<'static>], &'static str, &'static [&'static str], bool);
        // Each glyph is an old style 1.
        let rows: [Row; _] = [
            (&[Actual("1")], "1", &["1"], false),
            (&[Actual("A")], "A", &[], true),
            (&[Actual("A1")], "A1", &[], true),
            (&[Mapped("1"), Actual("1")], "11", &["11"], false),
            // The feature is set on the whole word, because it leaves the `A` as it is.
            (&[Mapped("1"), Actual("A")], "1A", &["1A"], true),
            // The replacement text of the last glyph is on another line.
            (&[Mapped("1"), Pen], "1", &["1"], true),
        ];
        for (glyphs, plain, old_style_figures, lost) in rows {
            let mut line = TextLine::new(at(0.0), 1.0);
            for (i, &content) in glyphs.iter().enumerate() {
                let at = at(20.0 * i as f64);
                if let Mapped(text) = content {
                    assert!(line.push(&look, at, 1.0, 20.0, text), "{glyphs:?}");
                    line.note_form(old_style("1"));
                } else {
                    assert!(line.push_content(&look, at, 1.0, 20.0, content), "{glyphs:?}");
                    line.note_span_glyph(content.text(), "1");
                    line.note_span_form(old_style("1"));
                }
            }
            let (text, _, facts) = line.finish().expect("a line of type");
            let stretches: Vec<String> = old_style_figures.iter().map(|stretch| stretch.to_string()).collect();
            assert_eq!(in_old_style(&text), (plain.to_string(), stretches), "{glyphs:?}");
            assert_eq!(facts.lost_forms || !draws_forms(&text, &facts.unchecked_forms), lost, "{glyphs:?}");
        }
    }

    /// The forms stay on their characters when a line is put in the order it is read, with spaces read from
    /// its gaps: a number drawn on the left of Hebrew is read after it, and one in English text stays.
    #[test]
    fn a_form_stays_on_its_character_in_reading_order() {
        let (look, _) = filled_and_stroke();
        let at = |x: f64| Placement { origin: Point::new(x, 100.0), dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
        for (drawn, read) in [("a 19", "a 19"), ("19 בא", "אב 19"), ("Page 19 בא", "Page 19 אב")] {
            let mut line = TextLine::new(at(0.0), 1.0);
            for (i, c) in drawn.chars().enumerate().filter(|(_, c)| *c != ' ') {
                let glyph = c.to_string();
                assert!(line.push(&look, at(10.0 * i as f64), 1.0, 10.0, &glyph), "{c} of {drawn}");
                line.note_form(old_style(&glyph));
            }
            assert_eq!(with_old_style(line), (read.to_string(), vec!["19".to_string()]), "{drawn}");
        }
    }

    /// The brackets round Hebrew are typed as the mirrors of those the file draws, and keep their forms.
    #[test]
    fn mirrored_brackets_keep_the_forms_the_file_draws() {
        let (look, _) = filled_and_stroke();
        let at = |x: f64| Placement { origin: Point::new(x, 100.0), dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
        let mut line = TextLine::new(at(0.0), 1.0);
        for (i, c) in "(בא)".chars().enumerate() {
            let glyph = c.to_string();
            assert!(line.push(&look, at(10.0 * i as f64), 1.0, 10.0, &glyph), "{c}");
            line.note_form(form_of(&glyph, *b"sups"));
        }
        let (text, ..) = line.finish().expect("a line of type");
        let plain = text.plain_text();
        assert_eq!(plain, "(אב)");
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text);
        let drawn = |byte: usize| laid.glyphs.iter().find(|g| g.byte == byte).map(|g| (g.font_id, g.gid));
        assert!(glyph_of('(', *b"sups").is_some() && glyph_of(')', *b"sups").is_some(), "the font has both superior brackets");
        assert_eq!(drawn(0), glyph_of(')', *b"sups"), "the first bracket, at the right");
        assert_eq!(drawn(plain.len() - 1), glyph_of('(', *b"sups"), "the last bracket, at the left");
    }

    /// A column reaches from the top of its first cell to the bottom of its last one, where the cells
    /// differ in height and in how far above its origin a glyph's cell starts.
    #[test]
    fn a_column_is_as_long_as_its_cells() {
        let (look, _) = filled_and_stroke();
        // Each glyph's cell: its height and how far above the origin it starts.
        for cells in [[(20.0, 17.6), (28.0, 22.0), (20.0, 17.6)], [(16.0, 17.6), (16.0, 17.6), (28.0, 22.0)]] {
            let mut top = 100.0;
            let mut line = None;
            for ((height, above), text) in cells.into_iter().zip(["a", "b", "c"]) {
                let origin = Point::new(50.0, top + above);
                let at = Placement { origin, dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
                let upright = Upright { top: Point::new(50.0, top), advance: Some(Vec2::new(10.0, height)) };
                let line = line.get_or_insert_with(|| TextLine::new(at, 1.0));
                assert!(line.push_upright(&look, at, 1.0, upright, text), "{text} of {cells:?}");
                top += height;
                let length = (line.next - line.at.origin).y;
                assert!((length - (top - 100.0)).abs() < 1e-9, "{length} points to the end of {text} of {cells:?}");
            }
            let (text, ..) = line.and_then(TextLine::finish).expect("a column");
            assert_eq!((text.plain_text().as_str(), text.vertical), ("abc", true), "{cells:?}");
        }
    }

    /// A glyph in a vertical form and the glyph beside it are on one level line at the distances at which two
    /// usual glyphs are, and where the second one is turned along a curve.
    #[test]
    fn a_vertical_form_continues_a_level_line_as_any_glyph_does() {
        let (look, _) = filled_and_stroke();
        let at = |x: f64, turn: f64| Placement { origin: Point::new(x, 100.0), dir: Vec2::from_angle(turn), size: 20.0, h_scale: 100.0, slant: 0.0 };
        // How far the second glyph is from the end of the first one, how far it is turned, and whether they are on one line.
        for (gap, turn, joins) in [(9.9, 0.0, true), (12.0, 0.0, true), (59.0, 0.0, true), (61.0, 0.0, false), (1.0, 0.1, true), (1.0, 0.5, false)] {
            for glyphs in [["L", "L"], ["！", "L"], ["L", "！"], ["！", "！"]] {
                let what = format!("{glyphs:?}, {gap} points apart, turned by {turn}");
                let mut line = TextLine::new(at(0.0, 0.0), 1.0);
                let mut push = |at: Placement, text: &str| {
                    if text == "！" {
                        let top = at.origin - Vec2::new(0.0, 18.0);
                        line.push_upright(&look, at, 1.0, Upright { top, advance: Some(Vec2::new(10.0, 20.0)) }, text)
                    } else {
                        line.push(&look, at, 1.0, 10.0, text)
                    }
                };
                assert_eq!([push(at(0.0, 0.0), glyphs[0]), push(at(10.0 + gap, turn), glyphs[1])], [true, joins], "{what}");
                let (text, ..) = line.finish().expect("a line of type");
                if joins {
                    assert_eq!((text.plain_text().replace(' ', ""), text.vertical), (glyphs.concat(), false), "{what}");
                }
            }
        }
    }

    /// The glyph below a first vertical form is in a column with it, also where the cells are shorter than half
    /// an em. A subscript after the form is on a level line with it.
    #[test]
    fn a_column_of_short_cells_is_not_a_level_line() {
        let (look, _) = filled_and_stroke();
        for (x, y, vertical) in [(50.0, 109.0, true), (55.0, 105.0, false)] {
            let mut line = None;
            for (text, origin) in [("a", Point::new(50.0, 100.0)), ("b", Point::new(x, y))] {
                let at = Placement { origin, dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
                let upright = Upright { top: origin - Vec2::new(0.0, 8.0), advance: Some(Vec2::new(5.0, 9.0)) };
                let line = line.get_or_insert_with(|| TextLine::new(at, 1.0));
                assert!(line.push_upright(&look, at, 1.0, upright, text), "{text}, with the second glyph at {x}, {y}");
            }
            let (text, ..) = line.and_then(TextLine::finish).expect("a line of type");
            assert_eq!((text.plain_text().as_str(), text.vertical), ("ab", vertical), "the second glyph at {x}, {y}");
        }
    }

    /// Only the first character of a ligature contributes its tracking to the next glyph's position.
    #[test]
    fn spacing_stays_when_the_ligature_is_in_place() {
        let own = vec![2.0, 2.0, 0.0, 0.0];
        let pens = [Some((0.0, 8.0)), None, Some((8.0, 4.0)), Some((12.0, 6.0))];
        let target = [Some((0.0, None)), None, Some((10.0, None)), Some((14.0, None))];
        assert_eq!(on_course(own.clone(), &pens, &target, 20.0), own);
    }

    /// An adjustment applies to every character of a ligature but moves the next glyph only once.
    #[test]
    fn a_spacing_adjustment_keeps_the_ligature_together() {
        let pens = [Some((0.0, 8.0)), None, Some((8.0, 4.0)), Some((12.0, 8.0)), None, Some((20.0, 6.0))];
        let target = [Some((0.0, None)), None, Some((12.0, None)), Some((20.0, None)), None, Some((32.0, None))];
        let own = on_course(vec![2.0, 2.0, 0.0, 1.0, 1.0, 0.0], &pens, &target, 20.0);
        assert_eq!(own[0], own[1]);
        assert_eq!(own[3], own[4]);
        let mut before = 0.0;
        for ((pen, target), spacing) in pens.into_iter().zip(target).zip(own) {
            if let (Some((pen, _)), Some((target, _))) = (pen, target) {
                assert!((pen + before - target).abs() <= 0.2);
                before += spacing;
            }
        }
    }

    #[test]
    fn a_no_break_space_at_the_left_of_rtl_text_counts_toward_its_length() {
        let (look, _) = filled_and_stroke();
        let at = |x| Placement { origin: Point::new(x, 100.0), dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
        let mut line = TextLine::new(at(20.0), 1.0);
        line.file_font = true;
        assert!(line.push(&look, at(20.0), 1.0, 5.0, "\u{a0}"));
        assert!(line.push(&look, at(25.0), 1.0, 10.0, "ם"));
        assert!(line.push_content(&look, at(35.0), 1.0, 10.0, TextContent::Actual("ש")));
        line.note_spaces(None);
        let (text, _, facts) = line.finish().unwrap();
        assert_eq!(text.plain_text(), "שם\u{a0}");
        assert_eq!(text.para.direction, Some(ParaDirection::RightToLeft));
        let spacing = facts.respace.unwrap();
        assert_eq!(spacing.undrawn, 0);
    }

    #[test]
    fn a_mark_does_not_bend_the_baseline_path_of_later_type() {
        let (look, _) = filled_and_stroke();
        let at = |x, y| Placement { origin: Point::new(x, y), dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
        let letter = at(20.0, 100.0);
        let mark = at(26.0, 87.0);
        let turned = Placement { dir: Vec2::from_angle(0.1), ..at(30.0, 100.0) };
        let finish = |with_mark| {
            let mut line = TextLine::new(letter, 1.0);
            line.file_font = true;
            assert!(line.push_content(&look, letter, 1.0, 10.0, TextContent::Actual("a")));
            if with_mark {
                assert!(line.push_mark(&look, mark, 1.0));
            }
            assert!(line.push(&look, turned, 1.0, 10.0, "b"));
            let (text, _, facts) = line.finish().unwrap();
            let TextKind::OnPath { path, .. } = text.kind else { panic!("expected type on a path") };
            let spacing = facts.respace.unwrap();
            let slot = spacing.slots[1].unwrap();
            (path.to_bezpath(), spacing.along.unwrap()[slot.glyph], spacing.length)
        };
        assert_eq!(finish(true), finish(false));
    }

    /// Outlines draw all of a line's text unless a glyph of it is of a Type 3 font, which has none.
    #[test]
    fn a_type3_glyph_leaves_the_ink_of_a_line_unknown() {
        let at = Placement { origin: Point::new(100.0, 100.0), dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
        let (look, _) = filled_and_stroke();
        let mut line = TextLine::new(at, 1.0);
        assert!(line.push_upright(&look, at, 1.0, Upright { top: Point::new(100.0, 82.0), advance: None }, "a"));
        assert!(line.outlines_draw_text());
        line.has_type3 = true;
        assert!(!line.outlines_draw_text());
    }

    /// Type of its own stroked in a column after a span whose see-through stroke it may touch is a
    /// line of its characters and glyphs over that stroke, with the space read from a gap between
    /// them.
    #[test]
    fn a_stroke_over_type_after_a_span_in_a_column_has_its_glyphs() {
        let at = |y: f64| Placement { origin: Point::new(100.0, y), dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
        let ink = |y: f64| Rect::new(92.0, y - 14.0, 108.0, y + 2.0).to_path(0.1);
        let (look, stroke) = filled_and_stroke();
        let mut line = TextLine::new(at(100.0), 1.0);
        let top = |y: f64| Upright { top: Point::new(100.0, y - 18.0), advance: None };
        assert!(line.push_upright_content(&look, at(100.0), 1.0, top(100.0), TextContent::Actual("x")));
        line.note_span_glyph("x", "x");
        line.add_ink(&ink(100.0));
        assert!(line.stroke_actual(1, at(100.0), 0.5, stroke.clone(), false));
        let stroked = Look { fill: None, stroke: Some(stroke), ..look };
        for (y, text) in [(120.0, "a"), (160.0, "b")] {
            assert!(line.push_upright(&stroked, at(y), 1.0, top(y), text), "{text}");
            line.add_ink(&ink(y));
        }
        let strokes = line.split_strokes().lines;
        let text = |line: &TextLine| line.runs.iter().map(|(.., text)| text.as_str()).collect::<String>();
        let looks: Vec<(usize, f32, String)> = strokes.iter().map(|(layer, line)| (*layer, line.opacity, text(line))).collect();
        assert_eq!(looks, [(0, 0.5, "x".to_string()), (1, 1.0, "a b".to_string())]);
        let Some((_, over)) = strokes.last() else { panic!("no strokes") };
        assert_eq!(over.baseline, [at(120.0).origin, at(160.0).origin]);
        let placed: Vec<Option<usize>> = over.slots.iter().map(|slot| slot.map(|slot| slot.glyph)).collect();
        assert_eq!(placed, [Some(0), None, Some(1)]);
        assert_eq!(over.ink.iter().map(|ink| ink.y0).collect::<Vec<_>>(), [106.0, 146.0]);
    }

    /// In a column too, a stroke over a glyph after a span that meets the span's see-through stroke is
    /// raised, with the space read from the gap after the glyph.
    #[test]
    fn a_raised_stroke_in_a_column_has_the_space_after_it() {
        let at = |y: f64| Placement { origin: Point::new(100.0, y), dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
        let ink = |y: f64| Rect::new(92.0, y - 14.0, 108.0, y + 2.0);
        let top = |y: f64| Upright { top: Point::new(100.0, y - 18.0), advance: None };
        let (look, stroke) = filled_and_stroke();
        for (reach, raised) in [(5.0, true), (1.0, false)] {
            let mut line = TextLine::new(at(100.0), 1.0);
            assert!(line.push_upright_content(&look, at(100.0), 1.0, top(100.0), TextContent::Actual("x")));
            line.note_span_glyph("x", "x");
            assert!(line.stroke_actual(1, at(100.0), 0.5, stroke.clone(), false));
            line.note_stroke(0.5, || Some(GlyphInk::new(ink(100.0), None)));
            assert!(line.push_upright(&look, at(120.0), 1.0, top(120.0), "a"));
            let over = StrokeOver { font: 1, at: at(120.0), opacity: 1.0, text: "a", actual: None, operator: None };
            assert!(line.stroke_filled(over, stroke.clone(), false));
            let painted = ink(120.0).inflate(reach, reach);
            line.note_raised(painted, || GlyphInk::new(painted, None), &mut 1_000);
            assert!(line.push_upright(&look, at(160.0), 1.0, top(160.0), "b"));
            let texts: Vec<&str> = line.runs.iter().map(|(.., text)| text.as_str()).collect();
            assert_eq!(texts, ["x", "a ", "b"]);
            assert_eq!(line.raised_runs(), [(false, false), (true, raised), (true, false)], "a stroke {reach} points wide");
        }
    }

    /// See-through strokes across a glyph without one are one object with all the text where their
    /// mitered corners meet, though the glyphs with half the width of the stroke around them are apart.
    /// They are an object each where the corners are apart too.
    #[test]
    fn strokes_whose_mitered_corners_meet_across_a_glyph_are_one_object() {
        use TextContent::{Actual, Divided};
        let at = |x: f64| Placement { origin: Point::new(x, 100.0), dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
        // The strokes are 1 point wide, and the first and the last glyph are 6 points apart.
        for (reach, want) in [(3.5, vec!["abc"]), (2.5, vec!["a", "c"])] {
            let (look, stroke) = filled_and_stroke();
            let mut line = TextLine::new(at(0.0), 1.0);
            for (x, width, content) in [(0.0, 10.0, Actual("a")), (10.0, 6.0, Divided("b")), (16.0, 10.0, Divided("c"))] {
                assert!(line.push_content(&look, at(x), 1.0, width, content), "the glyph at {x}");
                line.note_span_glyph(content.text(), content.text());
                line.add_ink(&Rect::new(x, 90.0, x + width, 100.0).to_path(0.1));
            }
            for x in [0.0, 16.0] {
                assert!(line.stroke_actual(1, at(x), 0.5, stroke.clone(), false), "the stroke at {x}");
                let painted = Rect::new(x - reach, 89.5, x + 10.0 + reach, 100.5);
                line.note_stroke(0.5, || Some(GlyphInk::new(painted, Some(painted.to_path(0.1)))));
            }
            let strokes = line.split_strokes().lines;
            let texts: Vec<String> = strokes.iter().map(|(_, over)| over.runs.iter().map(|(.., text)| text.as_str()).collect()).collect();
            assert_eq!(texts, want, "corners {reach} points from the glyphs");
        }
    }

    /// See-through strokes on replacement text that the file's glyphs don't draw touch where their
    /// mitered corners may meet: 5 points from the ink for a stroke 1 point wide at a miter limit of 10.
    /// A pen that the file stretches one way strokes the type with one width too.
    #[test]
    fn strokes_on_undrawn_text_touch_where_their_corners_may_meet() {
        use TextContent::{Actual, Divided};
        let at = |x: f64| Placement { origin: Point::new(x, 100.0), dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
        for round_pen in [true, false] {
            let (look, stroke) = filled_and_stroke();
            let stroke = TypeStroke { round_pen, ..stroke };
            let mut line = TextLine::new(at(0.0), 1.0);
            for (x, content) in [(0.0, Actual("a")), (10.0, Divided("b")), (20.0, Divided("c"))] {
                assert!(line.push_content(&look, at(x), 1.0, 10.0, content), "the glyph at {x}");
            }
            for x in [0.0, 20.0] {
                assert!(line.stroke_actual(1, at(x), 0.5, stroke.clone(), false), "the stroke at {x}");
            }
            line.flush_stroke();
            assert_eq!(line.undrawn_runs(), [true; 3]);
            let layers = StrokeLayers { opacities: vec![0.5], runs: vec![Some(0), None, Some(0)] };
            let ink = |x: f64| Rect::new(x, 90.0, x + 8.0, 100.0);
            for (gap, touch) in [(9.0, true), (11.0, false)] {
                let inks = [ink(0.0), ink(8.0), ink(8.0 + gap)];
                assert_eq!(line.layers_that_touch(&layers, &inks), [touch], "ink {gap} points apart, round pen: {round_pen}");
            }
        }
    }

    /// Strokes taken off apart from each other have the ink of their own replacement text alone, and those with
    /// all the text of the line have the ink of all of it.
    #[test]
    fn strokes_apart_have_the_ink_of_their_own_undrawn_text() {
        use TextContent::{Actual, Divided};
        let at = |x: f64| Placement { origin: Point::new(x, 100.0), dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
        for (drawn, stroked, want) in [
            (false, vec![0.0, 40.0], vec![("a", Some(0), 0..1), ("c", Some(2), 2..3)]),
            (false, vec![0.0, 20.0, 40.0], vec![("abc", None, 0..3)]),
            // The glyphs draw their text, so its own ink tells where the strokes are.
            (true, vec![0.0, 40.0], vec![("a", Some(0), 0..0), ("c", Some(2), 0..0)]),
        ] {
            let (look, stroke) = filled_and_stroke();
            let mut line = TextLine::new(at(0.0), 1.0);
            for (x, content) in [(0.0, Actual("a")), (20.0, Divided("b")), (40.0, Divided("c"))] {
                assert!(line.push_content(&look, at(x), 1.0, 20.0, content), "the glyph at {x}");
                if drawn {
                    line.note_span_glyph(content.text(), content.text());
                }
            }
            for x in &stroked {
                assert!(line.stroke_actual(1, at(*x), 0.5, stroke.clone(), false), "the stroke at {x}");
            }
            line.flush_stroke();
            let all = line.undrawn_text();
            let strokes = line.split_strokes();
            let (t, _, facts) = line.finish().unwrap();
            let facts = LineFacts { knockout_object: Some(0), ..facts };
            let told: Vec<(String, Option<usize>, Vec<Rect>)> =
                strokes.finish(&t, &facts).into_iter().map(|(t, _, told)| (t.plain_text(), told.over_from, told.undrawn_ink)).collect();
            let of = |chars: std::ops::Range<usize>| -> Vec<Rect> {
                all.iter().filter(|(own, _)| own.start < chars.end && own.end > chars.start).map(|(_, ink)| *ink).collect()
            };
            let want: Vec<(String, Option<usize>, Vec<Rect>)> =
                want.into_iter().map(|(text, from, chars)| (text.to_string(), from, of(chars))).collect();
            assert_eq!(all.is_empty(), drawn, "{all:?}");
            assert_eq!(told, want, "strokes at {stroked:?}, drawn: {drawn}");
        }
    }

    /// Where the ink of runs isn't known, such as one with another kind of space than its glyph draws,
    /// the strokes the file paints on their glyphs still tell whether two see-through strokes touch.
    #[test]
    fn strokes_on_runs_without_known_ink_touch_where_the_file_paints_them() {
        use TextContent::{Actual, Divided};
        let at = |x: f64| Placement { origin: Point::new(x, 100.0), dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
        for (reach, touch) in [(3.5, true), (2.5, false)] {
            let (look, stroke) = filled_and_stroke();
            let mut line = TextLine::new(at(0.0), 1.0);
            for (x, width, content) in [(0.0, 10.0, Actual("a")), (10.0, 6.0, Divided("b")), (16.0, 10.0, Divided("c"))] {
                assert!(line.push_content(&look, at(x), 1.0, width, content), "the glyph at {x}");
                line.note_span_glyph(content.text(), content.text());
            }
            for x in [0.0, 16.0] {
                assert!(line.stroke_actual(1, at(x), 0.5, stroke.clone(), false), "the stroke at {x}");
                let painted = Rect::new(x - reach, 89.5, x + 10.0 + reach, 100.5);
                line.note_stroke(0.5, || Some(GlyphInk::new(painted, None)));
            }
            line.flush_stroke();
            assert_eq!(line.undrawn_runs(), [false; 3]);
            let layers = StrokeLayers { opacities: vec![0.5], runs: vec![Some(0), None, Some(0)] };
            assert_eq!(line.layers_that_touch(&layers, &[EVERYWHERE; 3]), [touch], "strokes {reach} points past the glyphs");
        }
    }

    /// The line of a see-through stroke over the second part of a span has that part's characters,
    /// glyphs and ink, its characters at the same glyphs, also where a blank glyph took the part
    /// before the first one painted.
    #[test]
    fn a_stroke_over_part_of_a_line_has_its_glyphs_alone() {
        use TextContent::{Actual, Divided, Pen};
        let at = |x: f64| Placement { origin: Point::new(x, 100.0), dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
        let (look, stroke) = filled_and_stroke();
        let mut line = TextLine::new(at(0.0), 1.0);
        // The character each glyph draws of the part placed last, if it is painted. The last two
        // glyphs are of another span, which draws a space before its text.
        let glyphs = [
            (0.0, Actual("x"), Some(0)),
            (20.0, Divided("abc"), None),
            (30.0, Pen, Some(0)),
            (46.0, Pen, Some(1)),
            (70.0, Pen, Some(2)),
            (80.0, Pen, None),
            (90.0, Actual("y"), Some(0)),
        ];
        for (x, content, draws) in glyphs {
            if x == 80.0 {
                line.start_span();
            }
            assert!(line.push_content(&look, at(x), 1.0, 10.0, content), "the glyph at {x}");
            line.note_spaces(draws.is_none().then_some(1));
            if let Some(index) = draws {
                line.place_actual(index);
                line.add_ink(&Rect::new(x, 90.0, x + 8.0, 100.0).to_path(0.1));
            }
        }
        assert!(line.stroke_actual(1, at(20.0), 0.5, stroke, false));
        let strokes = line.split_strokes();
        assert!(LineStrokes::default().is_empty());
        assert!(!strokes.is_empty(), "the line has a separate stroke");
        let [(_, over)] = strokes.lines.as_slice() else { panic!("{} lines of strokes", strokes.lines.len()) };
        let text = |line: &TextLine| line.runs.iter().map(|(.., text)| text.as_str()).collect::<String>();
        assert_eq!((text(&line), text(over)), ("xabcy".to_string(), "abc".to_string()));
        assert_eq!(over.opacity, 0.5);
        assert_eq!(over.baseline, [20.0, 30.0, 46.0, 70.0].map(|x| Point::new(x, 100.0)));
        let placed: Vec<Option<usize>> = over.slots.iter().map(|slot| slot.map(|slot| slot.glyph)).collect();
        assert_eq!((placed, over.actual_starts.as_slice()), (vec![Some(0), Some(2), Some(3)], &[(0, 1)][..]));
        assert_eq!(over.ink.iter().map(|ink| ink.x0).collect::<Vec<_>>(), [30.0, 46.0, 70.0]);
        assert!(line.runs.iter().all(|(look, ..)| look.stroke.is_none()) && !line.runs.is_empty(), "the stroke is off the line");
    }

    /// The stroke over a `W` in place of the `i` a span draws moves as later type spaces the line
    /// again. Without work left to lay the line out, for its runs or for its characters, it may be over
    /// any glyph, one away from where it was before that type included.
    #[test]
    fn a_stroke_over_type_spaced_again_may_be_anywhere_once_the_work_runs_out() {
        let at = |x: f64| Placement { origin: Point::new(x, 100.0), dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
        let far = Rect::new(500.0, 80.0, 510.0, 100.0);
        let (look, stroke) = filled_and_stroke();
        let mut line = TextLine::new(at(0.0), 1.0);
        assert!(line.push_content(&look, at(0.0), 1.0, 5.0, TextContent::Actual("W")));
        line.note_span_glyph("W", "i");
        assert!(line.stroke_actual(1, at(0.0), 0.5, stroke, false));
        line.note_stroke(0.5, || None);
        let covers = |line: &mut TextLine, mut left: usize| line.covers(far, || GlyphInk::new(far, None), &mut left);
        assert!(!covers(&mut line, usize::MAX), "the stroke is over the W");
        assert!(line.push(&look, at(7.0), 1.0, 5.0, "l"));
        for (left, over) in [(usize::MAX, false), (line.runs.len() + line.authored.len(), true), (0, true)] {
            assert_eq!(covers(&mut line.clone(), left), over, "{left} left");
        }

        // The stroke is over an `i` that the file's glyph draws, and the `W` after it has none: no later
        // glyph puts one over the `W`. A replacement with a glyph of its own might.
        let (look, stroke) = filled_and_stroke();
        let mut line = TextLine::new(at(0.0), 1.0);
        for (x, text, draws) in [(0.0, "i", "i"), (7.0, "W", "l")] {
            assert!(line.push_content(&look, at(x), 1.0, 5.0, TextContent::Actual(text)));
            line.note_span_glyph(text, draws);
        }
        assert!(line.stroke_actual(1, at(0.0), 0.5, stroke, false));
        line.note_stroke(0.5, || None);
        assert!(!covers(&mut line, usize::MAX), "no stroke is over the W");
        assert!(line.push(&look, at(14.0), 1.0, 5.0, "l"));
        assert!(!covers(&mut line, 0), "none is after the next glyph either");
        assert!(line.push_content(&look, at(21.0), 1.0, 5.0, TextContent::Actual("W")));
        line.note_span_glyph("W", "l");
        assert!(covers(&mut line, 0), "not told for another replacement");
    }

    /// A stroke with more strokes after it than are noted one by one is still over the glyphs drawn
    /// where it paints, and one that paints nothing is over none, wherever its empty box is.
    #[test]
    fn a_stroke_with_many_after_it_still_covers_later_type() {
        let at = |x: f64| Rect::new(x, 80.0, x + 10.0, 100.0);
        let mut left = usize::MAX;
        let mut line = TextLine::new(Placement { origin: Point::ORIGIN, dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 }, 1.0);
        line.note_stroke(0.5, || Some(GlyphInk::new(Rect::ZERO, None)));
        line.note_stroke(0.5, || Some(GlyphInk::new(at(500.0), None)));
        line.note_stroke(0.5, || Some(GlyphInk::new(at(550.0), None)));
        for strokes in [1, 2] {
            for _ in 0..strokes * TextLine::MAX_STROKES_OVER {
                line.note_stroke(0.5, || Some(GlyphInk::new(at(600.0), None)));
            }
            let covered = [0.0, 100.0, 505.0, 525.0, 555.0, 605.0].map(|x| line.covers(at(x), || GlyphInk::new(at(x), None), &mut left));
            assert_eq!(covered, [false, false, true, false, true, true], "the gap between two strokes is clear");
        }
        assert_eq!((line.strokes_over.len(), line.strokes_before.len()), (TextLine::MAX_STROKES_OVER, TextLine::MAX_STROKES_OVER));
    }

    /// A vertical form with replacement text can start a level line. A later glyph in the span
    /// places its own character, and a mapped glyph after the span continues the same line.
    #[test]
    fn a_leading_vertical_form_with_actual_text_joins_its_baseline() {
        let (look, _) = filled_and_stroke();
        let at = |x| Placement { origin: Point::new(x, 100.0), dir: Vec2::new(1.0, 0.0), size: 20.0, h_scale: 100.0, slant: 0.0 };
        let first_advance = 10.0;
        let upright = Upright { top: Point::new(5.0, 82.0), advance: Some(Vec2::new(first_advance, 20.0)) };
        let note_span = |line: &mut TextLine, (text, draws): (&str, &str), glyph, (index, x)| {
            line.note_spaces(None);
            line.note_filled_glyph(SpanGlyphId(Some(glyph)), false);
            line.note_span_glyph(text, draws);
            line.place_actual(index);
            line.add_ink(&Rect::new(x, 90.0, x + 5.0, 100.0).to_path(0.1));
        };
        for (replacement, second) in [("！", first_advance), ("！L", first_advance + 2.0)] {
            let finish = |first_upright| {
                let mut line = TextLine::new(at(0.0), 1.0);
                line.file_font = true;
                let first = TextContent::Actual(replacement);
                let added = if first_upright {
                    line.push_upright_content(&look, at(0.0), 1.0, upright, first)
                } else {
                    line.push_content(&look, at(0.0), 1.0, first_advance, first)
                };
                assert!(added);
                note_span(&mut line, (replacement, "！"), 1, (0, 0.0));
                if replacement == "！L" {
                    assert!(line.push_content(&look, at(second), 1.0, 10.0, TextContent::Pen));
                    note_span(&mut line, ("", "L"), 2, (1, second));
                } else {
                    assert!(line.push(&look, at(second), 1.0, 10.0, "L"));
                }
                assert_eq!(line.actual_slot, Some(0));
                assert!(matches!(line.slots[0], Some(Slot { glyph: 0, advance: None, characters: 1 })));
                assert!(line.pens[0].top.is_none());
                assert_eq!(line.pens[0].advance, first_advance);
                line.finish().expect("one text line")
            };
            let (expected, _, expected_facts) = finish(false);
            let (actual, _, facts) = finish(true);
            assert!(!actual.vertical);
            assert_eq!(actual.plain_text(), "！L");
            assert_eq!(actual.runs, expected.runs);
            assert_eq!(actual.xf, expected.xf);
            let spacing = facts.respace.expect("the file's spacing");
            let expected_spacing = expected_facts.respace.expect("the horizontal glyphs' spacing");
            assert_eq!(spacing.length, expected_spacing.length);
            assert_eq!(spacing.along, expected_spacing.along);
            let slot = spacing.slots[1].expect("the second glyph places its character");
            assert_eq!(spacing.along.expect("positions along the baseline")[slot.glyph], second);
        }
    }
}
