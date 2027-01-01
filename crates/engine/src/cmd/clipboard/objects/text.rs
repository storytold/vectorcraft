//! Text nodes: VectorCraft type as craft-objects text and stories, and back.
//!
//! Complete threads of area type and type on a path share a story. Each pasted frame receives its
//! portion of the story and keeps its links when all frames support threading.
//!
//! What the core can't carry (vertical type, rotated characters, East Asian and Middle Eastern
//! settings, lists, inline graphics, Area and Type on a Path options beyond the core's, ...) is
//! listed in the node's `requires`, so other apps draw its outlines.

use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroU32;

use craft_geom::{Affine, Point, Rect};
use craft_objects::model::{self as co, Fallback, Feature, Group, NodeKind as CoKind, SubPath};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::{
    AreaOptions, CharPosition, FirstBaseline, FirstBaselineMeasure, GlyphForm, Justify, ParaDirection, ScriptMetrics, TabAlign, TypeStyles,
    VerticalAlign,
};
use vectorcraft_doc::{CharStyle, DocSetup, Node, NodeKind, ParaStyle, TabStop, TextKind, TextObject, TextRun, TextStyleDef};
use vectorcraft_text::{FontDb, FontMatch};

use super::super::Clipboard;
use super::budget::NoRoom;
use super::read::Reader;
use super::write::{Mode, Writer, invertible, needs};
use crate::cmd::flatten::{draws_faces, outlined_text, outlined_text_with_marked_graphics, with_three_d_art};
use crate::cmd::textstyles::{NORMAL_CHAR, NORMAL_PARA, char_attrs as char_style_attrs, para_attrs as para_style_attrs, with_attrs};

/// Copy: the kind of type object `n` (its type `t`). In [`Mode::Core`] it is drawn with core
/// kinds only (a fallback holds no text). What the core can't carry goes to `own`.
pub(super) fn to_objects(w: &mut Writer<'_>, n: &Node, t: &TextObject, mode: Mode, own: &mut Vec<&'static str>) -> Option<CoKind> {
    // A frame its transform collapses has no space of its own to set text in.
    if mode == Mode::Core || !invertible(t.xf) {
        return Some(outlines(w, n, mode, own));
    }
    own.extend(unsupported(n, t));
    let story = story(w, t, own);
    let id = co::StoryId(table_id(w.payload.stories.len()));
    w.payload.stories.push(story);
    let mut text = co::Text::new(id, frame(t, own));
    if matches!(t.kind, TextKind::Area { .. }) {
        let followed = || w.clip.text_threads.iter().any(|thread| thread.iter().position(|id| *id == n.id).is_some_and(|i| i + 1 < thread.len()));
        area(&mut text, t, followed, own);
    }
    Some(CoKind::Text(text))
}

/// The fallback of text node `local` (in its own space, `unit` points a unit on the page), drawn
/// without its own opacity, blending and visibility: its outlines, or what Object › Expand makes of
/// it when its effects, opacity mask or inline graphics need more than the outlines show.
pub(super) fn fallback(w: &mut Writer<'_>, local: &Node, own: &[&'static str], unit: f64) -> Option<Fallback> {
    let outlines_do = !own.iter().any(|f| [needs::EFFECTS, needs::OPACITY_MASK, needs::INLINE_ART, needs::PERSPECTIVE].contains(f));
    if outlines_do && let Some(outlines) = outlined_text(&w.doc, local, w.clipping) {
        let mark = w.mark();
        let mut lost = Vec::new();
        let nodes = outlines.children().into_iter().flatten().filter_map(|c| w.node(c, false, Mode::Core, &mut lost)).collect();
        if lost.is_empty() {
            return Some(Fallback::Nodes(nodes));
        }
        w.drop_since(mark);
    }
    w.fallback(local, unit)
}

/// Type as its outlines, painted as the type is, and on its perspective plane when it has one. Its
/// inline graphics are their art while the copy has room for it
/// ([`super::budget::SymbolBudget::graphics`]), and hold the image of a member with a 3D effect in
/// Rendered mode ([`with_three_d_art`]).
fn outlines(w: &mut Writer<'_>, n: &Node, mode: Mode, own: &mut Vec<&'static str>) -> CoKind {
    // The outlines group carries the node's transparency, which the node itself keeps: only its
    // members are drawn here.
    let drawn = w.on_plane(n);
    if drawn.is_none() && n.projection().is_some() {
        // Its flat outlines leave the plane.
        own.push(needs::PERSPECTIVE);
    }
    let outlines = if drawn.is_some() {
        drawn
    } else if w.clipping {
        // Inline graphics are no part of a region to clip by.
        outlined_text(&w.doc, n, true)
    } else {
        let make = || with_three_d_art(draws_faces(n), || outlined_text_with_marked_graphics(&w.doc, n));
        match w.symbols.graphics(&w.doc, n, make) {
            Ok(mut art) => {
                if let Some(art) = &mut art {
                    vectorcraft_render::effects::unmark_inlines(art);
                }
                art
            }
            Err(NoRoom) => {
                own.push(needs::INLINE_ART);
                outlined_text(&w.doc, n, false)
            }
        }
    };
    let Some(outlines) = outlines else {
        own.push(needs::TEXT);
        return CoKind::Group(Group::default());
    };
    let mut children = Vec::new();
    for c in outlines.children().into_iter().flatten() {
        let mut lost = Vec::new();
        children.extend(w.node(c, false, mode, &mut lost));
        own.extend(lost);
    }
    CoKind::Group(Group { children, ..Group::default() })
}

