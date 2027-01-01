use serde_json::{Value, json};
use vectorcraft_addons::testing::font_sheet::{DEFAULT_TEXT, MAX_CHARS};
use vectorcraft_doc::{Node, NodeId, NodeKind, TextObject};
use vectorcraft_text::FontDb;

use super::COMMAND;
use crate::Session;

include!("../../../../tests/support/cmd/addons/typetools/font_sheet/tests.rs");

/// The bundled families, available on every platform.
const BUNDLED: [&str; 3] = ["Inter", "Source Serif 4", "JetBrains Mono"];

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

fn group(s: &Session, r: &Value) -> Node {
    s.doc().unwrap().doc.node(NodeId(r["id"].as_u64().unwrap())).unwrap().clone()
}

/// Each entry of the sheet `g`: its name and its type.
fn entries(g: &Node) -> Vec<(String, TextObject)> {
    g.children()
        .unwrap()
        .iter()
        .map(|n| match &n.kind {
            NodeKind::Text(t) => (n.name.clone().unwrap_or_default(), (**t).clone()),
            _ => panic!("a font sheet holds only type"),
        })
        .collect()
}

/// Where the first baseline of `t` starts.
fn origin(t: &TextObject) -> (f64, f64) {
    let [.., x, y] = t.xf.as_coeffs();
    (x, y)
}

#[test]
fn a_sheet_sets_the_text_in_each_family_labeled_in_columns_in_one_undo_step() {
    let mut s = session();
    let undo = steps(&s);
    let r = s.execute(COMMAND, &json!({"families": BUNDLED, "columns": 2, "size": 12, "gap": 10, "margin": 20, "text": "Hamburgefonstiv"})).unwrap();
    assert_eq!(r["count"], 3);
    assert_eq!(r["skipped"], json!([]));
    assert_eq!(r["artboards"], json!([]), "three entries fit on the artboard");
    assert_eq!(steps(&s), undo + 1, "one undo step");
    let g = group(&s, &r);
    assert_eq!(g.name.as_deref(), Some("Font Sheet"));
    assert_eq!(s.doc().unwrap().selection.objects, [g.id], "the sheet is selected");
    let e = entries(&g);
    assert_eq!(e.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), BUNDLED, "in the order given, each named after its font");
    for ((name, t), family) in e.iter().zip(BUNDLED) {
        assert_eq!(t.plain_text(), format!("{name}\nHamburgefonstiv"), "a label line, then the sample");
        let [label, sample] = &t.runs[..] else { panic!("a label run and a sample run: {:?}", t.runs.len()) };
        assert_eq!(sample.style.font_family, family);
        assert!((sample.style.size - 12.0).abs() < 1e-9 && (label.style.size - 9.0).abs() < 1e-9, "the label is set at 9 pt");
        assert_eq!(label.style.font_family, "Source Sans 3", "the label is in the normal type font");
    }
    // Down the first column, 9 + 18 + 10 pt apart, inside the 20 pt margin, the first baseline one label below the top.
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let (a, b) = (origin(&e[0].1), origin(&e[1].1));
    assert!((a.0 - board.x0 - 20.0).abs() < 1e-9 && (a.1 - board.y0 - 29.0).abs() < 1e-9, "{a:?}");
    assert!((b.0 - a.0).abs() < 1e-9 && (b.1 - a.1 - 37.0).abs() < 1e-9, "{b:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(g.id).is_none(), "undo removes the sheet");
}

#[test]
fn a_full_artboard_continues_on_new_artboards_to_the_right() {
    let mut s = session();
    let undo = steps(&s);
    // 400 pt tall less 2 × 100 pt of margin: 200 pt, room for two 72 pt entries (9 + 54 + 9).
    let r = s.execute(COMMAND, &json!({"families": BUNDLED, "columns": 1, "size": 36, "gap": 9, "margin": 100})).unwrap();
    assert_eq!(r["count"], 3);
    assert_eq!(r["artboards"], json!([1]), "the third entry goes on a new artboard");
    assert_eq!(steps(&s), undo + 1, "the new artboard is in the same undo step");
    let doc = &s.doc().unwrap().doc;
    let (first, added) = (doc.artboards[0].rect, doc.artboards[1].rect);
    assert!((added.x0 - first.x1 - 20.0).abs() < 1e-9 && (added.y0 - first.y0).abs() < 1e-9, "{added:?}");
    assert!((added.width() - first.width()).abs() < 1e-9 && (added.height() - first.height()).abs() < 1e-9, "the same size");
    let e = entries(&group(&s, &r));
    assert!((origin(&e[2].1).0 - added.x0 - 100.0).abs() < 1e-9, "inset by the margin on the new artboard");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 1, "undo removes the artboard too");

    // Without new artboards, the page after the first is laid out in the same place with none.
    let r = s.execute(COMMAND, &json!({"families": BUNDLED, "columns": 1, "size": 36, "gap": 9, "margin": 100, "newArtboards": false})).unwrap();
    assert_eq!(r["artboards"], json!([]));
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 1);
    let e = entries(&group(&s, &r));
    assert!((origin(&e[2].1).0 - added.x0 - 100.0).abs() < 1e-9);
}

