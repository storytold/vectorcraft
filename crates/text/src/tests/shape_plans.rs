//! The shaping plans a face keeps: text shaped with a kept plan is laid out as text shaped with a
//! plan of its own, and text in one style makes one plan however many objects hold it.

use craft::font_catalog::{RunDirection, RunFeature, RunInput};
use kurbo::Point;
use skrifa::MetadataProvider;
use vectorcraft_doc::{CharStyle, TextObject, TextRun};

use crate::test_fonts::{VARIABLE_FAMILY, limited_font, variable_font, with_tables};
use crate::*;

/// A database of the bundled fonts and the test variable font, whose faces hold no plans yet.
fn db() -> FontDb {
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(variable_font().expect("the test font builds"));
    db
}

fn style() -> CharStyle {
    CharStyle { size: 100.0, ..CharStyle::default() }
}

fn point(text: &str, style: CharStyle) -> TextObject {
    TextObject::point(Point::ZERO, text, style)
}

/// What a layout draws and where: every glyph (its font's id, which differs between databases,
/// aside), the bounds and the baselines.
fn drawn(l: &TextLayout) -> Vec<String> {
    let glyph = |g: &PositionedGlyph| {
        format!(
            "{} {} {} {} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
            g.gid,
            g.byte,
            g.len,
            g.line,
            g.xf,
            g.origin,
            g.advance,
            g.width,
            g.width_start,
            g.angle,
            g.outline.elements()
        )
    };
    let mut all: Vec<String> = l.glyphs.iter().map(glyph).collect();
    all.push(format!("{:?} {:?}", l.bounds, l.baselines()));
    all
}

/// Text objects whose shaping differs in script, direction, language, features and face.
fn cases() -> Vec<(&'static str, TextObject)> {
    let mut mixed = point("AVAV", style());
    let manual = CharStyle { kerning: Some(0.0), ..style() };
    mixed.runs =
        vec![TextRun { text: "AV".into(), style: style(), inline: None }, TextRun { text: "AV".into(), style: manual.clone(), inline: None }];
    let mut vertical = point("AB\u{65e5}\u{672c}", style());
    vertical.vertical = true;
    let variable = |name: &str| CharStyle { font_family: VARIABLE_FAMILY.into(), font_style: name.into(), ..style() };
    vec![
        ("Latin", point("AVATAR office", style())),
        ("other Latin in the same style", point("To Wa fi", style())),
        ("digits and punctuation, no script", point("123 ... 456", style())),
        ("Turkish", point("fi office", CharStyle { language: Some("tr".into()), ..style() })),
        ("kerning off", point("AVAV", manual)),
        ("kerning off in the second run", mixed),
        ("optical kerning", point("AVAV", CharStyle { optical_kerning: true, ..style() })),
        ("small capitals", point("Small Caps", CharStyle { small_caps: Some(70.0), ..style() })),
        ("Arabic", point("\u{645}\u{631}\u{62d}\u{628}\u{627}", style())),
        ("Hebrew", point("\u{5e9}\u{5dc}\u{5d5}\u{5dd}", style())),
        ("vertical", vertical),
        ("variable, Regular", point("AVA", variable("Regular"))),
        ("variable, Bold", point("AVA", variable("Bold"))),
    ]
}

#[test]
fn text_shaped_with_a_kept_plan_is_laid_out_as_with_a_plan_of_its_own() {
    let shared = db();
    // Each object shapes with plans the others left, in both orders.
    for (_, t) in cases().iter().chain(cases().iter().rev()) {
        layout(&shared, t);
    }
    for (name, t) in cases() {
        assert_eq!(drawn(&layout(&shared, &t)), drawn(&layout(&db(), &t)), "{name}");
    }
    // The cases tell plans apart: with the font's kerning off, the pair is spaced differently.
    let kerned = layout(&shared, &point("AV", style()));
    let unkerned = layout(&shared, &point("AV", CharStyle { kerning: Some(0.0), ..style() }));
    assert_ne!(kerned.glyphs[0].advance, unkerned.glyphs[0].advance);
}

#[test]
fn objects_in_one_style_share_one_plan() {
    let db = db();
    let face = db.style_face(&style()).unwrap();
    assert_eq!(face.plans_kept(), 0);
    for i in 0..100 {
        layout(&db, &point(&format!("Ab{i}"), style()));
    }
    assert_eq!(face.plans_kept(), 1, "one plan for 100 objects");
    layout(&db, &point("Ab", CharStyle { language: Some("tr".into()), ..style() }));
    assert_eq!(face.plans_kept(), 2, "another language has another plan");
}

