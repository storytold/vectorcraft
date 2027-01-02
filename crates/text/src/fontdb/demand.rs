//! The faces a web build serves that documents load when their type needs them: the `demand` lines of
//! `crates/text/web-fonts.txt`. Type asks for a face when no loaded face draws and shapes a letter with
//! its marks ([`FontDb::ask_for_cluster`]), and when it names the face as its font
//! ([`FontDb::style_face`]). The app takes the faces asked for ([`FontDb::take_demand_faces`]), fetches
//! them and gives them to [`FontDb::add_served_font`]. Until then the type is drawn in the loaded faces.
//! The other builds serve no faces, so nothing is asked for there.

use craft_fonts_build::ServedFace;
use unicode_script::{Script, UnicodeScript};
use vectorcraft_doc::{CharStyle, Digits};

use super::names::{norm, same_name, script_families, script_gsub_tags};
use super::{FontDb, FontFace, Mutex};
use crate::WebFont;

/// The faces that documents load on demand, and which of them type has asked for.
pub(super) struct DemandFaces {
    /// The faces type has not asked for.
    left: Vec<ServedFace>,
    /// The faces type has asked for, in the order it asked.
    asked: Vec<ServedFace>,
    /// How many of `asked` the app has taken.
    taken: usize,
}

impl DemandFaces {
    /// The faces of this build: none outside the web.
    pub(super) fn of_this_build() -> Option<Mutex<Self>> {
        #[cfg(target_arch = "wasm32")]
        let served: &[ServedFace] = crate::SERVED_FONTS;
        #[cfg(not(target_arch = "wasm32"))]
        let served: &[ServedFace] = &[];
        Self::of(served, crate::WEB_FONTS)
    }

    /// The faces of `served` that are on a `demand` line of `listed`, `None` when there are none.
    fn of(served: &[ServedFace], listed: &[WebFont]) -> Option<Mutex<Self>> {
        let on_demand = |face: &&ServedFace| listed.iter().any(|line| line.demand && line.url == face.url);
        let left: Vec<ServedFace> = served.iter().filter(on_demand).copied().collect();
        (!left.is_empty()).then(|| Mutex::new(Self { left, asked: Vec::new(), taken: 0 }))
    }
}

/// Whether `face` is made for text with the character `c`, by its script tags and the scripts that use
/// `c`. A face for Chinese, Japanese or Korean is not made for the letters of other alphabets and the
/// symbols that it also maps. A face for symbols (`Zsym`) is made for those of every script
/// ([`is_symbol`]), and not for the letters and accents that it also maps.
fn is_made_for(face: &ServedFace, c: char) -> bool {
    if face.has_script("Zsym") && is_symbol(c) {
        return true;
    }
    c.script_extension().iter().any(|script| match script {
        Script::Han => face.is_cjk(),
        Script::Bopomofo => ["Bopo", "Hans", "Hant"].iter().any(|tag| face.has_script(tag)),
        Script::Latin | Script::Greek | Script::Cyrillic if face.is_cjk() => false,
        _ => face.has_script(script.short_name()),
    })
}

/// Whether `c` is a symbol by its general category: a symbol, a number such as `①`, a bracket such as `❨`
/// or a mark that encloses a character. Braille patterns are symbols, and so are the two marks that are only
/// written with symbols and numbers: the stroke of the Phaistos disc and the Coptic thousands mark.
fn is_symbol(c: char) -> bool {
    use unicode_general_category::{GeneralCategory as G, get_general_category};
    matches!(c, '\u{101FD}' | '\u{102E0}')
        || matches!(
            get_general_category(c),
            G::MathSymbol
                | G::CurrencySymbol
                | G::ModifierSymbol
                | G::OtherSymbol
                | G::DecimalNumber
                | G::LetterNumber
                | G::OtherNumber
                | G::OpenPunctuation
                | G::ClosePunctuation
                | G::EnclosingMark
        )
}