#[test]
fn a_size_ladder_labels_each_point_size_and_prints_on_the_added_artboards() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 360, "height": 120})).unwrap();
    let undo = steps(&s);
    let r = s
        .execute(COMMAND, &json!({"families": ["Inter"], "text": "AVATAR office", "size": 0, "sizes": [12, 36, 24], "columns": 1, "margin": 12}))
        .unwrap();
    assert_eq!(r["count"], 3);
    assert_eq!(r["artboards"], json!([1, 2]));
    assert_eq!(steps(&s), undo + 1);
    let doc = &s.doc().unwrap().doc;
    let sheet = group(&s, &r);
    for (((name, text), size), board) in entries(&sheet).iter().zip([12.0, 36.0, 24.0]).zip(&doc.artboards) {
        assert_eq!(name, &format!("Inter · {size} pt"));
        assert_eq!(text.plain_text(), format!("{name}\nAVATAR office"));
        assert!((text.runs[1].style.size - size).abs() < 1e-9);
        let (x, y) = origin(text);
        let ink = text.cached_ink.unwrap().1.unwrap() + craft_geom::Vec2::new(x, y);
        assert!(board.rect.contains_rect(ink), "{ink:?} outside {:?}", board.rect);
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 1);
    assert!(s.doc().unwrap().doc.node(sheet.id).is_none());
}

#[test]
fn invalid_font_sheet_sizes_do_not_change_the_document() {
    let mut s = session();
    let before = s.doc().unwrap().doc.clone();
    let undo = steps(&s);
    for sizes in [json!([]), json!(12), json!(["24"]), json!([12, 12.0]), json!([0]), json!([1297]), json!([1, 2, 3, 4, 5, 6, 7, 8, 9])] {
        let error = s.execute(COMMAND, &json!({"families": ["Inter"], "sizes": sizes})).unwrap_err().to_string();
        assert!(error.contains("sizes"), "{error}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(steps(&s), undo);
    }
}

#[test]
fn a_filter_picks_families_and_all_styles_lists_each_style() {
    let mut s = session();
    let r = s.execute(COMMAND, &json!({"filter": "  sOURCE s ", "labels": false})).unwrap();
    let e = entries(&group(&s, &r));
    let names: Vec<&str> = e.iter().map(|(n, _)| n.as_str()).collect();
    assert!(e.len() >= 2 && names.len() == e.len(), "{names:?}");
    assert!(names.contains(&"Source Sans 3") && names.contains(&"Source Serif 4"), "{names:?}");
    assert!(names.iter().all(|n| n.to_lowercase().contains("source s")), "{names:?}");
    assert!(e.iter().all(|(_, t)| t.runs.len() == 1 && t.plain_text() == DEFAULT_TEXT), "no labels: the sample alone");

    let r = s.execute(COMMAND, &json!({"families": ["Source Sans 3"], "allStyles": true})).unwrap();
    let e = entries(&group(&s, &r));
    let styles: Vec<String> = vectorcraft_text::FontDb::global().styles("Source Sans 3");
    assert!(styles.len() > 1, "{styles:?}");
    assert_eq!(e.len(), styles.len(), "one entry for each style");
    for ((name, t), style) in e.iter().zip(&styles) {
        assert_eq!(name, &format!("Source Sans 3 {style}"));
        assert_eq!(&t.runs[1].style.font_style, style);
    }
}

/// Columns sit side by side, each `gap` apart and as wide as the room inside the margin allows.
#[test]
fn columns_share_the_room_inside_the_margin() {
    let mut s = session();
    // 400 pt less 2 × 50 pt of margin leaves 300 pt: eight 39 pt entries (9 + 18 + 12) fit in a column.
    let r = s.execute(COMMAND, &json!({"families": BUNDLED, "columns": 3, "margin": 50, "gap": 12})).unwrap();
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let e = entries(&group(&s, &r));
    // The first column fills before the second starts, so all three share it.
    let xs: Vec<f64> = e.iter().map(|(_, t)| origin(t).0).collect();
    assert!(!xs.is_empty(), "the sheet has entries");
    assert!(xs.iter().all(|x| (x - board.x0 - 50.0).abs() < 1e-9), "{xs:?}");
    // One row per column: each entry starts a column, (500 − 2 × 12) / 3 wide plus the gap apart.
    let r = s.execute(COMMAND, &json!({"families": BUNDLED, "columns": 3, "margin": 50, "gap": 12, "size": 150})).unwrap();
    let e = entries(&group(&s, &r));
    let step = (500.0 - 24.0) / 3.0 + 12.0;
    for (i, (_, t)) in e.iter().enumerate() {
        let (x, y) = origin(t);
        assert!((x - board.x0 - 50.0 - i as f64 * step).abs() < 1e-9 && (y - board.y0 - 59.0).abs() < 1e-9, "entry {i}: {x}, {y}");
    }
    assert_eq!(r["artboards"], json!([]));
}

/// The journal records the active artboard, so a replay in a new session lays the sheet out on the
/// same one; an action leaves it out, and a named artboard goes ahead of it.
#[test]
fn the_journal_records_the_artboard_the_sheet_was_laid_out_on() {
    let mut s = session();
    s.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 300, "height": 300})).unwrap();
    let second = s.doc().unwrap().doc.artboards[1].clone();
    s.doc_mut().unwrap().active_artboard = Some(second.id);
    let start = s.journal.len();
    let params = json!({"families": ["Inter"], "margin": 10});
    let r = s.execute(COMMAND, &params).unwrap();
    let e = entries(&group(&s, &r));
    assert!((origin(&e[0].1).0 - second.rect.x0 - 10.0).abs() < 1e-9, "on the active artboard");
    let (id, recorded) = s.journal.last().unwrap().clone();
    assert_eq!((id.as_str(), &recorded["activeArtboard"]), (COMMAND, &json!(1)));
    assert_eq!(s.journal_for_action(start)[0].1.get("activeArtboard"), None, "an action uses the artboard active when it plays");

    // A replay in a session whose view has no active artboard uses the recorded one.
    let mut fresh = session();
    fresh.execute("artboard.new", &json!({"x": 700, "y": 0, "width": 300, "height": 300})).unwrap();
    let r = fresh.replay(COMMAND, &recorded).unwrap();
    let e = entries(&group(&fresh, &r));
    assert!((origin(&e[0].1).0 - second.rect.x0 - 10.0).abs() < 1e-9, "the replay lays it out on the recorded artboard");
    // A named artboard goes ahead of the recorded one.
    let r = fresh.execute(COMMAND, &json!({"families": ["Inter"], "margin": 10, "artboard": 0, "activeArtboard": 1})).unwrap();
    let e = entries(&group(&fresh, &r));
    let first = fresh.doc().unwrap().doc.artboards[0].rect;
    assert!((origin(&e[0].1).0 - first.x0 - 10.0).abs() < 1e-9);
    assert!(fresh.execute(COMMAND, &json!({"families": ["Inter"], "artboard": 5})).is_err(), "no such artboard");
}

