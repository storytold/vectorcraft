use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};

use crate::Session;

include!("../../../../engine/src/tests/support/cmd/compositefonts/tests.rs");

fn names(s: &Session) -> Vec<String> {
    s.doc().unwrap().doc.composite_fonts.iter().map(|f| f.name.clone()).collect()
}

fn steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Inline and encoded files share the same raw byte limit; rejection changes no fonts or history.
#[test]
fn import_file_byte_boundaries_preserve_the_document_on_refusal() {
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("Existing")]})).unwrap();
    let before = steps(&s);
    let large = " ".repeat(super::MAX_FILE_BYTES + 1);
    for params in [json!({"data": large}), json!({"dataBase64": vectorcraft_format::base64_encode(large.as_bytes())})] {
        let error = s.execute("type.compositeFonts.import", &params).unwrap_err();
        assert!(error.to_string().contains("the file is larger than 4 MB"), "{error}");
        assert_eq!(names(&s), ["Existing"]);
        assert_eq!(steps(&s), before);
    }
    let mut exact = json!({"compositeFonts": [font("Imported")]}).to_string();
    exact.extend(std::iter::repeat_n(' ', super::MAX_FILE_BYTES - exact.len()));
    let imported = s.execute("type.compositeFonts.import", &json!({"data": exact, "apply": false})).unwrap();
    assert_eq!(imported["fonts"][0]["name"], "Imported");
    assert_eq!(names(&s), ["Existing"]);
    assert_eq!(steps(&s), before);
}

/// A scratch folder of the test's own.
fn folder(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("vectorcraft-composite-fonts-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Composite Fonts' OK replaces the document's composite fonts as one undo step (none when nothing
/// changes); parts left out copy the Kanji part; they are saved with the document and undone with
/// it.
#[test]
fn composite_fonts_are_set_as_one_undo_step_and_saved() {
    let mut s = session();
    let before = steps(&s);
    let r = s.execute("type.compositeFonts.set", &json!({"fonts": [font(" CF Saved A "), font("CF Saved B")]})).unwrap();
    assert_eq!(r["fonts"][0]["name"], "CF Saved A");
    assert_eq!(names(&s), ["CF Saved A", "CF Saved B"]);
    assert_eq!(steps(&s), before + 1);
    let f = &s.doc().unwrap().doc.composite_fonts[0];
    assert_eq!((f.parts.kana.font.as_str(), f.parts.roman.size, f.parts.numerals.h_scale), ("Source Sans 3", 50.0, 80.0));
    // The same fonts again change nothing.
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Saved A"), font("CF Saved B")]})).unwrap();
    assert_eq!(steps(&s), before + 1);
    let listed = s.execute("type.compositeFonts.list", &json!({})).unwrap();
    assert_eq!(listed["fonts"].as_array().map(Vec::len), Some(2));
    // They travel with the file.
    let back = vectorcraft_format::load(&vectorcraft_format::save_file(&s.doc().unwrap().doc)).unwrap();
    assert_eq!(*back.composite_fonts, *s.doc().unwrap().doc.composite_fonts);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(names(&s).is_empty());
}

/// Bad fonts are refused with an error and no undo step: a name that is empty, shared (in any
/// case) or an installed font's; a part set in a composite font; an unknown class or key; a value
/// out of range, of the wrong type, or on a class that can't take it; no Kanji part.
#[test]
fn bad_composite_fonts_are_refused() {
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Refused Base")]})).unwrap();
    let before = steps(&s);
    let with = |f: &dyn Fn(&mut Value)| {
        let mut v = font("CF Refused");
        f(&mut v);
        json!({"fonts": [v]})
    };
    for bad in [
        json!({}),
        json!({"fonts": "CF"}),
        json!({"fonts": [font("  ")]}),
        json!({"fonts": [font("CF Twice"), font("cf twice")]}),
        json!({"fonts": [font("Source Sans 3")]}),
        json!({"fonts": [font("Tab\tName")]}),
        with(&|v| v["parts"]["roman"]["font"] = json!("CF Refused Base")),
        with(&|v| v["parts"]["roman"]["font"] = json!("CF Refused")),
        with(&|v| v["parts"]["hangul"] = json!({"font": "Inter"})),
        with(&|v| v["parts"]["Roman"] = json!({"font": "Inter"})),
        with(&|v| v["parts"]["roman"]["width"] = json!(3)),
        with(&|v| v["parts"]["roman"]["size"] = json!(5)),
        with(&|v| v["parts"]["roman"]["size"] = json!("50")),
        with(&|v| v["parts"]["roman"]["baseline"] = json!(-120)),
        with(&|v| v["parts"]["kanji"]["hScale"] = json!(90)),
        with(&|v| v["parts"]["punctuation"] = json!({"font": "Inter", "vScale": 90})),
        with(&|v| v["parts"]["roman"]["scaleAtCenter"] = json!(true)),
        with(&|v| v["parts"]["kana"] = json!({"font": "Inter", "scaleAtCenter": "yes"})),
        with(&|v| v["parts"]["roman"]["font"] = json!("")),
        with(&|v| v["extra"] = json!(1)),
        with(&|v| {
            v["parts"].as_object_mut().unwrap().remove("kanji");
        }),
    ] {
        assert!(s.execute("type.compositeFonts.set", &bad).is_err(), "accepted {bad}");
        assert_eq!(names(&s), ["CF Refused Base"]);
        assert_eq!(steps(&s), before);
    }
    // Kana scaled at the center is allowed.
    let ok = with(&|v| v["parts"]["kana"] = json!({"font": "Inter", "vScale": 80, "scaleAtCenter": true}));
    s.execute("type.compositeFonts.set", &ok).unwrap();
    assert_eq!(names(&s), ["CF Refused"]);
}

/// Type set in a composite font names it and is not missing; each class is drawn in its part's
/// font; changing the font measures the type again, and taking it out leaves the type naming it,
/// shown as missing.
#[test]
fn type_set_in_a_composite_font_follows_it() {
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Type")]})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab12", "size": 20})).unwrap()["id"].as_u64().unwrap();
    let r = s.execute("text.setStyle", &json!({"ids": [id], "font": "CF Type"})).unwrap();
    assert!(r.get("warning").is_none(), "{r}");
    let t = text(&s, id);
    assert_eq!(t.runs[0].style.font_family, "CF Type");
    let db = vectorcraft_text::FontDb::global();
    let face = |family: &str| db.face(family, "Regular").unwrap().id();
    let lay = vectorcraft_text::layout(db, &t);
    let fonts: Vec<u32> = lay.glyphs.iter().map(|g| g.font_id).collect();
    assert_eq!(fonts, [face("JetBrains Mono"), face("JetBrains Mono"), face("Inter"), face("Inter")]);
    let missing = |s: &mut Session| s.execute("text.fonts", &json!({})).unwrap().as_array().unwrap().iter().filter(|f| f["missing"] == true).count();
    assert_eq!(missing(&mut s), 0);
    // Roman at full size makes the type wider, measured again in the same step.
    let wide = t.cached_bounds.unwrap().width();
    let mut full = font("CF Type");
    full["parts"]["roman"]["size"] = json!(100);
    let before = steps(&s);
    s.execute("type.compositeFonts.set", &json!({"fonts": [full]})).unwrap();
    assert_eq!(steps(&s), before + 1);
    assert!(text(&s, id).cached_bounds.unwrap().width() > wide + 1.0);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!((text(&s, id).cached_bounds.unwrap().width() - wide).abs() < 1e-6);
    assert_eq!(db.composite_font("CF Type").unwrap().parts.roman.size, 50.0);
    // Taken out, the type keeps the name, now missing; undone, the font is back.
    s.execute("type.compositeFonts.set", &json!({"fonts": []})).unwrap();
    assert!(db.composite_font("CF Type").is_none());
    assert_eq!(text(&s, id).runs[0].style.font_family, "CF Type");
    assert_eq!(missing(&mut s), 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(db.composite_font("CF Type").is_some());
    assert_eq!(missing(&mut s), 0);
}

/// Type in a symbol's art is measured again too when the composite font it names changes.
#[test]
fn type_in_symbol_art_follows_its_composite_font() {
    fn width(s: &Session) -> f64 {
        fn find(n: &vectorcraft_doc::Node) -> Option<f64> {
            if let NodeKind::Text(t) = &n.kind {
                return t.cached_bounds.map(|b| b.width());
            }
            n.children().into_iter().flatten().find_map(|c| find(c))
        }
        s.doc().unwrap().doc.symbols.iter().find_map(|sym| find(&sym.art)).unwrap()
    }
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Symbol")]})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab12", "size": 20, "font": "CF Symbol"})).unwrap()["id"].as_u64().unwrap();
    s.execute("symbol.new", &json!({"name": "CF Mark", "ids": [id]})).unwrap();
    let narrow = width(&s);
    let mut full = font("CF Symbol");
    full["parts"]["roman"]["size"] = json!(100);
    s.execute("type.compositeFonts.set", &json!({"fonts": [full]})).unwrap();
    assert!(width(&s) > narrow + 1.0);
}

/// The font database forgets a composite font once no open document defines it: after the step
/// that added it is undone, and after its document closes.
#[test]
fn composite_fonts_no_document_defines_are_forgotten() {
    let db = vectorcraft_text::FontDb::global();
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Forgotten Undo")]})).unwrap();
    assert!(db.composite_font("CF Forgotten Undo").is_some());
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(db.composite_font("CF Forgotten Undo").is_none());
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(db.composite_font("CF Forgotten Undo").is_some());
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Forgotten Close")]})).unwrap();
    s.execute("file.close", &json!({})).unwrap();
    assert!(db.composite_font("CF Forgotten Close").is_none());
    assert!(db.composite_font("CF Forgotten Undo").is_some());
}