/// The scripts beside [`SHAPED_SCRIPTS`](super::names::SHAPED_SCRIPTS) that the faces on the `demand` lines
/// shape, with their OpenType `GSUB` script tags.
const SERVED_SHAPED_SCRIPTS: &[(Script, &[&[u8; 4]])] = &[
    (Script::Bengali, &[b"bng2", b"beng"]),
    (Script::Gurmukhi, &[b"gur2", b"guru"]),
    (Script::Oriya, &[b"ory2", b"orya"]),
    (Script::Telugu, &[b"tel2", b"telu"]),
    (Script::Kannada, &[b"knd2", b"knda"]),
    (Script::Malayalam, &[b"mlm2", b"mlym"]),
];

/// Whether [`FontDb::fallback_for_style`] takes `served` before the loaded `face`, which has the
/// character `c` and does not shape its script.
fn precedes(served: &ServedFace, face: &FontFace, c: char) -> bool {
    let place = |family: &str| script_families(c).iter().position(|name| name.eq_ignore_ascii_case(family));
    place(&face.family).is_none_or(|at| place(served.family).is_some_and(|before| before < at))
}

/// Whether type that gives `name` as its family means the font of `face`: by the family, by the full name
/// of the face, or by the PostScript name of any style (`NotoSansLao-Bold`), which has the family before
/// its hyphen.
fn is_named(face: &ServedFace, name: &str) -> bool {
    let postscript_family = name.split_once('-').map(|(family, _)| family);
    same_name(face.family, name) || same_name(&face.name(), name) || postscript_family.is_some_and(|family| same_name(face.family, family))
}

impl FontDb {
    /// The served faces that type has asked for since the last call, for the app to fetch and give to
    /// [`FontDb::add_served_font`], which lays the type out again. Each face is given once, so the app
    /// tries again itself when a fetch fails. There are none outside the web.
    pub fn take_demand_faces(&self) -> Vec<ServedFace> {
        let Some(demand) = &self.demand else { return Vec::new() };
        let demand = &mut *demand.lock().unwrap_or_else(|e| e.into_inner());
        let new = demand.asked.get(demand.taken..).unwrap_or_default().to_vec();
        demand.taken = demand.asked.len();
        new
    }

    /// Whether the font of `face` is loaded, from any file: a loaded face has its family and style and
    /// the same characters. The app has no need to fetch it then.
    pub fn has_font_of(&self, face: &ServedFace) -> bool {
        self.loaded_faces().iter().any(|loaded| {
            same_name(&loaded.family, face.family)
                && same_name(&loaded.style, face.style)
                && craft_fonts_build::coverage::of_face(loaded.data(), loaded.index).is_some_and(|characters| characters == face.coverage)
        })
    }