/// A right-to-left sample starts at its column's left edge like any other, so it stays inside its column.
#[test]
fn a_right_to_left_sample_stays_inside_its_column() {
    let mut s = session();
    let rtl = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}";
    let board = s.doc().unwrap().doc.artboards[0].rect;
    // Alone, and under a left-to-right label: each line starts at the column's left edge.
    for labels in [false, true] {
        let r = s.execute(COMMAND, &json!({"families": BUNDLED, "columns": 3, "margin": 50, "gap": 12, "labels": labels, "text": rtl})).unwrap();
        assert_eq!(r["fallback"], json!(BUNDLED), "no bundled font has Hebrew glyphs, so each entry is named");
        assert!(r["warning"].as_str().is_some_and(|w| w.contains("lack glyphs") && w.contains("Inter")), "{r}");
        for (name, t) in &entries(&group(&s, &r)) {
            let x = origin(t).0;
            assert!((x - board.x0 - 50.0).abs() < 1e-9, "{name}: {x}");
            let layout = vectorcraft_text::layout(FontDb::global(), t);
            for line in &layout.lines {
                let left = x + line.x0;
                assert!(left > board.x0 + 50.0 - 1e-6, "{name}, labels {labels}: a line starts at {left}, left of the column's edge");
            }
        }
    }
}

#[test]
fn a_variation_selector_does_not_require_a_separate_glyph() {
    let mut s = session();
    let face = FontDb::global().face("Inter", "Regular").unwrap();
    assert!(face.covers('A'));
    assert!(!face.covers('\u{fe0f}'));
    let text = "A\u{fe0f}";
    let r = s.execute(COMMAND, &json!({"families": ["Inter"], "labels": false, "text": text})).unwrap();
    assert_eq!(r["count"], 1);
    assert_eq!(r["skipped"], json!([]));
    assert_eq!(r["fallback"], json!([]));
    assert!(r.get("warning").is_none(), "{r}");
    let e = entries(&group(&s, &r));
    assert_eq!(e.len(), 1);
    assert_eq!(e[0].1.plain_text(), text);
}

#[test]
fn coverage_uses_the_samples_numeral_system() {
    let mut s = session();
    let face = FontDb::global().face("Inter", "Regular").unwrap();
    assert!(face.covers('1'));
    assert!(!face.covers('\u{661}'));
    for (digits, text, missing) in [("hindi", "1", true), ("arabic", "\u{661}", false)] {
        s.execute("charStyle.edit", &json!({"name": "[Normal Character Style]", "to": "[Normal Character Style]", "attrs": {"digits": digits}}))
            .unwrap();
        let r = s.execute(COMMAND, &json!({"families": ["Inter"], "labels": false, "text": text})).unwrap();
        assert_eq!(r["count"], 1);
        assert_eq!(r["skipped"], json!([]));
        assert_eq!(r["fallback"], if missing { json!(["Inter"]) } else { json!([]) }, "{digits}: {r}");
        if missing {
            assert!(r["warning"].as_str().is_some_and(|w| w.contains("lack glyphs") && w.contains("Inter")), "{r}");
        } else {
            assert!(r.get("warning").is_none(), "{r}");
        }
        let e = entries(&group(&s, &r));
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].1.plain_text(), text);
        assert_eq!(e[0].1.runs[0].style.digits.id(), digits);
    }
}

