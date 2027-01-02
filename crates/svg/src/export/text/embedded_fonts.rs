//! The characters type uses from each font, and the fonts that a file with embedded fonts holds with their
//! layout features for them.

use super::{
    Arc, BTreeMap, BTreeSet, FontDb, FontFace, HashMap, TextObject, drawn_hyphen, own_paint, shown_repeat, shown_text, standard_paragraphs,
    without_soft_hyphens, xml_text_char,
};
use crate::css::{FaceNames, same_family};
use vectorcraft_doc::Document;
use vectorcraft_text::embed::{Embedding, variation_sequences};
use vectorcraft_text::{PositionedGlyph, TextLayout};

/// The characters type uses from one font.
#[derive(Default)]
pub(super) struct FontChars {
    /// The characters written in the font.
    pub(super) written: BTreeSet<char>,
    /// The characters the font composes those from ([`FontFace::composed_in_cluster`]).
    pub(super) composed: BTreeSet<char>,
    /// The characters drawn in the form that a variation selector after them picks, and the selector
    /// ([`vectorcraft_text::embed::variation_sequences`]).
    pub(super) sequences: BTreeSet<(char, char)>,
    /// The sequences of characters that a Standard composer draws in their usual form.
    pub(super) plain_sequences: BTreeSet<(char, char)>,
    /// The characters of `written` and `composed` in the type that may use the font's layout features: all
    /// but `unshaped`.
    shaped: BTreeSet<char>,
    /// Those of complex scripts ([`own_paint::is_complex`]) in paragraphs that a Standard composer
    /// sets, without the font's layout features.
    pub(super) unshaped: BTreeSet<char>,
    /// Whether the font draws a character of left-to-right type with a part beside its letter, such as an
    /// accent, that its layout features place ([`FontFace::needs_layout_for_cluster`]).
    parts_apart: bool,
}

impl FontChars {
    /// Adds `shown`, the characters written for one glyph of `face`, the font. `standard` says that a
    /// Standard composer sets its paragraph, and `rtl` that it is drawn from right to left.
    fn add(&mut self, face: &FontFace, shown: &str, standard: bool, rtl: bool) {
        // Keep the parts of decomposed characters and each letter formed during composition.
        let parts = face.composed_in_cluster(shown);
        let unshaped = |c: char| standard && own_paint::is_complex(c);
        for c in shown.chars().chain(parts.iter().copied()) {
            let set = if unshaped(c) { &mut self.unshaped } else { &mut self.shaped };
            set.insert(c);
        }
        self.parts_apart |= !rtl && !self.parts_apart && !shown.chars().any(unshaped) && face.needs_layout_for_cluster(shown);
        self.written.extend(shown.chars());
        self.composed.extend(parts);
    }

    /// Adds the characters of `more`, which are from the same font.
    pub(super) fn append(&mut self, more: Self) {
        // `BTreeSet::append` builds the whole set again, once for each type object of the document.
        self.written.extend(more.written);
        self.composed.extend(more.composed);
        self.sequences.extend(more.sequences);
        self.plain_sequences.extend(more.plain_sequences);
        self.shaped.extend(more.shaped);
        self.unshaped.extend(more.unshaped);
        self.parts_apart |= more.parts_apart;
    }

    /// Whether `face`, the font, sets some of the characters by its layout features, which a subset
    /// doesn't have.
    pub(super) fn need_layout(&self, face: &FontFace) -> bool {
        self.parts_apart || face.needs_layout_for(&self.shaped.iter().copied().collect::<Vec<_>>())
    }
}

/// The glyph that an embedded copy of `face` has for `shown` when that is one character and a variation
/// selector after it. `None` for other text and when the font lists no glyph for the two.
pub(super) fn sequence_glyph(face: &FontFace, shown: &str) -> Option<u32> {
    let (c, selector) = variation_sequences(shown).next().filter(|_| shown.chars().nth(2).is_none())?;
    face.glyph_for_sequence(c, selector)
}

/// A font that draws some of a type object's characters.
pub(super) struct UsedFont {
    /// The font that draws the characters: not the one that their runs name where that one lacks them.
    pub(super) face: Arc<FontFace>,
    /// The first run that names the same font as the runs with these characters. The file holds a font
    /// that draws the characters another one lacks under the name of the font that the type names.
    pub(super) run: usize,
    /// The characters it draws in those runs, for the copy of it that the file holds.
    pub(super) chars: FontChars,
}

/// For each run of `t`, the first one that names the same font.
fn first_runs(t: &TextObject) -> Vec<usize> {
    let mut first = HashMap::new();
    let runs = t.runs.iter().enumerate().map(|(i, r)| {
        let st = &r.style;
        let axes: Vec<_> = st.font_axes.iter().map(|(tag, v)| (tag, v.to_bits())).collect();
        *first.entry((&st.font_family, &st.font_style, &st.font_version, axes)).or_insert(i)
    });
    runs.collect()
}

