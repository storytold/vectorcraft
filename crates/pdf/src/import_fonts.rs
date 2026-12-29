//! The fonts a PDF carries (embeds) for type whose fonts aren't available here: the glyphs it draws
//! in each, gathered as its pages are read, become one font per family and style, kept with the
//! document ([`vectorcraft_doc::FileFonts`]), that draws that type as the file did until its text
//! is edited. A file embeds its fonts so that it shows in them wherever it is read (Acrobat Help,
//! PDF fonts, <https://helpx.adobe.com/acrobat/using/pdf-fonts.html>).
//!
//! Each glyph comes as the interpreter draws it (an outline in thousandths of an em, whatever the
//! font program: Type 1, CFF or TrueType, simple or CID-keyed) with the width the file gives it, for
//! the character the file says it shows (its `ToUnicode` map, or what the import reads from the
//! font program). The first glyph of each character is kept; a line using a different glyph for
//! that character is imported as outlines, as is a line whose ActualText names characters that
//! its glyphs do not draw. The retained font can draw a glyph such as `fi` when the PDF maps it
//! to several characters.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use kurbo::BezPath;
use vectorcraft_doc::{FILE_FONT_MIME, ImageBlob};
use vectorcraft_text::embed::stricter_fs_type;
use vectorcraft_text::{FileFontInfo, FileGlyph, FileLigature, MAX_FILE_GLYPHS, MAX_LIGATURE_CHARS, MAX_MERGED_NAMES, build_merged_file_font};

/// The most glyphs gathered from one file, in all its fonts (an outline is some hundreds of bytes;
/// a CJK document uses a few thousand characters).
const MAX_GLYPHS: usize = 200_000;

#[cfg(test)]
thread_local! {
    /// [`MAX_GLYPHS`] on this thread, lowered by tests that need more glyphs than it.
    pub(crate) static TEST_MAX_GLYPHS: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_GLYPHS) };
}

/// [`MAX_GLYPHS`], or its test value on this thread.
fn max_glyphs() -> usize {
    #[cfg(test)]
    let max = TEST_MAX_GLYPHS.get();
    #[cfg(not(test))]
    let max = MAX_GLYPHS;
    max
}

/// Can a kept font hold a glyph with this outline and advance? It holds a finite negative advance
/// as 0, and the spacing of the line makes up for it.
fn can_write(outline: &BezPath, advance: f64) -> bool {
    vectorcraft_text::can_write_file_glyph(outline) && advance.is_finite() && (advance < 0.0 || vectorcraft_text::can_write_file_advance(advance))
}

/// Glyphs that the kept fonts don't have yet, checked together before any of them is gathered
/// ([`FileFontGlyphs::fits_with`]). Fonts are told apart by family and style, since all programs of
/// one family and style share a kept font.
#[derive(Default)]
pub(crate) struct NewGlyphs<'a> {
    /// The first outline and advance of each character of a font.
    first: HashMap<(&'a str, &'a str, char), (BezPath, f64)>,
    /// How many more glyphs each font needs room for.
    fonts: HashMap<(&'a str, &'a str), usize>,
    /// How many more glyphs all fonts need room for.
    all: usize,
}

/// The glyphs gathered so far.
#[derive(Default)]
pub(crate) struct FileFontGlyphs {
    fonts: Vec<Gathered>,
    /// Each font (family and style) by its index in `fonts`.
    index: HashMap<(String, String), usize>,
    /// Glyphs gathered or reserved, in all.
    count: usize,
}

/// A font program of the file whose type is drawn in a font kept with the document.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct FileProgram {
    /// The font its glyphs go into, by its index ([`FileFontGlyphs::font`]).
    pub font: usize,
    /// Its license flags (OS/2 `fsType`), when it has them.
    pub fs_type: Option<u16>,
}

/// The glyphs of one family and style.
struct Gathered {
    family: String,
    style: String,
    info: FileFontInfo,
    /// Whether a stored glyph with ink or a line of type has set its license flags. Until then it
    /// has the flags of the program it was made for.
    licensed: bool,
    /// The other PostScript names of the file's fonts of this family and style, each once (at most
    /// [`MAX_MERGED_NAMES`]).
    others: Vec<String>,
    glyphs: Vec<FileGlyph>,
    /// Each character's glyph, by its index in `glyphs`.
    chars: HashMap<char, usize>,
    /// Characters drawn only in ligatures, each with room reserved for an empty glyph.
    reserved: HashSet<char>,
    /// The glyphs drawn for several characters (ligatures), the first of each text.
    ligatures: Vec<FileLigature>,
    /// Each ligature's text, by its index in `ligatures`.
    texts: HashMap<String, usize>,
}

