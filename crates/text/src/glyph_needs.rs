//! What type needs from a font to be drawn in it, gathered once and compared with several fonts: the
//! subsets a file carries for its type.

use std::collections::HashSet;

use vectorcraft_doc::{CharStyle, Digits, TextObject, TextRun};

use crate::coverage::{is_hidden, shows_nothing};
use crate::shape::{Piece, cluster_chars, drawn_chars, shaped_pieces};
use crate::{FontDb, FontFace, MirroredBytes};

/// The characters and grapheme clusters that type is drawn with, each once: in its numeral system, and
/// in capitals for All Caps and Small Caps. White space is left out, since the layout can take it from
/// a fallback font.
#[derive(Clone, Debug, Default)]
pub struct GlyphNeeds {
    /// The characters that need a glyph of their own.
    chars: HashSet<char>,
    /// The clusters of several characters in one run, which a font can draw with composed letters.
    clusters: HashSet<String>,
    /// Clusters across run boundaries that can still compose during shaping.
    split_clusters: HashSet<String>,
    /// The clusters with a bracket set right to left, which needs its own glyph or that of the one that
    /// mirrors it ([`MirroredBytes`]), and whether one run holds all of the cluster.
    mirrored: HashSet<(String, bool)>,
}

impl GlyphNeeds {
    /// The needs of the runs of `t`, for each of the pieces they are shaped in ([`crate::shaped_texts`]),
    /// with the style of the piece. Pieces in a style that `wanted` turns down are left out.
    pub fn by_style(t: &TextObject, wanted: impl Fn(&CharStyle) -> bool) -> impl Iterator<Item = (&CharStyle, Self)> {
        let mirrored = MirroredBytes::of(t);
        shaped_pieces(&t.runs).into_iter().filter(move |p| !p.inline && wanted(p.st)).map(move |p| (p.st, Self::of(&p, &mirrored)))
    }

    fn of(piece: &Piece<'_>, mirrored: &MirroredBytes) -> Self {
        let mut needs = Self::default();
        for (cluster, whole, at) in piece.clusters() {
            // A bracket, alone or with marks, a variation selector or a joiner.
            if mirrored.holds(at) && cluster_chars(cluster, piece.st).any(|c| crate::mirrored_char(c).is_some()) {
                needs.mirrored.insert((piece.cased_cluster(cluster), whole));
                continue;
            }
            // A single letter can have capitals of several characters.
            let several = cluster.chars().nth(1).is_some() || cluster_chars(cluster, piece.st).nth(1).is_some();
            let chars = cluster_chars(cluster, piece.st).filter(|c| !c.is_whitespace());
            if whole && several {
                needs.clusters.insert(piece.cased_cluster(cluster));
            } else if several {
                let drawn = piece.cased_cluster(cluster);
                let only_hidden = shows_nothing(&drawn);
                needs.chars.extend(chars.filter(|&c| only_hidden || !is_hidden(c)));
                needs.split_clusters.insert(drawn);
            } else {
                needs.chars.extend(chars);
            }
        }
        needs
    }

    /// Adds the needs of `other`.
    pub fn extend(&mut self, other: Self) {
        self.chars.extend(other.chars);
        self.clusters.extend(other.clusters);
        self.split_clusters.extend(other.split_clusters);
        self.mirrored.extend(other.mirrored);
    }

    /// Does `face` have the needed glyphs? A letter and its marks can share a composed glyph within
    /// one run. Across runs, the letter and each mark need their own glyph. White space can come
    /// from a fallback font, even under a mark. A bracket set right to left can be drawn with the one that
    /// mirrors it, also under a mark.
    pub fn met_by(&self, face: &FontFace) -> bool {
        let map = face.character_map();
        let has = |c| map.as_ref().is_some_and(|m| m.map(c).is_some());
        self.chars.iter().all(|&c| has(c) || crate::coverage::hides(c, has))
            && self.mirrored.iter().all(|(c, whole)| face.undrawn_in_cluster(c, *whole, true).iter().all(|c| c.is_whitespace()))
            && self.clusters.iter().all(|c| crate::coverage::undrawn(c, true, Some(face), has).iter().all(|c| c.is_whitespace()))
    }

