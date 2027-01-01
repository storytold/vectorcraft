use super::writer::Writer;
use super::{
    Affine, Arc, AreaOptions, BezPath, CharAlign, CharPosition, CharStyle, Color, CompositeFont, Document, GlyphForm, Gradient, GradientKind,
    JAPANESE, LeadingModel, Paint, ParaDirection, ParaStyle, PathAlign, PathData, PathEffect, StrokeLayer, TextKind, TextObject, TextRun, Write,
    japanese_code, latin, ps, stroke, with_selectors,
};
use crate::import::{HYPHENATION_LANGUAGES, MAX_LEGACY_SIZE, MAX_LEGACY_STORY_TABS, MAX_LEGACY_TAB_POSITION, MAX_LEGACY_TABS};
use vectorcraft_doc::text::DEFAULT_TAB_INTERVAL;
use vectorcraft_doc::{Burasagari, HyphenationOptions, JustificationOptions, Justify, LineCap, SingleWordJustify, StrokeAlign, TabAlign, TabStop};

/// A gradient definition: `%AI5_BeginGradient: (name)`, `(name) type stops Bd`, `[`, the stops
/// (`colorSpec colorStyle midPoint rampPoint %_Bs`, each with its midpoint to the next stop), `BD`,
/// `%AI5_EndGradient`. A linear gradient's stops are listed from the last to the first (§1.4.3). A
/// radial gradient's stops are listed from the first to the last, as in §3.5.2's radial
/// definition (10, then 100).
pub(super) fn gradient_def(s: &mut String, w: &Writer, name: &str, g: &Gradient) {
    let name = latin_string(name);
    let radial = g.kind == GradientKind::Radial;
    let kind = if radial { 1 } else { 0 };
    let _ = writeln!(s, "%AI5_BeginGradient: {name}\n{name} {kind} {} Bd\n[", g.stops.len());
    let mut stops: Vec<_> = g.stops.iter().collect();
    if !radial {
        stops.reverse();
    }
    for stop in stops {
        let paint = Paint::Solid { color: stop.color, swatch: stop.swatch.clone(), tint: stop.tint };
        match w.ink(&paint) {
            Ink::Gray(v) => {
                ps::push_num(s, f64::from(v));
                s.push_str(" 0 ");
            }
            Ink::Cmyk(c) => {
                ps::push_nums(s, &c.map(f64::from));
                s.push_str("1 ");
            }
            Ink::Rgb(c, rgb) => {
                ps::push_nums(s, &c.map(f64::from));
                ps::push_nums(s, &rgb.map(f64::from));
                s.push_str("2 ");
            }
            Ink::Spot { full, name, tint } => {
                ps::push_nums(s, &full.cmyk.map(f64::from));
                if let Some(rgb) = full.rgb {
                    ps::push_nums(s, &rgb.map(f64::from));
                }
                let _ = write!(s, "{} ", latin_string(w.spot_name(&name)));
                ps::push_num(s, f64::from(1.0 - tint));
                // An RGB custom color (style 4) has its type, 1, after the tint (§3.5.2, Table 8).
                s.push_str(if full.rgb.is_some() { " 1 4 " } else { " 3 " });
            }
        }
        // The ramp point to five decimals of its percent: a gradient's stops repeated many times
        // keep their places in each run.
        ps::push_num(s, f64::from(stop.midpoint) * 100.0);
        s.push(' ');
        ps::push_num_places(s, f64::from(stop.offset) * 100.0, 5);
        s.push_str(" %_Bs\n");
    }
    s.push_str("BD\n%AI5_EndGradient\n");
}

/// A colour as the format writes it.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Ink {
    /// Lightness (1 is white).
    Gray(f32),
    Cmyk([f32; 4]),
    /// RGB, with its CMYK equivalent.
    Rgb([f32; 4], [f32; 3]),
    /// A spot colour's full color, name and tint (1: full).
    Spot {
        full: SpotColor,
        name: String,
        tint: f32,
    },
}

/// The full color of a spot color, as the format writes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SpotColor {
    /// Its CMYK equivalent.
    pub cmyk: [f32; 4],
    /// Its RGB values when it is written as an RGB custom color, else `None` (a CMYK one).
    pub rgb: Option<[f32; 3]>,
}