    /// The `GSUB` script tags of a loaded face that shapes the script of `c`, empty when the script needs no
    /// shaping. A build that serves faces on demand has more such scripts ([`SERVED_SHAPED_SCRIPTS`]).
    pub(super) fn shaping_tags(&self, c: char) -> &'static [&'static [u8; 4]] {
        let tags = script_gsub_tags(c);
        if !tags.is_empty() || self.demand.is_none() {
            return tags;
        }
        let script = c.script();
        SERVED_SHAPED_SCRIPTS.iter().find(|(shaped, _)| *shaped == script).map_or(&[], |(_, tags)| *tags)
    }

    /// Whether `face` shapes the script of `c`, or the script needs no shaping.
    fn shapes(&self, face: &FontFace, c: char) -> bool {
        let tags = self.shaping_tags(c);
        tags.is_empty() || face.has_gsub_script(tags)
    }

    /// `face` is the best loaded face for the grapheme cluster `cluster`, which the font of its type does
    /// not draw. When it does not draw and shape all of the cluster, ask for the served face that does,
    /// or else for one that has the first character if `face` lacks it. `whole` is false for a cluster
    /// in several styles, whose characters each need a glyph of their own.
    pub(crate) fn ask_for_cluster(&self, cluster: &str, whole: bool, face: &FontFace) {
        let Some(demand) = &self.demand else { return };
        let DemandFaces { left, asked, .. } = &mut *demand.lock().unwrap_or_else(|e| e.into_inner());
        if left.is_empty() {
            return;
        }
        let draws_all = |face: Option<&FontFace>, has: &dyn Fn(char) -> bool| crate::coverage::undrawn(cluster, whole, face, has).is_empty();
        let drawn = draws_all(Some(face), &|c| face.covers(c));
        let unshaped: Vec<char> = if drawn { cluster.chars().filter(|&c| !self.shapes(face, c)).collect() } else { vec![] };
        if drawn && unshaped.is_empty() {
            return;
        }
        let draws = |served: &ServedFace| {
            cluster.chars().any(|c| is_made_for(served, c))
                && unshaped.iter().all(|&c| precedes(served, face, c))
                && draws_all(None, &|c| served.covers(c))
        };
        let first = crate::drawn_chars(cluster, Digits::Default).next().filter(|&c| !drawn && !face.covers(c));
        let begins = |served: &ServedFace| first.is_some_and(|c| is_made_for(served, c) && served.covers(c));
        for suits in [&draws as &dyn Fn(&ServedFace) -> bool, &begins] {
            // A character that several scripts use, such as the danda, needs no second face.
            if asked.iter().any(suits) {
                return;
            }
            if let Some(at) = left.iter().position(suits) {
                asked.push(left.remove(at));
                return;
            }
        }
    }

    /// Type of style `st` is drawn in `drawn` (`None` when the database has no face): when that is not
    /// the face `st` names, in the version it names, ask for the served faces that its family names and
    /// that `drawn` is not one of already. A composite font of the name is the document's own.
    pub(super) fn ask_for_family(&self, st: &CharStyle, drawn: Option<&FontFace>) {
        let Some(demand) = &self.demand else { return };
        let drawn = drawn.filter(|face| st.font_version.as_ref().is_none_or(|version| *version == face.version));
        let is_drawn = |family: &str, style: &str| drawn.is_some_and(|face| same_name(&face.family, family) && same_name(&face.style, style));
        let has_name = || drawn.is_some_and(|face| face.keys.postscript.contains(&norm(&st.font_family)));
        if is_drawn(&st.font_family, &st.font_style) || has_name() || self.composite_font(&st.font_family).is_some() {
            return;
        }
        let DemandFaces { left, asked, .. } = &mut *demand.lock().unwrap_or_else(|e| e.into_inner());
        asked.extend(left.extract_if(.., |face| is_named(face, &st.font_family) && !is_drawn(face.family, face.style)));
    }
}

#[cfg(test)]
mod tests {
    use craft_fonts_build::coverage;
    use vectorcraft_doc::{CompositeFont, TextObject, TextRun};

    use super::*;
    use crate::test_fonts::{MATRA_FAMILY, matra_font, one_glyph_font, variable_font_named};

    /// The font the type of these tests is set in.
    const LOADED: &str = "Demand Loaded";
    const CHINESE: &str = "Demand Chinese";
    const DEVANAGARI: &str = "Noto Sans Devanagari";
    const GUJARATI: &str = "Demand Gujarati";
    const HEBREW: &str = "Demand Hebrew";
    const SYMBOLS: &str = "Demand Symbols";
    /// A web font that is not on a `demand` line.
    const KOREAN: &str = "Demand Korean";
    const NOTHING: [&str; 0] = [];

    /// A font that maps only `characters`.
    fn font(family: &str, characters: &str) -> Vec<u8> {
        one_glyph_font(family, &family.replace(' ', ""), characters).expect("the test font builds")
    }