#[test]
fn a_face_keeps_a_limited_number_of_plans() {
    let db = db();
    let face = db.style_face(&style()).unwrap();
    let languages: Vec<String> = ('a'..='z').flat_map(|a| ['a', 'b'].map(|b| format!("{a}{b}"))).collect();
    let text = |language: &str| point("Ab fi", CharStyle { language: Some(language.into()), ..style() });
    for language in &languages {
        layout(&db, &text(language));
    }
    assert!((1..languages.len()).contains(&face.plans_kept()), "{} plans kept", face.plans_kept());
    // One the face no longer holds is made again, and one it holds is used again.
    for language in [&languages[0], &languages[languages.len() - 1]] {
        assert_eq!(drawn(&layout(&db, &text(language))), drawn(&layout(&self::db(), &text(language))), "{language}");
    }
}

/// A kept plan applies the ranges of the features the text is shaped with, not those of the text
/// it was made for: a plan tells only whether a feature covers all of the text.
#[test]
fn a_kept_plan_takes_the_ranges_of_the_features_it_shapes_with() {
    let db = db();
    let face = db.style_face(&style()).unwrap();
    let shape = |face: &FontFace, from: usize| {
        let input = RunInput {
            text: "AVAVAV",
            source_start: 0,
            pre_context: "",
            post_context: "",
            direction: RunDirection::LeftToRight,
            language: None,
            features: &[RunFeature::new(*b"kern", 0).over(from..usize::MAX)],
            character_clusters: false,
            uppercase: false,
        };
        face.shape_run(&input, |c| c).unwrap()
    };
    let mut seen = vec![];
    for from in [1, 3] {
        let kept = shape(&face, from);
        // A face of a new database holds no plans yet.
        let own = shape(&self::db().style_face(&style()).unwrap(), from);
        assert_eq!(kept, own, "kerning off from {from}");
        seen.push(kept);
    }
    assert_eq!(face.plans_kept(), 1, "the two ranges share a plan");
    assert_ne!(seen[0], seen[1], "the two ranges space the text differently");
}

/// A font of a, b and ( whose `ccmp` feature puts two a in the place of each one, `times` times.
fn doubling_font(times: u16) -> Vec<u8> {
    use write_fonts::tables::gsub::{Gsub, MultipleSubstFormat1, Sequence, SubstitutionLookup, SubstitutionLookupList};
    use write_fonts::tables::layout::{CoverageFormat1, Feature, FeatureList, FeatureRecord, LangSys, Lookup, Script, ScriptList, ScriptRecord};
    use write_fonts::types::{GlyphId16, Tag};

    let font = limited_font("Doubling Test", "DoublingTest-Regular", "ab(").expect("the test font builds");
    let charmap = skrifa::FontRef::new(&font).unwrap().charmap();
    let a = GlyphId16::new(u16::try_from(charmap.map('a').unwrap().to_u32()).unwrap());
    let double = || MultipleSubstFormat1::new(CoverageFormat1::new(vec![a]).into(), vec![Sequence::new(vec![a, a])]);
    let lookups = (0..times).map(|_| SubstitutionLookup::Multiple(Lookup::new(Default::default(), vec![double().into()]))).collect();
    let features = FeatureList::new(vec![FeatureRecord::new(Tag::new(b"ccmp"), Feature::new(None, (0..times).collect()))]);
    let scripts = ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), Script::new(Some(LangSys::new(vec![0])), vec![]))]);
    let gsub = write_fonts::dump_table(&Gsub::new(scripts, features, SubstitutionLookupList::new(lookups))).unwrap();
    with_tables(&font, &[(b"GSUB", Some(gsub))]).expect("the test font builds")
}

/// The shaper gives up on a run that grows past its limit. The text then has the glyph of each
/// character, as in a font without layout tables. Right to left, a bracket has the glyph of the one
/// that mirrors it on both sides of the limit, here the only one of the pair in the font.
#[test]
fn text_past_the_limits_of_the_shaper_keeps_its_letters() {
    let right_to_left = "\u{202E}a)";
    for (times, typed, drawn) in [(3, "ab", "aaaaaaaab"), (17, "ab", "ab"), (3, right_to_left, "aaaaaaaa("), (17, right_to_left, "a(")] {
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(doubling_font(times)), 1);
        let face = db.face("Doubling Test", "Regular").unwrap();
        let text = point(typed, CharStyle { font_family: "Doubling Test".into(), ..style() });
        // In the order of the text, without the character that sets its direction.
        let first = typed.find('a').unwrap();
        let mut glyphs: Vec<_> = layout(&db, &text).glyphs.iter().filter(|g| g.byte >= first).map(|g| (g.byte, g.gid)).collect();
        glyphs.sort_by_key(|&(byte, _)| byte);
        let glyphs: Vec<u32> = glyphs.into_iter().map(|(_, gid)| gid).collect();
        let expected: Vec<u32> = drawn.chars().map(|c| face.glyph_for(c)).collect();
        assert!(!expected.contains(&0), "the font has each glyph of {drawn}");
        assert_eq!(glyphs, expected, "{typed:?}, {times} doublings");
    }
}