pub(super) use crate::ai_ops::{average, unit};

/// Can `a` be drawn through (a finite, non-flat map)?
pub(super) fn invertible(a: Affine) -> bool {
    let det = a.determinant();
    det.is_finite() && det.abs() > 1e-12
}

/// Name `name` as a PostScript string of its characters' Windows-1252 codes (a character outside
/// Windows-1252 is left out: [`Writer::latin_name`] replaces them first).
pub(super) fn latin_string(name: &str) -> String {
    let bytes: Vec<u8> = name.chars().filter_map(latin::encode).collect();
    ps::bytes(&bytes)
}

/// Can type `t` of document `doc` be written as text: text strings can hold it ([`holds_as_text`]),
/// no character is rotated ([`rotated`]) and no run is set in one of the document's composite
/// fonts, which a reader can't find by its name?
pub(super) fn writable(doc: &Document, t: &TextObject) -> bool {
    holds_as_text(t) && !rotated(t) && !t.runs.iter().any(|r| CompositeFont::named(&doc.composite_fonts, &r.style.font_family).is_some())
}

/// Has type `t` visible characters with Character Rotation? A legacy `.ai` text object's character
/// attributes have none that turns a character (§15), so such type is written as its outlines.
pub(super) fn rotated(t: &TextObject) -> bool {
    t.runs.iter().any(|r| {
        let turn = r.style.rotation;
        turn.is_finite() && turn.rem_euclid(360.0) != 0.0 && r.text.chars().any(|c| !c.is_whitespace())
    })
}

/// Run `r`'s characters as they are drawn and written: uppercase with All Caps.
pub(super) fn shown_text(r: &TextRun) -> String {
    if r.style.all_caps { r.text.to_uppercase() } else { r.text.clone() }
}

/// Is run text `text` ([`shown_text`]) set in its font's Japanese form ([`japanese_code`]), as any
/// character outside Windows-1252 makes it? A forced line break (U+2028) is written as a control
/// byte in either form.
pub(super) fn in_japanese(text: &str) -> bool {
    text.chars().any(|c| c != '\u{2028}' && latin::encode(c).is_none())
}

/// Can the strings of a run in style `st` hold its characters `text`? Each is in Windows-1252, or
/// each of the others is in the Japanese encoding and the run's font is a Japanese one. An installed
/// font is Japanese when it has あ or ア, and it must have a glyph for each of the others too: the file
/// names one font for the run, not the one the canvas draws a missing glyph in. A font that isn't
/// installed is taken as Japanese when any run in the same family has kana, ideographs or full-width
/// characters. Windows-1252 characters stay text even when the font lacks their glyphs.
fn encodable(text: &str, st: &CharStyle, japanese_family: bool) -> bool {
    if !in_japanese(text) {
        return true;
    }
    if !with_selectors(text)
        .all(|(c, selector)| c == '\u{2028}' || (selector.is_none() && latin::encode(c).is_some()) || japanese_code(c, selector).is_some())
    {
        return false;
    }
    let mut others = with_selectors(text).map(|(c, _)| c).filter(|&c| c != '\u{2028}' && latin::encode(c).is_none());
    match named_face(st) {
        Some(face) => (face.covers('あ') || face.covers('ア')) && others.all(|c| c.is_whitespace() || face.covers(c)),
        None => japanese_family,
    }
}

/// Can text strings hold type `t`: horizontal, without ruby or warichu (which a text object can't
/// hold), its runs plain characters (no inline graphics) that the strings can hold
/// ([`encodable`]), filled and stroked with colours?
pub(super) fn holds_as_text(t: &TextObject) -> bool {
    let solid = |p: &Paint| matches!(p, Paint::Solid { .. } | Paint::None);
    let japanese_families: std::collections::HashSet<_> = t
        .runs
        .iter()
        .filter(|r| r.text.chars().any(|c| matches!(c, '\u{3000}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}')))
        .map(|r| r.style.font_family.as_str())
        .collect();
    !t.vertical
        && t.ruby.is_empty()
        && !t.stacks_warichu()
        && t.runs.iter().any(|r| !r.text.is_empty())
        && t.runs.iter().all(|r| {
            r.inline.is_none()
                && solid(&r.style.fill)
                && solid(&r.style.stroke)
                // Long dash lists can reject the entire AI file. Keep their glyph paint by
                // taking the existing type-outline path instead of writing a solid stroke.
                && (!r.style.has_stroke() || crate::ai_ops::dash_fits(&r.style.stroke_layer()))
                && encodable(&shown_text(r), &r.style, japanese_families.contains(r.style.font_family.as_str()))
        })
}

