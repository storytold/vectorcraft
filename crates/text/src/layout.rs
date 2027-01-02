//! Line breaking and glyph placement for point, area and on-path type.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use craft_geom::{ArcPath, PathData};
use kurbo::{Affine, BezPath, ParamCurve, PathEl, Point, Rect, Shape, Vec2};
use unicode_bidi::{BidiInfo, Level};
use vectorcraft_doc::text::{Kashida, ListAlign};
use vectorcraft_doc::{
    Burasagari, CharStyle, HyphenationOptions, InlineArt, Justify, Kinsoku, KinsokuShoriType, LeadingModel, Mojikumi, ParaDirection, ParaStyle,
    PathAlign, PathEffect, RubyAlign, RubyPosition, SingleWordJustify, SourceSpacing, TextKind, TextObject,
};

use crate::composer::{Breakpoint, Params, compose};
use crate::fontdb::{FontDb, FontFace};
use crate::hyphen::{Language, has_polytonic_letter, points_for};
use crate::justify::{Flex, LineFit, apply_desired, fit_line, is_word_space};
use crate::kashida;
use crate::shape::{
    Punct, SGlyph, Tcy, cap_x_heights, find_hyphen, is_cjk, mark_word_ends, no_line_end, no_line_start, punct, run_face, shape_range, shape_runs,
    soft_line_start, style_metrics, upright_spacing_scale,
};
use crate::{
    BendEdges, FirstBaseline, GlyphBend, InlineGlyph, LayoutOptions, LineInfo, ListMarker, OtFeatures, PositionedGlyph, TextLayout, VerticalAlign,
};

mod bidi;
mod breaking;
mod driver;
mod flow;
mod on_path;
mod region;
mod ruby;
mod shaped;
mod vertical;
mod warichu;

pub use bidi::{MirroredBytes, can_set_rtl, has_rtl_letter, reader_sets_rtl, typed_order_can_change};
use bidi::{ParaOrder, para_bidi_with};
pub(crate) use bidi::{is_rtl, para_bidi, starts_bidi};
pub(crate) use breaking::is_hanging_punctuation;
use breaking::tab_advance;
#[cfg(test)]
use breaking::{break_line, candidates};
pub use driver::{
    decorations, drawn, fit_first_line, fit_lines, fit_source_lines, in_file_fonts, layout, layout_and_ink, layout_for_proof, layout_with, scaled,
    take_source_composer,
};
#[cfg(test)]
pub(crate) use driver::{fit_passes, layout_faces_per_call, line_pitch};
#[cfg(test)]
pub(crate) use driver::{layout_with_ruby_work_limit, with_ruby_work_limit};
pub(crate) use flow::later_line_indents;
#[cfg(test)]
pub(crate) use on_path::{layout_trying_each_start, path_arrangements};
pub use region::{uses_shaped_frame, wraps_by_box};
use vertical::{TcyStyle, stands_upright, tate_chu_yoko, upright_across, upright_cell, upright_centre, upright_extent, whole_character_widths};

pub use driver::{envelope_ink, layout_inputs, register_envelope_ink, shared_layout_inputs};

const EPS: f64 = 1e-6;