impl FileFontGlyphs {
    /// Store the glyph of `program` or check that the kept font already holds the same glyph for
    /// `text`. A font that stores a glyph with ink takes the program's license flags
    /// ([`Self::restrict`]). Every glyph with ink can also contribute its program's flags through
    /// the line it belongs to ([`Self::license_line`]).
    pub fn gather_or_match(&mut self, program: FileProgram, text: &str, outline: &BezPath, advance: f64) -> bool {
        let font = program.font;
        let writes = || can_write(outline, advance);
        let mut chars = text.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            if !self.wants(font, ch) || !writes() {
                return !self.conflicts(font, ch, outline, advance);
            }
            self.add(font, FileGlyph { ch, outline: outline.clone(), advance });
        } else {
            if !self.wants_ligature(font, text) || !writes() {
                return self.has_ligature(font, text) && !self.ligature_conflicts(font, text, outline, advance);
            }
            self.add_ligature(font, FileLigature { text: text.to_owned(), outline: outline.clone(), advance });
        }
        if !outline.elements().is_empty() {
            self.restrict(program);
        }
        true
    }

    /// Apply the license flags of the programs of a line's glyphs with ink, including invisible
    /// glyphs and conflicts. The line comes in as type or can become type on a second reading.
    pub fn license_line(&mut self, programs: HashSet<FileProgram>) {
        programs.into_iter().for_each(|program| self.restrict(program));
    }

    /// The font of `program` takes the stricter of the program's license flags and its own. The
    /// first program that contributes a glyph with ink or is used by a line of type sets them.
    fn restrict(&mut self, program: FileProgram) {
        if let Some(f) = self.fonts.get_mut(program.font) {
            f.info.fs_type = if f.licensed { stricter_fs_type(f.info.fs_type, program.fs_type) } else { program.fs_type };
            f.licensed = true;
        }
    }

    /// The font of `family` and `style` (made with `info` the first time): its index. A program's
    /// flags count when the font stores an inked glyph of that program or such a glyph belongs to
    /// a line that comes in as type or may become type on a second reading
    /// ([`Self::gather_or_match`], [`Self::license_line`]).
    pub fn font(&mut self, family: &str, style: &str, info: impl FnOnce() -> FileFontInfo) -> usize {
        if let Some(i) = self.font_index(family, style) {
            // Two programs of one family and style share one font here: it keeps the name of each.
            if let Some(g) = self.fonts.get_mut(i) {
                let FileFontInfo { postscript, .. } = info();
                if !postscript.is_empty() && postscript != g.info.postscript && g.others.len() < MAX_MERGED_NAMES && !g.others.contains(&postscript) {
                    g.others.push(postscript);
                }
            }
            return i;
        }
        let i = self.fonts.len();
        self.fonts.push(Gathered {
            family: family.to_string(),
            style: style.to_string(),
            info: info(),
            licensed: false,
            others: vec![],
            glyphs: vec![],
            chars: HashMap::new(),
            reserved: HashSet::new(),
            ligatures: vec![],
            texts: HashMap::new(),
        });
        self.index.insert((family.to_string(), style.to_string()), i);
        i
    }

    /// The index of a font already gathered for this family and style.
    pub fn font_index(&self, family: &str, style: &str) -> Option<usize> {
        self.index.get(&(family.to_string(), style.to_string())).copied()
    }

    /// Does font `font` still want a glyph for `ch` (none gathered yet, and room for it)?
    pub fn wants(&self, font: usize, ch: char) -> bool {
        self.fonts.get(font).is_some_and(|f| {
            let needed = usize::from(!f.reserved.contains(&ch));
            !f.chars.contains_key(&ch) && self.count + needed <= max_glyphs() && f.room(needed)
        })
    }

    /// Can the kept font of `family` and `style` draw `glyph` once it also has the glyphs in `new`?
    /// `font` is the index of that font, or `None` when it isn't made yet. A glyph that fits goes into
    /// `new` when the font has none for its character. It must be the same glyph as the one the font or
    /// `new` has for its character. A new glyph needs an outline and a width that can be written, and
    /// room beside all of `new`.
    pub fn fits_with<'a>(&self, font: Option<usize>, (family, style): (&'a str, &'a str), glyph: FileGlyph, new: &mut NewGlyphs<'a>) -> bool {
        let FileGlyph { ch, outline, advance } = glyph;
        let gathered = font.and_then(|font| self.fonts.get(font));
        if let Some(held) = gathered.and_then(|f| f.chars.get(&ch).and_then(|&i| f.glyphs.get(i))) {
            return held.outline == outline && held.advance == advance;
        }
        let first = match new.first.entry((family, style, ch)) {
            Entry::Occupied(first) => return *first.get() == (outline, advance),
            Entry::Vacant(first) => first,
        };
        if !can_write(&outline, advance) {
            return false;
        }
        // A character of a ligature has its room already.
        let needed = usize::from(!gathered.is_some_and(|f| f.reserved.contains(&ch)));
        let in_font = new.fonts.entry((family, style)).or_default();
        let (in_new, all) = (*in_font + needed, new.all + needed);
        let fits = self.count + all <= max_glyphs() && gathered.map_or(in_new <= MAX_FILE_GLYPHS, |f| f.room(in_new));
        if fits {
            first.insert((outline, advance));
            (*in_font, new.all) = (in_new, all);
        }
        fits
    }

    /// Does font `font` still want a ligature for `text` (several characters, at most
    /// [`MAX_LIGATURE_CHARS`]; none gathered for it yet, and room for it and its missing glyphs)?
    pub fn wants_ligature(&self, font: usize, text: &str) -> bool {
        let n = text.chars().count();
        (2..=MAX_LIGATURE_CHARS).contains(&n)
            && !text.chars().any(char::is_control)
            && vectorcraft_text::has_single_ligature_segment(text)
            && self.count < max_glyphs()
            && self.fonts.get(font).is_some_and(|f| {
                if f.texts.contains_key(text) || !f.room(1) {
                    return false;
                }
                let missing: HashSet<_> = text.chars().filter(|ch| !f.chars.contains_key(ch) && !f.reserved.contains(ch)).collect();
                let needed = 1 + missing.len();
                self.count + needed <= max_glyphs() && f.room(needed)
            })
    }

    /// Does font `font` hold a ligature for `text`? A glyph for several characters it doesn't hold
    /// (no room, or too many characters) keeps its line as outlines.
    pub fn has_ligature(&self, font: usize, text: &str) -> bool {
        self.fonts.get(font).is_some_and(|f| f.texts.contains_key(text))
    }

    /// Does font `font` hold a ligature for `text` that differs from `outline` or `advance`? As
    /// with [`Self::conflicts`], the line with the other glyph is kept as outlines.
    pub fn ligature_conflicts(&self, font: usize, text: &str, outline: &BezPath, advance: f64) -> bool {
        self.fonts
            .get(font)
            .and_then(|f| f.texts.get(text).and_then(|&i| f.ligatures.get(i)))
            .is_some_and(|l| l.outline != *outline || l.advance != advance)
    }

    /// Gather `ligature` for font `font`.
    pub fn add_ligature(&mut self, font: usize, ligature: FileLigature) {
        if !self.wants_ligature(font, &ligature.text) {
            return;
        }
        if let Some(f) = self.fonts.get_mut(font) {
            for ch in ligature.text.chars() {
                if !f.chars.contains_key(&ch) && f.reserved.insert(ch) {
                    self.count += 1;
                }
            }
            f.texts.insert(ligature.text.clone(), f.ligatures.len());
            f.ligatures.push(ligature);
            self.count += 1;
        }
    }

    /// Does font `font` lack the standalone glyph for `ch`, or hold a different outline or advance?
    /// A line with a glyph the kept font cannot draw stays as outlines.
    pub fn conflicts(&self, font: usize, ch: char, outline: &BezPath, advance: f64) -> bool {
        self.fonts
            .get(font)
            .and_then(|f| f.chars.get(&ch).and_then(|&i| f.glyphs.get(i)))
            .is_none_or(|g| g.outline != *outline || g.advance != advance)
    }

    /// Gather `glyph` for font `font`.
    pub fn add(&mut self, font: usize, glyph: FileGlyph) {
        if !self.wants(font, glyph.ch) {
            return;
        }
        if let Some(f) = self.fonts.get_mut(font) {
            if !f.reserved.remove(&glyph.ch) {
                self.count += 1;
            }
            f.chars.insert(glyph.ch, f.glyphs.len());
            f.glyphs.push(glyph);
        }
    }

    /// The fonts built from gathered glyphs, stored under their content keys. Only text that
    /// actually references one admits a runtime face, before it is respaced. Each font has a PostScript
    /// name of its own, so that a PDF saved with them opens with as many.
    pub fn keep(mut self, images: &mut HashMap<String, ImageBlob>) -> HashMap<(String, String), String> {
        vectorcraft_text::separate_file_font_names(self.fonts.iter_mut().map(|f| &mut f.info));
        let mut kept = HashMap::new();
        for f in self.fonts {
            let Some(bytes) = build_merged_file_font(&f.info, &f.others, &f.glyphs, &f.ligatures) else { continue };
            let blob = ImageBlob::new(FILE_FONT_MIME, bytes);
            let base = blob.content_key();
            let mut key = base.clone();
            let mut suffix = 1;
            while images.get(&key).is_some_and(|held| held != &blob) {
                key = format!("{base}-{suffix}");
                suffix += 1;
            }
            images.entry(key.clone()).or_insert(blob);
            kept.insert((f.family, f.style), key);
        }
        kept
    }
}