/// Has type `t` attributes a legacy `.ai` text object can't hold (lost when it's written as text)? The
/// measure of an Ascent isn't one: the comment [`crate::ai_editing::BASELINES_BY_LETTERS`] keeps it.
pub(super) fn lost_attributes(t: &TextObject) -> bool {
    let kept = AreaOptions { first_baseline_measure: t.area.first_baseline_measure, ..AreaOptions::default() };
    let run_lost = |s: &CharStyle| {
        s.underline
            || s.strikethrough
            || (!s.fill.is_none() && s.fill_opacity < 1.0)
            || (s.has_stroke() && s.stroke_opacity < 1.0)
            || s.optical_kerning
            || s.small_caps.is_some()
            || s.position != CharPosition::Normal
            // Its text operators (§15.4) have no Insert Aki.
            || s.aki_left != 0.0
            || s.aki_right != 0.0
            || s.tsume != 0.0
            || s.char_align != CharAlign::default()
            || !s.features.is_empty()
            || s.glyph_form != GlyphForm::default()
            || s.glyph_alternate.is_some()
            || !s.font_axes.is_empty()
            || language_id(s.language.as_deref()).is_none()
    };
    t.runs.iter().any(|r| run_lost(&r.style))
        || lost_paragraph_attributes(t)
        || (t.runs.iter().any(|r| in_japanese(&shown_text(r))) && lost_japanese_attributes(t))
        || t.optical_margin
        || t.system_layout
        || !t.fractional_widths
        || (matches!(t.kind, TextKind::Area { .. }) && t.area != kept)
        || (matches!(t.kind, TextKind::OnPath { .. })
            && (t.path_effect != PathEffect::default()
                || t.path_align != PathAlign::default()
                || t.path_spacing != 0.0
                || end_bracket(t)
                || t.kind.starts_before_path()))
        || several_paths(&t.kind)
}

/// Has a paragraph of type `t` attributes a text object can't hold: space after it, a list, a leading
/// model, a setting [`para_settings`] leaves out, or, where it has a tab character, a distance between
/// its default tab stops other than a half inch?
fn lost_paragraph_attributes(t: &TextObject) -> bool {
    // Each stored style once: every paragraph has `para` where there are none of their own.
    let styles = if t.paras.is_empty() { std::slice::from_ref(&t.para) } else { t.paras.as_slice() };
    styles.iter().any(|p| p.space_after != 0.0 || p.list.is_some() || p.leading_model != LeadingModel::default() || para_settings(p).1)
        || lost_tab_interval(t)
}

/// Does the reader open a paragraph of type `t` with the default tab stops in place of its own? It
/// does when the paragraphs differ in what the file holds and have more than
/// [`MAX_LEGACY_STORY_TABS`] stops together. Paragraphs that are all the same there share theirs.
pub(super) fn tabs_past_story_limit(t: &TextObject) -> bool {
    // The last stored attributes are those of every paragraph after them too.
    let paras = || (0..t.paragraph_count()).map(|i| t.para_at(i));
    if paras().fold(0_usize, |stops, p| stops.saturating_add(p.tabs.len())) <= MAX_LEGACY_STORY_TABS {
        return false;
    }
    let as_read = |p: &ParaStyle| {
        let distances = [p.first_line_indent, p.left_indent, p.right_indent, finite(p.space_before, 0.0)];
        let distances = distances.map(|v| ps::written(v).clamp(-MAX_LEGACY_SIZE, MAX_LEGACY_SIZE));
        (alignment(p), bind_repeat(p), distances, para_settings(p).0)
    };
    let (mut stops, mut differ) = (0_usize, false);
    let mut last: Option<(&ParaStyle, _)> = None;
    for p in paras() {
        if last.as_ref().is_none_or(|(before, _)| !std::ptr::eq(*before, p)) {
            let read = as_read(p);
            differ |= last.as_ref().is_some_and(|(_, before)| *before != read);
            last = Some((p, read));
        }
        stops = stops.saturating_add(last.as_ref().map_or(0, |(_, (.., settings))| settings.tabs.len()));
        if differ && stops > MAX_LEGACY_STORY_TABS {
            return true;
        }
    }
    false
}