/// All Caps in the normal character style draws the sample in capitals, so a font with a lowercase
/// letter but not its capital is named in `fallback`, plain and composite fonts alike.
#[test]
fn coverage_checks_the_capitals_all_caps_draws() {
    let mut s = session();
    let face = FontDb::global().face("Inter", "Regular").unwrap();
    let lower = (0x80..0x3000u32)
        .filter_map(char::from_u32)
        .find(|&c| {
            let mut up = c.to_uppercase();
            face.covers(c) && up.len() == 1 && up.next().is_some_and(|u| u != c && !face.covers(u))
        })
        .unwrap_or_else(|| panic!("Inter has no lowercase letter without its capital"));
    let font = json!({"name": "CF Sheet Caps", "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": "Inter"}}});
    s.execute("type.compositeFonts.set", &json!({"fonts": [font]})).unwrap();
    let text = lower.to_string();
    let r = s.execute(COMMAND, &json!({"families": ["Inter", "CF Sheet Caps"], "labels": false, "text": text})).unwrap();
    assert_eq!(r["fallback"], json!([]), "{lower:?}: {r}");
    s.execute("charStyle.edit", &json!({"name": "[Normal Character Style]", "to": "[Normal Character Style]", "attrs": {"all_caps": true}})).unwrap();
    let r = s.execute(COMMAND, &json!({"families": ["Inter", "CF Sheet Caps"], "labels": false, "text": text})).unwrap();
    assert_eq!((&r["count"], &r["skipped"]), (&json!(2), &json!([])), "{r}");
    assert_eq!(r["fallback"], json!(["Inter", "CF Sheet Caps"]), "{lower:?}: {r}");
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("lack glyphs")), "{r}");
    let e = entries(&group(&s, &r));
    assert!(e[0].1.runs[0].style.all_caps);
    assert_eq!(e[0].1.plain_text(), text, "the sample keeps its own case");
    // Layout picks the font for the capitals drawn, so a font that has them draws a character it
    // lacks as typed.
    let uncased = (0x80..0x3000u32)
        .filter_map(char::from_u32)
        .find(|&c| {
            let up: String = c.to_uppercase().collect();
            !face.covers(c) && up != c.to_string() && up.chars().all(|u| face.covers(u))
        })
        .unwrap_or_else(|| panic!("Inter has every character whose capitals it has"));
    let r = s.execute(COMMAND, &json!({"families": ["Inter", "CF Sheet Caps"], "labels": false, "text": uncased.to_string()})).unwrap();
    assert_eq!((&r["fallback"], r.get("warning")), (&json!([]), None), "{uncased:?}: {r}");
    let e = entries(&group(&s, &r));
    let drawn = vectorcraft_text::layout(FontDb::global(), &e[0].1);
    assert!(!drawn.glyphs.is_empty() && drawn.glyphs.iter().all(|g| g.font_id == face.id() && g.gid != 0), "{uncased:?}");
    // Without All Caps the same sample falls back.
    s.execute("charStyle.edit", &json!({"name": "[Normal Character Style]", "to": "[Normal Character Style]", "attrs": {"all_caps": false}}))
        .unwrap();
    let r = s.execute(COMMAND, &json!({"families": ["Inter", "CF Sheet Caps"], "labels": false, "text": uncased.to_string()})).unwrap();
    assert_eq!(r["fallback"], json!(["Inter", "CF Sheet Caps"]), "{uncased:?}: {r}");
}

/// Small Caps in the normal character style draws lowercase letters as capitals too, so a font with
/// a lowercase letter but not its capital is named in `fallback`, plain and composite fonts alike.
#[test]
fn coverage_checks_the_capitals_small_caps_draws() {
    let mut s = session();
    let face = FontDb::global().face("Inter", "Regular").unwrap();
    let lower = (0x80..0x3000u32)
        .filter_map(char::from_u32)
        .find(|&c| {
            let mut up = c.to_uppercase();
            c.is_lowercase() && face.covers(c) && up.len() == 1 && up.next().is_some_and(|u| u != c && !face.covers(u))
        })
        .unwrap_or_else(|| panic!("Inter has no lowercase letter without its capital"));
    let font = json!({"name": "CF Sheet Small Caps", "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": "Inter"}}});
    s.execute("type.compositeFonts.set", &json!({"fonts": [font]})).unwrap();
    let text = lower.to_string();
    let families = json!(["Inter", "CF Sheet Small Caps"]);
    let r = s.execute(COMMAND, &json!({"families": families, "labels": false, "text": text})).unwrap();
    assert_eq!(r["fallback"], json!([]), "{lower:?}: {r}");
    s.execute("charStyle.edit", &json!({"name": "[Normal Character Style]", "to": "[Normal Character Style]", "attrs": {"small_caps": 70}})).unwrap();
    let r = s.execute(COMMAND, &json!({"families": families, "labels": false, "text": text})).unwrap();
    assert_eq!((&r["count"], &r["skipped"]), (&json!(2), &json!([])), "{r}");
    let e = entries(&group(&s, &r));
    assert_eq!(e.len(), 2);
    assert!(e[0].1.runs[0].style.small_caps.is_some());
    assert_eq!(r["fallback"], families, "{lower:?}: {r}");
    // A font that has the capitals draws a lowercase letter it lacks as typed.
    let uncased = (0x80..0x3000u32)
        .filter_map(char::from_u32)
        .find(|&c| c.is_lowercase() && !face.covers(c) && c.to_uppercase().all(|u| u != c && face.covers(u)))
        .unwrap_or_else(|| panic!("Inter has every lowercase letter whose capitals it has"));
    let r = s.execute(COMMAND, &json!({"families": families, "labels": false, "text": uncased.to_string()})).unwrap();
    assert_eq!((&r["fallback"], r.get("warning")), (&json!([]), None), "{uncased:?}: {r}");
}