/// SVG and legacy `.ai` write type in a composite font as its outlines, since a reader can't find
/// the font by its name.
#[test]
fn exports_outline_type_in_a_composite_font() {
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Export")]})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab1", "size": 20, "font": "CF Export"})).unwrap();
    let svg = s.execute("document.export", &json!({"format": "svg"})).unwrap();
    let svg = String::from_utf8(vectorcraft_format::base64_decode(svg["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    assert!(!svg.contains("CF Export") && !svg.contains("<text") && svg.contains("<path"), "{svg}");
    let ai = vectorcraft_eps::export_legacy_ai(&s.doc().unwrap().doc, &vectorcraft_eps::LegacyAiOptions::default()).unwrap();
    assert!(!String::from_utf8_lossy(&ai.bytes).contains("CF Export"));
}

/// A document exported without a session (whose composite fonts the font database doesn't hold),
/// or while another document defines the name differently, still has its type in a composite font
/// written as outlines, drawn in its own definition's parts: SVG
/// writes the outlines the same type set in the part's font writes, PDF embeds the part's font, and
/// legacy `.ai` doesn't name the composite font.
#[test]
fn exports_draw_composite_fonts_of_a_document_without_a_session() {
    let mut s = session();
    let mono = json!({"name": "CF Standalone", "parts": {"kanji": {"font": "JetBrains Mono"}}});
    s.execute("type.compositeFonts.set", &json!({"fonts": [mono]})).unwrap();
    let id =
        s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab1", "size": 20, "font": "CF Standalone"})).unwrap()["id"].as_u64().unwrap();
    let doc = (*s.doc().unwrap().doc).clone();
    // The font database forgets the font; the copy of the document still defines it.
    s.execute("type.compositeFonts.set", &json!({"fonts": []})).unwrap();
    let db = vectorcraft_text::FontDb::global();
    assert!(db.composite_font("CF Standalone").is_none());
    let paths = |svg: &str| svg.split(" d=\"").skip(1).filter_map(|p| p.split('"').next().map(str::to_string)).collect::<Vec<_>>();
    let svg = vectorcraft_svg::export(&doc, &vectorcraft_svg::ExportOptions::default());
    assert!(!svg.contains("CF Standalone") && !svg.contains("<text"), "{svg}");
    s.execute("text.setStyle", &json!({"ids": [id], "font": "JetBrains Mono"})).unwrap();
    let plain = vectorcraft_svg::export(&s.doc().unwrap().doc, &vectorcraft_svg::ExportOptions { outline_text: true, ..Default::default() });
    assert!(!paths(&svg).is_empty());
    assert_eq!(paths(&svg), paths(&plain));
    let pdf = vectorcraft_pdf::export(&doc, &vectorcraft_pdf::PdfOptions::uncompressed()).unwrap();
    assert!(String::from_utf8_lossy(&pdf).contains("JetBrainsMono"));
    let ai = vectorcraft_eps::export_legacy_ai(&doc, &vectorcraft_eps::LegacyAiOptions::default()).unwrap();
    assert!(!String::from_utf8_lossy(&ai.bytes).contains("CF Standalone"));
    // The fonts lent for the exports are forgotten again.
    assert!(db.composite_font("CF Standalone").is_none());
    // With the front document defining the name differently, the exported document's own
    // definition draws its type, and the front document's is put back.
    let inter = json!({"name": "CF Standalone", "parts": {"kanji": {"font": "Inter"}}});
    s.execute("type.compositeFonts.set", &json!({"fonts": [inter]})).unwrap();
    let svg = vectorcraft_svg::export(&doc, &vectorcraft_svg::ExportOptions::default());
    assert_eq!(paths(&svg), paths(&plain));
    assert_eq!(db.composite_font("CF Standalone").unwrap().parts.kanji.font, "Inter");
}

/// Replace Font and Replace Missing Fonts set type in a composite font by the font's own name,
/// not its Kanji part's, and keep the type's style.
#[test]
fn replacing_a_font_with_a_composite_font_names_it() {
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Replace")]})).unwrap();
    let id =
        s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab12", "size": 20, "font": "Source Serif 4"})).unwrap()["id"].as_u64().unwrap();
    let r = s.execute("text.replaceFont", &json!({"from": {"family": "Source Serif 4"}, "to": {"family": "cf replace"}})).unwrap();
    assert_eq!(r["runs"], 1, "{r}");
    assert!(r.get("warning").is_none(), "{r}");
    let t = text(&s, id);
    assert_eq!((t.runs[0].style.font_family.as_str(), t.runs[0].style.font_style.as_str()), ("CF Replace", "Regular"));
    let gone = s
        .execute("text.create", &json!({"x": 10, "y": 90, "text": "Lost", "size": 20, "font": "No Such Font Family", "style": "Bold"}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let r = s.execute("addon.cleanup.replaceFonts", &json!({"font": "CF Replace"})).unwrap();
    assert_eq!((r["runs"].as_u64(), r["font"].as_str()), (Some(1), Some("CF Replace")), "{r}");
    let t = text(&s, gone);
    assert_eq!((t.runs[0].style.font_family.as_str(), t.runs[0].style.font_style.as_str()), ("CF Replace", "Bold"));
}

/// Replace Missing Fonts puts the new font in the part of a composite font that type or a Ruby reading
/// is drawn in when that part's font is missing, whichever part it is. The type stays in the composite
/// font, and the part keeps its size. A missing font that no type is drawn in stays as it is.
#[test]
fn replace_missing_fonts_changes_the_missing_parts_in_use() {
    use vectorcraft_doc::CharClass::{self, Kanji, Roman};
    const GONE: &str = "No Such Part Font";
    let missing = |s: &mut Session| s.execute("text.missingFonts", &json!({})).unwrap()["count"].as_u64();
    let part = |s: &Session, class: CharClass| {
        let part = s.doc().unwrap().doc.composite_fonts[0].parts.get(class).clone();
        (part.font, part.size)
    };
    for (lost, class, typed, reading) in [("roman", Roman, "漢Ab", ""), ("kanji", Kanji, "漢Ab", ""), ("roman", Roman, "漢字", "ab")] {
        let mut s = session();
        let mut f = font("CF Lost Part");
        f["parts"][lost] = json!({"font": GONE, "size": 50});
        s.execute("type.compositeFonts.set", &json!({"fonts": [f]})).unwrap();
        let other = part(&s, if class == Roman { Kanji } else { Roman });
        let create = json!({"x": 10, "y": 50, "text": typed, "size": 20, "font": "CF Lost Part"});
        let id = s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap();
        if !reading.is_empty() {
            s.execute("type.ruby", &json!({"ids": [id], "text": reading, "start": 0, "end": 3})).unwrap();
        }
        assert_eq!(missing(&mut s), Some(1), "CONTROL: {lost}");
        let before = steps(&s);
        let r = s.execute("addon.cleanup.replaceFonts", &json!({})).unwrap();
        assert_eq!((r["runs"].as_u64(), r["font"].as_str()), (Some(1), Some("Source Sans 3")), "{lost}: {r}");
        assert_eq!(steps(&s), before + 1, "{lost}");
        assert_eq!(missing(&mut s), Some(0), "{lost}");
        assert_eq!(text(&s, id).runs[0].style.font_family, "CF Lost Part", "{lost}");
        assert_eq!(part(&s, class), ("Source Sans 3".to_string(), 50.0), "{lost}");
        assert_eq!(part(&s, if class == Roman { Kanji } else { Roman }), other, "{lost}: the other part stays");
        let again = s.execute("addon.cleanup.replaceFonts", &json!({})).unwrap_err();
        assert_eq!(again.to_string(), "No fonts are missing");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(part(&s, class).0, GONE, "{lost}");
        assert_eq!(missing(&mut s), Some(1), "{lost}: Undo registers the font as it was");
    }
    // Only Roman type, drawn in an installed font, beside a missing Kanji part.
    let mut s = session();
    let mut f = font("CF Unused Part");
    f["parts"]["kanji"]["font"] = json!(GONE);
    f["parts"]["roman"]["font"] = json!("Inter");
    s.execute("type.compositeFonts.set", &json!({"fonts": [f]})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": "CF Unused Part"})).unwrap();
    let error = s.execute("addon.cleanup.replaceFonts", &json!({})).unwrap_err();
    assert_eq!(error.to_string(), "No fonts are missing");
    assert_eq!(part(&s, Kanji).0, GONE);
}

/// A missing custom set font is replaced when the set takes precedence over a character's class.
#[test]
fn replace_missing_fonts_changes_the_custom_set_that_draws_the_text() {
    let mut s = session();
    let mut f = font("CF Custom Cleanup");
    f["custom"] = json!([{"name": "Custom Latin", "characters": "A", "font": "No Such Custom Set Font", "size": 75, "baseline": -15}]);
    s.execute("type.compositeFonts.set", &json!({"fonts": [f]})).unwrap();
    let before = s.doc().unwrap().doc.composite_fonts[0].clone();
    let create = json!({"x": 10, "y": 50, "text": "A", "size": 20, "font": "CF Custom Cleanup"});
    let id = s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap();

    let r = s.execute("addon.cleanup.replaceFonts", &json!({})).unwrap();
    assert_eq!(r["runs"], 1, "{r}");
    let after = &s.doc().unwrap().doc.composite_fonts[0];
    let part = &after.custom[0].part;
    assert_eq!(part.font, "Source Sans 3");
    assert_eq!((part.size, part.baseline), (before.custom[0].part.size, before.custom[0].part.baseline));
    assert_eq!(after.parts.roman, before.parts.roman);
    assert_eq!(text(&s, id).runs[0].style.font_family, "CF Custom Cleanup");
}

/// A tab leader uses the tab's Roman part. The typed digits use the installed Numerals part.
#[test]
fn replace_missing_fonts_changes_the_part_that_draws_only_a_tab_leader() {
    use vectorcraft_doc::text::{TabAlign, TabStop};

    let mut s = session();
    let mut f = font("CF Leader");
    f["parts"]["roman"]["font"] = json!("No Such Leader Font");
    s.execute("type.compositeFonts.set", &json!({"fonts": [f]})).unwrap();
    let create = json!({"x": 10, "y": 50, "text": "1\t2", "size": 20, "font": "CF Leader"});
    let id = s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap();
    assert_eq!(s.execute("text.missingFonts", &json!({})).unwrap()["count"], 0);
    s.edit("Set tab leader", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(NodeId(id)).unwrap().kind else { panic!("the type") };
        t.para.tabs = vec![TabStop { position: 100.0, align: TabAlign::Left, leader: ".".into(), align_on: '.' }];
        Ok(())
    })
    .unwrap();
    let r = s.execute("addon.cleanup.replaceFonts", &json!({})).unwrap();
    assert_eq!(r["runs"], 1, "{r}");
    let part = &s.doc().unwrap().doc.composite_fonts[0].parts.roman;
    assert_eq!((part.font.as_str(), part.size), ("Source Sans 3", 50.0));
    assert_eq!(text(&s, id).runs[0].style.font_family, "CF Leader");
}

/// The number of a paragraph that holds a tab alone is drawn in the tab's Roman part. Without a number, the
/// paragraph draws nothing and no font is missing.
#[test]
fn replace_missing_fonts_changes_the_part_that_draws_only_a_list_marker() {
    use vectorcraft_doc::text::{NumberStyle, ParaList};

    let mut s = session();
    let mut f = font("CF Marker");
    f["parts"]["roman"]["font"] = json!("No Such Marker Font");
    s.execute("type.compositeFonts.set", &json!({"fonts": [f]})).unwrap();
    let create = json!({"x": 10, "y": 50, "text": "1", "size": 20, "font": "CF Marker"});
    let id = s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap();
    for numbered in [false, true] {
        s.edit("Set a tab alone", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(NodeId(id)).unwrap().kind else { panic!("the type") };
            t.runs[0].text = "\t".into();
            t.para.list = numbered.then(|| ParaList::numbered(NumberStyle::Arabic));
            Ok(())
        })
        .unwrap();
        let missing = s.execute("text.missingFonts", &json!({})).unwrap();
        assert_eq!(missing["count"], u64::from(numbered), "numbered: {numbered}: {missing}");
    }
    let r = s.execute("addon.cleanup.replaceFonts", &json!({})).unwrap();
    assert_eq!(r["runs"], 1, "{r}");
    let part = &s.doc().unwrap().doc.composite_fonts[0].parts.roman;
    assert_eq!((part.font.as_str(), part.size), ("Source Sans 3", 50.0));
    assert_eq!(text(&s, id).runs[0].style.font_family, "CF Marker");
}

/// Replace Missing Fonts makes selected type too wide for the canvas, so its edit is refused. The type, the
/// composite font, the undo history and the font database stay as they were.
#[test]
fn a_refused_replacement_takes_back_the_changed_composite_font() {
    const NAME: &str = "CF Refused Replacement";
    const LOST: &str = "No Such Refused Part";
    let mut s = session();
    let mut f = font(NAME);
    f["parts"]["roman"] = json!({"font": LOST, "size": 100});
    s.execute("type.compositeFonts.set", &json!({"fonts": [f]})).unwrap();
    // The fallback font draws this less than 300 pt wide, and the monospaced replacement wider.
    let create = json!({"x": crate::MAX_COORD - 300.0, "y": 50, "text": "iiiiiiii", "size": 100, "font": NAME});
    let id = s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap();
    let (type_before, steps_before) = (text(&s, id), steps(&s));
    let error = s.execute("addon.cleanup.replaceFonts", &json!({"font": "JetBrains Mono"})).unwrap_err().to_string();
    assert!(error.contains("exceed the canvas"), "{error}");
    assert_eq!(text(&s, id), type_before);
    assert_eq!(steps(&s), steps_before);
    assert_eq!(s.doc().unwrap().doc.composite_fonts[0].parts.roman.font, LOST);
    assert_eq!(vectorcraft_text::FontDb::global().composite_font(NAME).unwrap().parts.roman.font, LOST);
    let missing = s.execute("text.missingFonts", &json!({})).unwrap();
    assert_eq!((missing["count"].as_u64(), missing["fonts"][0]["family"].as_str()), (Some(1), Some(LOST)), "{missing}");
}

/// A missing family spelling can still resolve with another style when the two form a PostScript name.
#[test]
fn replace_missing_fonts_keeps_a_part_whose_style_resolves_a_shared_name() {
    const SPELLING: &str = "CF Split Alias";
    let db = vectorcraft_text::FontDb::global();
    db.add_font(vectorcraft_text::test_fonts::named_copy(true, ("CF Split Installed", "Bold", "1.0", "CFSplitAlias-Bold")).unwrap());
    let mut s = session();
    let mut f = font("CF Split Parts");
    f["parts"]["kanji"] = json!({"font": SPELLING, "style": "Bold"});
    f["parts"]["roman"]["font"] = json!(SPELLING);
    s.execute("type.compositeFonts.set", &json!({"fonts": [f]})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 50, "text": "漢Ab", "size": 20, "font": "CF Split Parts"})).unwrap();
    let r = s.execute("addon.cleanup.replaceFonts", &json!({})).unwrap();
    assert_eq!(r["runs"], 1, "{r}");
    let parts = &s.doc().unwrap().doc.composite_fonts[0].parts;
    assert_eq!((parts.kanji.font.as_str(), parts.kanji.style.as_str()), (SPELLING, "Bold"));
    assert_eq!(parts.roman.font, "Source Sans 3");
}

/// The active document supplies the font definition even when another session registered the same name last.
#[test]
fn replace_missing_fonts_uses_the_composite_font_of_its_own_session() {
    const NAME: &str = "CF Across Sessions";
    let mut first = session();
    let mut f = font(NAME);
    f["parts"]["roman"]["font"] = json!("No Such Session Part");
    first.execute("type.compositeFonts.set", &json!({"fonts": [f]})).unwrap();
    first.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": NAME})).unwrap();
    let mut second = session();
    second.execute("type.compositeFonts.set", &json!({"fonts": [font(NAME)]})).unwrap();
    assert_eq!(vectorcraft_text::FontDb::global().composite_font(NAME).unwrap().parts.roman.font, "JetBrains Mono");

    let r = first.execute("addon.cleanup.replaceFonts", &json!({})).unwrap();
    assert_eq!(r["runs"], 1, "{r}");
    assert_eq!(first.doc().unwrap().doc.composite_fonts[0].parts.roman.font, "Source Sans 3");
    assert_eq!(second.doc().unwrap().doc.composite_fonts[0].parts.roman.font, "JetBrains Mono");
}

/// Replace Font to an installed font takes the closest style that this font has, also when another session has
/// a composite font of the same name whose base font has other styles.
#[test]
fn replace_font_uses_the_installed_style_when_another_session_has_a_composite_font() {
    const NAME: &str = "CF Clash Replace";
    const BASE: &str = "CF Replace Base";
    let db = vectorcraft_text::FontDb::global();
    let face = vectorcraft_text::test_fonts::named_copy(true, (BASE, "Bold", "1.0", "CFReplaceBase-Bold")).unwrap();
    assert_eq!(db.add_font(face), 1);
    let mut first = session();
    let mut second = session();
    let mut f = font(NAME);
    f["parts"]["kanji"] = json!({"font": BASE, "style": "Bold"});
    second.execute("type.compositeFonts.set", &json!({"fonts": [f.clone()]})).unwrap();
    install(NAME);
    f["parts"]["roman"]["size"] = json!(75);
    second.execute("type.compositeFonts.set", &json!({"fonts": [f]})).unwrap();
    let create = json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": "Inter"});
    let id = first.execute("text.create", &create).unwrap()["id"].as_u64().unwrap();
    assert_eq!(db.face(NAME, "Regular").unwrap().style, "Bold");

    let change = json!({"from": {"family": "Inter"}, "to": {"family": NAME}});
    assert_eq!(first.execute("text.replaceFont", &change).unwrap()["runs"], 1);
    let after = text(&first, id);
    let style = &after.runs[0].style;
    assert_eq!((style.font_family.as_str(), style.font_style.as_str()), (NAME, "Regular"));
}

/// A part can't be set in a composite font, so a composite font as the new font sets the type itself.
/// Type already in that font can't change, and no undo step is recorded for it. The reply warns when the
/// new font lacks a part of the type too.
#[test]
fn replace_missing_fonts_with_a_composite_font_sets_the_type_of_missing_parts() {
    let mut s = session();
    let lost = |name: &str| {
        let mut f = font(name);
        f["parts"]["roman"]["font"] = json!("No Such Part Font");
        f
    };
    let mut with_style = lost("CF Lost Too");
    with_style["parts"]["kanji"]["style"] = json!("No Such Style");
    s.execute("type.compositeFonts.set", &json!({"fonts": [lost("CF Lost"), with_style, font("CF Whole")]})).unwrap();
    let create = json!({"x": 10, "y": 50, "text": "漢Ab", "size": 20, "font": "CF Lost"});
    let id = s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap();
    let before = steps(&s);
    let error = s.execute("addon.cleanup.replaceFonts", &json!({"font": "CF Lost"})).unwrap_err();
    assert_eq!(error.to_string(), "The missing fonts are parts of the replacement font");
    assert_eq!(steps(&s), before);
    let r = s.execute("addon.cleanup.replaceFonts", &json!({"font": "CF Lost Too"})).unwrap();
    let details = r["warningDetails"].as_array().unwrap();
    assert_eq!(details.len(), 2, "{r}");
    for name in ["No Such Part Font", "Source Sans 3 No Such Style"] {
        assert!(details.iter().any(|w| w.as_str().is_some_and(|w| w.contains(name))), "{r}");
        assert!(r["warning"].as_str().is_some_and(|w| w.contains(name)), "{r}");
    }
    let r = s.execute("addon.cleanup.replaceFonts", &json!({"font": "CF Whole"})).unwrap();
    assert_eq!((r["runs"].as_u64(), r["font"].as_str()), (Some(1), Some("CF Whole")), "{r}");
    assert!(r.get("warning").is_none(), "{r}");
    assert_eq!(text(&s, id).runs[0].style.font_family, "CF Whole");
    assert_eq!(s.doc().unwrap().doc.composite_fonts[0].parts.roman.font, "No Such Part Font");
}

/// The warning about the parts that the new composite font lacks also covers type that only a brush holds.
#[test]
fn replace_missing_fonts_warns_of_a_lost_part_that_draws_the_type_of_a_brush() {
    let mut s = session();
    let mut f = font("CF Brush Type");
    f["parts"]["roman"]["font"] = json!("No Such Brush Part");
    s.execute("type.compositeFonts.set", &json!({"fonts": [f]})).unwrap();
    let create = json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": "No Such Brush Font"});
    let id = s.execute("text.create", &create).unwrap()["id"].clone();
    s.execute("brush.new", &json!({"type": "scatter", "name": "Tags", "ids": [id]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [id]})).unwrap();
    let r = s.execute("addon.cleanup.replaceFonts", &json!({"font": "CF Brush Type"})).unwrap();
    assert_eq!(r["runs"], 1, "{r}");
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("No Such Brush Part")), "{r}");
}