/// Has a paragraph of type `t` with a tab character a distance between its default tab stops other
/// than a half inch? In a paragraph without one the distance changes nothing.
fn lost_tab_interval(t: &TextObject) -> bool {
    let mut para = 0;
    for run in &t.runs {
        for (i, piece) in run.text.split('\n').enumerate() {
            para += usize::from(i > 0);
            if piece.contains('\t') && t.para_at(para).tab_interval() != DEFAULT_TAB_INTERVAL {
                return true;
            }
        }
    }
    false
}

/// The settings of a paragraph whose operators last into later paragraphs and text objects, with the
/// numbers as they are written.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ParaSettings {
    /// The minimum, desired and maximum letter spacing (`TC`, §15.4.7.1), in percent of a space's width.
    pub letter_spacing: [f64; 3],
    /// The minimum, desired and maximum word spacing (`TW`, §15.4.7.1), in percent of a space's width.
    pub word_spacing: [f64; 3],
    /// Roman Hanging Punctuation (`Tq`, §15.3.2).
    pub roman_hanging: bool,
    /// The operands of `Th` (§22.6): whether words are hyphenated, whether the hyphens in a row are
    /// limited, the fewest letters before and after a hyphen, and the most hyphens in a row.
    pub hyphenation: [u32; 5],
    /// The tab stops (§22.6): the type (1 left, 2 center, 3 right, 4 decimal) and position of each.
    pub tabs: Vec<(u8, f64)>,
}

impl Default for ParaSettings {
    fn default() -> Self {
        para_settings(&ParaStyle::default()).0
    }
}

/// The settings of paragraph `p` that the file holds, and whether it leaves any of them out. A value
/// outside the range the reader reads (three spacings out of order included) is written as its
/// default. Glyph Scaling, Single Word Justification, leader characters, a decimal tab's own character
/// and the other hyphenation options have no operands. Tab stops out of order are written sorted, as
/// the reader keeps them, and draw differently: the layout takes the first stop in the list past the
/// text before a tab. Hyphenation options are left out only of a
/// paragraph that is hyphenated, and Single Word Justification only of a justified one: elsewhere
/// they change nothing.
pub(super) fn para_settings(p: &ParaStyle) -> (ParaSettings, bool) {
    let (j, h) = (&p.justification, &p.hyphenation);
    let (default_j, default_h) = (JustificationOptions::default(), HyphenationOptions::default());
    let spacing = |v: [f64; 3], (lo, hi): (f64, f64)| [lo, v[0], v[1], v[2], hi].is_sorted().then(|| v.map(ps::written));
    let letters = |v: u32| (1..=15).contains(&v).then_some(v);
    let letter_spacing = spacing(j.letter_spacing, JustificationOptions::LETTER_SPACING);
    let word_spacing = spacing(j.word_spacing, JustificationOptions::WORD_SPACING);
    let (first, last) = (letters(h.after_first), letters(h.before_last));
    let limit = (h.hyphen_limit <= 25).then_some(h.hyphen_limit);
    let tabs = tab_stops(&p.tabs);
    let justified = matches!(p.justify, Justify::JustifyLeft | Justify::JustifyCenter | Justify::JustifyRight | Justify::JustifyAll);
    let options_lost = h.words_longer_than != default_h.words_longer_than || h.zone != default_h.zone || h.capitalized != default_h.capitalized;
    let lost = letter_spacing.is_none()
        || word_spacing.is_none()
        || j.glyph_scaling != default_j.glyph_scaling
        || (justified && j.single_word != SingleWordJustify::default())
        || (p.hyphenate && (first.is_none() || last.is_none() || limit.is_none() || options_lost))
        || tabs.len() < p.tabs.len()
        || !p.tabs.is_sorted_by(|a, b| a.position <= b.position)
        || p.tabs.iter().any(|t| !t.leader.is_empty() || (t.align == TabAlign::Decimal && t.align_on != '.'));
    let limit = limit.unwrap_or(default_h.hyphen_limit);
    let settings = ParaSettings {
        letter_spacing: letter_spacing.unwrap_or(default_j.letter_spacing),
        word_spacing: word_spacing.unwrap_or(default_j.word_spacing),
        roman_hanging: p.roman_hanging,
        hyphenation: [
            u32::from(p.hyphenate),
            u32::from(limit > 0),
            first.unwrap_or(default_h.after_first),
            last.unwrap_or(default_h.before_last),
            limit,
        ],
        tabs,
    };
    (settings, lost)
}