fn table_id(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

/// The features of type object `n` (its type `t`) beyond its characters' that the core can't
/// carry.
fn unsupported(n: &Node, t: &TextObject) -> Vec<&'static str> {
    let mut out = Vec::new();
    let mut add = |on: bool, name| {
        if on {
            out.push(name);
        }
    };
    let on_path = matches!(t.kind, TextKind::OnPath { .. });
    add(t.vertical, needs::VERTICAL_TEXT);
    add(!t.ruby.is_empty(), needs::RUBY);
    add(t.dynamic_text, if on_path { needs::PATH_TYPE_OPTIONS } else { needs::AREA_TYPE_OPTIONS });
    add(!t.wrap.is_empty(), needs::TEXT_WRAP);
    add(t.optical_margin || t.system_layout || !t.fractional_widths, needs::TEXT_LAYOUT);
    add(t.file_fonts.is_some(), needs::FILE_FONTS);
    add(t.source_lines_in_use().is_some() || t.source_spacing_in_use().is_some(), needs::TEXT_LAYOUT);
    // Pasted type measures its lines by their cap height ([`frame_type`]).
    add(!t.cap_height_lines && vectorcraft_text::uses_shaped_frame(t), needs::TEXT_LAYOUT);
    add(t.type_path_appearance().is_some(), needs::TYPE_PATH_PAINT);
    add(n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none()), needs::CONTAINER_PAINT);
    add(on_path && (t.path_effect != Default::default() || t.path_align != Default::default() || t.path_spacing != 0.0), needs::PATH_TYPE_OPTIONS);
    add(t.runs.iter().any(|r| r.inline.is_some()), needs::INLINE_ART);
    add(n.projection().is_some(), needs::PERSPECTIVE);
    let d = ParaStyle::default();
    for p in t.para_styles() {
        add(p.list.is_some(), needs::LISTS);
        add(
            p.composer != d.composer || p.justification != d.justification || p.hyphenation != d.hyphenation || p.default_tab_interval.is_some(),
            needs::TEXT_LAYOUT,
        );
        add(
            p.mojikumi != d.mojikumi
                || p.mojikumi_before_roman.is_some()
                || p.mojikumi_after_roman.is_some()
                || p.leading_model != d.leading_model
                || p.burasagari != d.burasagari
                || p.kinsoku != d.kinsoku
                || p.kinsoku_set.is_some()
                || p.kinsoku_type != d.kinsoku_type
                || p.bunri_kinshi != d.bunri_kinshi
                || p.kurikaeshi_moji_shori != d.kurikaeshi_moji_shori
                || p.roman_hanging != d.roman_hanging,
            needs::EAST_ASIAN_TYPE,
        );
        add(p.kashida != d.kashida, needs::MIDDLE_EASTERN_TYPE);
    }
    out
}

/// The story of `t`: its text, runs and paragraphs. The frame is added once its node has an id.
pub(super) fn story(w: &mut Writer<'_>, t: &TextObject, own: &mut Vec<&'static str>) -> co::Story {
    let text = t.plain_text();
    let bounds = gradient_box(t);
    let mut runs = Vec::new();
    for r in t.runs.iter().filter(|r| !r.text.is_empty()) {
        let style = r.style.style_name.as_deref().and_then(|name| char_style_id(w, name));
        runs.push(co::Run { style, ..co::Run::new(r.text.len(), char_attrs(w, &r.style, bounds, t.vertical, own)) });
    }
    if runs.is_empty() {
        // Empty type keeps the attributes typing into it would take.
        let first = t.first_style();
        let style = first.style_name.as_deref().and_then(|name| char_style_id(w, name));
        runs.push(co::Run { style, ..co::Run::new(0, char_attrs(w, &first, bounds, t.vertical, own)) });
    }
    let paragraphs = t
        .paragraph_styles()
        .iter()
        .zip(text.split('\n'))
        .map(|(p, s)| co::Paragraph {
            style: p.style_name.as_deref().and_then(|name| para_style_id(w, name)),
            attrs: para_attrs(p, s),
            ..co::Paragraph::default()
        })
        .collect();
    co::Story { text, paragraphs, runs, ..co::Story::default() }
}

/// Writes the shared story for the frames in `ids`. Returns `None` to keep their separate stories
/// when a gradient is fitted to a frame's text or the format cannot carry all of the story's styles.
/// What the unused story added is dropped then, and its room for gradient stops given back.
pub(super) fn thread_story(w: &mut Writer<'_>, ids: &[vectorcraft_doc::NodeId]) -> Option<co::Story> {
    let frames: Vec<_> = ids.iter().map(|id| crate::cmd::threads::text_of(&w.doc, *id)).collect::<Option<_>>()?;
    let mut first = (**frames.first()?).clone();
    if frames.iter().any(|frame| gradient_box(frame).is_some()) {
        return None;
    }
    first.runs = vectorcraft_text::thread::story(&frames);
    first.set_paragraph_styles(vectorcraft_text::thread::story_paras(&frames, &[]));
    let mark = w.mark();
    let mut own = Vec::new();
    let joined = story(w, &first, &mut own);
    if !own.is_empty() {
        w.drop_since(mark);
        return None;
    }
    Some(joined)
}

/// The box gradients fitted to the type are drawn in (its layout's bounds in text space), when a
/// character's paint has such a gradient.
fn gradient_box(t: &TextObject) -> Option<Rect> {
    let fitted = |p: &Paint| matches!(p, Paint::Gradient(g) if g.geom.is_none());
    t.runs.iter().any(|r| fitted(&r.style.fill) || fitted(&r.style.stroke)).then(|| vectorcraft_text::layout(FontDb::global(), t).bounds)
}

fn frame(t: &TextObject, own: &mut Vec<&'static str>) -> co::Frame {
    match &t.kind {
        TextKind::Point => co::Frame::Point { origin: Point::ZERO },
        TextKind::Area { frame } => co::Frame::Area { path: SubPath::from_geom(frame) },
        TextKind::OnPath { path, .. } => {
            if path.subpaths.len() != 1 || t.kind.starts_before_path() {
                own.push(needs::PATH_TYPE_OPTIONS);
            }
            let (mut start, mut end) = t.kind.path_span().unwrap_or((0.0, 1.0));
            let mut subpaths = match path.subpaths.first() {
                // The span round a closed path may run on past its start: the path starts at the
                // span's start instead.
                Some(sp) if sp.closed && path.subpaths.len() == 1 => {
                    let rotated = started_at(sp, start);
                    (start, end) = (0.0, end - start);
                    SubPath::from_geom(&craft_geom::PathData::single(rotated))
                }
                _ => SubPath::from_geom(path),
            };
            let path = if subpaths.is_empty() { SubPath::new(Vec::new(), false) } else { subpaths.swap_remove(0) };
            co::Frame::OnPath { path, start, end: end.min(1.0), flip: false }
        }
    }
}