#[test]
fn coverage_uses_composed_letters_in_the_sample() {
    const FAMILY: &str = "Composed Sheet Test";
    let font = vectorcraft_text::test_fonts::limited_font(FAMILY, "ComposedSheetTest-Regular", "eé").unwrap();
    assert_eq!(FontDb::global().add_font(font), 1);
    let mut s = session();
    for (text, fallback) in [("e\u{301}", json!([])), ("e\u{302}", json!([FAMILY]))] {
        let r = s.execute(COMMAND, &json!({"families": [FAMILY], "labels": false, "text": text})).unwrap();
        assert_eq!(r["fallback"], fallback, "{text:?}");
    }
}

#[test]
fn bad_params_are_refused_without_a_change() {
    let mut s = session();
    let before = steps(&s);
    let long = "x".repeat(MAX_CHARS + 1);
    for bad in [
        json!({"text": ""}),
        json!({"text": "   "}),
        json!({"text": "two\nlines"}),
        json!({"text": "two\u{2028}lines"}),
        json!({"text": "two\u{2029}paragraphs"}),
        json!({"text": long}),
        json!({"text": 5}),
        json!({"size": 0.5}),
        json!({"size": "12"}),
        json!({"columns": 0}),
        json!({"columns": 1.5}),
        json!({"gap": -1}),
        json!({"margin": 2000}),
        json!({"margin": 300}),
        json!({"columns": 50, "gap": 1000}),
        json!({"filter": "no family is called this"}),
        json!({"filter": 3}),
        json!({"families": []}),
        json!({"families": "Inter"}),
        json!({"families": ["Inter", "inter"]}),
        json!({"families": ["No Such Family Anywhere"]}),
        json!({"families": [""]}),
        json!({"families": ["Inter"], "filter": "Inter"}),
        json!({"families": ["Inter"], "filter": ""}),
        json!({"families": ["Inter"], "filter": "  "}),
        json!({"labels": "yes"}),
        json!({"allStyles": 1}),
        json!({"newArtboards": "no"}),
    ] {
        assert!(s.execute(COMMAND, &bad).is_err(), "{bad}");
    }
    assert_eq!(steps(&s), before);
    let layers = &s.doc().unwrap().doc.layers;
    assert!(!layers.is_empty(), "the document keeps its layers");
    assert!(layers.iter().all(|l| l.children().is_none_or(|c| c.is_empty())), "nothing was drawn");
}

/// Fonts left out are named in the warning, the first five of them, with a count of the rest.
#[test]
fn fonts_left_out_are_named_in_a_warning() {
    let names = |n: usize| (1..=n).map(|i| format!("Font {i}")).collect::<Vec<_>>();
    assert_eq!(super::skipped_warning(&[]), None);
    assert_eq!(super::skipped_warning(&names(2)).as_deref(), Some("2 font(s) could not be loaded and were left out: Font 1, Font 2"));
    assert_eq!(
        super::skipped_warning(&names(7)).as_deref(),
        Some("7 font(s) could not be loaded and were left out: Font 1, Font 2, Font 3, Font 4, Font 5 and 2 more")
    );
    let fallback = super::fallback_warning(&names(7)).unwrap();
    assert!(fallback.starts_with("7 font(s) ") && fallback.ends_with(": Font 1, Font 2, Font 3, Font 4, Font 5 and 2 more"), "{fallback}");
    let mut s = session();
    let r = s.execute(COMMAND, &json!({"families": ["Inter"]})).unwrap();
    assert!(r.get("warning").is_none(), "nothing left out: no warning");
}