/// Tab stops `tabs` as the reader reads their definition: those at a position it reads, sorted, one at
/// a place, at most [`MAX_LEGACY_TABS`].
fn tab_stops(tabs: &[TabStop]) -> Vec<(u8, f64)> {
    let kind = |align| match align {
        TabAlign::Left => 1,
        TabAlign::Center => 2,
        TabAlign::Right => 3,
        TabAlign::Decimal => 4,
    };
    let read = tabs.iter().filter(|t| (0.0..=MAX_LEGACY_TAB_POSITION).contains(&t.position));
    let mut stops: Vec<(u8, f64)> = read.map(|t| (kind(t.align), ps::written(t.position))).collect();
    stops.sort_by(|a, b| a.1.total_cmp(&b.1));
    stops.dedup_by(|a, b| a.1 == b.1);
    stops.truncate(MAX_LEGACY_TABS);
    stops
}

/// The operand of `XL` (§13, §22.6) for the language `tag` of characters, the inverse of the reader's
/// mapping: 0 for the default language and U.S. English. `None` for a language without a number.
pub(super) fn language_id(tag: Option<&str>) -> Option<usize> {
    match tag {
        None => Some(0),
        Some(tag) if tag.eq_ignore_ascii_case("en-US") => Some(0),
        Some(tag) => HYPHENATION_LANGUAGES.iter().position(|l| l.eq_ignore_ascii_case(tag)).map(|i| i + 1),
    }
}

/// Has type `t` settings that change only Japanese type and that the file is written without:
/// Proportional Metrics, a paragraph's mojikumi, kinsoku and Regular burasagari, which
/// [`bind_repeat`] has no value for, and a repeated character of the frame before
/// ([`repeats_frame_before`])?
fn lost_japanese_attributes(t: &TextObject) -> bool {
    let default = ParaStyle::default();
    let settings = |p: &ParaStyle| {
        (
            (p.mojikumi, p.mojikumi_before_roman, p.mojikumi_after_roman, p.burasagari == Burasagari::Standard),
            (p.kinsoku, p.kinsoku_set.clone(), p.kinsoku_type, p.bunri_kinshi),
        )
    };
    t.runs.iter().any(|r| r.style.proportional_metrics)
        || t.paragraph_styles().iter().any(|p| settings(p) != settings(&default))
        || repeats_frame_before(t)
}

/// Does threaded type `t` start with a repeat mark that Kurikaeshi Moji Shori may draw as a
/// character of the frame before ([`TextObject::first_para_lead`])? Each frame is written as a text
/// object of its own, where no character comes before that mark.
fn repeats_frame_before(t: &TextObject) -> bool {
    t.first_para_continues
        && t.first_para_lead.is_some()
        && t.para_at(0).kurikaeshi_moji_shori
        && t.runs.iter().find_map(|r| r.text.chars().next()).is_some_and(|c| matches!(c, '々' | 'ゝ' | 'ゞ' | 'ヽ' | 'ヾ'))
}

/// The operand of paragraph `p`'s `Ta`: 0 left, 1 center, 2 right, 3 justified with the last line on the
/// left, in the center or on the right, 4 justified with all lines.
pub(super) fn alignment(p: &ParaStyle) -> u8 {
    match p.justify {
        Justify::Auto if p.direction == Some(ParaDirection::RightToLeft) => 2,
        Justify::Auto | Justify::Left => 0,
        Justify::Center => 1,
        Justify::Right => 2,
        Justify::JustifyLeft | Justify::JustifyCenter | Justify::JustifyRight => 3,
        Justify::JustifyAll => 4,
    }
}