/// Closed subpath `sp` starting at fraction `at` (0..1) of its length, at a new anchor unless one
/// is there.
fn started_at(sp: &craft_geom::SubPath, at: f64) -> craft_geom::SubPath {
    use craft_geom::kurbo::ParamCurveArclen;
    const ACCURACY: f64 = 1e-4;
    let lengths: Vec<f64> =
        (0..sp.segment_count()).map(|i| craft_geom::path::measured_arclen(&craft_geom::PathSeg::Cubic(sp.segment(i)), ACCURACY)).collect();
    let mut left = at * lengths.iter().sum::<f64>();
    let mut sp = sp.clone();
    let mut first = 0;
    for (i, l) in lengths.into_iter().enumerate() {
        if left < l {
            let t = sp.segment(i).inv_arclen(left, ACCURACY);
            first = if t <= 1e-9 {
                i
            } else if t >= 1.0 - 1e-9 {
                i + 1
            } else {
                sp.insert_anchor(i, t)
            };
            break;
        }
        left -= l;
    }
    let mut anchors = sp.anchors.to_vec();
    if !anchors.is_empty() {
        let n = anchors.len();
        anchors.rotate_left(first % n);
    }
    craft_geom::SubPath::new(anchors, true)
}

/// Whether the lines of type `t` go lower or higher than its own Area Type Options put them
/// ([`AreaOptions::lines_lower`]).
fn lines_moved(t: &TextObject) -> bool {
    t.area.lines_lower() != (0.0, 0.0)
}

/// Whether type `t` has an Ascent measured by its letters. The format's Ascent is the font's own, as
/// vertical type is laid out.
fn ascent_by_letters(t: &TextObject) -> bool {
    !t.vertical && t.area.first_baseline == FirstBaseline::Ascent && t.area.measure() == FirstBaselineMeasure::Letters
}

/// The Area Type Options that set the lines of type `t` where they are, for type that the format's
/// options would set elsewhere ([`lines_moved`], [`ascent_by_letters`]): with a fixed first baseline.
/// Centered type and type at the bottom whose lines moved has it measured from the top, and so has
/// centered type in a frame that isn't a rectangle, where the height of the first line's font counts
/// too. `None` when a line would be elsewhere with them, or when a frame that is `followed` by another
/// could take a line from it. Type too large for its frame, without a line to keep in place, has its own
/// options.
fn fixed_lines(t: &TextObject, followed: impl Fn() -> bool) -> Option<AreaOptions> {
    let lay_out = |t: &TextObject| vectorcraft_text::layout(FontDb::global(), t).lines;
    let mut fixed = t.clone();
    fixed.area.line_shift = None;
    let lines = lay_out(t);
    let Some(first) = lines.first() else { return Some(fixed.area) };
    let mut offset = first.first_baseline;
    if !lines_moved(t) {
        if t.area.vertical_align == VerticalAlign::Center && vectorcraft_text::uses_shaped_frame(t) {
            let TextKind::Area { frame } = &t.kind else { return None };
            fixed.area.vertical_align = VerticalAlign::Top;
            offset = first.baseline - frame.bounds()?.y0 - t.area.inset.max(0.0);
        }
    } else if t.area.vertical_align != VerticalAlign::Top {
        if matches!(t.area.vertical_align, VerticalAlign::Center | VerticalAlign::Bottom) {
            fixed.area.vertical_align = VerticalAlign::Top;
        }
        let lower = first.baseline - lay_out(&fixed).first()?.baseline;
        // The frame holds as many lines as fit below its top, and more once they start higher.
        if lower < -1e-6 && followed() {
            return None;
        }
        offset += lower;
    }
    (fixed.area.first_baseline, fixed.area.first_baseline_min) = (FirstBaseline::Fixed, offset);
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let placed = lay_out(&fixed);
    let alike = placed.len() == lines.len() && placed.iter().zip(&lines).all(|(a, b)| near(a.baseline, b.baseline) && near(a.x0, b.x0));
    alike.then_some(fixed.area)
}

/// Writes the Area Type Options of `t` to `text`. The predicate `followed` says whether another
/// frame comes after this one in the thread.
fn area(text: &mut co::Text, t: &TextObject, followed: impl Fn() -> bool, own: &mut Vec<&'static str>) {
    let elsewhere = lines_moved(t) || ascent_by_letters(t);
    let fixed = if elsewhere { fixed_lines(t, followed) } else { None };
    if elsewhere && fixed.is_none() {
        own.push(needs::TEXT_LAYOUT);
    }
    let a = fixed.as_ref().unwrap_or(&t.area);
    text.columns = NonZeroU32::new(u32::try_from(a.columns).unwrap_or(1)).unwrap_or(NonZeroU32::MIN);
    text.gutter = a.gutter;
    text.insets = co::Insets { top: a.inset, right: a.inset, bottom: a.inset, left: a.inset };
    text.vertical_align = match a.vertical_align {
        VerticalAlign::Top => co::VerticalAlign::Top,
        VerticalAlign::Center => co::VerticalAlign::Centre,
        VerticalAlign::Bottom => co::VerticalAlign::Bottom,
        VerticalAlign::Justify => co::VerticalAlign::Justify,
    };
    text.first_baseline = match a.first_baseline {
        FirstBaseline::Ascent | FirstBaseline::EmBoxHeight => co::FirstBaseline::Ascent,
        FirstBaseline::CapHeight => co::FirstBaseline::CapHeight,
        FirstBaseline::XHeight => co::FirstBaseline::XHeight,
        FirstBaseline::Leading => co::FirstBaseline::Leading,
        FirstBaseline::Fixed => co::FirstBaseline::Fixed { offset: a.first_baseline_min },
    };
    let fixed = a.first_baseline == FirstBaseline::Fixed;
    if a.rows > 1 || a.fit != Default::default() || a.first_baseline == FirstBaseline::EmBoxHeight || (!fixed && a.first_baseline_min != 0.0) {
        own.push(needs::AREA_TYPE_OPTIONS);
    }
}