    /// A served face that maps `characters`, and its line in the list of web fonts.
    fn served(family: &'static str, scripts: &'static [&'static str], characters: &str, demand: bool) -> (ServedFace, WebFont) {
        let mut ranges: Vec<(u32, u32)> = characters.chars().map(|c| (c.into(), c.into())).collect();
        ranges.sort_unstable();
        let (style, integrity) = ("Regular", "");
        let coverage = coverage::encode(&ranges).leak();
        let face = ServedFace { family, style, scripts, index: 0, url: family, size: 0, integrity, coverage };
        (face, WebFont { family, style, startup: false, demand, interface: true, scripts, url: family, integrity })
    }

    /// A database with the font [`LOADED`], which maps `loaded`, and served faces for five scripts.
    fn serving(loaded: &str) -> FontDb {
        serving_also(loaded, None)
    }

    /// [`serving`] with the served face `also` after the others.
    fn serving_also(loaded: &str, also: Option<(ServedFace, WebFont)>) -> FontDb {
        let (faces, lines): (Vec<_>, Vec<_>) = [
            served(KOREAN, &["Hang", "Kore"], "한", false),
            served(CHINESE, &["Hans", "Latn"], "字汉语ㄅ한ĸ★", true),
            served(DEVANAGARI, &["Deva"], "कख।\u{93F}", true),
            served(GUJARATI, &["Gujr"], "ક।", true),
            served(HEBREW, &["Hebr"], "\u{5D1}\u{5B7}\u{5BC}", true),
        ]
        .into_iter()
        .chain(also)
        .unzip();
        let mut db = FontDb::empty();
        db.demand = DemandFaces::of(&faces, &lines);
        assert_eq!(db.add_font(font(LOADED, loaded)), 1);
        db
    }

    /// Lay out `text` set in `family`, and give the family that each of its glyphs is drawn in.
    fn lay_out(db: &FontDb, family: &str, text: &str) -> Vec<String> {
        let style = CharStyle { font_family: family.into(), ..CharStyle::default() };
        let laid_out = crate::layout(db, &TextObject::point(kurbo::Point::ZERO, text, style));
        laid_out.glyphs.iter().filter_map(|glyph| Some(db.face_by_id(glyph.font_id)?.family.clone())).collect()
    }

    /// The families of the faces that type has asked for since the last call.
    fn asked(db: &FontDb) -> Vec<&'static str> {
        db.take_demand_faces().iter().map(|face| face.family).collect()
    }

    /// The desktop serves no faces, and neither does a web build without craft-fonts.
    #[test]
    fn a_build_that_serves_no_faces_asks_for_nothing() {
        assert!(DemandFaces::of(&[], crate::WEB_FONTS).is_none());
        let db = FontDb::empty();
        assert_eq!(db.add_font(font(LOADED, "字")), 1);
        lay_out(&db, LOADED, "汉");
        assert_eq!(asked(&db), NOTHING);
    }

    #[test]
    fn chinese_type_asks_once_for_the_served_face_and_is_drawn_in_it() {
        let db = serving("字");
        lay_out(&db, LOADED, "字");
        assert_eq!(asked(&db), NOTHING, "the loaded font draws it");

        lay_out(&db, LOADED, "汉字");
        lay_out(&db, LOADED, "汉语");
        assert_eq!(asked(&db), [CHINESE]);
        lay_out(&db, LOADED, "汉语");
        assert_eq!(asked(&db), NOTHING, "the app has taken it");

        assert_eq!(db.add_font(font(CHINESE, "字汉语")), 1);
        assert_eq!(lay_out(&db, LOADED, "汉字语"), [CHINESE, LOADED, CHINESE]);
    }

    /// The Chinese face maps all of these characters.
    #[test]
    fn a_character_asks_only_for_a_face_made_for_its_script() {
        let db = serving("字");
        lay_out(&db, LOADED, "한ĸ★");
        assert_eq!(asked(&db), NOTHING, "Hangul, a Latin letter and a symbol");
        lay_out(&db, LOADED, "ㄅ");
        assert_eq!(asked(&db), [CHINESE], "Bopomofo is written with Chinese");
    }