/// The PostScript alias of an installed font hidden by a composite font is refused for both
/// ordinary type and type drawn in a missing composite font part.
#[test]
fn replace_missing_fonts_refuses_a_font_that_a_composite_font_hides() {
    let mut s = session();
    let mut lost = font("CF Hiding Lost");
    lost["parts"]["roman"]["font"] = json!("No Such Part Font");
    s.execute("type.compositeFonts.set", &json!({"fonts": [lost, font("CF Hiding")]})).unwrap();
    install("CF Hiding");
    for family in ["No Such Ordinary Font", "CF Hiding Lost"] {
        let create = json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": family});
        let id = s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap();
        let before = steps(&s);
        let error = s.execute("addon.cleanup.replaceFonts", &json!({"font": "CFHiding"})).unwrap_err();
        let crate::EngineError::BadParams { msg, .. } = error else { panic!("{error}") };
        assert_eq!(msg, "`CF Hiding` is also the name of a composite font of the document, which hides that font");
        assert_eq!(steps(&s), before);
        assert_eq!(text(&s, id).runs[0].style.font_family, family);
        assert_eq!(s.doc().unwrap().doc.composite_fonts[0].parts.roman.font, "No Such Part Font");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// Type that names a family is set in the document's composite font of that name. So the commands that store
/// the family's own name refuse the PostScript name of an installed font that a composite font hides, and
/// change nothing. Set Style keeps the name as given, and going from the composite font to the installed
/// font is a change of font.
#[test]
fn a_font_that_a_composite_font_hides_is_refused_by_its_postscript_name() {
    const NAME: &str = "CF Concealing";
    const POSTSCRIPT: &str = "CFConcealing";
    let mut s = session();
    let mut own = font(NAME);
    s.execute("type.compositeFonts.set", &json!({"fonts": [own]})).unwrap();
    install(NAME);
    // `install` takes the composite font out of the font database, and setting it again brings it back.
    own["parts"]["roman"]["size"] = json!(75);
    s.execute("type.compositeFonts.set", &json!({"fonts": [own]})).unwrap();
    assert_eq!(vectorcraft_text::FontDb::global().composite_font(NAME).unwrap().parts.roman.size, 75.0);
    let create = json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": "Inter"});
    let id = s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap();
    let before = steps(&s);
    for (command, params) in [
        ("text.replaceFont", json!({"from": {"family": "Inter"}, "to": {"family": POSTSCRIPT}})),
        ("text.compareFonts", json!({"id": id, "fonts": [{"font": "Source Sans 3"}, {"font": POSTSCRIPT}]})),
        ("text.keepFont", json!({"id": id, "font": POSTSCRIPT})),
        ("addon.type.fontSheet", json!({"families": [POSTSCRIPT]})),
    ] {
        let error = s.execute(command, &params).unwrap_err();
        let crate::EngineError::BadParams { msg, .. } = error else { panic!("{command}: {error}") };
        assert_eq!(msg, "`CF Concealing` is also the name of a composite font of the document, which hides that font", "{command}");
    }
    assert_eq!(steps(&s), before);
    assert_eq!(text(&s, id).runs[0].style.font_family, "Inter");
    for family in [NAME, POSTSCRIPT] {
        let r = s.execute("text.setStyle", &json!({"ids": [id], "font": family})).unwrap();
        assert_eq!(r["fontChanged"], true, "{family}: {r}");
        assert_eq!(text(&s, id).runs[0].style.font_family, family);
    }
}

/// A script sets no type and no style in an installed font that a composite font of their document hides:
/// assigning the font throws the message of the commands and changes nothing. The composite font itself, read
/// from type that names it, can be assigned, and a document without it takes the installed font and not the
/// composite font. The name of the composite font is that of its Kanji part's font also from a document behind,
/// and the name of a font that is not installed is its own.
#[test]
fn a_script_is_refused_a_font_that_a_composite_font_hides() {
    const NAME: &str = "CF Scripted";
    const POSTSCRIPT: &str = "CFScripted";
    let run = |s: &mut Session, source: &str| s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap()["log"].clone();
    // Assigns the installed font to `target` and logs the message when that throws.
    let assign = |target: &str| {
        format!(
            "var f = app.textFonts.getByName('{POSTSCRIPT}');\
             try {{ {target}.characterAttributes.textFont = f; vc.log('set'); }} catch (e) {{ vc.log(e.message); }}"
        )
    };
    let create = |s: &mut Session, y: u32, family: &str| {
        let p = json!({"x": 10, "y": y, "text": "Ab", "size": 20, "font": family});
        s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap()
    };
    let mut s = session();
    let mut own = font(NAME);
    s.execute("type.compositeFonts.set", &json!({"fonts": [own]})).unwrap();
    install(NAME);
    // `install` takes the composite font out of the font database, and setting it again brings it back.
    own["parts"]["roman"]["size"] = json!(75);
    s.execute("type.compositeFonts.set", &json!({"fonts": [own]})).unwrap();
    create(&mut s, 50, NAME);
    let original = create(&mut s, 90, "Inter");
    run(&mut s, "app.activeDocument.characterStyles.add('Mark');");
    let names = format!("var f = app.textFonts.getByName('{POSTSCRIPT}'); vc.log([f.family, f.style, f.name]);");
    assert_eq!(run(&mut s, &names), json!([[NAME, "Regular", POSTSCRIPT]]));

    let refused = json!([format!("textFont: {}", super::hidden_family_text(NAME))]);
    let before = steps(&s);
    for target in ["app.activeDocument.textFrames[0].textRange", "app.activeDocument.characterStyles.getByName('Mark')"] {
        assert_eq!(run(&mut s, &assign(target)), refused, "{target}");
    }
    assert_eq!(steps(&s), before);
    assert_eq!(text(&s, original).runs[0].style.font_family, "Inter");
    // The second run finds the type in the composite font already.
    for _ in 0..2 {
        run(
            &mut s,
            "var t = app.activeDocument.textFrames;\
             t[0].textRange.characterAttributes.textFont = t[1].textRange.characterAttributes.textFont;",
        );
        assert_eq!(steps(&s), before + 1);
        assert_eq!(text(&s, original).runs[0].style.font_family, NAME);
    }

    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    create(&mut s, 50, "CF Not Installed");
    let missing = "var f = app.activeDocument.textFrames[0].textRange.characterAttributes.textFont; vc.log([f.family, f.name]);";
    assert_eq!(run(&mut s, missing), json!([["CF Not Installed", "CFNotInstalled-Regular"]]));
    let id = create(&mut s, 90, "Inter");
    assert_eq!(run(&mut s, FONT_FROM_BEHIND), json!([[NAME, "SourceSans3-Regular"], not_in_document(NAME)]));
    assert_eq!(text(&s, id).runs[0].style.font_family, "Inter");
    assert_eq!(run(&mut s, &assign("app.documents[1].textFrames[0].textRange")), refused, "the document behind has the composite font");
    assert_eq!(run(&mut s, &assign("app.documents[0].textFrames[0].textRange")), json!(["set"]));
    assert_eq!(text(&s, id).runs[0].style.font_family, NAME);
    // The type is in the installed font of the name now, which is another font than the composite one. Setting the
    // installed font again changes nothing.
    let before = steps(&s);
    assert_eq!(run(&mut s, FONT_FROM_BEHIND), json!([[NAME, "SourceSans3-Regular"], not_in_document(NAME)]));
    assert_eq!(run(&mut s, &assign("app.documents[0].textFrames[0].textRange")), json!(["set"]));
    assert_eq!(steps(&s), before);

    // The composite font is that of the document only as long as the document has it.
    let gone = format!(
        "app.activeDocument = app.documents[1];\
         var attrs = app.activeDocument.textFrames[0].textRange.characterAttributes;\
         var f = attrs.textFont, before = f.name;\
         attrs.textFont = app.textFonts.getByName('Inter Regular');\
         vc.run('type.compositeFonts.set', {{fonts: []}}); vc.log([before, f.name]);\
         var fonts = app.textFonts, length = fonts.length;\
         vc.log(['{NAME} Regular' in fonts, fonts.length === length]);\
         var installed = fonts.getByName('{NAME} Regular');\
         vc.log([installed.family, installed.style, installed.name]); attrs.textFont = installed;"
    );
    assert_eq!(run(&mut s, &gone), json!([["SourceSans3-Regular", "CFScripted-Regular"], [true, true], [NAME, "Regular", POSTSCRIPT]]));
    let style = &text(&s, original).runs[0].style;
    assert_eq!(style.font_family, NAME);
    assert_eq!(style.font_style, "Regular");
}

/// Type whose run names no font of the file, but is drawn in one that the file carries, is not in the composite font
/// of the same name either: a script is refused its font for other type.
#[test]
fn a_script_is_refused_the_carried_font_that_draws_type() {
    use craft_geom::{Rect, Shape};
    use vectorcraft_doc::{FILE_FONT_MIME, FileFont, FileFonts, ImageBlob};
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

    // A composite font whose base font is installed draws the type itself, and the font from the file does not.
    for (name, base, by_file) in [("CF Carried Script", "No Such Base Font", true), ("CF Uncarried Script", "Source Sans 3", false)] {
        let mut s = session();
        let mut own = font(name);
        own["parts"]["kanji"]["font"] = json!(base);
        s.execute("type.compositeFonts.set", &json!({"fonts": [own]})).unwrap();
        let mut create = |y, family: &str| {
            let params = json!({"x": 10, "y": y, "text": "x", "size": 20, "font": family});
            s.execute("text.create", &params).unwrap()["id"].as_u64().unwrap()
        };
        let carried = create(50, name);
        create(90, "Inter");
        let info = FileFontInfo { family: name.into(), style: "Regular".into(), ..Default::default() };
        let glyph = FileGlyph { ch: 'x', outline: Rect::new(0.0, 0.0, 600.0, 700.0).to_path(0.1), advance: 700.0 };
        let blob = ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &[glyph]).unwrap());
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let fonts = doc.composite_fonts.clone();
        let Some(NodeKind::Text(t)) = doc.node_mut(NodeId(carried)).map(|n| &mut n.kind) else { panic!("expected text") };
        let style = t.runs[0].style.font_style.clone();
        t.file_fonts = Some(Box::new(FileFonts::new(vec![FileFont { family: name.into(), style, key: "carried".into() }], "x")));
        let db = vectorcraft_text::FontDb::global();
        assert!(db.bind_file_fonts(t, |_| Some(&blob)));
        let drawn_by_file = {
            let _fonts = db.lend_document_composite_fonts(&fonts);
            db.file_faces(t).first().is_some_and(Option::is_some)
        };
        assert_eq!(drawn_by_file, by_file, "{name}");
        assert_eq!(t.runs[0].style.file_font_id, None);

        // The document in front has no composite font, and the type is that of the document behind.
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let source = "var t = app.documents[1].textFrames, from = t[1].textRange.characterAttributes, f = from.textFont;\
                      var to = t[0].textRange.characterAttributes; from.textFont = f; vc.log('kept');\
                      try { to.textFont = f; vc.log('set'); } catch (e) { vc.log(e.message); } vc.log(to.textFont.family);";
        let log = s.execute("script.run", &json!({"name": "t.js", "source": source})).unwrap()["log"].clone();
        let refused = format!("textFont: {}", super::hidden_family_text(name));
        let expected = if by_file { json!(["kept", refused, "Inter"]) } else { json!(["kept", "set", name]) };
        assert_eq!(log, expected, "{name}");
    }
}

/// Type in a font that its file carries is not in the composite font of the same name. A script can set its font on
/// itself, which changes nothing, and is refused it for other type.
#[test]
fn a_script_can_keep_an_embedded_font_that_a_composite_font_hides() {
    const NAME: &str = "CF Embedded Script";
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(NAME)]})).unwrap();
    let mut create = |y, family: &str| {
        let params = json!({"x": 10, "y": y, "text": "Ab", "size": 20, "font": family});
        s.execute("text.create", &params).unwrap()["id"].as_u64().unwrap()
    };
    let embedded = create(50, NAME);
    let other = create(90, "Inter");
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::Text(t)) = doc.node_mut(NodeId(embedded)).map(|n| &mut n.kind) else { panic!("expected text") };
    t.runs[0].style.file_font_id = Some(u32::MAX);
    let original = text(&s, other).runs[0].style.clone();
    let before = steps(&s);
    let result = s
        .execute(
            "script.run",
            &json!({"name": "t.js", "source":
                "var t = app.activeDocument.textFrames;\
                 var from = t[1].textRange.characterAttributes, to = t[0].textRange.characterAttributes;\
                 var f = from.textFont; from.textFont = f; vc.log('kept');\
                 try { to.textFont = f; vc.log('set'); } catch (e) { vc.log(e.message); }"
            }),
        )
        .unwrap();
    assert_eq!(result["log"], json!(["kept", format!("textFont: {}", super::hidden_family_text(NAME))]));
    assert_eq!(steps(&s), before);
    let style = &text(&s, embedded).runs[0].style;
    assert_eq!(style.font_family, NAME);
    assert_eq!(style.file_font_id, Some(u32::MAX));
    assert_eq!(text(&s, other).runs[0].style, original);
}

