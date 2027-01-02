//! Type hyphenates at the break points of the installed Language packs (#4936). craft-proof's packs
//! folder is the whole process's, so each test runs in a process of its own. Each
//! writes small packs with patterns made up for it: an odd digit between two letters is a break, and
//! a pack knows the letters its patterns name.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use vectorcraft_doc::HyphenationOptions;
use vectorcraft_text::hyphen::{change_language_packs, hyphen_points_for_language};
use vectorcraft_text::set_hyphenation_exceptions;

use crate::own_process::in_own_process;

/// These tests take turns.
fn serial() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A packs folder that craft-proof reads until it is dropped, which also clears the hyphenation
/// exceptions and deletes the folder.
struct Packs(PathBuf);

impl Packs {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("vc-pack-hyphenation-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        change_language_packs(|| craft_proof::packs::set_packs_dir(Some(dir.clone())));
        Self(dir)
    }

    /// Installs a pack for `locale`, with `patterns` when there are any.
    fn install(&self, locale: &str, patterns: Option<&str>) {
        let pack = self.0.join(locale);
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::write(pack.join("pack.toml"), format!("locale = \"{locale}\"\nlicence = \"MIT\"\n")).unwrap();
        if let Some(patterns) = patterns {
            std::fs::write(pack.join("hyphenation.pat"), patterns).unwrap();
        }
        change_language_packs(craft_proof::packs::reload);
        assert!(craft_proof::packs::installed().iter().any(|p| p.locale == locale), "{locale} is installed");
    }

    fn remove(&self, locale: &str) {
        std::fs::remove_dir_all(self.0.join(locale)).unwrap();
        change_language_packs(craft_proof::packs::reload);
    }
}