/// The operand of paragraph `p`'s `Tg` (§15.3.4), the inverse of the reader's mapping: 1 for binding
/// punctuation (Force burasagari), plus 2 for the repeat character (Kurikaeshi Moji Shori). Regular
/// burasagari has no value and is written without binding punctuation
/// ([`lost_japanese_attributes`] reports it).
pub(super) fn bind_repeat(p: &ParaStyle) -> u8 {
    u8::from(p.burasagari == Burasagari::Forced) + 2 * u8::from(p.kurikaeshi_moji_shori)
}

/// Does type on a path `t` end before its path does (an open path's end, or once around a
/// closed path)? A legacy `.ai` text path holds where the type starts and no end (§15).
fn end_bracket(t: &TextObject) -> bool {
    let (TextKind::OnPath { path, .. }, Some((start, end))) = (&t.kind, t.kind.path_span()) else { return false };
    let reach = if path.is_closed() { end - start } else { end };
    reach < 1.0 - 1e-9
}

/// Has the frame of area type, or the path of type on a path, `kind` more than one subpath with
/// anchors? A legacy `.ai` text object is written with the first one only.
fn several_paths(kind: &TextKind) -> bool {
    let (TextKind::Area { frame: path } | TextKind::OnPath { path, .. }) = kind else { return false };
    path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count() > 1
}

/// The PostScript name that style `st` keeps from the file it was opened from
/// ([`CharStyle::font_postscript`]), when this file can name the font by it: it is a PostScript name,
/// without a predefined CMap's name after it, which would set how the strings are read, it stays one
/// in its Japanese form (`_name-83pv-RKSJ-H`), and the style has no Variable Font settings (type with
/// them is written in the face it is drawn in).
fn kept_name(st: &CharStyle) -> Option<&str> {
    let name = st.font_postscript.as_deref().filter(|_| st.font_axes.is_empty())?;
    let written = crate::import::postscript_word(&format!("_{name}-{JAPANESE}"));
    (written && !name.is_empty() && crate::import::composite_font(name).is_none()).then_some(name)
}

/// The document or installed face that type in style `st` is written in; `None` for a font that
/// isn't installed, which the file names itself: one whose PostScript name the style keeps
/// ([`kept_name`]), also when another font of its family and style is installed, or a family that
/// is missing. A family name that no PostScript name can be made from
/// (other than ASCII) gives the face the canvas draws the type in instead.
fn named_face(st: &CharStyle) -> Option<Arc<vectorcraft_text::FontFace>> {
    let db = vectorcraft_text::FontDb::global();
    let family = &st.font_family;
    if st.file_font_id.is_some_and(|id| db.is_file_font(id)) {
        return db.style_face(st);
    }
    if let Some(name) = kept_name(st) {
        return crate::import::postscript_face(name, None, None);
    }
    if family.is_ascii() && family.contains(|c: char| c.is_ascii_alphanumeric()) && !db.has_family(family) {
        return None;
    }
    db.face_version(family, &st.font_style, st.font_version.as_deref())
}

/// The font type in style `st` is written in: its PostScript name, whether it's TrueType, and its
/// ascent and descent (ems). A font that isn't installed has the name its style keeps
/// ([`kept_name`]), else one made of its family and style, or the name of the face it is drawn in
/// if its family name is non-ASCII.
pub(super) fn font_of(st: &CharStyle) -> (String, bool, f64, f64) {
    match named_face(st) {
        Some(face) => {
            let (ascent, descent) = face.vertical_metrics();
            let em = face.units_per_em().max(1.0);
            let name = face.postscript_name();
            (name, face.is_truetype(), ascent / em, descent / em)
        }
        None => {
            let name = kept_name(st).map_or_else(|| crate::import::postscript_form(&st.font_family, &st.font_style), str::to_string);
            (if name.is_empty() { "Helvetica".into() } else { name }, false, 0.75, 0.25)
        }
    }
}