/// Reads the font of the first type of the document behind, logs its family and name, and sets it in the first
/// type of the document in front. Logs the message when that throws.
const FONT_FROM_BEHIND: &str = "var f = app.documents[1].textFrames[0].textRange.characterAttributes.textFont; vc.log([f.family, f.name]);\
    try { app.documents[0].textFrames[0].textRange.characterAttributes.textFont = f; } catch (e) { vc.log(e.message); }";

/// The message of a script that sets the composite font `name` in a document without it, where another font has
/// the name.
fn not_in_document(name: &str) -> String {
    format!("textFont: `{name}` is a composite font that the document does not have, and another font has the same name")
}

/// A script is refused the composite font of one document for type of another one also when the font of that name
/// is not installed and a document uses it from a file of its own.
#[test]
fn a_script_is_refused_a_composite_font_with_the_name_of_a_documents_own_font() {
    const NAME: &str = "CF Scripted Beside";
    // The font that the document uses from its own file is in the fonts of the whole process.
    if !crate::tests::in_own_process("cmd::compositefonts::tests::a_script_is_refused_a_composite_font_with_the_name_of_a_documents_own_font") {
        return;
    }
    let create = |s: &mut Session, family: &str| {
        let p = json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": family});
        s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap()
    };
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(NAME)]})).unwrap();
    create(&mut s, NAME);
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let id = create(&mut s, "Inter");

    let dir = folder("beside");
    let path = dir.join("Beside.ttf");
    std::fs::write(&path, vectorcraft_text::test_fonts::named_copy(true, (NAME, "Regular", "1.0", "CFScriptedBeside")).unwrap()).unwrap();
    let db = vectorcraft_text::FontDb::global();
    // Open documents count their font users from 1.
    assert!(db.use_document_fonts(u64::MAX, db.read_unloaded_file(&path, u64::MAX).faces));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!db.has_installed_family(NAME));
    let log = s.execute("script.run", &json!({"source": FONT_FROM_BEHIND, "name": "t.js"})).unwrap()["log"].clone();
    assert_eq!(log, json!([[NAME, "SourceSans3-Regular"], not_in_document(NAME)]));
    assert_eq!(text(&s, id).runs[0].style.font_family, "Inter");
}

/// A script finds the installed font whose PostScript name it gives, also when a composite font hides that font.
/// A family and style that are no PostScript name give the composite font of the active document that has them.
/// The fonts that the script read before make no difference.
#[test]
fn a_script_finds_a_font_by_its_postscript_name_before_its_family_and_style() {
    const COMPOSITE: &str = "SourceSans3-Regular";
    const READ: &str = "app.activeDocument.textFrames[0].textRange.characterAttributes.textFont.name";
    const OWN: &str = "CFScriptedCollision-Regular";
    let by_name = |name: &str| format!("app.textFonts.getByName('{name}').name");
    for (family, postscript, expected) in [("CF Scripted Order", "CFScriptedOrder", COMPOSITE), ("CF Scripted Collision", OWN, OWN)] {
        let mut s = session();
        s.execute("type.compositeFonts.set", &json!({"fonts": [font(family)]})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": family})).unwrap();
        let copy = vectorcraft_text::test_fonts::named_copy(true, (family, "Regular", "1.0", postscript)).unwrap();
        vectorcraft_text::FontDb::global().add_font(copy);
        let installed = by_name(postscript);
        for before in [vec![READ], vec![installed.as_str()], vec![READ, installed.as_str()], vec![installed.as_str(), READ]] {
            let source = format!("vc.log([{}, {}]);", before.join(", "), by_name(&format!("{family} Regular")));
            let names: Vec<&str> = before.iter().map(|font| if *font == READ { COMPOSITE } else { postscript }).chain([expected]).collect();
            let log = s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap()["log"].clone();
            assert_eq!(log, json!([names]), "{source}");
        }
    }
}

/// A family and style give a script the composite font of the document that is active at the call, and the installed
/// font of the same name while a document without the composite font is active. It makes no difference which
/// document was active when the script first read the list of fonts. The composite font in that list can be assigned.
#[test]
fn a_script_finds_the_font_of_the_document_that_is_active() {
    const NAME: &str = "CF Scripted Active";
    const POSTSCRIPT: &str = "CFScriptedActive";
    const COMPOSITE: &str = "SourceSans3-Regular";
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(NAME)]})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let source = |first: &str, second: &str| {
        format!(
            "var front = app.documents[0], behind = app.documents[1], fonts = app.textFonts;\
             app.activeDocument = {first}; var length = fonts.length, a = fonts.getByName('{NAME} Regular').name;\
             app.activeDocument = {second}; vc.log([a, fonts.getByName('{NAME} Regular').name]);\
             app.activeDocument = front;"
        )
    };
    let run = |s: &mut Session, source: &str| s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap()["log"].clone();
    // While no installed font has the name, it gives the composite font also from the other document, once the
    // script has met it. A document that becomes active later adds its own to those that the name can give.
    assert_eq!(run(&mut s, &source("behind", "front")), json!([[COMPOSITE, COMPOSITE]]));
    let later = format!(
        "var fonts = app.textFonts, length = fonts.length;\
         try {{ fonts.getByName('{NAME} Regular'); }} catch (e) {{ vc.log(e.message); }}\
         var front = app.activeDocument; app.activeDocument = app.documents[1];\
         vc.log(fonts.getByName('{NAME} Regular').name); app.activeDocument = front;"
    );
    assert_eq!(run(&mut s, &later), json!(["Not found", COMPOSITE]));
    let copy = vectorcraft_text::test_fonts::named_copy(true, (NAME, "Regular", "1.0", POSTSCRIPT)).unwrap();
    vectorcraft_text::FontDb::global().add_font(copy);
    assert_eq!(run(&mut s, &source("front", "behind")), json!([[POSTSCRIPT, COMPOSITE]]));
    assert_eq!(run(&mut s, &source("behind", "front")), json!([[COMPOSITE, POSTSCRIPT]]));

    let listed = format!(
        "app.activeDocument = app.documents[1]; var fonts = app.textFonts, found = [];\
         for (var i = 0; i < fonts.length; i++) {{ if (fonts[i].family === '{NAME}') found.push(fonts[i]); }}\
         vc.log([found.length, found[0].name]);\
         app.activeDocument.textFrames[0].textRange.characterAttributes.textFont = found[0];"
    );
    assert_eq!(run(&mut s, &listed), json!([[1, COMPOSITE]]));
    assert_eq!(text(&s, id).runs[0].style.font_family, NAME);
}

/// When a part's font is missing, though the Kanji part's is installed, text.missingFonts names
/// that part's font for type with characters in that part, text.fonts shows the composite font as
/// missing (resolved in the fallback font that draws that part), and setting type in it warns;
/// missingGlyphs counts the characters that the font of their part lacks. Each run is checked on
/// its own, as layout splits it.
#[test]
fn font_inventory_checks_the_part_of_each_character() {
    let mut s = session();
    let mut f = font("CF Inventory");
    f["parts"]["kanji"]["font"] = json!("Source Serif 4");
    f["parts"]["roman"]["font"] = json!("No Such Part Font");
    s.execute("type.compositeFonts.set", &json!({"fonts": [f]})).unwrap();
    // Numerals are drawn in Inter: nothing is missing.
    let r = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "12", "size": 20, "font": "CF Inventory"})).unwrap();
    assert!(r.get("warning").is_none(), "{r}");
    assert_eq!(s.execute("text.missingFonts", &json!({})).unwrap()["count"], 0);
    // Roman letters are drawn in the missing font.
    let r = s.execute("text.create", &json!({"x": 10, "y": 90, "text": "Ab", "size": 20, "font": "CF Inventory"})).unwrap();
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("No Such Part Font")), "{r}");
    let missing = s.execute("text.missingFonts", &json!({})).unwrap();
    let names: Vec<&str> = missing["fonts"].as_array().unwrap().iter().filter_map(|f| f["family"].as_str()).collect();
    assert_eq!(names, ["No Such Part Font"], "{missing}");
    let fonts = s.execute("text.fonts", &json!({})).unwrap();
    let row = fonts.as_array().unwrap().iter().find(|r| r["family"] == "CF Inventory").cloned().unwrap();
    assert_eq!((&row["missing"], &row["status"]), (&json!(true), &json!("missing")), "{row}");
    assert_eq!(row["resolved"]["family"], vectorcraft_text::FALLBACK_FAMILY, "{row}");
    // A run that starts with a combining mark after a run ending in kana: the mark is Roman.
    let boundary = json!({"name": "CF Boundary", "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": "No Such Part Font"}}});
    s.execute("type.compositeFonts.set", &json!({"fonts": [boundary]})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 170, "text": "\u{304B}\u{301}", "size": 20, "font": "CF Boundary"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let row =
        |s: &mut Session| s.execute("text.fonts", &json!({})).unwrap().as_array().unwrap().iter().find(|r| r["family"] == "CF Boundary").cloned();
    assert_eq!(row(&mut s).unwrap()["status"], "exact");
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 3, "end": 5, "size": 30})).unwrap();
    assert_eq!(text(&s, id).runs.len(), 2);
    assert_eq!(row(&mut s).unwrap()["status"], "missing");
    // A symbol the Kanji part's font draws but the Symbols part's font lacks.
    let db = vectorcraft_text::FontDb::global();
    let (mono, sans) = (db.face("JetBrains Mono", "Regular").unwrap(), db.face("Source Sans 3", "Regular").unwrap());
    let c = ('\u{2190}'..='\u{2BFF}').find(|c| mono.covers(*c) && !sans.covers(*c)).expect("a symbol only JetBrains Mono draws");
    let glyphs = json!({"name": "CF Glyphs", "parts": {"kanji": {"font": "JetBrains Mono"}, "symbols": {"font": "Source Sans 3"}}});
    s.execute("type.compositeFonts.set", &json!({"fonts": [glyphs]})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 130, "text": c.to_string(), "size": 20, "font": "CF Glyphs"})).unwrap();
    let fonts = s.execute("text.fonts", &json!({})).unwrap();
    let row = fonts.as_array().unwrap().iter().find(|r| r["family"] == "CF Glyphs").cloned().unwrap();
    assert_eq!(row["missingGlyphs"], 1, "{row}");
}

/// Type drawn partly in a missing font and partly in a font without the style named gets two warnings.
/// Each command that sets such a font lists them one by one in `warningDetails` and joins them in
/// `warning`. Print and exports that check fonts list them one by one in `warnings`.
#[test]
fn a_missing_font_and_a_missing_style_are_two_warnings() {
    const FONT: &str = "CF Two Warnings";
    let mut s = session();
    let parts = json!({
        "kanji": {"font": "Source Sans 3"},
        "roman": {"font": "No Such Part Font"},
        "numerals": {"font": "Source Sans 3", "style": "Black Wide"},
    });
    s.execute("type.compositeFonts.set", &json!({"fonts": [{"name": FONT, "parts": parts}]})).unwrap();
    let is_pair = |list: &[&str]| matches!(list, [family, style] if family.contains("No Such Part Font") && style.contains("Black Wide"));
    let listed = |reply: &Value, field: &str| -> Vec<String> {
        reply[field].as_array().unwrap_or_else(|| panic!("{field}: {reply}")).iter().map(|w| w.as_str().unwrap().to_string()).collect()
    };

    let plain = |s: &mut Session| s.execute("text.create", &json!({"x": 10, "y": 50, "text": "A1", "size": 20})).unwrap()["id"].clone();
    let ids = [plain(&mut s), plain(&mut s), plain(&mut s), plain(&mut s)];
    let frame = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 100})).unwrap()["id"].clone();
    let attrs_frame = s.execute("shape.rectangle", &json!({"x": 100, "y": 220, "width": 200, "height": 100})).unwrap()["id"].clone();
    for (command, params) in [
        ("text.createInPath", json!({"path": frame, "text": "A1", "size": 20, "font": FONT})),
        ("text.createInPath", json!({"path": attrs_frame, "text": "A1", "size": 20, "attrs": {"font_family": FONT}})),
        ("text.create", json!({"x": 10, "y": 90, "text": "A1", "size": 20, "font": FONT})),
        ("text.setStyle", json!({"ids": [ids[0]], "font": FONT})),
        ("text.setRangeStyle", json!({"id": ids[1], "font": FONT})),
        ("text.keepFont", json!({"id": ids[2], "font": FONT})),
        ("type.insert", json!({"ids": [ids[3]], "text": "B2", "font": FONT})),
    ] {
        let reply = s.execute(command, &params).unwrap();
        let details = listed(&reply, "warningDetails");
        assert!(is_pair(&details.iter().map(String::as_str).collect::<Vec<_>>()), "{command}: {reply}");
        assert_eq!(reply["warning"], details.join("; "), "{command}");
    }
    // The settings for new type are checked without characters, so one part's font counts.
    let reply = s.execute("text.newTypeStyle", &json!({"font": "Source Sans 3", "style": "Black Wide"})).unwrap();
    assert_eq!(listed(&reply, "warningDetails"), [reply["warning"].as_str().unwrap()], "{reply}");

    let mut exports: Vec<(&str, Value)> =
        ["pdf", "png", "psd", "eps"].into_iter().map(|format| ("document.export", json!({ "format": format }))).collect();
    exports.push(("document.export", json!({"format": "svg", "outlineText": true})));
    exports.push(("document.export", json!({"format": "svg", "outlineText": false, "embedFonts": true})));
    exports.push(("file.print", json!({})));
    for (command, params) in exports {
        let reply = s.execute(command, &params).unwrap();
        let warnings = listed(&reply, "warnings");
        let fonts: Vec<_> = warnings.iter().map(String::as_str).filter(|w| w.contains("that aren't available")).collect();
        assert!(is_pair(&fonts), "{command} {params}: {warnings:?}");
    }
}