    /// The symbol face maps every character here. The Chinese face, which is listed first, has the star.
    #[test]
    fn a_symbol_of_any_script_asks_for_the_symbol_face_and_a_letter_does_not() {
        let characters = "aĸ\u{326}\u{20DD}\u{101FD}\u{102E0}\u{E000}★√①❨⠿𐅀🯰";
        for (text, families) in [
            ("★", &[SYMBOLS][..]),
            ("√", &[SYMBOLS]),
            ("①", &[SYMBOLS]),
            ("❨", &[SYMBOLS]),
            // A Braille pattern, a Greek number and a segmented digit.
            ("⠿", &[SYMBOLS]),
            ("𐅀", &[SYMBOLS]),
            ("🯰", &[SYMBOLS]),
            ("a\u{20DD}", &[SYMBOLS]),
            // The stroke of the Phaistos disc and the Coptic thousands mark.
            ("a\u{101FD}", &[SYMBOLS]),
            ("a\u{102E0}", &[SYMBOLS]),
            ("ĸ", &[]),
            ("a\u{326}", &[]),
            ("\u{E000}", &[]),
        ] {
            let db = serving_also("a", Some(served(SYMBOLS, &["Zsym"], characters, true)));
            lay_out(&db, LOADED, text);
            assert_eq!(asked(&db), families, "{text:?}");
        }
    }

    #[test]
    fn a_character_of_several_scripts_is_left_to_a_face_asked_for() {
        let db = serving("字");
        lay_out(&db, LOADED, "ક।");
        assert_eq!(asked(&db), [GUJARATI], "its danda needs no Devanagari face");
        lay_out(&db, LOADED, "क");
        assert_eq!(asked(&db), [DEVANAGARI]);
    }

    /// As on the desktop, a font that has the letters and does not shape them gives way to one that does,
    /// unless layout prefers its family to that of the other font, as it does Nirmala UI.
    #[test]
    fn letters_that_no_loaded_font_shapes_ask_for_the_served_face() {
        for family in ["Demand Unshaped", "Mangal"] {
            let unshaped = serving("字");
            assert_eq!(unshaped.add_font(font(family, "कख")), 1);
            assert_eq!(lay_out(&unshaped, LOADED, "ख"), [family]);
            assert_eq!(asked(&unshaped), [DEVANAGARI], "{family}");
        }

        for (family, bytes) in [(MATRA_FAMILY, matra_font().expect("the test font builds")), ("Nirmala UI", font("Nirmala UI", "क"))] {
            let kept = serving("字");
            assert_eq!(kept.add_font(bytes), 1);
            assert_eq!(lay_out(&kept, LOADED, "क"), [family]);
            assert_eq!(asked(&kept), NOTHING, "{family}");
        }
    }