/// A family the font menus list whose file no longer reads as a font is left out, as is a style
/// that would be drawn in another style of its family; the rest of the sheet is made.
#[test]
fn fonts_that_do_not_load_are_left_out_and_named() {
    use vectorcraft_text::test_fonts::named_copy;
    let dir = vectorcraft_testkit::temp_dir("font-sheet-unreadable");
    let file = |family: &str, style: &str| dir.join(format!("{}-{style}.ttf", family.replace(' ', "")));
    for (family, style) in [("Sheet Gone", "Regular"), ("Sheet Half", "Regular"), ("Sheet Half", "Bold")] {
        let postscript = format!("{}-{style}", family.replace(' ', ""));
        std::fs::write(file(family, style), named_copy(false, (family, style, "Version 1.000", &postscript)).unwrap()).unwrap();
    }
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    // Cataloged while every file reads; then two of them stop reading as fonts.
    assert_eq!(db.styles("Sheet Half").len(), 2, "{:?}", db.styles("Sheet Half"));
    assert!(db.menu_family_list().iter().any(|f| f == "Sheet Gone"));
    for (family, style) in [("Sheet Gone", "Regular"), ("Sheet Half", "Bold")] {
        std::fs::write(file(family, style), b"not a font").unwrap();
    }
    let mut s = session();
    let r = super::font_sheet_in(&mut s, &json!({"families": ["Sheet Gone", "Inter"]}), &db).unwrap();
    assert_eq!(r["skipped"], json!(["Sheet Gone"]), "drawn in the fallback font, it is left out: {r}");
    assert_eq!(r["count"], 1);
    assert_eq!(r["warning"], "1 font(s) could not be loaded and were left out: Sheet Gone");
    assert_eq!(entries(&group(&s, &r)).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Inter"]);
    let r = super::font_sheet_in(&mut s, &json!({"families": ["Sheet Half"], "allStyles": true}), &db).unwrap();
    assert_eq!(r["skipped"], json!(["Sheet Half Bold"]), "drawn in its Regular, the Bold is left out: {r}");
    assert_eq!(entries(&group(&s, &r)).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Sheet Half Regular"]);
    // Nothing that loads: an error, with nothing changed.
    let before = steps(&s);
    assert!(super::font_sheet_in(&mut s, &json!({"families": ["Sheet Gone"]}), &db).is_err());
    assert_eq!(steps(&s), before);
}

/// A sheet that leaves a font out and keeps one without glyphs for the sample gives each warning by itself beside the
/// two joined.
#[test]
fn a_sheet_lists_each_of_its_warnings() {
    use vectorcraft_text::test_fonts::named_copy;
    let dir = vectorcraft_testkit::temp_dir("font-sheet-warnings");
    let file = dir.join("SheetLost-Regular.ttf");
    std::fs::write(&file, named_copy(false, ("Sheet Lost", "Regular", "Version 1.000", "SheetLost-Regular")).unwrap()).unwrap();
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    assert!(db.menu_family_list().iter().any(|f| f == "Sheet Lost"));
    std::fs::write(&file, b"not a font").unwrap();
    let mut s = session();
    let r = super::font_sheet_in(&mut s, &json!({"families": ["Sheet Lost", "Inter"], "text": "\u{5d0}\u{5d1}"}), &db).unwrap();
    assert_eq!((&r["skipped"], &r["fallback"]), (&json!(["Sheet Lost"]), &json!(["Inter"])), "{r}");
    let details = [super::skipped_warning(&["Sheet Lost".into()]).unwrap(), super::fallback_warning(&["Inter".into()]).unwrap()];
    assert_eq!(r["warningDetails"], json!(details), "{r}");
    assert_eq!(r["warning"], details.join("; "));
}

/// Where the ink of `t` starts and ends down the page.
fn ink_rows(t: &TextObject) -> (f64, f64) {
    let (_, y) = origin(t);
    let b = vectorcraft_text::layout(FontDb::global(), t).ink_bounds().unwrap();
    (y + b.y0, y + b.y1)
}

/// The stroke that [Normal Character Style] gives new type counts as ink: it stays inside the
/// margin, off the entry below and off the sample's own label.
#[test]
fn rows_leave_room_for_the_stroke_of_the_normal_character_style() {
    let mut s = session();
    let attrs = json!({"stroke": {"type": "solid", "color": {"model": "gray", "k": 1.0}}, "stroke_width": 40.0});
    s.execute("charStyle.setAttrs", &json!({"name": "[Normal Character Style]", "attrs": attrs})).unwrap();
    let p = json!({"families": ["Inter", "Source Serif 4"], "columns": 1, "size": 12, "gap": 10, "margin": 20, "text": "Hamburg"});
    let r = s.execute(COMMAND, &p).unwrap();
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let e = entries(&group(&s, &r));
    let sample = &e[0].1.runs[1].style;
    assert!((sample.stroke_outset() - 20.0).abs() < 1e-9, "the sample has the stroke: {}", sample.stroke_outset());
    let label = e[0].1.runs[0].style.stroke_outset();
    let ((top0, bottom0), (top1, _)) = (ink_rows(&e[0].1), ink_rows(&e[1].1));
    assert!(top0 - label >= board.y0 + 20.0 - 1e-6, "the first entry reaches into the margin: {top0}");
    assert!(top1 - label >= bottom0 + 20.0 - 1e-6, "the second entry overlaps the first: {top1} < {bottom0}");
}

/// A composite font whose Roman part sets the sample at four times its size gets rows as tall as
/// its laid-out ink: the first entry stays inside the margin, the second starts below the first,
/// and each sample starts below its own label.
#[test]
fn rows_fit_the_laid_out_ink_of_a_composite_font() {
    let mut s = session();
    let big = |name: &str| json!({"name": name, "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": "Inter", "size": 400}}});
    s.execute("type.compositeFonts.set", &json!({"fonts": [big("CF Sheet Big A"), big("CF Sheet Big B")]})).unwrap();
    let p = json!({"families": ["CF Sheet Big A", "CF Sheet Big B"], "columns": 1, "size": 12, "gap": 10, "margin": 20, "text": "Hamburg"});
    let r = s.execute(COMMAND, &p).unwrap();
    assert_eq!((&r["count"], &r["skipped"]), (&json!(2), &json!([])), "{r}");
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let e = entries(&group(&s, &r));
    let ((top0, bottom0), (top1, _)) = (ink_rows(&e[0].1), ink_rows(&e[1].1));
    assert!(top0 >= board.y0 + 20.0 - 1e-6, "the first entry reaches into the margin: {top0}");
    assert!(top1 >= bottom0 - 1e-6, "the second entry overlaps the first: {top1} < {bottom0}");
    for (name, t) in &e {
        let mut label = t.clone();
        label.runs.truncate(1);
        let mut sample = t.clone();
        sample.runs.remove(0);
        let (y0, y1) = (t.cached_baselines[0].0.y, t.cached_baselines[1].0.y);
        let label_bottom = y0 + vectorcraft_text::layout(FontDb::global(), &label).ink_bounds().unwrap().y1;
        let sample_top = y1 + vectorcraft_text::layout(FontDb::global(), &sample).ink_bounds().unwrap().y0;
        assert!(sample_top >= label_bottom - 1e-6, "{name}: the sample reaches into its label: {sample_top} < {label_bottom}");
    }
}