impl Drop for Packs {
    fn drop(&mut self) {
        set_hyphenation_exceptions("");
        change_language_packs(|| craft_proof::packs::set_packs_dir(None));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The break points of `word` with one letter allowed on each side.
fn points(word: &str, language: &str) -> Vec<usize> {
    let open = HyphenationOptions { words_longer_than: 0, after_first: 1, before_last: 1, ..Default::default() };
    hyphen_points_for_language(word, &open, Some(language))
}

/// Turkish, Bulgarian and Russian break at their pack's points. Their own rules break a word that
/// has letters the pack doesn't know, and every word when the pack has no patterns or is removed.
#[test]
fn a_rule_language_breaks_at_its_packs_points_and_else_by_its_rules() {
    if !in_own_process("pack_hyphenation::a_rule_language_breaks_at_its_packs_points_and_else_by_its_rules") {
        return;
    }
    let _turn = serial();
    let packs = Packs::new("rules");
    for (language, word, by_rules, patterns, by_pack, other) in [
        ("tr", "öğrenci", vec![2, 5], "öğr1enci", vec![3], "kardeş"),
        ("bg", "планина", vec![3, 5], "план1ина", vec![4], "чайник"),
        ("ru", "родина", vec![2, 4], "род1ина", vec![3], "сестра"),
    ] {
        let others = points(other, language);
        assert!(!others.is_empty(), "{language}: {other} breaks by the rules");
        assert_eq!(points(word, language), by_rules, "{language}: no pack");
        packs.install(language, None);
        assert_eq!(points(word, language), by_rules, "{language}: a pack without patterns");
        packs.install(language, Some(patterns));
        assert_eq!(points(word, language), by_pack, "{language}: the pack's patterns");
        assert_eq!(points(other, language), others, "{language}: {other} has letters the pack doesn't know");
        packs.remove(language);
        assert_eq!(points(word, language), by_rules, "{language}: the pack removed");
    }
    // Another script stays whole, also where the pack has its letters.
    packs.install("ru", Some("typo1graphy"));
    assert!(points("typography", "ru").is_empty());
}

/// A language with no rules of its own breaks only while its pack is installed, and each change of
/// the packs changes the layout inputs that kept layouts are checked against.
#[test]
fn a_language_that_only_a_pack_hyphenates_breaks_while_it_is_installed() {
    if !in_own_process("pack_hyphenation::a_language_that_only_a_pack_hyphenates_breaks_while_it_is_installed") {
        return;
    }
    let _turn = serial();
    let packs = Packs::new("only");
    let mut inputs = vec![vectorcraft_text::layout_inputs()];
    assert!(points("huizenblok", "sv").is_empty(), "no pack");
    packs.install("sv", None);
    inputs.push(vectorcraft_text::layout_inputs());
    assert!(points("huizenblok", "sv").is_empty(), "a pack without patterns");
    packs.install("sv", Some("hui1zen1blok"));
    inputs.push(vectorcraft_text::layout_inputs());
    for language in ["sv", "sv-FI", "sv_SE"] {
        assert_eq!(points("huizenblok", language), [3, 6], "{language}");
        assert_eq!(points("Huizenblok", language), [3, 6], "{language}: capitalized");
    }
    assert!(points("huizenvrouw", "sv").is_empty(), "letters the pack doesn't know, and no English points");
    packs.remove("sv");
    inputs.push(vectorcraft_text::layout_inputs());
    assert!(points("huizenblok", "sv").is_empty(), "the pack removed");
    let before = inputs.len();
    inputs.dedup();
    assert_eq!(inputs.len(), before, "each change is seen");
}

/// The pack of another region of a language serves it, that of another script does not.
#[test]
fn a_tag_with_a_region_or_a_script_finds_its_pack() {
    if !in_own_process("pack_hyphenation::a_tag_with_a_region_or_a_script_finds_its_pack") {
        return;
    }
    let _turn = serial();
    let packs = Packs::new("tags");
    packs.install("de", Some("silb1en"));
    packs.install("pt-br", Some("comp1utador"));
    packs.install("sr", Some("be1o1grad"));
    assert_eq!(points("Silben", "de-CH"), [4]);
    for language in ["pt", "pt_BR", "pt-PT"] {
        assert_eq!(points("computador", language), [4], "{language}");
    }
    assert!(points("beograd", "sr-Latn").is_empty(), "the pack for sr is for Cyrillic");
    packs.install("sr-latn", Some("be1o1grad"));
    assert_eq!(points("beograd", "sr-Latn-RS"), [2, 3]);
    // craft-proof breaks Kashmiri and Sanskrit between aksharas in Devanagari only. In Arabic
    // letters, which `ks` stands for, and in Latin ones they break at a pack's points.
    let kashmiri = "\u{0628}\u{0627}\u{0632}\u{0627}\u{0631}";
    for (language, word, patterns) in [("ks", kashmiri, "\u{0628}\u{0627}1\u{0632}\u{0627}\u{0631}"), ("sa-Latn", "dharma", "dh1arma")] {
        assert!(points(word, language).is_empty(), "{language}: no pack");
        packs.install(&language.to_ascii_lowercase(), Some(patterns));
        assert_eq!(points(word, language), [2], "{language}: with a pack");
    }
}

/// With a pack for the region and one for the language installed, type in the region breaks at its own
/// pack's points, and type without a region or in another one at the language's.
#[test]
fn a_regions_own_pack_comes_before_the_languages() {
    if !in_own_process("pack_hyphenation::a_regions_own_pack_comes_before_the_languages") {
        return;
    }
    let _turn = serial();
    let packs = Packs::new("regions");
    for language in ["tr-CY", "tr_TR"] {
        assert_eq!(points("öğrenci", language), [2, 5], "{language}: the rules, with no pack");
    }
    for (language, region, elsewhere, word, patterns, by_language, regional, by_region) in [
        ("tr", "tr-CY", "tr-TR", "kardeş", "ka1rdeş", [2], "kard1eş", [4]),
        ("de", "de-AT", "de-DE", "silben", "si1lben", [2], "silb1en", [4]),
        ("pt", "pt_BR", "pt-PT", "computador", "co1mputador", [2], "comp1utador", [4]),
        ("hr", "hr-BA", "hr-HR", "planina", "pl1anina", [2], "plan1ina", [4]),
    ] {
        packs.install(language, Some(patterns));
        packs.install(&region.to_ascii_lowercase().replace('_', "-"), Some(regional));
        assert_eq!(points(word, region), by_region, "{region}: its own pack");
        for tag in [language, elsewhere] {
            assert_eq!(points(word, tag), by_language, "{tag}: the language's pack");
        }
    }
    // Letters the region's pack doesn't know.
    assert_eq!(points("öğrenci", "tr-CY"), [2, 5], "no pack knows them: the rules");
    packs.install("tr", Some("öğr1enci"));
    assert_eq!(points("öğrenci", "tr-CY"), [3], "the pack for tr knows them");
    packs.install("sv", Some("hui1zen1blok"));
    packs.install("sv-fi", Some("fi1ets"));
    assert_eq!(points("fiets", "sv-FI"), [2], "sv-FI: its own pack");
    for tag in ["sv-FI", "sv-FI-fonipa"] {
        assert_eq!(points("huizenblok", tag), [3, 6], "{tag}: the pack for sv knows its letters");
    }
}

/// Languages with break points bundled in VectorCraft, and those that craft-proof breaks between
/// aksharas, keep their break points with a pack's patterns installed.
#[test]
fn bundled_and_akshara_languages_do_not_read_a_packs_patterns() {
    if !in_own_process("pack_hyphenation::bundled_and_akshara_languages_do_not_read_a_packs_patterns") {
        return;
    }
    let _turn = serial();
    let packs = Packs::new("bundled");
    let (aksharas, one_break) = ("किकिकिकि", "कि1किकिकि");
    for (language, word, own, patterns) in [
        ("hi", aksharas, vec![2, 4, 6], one_break),
        ("kok", aksharas, vec![2, 4, 6], one_break),
        ("sa", aksharas, vec![2, 4, 6], one_break),
        ("ks-deva", aksharas, vec![2, 4, 6], one_break),
        ("nl", "boekhandel", vec![4, 7], "boekha1ndel"),
        ("fr", "typographie", vec![2, 4, 7], "typogr1aphie"),
        ("sk", "počítač", vec![2, 4], "počít1ač"),
        ("el", "άνθρωπος", vec![2, 5], "άνθ1ρωπος"),
        ("uk", "словник", vec![4], "сло1вник"),
    ] {
        assert_eq!(points(word, language), own, "{language}: no pack");
        packs.install(language, Some(patterns));
        assert_eq!(points(word, language), own, "{language}: with a pack");
    }
}

/// In a language broken between aksharas, a word that a pack lists as an exception breaks only where
/// the pack marks it, and never inside an akshara. The Preferences exceptions come before it, and a
/// region's own pack before the language's.
#[test]
fn a_packs_exception_words_come_before_the_akshara_rules() {
    if !in_own_process("pack_hyphenation::a_packs_exception_words_come_before_the_akshara_rules") {
        return;
    }
    let _turn = serial();
    let packs = Packs::new("aksharas");
    let (listed, inside, other) = ("किकिकिकि", "किकिकि", "नेपाली");
    let lists = |exceptions: &str| format!("\\hyphenation{{{exceptions}}}\nक1ख\n");
    for (language, region) in [("sa", "sa-IN"), ("ne", "ne_NP")] {
        for tag in [language, region] {
            assert_eq!(points(listed, tag), [2, 4, 6], "{tag}: no pack");
        }
        packs.install(language, Some(&lists("किकि-किकि\nक-िकिकि")));
        for tag in [language, region] {
            assert_eq!(points(listed, tag), [4], "{tag}: the pack's exception");
            assert!(points(inside, tag).is_empty(), "{tag}: a mark inside an akshara");
            assert_eq!(points(other, tag), [2, 4], "{tag}: a word the pack doesn't list");
        }
        let regional = region.to_ascii_lowercase().replace('_', "-");
        packs.install(&regional, Some(&lists("किकिकि-कि")));
        assert_eq!(points(listed, region), [6], "{region}: its own pack");
        assert_eq!(points(listed, language), [4], "{language}: the language's pack");
        set_hyphenation_exceptions("कि-किकिकि");
        assert_eq!(points(listed, language), [2], "{language}: the Preferences exception");
        set_hyphenation_exceptions("");
        packs.remove(language);
        assert_eq!(points(inside, language), [2, 4], "{language}: the pack removed");
        assert_eq!(points(listed, language), [6], "{language}: the pack of the region serves the language");
        packs.remove(&regional);
        assert_eq!(points(listed, language), [2, 4, 6], "{language}: both packs removed");
    }
    // A pattern file with exceptions and no pattern isn't read.
    packs.install("sa", Some("\\hyphenation{किकि-किकि}\n"));
    assert_eq!(points(listed, "sa"), [2, 4, 6], "a file without patterns");
    packs.remove("sa");
    // Qa as one letter, which normalization writes as two.
    let qa = "\u{958}ि\u{958}ि\u{958}ि";
    assert_eq!(points(qa, "sa"), [2, 4], "no pack");
    packs.install("sa-in", Some(&lists("किकिकि-कि")));
    packs.install("sa", Some(&lists("\u{958}ि\u{958}ि-\u{958}ि")));
    for tag in ["sa", "sa-IN"] {
        assert_eq!(points(qa, tag), [4], "{tag}: the pack's exception, which the region's pack doesn't list");
    }
    // A consonant whose virama a non-joiner shows starts no line by the rules, but where the pack marks it.
    let dead = "श्रीमान्\u{200c}को";
    assert_eq!(points(dead, "sa"), [4], "a word the pack doesn't list");
    packs.install("sa", Some(&lists("श्रीमा-न्\u{200c}को")));
    assert_eq!(points(dead, "sa"), [6], "the pack marks the break");
}

/// A tag that names its language's default script reads the pack for that script, then the packs
/// without a script. A tag in another script never reads those.
#[test]
fn a_tag_with_the_default_script_goes_on_to_the_packs_without_one() {
    if !in_own_process("pack_hyphenation::a_tag_with_the_default_script_goes_on_to_the_packs_without_one") {
        return;
    }
    let _turn = serial();
    let packs = Packs::new("scripts");
    let (listed, inside) = ("किकिकिकि", "किकिकि");
    let lists = |exceptions: &str| format!("\\hyphenation{{{exceptions}}}\nक1ख\n");
    packs.install("sa", Some(&lists("किकि-किकि")));
    packs.install("sa-deva", Some(&lists(inside)));
    for tag in ["sa-Deva", "sa-Deva-IN"] {
        assert!(points(inside, tag).is_empty(), "{tag}: an exception of the pack for the script");
        assert_eq!(points(listed, tag), [4], "{tag}: an exception of the pack without the script");
    }
    packs.install("sa-in", Some(&lists("किकिकि-कि")));
    assert_eq!(points(listed, "sa-Deva-IN"), [6], "the region's pack comes before the language's");
    assert_eq!(points(listed, "sa-Deva"), [4], "no region");
    // Kashmiri without a script is written in Arabic letters.
    packs.install("ks", Some(&lists("किकि-किकि")));
    packs.install("ks-deva", Some(&lists(inside)));
    assert!(points(inside, "ks-Deva").is_empty(), "its own pack");
    assert_eq!(points(listed, "ks-Deva"), [2, 4, 6], "the pack for ks is not read");
    // The script comes after an extended language.
    packs.install("kok", Some(&lists("किकि-किकि")));
    packs.install("kok-gom-deva", Some(&lists(inside)));
    for tag in ["kok-gom-Deva", "kok-gom-Deva-IN"] {
        assert!(points(inside, tag).is_empty(), "{tag}: an exception of the pack for the script");
        assert_eq!(points(listed, tag), [4], "{tag}: an exception of the pack without the script");
    }
    // Serbian breaks at a pack's patterns: letters that the first pack doesn't know go on to the next.
    packs.install("sr-cyrl", Some("бе1оград"));
    packs.install("sr", Some("нови1сад"));
    for tag in ["sr-Cyrl", "sr-Cyrl-RS"] {
        assert_eq!(points("београд", tag), [2], "{tag}: the pack for the script");
        assert_eq!(points("новисад", tag), [4], "{tag}: the pack without the script");
    }
    assert!(points("новисад", "sr-Latn").is_empty(), "another script");
}

/// The paragraph's limits, the exceptions and the rule for capitals apply to a pack's points, and
/// the letters on each side of an apostrophe break by themselves.
#[test]
fn limits_exceptions_and_apostrophes_apply_to_a_packs_points() {
    if !in_own_process("pack_hyphenation::limits_exceptions_and_apostrophes_apply_to_a_packs_points") {
        return;
    }
    let _turn = serial();
    let packs = Packs::new("limits");
    packs.install("sv", Some("h1ui1zenblo1k"));
    packs.install("ca", Some("é1co1le"));
    let limited = |options: &HyphenationOptions| hyphen_points_for_language("huizenblok", options, Some("sv"));
    let default = HyphenationOptions::default();
    assert_eq!(points("huizenblok", "sv"), [1, 3, 9]);
    assert_eq!(limited(&default), [3], "three letters on each side");
    assert!(limited(&HyphenationOptions { words_longer_than: 10, ..default.clone() }).is_empty());
    assert!(points("HUIZENBLOK", "sv").is_empty(), "all capitals");
    for word in ["l'école", "l’école"] {
        assert_eq!(points(word, "ca"), [3, 5], "{word}");
    }
    packs.install("it", Some("uni1ver1sità"));
    packs.install("ru", Some("арт1аньян"));
    for word in ["dell'università", "dell’università"] {
        assert_eq!(points(word, "it"), [8, 11], "{word}");
    }
    assert_eq!(points("д’артаньян", "ru"), [5]);
    for word in ["L’ÉCOLE", "l’ÉCOLE"] {
        assert!(points(word, "ca").is_empty(), "{word}: all capitals");
    }
    assert_eq!(points("l’École", "ca"), [3, 5]);
    let lowercase = HyphenationOptions { words_longer_than: 0, after_first: 1, before_last: 1, capitalized: false, ..Default::default() };
    assert!(hyphen_points_for_language("l’École", &lowercase, Some("ca")).is_empty(), "a capitalized word");
    assert_eq!(hyphen_points_for_language("l’école", &lowercase, Some("ca")), [3, 5]);
    set_hyphenation_exceptions("huizen-blok, école");
    assert_eq!(limited(&default), [6], "the exception's own break");
    for word in ["école", "l’école"] {
        assert!(points(word, "ca").is_empty(), "{word}: an exception that never breaks");
    }
}

/// Area type breaks a line at a pack's point.
#[cfg(feature = "bundled-fonts")]
#[test]
fn a_line_breaks_at_a_packs_point() {
    if !in_own_process("pack_hyphenation::a_line_breaks_at_a_packs_point") {
        return;
    }
    use craft_geom::PathData;
    use kurbo::{Affine, Point, Rect, Shape};
    use vectorcraft_doc::{CharStyle, Composer, Justify, TextKind};
    use vectorcraft_text::{FontDb, TextObject, layout};

    let _turn = serial();
    let packs = Packs::new("lines");
    let db = FontDb::with_font_dirs(vec![]);
    let type_of = |text: &str| TextObject::point(Point::ZERO, text, CharStyle { size: 12.0, language: Some("sv".into()), ..CharStyle::default() });
    let width = |text: &str| layout(&db, &type_of(text)).glyphs.iter().map(|g| g.advance).sum::<f64>();
    let text = "Het huizenblok";
    let frame = width("Het huizen-").max(width("huizenblok")) + 1.0;
    assert!(frame < width(text), "the text needs two lines");
    let mut t = type_of(text);
    t.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, frame, 400.0).to_path(0.1)) };
    t.xf = Affine::IDENTITY;
    t.para.justify = Justify::Left;
    t.para.hyphenate = true;
    t.para.composer = Composer::SingleLine;
    let lines = || layout(&db, &t).lines.iter().map(|l| text[l.start..l.end].trim_end().to_string()).collect::<Vec<_>>();
    assert_eq!(lines(), ["Het", "huizenblok"], "no pack");
    packs.install("sv", Some("hui1zen1blok"));
    assert_eq!(lines(), ["Het huizen", "blok"]);
    packs.remove("sv");
    assert_eq!(lines(), ["Het", "huizenblok"], "the pack removed");
}