impl Gathered {
    /// Does the font have room for `needed` more glyphs, counting those already reserved?
    fn room(&self, needed: usize) -> bool {
        self.glyphs.len() + self.ligatures.len() + self.reserved.len() + needed <= MAX_FILE_GLYPHS
    }
}

/// What a font program the file embeds (`data`, a TrueType or OpenType file, or a bare CFF font)
/// says of the font's licence (OS/2 `fsType`) and its ascent and descent (thousandths of an em).
pub(crate) fn program_facts(data: &[u8], index: u32) -> (Option<u16>, Option<(f64, f64)>) {
    use skrifa::MetadataProvider;
    let Ok(f) = skrifa::FontRef::from_index(data, index) else { return (None, None) };
    let fs_type = vectorcraft_text::embed::fs_type_of(&f);
    let m = f.metrics(skrifa::instance::Size::unscaled(), skrifa::instance::LocationRef::default());
    let k = 1000.0 / f64::from(m.units_per_em.max(1));
    let (ascent, descent) = (f64::from(m.ascent) * k, f64::from(m.descent) * k);
    let metrics = (ascent.is_finite() && descent.is_finite() && ascent > 0.0 && descent <= 0.0).then_some((ascent, descent));
    (fs_type, metrics)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The flags of a 68-byte `OS/2` table, as some old Mac fonts have, are read.
    #[test]
    fn a_short_os2_table_gives_the_licence() {
        // The font's header and one table record, then the table with `fsType` 2 at byte 8.
        let mut font = [&[0, 1, 0, 0, 0, 1, 0, 16, 0, 0, 0, 0][..], b"OS/2", &[0, 0, 0, 0, 0, 0, 0, 28, 0, 0, 0, 68]].concat();
        let mut os2 = [0; 68];
        os2[9] = 2;
        font.extend(os2);
        assert_eq!(program_facts(&font, 0).0, Some(2));
    }

    /// Two programs of one family and style are one font here, and its flags are the stricter
    /// of theirs whichever came first (CodeRabbit, #4569). A program counts once the font stores a
    /// glyph of it with ink, or a line with an inked glyph of it comes in as type.
    #[test]
    fn two_programs_of_one_font_keep_the_stricter_licence() {
        use kurbo::Shape;
        let block = |w: f64| kurbo::Rect::new(0.0, 0.0, w, 500.0).to_path(0.1);
        let (a, b, other_a, space) = (("a", block(400.0)), ("b", block(300.0)), ("a", block(200.0)), (" ", BezPath::new()));
        let ligature = ("fi", block(600.0));
        // The flags and glyph of each program, and whether the second one's line comes in as outlines.
        for (first, second, outlined, want) in [
            ((Some(4), &a), (Some(2), &b), false, Some(2)),
            ((Some(4), &a), (Some(2), &b), true, Some(2)),
            ((Some(2), &a), (Some(4), &b), false, Some(2)),
            ((Some(8), &a), (Some(4), &b), false, Some(4)),
            ((None, &a), (None, &b), false, None),
            ((Some(4), &a), (Some(2), &ligature), false, Some(2)),
            // The glyph the font has already.
            ((Some(4), &a), (Some(2), &a), false, Some(2)),
            ((Some(4), &a), (Some(2), &a), true, Some(4)),
            ((Some(4), &ligature), (Some(2), &ligature), false, Some(2)),
            // Another glyph for its character.
            ((Some(4), &a), (Some(2), &other_a), true, Some(4)),
            ((Some(4), &a), (Some(2), &other_a), false, Some(2)),
            // Nothing but a space, after the type and before it.
            ((Some(4), &a), (Some(2), &space), false, Some(4)),
            ((Some(2), &space), (Some(4), &a), false, Some(4)),
        ] {
            let mut g = FileFontGlyphs::default();
            let programs = [first, second].map(|(fs_type, glyph)| {
                let font = g.font("F", "R", || FileFontInfo { family: "F".into(), style: "R".into(), fs_type, ..Default::default() });
                (FileProgram { font, fs_type }, glyph)
            });
            assert_eq!(programs[0].0.font, programs[1].0.font);
            for ((program, (text, outline)), outlined) in programs.into_iter().zip([false, outlined]) {
                let taken = g.gather_or_match(program, text, outline, 500.0);
                assert_eq!(taken, !std::ptr::eq(outline, &other_a.1), "{first:?} then {second:?}");
                if !outlined && !outline.elements().is_empty() {
                    g.license_line(HashSet::from([program]));
                }
            }
            assert_eq!(g.fonts[programs[0].0.font].info.fs_type, want, "{first:?} then {second:?}");
        }
    }

    /// A font built from the glyphs of two fonts of one family and style keeps both PostScript
    /// names; one built from two subsets of one font keeps its one name.
    #[test]
    fn a_font_merged_from_two_names_keeps_both() {
        use kurbo::Shape;
        for (second, want) in [("F-Book", vec!["F-Book"]), ("F-Regular", vec![])] {
            let mut g = FileFontGlyphs::default();
            for (postscript, ch) in [("F-Regular", 'a'), (second, 'b'), (second, 'c')] {
                let font = g.font("F", "Regular", || FileFontInfo {
                    family: "F".into(),
                    style: "Regular".into(),
                    postscript: postscript.into(),
                    ..Default::default()
                });
                g.add(font, FileGlyph { ch, outline: kurbo::Rect::new(0.0, 0.0, 400.0, 500.0).to_path(0.1), advance: 500.0 });
            }
            let mut images = HashMap::new();
            let kept = g.keep(&mut images);
            let [key] = kept.values().collect::<Vec<_>>()[..] else { panic!("one font: {kept:?}") };
            let face = vectorcraft_text::FontDb::global().keep_file_font(&images[key]).unwrap();
            assert_eq!(face.postscript_name(), "F-Regular");
            assert_eq!(face.merged_postscript_names(), want);
            assert_eq!("abc".chars().filter(|c| face.covers(*c)).collect::<String>(), "abc");
        }
    }

    /// Fonts without a PostScript name keep names that no other font of the file has, also where their
    /// families and styles or the file's name for another font spell the same, and those that spell
    /// apart keep a readable one. Read again, the names give as many fonts.
    #[test]
    fn fonts_without_a_name_share_none_with_another_font_of_the_file() {
        use kurbo::Shape;
        for (fonts, readable) in [
            ([("Nova Text", "Regular", ""), ("NovaText", "Regular", "NovaText-Regular")], 1),
            ([("A-B", "C", ""), ("A", "B-C", "")], 1),
            ([("Nova Text", "Regular", ""), ("NovaText", "Regular", "")], 1),
            ([("Nova Text", "Regular", ""), ("Nova Text", "Bold", "")], 2),
        ] {
            let mut g = FileFontGlyphs::default();
            for (family, style, postscript) in fonts {
                let font = g.font(family, style, || FileFontInfo {
                    family: family.into(),
                    style: style.into(),
                    postscript: postscript.into(),
                    ..Default::default()
                });
                g.add(font, FileGlyph { ch: 'a', outline: kurbo::Rect::new(0.0, 0.0, 400.0, 500.0).to_path(0.1), advance: 500.0 });
            }
            let mut images = HashMap::new();
            let kept = g.keep(&mut images);
            let names = fonts.map(|(family, style, _)| {
                let key = &kept[&(family.to_string(), style.to_string())];
                vectorcraft_text::FontDb::with_font_dirs(vec![]).keep_file_font(&images[key]).unwrap().postscript_name()
            });
            let families = crate::import_text::Families::of(&[]);
            let [a, b] = names.each_ref().map(|name| families.resolve(name, None, false));
            assert!((&a.0, &a.1) != (&b.0, &b.1), "{names:?}");
            assert_eq!(names.iter().filter(|name| !name.starts_with("Font")).count(), readable, "{names:?}");
        }
    }

    /// A glyph for several characters is gathered once per text, a second glyph for the same text
    /// conflicts as one for a character does, and the font kept draws the first.
    #[test]
    fn a_ligature_is_gathered_once_and_another_glyph_for_it_conflicts() {
        use kurbo::Shape;
        let shape = |w: f64| kurbo::Rect::new(0.0, 0.0, w, 700.0).to_path(0.1);
        let mut g = FileFontGlyphs::default();
        let font = g.font("F", "Regular", || FileFontInfo { family: "F".into(), style: "Regular".into(), ..Default::default() });
        g.add(font, FileGlyph { ch: 'i', outline: shape(200.0), advance: 250.0 });
        assert!(!g.wants_ligature(font, "f"), "one character is a glyph, not a ligature");
        let too_long: String = std::iter::repeat_n('f', MAX_LIGATURE_CHARS + 1).collect();
        assert!(!g.wants_ligature(font, &too_long));
        assert!(g.wants_ligature(font, "fi"));
        g.add_ligature(font, FileLigature { text: "fi".into(), outline: shape(500.0), advance: 550.0 });
        assert!(!g.wants_ligature(font, "fi"), "gathered once");
        assert!(g.has_ligature(font, "fi"));
        assert!(!g.has_ligature(font, "fl"));
        assert!(!g.has_ligature(font, &too_long));
        assert!(!g.ligature_conflicts(font, "fi", &shape(500.0), 550.0), "the same glyph again");
        assert!(g.ligature_conflicts(font, "fi", &shape(400.0), 550.0), "another outline");
        assert!(g.ligature_conflicts(font, "fi", &shape(500.0), 600.0), "another width");
        assert!(!g.ligature_conflicts(font, "fl", &shape(400.0), 550.0), "nothing gathered for fl");
        // A second glyph for the text is not gathered over the first.
        g.add_ligature(font, FileLigature { text: "fi".into(), outline: shape(300.0), advance: 900.0 });
        assert_eq!(g.count, 3);
        let mut images = HashMap::new();
        let kept = g.keep(&mut images);
        let face = vectorcraft_text::FontDb::global().keep_file_font(&images[&kept[&("F".to_string(), "Regular".to_string())]]).unwrap();
        assert!(face.covers('f'), "f is mapped for the ligature");
        assert!(face.covers('i'));
    }

    #[test]
    fn a_ligature_needs_room_for_its_missing_glyphs() {
        let mut g = FileFontGlyphs::default();
        let font = g.font("F", "Regular", FileFontInfo::default);
        g.fonts[font].glyphs.resize_with(MAX_FILE_GLYPHS - 1, || FileGlyph { ch: 'i', outline: BezPath::new(), advance: 0.0 });
        assert!(!g.wants_ligature(font, "ff"));
        g.fonts[font].glyphs.truncate(MAX_FILE_GLYPHS - 2);
        assert!(g.wants_ligature(font, "ff"));
        g.add_ligature(font, FileLigature { text: "ff".into(), outline: BezPath::new(), advance: 0.0 });
        assert!(!g.wants(font, 'l'));
        assert!(g.conflicts(font, 'l', &BezPath::new(), 0.0), "a glyph that cannot be kept leaves its line as outlines");
        g.add(font, FileGlyph { ch: 'f', outline: BezPath::new(), advance: 0.0 });
        assert!(g.fonts[font].chars.contains_key(&'f'));
        assert_eq!(g.count, 2);
    }

    #[test]
    fn a_ligature_needs_room_for_its_missing_glyphs_in_the_file() {
        let mut g = FileFontGlyphs::default();
        let first = g.font("F", "Regular", FileFontInfo::default);
        let font = g.font("G", "Regular", FileFontInfo::default);
        let outline = BezPath::new();
        assert!(g.gather_or_match(FileProgram { font: first, fs_type: None }, "i", &outline, 500.0));
        let count = g.count;
        TEST_MAX_GLYPHS.set(count + 1);
        let program = FileProgram { font, fs_type: None };
        assert!(!g.gather_or_match(program, "fi", &outline, 500.0));
        assert!(!g.has_ligature(font, "fi"));
        assert_eq!(g.count, count);
        assert!(g.gather_or_match(program, "f", &outline, 500.0));
        assert_eq!(g.count, max_glyphs());
        TEST_MAX_GLYPHS.set(MAX_GLYPHS);
    }

    /// Glyphs checked together share the room that is left in their font and in the whole file. A
    /// character that a ligature reserved room for, or one checked before, needs no more of it.
    #[test]
    fn glyphs_checked_together_share_the_room_left() {
        let glyph = |ch| FileGlyph { ch, outline: BezPath::new(), advance: 500.0 };
        let mut g = FileFontGlyphs::default();
        let full = g.font("F", "Regular", FileFontInfo::default);
        g.add_ligature(full, FileLigature { text: "ff".into(), outline: BezPath::new(), advance: 0.0 });
        g.fonts[full].glyphs.resize_with(MAX_FILE_GLYPHS - 3, || glyph('i'));
        let fits = |g: &FileFontGlyphs, glyphs: &[(&'static str, char)]| {
            let mut new = NewGlyphs::default();
            glyphs
                .iter()
                .map(|&(family, ch)| g.fits_with(g.font_index(family, "Regular"), (family, "Regular"), glyph(ch), &mut new))
                .collect::<Vec<_>>()
        };
        // The font has room for one more glyph. One that didn't fit doesn't fit when checked again.
        assert_eq!(fits(&g, &[("F", 'f'), ("F", 'a'), ("F", 'a'), ("F", 'b'), ("F", 'b')]), [true, true, true, false, false]);
        // Another font has room of its own, up to the limit of the file.
        assert_eq!(fits(&g, &[("F", 'a'), ("Other", 'a'), ("Other", 'b')]), [true; 3]);
        TEST_MAX_GLYPHS.set(g.count + 2);
        assert_eq!(fits(&g, &[("F", 'a'), ("Other", 'a'), ("Other", 'b')]), [true, true, false]);
        TEST_MAX_GLYPHS.set(MAX_GLYPHS);
    }

    /// A glyph wider than the font can store, alone, as a ligature and among glyphs checked together.
    #[test]
    fn a_glyph_too_wide_for_the_font_is_not_gathered() {
        let mut g = FileFontGlyphs::default();
        let font = g.font("F", "Regular", FileFontInfo::default);
        let program = FileProgram { font, fs_type: None };
        for (text, ch, advance, fits) in [
            ("ab", 'a', 32_767.0, true),
            ("cd", 'c', 32_768.0, false),
            ("ef", 'e', -100.0, true),
            ("gh", 'g', f64::NEG_INFINITY, false),
            ("ij", 'i', f64::NAN, false),
        ] {
            let glyph = FileGlyph { ch, outline: BezPath::new(), advance };
            assert_eq!(g.fits_with(Some(font), ("F", "Regular"), glyph, &mut NewGlyphs::default()), fits, "{advance}");
            assert_eq!(g.gather_or_match(program, text, &BezPath::new(), advance), fits, "{text} at {advance}");
            assert_eq!(g.has_ligature(font, text), fits, "{text} at {advance}");
            assert_eq!(g.gather_or_match(program, &ch.to_string(), &BezPath::new(), advance), fits, "{ch} at {advance}");
            assert_eq!(g.fonts[font].chars.contains_key(&ch), fits, "{ch} at {advance}");
        }
    }

    #[test]
    fn a_glyph_the_font_cannot_write_is_not_gathered() {
        use kurbo::Shape;

        let mut g = FileFontGlyphs::default();
        let font = g.font("F", "Regular", FileFontInfo::default);
        let valid = kurbo::Rect::new(0.0, 0.0, 400.0, 500.0).to_path(0.1);
        assert!(g.gather_or_match(FileProgram { font, fs_type: Some(8) }, "a", &valid, 500.0));
        let mut invalid = BezPath::new();
        invalid.move_to((0.0, 0.0));
        invalid.line_to((f64::NAN, 10.0));
        let program = FileProgram { font, fs_type: Some(2) };
        assert!(!g.gather_or_match(program, "fi", &invalid, 600.0));
        assert!(!g.has_ligature(font, "fi"));
        assert!(!g.gather_or_match(program, "b", &invalid, 500.0));
        assert!(!g.fonts[font].chars.contains_key(&'b'));
        assert_eq!(g.fonts[font].info.fs_type, Some(8));
        assert_eq!(g.count, 1);
    }
}