/// The fonts that draw type `t`, laid out as `lay`, in the order in which it uses them, each with the
/// characters it draws. Color glyphs are left out: a subset holds no bitmaps or COLR layers, and viewers
/// show emoji in their own fonts.
pub(super) fn used_fonts(t: &TextObject, lay: &TextLayout) -> Vec<UsedFont> {
    let db = FontDb::global();
    let plain = t.plain_text();
    let standard_paragraphs = standard_paragraphs(t, &plain);
    let first = first_runs(t);
    // Where each run ends in the text, in bytes.
    let run_ends: Vec<usize> = t
        .runs
        .iter()
        .scan(0, |end, r| {
            *end += r.text.len();
            Some(*end)
        })
        .collect();
    let mut used: Vec<UsedFont> = vec![];
    let mut places: HashMap<(u32, usize), Option<usize>> = HashMap::new();
    // The characters with a selector in its own cluster: where each is, the first run that names the
    // selector's font, and the two characters.
    let mut apart: Vec<(usize, usize, (char, char))> = vec![];
    for (i, g) in lay.glyphs.iter().enumerate().filter(|(_, g)| g.image.is_none() && g.colour.is_none()) {
        let (Some(st), Some(&run)) = (t.runs.get(g.run).map(|r| &r.style), first.get(g.run)) else { continue };
        let place = *places.entry((g.font_id, run)).or_insert_with(|| {
            used.push(UsedFont { face: db.face_by_id(g.font_id)?, run, chars: FontChars::default() });
            Some(used.len() - 1)
        });
        let Some(UsedFont { face, chars, .. }) = place.and_then(|at| used.get_mut(at)) else { continue };
        // As written: a list marker's characters, a hyphen where a line breaks, capitals for All
        // Caps, the style's Digits, the character a repeat mark is drawn as.
        if let Some(c) = shown_repeat(lay, i, g) {
            chars.written.insert(c);
            continue;
        }
        let src = lay
            .marker_text(i)
            .unwrap_or_else(|| if g.len == 0 { drawn_hyphen(g).unwrap_or("-") } else { plain.get(g.byte..g.byte + g.len).unwrap_or("") });
        let printable: String = without_soft_hyphens(src).map(|(_, c)| c).filter(|c| !c.is_control()).collect();
        let paragraph = standard_paragraphs.get(standard_paragraphs.partition_point(|p| p.end <= g.byte));
        let standard = paragraph.is_some_and(|p| p.contains(&g.byte));
        let shown = vectorcraft_text::cased_text(&printable, st.digits, st.all_caps);
        chars.add(face, &shown, standard, g.rtl);
        for (c, selector) in variation_sequences(&shown) {
            let usual_form = standard && g.gid == face.glyph_for(c);
            let set = if usual_form { &mut chars.plain_sequences } else { &mut chars.sequences };
            set.insert((c, selector));
        }
        // A selector in its own cluster follows the last character written on the same line.
        if standard
            && let Some(selector) = without_soft_hyphens(src).find_map(|(_, c)| xml_text_char(c))
            && let Some(line) = lay.lines.get(g.line)
            && let Some(before) = plain.get(line.start..g.byte)
            && let Some((offset, base)) = without_soft_hyphens(before).rev().find_map(|(offset, c)| xml_text_char(c).map(|c| (offset, c)))
        {
            let pair: String = [base, selector].into_iter().collect();
            if variation_sequences(&pair).next().is_some()
                && let Some(named) = t.runs.get(run_ends.partition_point(|&end| end <= line.start + offset))
                && let Some(base) = shown_text(base.encode_utf8(&mut [0; 4]), &named.style).chars().next_back()
            {
                apart.push((line.start + offset, run, (base, selector)));
            }
        }
    }
    if apart.is_empty() {
        return used;
    }
    // The selector can be drawn in another font than the character, whose font has the form for the two.
    let clusters = text_clusters(lay);
    let mut names = RunNames { t, names: HashMap::new() };
    for (at, run, sequence) in apart {
        let drawn = clusters.range(..=at).next_back().map(|(_, g)| g).filter(|g| at < g.byte + g.len);
        let Some(g) = drawn.filter(|g| g.image.is_none() && g.colour.is_none()) else { continue };
        let Some(&own) = first.get(g.run).filter(|&&own| names.alike(own, run)) else { continue };
        if let Some(font) = places.get(&(g.font_id, own)).copied().flatten().and_then(|place| used.get_mut(place)) {
            font.chars.plain_sequences.insert(sequence);
        }
    }
    used
}

/// How the file names the fonts of the runs of `t`, looked up once for each run that is asked for.
struct RunNames<'a> {
    t: &'a TextObject,
    names: HashMap<usize, Option<FaceNames>>,
}

