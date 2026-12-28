//! What type needs from a font to be drawn in it, gathered once and compared with several fonts: the
//! subsets a file carries for its type.

use std::collections::HashSet;

use vectorcraft_doc::{CharStyle, Digits, TextRun};

use crate::FontFace;
use crate::shape::{Piece, cluster_chars, drawn_chars, shaped_pieces};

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
}

impl GlyphNeeds {
    /// The needs of `runs`, for each of the pieces they are shaped in ([`crate::shaped_texts`]), with
    /// the style of the piece. Pieces in a style that `wanted` turns down are left out.
    pub fn by_style<'a>(runs: &'a [TextRun], wanted: impl Fn(&CharStyle) -> bool) -> impl Iterator<Item = (&'a CharStyle, Self)> {
        shaped_pieces(runs).into_iter().filter(move |p| !p.inline && wanted(p.st)).map(|p| (p.st, Self::of(&p)))
    }

    fn of(piece: &Piece<'_>) -> Self {
        let mut needs = Self::default();
        for (cluster, whole) in piece.clusters() {
            // A single letter can have capitals of several characters.
            let several = cluster.chars().nth(1).is_some() || cluster_chars(cluster, piece.st).nth(1).is_some();
            if whole && several {
                needs.clusters.insert(piece.cased_cluster(cluster));
            } else {
                needs.chars.extend(cluster_chars(cluster, piece.st).filter(|c| !c.is_whitespace()));
                if several {
                    needs.split_clusters.insert(piece.cased_cluster(cluster));
                }
            }
        }
        needs
    }

    /// Adds the needs of `other`.
    pub fn extend(&mut self, other: Self) {
        self.chars.extend(other.chars);
        self.clusters.extend(other.clusters);
        self.split_clusters.extend(other.split_clusters);
    }

    /// Does `face` have the needed glyphs? A letter and its marks can share a composed glyph within
    /// one run. Across runs, the letter and each mark need their own glyph. White space can come
    /// from a fallback font, even under a mark.
    pub fn met_by(&self, face: &FontFace) -> bool {
        let map = face.character_map();
        let has = |c| map.as_ref().is_some_and(|m| m.map(c).is_some());
        self.chars.iter().all(|&c| has(c)) && self.clusters.iter().all(|c| crate::coverage::undrawn(c, true, has).iter().all(|c| c.is_whitespace()))
    }

    /// The characters that `face` can use to draw it: those typed, which it may have no glyph for, and
    /// those of [`FontFace::composed_in_cluster`].
    pub fn drawn_in<'a>(&'a self, face: &'a FontFace) -> impl Iterator<Item = char> + 'a {
        let clusters = self.clusters.iter().flat_map(move |c| visible_chars(c).chain(face.composed_in_cluster(c)));
        let split_compositions = self.split_clusters.iter().flat_map(move |c| face.composed_in_cluster(c));
        self.chars.iter().copied().chain(clusters).chain(split_compositions)
    }
}

/// The characters of `cluster` that need a glyph, without white space.
fn visible_chars(cluster: &str) -> impl Iterator<Item = char> + '_ {
    drawn_chars(cluster, Digits::Default).filter(|c| !c.is_whitespace())
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::color::{Color, Paint};

    use super::*;
    use crate::FontDb;
    use crate::test_fonts::limited_font;

    /// The needs of `runs`, all in one font.
    fn needs(runs: &[TextRun]) -> GlyphNeeds {
        let mut all = GlyphNeeds::default();
        for (_, needs) in GlyphNeeds::by_style(runs, |_| true) {
            all.extend(needs);
        }
        all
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

    #[test]
    fn the_characters_a_font_draws_with_include_the_composed_letter() {
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(limited_font("Glyph Needs Test", "GlyphNeedsTest-Regular", "aeé").expect("the test font builds")), 1);
        let face = db.face("Glyph Needs Test", "Regular").expect("the test font is registered");
        let drawn: HashSet<char> = needs(&[TextRun::new("a e\u{301}", CharStyle::default())]).drawn_in(&face).collect();
        assert_eq!(drawn, HashSet::from(['a', 'e', '\u{301}', 'é']));
    }
}