/// Character attributes `s` resolved for the format. `bounds`: the box gradients fitted to the
/// type are drawn in; `vertical`: the type is vertical.
fn char_attrs(w: &mut Writer<'_>, s: &CharStyle, bounds: Option<Rect>, vertical: bool, own: &mut Vec<&'static str>) -> co::CharAttrs {
    let mut a = co::CharAttrs::new(font_id(w, &s.font_family, &s.font_style), s.size);
    a.leading = s.leading.map_or(co::Leading::Auto, co::Leading::Points);
    a.tracking = s.tracking;
    a.kerning = match s.kerning {
        // Manual kerning spaces each pair by its amount in place of the font's kerning.
        Some(k) => {
            a.tracking += k;
            co::Kerning::None
        }
        None if s.optical_kerning => co::Kerning::Optical,
        None => co::Kerning::Metrics,
    };
    a.baseline_shift = s.baseline_shift;
    a.horizontal_scale = s.h_scale / 100.0;
    a.vertical_scale = s.v_scale / 100.0;
    a.fill = w.paint(&s.fill, s.fill_opacity, bounds, own);
    if s.has_stroke() {
        a.stroke = w.paint(&s.stroke, s.stroke_opacity, bounds, own);
        a.stroke_width = s.stroke_width;
    }
    a.underline = s.underline;
    a.strikethrough = s.strikethrough;
    a.caps = if s.all_caps {
        co::Caps::All
    } else if s.small_caps.is_some() {
        co::Caps::Small
    } else {
        co::Caps::Normal
    };
    a.position = match s.position {
        CharPosition::Normal => co::Position::Normal,
        CharPosition::Superscript(_) => co::Position::Superscript,
        CharPosition::Subscript(_) => co::Position::Subscript,
    };
    a.features = features(s, vertical);
    a.variations = s.font_axes.iter().filter_map(|(tag, v)| Some((co::Tag::new(tag)?, *v as f32))).collect();
    a.language = s.language.clone().unwrap_or_default();

    let d = CharStyle::default();
    let mut add = |on: bool, name| {
        if on {
            own.push(name);
        }
    };
    add(s.rotation != 0.0, needs::CHAR_ROTATION);
    add(
        s.aki_left != 0.0
            || s.aki_right != 0.0
            || s.tsume != 0.0
            || s.tate_chu_yoko
            || s.standard_vertical_roman
            || s.warichu
            || s.char_align != d.char_align,
        needs::EAST_ASIAN_TYPE,
    );
    add(
        s.char_direction.is_some() || s.digits != d.digits || s.diacritic_horizontal != 0.0 || s.diacritic_vertical != 0.0,
        needs::MIDDLE_EASTERN_TYPE,
    );
    add(s.kerning_before != 0.0 || s.no_break, needs::TEXT_LAYOUT);
    add(s.glyph_alternate.is_some(), needs::GLYPH_ALTERNATE);
    add(s.font_height_reference != d.font_height_reference, needs::FONT_HEIGHT);
    add(
        s.has_stroke()
            && (s.stroke_dash.as_ref().is_some_and(|x| x.is_dashed())
                || s.stroke_align != d.stroke_align
                || s.stroke_cap != d.stroke_cap
                || s.stroke_join != d.stroke_join),
        needs::CHAR_STROKE_STYLE,
    );
    a
}

/// The OpenType features `s` sets, its glyph form and proportional metrics among them.
fn features(s: &CharStyle, vertical: bool) -> BTreeMap<co::Tag, u32> {
    let mut out = BTreeMap::new();
    for f in &s.features {
        let (name, value) = match (f.strip_prefix('-'), f.split_once('=')) {
            (Some(name), _) => (name, Some(0)),
            (None, Some((name, v))) => (name, v.parse().ok()),
            (None, None) => (f.as_str(), Some(1)),
        };
        if let (Some(tag), Some(value)) = (co::Tag::new(name), value) {
            out.insert(tag, value);
        }
    }
    let form = s.glyph_form.feature().and_then(|f| std::str::from_utf8(f).ok());
    let proportional = s.proportional_metrics.then_some(if vertical { "vpal" } else { "palt" });
    for tag in form.into_iter().chain(proportional).filter_map(co::Tag::new) {
        out.entry(tag).or_insert(1);
    }
    out
}

/// The font table's entry for `family` and `style`, added on first use with the installed face's
/// PostScript name and traits when there is one.
fn font_id(w: &mut Writer<'_>, family: &str, style: &str) -> co::FontId {
    let at = match w.payload.fonts.iter().position(|f| f.family == family && f.style == style) {
        Some(at) => at,
        None => {
            w.payload.fonts.push(font(family, style));
            w.payload.fonts.len() - 1
        }
    };
    co::FontId(table_id(at))
}

fn font(family: &str, style: &str) -> co::Font {
    let mut f = co::Font::new(family, style);
    if let Some((face, FontMatch::Exact)) = FontDb::global().resolve(family, style) {
        f.postscript_name = Some(face.postscript_name()).filter(|n| !n.is_empty());
        f.weight = f64::from(face.weight);
        // The OS/2 width classes 1 to 9.
        const WIDTHS: [f64; 9] = [50.0, 62.5, 75.0, 87.5, 100.0, 112.5, 125.0, 150.0, 200.0];
        f.width = usize::from(face.traits.likeness.width).checked_sub(1).and_then(|i| WIDTHS.get(i)).copied().unwrap_or(100.0);
        f.slope = if face.italic { co::Slope::Italic } else { co::Slope::Upright };
    }
    f
}

/// The text styles of `clip` over the Normal ones and the default fill of the document it was
/// copied in.
pub(super) fn type_styles(clip: &Clipboard) -> TypeStyles {
    let over = |normal: &Option<TextStyleDef>, defs: &[TextStyleDef]| normal.iter().chain(defs).cloned().collect::<Vec<_>>();
    let normal = &clip.normal_type;
    let default = CharStyle { fill: Paint::solid(normal.color.unwrap_or(Color::BLACK)), ..CharStyle::default() };
    TypeStyles::new(&over(&normal.char_style, &clip.char_styles), &over(&normal.para_style, &clip.para_styles), default)
}