/// The Glyphs panel's alternates of a character in a composite font come from the font of the
/// part its grapheme cluster falls in.
#[test]
fn glyph_alternates_of_composite_type_come_from_the_characters_part() {
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Glyph Part")]})).unwrap();
    let id =
        s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab12", "size": 20, "font": "CF Glyph Part"})).unwrap()["id"].as_u64().unwrap();
    let r = s.execute("text.glyphAlternates", &json!({"id": id, "start": 2})).unwrap();
    assert_eq!(r["font"], "Inter", "{r}");
    let r = s.execute("text.glyphAlternates", &json!({"id": id, "start": 0})).unwrap();
    assert_eq!(r["font"], "JetBrains Mono", "{r}");
    // A combining mark is drawn in the part of the character it follows.
    let id = s.execute("text.create", &json!({"x": 10, "y": 90, "text": "1\u{301}", "size": 20, "font": "CF Glyph Part"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let r = s.execute("text.glyphAlternates", &json!({"id": id, "start": 1})).unwrap();
    assert_eq!(r["font"], "Inter", "{r}");
}

/// With two documents defining one name differently, the type is drawn in the front document's.
#[test]
fn the_front_document_defines_a_shared_name() {
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Front")]})).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let mut other = font("CF Front");
    other["parts"]["roman"]["size"] = json!(75);
    s.execute("type.compositeFonts.set", &json!({"fonts": [other]})).unwrap();
    let db = vectorcraft_text::FontDb::global();
    assert_eq!(db.composite_font("CF Front").unwrap().parts.roman.size, 75.0);
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert_eq!(db.composite_font("CF Front").unwrap().parts.roman.size, 50.0);
}

/// A composite font only a document in the back defines is not available in the front one, where
/// type naming it shows as missing; a click on the back document's tab brings it back.
#[test]
fn a_font_only_a_back_document_defines_is_missing_in_front() {
    let db = vectorcraft_text::FontDb::global();
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Back Only")]})).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    assert!(db.composite_font("CF Back Only").is_none());
    s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": "CF Back Only"})).unwrap();
    let fonts = s.execute("text.fonts", &json!({})).unwrap();
    assert!(fonts.as_array().unwrap().iter().any(|f| f["missing"] == true), "{fonts}");
    assert!(s.set_active(0));
    assert!(db.composite_font("CF Back Only").is_some());
}

/// A newly opened document measures a missing font without using the previous tab's composite
/// font of the same name.
#[test]
fn opened_document_measures_missing_composite_font_as_missing() {
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Previous Tab")]})).unwrap();
    let id =
        s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": "CF Previous Tab"})).unwrap()["id"].as_u64().unwrap();
    let mut doc = (*s.doc().unwrap().doc).clone();
    doc.composite_fonts.clear();
    if let NodeKind::Text(t) = &mut doc.node_mut(NodeId(id)).unwrap().kind {
        t.cached_bounds = None;
    }
    s.add_document(doc, None);
    assert!(s.set_active(0));
    assert!(s.set_active(1));
    let actual = text(&s, id);
    let expected = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &actual).bounds;
    assert_eq!(actual.cached_bounds, Some(expected));
}

/// Type in a missing font that no composite font is named after keeps the bounds it was measured
/// with when its file was read: opening the document does not lay it out again.
#[test]
fn opening_leaves_type_in_an_unrelated_missing_font_as_measured() {
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Unrelated")]})).unwrap();
    let id =
        s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": "No Such Family CF"})).unwrap()["id"].as_u64().unwrap();
    let mut doc = (*s.doc().unwrap().doc).clone();
    let kept = craft_geom::Rect::new(1.0, 2.0, 3.0, 4.0);
    if let NodeKind::Text(t) = &mut doc.node_mut(NodeId(id)).unwrap().kind {
        t.cached_bounds = Some(kept);
    }
    s.add_document(doc, None);
    assert_eq!(text(&s, id).cached_bounds, Some(kept));
}

/// Text holding an inline graphic whose symbol's art is type in a composite font is measured with
/// the graphic at the size the opened document's own definition gives it.
#[test]
fn opening_measures_inline_graphics_of_composite_type_in_its_own_definition() {
    let mut s = session();
    let mut full = font("CF Inline");
    full["parts"]["roman"]["size"] = json!(100);
    s.execute("type.compositeFonts.set", &json!({"fonts": [full]})).unwrap();
    let art = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab12", "size": 20, "font": "CF Inline"})).unwrap()["id"].as_u64().unwrap();
    s.execute("symbol.new", &json!({"name": "CF Inline Mark", "ids": [art]})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 150, "text": "x", "size": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.insertInline", &json!({"id": id, "at": 0, "symbol": "CF Inline Mark"})).unwrap();
    let width = text(&s, id).cached_bounds.unwrap().width();
    let bytes = vectorcraft_format::save_file(&s.doc().unwrap().doc);
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Inline")]})).unwrap();
    let file = crate::cmd::fileio::read_for_open("inline.vectorcraft", &bytes, None, &json!({}), false, false).unwrap();
    crate::cmd::fileio::open_read(&mut s, file).unwrap();
    assert!((text(&s, id).cached_bounds.unwrap().width() - width).abs() < 1e-6);
}

/// Type read for opening while a composite font of its name was registered is measured again when
/// it opens, even after the document that defined the font has closed in between.
#[test]
fn opening_measures_type_read_in_a_composite_font_closed_since() {
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab12", "size": 20, "font": "CF Gone"})).unwrap()["id"].as_u64().unwrap();
    let bytes = vectorcraft_format::save_file(&s.doc().unwrap().doc);
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Gone")]})).unwrap();
    let file = crate::cmd::fileio::read_for_open("gone.vectorcraft", &bytes, None, &json!({}), false, false).unwrap();
    assert!(s.close_document(1));
    crate::cmd::fileio::open_read(&mut s, file).unwrap();
    let actual = text(&s, id);
    let expected = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &actual).bounds;
    assert_eq!(actual.cached_bounds, Some(expected));
}

/// A file read for opening lays out its type in the composite fonts registered then (the front
/// document's, which defines the name with Roman at half size); once the file opens, its type is
/// measured again in its own.
#[test]
fn an_opened_file_measures_its_type_in_its_own_composite_fonts() {
    let (bytes, id, width) = full_roman_file("CF Opened");
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Opened")]})).unwrap();
    let file = crate::cmd::fileio::read_for_open("opened.vectorcraft", &bytes, None, &json!({}), false, false).unwrap();
    crate::cmd::fileio::open_read(&mut s, file).unwrap();
    let actual = text(&s, id);
    assert!((actual.cached_bounds.unwrap().width() - width).abs() < 1e-6);
    let expected = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &actual).bounds;
    assert_eq!(actual.cached_bounds, Some(expected));
}

/// The label of dimension `id` in `doc`.
fn label(doc: &vectorcraft_doc::Document, id: u64) -> vectorcraft_doc::TextObject {
    let node = doc.node(NodeId(id)).unwrap();
    node.children().unwrap().iter().find_map(|n| if let NodeKind::Text(t) = &n.kind { Some((**t).clone()) } else { None }).unwrap()
}

/// The center of label `t`'s measured box on the page.
fn label_center(t: &vectorcraft_doc::TextObject) -> craft_geom::Point {
    t.xf * t.cached_bounds.unwrap().center()
}

/// Whether every character of label `t` is filled in CMYK.
fn label_in_cmyk(t: &vectorcraft_doc::TextObject) -> bool {
    !t.runs.is_empty() && t.runs.iter().all(|r| matches!(r.style.fill.color(), Some(vectorcraft_color::Color::Cmyk { .. })))
}

/// The native file of a CMYK document whose composite font `name` sets Roman at full size, with a
/// dimension whose label is set in it and whose label's characters are saved in RGB, so opening
/// the file draws the dimension again → (the file, the dimension's id, the center of its label as
/// drawn in the document's own composite font).
fn dimension_file(name: &str) -> (Vec<u8>, u64, craft_geom::Point) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400, "colorMode": "cmyk"})).unwrap();
    let mut full = font(name);
    full["parts"]["roman"]["size"] = json!(100);
    s.execute("type.compositeFonts.set", &json!({"fonts": [full]})).unwrap();
    let line = s.execute("shape.line", &json!({"x1": 100, "y1": 100, "x2": 172, "y2": 100})).unwrap()["id"].as_u64().unwrap();
    let id = s
        .execute(
            "dimension.create",
            &json!({"source": {"kind": "segment", "edge": {"node": line, "subpath": 0, "segment": 0}},
                    "options": {"units": "in", "precision": 2, "fontFamily": name, "fontSize": 20}}),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let mut doc = (*s.doc().unwrap().doc).clone();
    let drawn = label(&doc, id);
    assert!(label_in_cmyk(&drawn));
    let center = label_center(&drawn);
    let mut label_id = None;
    doc.node(NodeId(id)).unwrap().walk(&mut |n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            label_id = Some(n.id);
        }
    });
    if let Some(NodeKind::Text(t)) = doc.node_mut(label_id.unwrap()).map(|n| &mut n.kind) {
        for r in &mut t.runs {
            r.style.fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(0, 0, 0));
        }
    }
    (vectorcraft_format::save_file(&doc), id, center)
}

/// A file whose dimensions are drawn again when it opens (their art is not in the document's color
/// mode) draws their labels in its own composite fonts, not in those of the front document, which
/// defines the label's font name with Roman at half size: each label stays centered on its anchor.
#[test]
fn an_opened_file_draws_its_dimension_labels_in_its_own_composite_fonts() {
    let (bytes, id, center) = dimension_file("CF Dimension");
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Dimension")]})).unwrap();
    let file = crate::cmd::fileio::read_for_open("dimension.vectorcraft", &bytes, None, &json!({}), false, false).unwrap();
    crate::cmd::fileio::open_read(&mut s, file).unwrap();
    let opened = label(&s.doc().unwrap().doc, id);
    assert!(label_in_cmyk(&opened));
    assert!((label_center(&opened) - center).hypot() < 1e-6, "{:?} vs {center:?}", label_center(&opened));
}

/// Threaded type read from a file flows through its frames in the file's own composite fonts, when
/// no open document defines them.
#[test]
fn an_opened_file_flows_its_threads_in_its_own_composite_fonts() {
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Threaded")]})).unwrap();
    let story = "The quick brown fox jumps over the lazy dog and keeps running. ".repeat(4);
    let a = s
        .execute("text.create", &json!({"x": 10, "y": 10, "text": story, "size": 20, "font": "CF Threaded", "area": {"width": 150, "height": 60}}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 300})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    let first = text(&s, a).plain_text();
    assert!(!first.is_empty() && first.len() < story.len());
    let bytes = vectorcraft_format::save_file(&s.doc().unwrap().doc);
    // A new front document without the font: the font database no longer holds it.
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    assert!(vectorcraft_text::FontDb::global().composite_font("CF Threaded").is_none());
    let file = crate::cmd::fileio::read_for_open("threaded.vectorcraft", &bytes, None, &json!({}), false, false).unwrap();
    crate::cmd::fileio::open_read(&mut s, file).unwrap();
    assert_eq!(text(&s, a).plain_text(), first);
}

/// A document replaced while in the back (File › Revert) is measured in its own composite fonts
/// when it comes to the front, not in the front document's.
#[test]
fn a_document_replaced_in_the_back_is_measured_in_its_own_composite_fonts() {
    let (bytes, id, width) = full_roman_file("CF Replaced");
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Replaced")]})).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Replaced")]})).unwrap();
    assert!(s.replace_document(0, vectorcraft_format::load(&bytes).unwrap()));
    assert!(s.set_active(0));
    let actual = text(&s, id);
    assert!((actual.cached_bounds.unwrap().width() - width).abs() < 1e-6);
    let expected = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &actual).bounds;
    assert_eq!(actual.cached_bounds, Some(expected));
}

/// So is one that comes to the front because the front document closes.
#[test]
fn a_document_replaced_in_the_back_is_measured_when_the_front_one_closes() {
    let (bytes, id, width) = full_roman_file("CF Closed");
    let mut s = session();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Closed")]})).unwrap();
    assert!(s.replace_document(0, vectorcraft_format::load(&bytes).unwrap()));
    assert!(s.close_document(1));
    let actual = text(&s, id);
    assert!((actual.cached_bounds.unwrap().width() - width).abs() < 1e-6);
    let expected = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &actual).bounds;
    assert_eq!(actual.cached_bounds, Some(expected));
}

/// A document replaced in front (File › Revert) whose dimensions are drawn again draws their labels
/// in its new composite fonts, not in those it had before.
#[test]
fn a_document_replaced_in_front_draws_its_dimension_labels_in_its_own_composite_fonts() {
    let (bytes, id, center) = dimension_file("CF Reverted");
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Reverted")]})).unwrap();
    assert!(s.replace_document(0, vectorcraft_format::load(&bytes).unwrap()));
    let replaced = label(&s.doc().unwrap().doc, id);
    assert!(label_in_cmyk(&replaced));
    assert!((label_center(&replaced) - center).hypot() < 1e-6, "{:?} vs {center:?}", label_center(&replaced));
}

/// A document replaced in the back draws its dimension labels in its own composite fonts, while the
/// front document keeps its definition of the same name registered; the labels stay where they are
/// when the document comes to the front.
#[test]
fn a_document_replaced_in_the_back_draws_its_dimension_labels_in_its_own_composite_fonts() {
    let (bytes, id, center) = dimension_file("CF Back Dimension");
    let mut s = session();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Back Dimension")]})).unwrap();
    assert!(s.replace_document(0, vectorcraft_format::load(&bytes).unwrap()));
    assert_eq!(s.active_index(), Some(1));
    let front = vectorcraft_text::FontDb::global().composite_font("CF Back Dimension").unwrap();
    assert_eq!(front.parts.get(vectorcraft_doc::CharClass::Roman).size, 50.0);
    let replaced = label(&s.documents()[0].doc, id);
    assert!(label_in_cmyk(&replaced));
    assert!((label_center(&replaced) - center).hypot() < 1e-6, "{:?} vs {center:?}", label_center(&replaced));
    assert!(s.set_active(0));
    let shown = label(&s.doc().unwrap().doc, id);
    assert!((label_center(&shown) - center).hypot() < 1e-6, "{:?} vs {center:?}", label_center(&shown));
}

/// The type of document `index` with id `id`, wherever its tab is.
fn text_in(s: &Session, index: usize, id: u64) -> vectorcraft_doc::TextObject {
    match &s.documents()[index].doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    }
}

/// A document replaced while in the back has its type measured in its own composite fonts at once,
/// while the front document stays in front with its own definition registered; coming to the front
/// does not measure that type again.
#[test]
fn a_document_replaced_in_the_back_is_measured_before_it_comes_to_the_front() {
    let (bytes, id, width) = full_roman_file("CF Pane");
    let mut s = session();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Pane")]})).unwrap();
    assert!(s.replace_document(0, vectorcraft_format::load(&bytes).unwrap()));
    assert_eq!(s.active_index(), Some(1));
    let front = vectorcraft_text::FontDb::global().composite_font("CF Pane").unwrap();
    assert_eq!(front.parts.get(vectorcraft_doc::CharClass::Roman).size, 50.0);
    let measured = text_in(&s, 0, id);
    assert!((measured.cached_bounds.unwrap().width() - width).abs() < 1e-6);
    let node = s.documents()[0].doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap();
    assert!((node.width() - width).abs() < 1e-6);
    let doc = std::sync::Arc::as_ptr(&s.documents()[0].doc);
    assert!(s.set_active(0));
    assert!(std::ptr::eq(doc, std::sync::Arc::as_ptr(&s.documents()[0].doc)));
    assert_eq!(text(&s, id).cached_bounds, measured.cached_bounds);
}