    /// Does `face`, a font that [`FontDb::keep_file_font`] keeps, draw all the type of `texts` in the font
    /// `family` and `style`, whose needs these are? It has the needed glyphs ([`Self::met_by`]), and no
    /// letter is drawn with the empty glyph that the font has for it as a part of a ligature
    /// ([`FontFace::file_ligature_components`]). A character that shows nothing can take that glyph from
    /// a ligature's space.
    pub fn drawn_by(&self, face: &FontFace, family: &str, style: &str, texts: &[&TextObject]) -> bool {
        if !self.met_by(face) {
            return false;
        }
        let Some(components) = face.file_ligature_components() else { return true };
        let matches = |run: &TextRun| run.inline.is_none() && run.style.font_family == family && run.style.font_style == style;
        let typed = texts.iter().flat_map(|t| &t.runs).filter(|r| matches(r)).flat_map(|r| r.text.chars());
        if !self.drawn_in(face).chain(typed.filter(|c| c.is_whitespace())).any(|ch| components.contains(&face.glyph_for(ch))) {
            return true;
        }
        // A part of a ligature is only drawn as such where the ligature does not form. The type in other
        // fonts stays in, so that each paragraph keeps its own attributes: its composer can turn ligatures off.
        texts.iter().filter(|text| text.runs.iter().any(matches)).all(|text| {
            let mut probe = TextObject::point(kurbo::Point::ORIGIN, "", CharStyle::default());
            probe.para = text.para.clone();
            probe.paras = text.paras.clone();
            probe.vertical = text.vertical;
            // A later frame of a thread goes on with the paragraph and the list numbers before it.
            probe.first_para_continues = text.first_para_continues;
            probe.first_para_lead = text.first_para_lead;
            probe.set_list_counts(text.list_counts());
            probe.runs = text.runs.iter().filter(|run| !run.text.is_empty()).cloned().collect();
            for run in probe.runs.iter_mut().filter(|run| matches(run)) {
                run.style.file_font_id = Some(face.id());
                run.style.font_style = face.style.clone();
                run.style.font_version = None;
                run.style.font_axes.clear();
            }
            let plain = probe.plain_text();
            let hidden = |byte: usize| {
                let typed = plain.get(byte..).and_then(|tail| tail.chars().next());
                typed.is_some_and(|c| shows_nothing(c.encode_utf8(&mut [0; 4])))
            };
            // Type that its file sets letter by letter forms no ligatures. The spacing is kept for the runs as
            // they are now, so it comes after the changes to them.
            let separate = text.source_spacing_in_use().is_some_and(|spacing| spacing.separate);
            probe.keep_source_spacing(None, separate);
            let laid = crate::layout(FontDb::global(), &probe);
            // The glyphs of a list marker have the place of the first character typed after it.
            !laid.glyphs.iter().enumerate().any(|(i, glyph)| {
                let part = glyph.font_id == face.id() && components.contains(&glyph.gid);
                part && (laid.marker_of(i).is_some() || !hidden(glyph.byte))
            })
        })
    }

    /// The characters that `face` can use to draw it: those typed, which it may have no glyph for, the one
    /// that mirrors a bracket set right to left when the face has it, and those of
    /// [`FontFace::composed_in_cluster`].
    fn drawn_in<'a>(&'a self, face: &'a FontFace) -> impl Iterator<Item = char> + 'a {
        let clusters = self.clusters.iter().flat_map(move |c| visible_chars(c).chain(face.composed_in_cluster(c)));
        let split_compositions = self.split_clusters.iter().flat_map(move |c| face.composed_in_cluster(c));
        let mirrored = self.mirrored.iter().flat_map(move |(cluster, _)| {
            // The marks compose with the bracket that is drawn.
            let drawn: String = cluster.chars().map(|c| crate::mirrored_char(c).filter(|&mirror| face.covers(mirror)).unwrap_or(c)).collect();
            let mut chars = face.composed_in_cluster(&drawn);
            chars.extend(visible_chars(&drawn));
            chars
        });
        self.chars.iter().copied().chain(mirrored).chain(clusters).chain(split_compositions)
    }
}