#[cfg(test)]
thread_local! {
    /// The steps laying out text took on this thread ([`layout_work`]).
    static LAYOUT_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The runs paragraphs looked through on this thread ([`paragraph_runs_read`]).
    static PARAGRAPH_RUNS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Adds `n` steps to [`layout_work`].
#[cfg(test)]
pub(crate) fn count_layout_work(n: usize) {
    LAYOUT_WORK.set(LAYOUT_WORK.get().saturating_add(n));
}

/// The steps laying out text took on this thread: the bytes shaped, the clusters the single-line
/// composer read, and the pairs of a break and a line start the every-line composer weighed.
#[cfg(test)]
pub(crate) fn layout_work() -> usize {
    LAYOUT_WORK.get()
}

/// Adds one run to [`paragraph_runs_read`].
#[cfg(test)]
pub(crate) fn count_paragraph_run() {
    PARAGRAPH_RUNS_READ.set(PARAGRAPH_RUNS_READ.get().saturating_add(1));
}

/// The runs that shaping a paragraph and finding its Character Direction stretches looked through
/// on this thread.
#[cfg(test)]
pub(crate) fn paragraph_runs_read() -> usize {
    PARAGRAPH_RUNS_READ.get()
}

/// Is glyph `g` a later glyph of the cluster of glyph `prev` before it (a combining mark the shaper
/// set as a glyph of its own)? A list marker's glyphs stand for no character and are not.
fn continues_cluster(prev: Option<&SGlyph>, g: Option<&SGlyph>) -> bool {
    prev.zip(g).is_some_and(|(a, b)| a.len > 0 && b.len > 0 && a.byte == b.byte)
}

/// The caret stops inside glyph `g` when it alone stands for several characters (grapheme clusters)
/// of `text`, a ligature ([`PositionedGlyph::carets`]); `rtl` when its logical leading edge is its
/// right edge; `upright` when it stands upright in vertical type, its carets then down its cell
/// ([`upright_extent`]) as a share of `upright`, the length in font units its own width runs down.
/// Empty for a glyph of one character.
fn ligature_carets(text: &str, g: &SGlyph, rtl: bool, upright: Option<f64>) -> Vec<(usize, f64)> {
    craft::font_catalog::ligature_caret_stops(text, g.byte, g.len, |count| {
        if let Some(length) = upright {
            let (cell, top) = upright_extent(g);
            g.face
                .vertical_ligature_carets(g.gid, count, top, cell)
                .filter(|c| c.len() == count && length > 0.0)
                .map(|c| c.into_iter().map(|d| d / length).collect::<Vec<f64>>())
                .filter(|c| c.iter().all(|f| *f > 0.0 && *f < 1.0))
        } else {
            g.face
                .ligature_carets_and_advance(g.gid, count)
                .filter(|(c, advance)| c.len() == count && *advance > 0.0)
                .map(|(c, advance)| c.into_iter().map(|x| if rtl { 1.0 - x / advance } else { x / advance }).collect::<Vec<f64>>())
        }
    })
}

/// Does glyph `g`, standing upright in vertical type, take a cell of its own down the column? Every
/// glyph with an advance does, including one whose tracking or kerning makes its advance zero or
/// negative; a glyph without a font advance (a mark) does not.
fn takes_cell(g: &SGlyph) -> bool {
    g.adv > 0.0 || g.face.advance(g.gid) > 0.0
}

/// The stroke color that glyph art in the text's colors takes in type of style `st`: its stroke's,
/// when it has one in a solid color.
fn stroke_color(st: &CharStyle) -> Option<vectorcraft_doc::color::Color> {
    match &st.stroke {
        vectorcraft_doc::color::Paint::Solid { color, .. } if st.has_stroke() => Some(*color),
        _ => None,
    }
}

/// The hyphen drawn after glyph `g` at a break inside a word ([`crate::shape::hyphen_glyph`]). After
/// an upright character in vertical type that stands it upright too, it has a cell of its own.
fn hyphen_glyph(g: &SGlyph) -> SGlyph {
    let mut h = crate::shape::hyphen_glyph(g);
    if h.gid != 0 && h.upright && stands_upright(&h) {
        let (cell, across) = (upright_cell(&h), h.adv);
        h.dx = (cell - across) * 0.5;
        h.adv = cell;
    }
    h
}

/// Glyph `g`'s pivot, the point it turns about and the transform that takes its Character Rotation off,
/// all in its glyph space. `placed` scales and moves its outline, `shift` moves it along and off the
/// line, and `local` is its whole transform.
fn turn_points(g: &SGlyph, shift: Affine, placed: Affine, local: Affine) -> (Point, Point, Affine) {
    let det = local.determinant();
    let flat = det == 0.0 || !det.is_finite();
    let pivot = if flat {
        Point::ZERO
    } else if g.turn.is_some() {
        placed.inverse() * Point::ZERO
    } else {
        local.inverse() * (shift * Point::ZERO)
    };
    let center = if flat {
        pivot
    } else if let Some(t) = g.turn {
        placed.inverse() * Point::new(t.own, -t.up)
    } else if let Some(center) = g.flat_turn_center {
        placed.inverse() * center
    } else {
        pivot
    };
    let unturned = if g.inline.is_none() && g.rotation != 0.0 && g.sx != 0.0 && g.sy != 0.0 {
        let about = g.turn.map_or(Vec2::ZERO, |t| Vec2::new(t.own, -t.up));
        let undo = Affine::translate(about) * craft_geom::rotate_deg(g.rotation) * Affine::translate(-about);
        placed.inverse() * undo * placed
    } else {
        Affine::IDENTITY
    };
    (pivot, center, unturned)
}

/// Vertical type on a path: the turn that takes upright glyph `g` (of size `em`, its glyph space
/// mapped onto the path by `pre`) from its local transform `local` (`unturned` takes its Character
/// Rotation off) to the path, and where the next glyph of its cluster goes in its glyph space.
///
/// It stands in glyph space as it stands in vertical point type's line space: a quarter turn
/// counterclockwise from horizontal path type's pose about the center of its cell, a baseline shift
/// kept across the column and a leading space taken off (or the space before a column's first
/// character) moving it along the path, then moved across
/// the path as a glyph lying on its side is.
fn upright_path_turn(g: &SGlyph, em: f64, pre: Affine, local: Affine, unturned: Affine, angle: f64, advance: f64) -> (Affine, f64) {
    let cell = if takes_cell(g) { upright_cell(g) } else { advance };
    let (shift, unshift) = (Affine::translate((0.0, -g.bshift)), Affine::translate((0.0, g.bshift)));
    let about = Point::new(cell * 0.5, -upright_centre(g, cell));
    let mut turn = Affine::translate((g.kern_shift - g.lead, g.face.ideographic_centre() * em + upright_across(g, em)))
        * shift
        * Affine::rotate_about(-std::f64::consts::FRAC_PI_2, about)
        * unshift;
    // The effects that keep the glyph's axes fixed (Stair Step) leave its top toward the path's end on
    // a path that runs to the left: it turns half a turn about its cell's center.
    let tangent = Vec2::new(angle.cos(), angle.sin());
    let placed = pre * turn * local * unturned;
    if (placed * Point::new(0.0, -1.0) - placed * Point::ZERO).dot(tangent) > 0.0 {
        let centre = turn * shift * about;
        turn = Affine::translate(centre.to_vec2() * 2.0) * Affine::scale(-1.0) * turn;
    }
    // Its own advance across, from where the cell centers it: where the shaper set the next glyph of
    // its cluster.
    let across = g.face.advance(g.gid) * g.sx;
    (pre * turn, (cell - across) * 0.5 + across)
}

/// Clear the caret stops of each glyph that shares its cluster with another glyph: only a glyph
/// that alone stands for its characters is a ligature.
fn keep_lone_ligature_carets(glyphs: &mut [PositionedGlyph]) {
    if glyphs.iter().all(|g| g.carets.is_empty()) {
        return;
    }
    let mut count: std::collections::HashMap<(usize, usize), usize> = std::collections::HashMap::new();
    for g in glyphs.iter().filter(|g| g.len > 0) {
        *count.entry((g.byte, g.len)).or_default() += 1;
    }
    for g in glyphs.iter_mut().filter(|g| !g.carets.is_empty()) {
        if count.get(&(g.byte, g.len)).is_some_and(|n| *n > 1) {
            g.carets.clear();
        }
    }
}

/// The face that draws a hyphen, with its glyph there.
type HyphenGlyph = (Arc<FontFace>, u32);

struct Ctx<'a> {
    on_path: bool,
    db: &'a FontDb,
    text: &'a str,
    runs: Vec<(Range<usize>, &'a CharStyle)>,
    /// The runs as the text sets them, when `runs` are the pieces a composite font splits them
    /// into ([`FontDb::composite_split`]); empty otherwise. Ruby readings take their style from
    /// these, so a reading in a composite font is set in its own parts.
    set_runs: Vec<(Range<usize>, &'a CharStyle)>,
    /// The inline graphic of each run that is one (parallel to `runs`).
    inlines: Vec<Option<&'a InlineArt>>,
    /// The face of each run (parallel to `runs`), looked up once ([`run_face`]).
    faces: Vec<std::cell::OnceCell<Option<Arc<FontFace>>>>,
    /// The resolved hyphen face and glyph for each source face ID, in type with or without a
    /// stroke color ([`Self::find_hyphens`]).
    hyphens: HashMap<(u32, bool), Option<HyphenGlyph>>,
    default: CharStyle,
    opts: &'a LayoutOptions,
    /// Vertical type: lines are laid out as horizontal lines in line space, upright glyphs turned
    /// a quarter turn back (see [`stands_upright`]); [`TextLayout::line_xf`] then stands the lines
    /// up as columns.
    vertical: bool,
    /// System Layout on or Fractional Widths off (Character panel menu): what positive advances are
    /// multiples of ([`TextObject::whole_widths`]).
    whole_widths: Option<f64>,
    /// The spacing the type's file set its characters with, while it is in use.
    source_spacing: Option<&'a SourceSpacing>,
    /// Vertical type: the upright glyph [`Self::emit`] placed last, as (its byte, the index the
    /// next glyph of its cluster would take, the turn it got, the line-space x that next glyph is
    /// set after), so that a combining mark shaped into the same cluster turns with it.
    upright_cluster: Option<(usize, usize, Affine, f64)>,
    /// Vertical type on a path: the tate-chu-yoko block [`Self::emit`] is placing, as (the
    /// block's transform from its first glyph's place on the path, the center of its em in the
    /// column before that transform), so that the block's other glyphs stand with it on a curve.
    tcy_block: Option<(Affine, Point)>,
    out: TextLayout,
}

/// The stretches of paragraph `r` of the text set in `runs` whose characters have a Character Direction, as
/// byte ranges from `r.start` with their direction, in order; neighboring runs of one direction make one
/// stretch.
fn char_directions(runs: &[(Range<usize>, &CharStyle)], r: &Range<usize>) -> Vec<(Range<usize>, ParaDirection)> {
    let mut out: Vec<(Range<usize>, ParaDirection)> = Vec::new();
    // Only the paragraph's own runs (they are in order), not every run of the text.
    let first = runs.partition_point(|(rr, _)| rr.end <= r.start);
    for (rr, st) in runs.iter().skip(first).take_while(|(rr, _)| rr.start < r.end) {
        #[cfg(test)]
        count_paragraph_run();
        let (a, b) = (rr.start.max(r.start), rr.end.min(r.end));
        let Some(d) = st.char_direction.filter(|_| a < b) else { continue };
        let (a, b) = (a - r.start, b - r.start);
        match out.last_mut() {
            Some((prev, pd)) if *pd == d && prev.end == a => prev.end = b,
            _ => out.push((a..b, d)),
        }
    }
    out
}

impl<'a> Ctx<'a> {
    /// The order of the characters of paragraph `r` (its attributes `para`), whose base direction is
    /// `direction` or, without one, that of its first strong character.
    fn para_order(&self, r: &Range<usize>, para: &ParaStyle, direction: Option<ParaDirection>) -> ParaOrder<'a> {
        let text = self.text.get(r.clone()).unwrap_or_default();
        if self.is_standard(para) {
            return ParaOrder { bidi: None, rtl: false, para_rtl: crate::paragraph_is_rtl(text, direction) };
        }
        let bidi = para_bidi_with(text, direction, &self.char_directions(r));
        let rtl = is_rtl(bidi.as_ref(), direction);
        ParaOrder { bidi, rtl, para_rtl: rtl }
    }
}

impl Ctx<'_> {
    /// The index of the run whose style [`Self::style_at`] gives for byte `b`; `None` without runs.
    fn run_at(&self, b: usize) -> Option<usize> {
        // The runs follow one another: the first that ends after `b` is the only one that can hold it.
        let find = |b: usize| {
            let i = self.runs.partition_point(|(r, _)| r.end <= b);
            self.runs.get(i).filter(|(r, _)| r.start <= b).map(|_| i)
        };
        find(b).or_else(|| b.checked_sub(1).and_then(find)).or_else(|| (!self.runs.is_empty()).then_some(0))
    }

    fn style_at(&self, b: usize) -> &CharStyle {
        self.run_at(b).and_then(|i| self.runs.get(i)).map_or(&self.default, |(_, s)| *s)
    }

    /// The style the text sets byte `b` in: [`Self::style_at`], or for text in a composite font
    /// the run's style before it was split by class ([`Self::set_runs`]).
    fn set_style_at(&self, b: usize) -> &CharStyle {
        let i = self.set_runs.partition_point(|(r, _)| r.end <= b);
        match self.set_runs.get(i).or_else(|| self.set_runs.last()) {
            Some((_, s)) => s,
            None => self.style_at(b),
        }
    }

    /// The face of [`Self::style_at`] `b` ([`FontDb::style_face`]).
    fn face_at(&self, b: usize) -> Option<Arc<FontFace>> {
        match self.run_at(b).and_then(|i| self.runs.get(i).map(|(_, s)| (i, *s))) {
            Some((i, st)) => run_face(self.db, &self.faces, i, st),
            None => self.db.style_face(&self.default),
        }
    }

    /// [`char_directions`] of paragraph `r`.
    fn char_directions(&self, r: &Range<usize>) -> Vec<(Range<usize>, ParaDirection)> {
        char_directions(&self.runs, r)
    }

    /// Set the Greek glyphs `v` of paragraph `r` to break at the polytonic patterns when the paragraph
    /// is in polytonic spelling: `elsewhere` (a part of it in another frame of a thread) or in its
    /// Greek text here. A paragraph without Greek is only looked through for it.
    fn mark_polytonic(&self, r: &Range<usize>, elsewhere: bool, v: &mut [SGlyph]) {
        if v.iter().any(|g| g.hyphen_language.is_greek()) && (elsewhere || self.has_polytonic_greek(r)) {
            for g in v.iter_mut().filter(|g| g.hyphen_language.is_greek()) {
                g.hyphen_language = Language::PolytonicGreek;
            }
        }
    }

    /// Whether the Greek runs of paragraph `r` hold a letter that only polytonic spelling has.
    /// Neighboring runs are read as one text: a letter and its marks can be in two of them.
    fn has_polytonic_greek(&self, r: &Range<usize>) -> bool {
        let polytonic = |stretch: &Range<usize>| self.text.get(stretch.clone()).is_some_and(has_polytonic_letter);
        let first = self.runs.partition_point(|(rr, _)| rr.end <= r.start);
        let mut stretch = r.start..r.start;
        for (rr, st) in self.runs.iter().skip(first).take_while(|(rr, _)| rr.start < r.end) {
            #[cfg(test)]
            count_paragraph_run();
            if !Language::from_tag(st.language.as_deref()).is_greek() {
                continue;
            }
            let (a, b) = (rr.start.max(r.start), rr.end.min(r.end));
            if stretch.end != a {
                if polytonic(&stretch) {
                    return true;
                }
                stretch.start = a;
            }
            stretch.end = b;
        }
        polytonic(&stretch)
    }

    /// Whether a Standard composer sets paragraph `para`: its lines in typed order from left to right
    /// ([`Self::para_order`]), and a complex script glyph by glyph ([`OtFeatures::unshaped_complex`]).
    fn is_standard(&self, para: &ParaStyle) -> bool {
        !self.opts.composer.unwrap_or(para.composer).shapes_complex_scripts()
    }

    /// Shape paragraph `r` (its bidi resolution `bidi`, its attributes `para`).
    fn shape_para(&self, r: Range<usize>, bidi: Option<&BidiInfo<'_>>, para: &ParaStyle) -> Vec<SGlyph> {
        let mut v = Vec::with_capacity(r.len());
        let levels = bidi.map_or(&[][..], |b| &b.levels);
        let separate = self.opts.features.separate || self.source_spacing.is_some_and(|s| s.separate);
        let unshaped_complex = self.is_standard(para);
        let feats = OtFeatures { unshaped_complex, separate, warichu_in_line: self.on_path, ..self.opts.features };
        shape_runs(self.db, self.text, r, &self.runs, &self.inlines, &self.faces, &feats, self.source_spacing, levels, &mut v);
        self.finish_shaping(&mut v, |g| self.style_at(g.byte));
        v
    }

    /// Set [`SGlyph::hyphen`] and [`SGlyph::hyphen_stroked`] on soft hyphens and, with `hyphenate`,
    /// all non-inline glyphs. Resolve the drawable hyphen for each source face once per layout.
    fn find_hyphens(&mut self, hyphenate: bool, sg: &mut [SGlyph]) {
        let db = self.db;
        for g in sg.iter_mut().filter(|g| g.inline.is_none() && (hyphenate || g.is_soft_hyphen())) {
            // The hyphen is drawn in the style after `g`'s cluster ([`crate::shape::hyphen_glyph`]).
            let stroked = stroke_color(self.style_at(g.byte + g.len)).is_some();
            let found = self.hyphens.entry((g.face.id(), stroked)).or_insert_with(|| find_hyphen(db, &g.face, stroked));
            g.hyphen = found.clone();
            g.hyphen_stroked = stroked;
        }
    }

    /// Set shaped glyphs `v` as the type sets them: in vertical type, tate-chu-yoko (by the size
    /// and Tate-chu-yoko of each glyph's `style`) and the cells of upright glyphs; with System
    /// Layout on or Fractional Widths off, whole-point advances.
    fn finish_shaping<'s>(&self, v: &mut [SGlyph], style: impl Fn(&SGlyph) -> &'s CharStyle) {
        if self.vertical {
            tate_chu_yoko(v, self.whole_widths, |g| {
                let st = style(g);
                // Type on a path sets warichu characters as they are, its digits included.
                let warichu = st.warichu && !self.on_path;
                TcyStyle { size: st.size, marked: st.tate_chu_yoko, up: st.tcy_up_down, right: st.tcy_left_right, warichu }
            });
            // An upright glyph advances down the column by its vertical advance (the font's vertical
            // metrics; without them at least one em, as CJK fonts' is), centred across it: a narrow
            // mark like § must not overlap its neighbours. A combining mark shaped into the cluster
            // of the glyph before it takes no cell of its own: it turns with that glyph (`emit`). A
            // tate-chu-yoko block has its one cell already, which holds its upright glyphs.
            for i in 0..v.len() {
                let continues = continues_cluster(i.checked_sub(1).and_then(|p| v.get(p)), v.get(i));
                if continues || !v.get(i).is_some_and(|g| g.tcy.is_none() && stands_upright(g)) {
                    continue;
                }
                let end = (i + 1..v.len()).find(|&j| !continues_cluster(v.get(j - 1), v.get(j))).unwrap_or(v.len());
                // Its tracking, manual kerning and Insert Aki run down the column with its height,
                // so they take the Vertical Scale as it does.
                let spacing_scale = v.get(i).map_or(1.0, |g| upright_spacing_scale(style(g)));
                // Tsume measured the cluster across its glyphs' widths when it was shaped: an
                // upright glyph's blank space runs down its cell, so that is taken back first.
                // What is left of each advance (the font's, with its pair kerning) was shaped at the
                // Horizontal Scale.
                for g in v.get_mut(i..end).unwrap_or_default() {
                    g.upright = true;
                    g.dx += g.tsume_shift;
                    g.tsume_shift = 0.0;
                    let shaped = g.adv + g.tsume - g.spacing;
                    g.tsume = 0.0;
                    g.scale_spacing(spacing_scale);
                    g.adv = shaped * if g.sx > 0.0 { g.sy / g.sx } else { 1.0 } + g.spacing;
                }
                // A glyph with a width of its own keeps its cell however far tracking closes it up.
                let Some(g) = v.get_mut(i).filter(|g| g.adv.max(g.adv - g.spacing) > 0.0) else { continue };
                let cell = upright_cell(g);
                let advance = g.face.advance(g.gid);
                g.dx += (cell - advance * g.sx) * 0.5;
                g.adv += cell - advance * g.sy;
                // Proportional Metrics: `vpal` (and the vertical kerning with it) moves it and
                // changes its length down the column, in fonts with vertical metrics (else the cell
                // stays as it is, #966).
                let mut length = cell;
                if let Some(a) = g.vpal.filter(|_| g.face.vertical_glyph(g.gid).is_some()) {
                    g.dx += a.dx;
                    g.dy += a.dy;
                    g.adv += a.advance;
                    g.proportional = a.proportional;
                    length += a.advance;
                }
                let tsume = style(g).tsume;
                if tsume > 0.0 {
                    self.tighten_upright(g, cell, length, tsume);
                }
            }
        }
        // Warichu: each stretch of marked characters stacked as one block inside its line, after
        // tate-chu-yoko and the upright cells have set the glyphs' lengths along it. Type on a path
        // sets them as they are.
        if !self.on_path {
            warichu::warichu(v, self.text, (self.vertical, self.whole_widths), |g| warichu::WariStyle::of(style(g)));
        }
        // System Layout or Fractional Widths off: whole-point advances, after tate-chu-yoko and the
        // upright cell have set the widths the line breaker will use. A zero advance stays zero.
        if let Some(unit) = self.whole_widths {
            whole_character_widths(v, unit);
        }
    }

    /// Tsume `tsume` on upright glyph `g` in vertical type, its cell `cell` long down the column
    /// and `length` long with the Proportional Metrics change to it: its share of the blank space
    /// above and below what it paints, inside that length, comes out of its advance, and it is
    /// drawn the share above it earlier, keeping its shape. A combining mark in its cluster moves
    /// with it. A glyph that paints nothing keeps its place and length.
    fn tighten_upright(&self, g: &mut SGlyph, cell: f64, length: f64, tsume: f64) {
        let Some(b) = crate::shape::painted_box(self.db, g) else { return };
        // The glyph turns about the center of its cell, which is `upright_centre` above the
        // baseline: a point of it in font units (y down) lands that far below the center, down the
        // column from the top of the cell.
        let centre = cell * 0.5 + upright_centre(g, cell) + g.dy;
        let (a, z) = (centre + b.y0 * g.sy, centre + b.y1 * g.sy);
        let Some((above, below)) = crate::shape::tsume_shares((a.min(z), a.max(z)), length, tsume) else { return };
        g.kern_shift -= above;
        g.tsume_shift = above;
        g.adv -= above + below;
        g.tsume = above + below;
    }

    /// Bullets and numbered lists: put marker `text` (the bullet, or the number and its period;
    /// [`list_markers`]) of list paragraph `pr` (attributes `para`, right to left when `rtl`)
    /// before its glyphs `sg` and return how many glyphs went in (none for a paragraph without a
    /// marker). The marker's characters are set in
    /// [`vectorcraft_doc::text::ParaList::marker_style`], and a tab after them takes the text to
    /// the next tab stop past them on the first line, the left indent plus its list level's indent
    /// ([`ParaStyle::laid_out_left_indent`]) counting as a stop when no explicit stop comes before
    /// it. With the list's [`ListAlign::Right`] that tab goes before them instead, with the same
    /// width: the marker ends where the text starts, and the text starts where it does with
    /// [`ListAlign::Left`]. In a horizontal right-to-left paragraph,
    /// whose indents are mirrored ([`line_indents`]), these are measured from the right, and a
    /// number reads left to right with its period at its left. The tab keeps that width however
    /// the line is aligned or justified. Each of these glyphs stands for no character of the
    /// text: length 0, at the paragraph's first byte, in its first character's run, at the
    /// paragraph's embedding level.
    fn prepend_marker(&self, pr: &Range<usize>, para: &ParaStyle, text: Option<&str>, rtl: bool, sg: &mut Vec<SGlyph>) -> usize {
        let Some(text) = text.filter(|_| para.list.is_some() && !pr.is_empty()) else { return 0 };
        let first = self.style_at(pr.start);
        let mut st = vectorcraft_doc::text::ParaList::marker_style(first);
        // A paragraph that starts with warichu: the marker takes the size of the line, not the
        // block's ([`warichu::warichu_sizes`] set the first character smaller).
        if warichu::stacked(first, self.vertical) && !self.on_path {
            st.size = warichu::WariStyle::of(first).parent_size();
        }
        let run = self.runs.partition_point(|(r, _)| r.end <= pr.start);
        if !self.runs.get(run).is_some_and(|(r, _)| r.start <= pr.start && pr.start < r.end) {
            return 0;
        }
        // The paragraph's direction: the marker starts a right-to-left paragraph at its right.
        let level = if rtl { Level::rtl() } else { Level::ltr() };
        let mut marker = Vec::with_capacity(text.len() + 1);
        shape_range(self.db, text, 0..text.len(), &[(0..text.len(), &st)], &[None], &self.opts.features, &vec![level; text.len()], &mut marker);
        if rtl {
            // [`visual_order`] draws a right-to-left marker's glyphs in reverse: the number's
            // glyphs go in reversed, so that it reads left to right, and the period after them.
            let number = marker.iter().take_while(|g| text.get(g.byte..).is_some_and(|s| !s.starts_with('.'))).count();
            marker[..number].reverse();
        }
        for g in &mut marker {
            g.byte = pr.start;
            g.len = 0;
            g.run = run;
        }
        self.finish_shaping(&mut marker, |_| &st);
        let Some(last) = marker.last() else { return 0 };
        let mut tab = SGlyph { ch: '\t', gid: 0, mark: false, ..last.clone() };
        tab.turn = None;
        tab.flat_turn_center = None;
        tab.dx = 0.0;
        tab.dy = 0.0;
        tab.kern_shift = 0.0;
        tab.aki_shift = 0.0;
        tab.aki = 0.0;
        tab.tsume_shift = 0.0;
        tab.tsume = 0.0;
        tab.tcy = None;
        tab.wari = None;
        tab.vpal = None;
        let left = para.laid_out_left_indent();
        let pen = left + para.first_line_indent + marker.iter().map(|g| g.adv).sum::<f64>();
        let to_indent = left - pen;
        let stop_before_indent = para.tabs.iter().any(|t| t.position > pen + EPS && t.position < left - EPS);
        tab.adv =
            if to_indent > EPS && !stop_before_indent { to_indent } else { tab_advance(&para.tabs, para.tab_interval(), 0.0, pen, sg.iter()).0 };
        if para.list.is_some_and(|l| l.align == ListAlign::Right) {
            marker.insert(0, tab);
        } else {
            marker.push(tab);
        }
        let n = marker.len();
        sg.splice(0..0, marker);
        n
    }

    /// Whether the font's glyph placement moves the start of its caret width.
    fn places_own_width(&self, g: &SGlyph) -> bool {
        g.turn.is_none() && g.inline.is_none() && !(self.vertical && (g.tcy.is_some() || (takes_cell(g) && stands_upright(g))))
    }

    /// How far glyph `g`'s own width moves when the glyph is drawn `shift` further along its
    /// advance: `shift` when its placement sets where that width starts, otherwise 0.
    fn own_width_shift(&self, g: &SGlyph, shift: f64) -> f64 {
        if self.places_own_width(g) { shift } else { 0.0 }
    }

    /// Select color art with the run's proof foreground, then fall back to bitmap glyphs.
    fn glyph_colour(&self, g: &SGlyph) -> Option<crate::colr::ColourContent> {
        let st = self.style_at(g.byte);
        let foreground = crate::colr::Foreground::from_paint(&st.fill, self.opts.color_glyph_ink_links);
        self.db.drawn_colour(&g.face, g.gid, foreground, stroke_color(st))
    }

    fn emit(&mut self, g: &SGlyph, pre: Affine, origin: Point, angle: f64, advance: f64, line: usize) {
        // Only the glyph right after an upright glyph can continue its cluster.
        let cluster = self.upright_cluster.take();
        // Control characters (tabs) and soft hyphens draw nothing (fonts map them to .notdef).
        // Joiners and direction marks are format controls: no ink either, whatever glyph the font maps.
        let blank = g.is_soft_hyphen() || g.ch.is_control() || g.ch == '\u{2028}' || crate::justify::is_format_control(g.ch);
        // A color glyph draws its art (COLR layers, an SVG document) or its image (a bitmap,
        // or COLR paints documents have no form for), not its outline. Try COLR, then SVG, then bitmaps.
        // Art in the text's colors takes the run's fill (black when it isn't a color) and stroke.
        // Inline art and blank controls draw their outline path instead.
        let plain = g.inline.is_some() || blank;
        let (colour, image) = match (!plain).then(|| self.glyph_colour(g)).flatten() {
            Some(crate::colr::ColourContent::Art(art)) => (Some(art), None),
            Some(crate::colr::ColourContent::Image(image)) => (None, Some(image)),
            None => (None, None),
        };
        let src = if g.inline.is_some() || image.is_some() || colour.is_some() {
            std::sync::Arc::new(BezPath::new())
        } else {
            self.db.outline(&g.face, g.gid)
        };
        // A glyph whose leading space was taken off (mojikumi) is drawn that much earlier, and one
        // moved along the line by manual kerning ([`SGlyph::kern_shift`]) that much later: an
        // upright one in vertical type by moving it along the column once it stands upright.
        let upright = self.vertical && g.tcy.is_none() && stands_upright(g) && !(self.on_path && g.inline.is_some());
        let (lead, kern_shift) = if upright { (0.0, 0.0) } else { (g.lead, g.kern_shift) };
        let shift = Affine::translate((kern_shift - lead, -g.bshift));
        let spin = craft_geom::rotate_deg(-g.rotation);
        let placed = Affine::translate((g.dx, g.dy)) * Affine::scale_non_uniform(g.sx, g.sy);
        let pen = match g.turn {
            Some(t) => shift * Affine::translate((t.cell, -t.up - t.rise)) * spin * Affine::translate((-t.own, t.up)),
            None => shift * spin,
        };
        let local = g.inline.as_ref().map_or(pen * placed, |ib| shift * ib.xf);
        let (pivot, turn_center, unturned) = turn_points(g, shift, placed, local);
        let mut m = pre * local;
        // Vertical type: this glyph shares the cell of the upright glyph before it (a combining mark).
        let mut in_cell_before = false;
        // Vertical type on a path: an upright glyph's cell in font units, as (its length with the
        // Proportional Metrics change to it, the height of its top above the baseline).
        let path_cell = (self.vertical && self.on_path && g.inline.is_none() && g.tcy.is_none() && takes_cell(g) && stands_upright(g) && g.sy != 0.0)
            .then(|| {
                let (cell, top) = upright_extent(g);
                let proportional = g.vpal.filter(|_| g.face.vertical_glyph(g.gid).is_some()).map_or(0.0, |a| a.advance) / g.sy;
                (cell + proportional, top)
            });
        // Vertical type on a path: the column is centered on the line Align to Path puts the baseline
        // on, so the em boxes of upright glyphs, tate-chu-yoko blocks and glyphs lying on their side
        // straddle the path. Glyph space here is horizontal path type's: x runs along the path and y
        // across it, to the right of the path's direction.
        if let (true, true, Some(t)) = (self.vertical, self.on_path, g.tcy) {
            // Tate-chu-yoko stands upright as one block: set across the column, centered on its em of
            // it and on the path, its top toward the path's start, then moved by
            // its Up/Down toward the path's start and by its Left/Right to the path's left, whatever
            // the effect does to the glyph's axes. The block's first glyph sets where the block
            // stands; the others take its em, its place on the path and its column, so the block
            // stays whole on a curve.
            let (block, centre) = match self.tcy_block.filter(|_| t.pen > 0.0) {
                Some(b) => b,
                None => {
                    // A later glyph without its first glyph: placed back by its pen offset.
                    let (em, back) =
                        if t.pen > 0.0 { (t.pen, Affine::translate((-t.pen, 0.0))) } else { (self.style_at(g.byte).size, Affine::IDENTITY) };
                    let centre = Point::new(em * 0.5, 0.0);
                    let squeeze =
                        Affine::translate((centre.x, 0.0)) * Affine::scale_non_uniform(t.squeeze, 1.0) * Affine::translate((-centre.x, 0.0));
                    let on_path = pre * back;
                    let mut block = on_path * Affine::rotate_about(-std::f64::consts::FRAC_PI_2, centre) * squeeze;
                    // The effects that keep the glyph's axes fixed leave the block's top toward the
                    // path's end on a path that runs to the left: it turns half a turn about its
                    // center, as an upright glyph does.
                    let tangent = Vec2::new(angle.cos(), angle.sin());
                    if (block * Point::new(centre.x, centre.y - 1.0) - block * centre).dot(tangent) > 0.0 {
                        block = Affine::translate((on_path * centre).to_vec2() * 2.0) * Affine::scale(-1.0) * block;
                    }
                    let left = Vec2::new(tangent.y, -tangent.x);
                    block = Affine::translate(-tangent * t.up + left * t.right) * block;
                    self.tcy_block = Some((block, centre));
                    (block, centre)
                }
            };
            let em = centre.x * 2.0;
            let across = Affine::translate((centre.x - t.width * 0.5 + t.ink, centre.y + g.face.ideographic_centre() * em));
            m = block * across * local;
        } else if self.vertical && self.on_path && (g.inline.is_some() || !stands_upright(g)) {
            // A glyph lying on its side (and an inline graphic) is a quarter turn clockwise from an
            // upright glyph, as horizontal type on the path sets it: its baseline runs along the path
            // and its top faces the path's left. It moves across the path so that the center of its
            // ideographic em box lies on the path.
            // <https://www.w3.org/TR/css-writing-modes-3/#vertical-orientations>
            // <https://www.unicode.org/reports/tr50/>
            let centre = g.face.ideographic_centre() * g.face.units_per_em() * g.sy;
            m = pre * Affine::translate((0.0, centre)) * local;
        } else if self.vertical && self.on_path {
            // An upright glyph is turned in glyph space ([`upright_path_turn`]), so every effect bends it
            // as it bends glyphs lying on their side: its top faces the path's start and the characters
            // of an upright ligature read along the path in order.
            let next = self.out.glyphs.len();
            let after_base = self.out.glyphs.last().is_some_and(|p| p.byte == g.byte && p.line == line && p.len > 0);
            if let Some((_, _, turn, after)) = cluster.filter(|c| c.0 == g.byte && c.1 == next && after_base && g.len > 0) {
                // A later glyph of an upright glyph's cluster: set after it as the shaper placed it,
                // and turned with it, in its glyph space.
                m = turn * Affine::translate((after, 0.0)) * local;
                in_cell_before = true;
                self.upright_cluster = Some((g.byte, next + 1, turn, after));
            } else {
                let (turn, after) = upright_path_turn(g, self.style_at(g.byte).size, pre, local, unturned, angle, advance);
                m = turn * local;
                self.upright_cluster = (g.len > 0).then_some((g.byte, next + 1, turn, after));
            }
        } else if let (true, Some(t)) = (self.vertical, g.tcy) {
            // Tate-chu-yoko: the block set across the column, centred on its em of it, then moved up
            // by its Up/Down and right by its Left/Right (line x runs down the column and line y
            // from right to left across it). Every glyph of the block takes the em of its first
            // glyph, the pen offset of the others.
            let em = if t.pen > 0.0 { t.pen } else { self.style_at(g.byte).size };
            let start = origin.x - t.pen;
            let centre = Point::new(start + em * 0.5, origin.y - g.face.ideographic_centre() * em);
            let across = Affine::translate((centre.x - t.width * 0.5 + t.ink - origin.x, 0.0));
            let squeeze = Affine::translate((centre.x, 0.0)) * Affine::scale_non_uniform(t.squeeze, 1.0) * Affine::translate((-centre.x, 0.0));
            let offset = Affine::translate((-t.up, -t.right));
            m = offset * Affine::rotate_about(-std::f64::consts::FRAC_PI_2, centre) * squeeze * across * m;
        } else if self.vertical && stands_upright(g) {
            let next = self.out.glyphs.len();
            let after_base = self.out.glyphs.last().is_some_and(|p| p.byte == g.byte && p.line == line && p.len > 0);
            // Baseline shift moves it across the column at any Character Rotation: the shift is
            // taken off before the turn and put back after it.
            let shift = pre * Point::new(0.0, -g.bshift) - pre * Point::ZERO;
            let (shift, unshift) = (Affine::translate(shift), Affine::translate(-shift));
            // Where the glyph is drawn down the column: `origin` moved by the space a line sets
            // before the glyph, or back into a gap that closes before it.
            let at = pre.translation().x;
            if let Some((_, _, turn, after)) = cluster.filter(|c| c.0 == g.byte && c.1 == next && after_base && g.len > 0) {
                // A later glyph of an upright glyph's cluster: set after it as the shaper placed
                // it, and turned with it.
                m = shift * turn * Affine::translate((after - at, 0.0)) * unshift * m;
                in_cell_before = true;
                self.upright_cluster = Some((g.byte, next + 1, turn, after));
            } else {
                // Turned about the centre of its cell, which the column's centre line runs through:
                // the middle of its own cell, not of its advance (tracking and justification add
                // space after the cell, and must not push the glyph off the centre line).
                let em = self.style_at(g.byte).size;
                let cell = if takes_cell(g) { upright_cell(g) } else { advance };
                // A leading space taken off moves it up the column after the turn, and the space
                // before a column's first character down it (moving the turning point instead
                // would move it across the column too).
                let middle = Vec2::new(at + cell * 0.5, origin.y - upright_centre(g, cell));
                let turn = Affine::translate((g.kern_shift - g.lead, upright_across(g, em)))
                    * Affine::translate(middle)
                    * craft_geom::rotate_deg(-90.0)
                    * Affine::translate(-middle);
                m = shift * turn * unshift * m;
                // Its own advance across, from where the cell centres it: where the shaper set the
                // next glyph of its cluster.
                let across = g.face.advance(g.gid) * g.sx;
                self.upright_cluster = (g.len > 0).then_some((g.byte, next + 1, turn, at + (cell - across) * 0.5 + across));
            }
        }
        let outline = if src.elements().is_empty() || blank {
            BezPath::new()
        } else {
            let mut p = BezPath::with_capacity(src.elements().len());
            for el in src.elements() {
                p.push(m * *el);
            }
            p
        };
        let font_id = g.face.id();
        // Its own width along the baseline: its font advance through its size, scale and the glyph
        // scaling `pre` adds. In vertical type, an upright glyph's own length down the column is
        // its cell with the Proportional Metrics change to it, and a tate-chu-yoko glyph takes its
        // advance, as an inline graphic does.
        let upright = self.vertical && g.inline.is_none() && g.tcy.is_none() && !in_cell_before && takes_cell(g) && stands_upright(g);
        let path_cell = path_cell.filter(|_| upright);
        let width = if g.inline.is_some() || (self.vertical && g.tcy.is_some()) {
            advance
        } else if upright {
            let proportional = g.vpal.filter(|_| g.face.vertical_glyph(g.gid).is_some()).map_or(0.0, |a| a.advance);
            Some(upright_cell(g) + proportional).filter(|w| w.is_finite() && *w > 0.0).unwrap_or(advance)
        } else {
            let [a, b, ..] = pre.as_coeffs();
            let width = g.turn.map_or_else(|| g.face.advance(g.gid) * g.sx, |t| t.width);
            Some(width * a.hypot(b)).filter(|w| w.is_finite()).unwrap_or(advance)
        };
        // Where its own width starts along its advance: the shaper's placement, a leading space
        // taken off and right-to-left manual kerning move the glyph along the line. An upright or
        // tate-chu-yoko glyph in vertical type starts its cell at the start of its advance, an
        // upright one after the space before a column's first character.
        let along = {
            let [a, b, ..] = pre.as_coeffs();
            a.hypot(b)
        };
        let width_start = if self.places_own_width(g) {
            Some((g.kern_shift + g.dx - g.lead) * along).filter(|s| s.is_finite()).unwrap_or(0.0)
        } else if upright || g.turn.is_some() {
            Some((g.kern_shift - if upright { 0.0 } else { g.lead }) * along).filter(|s| s.is_finite()).unwrap_or(0.0)
        } else {
            0.0
        };
        // On a path, an upright glyph's cell runs along the path from where the glyph's transform
        // sets the cell's top to its foot, moved by the shaper's placement and a baseline shift, and
        // slanted by the path's effect.
        let (width, width_start) = match path_cell {
            Some((cell, top)) => {
                let tangent = Vec2::new(angle.cos(), angle.sin());
                let along = |y: f64| (m * Point::new(0.0, y) - origin).dot(tangent);
                let (start, end) = (along(-top), along(cell - top));
                if start.is_finite() && end > start { (end - start, start) } else { (width, width_start) }
            }
            None => (width, width_start),
        };
        if let Some(art) = g.inline.as_ref().and_then(|ib| ib.art) {
            self.out.inlines.push(InlineGlyph { run: g.run, byte: g.byte, glyph: self.out.glyphs.len(), xf: m, bounds: m.transform_rect_bbox(art) });
        }
        self.out.glyphs.push(PositionedGlyph {
            outline,
            run: g.run,
            byte: g.byte,
            origin,
            advance,
            len: g.len,
            angle,
            line,
            font_id,
            gid: g.gid,
            xf: m,
            // Vertical type keeps its logical order down the column.
            rtl: g.level.is_rtl() && !self.vertical,
            upright,
            scale: 1.0,
            image,
            colour,
            bend: None,
            unturned,
            pivot,
            pair_rise: g.pair_rise(),
            turn_center,
            // On a path its carets divide the cell its width runs along, with the Proportional
            // Metrics change to it.
            carets: if g.inline.is_some() {
                Vec::new()
            } else {
                let length = upright.then(|| path_cell.map_or_else(|| upright_extent(g).0, |(cell, _)| cell));
                ligature_carets(self.text, g, g.level.is_rtl() && !self.vertical, length)
            },
            width,
            width_start,
            warichu: g.wari.map(|w| w.start),
            warichu_line: g.wari.map_or(0.0, |w| w.across),
            off_path: false,
        });
    }

    /// Source-run index covering byte `b` (the cluster start for a letter with its marks).
    fn run_index_at(&self, b: usize) -> Option<usize> {
        let find = |b: usize| {
            let i = self.runs.partition_point(|(r, _)| r.end <= b);
            self.runs.get(i).filter(|(r, _)| r.start <= b).map(|_| i)
        };
        find(b).or_else(|| b.checked_sub(1).and_then(find))
    }

    /// Draw a kashida `len` points long from `at` (the pen on the baseline) on line `line`, as
    /// tatweels in the face, size and style of glyph `g`. Short, Medium and Long kashidas are one
    /// tatweel stretched along the baseline; a Stylistic one is tatweels side by side. Each tatweel
    /// is a glyph at `g`'s byte offset that stands for no character (length 0) and does not
    /// advance: `g`'s advance takes the kashida in. Paint comes from the base letter's run at the
    /// cluster start (`g.byte`), not from a trailing mark that may be the last glyph of the
    /// cluster when harakat are coloured or hidden apart from their letters.
    fn emit_kashida(&mut self, g: &SGlyph, kind: Kashida, len: f64, at: Point, line: usize) {
        let Some((gid, t)) = kashida::tatweel(g) else { return };
        let mut k = SGlyph { gid, adv: t, mark: false, ..g.clone() };
        k.turn = None;
        k.flat_turn_center = None;
        k.dx = 0.0;
        k.dy = 0.0;
        k.kern_shift = 0.0;
        k.aki_shift = 0.0;
        k.aki = 0.0;
        k.tsume_shift = 0.0;
        k.tsume = 0.0;
        k.len = 0;
        k.lead = 0.0;
        k.ch = kashida::TATWEEL;
        k.inline = None;
        k.tcy = None;
        k.wari = None;
        // Base letter's run: `g` may be a mark (last in the shaping cluster) with mark paint.
        if let Some(run) = self.run_index_at(g.byte) {
            k.run = run;
        }
        if kind == Kashida::Stylistic {
            let n = (len / t).round().clamp(1.0, kashida::MAX_TATWEELS) as usize;
            for m in 0..n {
                let x = at.x + m as f64 * t;
                self.emit(&k, Affine::translate((x, at.y)), Point::new(x, at.y), 0.0, 0.0, line);
            }
            return;
        }
        self.emit(&k, Affine::translate((at.x, at.y)) * Affine::scale_non_uniform(len / t, 1.0), at, 0.0, 0.0, line);
    }
}