/// Type a document replaced in the back sets in a composite font that only the front document
/// defines is measured as missing, though the front one is registered, also when the replaced
/// document defines no composite font, and still as missing when it comes to the front.
#[test]
fn a_document_replaced_in_the_back_measures_a_font_it_lacks_as_missing() {
    let db = vectorcraft_text::FontDb::global();
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab12", "size": 20, "font": "CF Lacked"})).unwrap()["id"].as_u64().unwrap();
    let bytes = vectorcraft_format::save_file(&s.doc().unwrap().doc);
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Lacked")]})).unwrap();
    assert!(s.replace_document(0, vectorcraft_format::load(&bytes).unwrap()));
    let back = text_in(&s, 0, id);
    assert!(s.documents()[0].doc.composite_fonts.is_empty());
    let in_front = vectorcraft_text::layout(db, &back).bounds;
    // The same type set in a family nothing defines.
    let mut nowhere = back.clone();
    for r in &mut nowhere.runs {
        r.style.font_family = "No Such Family CF Lacked".into();
    }
    let missing = vectorcraft_text::layout(db, &nowhere).bounds;
    assert!((in_front.width() - missing.width()).abs() > 1e-6, "the front document's font draws otherwise");
    assert_eq!(back.cached_bounds, Some(missing));
    assert!(s.set_active(0));
    assert!(vectorcraft_text::FontDb::global().composite_font("CF Lacked").is_none());
    let actual = text(&s, id);
    let expected = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &actual).bounds;
    assert_eq!(actual.cached_bounds, Some(expected));
}

/// Text holding an inline graphic whose symbol's art is type in a composite font, in a document
/// replaced in the back, is measured with the graphic at the size the document's own definition
/// gives it before it comes to the front.
#[test]
fn a_document_replaced_in_the_back_measures_inline_graphics_in_its_own_definition() {
    let mut s = session();
    let mut full = font("CF Back Inline");
    full["parts"]["roman"]["size"] = json!(100);
    s.execute("type.compositeFonts.set", &json!({"fonts": [full]})).unwrap();
    let art =
        s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab12", "size": 20, "font": "CF Back Inline"})).unwrap()["id"].as_u64().unwrap();
    s.execute("symbol.new", &json!({"name": "CF Back Inline Mark", "ids": [art]})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 150, "text": "x", "size": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.insertInline", &json!({"id": id, "at": 0, "symbol": "CF Back Inline Mark"})).unwrap();
    let width = text(&s, id).cached_bounds.unwrap().width();
    let bytes = vectorcraft_format::save_file(&s.doc().unwrap().doc);
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font("CF Back Inline")]})).unwrap();
    assert!(s.replace_document(0, vectorcraft_format::load(&bytes).unwrap()));
    assert!((text_in(&s, 0, id).cached_bounds.unwrap().width() - width).abs() < 1e-6);
}

/// A failed batch takes back the composite fonts it set, in the font database too.
#[test]
fn a_failed_batch_takes_back_its_composite_fonts() {
    let db = vectorcraft_text::FontDb::global();
    let mut s = session();
    let steps = json!([
        {"command": "type.compositeFonts.set", "params": {"fonts": [font("CF Failed Batch")]}},
        {"command": "no.such.command"},
    ]);
    assert!(s.execute("command.batch", &json!({"commands": steps})).is_err());
    assert!(names(&s).is_empty());
    assert!(db.composite_font("CF Failed Batch").is_none());
}

/// A composite font whose edit is refused, because it makes selected type too wide for the canvas,
/// is not left in the font database.
#[test]
fn a_refused_edit_takes_back_its_new_composite_font() {
    let db = vectorcraft_text::FontDb::global();
    let mut s = session();
    let x = crate::MAX_COORD - 1000.0;
    s.execute("text.create", &json!({"x": x, "y": 50, "text": "MMMMMMMM", "size": 100, "font": "CF Refused Edit"})).unwrap();
    let wide = json!({"name": "CF Refused Edit", "parts": {"kanji": {"font": "Source Sans 3", "size": 400}}});
    let e = s.execute("type.compositeFonts.set", &json!({"fonts": [wide]})).unwrap_err().to_string();
    assert!(e.contains("exceed the canvas"), "{e}");
    assert!(names(&s).is_empty());
    assert!(db.composite_font("CF Refused Edit").is_none());
}

/// The missing fonts of a document are the same while a document in front has a composite font of
/// the name, and a search for them starts.
#[test]
fn a_front_documents_composite_font_does_not_hide_a_missing_style_of_another_document() {
    const NAME: &str = "CF Clash Missing";
    let (bytes, _, _) = full_roman_file(NAME);
    install(NAME);
    let dir = vectorcraft_testkit::TempDir::new("composite-missing-style");
    let folder = std::fs::canonicalize(&*dir).unwrap();
    let mut s = session();
    let user_content = vec![crate::cmd::findfiles::plain(folder.clone())];
    s.search_rules = Some(crate::cmd::findfiles::Rules { user_content, ..Default::default() });
    s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab", "font": NAME, "style": "Bold"})).unwrap();
    let listed = |s: &Session| -> Vec<(String, String)> {
        crate::cmd::fontfiles::missing_fonts(&s.documents()[0].doc).into_iter().map(|f| (f.family, f.style)).collect()
    };
    let bold = [(NAME.to_string(), "Bold".to_string())];
    assert_eq!(listed(&s), bold);
    open_bytes(&mut s, &bytes);
    assert!(vectorcraft_text::FontDb::global().composite_font(NAME).is_some(), "the document in front defines it");
    assert_eq!(listed(&s), bold, "the first document still lacks the style");
    let folder = crate::cmd::findfiles::plain(folder);
    let sought = s.execute("text.findFontFiles", &json!({"folder": folder, "fonts": [{"family": NAME, "style": "Bold"}]})).unwrap();
    assert_eq!((&sought["fonts"][0]["family"], &sought["fonts"][0]["style"]), (&json!(NAME), &json!("Bold")));
    assert_eq!(sought["fonts"][0]["status"], "substitute", "the installed font has no Bold");
}

/// The font menus list a composite font once, ahead of the fonts, when an installed font has its
/// name, without that font's styles, and Find Font's list names the type in it as available.
#[test]
fn font_lists_name_a_composite_font_over_the_installed_font_of_its_name() {
    const NAME: &str = "CF Clash Listed";
    let (bytes, _, _) = full_roman_file(NAME);
    install(NAME);
    let mut s = session();
    let installed = s.execute("text.fontList", &json!({"family": NAME})).unwrap();
    assert_eq!(installed["styles"], json!(["Regular"]), "CONTROL: the installed font has a style");
    open_bytes(&mut s, &bytes);
    let families = s.execute("text.fontList", &json!({})).unwrap()["families"].clone();
    let at: Vec<usize> = families.as_array().unwrap().iter().enumerate().filter(|(_, f)| **f == json!(NAME)).map(|(i, _)| i).collect();
    assert_eq!(at, [0], "listed once, with the composite fonts");
    assert_eq!(s.execute("text.fontList", &json!({"family": NAME.to_lowercase()})).unwrap()["family"], json!(NAME));
    assert_eq!(s.execute("text.fontList", &json!({"family": NAME})).unwrap()["styles"], json!([]));
    let used = s.execute("text.fonts", &json!({})).unwrap();
    let row = used.as_array().unwrap().iter().find(|f| f["family"] == json!(NAME)).unwrap_or_else(|| panic!("{used}")).clone();
    assert_eq!(row["status"], json!("exact"), "{row}");
}

/// Composite Fonts… and Import keep a font the document already has under an installed font's
/// name, and still refuse to give a document a new one.
#[test]
fn a_documents_own_composite_font_can_be_edited_under_an_installed_name() {
    const NAME: &str = "CF Clash Edited";
    let (bytes, id, width) = full_roman_file(NAME);
    install(NAME);
    let mut s = session();
    let refused = s.execute("type.compositeFonts.set", &json!({"fonts": [font(NAME)]})).unwrap_err().to_string();
    assert!(refused.contains("installed font"), "{refused}");
    open_bytes(&mut s, &bytes);
    let exported = s.execute("type.compositeFonts.export", &json!({})).unwrap();
    // The document's own font at half size, beside a new one.
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(NAME), font("CF Clash Beside")]})).unwrap();
    assert_eq!(names(&s), [NAME, "CF Clash Beside"]);
    assert!(text(&s, id).cached_bounds.unwrap().width() < width - 1e-6, "its type follows the edit");
    s.execute("type.compositeFonts.import", &json!({"data": exported["data"]})).unwrap();
    assert!((text(&s, id).cached_bounds.unwrap().width() - width).abs() < 1e-6, "the imported definition replaces it");
    // Taken out, the name is the installed font's again.
    s.execute("type.compositeFonts.set", &json!({"fonts": []})).unwrap();
    assert!(s.execute("type.compositeFonts.set", &json!({"fonts": [font(NAME)]})).is_err());
    assert!(s.execute("type.compositeFonts.import", &json!({"data": exported["data"]})).is_err());
}

/// Type pasted into another document brings its composite font: under a free name when an
/// installed font has the name, and the document's own type keeps the installed font.
#[test]
fn pasted_type_brings_its_composite_font_under_a_free_name() {
    const NAME: &str = "CF Clash Pasted";
    let (bytes, id, width) = full_roman_file(NAME);
    let defined = vectorcraft_format::load(&bytes).unwrap().composite_fonts[0].clone();
    install(NAME);
    let mut s = session();
    let own = s.execute("text.create", &json!({"x": 10, "y": 90, "text": "Ab12", "size": 20, "font": NAME})).unwrap()["id"].as_u64().unwrap();
    let before = text(&s, own);
    open_bytes(&mut s, &bytes);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    let start = steps(&s);
    let reply = s.execute("edit.paste", &json!({})).unwrap();
    let to = format!("{NAME} 2");
    assert_eq!(reply["renamed"], json!([{"kind": "compositeFont", "from": NAME, "to": to}]), "{reply}");
    assert_eq!(names(&s), [to.as_str()]);
    let joined = s.doc().unwrap().doc.composite_fonts[0].clone();
    assert_eq!((joined.parts, joined.custom), (defined.parts, defined.custom));
    let pasted = text(&s, reply["ids"][0].as_u64().unwrap());
    assert_eq!(pasted.runs[0].style.font_family, to);
    assert!((pasted.cached_bounds.unwrap().width() - width).abs() < 1e-6, "measured in the composite font it brought");
    assert_eq!(text(&s, own), before, "the document's own type is untouched");
    // Pasted again, it uses the font the first paste added.
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(names(&s), [to.as_str()]);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((steps(&s), names(&s).len()), (start, 0));
    // Back in its own document it stays as it is.
    s.execute("document.activate", &json!({"index": 1})).unwrap();
    let reply = s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(text(&s, reply["ids"][0].as_u64().unwrap()).runs[0].style.font_family, NAME);
    assert_eq!(names(&s), [NAME]);
}

/// Pasted back into the document it was copied from, type brings back its composite font when the
/// document no longer has it: under its own name when nothing else has the name, else under a free
/// name, which a second paste shares. A font the document still has stays as it is now.
#[test]
fn type_pasted_back_brings_back_a_removed_composite_font() {
    const NAME: &str = "CF Pasted Back";
    let (bytes, id, width) = full_roman_file(NAME);
    let mut s = session();
    open_bytes(&mut s, &bytes);
    let exported = s.execute("type.compositeFonts.export", &json!({})).unwrap();
    let paste = |s: &mut Session| {
        let reply = s.execute("edit.paste", &json!({})).unwrap();
        let pasted = text(s, reply["ids"][0].as_u64().unwrap());
        (reply["renamed"].clone(), pasted.runs[0].style.font_family.clone(), pasted.cached_bounds.unwrap().width())
    };
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    // Edited since the copy: the document's font stays.
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(NAME)]})).unwrap();
    let (renamed, family, narrow) = paste(&mut s);
    assert_eq!((renamed, family.as_str(), names(&s)), (json!([]), NAME, vec![NAME.to_string()]));
    assert!(narrow < width - 1e-6, "the type follows the document's font");
    // Removed while other type names it: that type stays in the missing font.
    s.execute("type.compositeFonts.set", &json!({"fonts": []})).unwrap();
    let missing = text(&s, id);
    let free = format!("{NAME} 2");
    for _ in 0..2 {
        let (renamed, family, back) = paste(&mut s);
        assert_eq!(names(&s), [free.as_str()], "the removed font comes back once");
        assert_eq!((renamed, &family), (json!([{"kind": "compositeFont", "from": NAME, "to": free}]), &free));
        assert!((back - width).abs() < 1e-6, "drawn in the font it was copied in");
    }
    assert_eq!(text(&s, id), missing);
    // Removed with nothing else naming it.
    let mut s = session();
    open_bytes(&mut s, &bytes);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.cut", &json!({})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": []})).unwrap();
    let start = steps(&s);
    let (renamed, family, back) = paste(&mut s);
    assert_eq!((renamed, family.as_str(), names(&s)), (json!([]), NAME, vec![NAME.to_string()]));
    assert!((back - width).abs() < 1e-6);
    assert_eq!(s.execute("type.compositeFonts.export", &json!({})).unwrap()["data"], exported["data"]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((steps(&s), names(&s).len()), (start, 0));
}