/// The character style table's entry for the clipboard's style `name`, added on first use; `None`
/// for the Normal style, which every app has its own of, and for a style the clipboard lacks.
fn char_style_id(w: &mut Writer<'_>, name: &str) -> Option<co::CharStyleId> {
    if name == NORMAL_CHAR {
        return None;
    }
    if let Some(at) = w.payload.char_styles.iter().position(|s| s.name == name) {
        return Some(co::CharStyleId(table_id(at)));
    }
    let clip = w.clip;
    let def = clip.char_styles.iter().find(|d| d.name == name)?;
    // A style whose attributes do not read is left out.
    with_attrs(&CharStyle::default(), &def.attrs, "clipboard").ok()?;
    let style = w.styles.char_look(name);
    // A style has no place on the page; what its paint can't carry its text's fallbacks show.
    let attrs = char_attrs(w, &style, None, false, &mut Vec::new());
    w.payload.char_styles.push(co::CharStyle::new(name, attrs));
    Some(co::CharStyleId(table_id(w.payload.char_styles.len() - 1)))
}

/// As [`char_style_id`], for paragraph styles.
fn para_style_id(w: &mut Writer<'_>, name: &str) -> Option<co::ParaStyleId> {
    if name == NORMAL_PARA {
        return None;
    }
    if let Some(at) = w.payload.para_styles.iter().position(|s| s.name == name) {
        return Some(co::ParaStyleId(table_id(at)));
    }
    let clip = w.clip;
    let def = clip.para_styles.iter().find(|d| d.name == name)?;
    let normal = clip.normal_type.para_style.iter().chain(&clip.para_styles).find(|d| d.name == NORMAL_PARA);
    let base = normal.and_then(|n| with_attrs(&ParaStyle::default(), &n.attrs, "clipboard").ok()).unwrap_or_default();
    let style: ParaStyle = with_attrs(&base, &def.attrs, "clipboard").ok()?;
    // The payload gives a style every character attribute or none, so one that sets some, itself or
    // through the Normal paragraph style, carries the others as its paragraphs have them.
    let given = (!w.styles.para_attrs(Some(name)).is_empty()).then(|| w.styles.base(Some(name)));
    let char = given.map(|st| char_attrs(w, &st, None, false, &mut Vec::new()));
    w.payload.para_styles.push(co::ParaStyle { char, ..co::ParaStyle::new(name, para_attrs(&style, "")) });
    Some(co::ParaStyleId(table_id(w.payload.para_styles.len() - 1)))
}

/// Whether paragraph `text` runs right to left by its first strong character.
fn auto_rtl(text: &str) -> bool {
    unicode_bidi::get_base_direction(text) == unicode_bidi::Direction::Rtl
}

/// Paragraph attributes `p` of paragraph `text` resolved for the format. VectorCraft's tab stops
/// are measured from the left edge of the text, the format's from the start indent.
fn para_attrs(p: &ParaStyle, text: &str) -> co::ParaAttrs {
    let rtl = match p.direction {
        Some(ParaDirection::RightToLeft) => true,
        Some(ParaDirection::LeftToRight) => false,
        None => auto_rtl(text),
    };
    let (start_indent, end_indent) = if rtl { (p.right_indent, p.left_indent) } else { (p.left_indent, p.right_indent) };
    let align = match (p.justify, rtl) {
        (Justify::Auto, _) | (Justify::Left, false) | (Justify::Right, true) => co::TextAlign::Start,
        (Justify::Left, true) | (Justify::Right, false) => co::TextAlign::End,
        (Justify::Center, _) => co::TextAlign::Centre,
        (Justify::JustifyLeft, false) | (Justify::JustifyRight, true) => co::TextAlign::JustifyStart,
        (Justify::JustifyLeft, true) | (Justify::JustifyRight, false) => co::TextAlign::JustifyEnd,
        (Justify::JustifyCenter, _) => co::TextAlign::JustifyCentre,
        (Justify::JustifyAll, _) => co::TextAlign::JustifyAll,
    };
    let tab = |t: &TabStop| co::TabStop {
        position: t.position - p.left_indent,
        align: match t.align {
            TabAlign::Left => co::TabAlign::Start,
            TabAlign::Center => co::TabAlign::Centre,
            TabAlign::Right => co::TabAlign::End,
            TabAlign::Decimal => co::TabAlign::Decimal,
        },
        leader: Some(t.leader.clone()).filter(|l| !l.is_empty()),
        decimal: (t.align == TabAlign::Decimal && t.align_on != '.').then_some(t.align_on),
    };
    co::ParaAttrs {
        align,
        first_indent: p.first_line_indent,
        start_indent,
        end_indent,
        space_before: p.space_before,
        space_after: p.space_after,
        tabs: p.tabs.iter().map(tab).collect(),
        direction: if rtl { co::Direction::Rtl } else { co::Direction::Ltr },
        hyphenation: p.hyphenate,
    }
}

/// Paste: VectorCraft's node for text node `node`, in the node's own space; the reader places it
/// by the node's transform. `None`: the reader draws the node's fallback.
pub(super) fn from_objects(r: &mut Reader, node: &co::Node, _text: &co::Text) -> Option<Node> {
    let t = r.texts.remove(&node.id)?;
    let id = r.id();
    r.frame_ids.insert(node.id, id);
    Some(Node::new(id, NodeKind::Text(Box::new(t))))
}

