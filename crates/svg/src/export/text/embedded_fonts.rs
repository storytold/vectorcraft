//! The characters type uses from each font, and the fonts that a file with embedded fonts holds with their
//! layout features for them.

use super::{Arc, BTreeMap, BTreeSet, FontDb, FontFace, HashMap, TextObject, drawn_hyphen, own_paint, shown_repeat, standard_paragraphs};
use vectorcraft_doc::{Document, TextRun};
use vectorcraft_text::embed::Embedding;
use vectorcraft_text::{ListMarker, PositionedGlyph, TextLayout};

/// The characters type uses from one font.
#[derive(Default)]
pub(super) struct FontChars {
    /// The characters written in the font, including those whose glyphs it draws for their mirror images
    /// in right-to-left type, as the one of `)` for `(`.
    pub(super) written: BTreeSet<char>,
    /// The characters the font uses during composition ([`FontFace::composed_in_cluster`]).
    pub(super) composed: BTreeSet<char>,
    /// Both, in the type that may use the font's layout features: all but `unshaped`.
    shaped: BTreeSet<char>,
    /// Those of complex scripts ([`own_paint::is_complex`]) in paragraphs that a Standard composer
    /// sets, without the font's layout features.
    pub(super) unshaped: BTreeSet<char>,
    /// Whether the font draws a character of left-to-right type with a part beside its letter, such as an
    /// accent, that its layout features place ([`FontFace::needs_layout_for_cluster`]).
    parts_apart: bool,
}

impl FontChars {
    /// Adds `shown`, the characters written for glyph `g` of `face`, the font. `standard` says that a
    /// Standard composer sets its paragraph.
    fn add(&mut self, face: &FontFace, shown: &str, standard: bool, g: &PositionedGlyph) {
        // Keep the parts of decomposed characters and each letter formed during composition.
        let parts = face.composed_in_cluster(shown);
        let mirrored = shown
            .chars()
            .filter(|c| g.rtl && face.glyph_for(*c) != g.gid)
            .filter_map(vectorcraft_text::mirrored_char)
            .filter(|c| face.glyph_for(*c) != 0);
        let unshaped = |c: char| standard && own_paint::is_complex(c);
        let mut track_shape = |c| {
            let set = if unshaped(c) { &mut self.unshaped } else { &mut self.shaped };
            set.insert(c);
        };
        for c in shown.chars().chain(mirrored) {
            self.written.insert(c);
            track_shape(c);
        }
        parts.iter().copied().for_each(track_shape);
        self.parts_apart |= !g.rtl && !self.parts_apart && !shown.chars().any(unshaped) && face.needs_layout_for_cluster(shown);
        self.composed.extend(parts);
    }

    /// Adds the characters of `more`, which are from the same font.
    pub(super) fn append(&mut self, mut more: Self) {
        self.written.append(&mut more.written);
        self.composed.append(&mut more.composed);
        self.shaped.append(&mut more.shaped);
        self.unshaped.append(&mut more.unshaped);
        self.parts_apart |= more.parts_apart;
    }

    /// Whether the characters show nothing in any font, as a tab does.
    pub(super) fn show_nothing(&self) -> bool {
        vectorcraft_text::shows_nothing(&self.all().into_iter().collect::<String>())
    }

    /// The characters that a copy of the font in the file is for, sorted.
    pub(super) fn all(&self) -> Vec<char> {
        self.written.union(&self.composed).copied().collect()
    }