/// The `Tf` operator of style `st`, for a graph's customizations: its font ([`font_of`]) at its size, with
/// the font's ascent and descent there.
pub(crate) fn font_line(st: &CharStyle) -> String {
    let (name, _, ascent, descent) = font_of(st);
    let mut line = format!("/_{name} ");
    ps::push_nums(&mut line, &[st.size, ascent * st.size, descent * st.size]);
    line.push_str("Tf\n");
    line
}

/// `v`, or `default` when it isn't finite.
pub(super) fn finite(v: f64, default: f64) -> f64 {
    if v.is_finite() { v } else { default }
}

/// Where a fraction of `path`'s length is, as the start of type on a path gives it (§15.5.2): the
/// index of the segment it's on, plus how far along that segment (its curve parameter).
pub(super) fn segment_point(path: &BezPath, fraction: f64) -> f64 {
    use kurbo::ParamCurveArclen;
    const ACCURACY: f64 = 1e-3;
    let segments: Vec<kurbo::PathSeg> = path.segments().collect();
    let lengths: Vec<f64> = segments.iter().map(|s| s.arclen(ACCURACY)).collect();
    let total: f64 = lengths.iter().sum();
    if !(total.is_finite() && total > 0.0) {
        return 0.0;
    }
    let mut left = fraction.clamp(0.0, 1.0) * total;
    for (i, (seg, len)) in segments.iter().zip(&lengths).enumerate() {
        if left <= *len || i + 1 == segments.len() {
            let t = if *len > 0.0 { seg.inv_arclen(left.min(*len), ACCURACY) } else { 0.0 };
            return i as f64 + t.clamp(0.0, 0.9999);
        }
        left -= len;
    }
    0.0
}

/// Can `p` paint a path object's fill directly (a colour or a linear or radial gradient)?
pub(super) fn direct_fill(p: &Paint) -> bool {
    match p {
        Paint::Solid { .. } => true,
        Paint::Gradient(g) => {
            !matches!(g.gradient.kind, GradientKind::Freeform | GradientKind::Conic | GradientKind::Diamond | GradientKind::Contour)
                && !g.gradient.stops.is_empty()
        }
        _ => false,
    }
}

/// Can stroke `s` be written as the stroke of a path object (a plain line of a colour)?
pub(super) fn direct_stroke(s: &StrokeLayer) -> bool {
    matches!(s.paint, Paint::Solid { .. }) && crate::ai_ops::plain_stroke(s)
}

/// The color a paint that isn't solid is written as where only a color can be: a gradient with
/// stops as their average color, any other paint as a middle gray.
pub(super) fn near_color(p: &Paint) -> Color {
    match p {
        Paint::Gradient(g) if !g.gradient.stops.is_empty() => average(&g.gradient),
        _ => Color::gray(0.5),
    }
}

/// Character stroke `s` as a plain line ([`direct_stroke`]): centered on the path, in a solid
/// color, with its dashes as they are measured along the path. A dash pattern the format can't
/// hold is left out, and the dots of a cap that paints them are dashes as long as the outline
/// tolerance.
pub(super) fn plain_line(s: &StrokeLayer) -> StrokeLayer {
    let mut s = s.clone();
    s.align = StrokeAlign::Center;
    if !matches!(s.paint, Paint::Solid { .. }) {
        s.paint = Paint::solid(near_color(&s.paint));
    }
    if let Some(d) = s.dash.as_mut().filter(|d| d.is_dashed()) {
        d.align_corners = false;
        if s.cap != LineCap::Butt {
            d.pattern.iter_mut().filter(|v| **v == 0.0).for_each(|v| *v = stroke::OUTLINE_TOL);
        }
    }
    if !crate::ai_ops::dash_fits(&s) {
        s.dash = None;
    }
    s
}

/// Do the dashes of stroke `s` all miss `path`, so that it draws nothing there? A line too thin to
/// keep an outline is drawn.
pub(super) fn draws_nothing(path: &PathData, s: &StrokeLayer) -> bool {
    let line = path.to_bezpath();
    let width = stroke::aligned_width(s, stroke::is_closed(&line));
    stroke::line_outline(&line, s, width, stroke::OUTLINE_TOL).elements().is_empty()
}