/// Before the nodes are read: the payload's text styles as the document's, and the type each text
/// node of `roots` pastes as, its story shared out among the frames that show it. Stories already
/// prepared keep their type.
pub(super) fn prepare(r: &mut Reader, roots: &[co::Node]) {
    let mut frames = HashMap::new();
    collect(roots, &mut frames);
    if frames.is_empty() {
        return;
    }
    styles(r);
    let stories = std::mem::take(&mut r.payload.stories);
    for story in &stories {
        let shown: Vec<(co::NodeId, &co::Text)> = story.frames.iter().filter_map(|id| Some((*id, *frames.get(id)?))).collect();
        if shown.iter().any(|(id, _)| r.texts.contains_key(id)) {
            continue;
        }
        let (runs, paras) = story_runs(r, story);
        let mut types: Vec<TextObject> = shown.iter().map(|(_, text)| frame_type(r, text)).collect();
        match types.as_mut_slice() {
            [] => {}
            [one] => {
                one.runs = runs;
                one.set_paragraph_styles(paras);
            }
            many => {
                let linked = shown.len() == story.frames.len() && many.iter().all(|t| !matches!(t.kind, TextKind::Point));
                if linked {
                    r.threads.push(story.frames.clone());
                } else {
                    r.report.drop_feature(Feature::ThreadedText);
                }
                let slices = {
                    let refs: Vec<&TextObject> = many.iter().collect();
                    vectorcraft_text::thread::distribute(FontDb::global(), &refs, &runs, &paras)
                };
                for (t, slice) in many.iter_mut().zip(slices) {
                    if linked {
                        t.first_para_continues = slice.continues;
                        t.polytonic_ends = slice.polytonic_ends;
                        t.set_list_counts(slice.list_counts());
                    }
                    t.runs = slice.runs;
                    t.ruby = slice.ruby;
                    t.set_paragraph_styles(slice.paras);
                }
            }
        }
        for ((id, _), t) in shown.iter().zip(types) {
            r.texts.insert(*id, t);
        }
    }
    r.payload.stories = stories;
}

/// Where a table lifted out of a story whose frames are `frames` goes, as craft-objects
/// recommends, read per column: in the column that shows the end of paragraph `after`, its top
/// just below that paragraph's last line (the top of the first column when `after` is `None`) and
/// its start side, by the table's direction, at the column's start edge. A table taller than the
/// room left there goes whole to the top of the next column, of that frame or the story's next,
/// that is tall enough, as a story moves a table that doesn't fit; when none is, it stays below
/// the paragraph. The frame's id and the table's transform in the frame node's own space; `None`
/// when no frame of the story pastes as type.
pub(super) fn inline_table_place(r: &Reader, frames: &[co::NodeId], after: Option<usize>, table: &co::Table) -> Option<(co::NodeId, Affine)> {
    let shown: Vec<(co::NodeId, &TextObject)> = frames.iter().filter_map(|id| Some((*id, r.texts.get(id)?))).collect();
    let refs: Vec<&TextObject> = shown.iter().map(|(_, t)| *t).collect();
    let continued = vectorcraft_text::thread::continued(&refs);
    // The frame holding the end of paragraph `after`, and that paragraph's index in its text.
    let (mut at, mut local) = (0, None);
    if let Some(after) = after {
        let mut first = 0;
        for (i, t) in refs.iter().enumerate() {
            if i > 0 && continued[i] {
                first -= 1;
            }
            let count = t.paragraph_count();
            if (first..first + count).contains(&after) {
                (at, local) = (i, Some(after - first));
            }
            first += count;
        }
    }
    let (id, t) = *shown.get(at)?;
    let layout = vectorcraft_text::layout(FontDb::global(), t);
    // Paragraph `after`'s last line: below it, in its column.
    let line = local.and_then(|p| {
        let text = t.plain_text();
        let start: usize = text.split('\n').take(p).map(|s| s.len() + 1).sum();
        let end = start + text[start..].find('\n').unwrap_or(text.len() - start);
        layout.lines.iter().rev().find(|l| l.start >= start && l.end <= end).or(layout.lines.last())
    });
    // Pasted type is horizontal: its lines' space is its text space.
    let placed = |t: &TextObject, column: Rect, top: f64| {
        let x = match table.direction {
            co::Direction::Rtl => column.x1 - table.width(),
            _ => column.x0,
        };
        t.xf * Affine::translate((x, top))
    };
    let column = line.map_or(0, |l| l.region);
    let Some(&first) = layout.frames.get(column) else {
        // Point and on-path type have no columns: below the line, at the text's start edge.
        let top = line.map(|l| l.baseline + l.descent).or(layout.lines.first().map(|l| l.baseline - l.ascent)).unwrap_or(0.0);
        return Some((id, placed(t, layout.bounds, top)));
    };
    let top = line.map_or(first.y0, |l| l.baseline + l.descent);
    let height = table.height();
    if top + height <= first.y1 + 1e-6 {
        return Some((id, placed(t, first, top)));
    }
    // The columns after it, in this frame and then the story's later frames.
    let later = layout.frames[column + 1..].iter().map(|c| (id, t, *c));
    let next_frames =
        shown[at + 1..].iter().flat_map(|&(id, t)| vectorcraft_text::layout(FontDb::global(), t).frames.into_iter().map(move |c| (id, t, c)));
    let fits = later.chain(next_frames).find(|(_, _, c)| height <= c.height() + 1e-6);
    Some(match fits {
        Some((id, t, c)) => (id, placed(t, c, c.y0)),
        None => (id, placed(t, first, top)),
    })
}

/// Every text node among `nodes` and their members, by id. Fallbacks hold no text.
fn collect<'a>(nodes: &'a [co::Node], out: &mut HashMap<co::NodeId, &'a co::Text>) {
    for n in nodes {
        match &n.kind {
            CoKind::Text(t) => {
                out.insert(n.id, t);
            }
            CoKind::Group(g) => collect(&g.children, out),
            _ => {}
        }
    }
}

/// The payload's character and paragraph styles as the document's.
fn styles(r: &mut Reader) {
    let chars = r.payload.char_styles.clone();
    let chars: Vec<TextStyleDef> = chars.iter().map(|s| TextStyleDef::new(s.name.clone(), char_style_attrs(&char_style(r, &s.attrs)))).collect();
    let paras = r.payload.para_styles.clone();
    let paras: Vec<TextStyleDef> = paras
        .iter()
        .map(|s| TextStyleDef {
            char_attrs: s.char.as_ref().map(|c| char_style_attrs(&char_style(r, c))).unwrap_or_default(),
            ..TextStyleDef::new(s.name.clone(), para_style_attrs(&para_style(&s.attrs, "")))
        })
        .collect();
    r.doc.char_styles = chars.into();
    r.doc.para_styles = paras.into();
}