/// Type pasted back into the document it was copied from is measured in the composite font the
/// document has now, also when it was copied in a missing font of that name, and the type of an
/// opacity mask is too.
#[test]
fn type_pasted_back_is_measured_in_the_composite_font_defined_since_the_copy() {
    const NAME: &str = "CF Defined Since";
    let mut s = session();
    let create = |s: &mut Session, y: f64| {
        let r = s.execute("text.create", &json!({"x": 10, "y": y, "text": "Ab12", "size": 20, "font": NAME})).unwrap();
        r["id"].as_u64().unwrap()
    };
    let id = create(&mut s, 50.0);
    let before = text(&s, id).cached_bounds.unwrap();
    // The opacity mask of a rectangle holds the same type.
    let owner = s.execute("shape.rectangle", &json!({"x": 0, "y": 80, "width": 90, "height": 40})).unwrap()["id"].as_u64().unwrap();
    let masked = create(&mut s, 100.0);
    s.edit("Mask", |d, _| {
        let art = d.remove(NodeId(masked))?;
        d.node_mut(NodeId(owner)).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*art).clone(), true)));
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let type_clip = s.clipboard.clone();
    s.execute("select.set", &json!({"ids": [owner]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(NAME)]})).unwrap();
    let now = text(&s, id).cached_bounds.unwrap();
    assert!((now.width() - before.width()).abs() > 1e-6, "CONTROL: the composite font sets it otherwise");
    let pasted = |s: &mut Session| NodeId(s.execute("edit.paste", &json!({})).unwrap()["ids"][0].as_u64().unwrap());
    let copy = pasted(&mut s);
    let art = s.doc().unwrap().doc.node(copy).unwrap().extras().mask.as_ref().unwrap().art.clone();
    let NodeKind::Text(t) = &art.kind else { panic!("the mask holds the type") };
    assert_eq!(t.cached_bounds, Some(now), "the type of the opacity mask");
    s.clipboard = type_clip;
    let copy = pasted(&mut s);
    assert_eq!(text(&s, copy.0).cached_bounds, Some(now));
}

/// Paste centers type by the bounds it has in the composite font the document has now, and Undo
/// takes the paste back in one step.
#[test]
fn type_is_centered_in_the_composite_font_defined_since_the_copy() {
    const NAME: &str = "CF Centered Since";
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab12", "size": 20, "font": NAME})).unwrap()["id"].as_u64().unwrap();
    let before = text(&s, id).cached_bounds.unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(NAME)]})).unwrap();
    let now = text(&s, id).cached_bounds.unwrap();
    assert!((now.center().x - before.center().x).abs() > 0.1, "CONTROL: the composite font moves its center: {before:?} to {now:?}");
    let start = steps(&s);
    let copy = NodeId(s.execute("edit.paste", &json!({"center": [200, 150]})).unwrap()["ids"][0].as_u64().unwrap());
    let b = s.doc().unwrap().doc.bounds_of(&[copy], true).unwrap();
    assert!((b.center() - craft_geom::Point::new(200.0, 150.0)).hypot() < 1e-6, "{b:?}");
    assert_eq!(steps(&s), start + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(copy).is_none());
}

/// The font lists hold the composite fonts of the session's own document only, while another
/// session of the process has its own registered: a font of the other session is not listed, and
/// an installed font of its name is.
#[test]
fn font_lists_leave_out_the_composite_fonts_of_other_sessions() {
    const OWN: &str = "CF Listed Own";
    const OTHER: &str = "CF Listed Elsewhere";
    const HIDING: &str = "CF Listed Hiding";

    if !crate::tests::in_own_process("cmd::compositefonts::tests::font_lists_leave_out_the_composite_fonts_of_other_sessions") {
        return;
    }
    let (bytes, _, _) = full_roman_file(HIDING);
    install(HIDING);
    let mut others = [session(), session()];
    others[0].execute("type.compositeFonts.set", &json!({"fonts": [font(OTHER)]})).unwrap();
    open_bytes(&mut others[1], &bytes);
    let db = vectorcraft_text::FontDb::global();
    assert!(db.composite_font(OTHER).is_some() && db.composite_font(HIDING).is_some(), "CONTROL: the database holds them");
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(OWN)]})).unwrap();
    let list = s.execute("text.fontList", &json!({})).unwrap()["families"].clone();
    let families: Vec<&str> = list.as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    assert_eq!(families[0], OWN, "its composite font comes first");
    assert!(!families.contains(&OTHER));
    assert_eq!(families.iter().filter(|f| **f == HIDING).count(), 1);
    assert_eq!(s.execute("text.fontList", &json!({"family": HIDING})).unwrap()["styles"], json!(["Regular"]), "the installed font");
    assert!(s.execute("text.fontList", &json!({"family": OTHER})).is_err());
    let similar = s.execute("text.similarFonts", &json!({"family": "Inter"})).unwrap()["families"].clone();
    let similar: Vec<&str> = similar.as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    assert!(similar.contains(&OWN) && !similar.contains(&OTHER));
    assert!(s.execute("text.glyphCategories", &json!({"family": OTHER})).is_err());
    assert_eq!(s.execute("text.glyphCategories", &json!({"family": HIDING})).unwrap()["family"], HIDING, "the installed font");
    let count = s.execute("text.rescanFonts", &json!({})).unwrap()["families"].clone();
    let list = s.execute("text.fontList", &json!({})).unwrap()["families"].clone();
    assert_eq!(count, json!(list.as_array().unwrap().len()));
    // A script lists the installed font, under its own PostScript name, without `getByName` adding it.
    let source = format!(
        "var f = app.textFonts, n = f.length, k = f.getByName('{HIDING} Regular');\
         vc.log([k.family, k.style, k.name, f.length === n]);"
    );
    let ran = s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap();
    assert_eq!(ran["log"], json!([[HIDING, "Regular", HIDING.replace(' ', ""), true]]));
    // Create Font Sheet refuses the other session's font, and lists, checks and lays out the installed one.
    let start = steps(&s);
    assert!(s.execute("addon.type.fontSheet", &json!({"families": [OTHER]})).is_err());
    assert_eq!(steps(&s), start);
    let sheet = s.execute("addon.type.fontSheet", &json!({"families": [HIDING], "allStyles": true, "labels": false, "text": "Ab12"})).unwrap();
    assert_eq!((&sheet["count"], &sheet["skipped"]), (&json!(1), &json!([])), "{sheet}");
    let entry = {
        let group = s.doc().unwrap().doc.node(NodeId(sheet["id"].as_u64().unwrap())).unwrap();
        group.children().unwrap()[0].clone()
    };
    assert_eq!(entry.name.as_deref(), Some(format!("{HIDING} Regular").as_str()));
    let sample = text(&s, entry.id.0);
    let elsewhere = vectorcraft_text::layout(db, &sample).bounds;
    let installed = {
        let _fonts = db.lend_document_composite_fonts(&[]);
        vectorcraft_text::layout(db, &sample).bounds
    };
    assert!((elsewhere.width() - installed.width()).abs() > 1e-6, "CONTROL: the other session's font sets it otherwise");
    assert_eq!(sample.cached_bounds, Some(installed));
    // Without a document, no composite font is listed.
    let list = Session::new().execute("text.fontList", &json!({})).unwrap()["families"].clone();
    let families: Vec<&str> = list.as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    assert!(families.contains(&"Inter") && !families.contains(&OWN) && !families.contains(&OTHER));
}

/// A part can be set in a font that only another session of the process has as a composite font. One
/// of the document's own is refused, also when the same command takes it out.
#[test]
fn parts_can_name_the_composite_fonts_of_other_sessions() {
    const OWN: &str = "CF Part Own";
    const OTHER: &str = "CF Part Elsewhere";
    let mut other = session();
    other.execute("type.compositeFonts.set", &json!({"fonts": [font(OTHER)]})).unwrap();
    let db = vectorcraft_text::FontDb::global();
    assert!(db.composite_font(OTHER).is_some(), "CONTROL: the database holds it");
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(OWN)]})).unwrap();
    let with_part = |name: &str, family: &str| {
        let mut f = font(name);
        f["parts"]["roman"]["font"] = json!(family);
        f
    };
    let start = steps(&s);
    let refused = s.execute("type.compositeFonts.set", &json!({"fonts": [with_part("CF Part Holder", OWN)]})).unwrap_err();
    assert!(refused.to_string().contains("a composite font"), "{refused}");
    assert_eq!(names(&s), [OWN]);
    assert_eq!(steps(&s), start);
    let holder = with_part("CF Part Holder", OTHER);
    let file = json!({"compositeFonts": [holder]}).to_string();
    s.execute("type.compositeFonts.import", &json!({"data": file, "apply": false})).unwrap();
    s.execute("type.compositeFonts.export", &json!({"fonts": [holder]})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(OWN), holder]})).unwrap();
    assert_eq!(names(&s), [OWN, "CF Part Holder"]);
}

/// A removed composite font comes back with a part in a font that the document has made a composite
/// font since the copy:the part takes another name, and type pasted in that font draws in the
/// document's composite font.
#[test]
fn a_part_of_a_font_brought_back_does_not_rename_pasted_type() {
    const NAME: &str = "CF Back Holds Part";
    const PART: &str = "CF Back Part";
    let mut s = session();
    let mut with_part = font(NAME);
    with_part["parts"]["roman"]["font"] = json!(PART);
    s.execute("type.compositeFonts.set", &json!({"fonts": [with_part]})).unwrap();
    let ids = [NAME, PART].map(|family| {
        let r = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": family})).unwrap();
        r["id"].as_u64().unwrap()
    });
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute("edit.cut", &json!({})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(PART)]})).unwrap();
    let reply = s.execute("edit.paste", &json!({})).unwrap();
    let family = |i: usize| text(&s, reply["ids"][i].as_u64().unwrap()).runs[0].style.font_family.clone();
    assert_eq!([family(0), family(1)], [NAME, PART], "type keeps the document's composite font");
    assert_eq!(reply["renamed"], json!([]));
    assert_eq!(names(&s), [PART, NAME]);
    assert_eq!(s.doc().unwrap().doc.composite_fonts[1].parts.roman.font, format!("{PART} 2"));
}