impl RunNames<'_> {
    /// Whether the file names one font for runs `a` and `b`, as it does for two spellings of a style. It names
    /// two versions of a font apart.
    fn alike(&mut self, a: usize, b: usize) -> bool {
        if a == b {
            return true;
        }
        for run in [a, b] {
            self.names.entry(run).or_insert_with(|| self.t.runs.get(run).map(|r| FaceNames::of(&r.style)));
        }
        let (Some(Some(a)), Some(Some(b))) = (self.names.get(&a), self.names.get(&b)) else { return false };
        (a.weight, a.italic, a.stretch) == (b.weight, b.italic, b.stretch) && same_family(a.first(), b.first()) && !a.clashes(b, b.first())
    }
}

/// A glyph of each cluster of the text that `lay` sets, by the byte offset where the cluster starts.
/// List markers and the hyphens at line ends are not in the text.
fn text_clusters(lay: &TextLayout) -> BTreeMap<usize, &PositionedGlyph> {
    let in_text = lay.glyphs.iter().enumerate().filter(|&(i, g)| g.len > 0 && lay.marker_text(i).is_none());
    in_text.map(|(_, g)| (g.byte, g)).collect()
}

/// The ids of the fonts whose layout features some type of `doc` needs. That can be more than the file holds
/// so: type that the export leaves out counts too, and so does type that names the font by another family,
/// for which the file holds a copy of its own.
pub(super) fn needed_with_layout(doc: &Document) -> BTreeSet<u32> {
    let mut ids = BTreeSet::new();
    vectorcraft_text::for_each_text(doc, |t| {
        // As [`super::Writer::text_node`] lays it out.
        let resolved = doc.inline_resolved(t);
        let t = FontDb::global().font_heights_resolved(&resolved);
        let used = used_fonts(&t, &vectorcraft_text::laid_out(&t));
        ids.extend(used.iter().filter(|used| used.chars.need_layout(&used.face)).map(|used| used.face.id()));
    });
    ids
}

/// The fonts that the file holds with their layout features, for one type object.
pub(super) struct FontsWithLayout<'a> {
    /// For each run of the type, the first one that names the same font.
    first: Vec<usize>,
    /// The fonts whose features the type needs, by the font's id and [`UsedFont::run`], each with whether the
    /// file's copy of it can place marks elsewhere than the font does ([`FontFace::marks_vary`]).
    fonts: BTreeMap<(u32, usize), bool>,
    /// Whether any type of the document needs a font's features. All of it is drawn with one copy.
    for_any: Box<dyn Fn(&FontFace) -> bool + 'a>,
}

impl<'a> FontsWithLayout<'a> {
    /// Those for type `t`, laid out as `lay`, whose whole faces the file can hold.
    pub(super) fn of(t: &TextObject, lay: &TextLayout, refused: impl Fn(&FontFace) -> bool, for_any: impl Fn(&FontFace) -> bool + 'a) -> Self {
        let needed = used_fonts(t, lay).into_iter().filter(|used| used.chars.need_layout(&used.face) && !refused(&used.face));
        let fonts = needed.map(|used| ((used.face.id(), used.run), used.face.marks_vary())).collect();
        Self { first: first_runs(t), fonts, for_any: Box::new(for_any) }
    }

    /// Whether the copy of `face` with layout features that the type needs can place marks elsewhere. `None`
    /// when the type needs none for glyph `g`, which `face` draws.
    fn marks_vary(&self, face: &FontFace, g: &PositionedGlyph) -> Option<bool> {
        self.fonts.get(&(face.id(), *self.first.get(g.run)?)).copied()
    }

    /// Whether the file holds `face`, which draws glyph `g`, with its layout features: where the type needs
    /// them or the license asks for the whole font. The whole font of a variable font's style is a static
    /// font, without features that no type needs.
    fn hold(&self, face: &FontFace, g: &PositionedGlyph) -> bool {
        match face.embedding() {
            Embedding::Forbidden => false,
            Embedding::Whole if face.variations().is_empty() => true,
            Embedding::Whole | Embedding::Subset => self.marks_vary(face, g).is_some(),
        }
    }

    /// Whether the file can hold `face`, which draws glyph `g`, with its layout features: as [`Self::hold`]
    /// says, or for other type of the document.
    pub(super) fn may_hold(&self, face: &FontFace, g: &PositionedGlyph) -> bool {
        self.hold(face, g) || face.embedding() != Embedding::Forbidden && (self.for_any)(face)
    }

    /// Whether the file holds `face`, which draws glyph `g`, with the layout features the layout used.
    pub(super) fn hold_alike(&self, face: &FontFace, g: &PositionedGlyph) -> bool {
        self.hold(face, g) && self.marks_vary(face, g) != Some(true)
    }
}