/// The type of frame `text` with no text yet, in the node's own space.
fn frame_type(r: &mut Reader, text: &co::Text) -> TextObject {
    let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
    match &text.frame {
        co::Frame::Point { origin } => t.xf = Affine::translate(origin.to_vec2()),
        co::Frame::Area { path } => {
            let (frame, inset) = area_frame(r, path, text.insets);
            t.set_new_frame(SubPath::to_geom(&frame));
            t.area = area_options(text, inset);
        }
        co::Frame::OnPath { path, start, end, flip } => {
            // VectorCraft's end bracket: none at the end of an open path, or once round a closed one.
            let end = if path.closed { ((end - start).rem_euclid(1.0) > 1e-9).then_some(*end) } else { (*end < 1.0).then_some(*end) };
            t.kind = TextKind::OnPath { path: SubPath::to_geom(std::slice::from_ref(path)), start: *start, end };
            if *flip {
                t.flip_on_path();
            }
        }
        _ => {}
    }
    t
}

/// Area frame `path` with insets `i` as VectorCraft's frame and its one inset. A rectangle's
/// smallest inset becomes the inset, and each side moves in by what its own inset has beyond it,
/// so the text keeps its place. Any other frame, and a negative smallest inset (layout reads a
/// negative inset as 0), keeps its path and the top inset; the other sides are dropped and
/// reported.
fn area_frame(r: &mut Reader, path: &[SubPath], i: co::Insets) -> (Vec<SubPath>, f64) {
    let sides = [i.top, i.right, i.bottom, i.left];
    if sides.iter().all(|v| (v - i.top).abs() <= 1e-9) {
        return (path.to_vec(), i.top);
    }
    let inset = sides.into_iter().fold(f64::INFINITY, f64::min);
    if inset >= 0.0
        && let Some(moved) = rectangle_moved_in(path, i, inset)
    {
        return (moved, inset);
    }
    r.report.drop_feature(Feature::TextInsets);
    (path.to_vec(), i.top)
}

/// `path` with its sides moved in by `i` less `inset` each, when it is a closed axis-aligned
/// rectangle of straight segments (four distinct corners in order round it, the first maybe
/// repeated at the end) that keeps a size.
fn rectangle_moved_in(path: &[SubPath], i: co::Insets, inset: f64) -> Option<Vec<SubPath>> {
    let [sp] = path else { return None };
    let mut corners = sp.anchors.iter().map(|a| (a.h_in == a.p && a.h_out == a.p).then_some(a.p)).collect::<Option<Vec<Point>>>()?;
    if corners.len() == 5 && corners.first() == corners.last() {
        corners.pop();
    }
    let [a, b, c, d] = corners[..] else { return None };
    let rect = Rect::new(a.x.min(c.x), a.y.min(c.y), a.x.max(c.x), a.y.max(c.y));
    // `a` and `c` are opposite corners, so `b` and `d` must be the other two, one on each side.
    let others = [Point::new(a.x, c.y), Point::new(c.x, a.y)];
    let round = (b == others[0] && d == others[1]) || (b == others[1] && d == others[0]);
    let moved = Rect::new(rect.x0 + i.left - inset, rect.y0 + i.top - inset, rect.x1 - (i.right - inset), rect.y1 - (i.bottom - inset));
    if !(sp.closed && round && rect.width() > 0.0 && rect.height() > 0.0 && moved.x0 < moved.x1 && moved.y0 < moved.y1) {
        return None;
    }
    let to_moved = |p: Point| {
        let x = if p.x == rect.x0 { moved.x0 } else { moved.x1 };
        let y = if p.y == rect.y0 { moved.y0 } else { moved.y1 };
        co::Anchor::corner(Point::new(x, y))
    };
    Some(vec![SubPath::new(sp.anchors.iter().map(|a| to_moved(a.p)).collect(), true)])
}

/// The Area Type Options of frame `text`, with `inset` inside each of its sides. Its first baseline is
/// measured by the font's metrics, as the format measures an Ascent.
fn area_options(text: &co::Text, inset: f64) -> AreaOptions {
    let (first_baseline, first_baseline_min) = match text.first_baseline {
        co::FirstBaseline::CapHeight => (FirstBaseline::CapHeight, 0.0),
        co::FirstBaseline::XHeight => (FirstBaseline::XHeight, 0.0),
        co::FirstBaseline::Leading => (FirstBaseline::Leading, 0.0),
        co::FirstBaseline::Fixed { offset } => (FirstBaseline::Fixed, offset),
        _ => (FirstBaseline::Ascent, 0.0),
    };
    AreaOptions {
        columns: usize::try_from(text.columns.get()).unwrap_or(1).min(AreaOptions::MAX_ROWS_COLUMNS),
        gutter: text.gutter,
        inset,
        first_baseline,
        first_baseline_min,
        vertical_align: match text.vertical_align {
            co::VerticalAlign::Centre => VerticalAlign::Center,
            co::VerticalAlign::Bottom => VerticalAlign::Bottom,
            co::VerticalAlign::Justify => VerticalAlign::Justify,
            _ => VerticalAlign::Top,
        },
        ..AreaOptions::default()
    }
}

/// The runs and paragraph styles of `story`.
fn story_runs(r: &mut Reader, story: &co::Story) -> (Vec<TextRun>, Vec<ParaStyle>) {
    let mut runs = Vec::new();
    let mut at = 0;
    for run in &story.runs {
        let Some(text) = story.text.get(at..at + run.len) else { break };
        at += run.len;
        let mut style = char_style(r, &run.attrs);
        style.style_name = run.style.and_then(|id| r.payload.char_styles.get(id.0 as usize)).map(|s| s.name.clone());
        runs.push(TextRun::new(text, style));
    }
    // Empty runs carry no text; empty type keeps the first, the style typing into it takes.
    if runs.iter().any(|r| !r.text.is_empty()) {
        runs.retain(|r| !r.text.is_empty());
    } else {
        runs.truncate(1);
    }
    if runs.is_empty() {
        runs.push(TextRun::new("", CharStyle::default()));
    }
    let paras = story
        .paragraphs
        .iter()
        .zip(story.text.split('\n'))
        .map(|(p, s)| ParaStyle {
            style_name: p.style.and_then(|id| r.payload.para_styles.get(id.0 as usize)).map(|s| s.name.clone()),
            ..para_style(&p.attrs, s)
        })
        .collect();
    (runs, paras)
}