    /// Whether `face`, the font, sets some of the characters by its layout features, which a subset
    /// doesn't have.
    pub(super) fn need_layout(&self, face: &FontFace) -> bool {
        self.parts_apart || face.needs_layout_for(&self.shaped.iter().copied().collect::<Vec<_>>())
    }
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
/// show emoji in their own fonts. Inline graphics are left out too, since no font draws them.
pub(super) fn used_fonts(t: &TextObject, lay: &TextLayout) -> Vec<UsedFont> {
    let db = FontDb::global();
    let plain = t.plain_text();
    let standard_paragraphs = standard_paragraphs(t, &plain);
    let first = first_runs(t);
    let mut used: Vec<UsedFont> = vec![];
    let mut places: HashMap<(u32, usize), Option<usize>> = HashMap::new();
    // The list marker of the last glyph that is of one: its first glyph and its characters by font.
    let mut marker: Option<(usize, Vec<(usize, String)>)> = None;
    for (i, g) in lay.glyphs.iter().enumerate().filter(|(_, g)| g.image.is_none() && g.colour.is_none()) {
        let (Some(TextRun { style: st, inline, .. }), Some(&run)) = (t.runs.get(g.run), first.get(g.run)) else { continue };
        // A list marker before an inline graphic is of the graphic's run.
        if inline.is_some() && lay.marker_text(i).is_none() {
            continue;
        }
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
        let as_drawn = |src: &str| {
            let src: String = src.chars().filter(|c| !c.is_control() && *c != '\u{ad}').collect();
            vectorcraft_text::cased_text(&src, st.digits, st.all_caps)
        };
        let shown = match lay.marker_of(i) {
            Some(m) => {
                if marker.as_ref().is_none_or(|(start, _)| *start != m.glyphs.start) {
                    marker = Some((m.glyphs.start, marker_shares(db, lay, m, &as_drawn(&m.text))));
                }
                let share = marker.iter_mut().flat_map(|(_, shares)| shares).find(|(first, _)| *first == i);
                share.map(|(_, text)| std::mem::take(text)).unwrap_or_default()
            }
            None if g.len == 0 => as_drawn(drawn_hyphen(g).unwrap_or("-")),
            None => as_drawn(plain.get(g.byte..g.byte + g.len).unwrap_or("")),
        };
        let paragraph = standard_paragraphs.get(standard_paragraphs.partition_point(|p| p.end <= g.byte));
        let standard = paragraph.is_some_and(|p| p.contains(&g.byte));
        chars.add(face, &shown, standard, g);
    }
    used
}

/// The characters of `shown`, the text of list marker `m` of `lay`, by the fonts that draw them: the place
/// of each font's first glyph in the marker, its tab left out, and the font's characters. For `1.` in a
/// font with only the digits, those are `1` and, for the font that stands in, the period.
pub(super) fn marker_shares(db: &FontDb, lay: &TextLayout, m: &ListMarker, shown: &str) -> Vec<(usize, String)> {
    let glyphs = || m.glyphs.clone().filter(|&i| i != m.tab).filter_map(|i| Some((i, lay.glyphs.get(i)?)));
    // The id of each font, the place of its first glyph and its characters.
    let mut shares: Vec<(u32, usize, String)> = vec![];
    for (i, g) in glyphs() {
        if !shares.iter().any(|(font, ..)| *font == g.font_id) {
            shares.push((g.font_id, i, String::new()));
        }
    }
    if let [(_, _, all)] = shares.as_mut_slice() {
        all.push_str(shown);
    } else {
        let letters: BTreeSet<char> = shown.chars().collect();
        let mut seen = BTreeSet::new();
        // Each glyph once, with whether it is another than the usual one of a character, as a ligature's is.
        let drawn: Vec<(Arc<FontFace>, u32, bool)> = glyphs()
            .filter(|(_, g)| seen.insert((g.font_id, g.gid)))
            .filter_map(|(_, g)| {
                let face = db.face_by_id(g.font_id)?;
                let other = g.gid != 0 && letters.iter().all(|c| face.glyph_for(*c) != g.gid);
                Some((face, g.gid, other))
            })
            .collect();
        let font_of = |c: char| {
            let usual = drawn.iter().find(|(face, gid, _)| *gid != 0 && face.glyph_for(c) == *gid);
            let by = usual.or_else(|| drawn.iter().find(|(face, _, other)| *other && face.glyph_for(c) != 0));
            let by = by.or_else(|| drawn.iter().find(|(face, ..)| face.glyph_for(c) != 0));
            // A character that no font has is drawn with a font's glyph for missing characters.
            by.or_else(|| drawn.iter().find(|(_, gid, _)| *gid == 0)).map(|(face, ..)| face.id())
        };
        let fonts: HashMap<char, u32> = letters.iter().filter_map(|&c| Some((c, font_of(c)?))).collect();
        for c in shown.chars() {
            if let Some((.., text)) = fonts.get(&c).and_then(|by| shares.iter_mut().find(|(font, ..)| font == by)) {
                text.push(c);
            }
        }
    }
    shares.into_iter().map(|(_, i, text)| (i, text)).collect()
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