/// An instance pasted back into the document it was copied from places the document's symbol, so a
/// composite font that only the symbol's type names does not come back while the document has the
/// symbol. When the symbol was deleted too, both come back.
#[test]
fn an_instance_pasted_back_brings_back_a_composite_font_with_its_symbol_only() {
    const NAME: &str = "CF Pasted Symbol";
    let (bytes, id, _) = full_roman_file(NAME);
    let mut s = session();
    open_bytes(&mut s, &bytes);
    let instance = s.execute("symbol.new", &json!({"name": "CF Back Mark", "ids": [id]})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [instance]})).unwrap();
    s.execute("edit.cut", &json!({})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": []})).unwrap();
    let reply = s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!((&reply["renamed"], names(&s).len()), (&json!([]), 0), "the document's symbol is used as it is");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("symbol.delete", &json!({"name": "CF Back Mark"})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(names(&s), [NAME], "the symbol's font comes back with it");
}

/// Type in the installed font, pasted into a document whose composite font has that name, names the
/// installed font by another spelling and keeps its glyphs. A font of the same name and definition
/// is shared, and one named like no installed font keeps its name.
#[test]
fn pasted_type_does_not_take_the_look_of_the_documents_composite_font() {
    const NAME: &str = "CF Clash Plain";
    let (bytes, id, _) = full_roman_file(NAME);
    install(NAME);
    let mut s = session();
    let own = s.execute("text.create", &json!({"x": 10, "y": 90, "text": "Ab12", "size": 20, "font": NAME})).unwrap()["id"].as_u64().unwrap();
    let copied = text(&s, own);
    let in_installed = advances(&copied);
    assert_ne!(in_installed, advances(&set_in(&copied, "No Such Family CF")), "CONTROL: a missing font draws otherwise");
    s.execute("select.set", &json!({"ids": [own]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    open_bytes(&mut s, &bytes);
    let reply = s.execute("edit.paste", &json!({})).unwrap();
    let pasted = text(&s, reply["ids"][0].as_u64().unwrap());
    assert_eq!(advances(&pasted), in_installed, "drawn in the installed font");
    assert_eq!(pasted.runs[0].style.font_family, "CFClashPlain");
    assert_eq!(reply["renamed"], json!([{"kind": "compositeFont", "from": NAME, "to": "CFClashPlain"}]), "{reply}");
    let drawn = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &pasted).bounds;
    assert_eq!(pasted.cached_bounds, Some(drawn), "measured as it draws");
    assert_eq!(names(&s), [NAME], "no definition is made up for it");
    assert_eq!(text(&s, id).runs[0].style.font_family, NAME);
    // The same file open twice shares the definition.
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    open_bytes(&mut s, &bytes);
    let reply = s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(reply["renamed"], json!([]), "{reply}");
    assert_eq!(text(&s, reply["ids"][0].as_u64().unwrap()).runs[0].style.font_family, NAME);
    assert_eq!(names(&s), [NAME]);
    // A name nothing else has comes in as it is.
    let (free, free_id, _) = full_roman_file("CF Clash Free");
    open_bytes(&mut s, &free);
    s.execute("select.set", &json!({"ids": [free_id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(names(&s), ["CF Clash Free"]);
}

/// Paste without Formatting sets type in the default font of the document it is pasted into, also
/// when a composite font of the copied document has the default font's name. It runs in a process of
/// its own: the font database would set the type of the tests beside it in that composite font.
#[test]
fn unformatted_type_does_not_bring_a_composite_font_named_like_the_default_font() {
    if !crate::tests::in_own_process("cmd::compositefonts::tests::unformatted_type_does_not_bring_a_composite_font_named_like_the_default_font") {
        return;
    }
    let default = vectorcraft_doc::CharStyle::default().font_family;
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": default})).unwrap()["id"].as_u64().unwrap();
    let mut doc = (*s.doc().unwrap().doc).clone();
    doc.composite_fonts.push(vectorcraft_doc::CompositeFont::new(default.as_str(), "JetBrains Mono", "Regular"));
    s.add_document(doc, None);
    assert_eq!(names(&s), [default.as_str()]);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    let reply = s.execute("edit.pasteWithoutFormatting", &json!({})).unwrap();
    assert_eq!(text(&s, reply["ids"][0].as_u64().unwrap()).runs[0].style.font_family, default);
    assert!(names(&s).is_empty());
    // With its formatting, the type keeps the composite font.
    let reply = s.execute("edit.paste", &json!({})).unwrap();
    let kept = format!("{default} 2");
    assert_eq!(text(&s, reply["ids"][0].as_u64().unwrap()).runs[0].style.font_family, kept);
    assert_eq!(names(&s), [kept]);
}

/// Type in a symbol's art, set in an installed font with a name of one word, keeps that font when
/// the instance is pasted into a document whose composite font has the name; undo takes the paste
/// back in one step and redo brings the same name again. Type in a missing font of the composite
/// font's name takes a name nothing has.
#[test]
fn pasted_symbol_type_keeps_an_installed_font_of_one_word() {
    const NAME: &str = "CfClashWord";
    let symbol_type = |s: &Session| {
        let mut found = Vec::new();
        for symbol in s.doc().unwrap().doc.symbols.iter() {
            symbol.art.walk(&mut |n| {
                if let NodeKind::Text(t) = &n.kind {
                    found.push((**t).clone());
                }
            });
        }
        found
    };
    let (bytes, _, _) = full_roman_file(NAME);
    vectorcraft_text::FontDb::global().remove_composite_font(NAME);
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 10, "y": 90, "text": "Ab", "size": 20, "font": NAME})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    open_bytes(&mut s, &bytes);
    let reply = s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(text(&s, reply["ids"][0].as_u64().unwrap()).runs[0].style.font_family, format!("{NAME} 2"), "no installed font to name");

    install(NAME);
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 10, "y": 90, "text": "Ab", "size": 20, "font": NAME})).unwrap()["id"].as_u64().unwrap();
    let in_installed = advances(&text(&s, id));
    let instance = s.execute("symbol.new", &json!({"name": "CF Clash Mark", "ids": [id]})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [instance]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    open_bytes(&mut s, &bytes);
    let start = steps(&s);
    s.execute("edit.paste", &json!({})).unwrap();
    let pasted = symbol_type(&s);
    assert_eq!(pasted.len(), 1);
    assert_eq!(advances(&pasted[0]), in_installed, "drawn in the installed font");
    assert_eq!(pasted[0].runs[0].style.font_family, format!("{NAME}-"));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((steps(&s), symbol_type(&s).len()), (start, 0));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(symbol_type(&s), pasted);
}

/// A composite font with a part in an installed font is pasted into a document whose composite font
/// has that font's name: the part names the installed font by another spelling, as type in the font
/// does, and a second paste shares the composite font the first one added.
#[test]
fn a_pasted_composite_font_part_does_not_name_the_documents_composite_font() {
    const NAME: &str = "CF Clash Part";
    let (bytes, _, _) = full_roman_file(NAME);
    install(NAME);
    let mut s = session();
    let mut with_part = font("CF Holds Part");
    with_part["parts"]["roman"]["font"] = json!(NAME);
    s.execute("type.compositeFonts.set", &json!({"fonts": [with_part]})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Ab", "size": 20, "font": "CF Holds Part"})).unwrap()["id"].as_u64().unwrap();
    let in_installed = advances(&text(&s, id));
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    open_bytes(&mut s, &bytes);
    for _ in 0..2 {
        let reply = s.execute("edit.paste", &json!({})).unwrap();
        assert_eq!(names(&s), [NAME, "CF Holds Part"]);
        assert_eq!(advances(&text(&s, reply["ids"][0].as_u64().unwrap())), in_installed, "the part draws in the installed font");
        assert_eq!(s.doc().unwrap().doc.composite_fonts[1].parts.roman.font, "CFClashPart");
    }
}

/// A file's composite fonts that Composite Fonts… would refuse (a value out of range, a name used
/// twice) are left out when the file opens.
#[test]
fn unusable_composite_fonts_in_a_file_are_left_out() {
    let db = vectorcraft_text::FontDb::global();
    let mut s = session();
    let mut doc = (*s.doc().unwrap().doc).clone();
    let mut wild = vectorcraft_doc::CompositeFont::new("CF Wild", "Source Sans 3", "Regular");
    wild.parts.roman.size = 5000.0;
    let good = vectorcraft_doc::CompositeFont::new("CF Kept", "Source Sans 3", "Regular");
    let twice = vectorcraft_doc::CompositeFont::new("cf kept", "Inter", "Regular");
    *doc.composite_fonts = vec![wild, good, twice];
    s.add_document(doc, None);
    assert_eq!(names(&s), ["CF Kept"]);
    s.execute("document.activate", &json!({"index": 1})).unwrap();
    assert!(db.composite_font("CF Wild").is_none());
    assert_eq!(db.composite_font("CF Kept").unwrap().parts.roman.font, "Source Sans 3");
}

/// Export writes the document's composite fonts (all, or those named) to a file; Import reads it:
/// with apply false it only returns them, otherwise they join the document's, replacing a font of
/// the same name, as one undo step.
#[test]
fn composite_fonts_export_and_import() {
    let dir = folder("io");
    let path = dir.join("Mixed fonts (日本).vccomposite");
    let path = path.to_str().unwrap();
    let mut s = session();
    assert!(s.execute("type.compositeFonts.export", &json!({"path": path})).is_err(), "nothing to export");
    let mut slash = font("CF IO a/b: \"quoted\" 日本");
    slash["parts"]["kana"] = json!({"font": "Inter", "vScale": 80, "scaleAtCenter": true});
    s.execute("type.compositeFonts.set", &json!({"fonts": [slash, font("CF IO Other")]})).unwrap();
    assert!(s.execute("type.compositeFonts.export", &json!({"path": path, "names": ["CF IO Nope"]})).is_err());
    let r = s
        .execute("type.compositeFonts.export", &json!({"path": path, "names": ["cf io a/b: \"quoted\" 日本", "CF IO a/b: \"quoted\" 日本"]}))
        .unwrap();
    assert_eq!(r["count"], 1);
    let saved = s.doc().unwrap().doc.composite_fonts[0].clone();

    let mut t = session();
    let mut mine = font("CF IO a/b: \"quoted\" 日本");
    mine["parts"]["roman"]["size"] = json!(90);
    t.execute("type.compositeFonts.set", &json!({"fonts": [mine, font("CF IO Kept")]})).unwrap();
    let before = steps(&t);
    let read = t.execute("type.compositeFonts.import", &json!({"path": path, "apply": false})).unwrap();
    assert_eq!(read["fonts"].as_array().map(Vec::len), Some(1));
    assert_eq!(steps(&t), before);
    t.execute("type.compositeFonts.import", &json!({"path": path})).unwrap();
    assert_eq!(steps(&t), before + 1);
    assert_eq!(names(&t), ["CF IO a/b: \"quoted\" 日本", "CF IO Kept"]);
    assert_eq!(t.doc().unwrap().doc.composite_fonts[0], saved);
    // The same file again changes nothing.
    t.execute("type.compositeFonts.import", &json!({"path": path})).unwrap();
    assert_eq!(steps(&t), before + 1);

    // Files that aren't composite fonts, or are too large, are refused.
    for (file, bytes) in [
        ("bad.vccomposite", b"not json".to_vec()),
        ("empty.vccomposite", br#"{"compositeFonts": []}"#.to_vec()),
        ("twice.vccomposite", format!(r#"{{"compositeFonts": [{}, {}]}}"#, font("CF Dup"), font("cf dup")).into_bytes()),
        ("large.vccomposite", vec![b' '; (4 << 20) + 1]),
    ] {
        let p = dir.join(file);
        std::fs::write(&p, bytes).unwrap();
        assert!(t.execute("type.compositeFonts.import", &json!({"path": p.to_str().unwrap()})).is_err(), "{file}");
        assert_eq!(steps(&t), before + 1);
    }
    assert!(t.execute("type.compositeFonts.import", &json!({"path": path, "apply": "no"})).is_err());
    assert!(t.execute("type.compositeFonts.import", &json!({"path": ""})).is_err());
    assert!(t.execute("type.compositeFonts.import", &json!({"path": path, "data": "{}"})).is_err());
    assert!(t.execute("type.compositeFonts.import", &json!({"dataBase64": "%%%"})).is_err());

    // Without a path, Export gives the file's text, which Import takes as data.
    let data = s.execute("type.compositeFonts.export", &json!({"names": ["CF IO Other"]})).unwrap();
    assert_eq!(data["count"], 1);
    let mut u = session();
    let r = u.execute("type.compositeFonts.import", &json!({"data": data["data"]})).unwrap();
    assert_eq!(r["imported"], json!(["CF IO Other"]));
    assert_eq!(names(&u), ["CF IO Other"]);
    // Fonts given are written in place of the document's; bad ones are refused.
    let given = s.execute("type.compositeFonts.export", &json!({"fonts": [font("CF IO Given")]})).unwrap();
    assert!(given["data"].as_str().unwrap().contains("CF IO Given"));
    assert!(s.execute("type.compositeFonts.export", &json!({"fonts": [font("")]})).is_err());
    assert!(s.execute("type.compositeFonts.export", &json!({"fonts": []})).is_err());
    assert!(s.execute("type.compositeFonts.export", &json!({"path": " "})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// `font(name)` with two custom character sets: "Marks" (x and A) in Inter at 150%, and "A only"
/// (A) in Source Sans 3, which sets A since it comes later.
fn font_with_sets(name: &str) -> Value {
    let mut v = font(name);
    v["custom"] = json!([
        {"name": " Marks ", "characters": "xA", "font": "Inter", "size": 150, "hScale": 90},
        {"name": "A only", "characters": "A"},
    ]);
    v
}

/// Custom character sets are set with the font as one undo step, take values they leave out from
/// the Kanji part, set the characters they list ahead of their class (the later set winning), are
/// saved with the document, and measure type again when they change.
#[test]
fn custom_character_sets_set_their_characters() {
    let mut s = session();
    let before = steps(&s);
    let r = s.execute("type.compositeFonts.set", &json!({"fonts": [font_with_sets("CF Sets")]})).unwrap();
    assert_eq!(r["fonts"][0]["custom"][0]["name"], "Marks");
    assert_eq!(steps(&s), before + 1);
    let f = s.doc().unwrap().doc.composite_fonts[0].clone();
    assert_eq!(f.custom.len(), 2);
    assert_eq!((f.custom[0].part.font.as_str(), f.custom[0].part.size, f.custom[0].part.h_scale), ("Inter", 150.0, 90.0));
    assert_eq!((f.custom[1].part.font.as_str(), f.custom[1].part.size), ("Source Sans 3", 100.0));
    // The same sets again change nothing.
    s.execute("type.compositeFonts.set", &json!({"fonts": [font_with_sets("CF Sets")]})).unwrap();
    assert_eq!(steps(&s), before + 1);
    let back = vectorcraft_format::load(&vectorcraft_format::save_file(&s.doc().unwrap().doc)).unwrap();
    assert_eq!(*back.composite_fonts, *s.doc().unwrap().doc.composite_fonts);

    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "xAB", "size": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setStyle", &json!({"ids": [id], "font": "CF Sets"})).unwrap();
    let db = vectorcraft_text::FontDb::global();
    let face = |family: &str| db.face(family, "Regular").unwrap().id();
    let lay = vectorcraft_text::layout(db, &text(&s, id));
    let fonts: Vec<u32> = lay.glyphs.iter().map(|g| g.font_id).collect();
    assert_eq!(fonts, [face("Inter"), face("Source Sans 3"), face("JetBrains Mono")]);
    // Taking x out of Marks sets it in its class's font again, measured in the same step.
    let wide = text(&s, id).cached_bounds.unwrap().width();
    let mut fewer = font_with_sets("CF Sets");
    fewer["custom"][0]["characters"] = json!("A");
    s.execute("type.compositeFonts.set", &json!({"fonts": [fewer]})).unwrap();
    assert!(text(&s, id).cached_bounds.unwrap().width() < wide - 1.0);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!((text(&s, id).cached_bounds.unwrap().width() - wide).abs() < 1e-6);
}

/// Bad custom character sets are refused with an error and no undo step.
#[test]
fn bad_custom_character_sets_are_refused() {
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font_with_sets("CF Sets Base")]})).unwrap();
    let before = steps(&s);
    let with = |f: &dyn Fn(&mut Value)| {
        let mut v = font_with_sets("CF Sets Refused");
        f(&mut v);
        json!({"fonts": [v]})
    };
    let many: String = (0x4E00u32..).filter_map(char::from_u32).take(8193).collect();
    let sets: Vec<Value> = (0..65).map(|i| json!({"name": format!("S{i}")})).collect();
    for bad in [
        with(&|v| v["custom"] = json!("Marks")),
        with(&|v| v["custom"] = Value::Null),
        with(&|v| v["custom"][0]["characters"] = Value::Null),
        with(&|v| v["custom"][0] = json!("Marks")),
        with(&|v| v["custom"][0]["name"] = json!("  ")),
        with(&|v| {
            v["custom"][0].as_object_mut().unwrap().remove("name");
        }),
        with(&|v| v["custom"][1]["name"] = json!("marks")),
        with(&|v| v["custom"][0]["characters"] = json!(["※"])),
        with(&|v| v["custom"][0]["characters"] = json!("※※")),
        with(&|v| v["custom"][0]["characters"] = json!("A\n")),
        with(&|v| v["custom"][0]["characters"] = json!("😀")),
        with(&|v| v["custom"][0]["characters"] = json!(many.clone())),
        with(&|v| v["custom"] = json!(sets.clone())),
        with(&|v| v["custom"][0]["size"] = json!(5)),
        with(&|v| v["custom"][0]["size"] = json!("50")),
        with(&|v| v["custom"][0]["scaleAtCenter"] = json!(true)),
        with(&|v| v["custom"][0]["scaleAtCenter"] = json!(false)),
        with(&|v| v["custom"][0]["font"] = json!("")),
        with(&|v| v["custom"][0]["font"] = json!("CF Sets Base")),
        with(&|v| v["custom"][0]["width"] = json!(3)),
    ] {
        let e = s.execute("type.compositeFonts.set", &bad);
        assert!(e.is_err(), "accepted {bad}");
        assert_eq!(names(&s), ["CF Sets Base"]);
        assert_eq!(steps(&s), before);
    }
    // A set without characters is kept: it sets nothing.
    let ok = with(&|v| v["custom"][0]["characters"] = json!(""));
    s.execute("type.compositeFonts.set", &ok).unwrap();
    assert_eq!(s.doc().unwrap().doc.composite_fonts[0].custom[0].characters, "");
}

/// Export writes the custom character sets and Import reads them back; a file whose set is bad is
/// refused.
#[test]
fn custom_character_sets_export_and_import() {
    let mut s = session();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font_with_sets("CF Sets IO")]})).unwrap();
    let data = s.execute("type.compositeFonts.export", &json!({})).unwrap();
    let mut t = session();
    t.execute("type.compositeFonts.import", &json!({"data": data["data"]})).unwrap();
    assert_eq!(*t.doc().unwrap().doc.composite_fonts, *s.doc().unwrap().doc.composite_fonts);
    let text = data["data"].as_str().unwrap().replace("\"A only\"", "\"marks\"");
    let mut u = session();
    assert!(u.execute("type.compositeFonts.import", &json!({"data": text})).is_err());
    assert!(names(&u).is_empty());
    // Fonts whose file would be larger than Import reads are refused.
    let full: String = (0x4E00u32..).filter_map(char::from_u32).take(8192).collect();
    let sets: Vec<Value> = (0..64).map(|i| json!({"name": format!("S{i}"), "characters": full})).collect();
    let big: Vec<Value> = (0..3)
        .map(|i| {
            let mut f = font(&format!("CF Sets Big {i}"));
            f["custom"] = json!(sets);
            f
        })
        .collect();
    let e = s.execute("type.compositeFonts.export", &json!({"fonts": big})).unwrap_err();
    assert!(e.to_string().contains("4 MB"), "{e}");
}