/// A composite font named in other letter case, accented letters included, is found by its own name.
#[test]
fn a_composite_font_named_in_other_case_is_set() {
    let mut s = session();
    let font = json!({"name": "\u{c9}preuve Sheet", "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": "Inter"}}});
    s.execute("type.compositeFonts.set", &json!({"fonts": [font]})).unwrap();
    let r = s.execute(COMMAND, &json!({"families": ["\u{e9}preuve sheet"], "text": "Hamburg"})).unwrap();
    assert_eq!((r["skipped"].clone(), r["count"].clone()), (json!([]), json!(1)), "{r}");
    assert_eq!(entries(&group(&s, &r))[0].0, "\u{c9}preuve Sheet");
    let twice = s.execute(COMMAND, &json!({"families": ["\u{c9}preuve Sheet", "\u{e9}PREUVE SHEET"]})).unwrap_err().to_string();
    assert!(twice.contains("twice"), "{twice}");
}

/// A composite font whose part setting the sample names a font that doesn't load is left out and
/// named, as a family that doesn't load is.
#[test]
fn a_composite_font_with_a_missing_part_is_left_out() {
    let mut s = session();
    let font = json!({"name": "CF Sheet Gone", "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": "No Such Sheet Font"}}});
    s.execute("type.compositeFonts.set", &json!({"fonts": [font]})).unwrap();
    let r = s.execute(COMMAND, &json!({"families": ["CF Sheet Gone", "Inter"], "text": "Hamburg"})).unwrap();
    assert_eq!(r["skipped"], json!(["CF Sheet Gone"]), "{r}");
    assert_eq!(r["count"], 1);
    assert_eq!(entries(&group(&s, &r)).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Inter"]);
}

#[test]
fn a_composite_font_with_an_unavailable_part_style_is_left_out() {
    let mut s = session();
    let font = json!({
        "name": "CF Sheet Missing Style",
        "parts": {
            "kanji": {"font": "Source Sans 3"},
            "roman": {"font": "Inter", "style": "No Such Sheet Style"}
        }
    });
    s.execute("type.compositeFonts.set", &json!({"fonts": [font]})).unwrap();
    let coverage = FontDb::global().composite_coverage("CF Sheet Missing Style", &["Hamburg"]).unwrap();
    assert_eq!(coverage.status, vectorcraft_text::FontMatch::Style);
    let r = s.execute(COMMAND, &json!({"families": ["CF Sheet Missing Style", "Inter"], "text": "Hamburg"})).unwrap();
    assert_eq!(r["skipped"], json!(["CF Sheet Missing Style"]));
    assert_eq!(r["count"], 1);
    assert_eq!(r["warning"], "1 font(s) could not be loaded and were left out: CF Sheet Missing Style");
    assert_eq!(entries(&group(&s, &r)).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Inter"]);
    let before = (s.doc().unwrap().doc.clone(), steps(&s));
    assert!(s.execute(COMMAND, &json!({"families": ["CF Sheet Missing Style"], "text": "Hamburg"})).is_err());
    assert_eq!(s.doc().unwrap().doc, before.0);
    assert_eq!(steps(&s), before.1);
}

/// A composite font whose parts load but lack a glyph the sample needs stays on the sheet and is
/// named in `fallback`, as a plain font is.
#[test]
fn a_composite_font_lacking_a_sample_glyph_is_named_as_a_fallback() {
    let mut s = session();
    let font = json!({"name": "CF Sheet Lacking", "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": "Inter"}}});
    s.execute("type.compositeFonts.set", &json!({"fonts": [font]})).unwrap();
    let rtl = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}";
    let coverage = FontDb::global().composite_coverage("CF Sheet Lacking", &[rtl]).unwrap();
    assert_eq!(coverage.status, vectorcraft_text::FontMatch::Exact);
    assert!(!coverage.lacking.is_empty());
    let r = s.execute(COMMAND, &json!({"families": ["CF Sheet Lacking"], "text": rtl})).unwrap();
    assert_eq!((&r["count"], &r["skipped"]), (&json!(1), &json!([])), "{r}");
    assert_eq!(r["fallback"], json!(["CF Sheet Lacking"]), "{r}");
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("lack glyphs") && w.contains("CF Sheet Lacking")), "{r}");
    // A variation selector needs no glyph of its own, and digits are checked in the sample's numeral system.
    let r = s.execute(COMMAND, &json!({"families": ["CF Sheet Lacking"], "text": "A\u{fe0f}"})).unwrap();
    assert_eq!(r["fallback"], json!([]), "{r}");
    s.execute("charStyle.edit", &json!({"name": "[Normal Character Style]", "to": "[Normal Character Style]", "attrs": {"digits": "hindi"}}))
        .unwrap();
    let r = s.execute(COMMAND, &json!({"families": ["CF Sheet Lacking"], "text": "1"})).unwrap();
    assert_eq!(r["fallback"], json!(["CF Sheet Lacking"]), "{r}");
}