/// The characters of `cluster` that need a glyph, without white space.
fn visible_chars(cluster: &str) -> impl Iterator<Item = char> + '_ {
    drawn_chars(cluster, Digits::Default).filter(|c| !c.is_whitespace())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::{Composer, FILE_FONT_MIME, ImageBlob, ParaStyle};

    use super::*;
    use crate::test_fonts::limited_font;

    /// The needs of `runs`, all in one font.
    fn needs(runs: &[TextRun]) -> GlyphNeeds {
        let mut t = TextObject::point(kurbo::Point::ORIGIN, "", CharStyle::default());
        t.runs = runs.to_vec();
        let mut all = GlyphNeeds::default();
        for (_, needs) in GlyphNeeds::by_style(&t, |_| true) {
            all.extend(needs);
        }
        all
    }

    /// A bracket set right to left is drawn with the glyph of the one that mirrors it, so a font with
    /// that one meets its need. Set left to right, the bracket needs its own glyph.
    #[test]
    fn a_font_with_the_mirrored_bracket_meets_the_needs_of_right_to_left_text() {
        let db = FontDb::with_font_dirs(vec![]);
        let font = crate::test_fonts::remapped_source_sans("Needs Bracket", "NeedsBracket-Regular", &[('א', 'A'), ('a', 'a'), ('(', '(')]);
        assert_eq!(db.add_font(font.expect("the test font builds")), 1);
        let face = db.face("Needs Bracket", "Regular").expect("the test font is registered");
        let needs = |text: &str| needs(&[TextRun::new(text, CharStyle::default())]);
        for (text, met) in [("א)", true), ("א)\u{FE0E}", true), ("א(", true), ("a)", false), ("a)\u{FE0E}", false), ("a(", true), ("א]", false)] {
            assert_eq!(needs(text).met_by(&face), met, "{text:?}");
        }
        let drawn = |text: &str| {
            let mut chars: Vec<char> = needs(text).drawn_in(&face).collect();
            chars.sort_unstable();
            chars
        };
        assert_eq!(drawn("א)"), ['(', 'א']);
        assert_eq!(drawn("א]"), [']', 'א']);
        // The needs of several texts together keep both rules.
        let mut both = needs("א)");
        both.extend(needs("a)"));
        assert!(!both.met_by(&face));
    }

    /// A bracket under a mark is mirrored as one alone is, in one run and with its mark in another run. The
    /// layout sets such type whole in a font that meets its needs, and the mark composes with the bracket drawn.
    #[test]
    fn a_mirrored_bracket_with_a_mark_meets_the_needs_as_the_layout_draws_it() {
        let db = FontDb::with_font_dirs(vec![]);
        let map = [('א', 'A'), ('a', 'a'), ('(', '('), ('>', '>'), ('\u{301}', '\''), ('\u{338}', '/'), ('≯', '=')];
        let font = crate::test_fonts::remapped_source_sans("Needs Marked Bracket", "NeedsMarkedBracket-Regular", &map);
        assert_eq!(db.add_font(font.expect("the test font builds")), 1);
        let face = db.face("Needs Marked Bracket", "Regular").expect("the test font is registered");
        let style = CharStyle { font_family: "Needs Marked Bracket".into(), font_style: "Regular".into(), ..Default::default() };
        let red = CharStyle { fill: Paint::solid(Color::rgb8(200, 30, 30)), ..style.clone() };
        for (text, mark, met) in [
            ("א)", "\u{301}", true),
            ("א(", "\u{301}", true),
            ("a)", "\u{301}", false),
            // The font has neither bracket of the pair, or not the mark.
            ("א]", "\u{301}", false),
            ("א)", "\u{302}", false),
        ] {
            let whole = TextRun::new(format!("{text}{mark}"), style.clone());
            let split = [TextRun::new(text, style.clone()), TextRun::new(mark, red.clone())];
            for runs in [vec![whole], split.to_vec()] {
                assert_eq!(needs(&runs).met_by(&face), met, "{text:?} and {mark:?} in {} runs", runs.len());
                let mut t = TextObject::point(kurbo::Point::ORIGIN, "", style.clone());
                t.runs = runs;
                let laid = crate::layout(&db, &t);
                let own = laid.glyphs.iter().filter(|g| g.font_id == face.id()).count();
                assert_eq!(own == laid.glyphs.len(), met, "the layout of {text:?} and {mark:?}");
            }
        }
        let drawn = |text: &str| {
            let mut chars: Vec<char> = needs(&[TextRun::new(text, style.clone())]).drawn_in(&face).collect();
            chars.sort_unstable();
            chars
        };
        assert_eq!(drawn("א)\u{301}"), ['(', '\u{301}', 'א']);
        // The slash composes with the mirrored sign, not with the one typed.
        assert_eq!(drawn("א<\u{338}"), ['>', '\u{338}', 'א', '≯']);
    }

    #[test]
    fn a_font_meets_the_needs_of_marks_it_has_composed_letters_for() {
        let typed = CharStyle::default();
        let capitals = CharStyle { all_caps: true, ..typed.clone() };
        for (text, style, font, met) in [
            ("e\u{301} e", &typed, "eé", true),
            ("e\u{301}", &typed, "e", false),
            ("e\u{302}", &typed, "eé", false),
            ("é", &typed, "e", false),
            ("e\u{301}", &capitals, "eé", false),
            ("e\u{301}", &capitals, "EÉ", true),
            // The capitals of one character: S and S.
            ("ß", &capitals, "S", true),
            ("ß", &capitals, "ß", false),
            ("e\u{FE0F}", &typed, "e", true),
            // Characters that show nothing, in a cluster and on their own.
            ("e\u{180B}", &typed, "e", true),
            ("e\u{200B}e", &typed, "e ", true),
            ("e\u{200B}e", &typed, "e", false),
            ("e\u{180F}", &typed, "e ", true),
            ("e\u{1BCA0}", &typed, "e ", false),
            // White space can come from another font, a mark on it cannot.
            ("\u{A0}\u{301}", &typed, "e\u{301}", true),
            ("\u{A0}\u{301}", &typed, "eé", false),
            ("", &typed, "e", true),
        ] {
            let db = FontDb::with_font_dirs(vec![]);
            assert_eq!(db.add_font(limited_font("Glyph Needs Test", "GlyphNeedsTest-Regular", font).expect("the test font builds")), 1);
            let face = db.face("Glyph Needs Test", "Regular").expect("the test font is registered");
            assert_eq!(needs(&[TextRun::new(text, style.clone())]).met_by(&face), met, "{text:?} in a font with {font:?}");
        }
    }

    /// The Standard composers set Arabic letters one by one, so the letters of a ligature join only in
    /// a paragraph with another composer, whatever run the paragraph starts in.
    #[test]
    fn a_ligature_joins_with_the_composer_of_its_paragraph() {
        use crate::{FileFontInfo, FileGlyph, FileLigature, build_merged_file_font};
        use kurbo::Shape;

        let outline = kurbo::Rect::new(0.0, 0.0, 400.0, 500.0).to_path(0.1);
        let info = FileFontInfo { family: "Joined Letters".into(), style: "Regular".into(), ..Default::default() };
        let glyphs = ['a', '\n'].map(|ch| FileGlyph { ch, outline: outline.clone(), advance: 600.0 });
        let ligature = FileLigature { text: "\u{644}\u{627}".into(), outline, advance: 850.0 };
        let bytes = build_merged_file_font(&info, &[], &glyphs, &[ligature]).unwrap();
        let face = FontDb::global().keep_file_font(&ImageBlob::new(FILE_FONT_MIME, bytes)).unwrap();
        let name = ("Joined Letters", "Regular");
        let set = CharStyle { font_family: name.0.into(), font_style: name.1.into(), ..Default::default() };
        let other = CharStyle { font_family: "Other Font".into(), ..set.clone() };
        for (composers, drawn) in
            [([Composer::StandardEveryLine, Composer::EveryLine], true), ([Composer::EveryLine, Composer::StandardEveryLine], false)]
        {
            let mut t = TextObject::point(kurbo::Point::ORIGIN, "b\n", other.clone());
            t.runs.push(TextRun::new("\u{644}\u{627}", set.clone()));
            t.set_paragraph_styles(composers.map(|composer| ParaStyle { composer, ..Default::default() }).into());
            let mut all = GlyphNeeds::default();
            GlyphNeeds::by_style(&t, |st| st.font_family == name.0).for_each(|(_, needs)| all.extend(needs));
            assert!(all.met_by(&face), "the font maps both letters");
            assert_eq!(all.drawn_by(&face, name.0, name.1, &[&t]), drawn, "{composers:?}");
        }
    }

    #[test]
    fn a_hidden_character_can_use_the_space_from_a_ligature() {
        use crate::{FileFontInfo, FileGlyph, FileLigature, build_merged_file_font};
        use kurbo::Shape;

        let outline = kurbo::Rect::new(0.0, 0.0, 400.0, 500.0).to_path(0.1);
        let name = ("Ligature Space", "Regular");
        let info = FileFontInfo { family: name.0.into(), style: name.1.into(), ..Default::default() };
        let glyphs = ['a', 'i', 'b'].map(|ch| FileGlyph { ch, outline: outline.clone(), advance: 600.0 });
        let ligatures = ["fi", "a b"].map(|s| FileLigature { text: s.into(), outline: outline.clone(), advance: 850.0 });
        let bytes = build_merged_file_font(&info, &[], &glyphs, &ligatures).unwrap();
        let face = FontDb::global().keep_file_font(&ImageBlob::new(FILE_FONT_MIME, bytes)).unwrap();
        let st = CharStyle { font_family: name.0.into(), font_style: name.1.into(), ..Default::default() };
        let text = TextObject::point(kurbo::Point::ORIGIN, "fi\u{200B}a", st);
        assert!(needs(&text.runs).drawn_by(&face, name.0, name.1, &[&text]));
    }

    /// A list number stands at the first character of its paragraph. When that character shows nothing,
    /// the number still needs glyphs that show.
    #[test]
    fn a_list_number_before_a_hidden_character_needs_glyphs_that_show() {
        use crate::{FileFontInfo, FileGlyph, FileLigature, build_merged_file_font};
        use kurbo::Shape;
        use vectorcraft_doc::text::{NumberStyle, ParaList};

        let outline = kurbo::Rect::new(0.0, 0.0, 400.0, 500.0).to_path(0.1);
        let name = ("Ligature Number", "Regular");
        let info = FileFontInfo { family: name.0.into(), style: name.1.into(), ..Default::default() };
        let glyphs = [' ', 'i'].map(|ch| FileGlyph { ch, outline: outline.clone(), advance: 600.0 });
        let ligatures = ["fi", "12"].map(|s| FileLigature { text: s.into(), outline: outline.clone(), advance: 850.0 });
        let bytes = build_merged_file_font(&info, &[], &glyphs, &ligatures).unwrap();
        let face = FontDb::global().keep_file_font(&ImageBlob::new(FILE_FONT_MIME, bytes)).unwrap();
        let st = CharStyle { font_family: name.0.into(), font_style: name.1.into(), ..Default::default() };
        let mut text = TextObject::point(kurbo::Point::ORIGIN, "\u{200B}fi", st);
        assert!(needs(&text.runs).drawn_by(&face, name.0, name.1, &[&text]), "no list");
        text.para.list = Some(ParaList::numbered(NumberStyle::Arabic));
        // The font has 1 only as a part of the ligature 12. A frame that starts inside a paragraph
        // shows no number.
        for (before, continues, drawn) in [(0, false, false), (11, false, true), (0, true, true)] {
            text.list_count = before;
            text.first_para_continues = continues;
            assert_eq!(needs(&text.runs).drawn_by(&face, name.0, name.1, &[&text]), drawn, "after number {before}, {continues}");
        }
    }

    /// An accent in a color of its own is drawn apart from its letter.
    #[test]
    fn a_mark_in_a_run_of_its_own_needs_its_own_glyph() {
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(limited_font("Glyph Needs Test", "GlyphNeedsTest-Regular", "eé").expect("the test font builds")), 1);
        let face = db.face("Glyph Needs Test", "Regular").expect("the test font is registered");
        let typed = CharStyle::default();
        let red = CharStyle { fill: Paint::solid(Color::rgb8(200, 30, 30)), ..typed.clone() };
        let same = [TextRun::new("e", typed.clone()), TextRun::new("e\u{301}", red.clone())];
        assert!(needs(&same).met_by(&face));
        assert!(!needs(&[TextRun::new("e", typed), TextRun::new("\u{301}", red)]).met_by(&face));
    }

    /// A font with c, e and `ligature`, whose letters it has only for that, the resource that keeps it, and
    /// type set in it.
    fn ligature_font(family: &str, ligature: &str) -> (ImageBlob, Arc<FontFace>, CharStyle) {
        let style = "Regular";
        let outline = kurbo::Shape::to_path(&kurbo::Rect::new(0.0, 0.0, 400.0, 500.0), 0.1);
        let info = crate::FileFontInfo { family: family.into(), style: style.into(), ..Default::default() };
        let glyphs = ['c', 'e'].map(|ch| crate::FileGlyph { ch, outline: outline.clone(), advance: 600.0 });
        let ligature = crate::FileLigature { text: ligature.into(), outline, advance: 850.0 };
        let bytes = crate::build_merged_file_font(&info, &[], &glyphs, &[ligature]).expect("the font builds");
        let blob = ImageBlob::new(FILE_FONT_MIME, bytes);
        let face = FontDb::global().keep_file_font(&blob).expect("the font is kept");
        (blob, face, CharStyle { font_family: family.into(), font_style: style.into(), ..Default::default() })
    }

    /// A Standard composer draws Devanagari letter by letter, so the ligature forms only in a paragraph with
    /// another composer, whichever paragraph is the first.
    #[test]
    fn a_ligature_is_looked_for_with_the_composer_of_its_paragraph() {
        let ligature = "\u{917}\u{93F}";
        let (_blob, face, set_in) = ligature_font("Glyph Needs Devanagari", ligature);
        let (shaped, unshaped) = (Composer::EveryLine, Composer::StandardEveryLine);
        for (composers, drawn) in [([unshaped, shaped], true), ([shaped, unshaped], false)] {
            let mut t = TextObject::point(kurbo::Point::ORIGIN, &format!("c\n{ligature}"), set_in.clone());
            t.paras = composers.map(|composer| ParaStyle { composer, ..t.para.clone() }).to_vec();
            t.para = t.paras[0].clone();
            assert_eq!(needs(&t.runs).drawn_by(&face, &set_in.font_family, &set_in.font_style, &[&t]), drawn, "{composers:?}");
        }
    }

    /// A font that has é and f only for its éf ligature draws texts where the ligature forms, and no text
    /// with one of them alone.
    #[test]
    fn a_letter_a_font_has_only_for_a_ligature_is_not_drawn_alone() {
        let (_blob, face, set_in) = ligature_font("Glyph Needs Ligature", "éf");
        for (other, drawn) in [("ce", true), ("é", false), ("f", false), ("e\u{301}", false), ("a", false)] {
            let [first, second] = ["éf", other].map(|text| TextObject::point(kurbo::Point::ORIGIN, text, set_in.clone()));
            let mut all = needs(&first.runs);
            all.extend(needs(&second.runs));
            assert_eq!(all.drawn_by(&face, &set_in.font_family, &set_in.font_style, &[&first, &second]), drawn, "éf and {other:?}");
        }
    }

    /// Type that its file sets letter by letter forms no ligature, so a font that has é and f only for one
    /// doesn't draw it.
    #[test]
    fn a_ligature_is_not_looked_for_in_type_set_letter_by_letter() {
        let (_blob, face, set_in) = ligature_font("Glyph Needs Separate", "éf");
        for typed in ["éf", "e\u{301}f"] {
            for (separate, drawn) in [(false, true), (true, false)] {
                let mut t = TextObject::point(kurbo::Point::ORIGIN, typed, set_in.clone());
                t.keep_source_spacing(None, separate);
                let needs = needs(&t.runs);
                assert_eq!(needs.drawn_by(&face, &set_in.font_family, &set_in.font_style, &[&t]), drawn, "{typed:?}, separate: {separate}");
            }
        }
    }

    #[test]
    fn a_hidden_mark_in_a_run_of_its_own_needs_no_glyph() {
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(limited_font("Glyph Needs Test", "GlyphNeedsTest-Regular", "e").expect("the test font builds")), 1);
        let face = db.face("Glyph Needs Test", "Regular").expect("the test font is registered");
        let typed = CharStyle::default();
        let red = CharStyle { fill: Paint::solid(Color::rgb8(200, 30, 30)), ..typed.clone() };
        assert!(needs(&[TextRun::new("e", typed), TextRun::new("\u{34F}", red)]).met_by(&face));
    }

    #[test]
    fn the_characters_a_font_draws_with_include_the_composed_letter() {
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(limited_font("Glyph Needs Test", "GlyphNeedsTest-Regular", "aeé").expect("the test font builds")), 1);
        let face = db.face("Glyph Needs Test", "Regular").expect("the test font is registered");
        let drawn: HashSet<char> = needs(&[TextRun::new("a e\u{301}", CharStyle::default())]).drawn_in(&face).collect();
        assert_eq!(drawn, HashSet::from(['a', 'e', '\u{301}', 'é']));
    }
}