#[cfg(test)]
mod wrapping_tests;

/// Forced mark-last kashida emitter: the absorbing glyph carries a mark run while the cluster
/// start is a letter run; the tatweel must take the letter run. Reverting the base-run assignment
/// in [`Ctx::emit_kashida`] fails these.
#[cfg(test)]
mod emit_kashida_mark_last {
    use super::*;
    use std::sync::Arc;
    use vectorcraft_doc::color::{Color, Paint};

    fn arabic_face() -> Option<Arc<crate::FontFace>> {
        let db = FontDb::global();
        ["Noto Sans Arabic", "Arial", "Tahoma", "Times New Roman"]
            .into_iter()
            .filter_map(|name| db.face(name, "Regular"))
            .find(|face| face.covers('ب') && face.covers('\u{064E}') && face.covers('\u{0640}'))
    }

    fn force_mark_last(mark_fill: Paint) {
        let Some(face) = arabic_face() else {
            eprintln!("SKIPPED: emit_kashida_mark_last; no Arabic face with tatweel");
            return;
        };
        let Some((tat_gid, _)) = kashida::tatweel(&SGlyph {
            face: Arc::clone(&face),
            gid: 0,
            byte: 0,
            len: 2,
            run: 0,
            adv: 10.0,
            mark: false,
            tracking: 0.0,
            dx: 0.0,
            dy: 0.0,
            kern_shift: 0.0,
            aki_shift: 0.0,
            aki: 0.0,
            tsume_shift: 0.0,
            tsume: 0.0,
            sx: face.upem.recip() * 48.0,
            sy: face.upem.recip() * 48.0,
            spacing_em: 48.0,
            spacing: 0.0,
            bshift: 0.0,
            rotation: 0.0,
            turns_in_cell: false,
            turn: None,
            flat_turn_center: None,
            ascent: 40.0,
            descent: 10.0,
            leading: 0.0,
            cap: 30.0,
            xh: 20.0,
            ch: 'ب',
            tcy: None,
            wari: None,
            inline: None,
            word_end: false,
            keeps_word: false,
            keeps_next: false,
            lead: 0.0,
            proportional: false,
            vpal: None,
            level: Level::rtl(),
            no_break: false,
            vertical_roman: false,
            upright: false,
            cursive: true,
            hyphen_language: crate::hyphen::Language::English,
            hyphen: None,
            hyphen_stroked: false,
        }) else {
            eprintln!("SKIPPED: emit_kashida_mark_last; face has no tatweel");
            return;
        };
        let letter = CharStyle { font_family: face.family.clone(), size: 48.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
        let mut mark = letter.clone();
        mark.fill = mark_fill.clone();
        // "بَ": letter run 0 covers 0..2, mark run 1 covers 2..4. Cluster starts at byte 0.
        let text = "بَ";
        let opts = LayoutOptions::default();
        let db = FontDb::global();
        let mut cx = Ctx {
            on_path: false,
            db,
            text,
            runs: vec![(0..2, &letter), (2..4, &mark)],
            set_runs: Vec::new(),
            inlines: vec![None, None],
            faces: vec![std::cell::OnceCell::new(), std::cell::OnceCell::new()],
            hyphens: HashMap::new(),
            default: letter.clone(),
            opts: &opts,
            vertical: false,
            whole_widths: None,
            source_spacing: None,
            upright_cluster: None,
            tcy_block: None,
            out: TextLayout::default(),
        };
        // Last visual glyph of the cluster: a mark that wrongly keeps the mark run (run 1).
        let mut g = SGlyph {
            face: Arc::clone(&face),
            gid: face.glyph_for('\u{064E}'),
            byte: 0,
            len: 4,
            run: 1,
            adv: 0.0,
            mark: true,
            tracking: 0.0,
            dx: 0.0,
            dy: 0.0,
            kern_shift: 0.0,
            aki_shift: 0.0,
            aki: 0.0,
            tsume_shift: 0.0,
            tsume: 0.0,
            sx: face.upem.recip() * 48.0,
            sy: face.upem.recip() * 48.0,
            spacing_em: 48.0,
            spacing: 0.0,
            bshift: 0.0,
            rotation: 0.0,
            turns_in_cell: false,
            turn: None,
            flat_turn_center: None,
            ascent: 40.0,
            descent: 10.0,
            leading: 0.0,
            cap: 30.0,
            xh: 20.0,
            ch: '\u{064E}',
            tcy: None,
            wari: None,
            inline: None,
            word_end: false,
            keeps_word: false,
            keeps_next: false,
            lead: 0.0,
            proportional: false,
            vpal: None,
            level: Level::rtl(),
            no_break: false,
            vertical_roman: false,
            upright: false,
            cursive: true,
            hyphen_language: crate::hyphen::Language::English,
            hyphen: None,
            hyphen_stroked: false,
        };
        assert_ne!(g.run, 0, "precondition: absorbing glyph has mark run ≠ cluster-start run");
        assert_eq!(cx.style_at(g.byte).fill, letter.fill, "precondition: cluster start is letter paint");
        assert_eq!(mark.fill, mark_fill, "precondition: mark paint differs");
        cx.emit_kashida(&g, Kashida::Long, 20.0, Point::ZERO, 0);
        let tatweels: Vec<_> = cx.out.glyphs.iter().filter(|pg| pg.gid == tat_gid && pg.len == 0).collect();
        assert!(!tatweels.is_empty(), "tatweel emitted");
        for t in tatweels {
            assert_eq!(t.run, 0, "tatweel must use base letter run, not mark run {}", g.run);
            let fill = cx.runs.get(t.run).map(|(_, s)| &s.fill).expect("run");
            assert_eq!(fill, &letter.fill, "tatweel paint is the letter's");
            assert_ne!(fill, &mark_fill, "tatweel must not inherit mark paint");
        }
        // Without the base-run assignment, emit_kashida would keep g.run == 1.
        g.run = 1;
        let mut broken = Ctx {
            on_path: false,
            db,
            text,
            runs: vec![(0..2, &letter), (2..4, &mark)],
            set_runs: Vec::new(),
            inlines: vec![None, None],
            faces: vec![std::cell::OnceCell::new(), std::cell::OnceCell::new()],
            hyphens: HashMap::new(),
            default: letter.clone(),
            opts: &opts,
            vertical: false,
            whole_widths: None,
            source_spacing: None,
            upright_cluster: None,
            tcy_block: None,
            out: TextLayout::default(),
        };
        // Simulate the pre-fix path: clone run from the mark glyph only.
        let mut k = SGlyph { gid: tat_gid, mark: false, ..g.clone() };
        k.len = 0;
        k.ch = kashida::TATWEEL;
        // k.run stays 1 — what emit_kashida did before the fix.
        broken.emit(&k, Affine::IDENTITY, Point::ZERO, 0.0, 0.0, 0);
        assert_eq!(broken.out.glyphs[0].run, 1, "sanity: unrepaired path keeps mark run");
    }

    #[test]
    fn coloured_mark_last_tatweel_uses_letter_run() {
        force_mark_last(Paint::solid(Color::rgb8(200, 30, 30)));
    }

    #[test]
    fn hidden_mark_last_tatweel_uses_letter_run() {
        force_mark_last(Paint::None);
    }
}