    /// A loaded font has the letter of each script and does not shape it.
    #[test]
    fn a_letter_of_each_listed_indian_script_asks_for_the_face_that_shapes_it() {
        const SERVED: &str = "Demand Indian";
        let scripts: [(&str, &'static [&'static str]); 6] =
            [("ক", &["Beng"]), ("ਕ", &["Guru"]), ("କ", &["Orya"]), ("క", &["Telu"]), ("ಕ", &["Knda"]), ("ക", &["Mlym"])];
        for (letter, tags) in scripts {
            let db = serving_also("字", Some(served(SERVED, tags, letter, true)));
            let unshaped = "Demand Unshaped";
            assert_eq!(db.add_font(font(unshaped, letter)), 1);
            assert_eq!(lay_out(&db, LOADED, letter), [unshaped]);
            assert_eq!(asked(&db), [SERVED], "{letter}");
        }
    }

    /// The first two fonts have the letter and the vowel sign apart. The third has both, unshaped.
    #[test]
    fn a_syllable_that_only_an_unshaping_font_has_whole_asks_for_the_served_face() {
        let db = serving("字");
        let whole = "Demand Syllable";
        for (family, characters) in [("Demand Letter", "क"), ("Demand Sign", "\u{93F}"), (whole, "क\u{93F}")] {
            assert_eq!(db.add_font(font(family, characters)), 1);
        }
        let drawn = lay_out(&db, LOADED, "क\u{93F}");
        assert!(!drawn.is_empty());
        assert!(drawn.iter().all(|family| family == whole), "{drawn:?}");
        assert_eq!(asked(&db), [DEVANAGARI]);
    }

    /// No served face has the enclosing circle, so a letter asks for a face only when it needs one itself.
    #[test]
    fn a_mark_that_no_served_face_has_asks_for_nothing() {
        let db = serving("字汉");
        lay_out(&db, LOADED, "汉\u{20DD}");
        assert_eq!(asked(&db), NOTHING, "the font of the type has the letter");
        lay_out(&db, LOADED, "क\u{20DD}");
        assert_eq!(asked(&db), [DEVANAGARI]);
    }

    /// The Hebrew letter bet is in one loaded font and its vowel in another one. The served face has both
    /// and, like most fonts, no glyph for the grapheme joiner, which shows nothing.
    #[test]
    fn a_letter_with_a_mark_asks_for_the_face_that_has_both() {
        for text in ["\u{5D1}\u{5B7}", "\u{5D1}\u{34F}\u{5B7}"] {
            let db = serving("\u{5D1}");
            assert_eq!(db.add_font(font("Demand Marks", "\u{5B7}")), 1);
            lay_out(&db, LOADED, "\u{5D1}");
            assert_eq!(asked(&db), NOTHING);
            lay_out(&db, LOADED, text);
            assert_eq!(asked(&db), [HEBREW], "{text:?}");
        }
    }

    /// A loaded font has one glyph for the Hebrew letter bet with its dagesh, and none for either alone.
    #[test]
    fn a_letter_composed_in_a_loaded_font_asks_for_nothing() {
        let family = "Demand Composed";
        let db = serving("字");
        assert_eq!(db.add_font(font(family, "\u{FB31}")), 1);
        assert_eq!(lay_out(&db, LOADED, "\u{5D1}\u{5BC}"), [family]);
        assert_eq!(asked(&db), NOTHING);

        let style = CharStyle { font_family: family.into(), ..CharStyle::default() };
        let mut split = TextObject::point(kurbo::Point::ZERO, "\u{5D1}", style.clone());
        split.runs.push(TextRun::new("\u{5BC}", CharStyle { fill_opacity: 0.5, ..style }));
        crate::layout(&db, &split);
        assert_eq!(asked(&db), [HEBREW], "the letter and the dagesh in two runs need a glyph each");
    }

    #[test]
    fn type_set_in_a_loaded_face_by_its_postscript_name_asks_for_nothing() {
        let db = serving("字ab");
        let postscript = "DemandHebrew-Regular";
        assert_eq!(db.add_font(one_glyph_font(HEBREW, postscript, "ab").expect("the test font builds")), 1);
        assert_eq!(lay_out(&db, postscript, "ab"), [HEBREW, HEBREW]);
        assert_eq!(asked(&db), NOTHING);
    }

    /// The loaded font of this family has three styles and the version 1.000.
    #[test]
    fn type_set_in_a_loaded_font_of_the_family_asks_only_for_another_version() {
        let db = serving("字ab");
        let loaded = variable_font_named(HEBREW, "DemandHebrew-Regular", "Version 1.000").expect("the test font builds");
        assert!(db.add_font(loaded) > 0);
        let drawn_in = |name: &str, version: Option<&str>| {
            let style = CharStyle { font_family: name.into(), font_version: version.map(str::to_owned), ..CharStyle::default() };
            let face = db.style_face(&style).expect("the font is loaded");
            (face.family.clone(), face.style.clone())
        };
        for (name, version, style) in [(HEBREW, None, "Regular"), (HEBREW, Some("Version 1.000"), "Regular"), ("DemandHebrew-Bold", None, "Bold")] {
            assert_eq!(drawn_in(name, version), (HEBREW.to_owned(), style.to_owned()));
            assert_eq!(asked(&db), NOTHING, "{name} {version:?}");
        }
        assert_eq!(drawn_in(HEBREW, Some("Version 2.000")), (HEBREW.to_owned(), "Regular".to_owned()));
        assert_eq!(asked(&db), [HEBREW]);
    }

    /// A composite font of its name, a font of its name with fewer characters and a font of another name
    /// with the same characters are not the served font.
    #[test]
    fn a_font_with_the_name_and_the_characters_of_a_served_face_is_that_font() {
        let characters = "\u{5D1}\u{5B7}";
        let coverage = coverage::of_face(&font(HEBREW, characters), 0).expect("the font has characters").leak();
        let face = ServedFace { coverage, ..served(HEBREW, &["Hebr"], characters, true).0 };
        for (family, characters, is_it) in [(HEBREW, characters, true), (HEBREW, "\u{5D1}", false), ("Demand Other", characters, false)] {
            let db = serving("字");
            assert!(db.set_composite_font(&CompositeFont::new(HEBREW, LOADED, "Regular")));
            assert!(!db.has_font_of(&face), "only a composite font has the name");
            assert_eq!(db.add_font(font(family, characters)), 1);
            assert_eq!(db.has_font_of(&face), is_it, "{family} with {characters:?}");
        }
    }

    /// The loaded font of this family is a subset of the served one, with its names and its version.
    #[test]
    fn a_served_font_joins_a_loaded_subset_of_it() {
        let db = serving("字");
        assert_eq!(db.add_font(font(CHINESE, "汉")), 1);
        let is_drawn = |family: &str| {
            let style = CharStyle { font_family: family.into(), ..CharStyle::default() };
            let glyphs = crate::layout(&db, &TextObject::point(kurbo::Point::ZERO, "语", style)).glyphs;
            !glyphs.is_empty() && glyphs.iter().all(|glyph| glyph.gid != 0)
        };
        for family in [LOADED, CHINESE] {
            assert!(!is_drawn(family), "no loaded font has the character of the type set in {family}");
        }
        assert_eq!(asked(&db), [CHINESE]);

        assert_eq!(db.add_font(font(CHINESE, "字汉语")), 0, "a font that the user adds is known by its names and its version");
        assert_eq!(db.add_served_font(font(CHINESE, "字汉语")), 1);
        for family in [LOADED, CHINESE] {
            assert!(is_drawn(family), "type set in {family}");
        }
        for characters in ["字汉语", "汉语"] {
            assert_eq!(db.add_served_font(font(CHINESE, characters)), 0, "a loaded font has {characters}");
        }
    }

    /// The loaded font has every character of the type.
    #[test]
    fn type_set_in_a_served_family_asks_for_it() {
        for (name, families) in [
            ("demand-chinese", &[CHINESE][..]),
            ("Demand Chinese Regular", &[CHINESE]),
            ("DemandHebrew-Bold", &[HEBREW]),
            ("Demand Hebrew Looped", &[]),
            (KOREAN, &[]),
        ] {
            let db = serving("字ab");
            lay_out(&db, name, "ab");
            assert_eq!(asked(&db), families, "{name}");
        }
    }

    #[test]
    fn type_set_in_a_loaded_or_a_composite_font_asks_for_nothing() {
        let db = serving("字ab");
        assert_eq!(db.add_font(font(GUJARATI, "ab")), 1);
        lay_out(&db, GUJARATI, "ab");
        assert_eq!(asked(&db), NOTHING, "the family is loaded");

        assert!(db.set_composite_font(&CompositeFont::new(DEVANAGARI, LOADED, "Regular")));
        db.style_face(&CharStyle { font_family: DEVANAGARI.into(), ..CharStyle::default() });
        assert_eq!(asked(&db), NOTHING, "the document's composite font has the name");
    }

    /// The fonts that a web build loads by itself draw none of this type. The faces on the `demand` lines
    /// of its font list do, and shape the words of India, each of which has a conjunct. They come before
    /// a font loaded earlier that has the letters of these words and does not shape them.
    #[test]
    fn the_listed_faces_draw_documents_that_the_loaded_fonts_do_not() {
        let scripts = [
            ("汉语", "Noto Sans CJK SC", false),
            ("हिन्दी", DEVANAGARI, true),
            ("অক্ষর", "Noto Sans Bengali", true),
            ("ਪ੍ਰੇਮ", "Noto Sans Gurmukhi", true),
            ("ଅକ୍ଷର", "Noto Sans Oriya", true),
            ("అక్షరం", "Noto Sans Telugu", true),
            ("ಅಕ್ಷರ", "Noto Sans Kannada", true),
            ("അക്ഷരം", "Noto Sans Malayalam", true),
            // The symbol face has Latin letters too, so it draws a letter with an enclosing mark whole. No face above has
            // this mark.
            ("a\u{20E0}", "Noto Sans Symbols", false),
            ("♞", "Noto Sans Symbols 2", false),
        ];
        let face = |family: &str| crate::CRAFT_FONTS.iter().find(|face| face.family == family && face.style == "Regular");
        let bytes = |family: &str| crate::craft_fonts::font_of(face(family)?).bytes().ok();
        let loads = crate::WEB_FONTS.iter().filter(|line| !line.demand).map(|line| line.family);
        let loaded = std::iter::once("BIZ UDPGothic").chain(loads).filter_map(face).map(crate::craft_fonts::font_of);
        let mut db = FontDb::with_craft_fonts_for_test(loaded.collect());
        db.set_system_fallback(false);
        let on_demand = crate::WEB_FONTS.iter().filter(|line| line.demand).filter_map(|line| {
            let coverage = coverage::of_face(bytes(line.family)?, 0)?.leak();
            let WebFont { family, style, scripts, url, integrity, .. } = *line;
            Some(ServedFace { family, style, scripts, index: 0, url, size: 0, integrity, coverage })
        });
        db.demand = DemandFaces::of(&on_demand.collect::<Vec<_>>(), crate::WEB_FONTS);
        let words = scripts.iter().filter(|(.., has_conjunct)| *has_conjunct).flat_map(|(text, ..)| text.chars());
        let letters: String = words.collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        assert_eq!(db.add_font(font("Demand Unshaped", &letters)), 1);

        for (text, family, has_conjunct) in scripts {
            if face(family).is_none() {
                assert!(std::env::var_os("CRAFT_FONTS_REQUIRED").is_none(), "{family} is required");
                eprintln!("skipped: built without {family} (set CRAFT_FONTS_DIR to a craft-fonts checkout that includes it)");
                continue;
            }
            lay_out(&db, crate::FALLBACK_FAMILY, text);
            assert_eq!(asked(&db), [family]);
            // A variable font adds a face for each of its named styles.
            assert!(db.add_font(bytes(family).expect("the face unpacks").to_vec()) > 0);
            let style = CharStyle { font_family: crate::FALLBACK_FAMILY.into(), ..CharStyle::default() };
            let glyphs = crate::layout(&db, &TextObject::point(kurbo::Point::ZERO, text, style)).glyphs;
            assert!(!glyphs.is_empty());
            for glyph in &glyphs {
                assert_ne!(glyph.gid, 0);
                assert!(!glyph.outline.elements().is_empty());
                assert_eq!(db.face_by_id(glyph.font_id).expect("the glyph has a face").family, family);
            }
            let characters = text.chars().count();
            if has_conjunct {
                assert!(glyphs.len() < characters, "{text}: {} glyphs: a conjunct has fewer glyphs than characters", glyphs.len());
            } else {
                assert_eq!(glyphs.len(), characters, "{text}");
            }
        }
    }
}