#[test]
fn labels_without_overlap_need_no_additional_layouts() {
    use vectorcraft_text::test_fonts::{ink_work_on_this_thread, layouts_on_this_thread};

    let mut counts = vec![];
    for labels in [false, true] {
        let mut s = session();
        let before = layouts_on_this_thread();
        let ink_before = ink_work_on_this_thread();
        let r = s.execute(COMMAND, &json!({"families": BUNDLED, "text": "Hamburg", "labels": labels})).unwrap();
        let ink_after = ink_work_on_this_thread();
        counts.push(layouts_on_this_thread() - before);
        assert_eq!(r["count"], BUNDLED.len());
        let mut outlines = 0;
        for (_, t) in entries(&group(&s, &r)) {
            assert!(t.cached_ink.unwrap().1.is_some());
            assert_eq!(t.cached_baselines.len(), if labels { 2 } else { 1 });
            let layout = vectorcraft_text::layout(FontDb::global(), &t);
            outlines += layout.glyphs.iter().chain(&layout.ruby).filter(|glyph| !glyph.outline.elements().is_empty()).count() as u64;
            assert_eq!(t.cached_ink.unwrap().1, vectorcraft_render::effects::preview::laid_out_ink(&layout, &t));
        }
        assert_eq!(ink_after.0 - ink_before.0, outlines, "each glyph outline is measured once");
        assert_eq!(ink_after.1 - ink_before.1, BUNDLED.len() as u64, "decorations are measured once per entry");
    }
    assert!(counts[0] > 0);
    assert_eq!(counts[1], counts[0], "labels that fit must not cause separate label and sample layouts");
}

#[test]
fn reused_font_sheet_ink_includes_decorations_and_handles_blank_runs() {
    use vectorcraft_doc::{CharStyle, TextRun};

    for text in ["Hamburg", " "] {
        for labels in [false, true] {
            let style = CharStyle { font_family: "Inter".into(), size: 12.0, underline: true, strikethrough: true, ..Default::default() };
            let sample = TextRun::new(text, style.clone());
            let (first, more) = if labels { (TextRun::new("Font\n", style), Some(sample)) } else { (sample, None) };
            let t = super::laid_out(first, more, false);
            let layout = vectorcraft_text::layout(FontDb::global(), &t);
            let bars = vectorcraft_text::decorations(&layout, FontDb::global(), &t);
            assert!(!bars.is_empty(), "the entry includes underline and strikethrough bars");
            let ink = t.cached_ink.unwrap().1;
            assert_eq!(ink, vectorcraft_render::effects::preview::laid_out_ink(&layout, &t));
            let ink = ink.unwrap();
            for (_, bar) in bars {
                let bounds = craft_geom::Shape::bounding_box(&bar);
                assert!(ink.x0 <= bounds.x0 && ink.y0 <= bounds.y0 && ink.x1 >= bounds.x1 && ink.y1 >= bounds.y1);
            }
        }
    }
}

#[test]
fn it_needs_a_document() {
    let mut s = Session::new();
    assert!(s.execute(COMMAND, &json!({})).is_err());
}

#[test]
fn a_locked_layer_takes_no_sheet() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("layer.setProps", &json!({"id": layer.0, "locked": true})).unwrap();
    let before = steps(&s);
    assert!(s.execute(COMMAND, &json!({"families": ["Inter"]})).is_err());
    assert_eq!(steps(&s), before);
}

#[test]
fn a_locked_current_layer_sends_the_sheet_to_the_topmost_editable_layer() {
    let mut s = session();
    let editable = s.doc().unwrap().doc.layers[0].id;
    let locked = NodeId(s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("layer.setProps", &json!({"id": locked.0, "locked": true})).unwrap();
    let r = s.execute(COMMAND, &json!({"families": ["Inter"]})).unwrap();
    let gid = NodeId(r["id"].as_u64().unwrap());
    let doc = &s.doc().unwrap().doc;
    let holds = |layer: NodeId| doc.children(Some(layer)).is_some_and(|c| c.iter().any(|n| n.id == gid));
    assert!(holds(editable), "the sheet goes to the layer that is shown and unlocked");
    assert!(!holds(locked));
}