/// VectorCraft's character attributes for `a`. A font that isn't installed keeps its family and
/// style, which VectorCraft draws in its fallback font until it is.
fn char_style(r: &mut Reader, a: &co::CharAttrs) -> CharStyle {
    let mut s = CharStyle::default();
    (s.font_family, s.font_style) = font_names(r, a.font);
    s.size = a.size;
    s.leading = match a.leading {
        co::Leading::Points(pt) => Some(pt),
        _ => None,
    };
    s.tracking = a.tracking;
    match a.kerning {
        co::Kerning::Optical => s.optical_kerning = true,
        co::Kerning::None => s.kerning = Some(0.0),
        _ => {}
    }
    s.baseline_shift = a.baseline_shift;
    s.h_scale = a.horizontal_scale * 100.0;
    s.v_scale = a.vertical_scale * 100.0;
    let (mut fill_opacity, mut stroke_opacity) = (1.0, 1.0);
    s.fill = r.paint(&a.fill, &mut fill_opacity, true);
    s.stroke = r.paint(&a.stroke, &mut stroke_opacity, true);
    s.fill_opacity = fill_opacity;
    s.stroke_opacity = stroke_opacity;
    s.stroke_width = a.stroke_width;
    s.keep_stroke_in_range();
    s.underline = a.underline;
    s.strikethrough = a.strikethrough;
    match a.caps {
        co::Caps::All => s.all_caps = true,
        co::Caps::Small => s.small_caps = Some(DocSetup::default().small_caps_size),
        _ => {}
    }
    s.position = match a.position {
        co::Position::Superscript => CharPosition::Superscript(ScriptMetrics::DEFAULT),
        co::Position::Subscript => CharPosition::Subscript(ScriptMetrics::DEFAULT),
        _ => CharPosition::Normal,
    };
    for (tag, value) in &a.features {
        let name = tag.as_str();
        if *value == 1 {
            if s.glyph_form == GlyphForm::Default
                && let Some(form) = GlyphForm::ALL.into_iter().find(|f| f.feature().is_some_and(|f| f.as_slice() == name.as_bytes()))
            {
                s.glyph_form = form;
                continue;
            }
            if name == "palt" {
                s.proportional_metrics = true;
                continue;
            }
        }
        s.features.push(match value {
            0 => format!("-{name}"),
            1 => name.to_string(),
            n => format!("{name}={n}"),
        });
    }
    s.font_axes = a.variations.iter().map(|(tag, v)| (tag.as_str().to_string(), f64::from(*v))).collect();
    s.language = Some(a.language.clone()).filter(|l| !l.is_empty());
    s.keep_dimensions_in_range();
    s
}

/// The family and style of font `id`: the installed face of its PostScript name, else its family
/// and style, reported as missing when no installed face has them.
fn font_names(r: &mut Reader, id: co::FontId) -> (String, String) {
    let Some(f) = r.payload.fonts.get(id.0 as usize) else {
        r.report.drop_feature(Feature::Font);
        let d = CharStyle::default();
        return (d.font_family, d.font_style);
    };
    let db = FontDb::global();
    if let Some(found) = f.postscript_name.as_deref().and_then(|name| db.by_postscript_name(name)) {
        return found;
    }
    let names = (f.family.clone(), f.style.clone());
    if !matches!(db.resolve(&names.0, &names.1), Some((_, FontMatch::Exact))) {
        r.report.drop_feature(Feature::Font);
    }
    names
}

/// VectorCraft's paragraph attributes for `a`, of paragraph `text`.
fn para_style(a: &co::ParaAttrs, text: &str) -> ParaStyle {
    let rtl = a.direction == co::Direction::Rtl;
    let (left, right) = if rtl { (a.end_indent, a.start_indent) } else { (a.start_indent, a.end_indent) };
    let justify = match (a.align, rtl) {
        (co::TextAlign::Centre, _) => Justify::Center,
        (co::TextAlign::End, false) => Justify::Right,
        (co::TextAlign::End, true) => Justify::Left,
        (co::TextAlign::JustifyStart, false) | (co::TextAlign::JustifyEnd, true) => Justify::JustifyLeft,
        (co::TextAlign::JustifyStart, true) | (co::TextAlign::JustifyEnd, false) => Justify::JustifyRight,
        (co::TextAlign::JustifyCentre, _) => Justify::JustifyCenter,
        (co::TextAlign::JustifyAll, _) => Justify::JustifyAll,
        _ => Justify::Auto,
    };
    let tab = |t: &co::TabStop| TabStop {
        position: t.position + left,
        align: match t.align {
            co::TabAlign::Centre => TabAlign::Center,
            co::TabAlign::End => TabAlign::Right,
            co::TabAlign::Decimal => TabAlign::Decimal,
            _ => TabAlign::Left,
        },
        leader: t.leader.clone().unwrap_or_default(),
        align_on: t.decimal.unwrap_or('.'),
    };
    let direction = if rtl { ParaDirection::RightToLeft } else { ParaDirection::LeftToRight };
    ParaStyle {
        justify,
        left_indent: left,
        right_indent: right,
        first_line_indent: a.first_indent,
        space_before: a.space_before,
        space_after: a.space_after,
        hyphenate: a.hyphenation,
        tabs: a.tabs.iter().map(tab).collect(),
        // A paragraph whose first strong character sets its direction keeps it unset, as typed.
        direction: (rtl != auto_rtl(text)).then_some(direction),
        ..ParaStyle::default()
    }
}
