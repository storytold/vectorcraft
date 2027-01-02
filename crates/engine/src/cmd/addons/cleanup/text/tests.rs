//! Artwork Cleanup's text tools: pieces stay where their glyphs were drawn and keep their styles,
//! each command is one undo step and refuses cleanly when there is nothing to do.

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind, TextObject};

use crate::{EngineError, Session};

include!("../../../../tests/support/cmd/addons/cleanup/text/tests.rs");

fn thread_scans() -> usize {
    super::THREAD_SCANS.with(|c| c.get())
}

/// A run drawn by an embedded face uses no composite parts, even when its family names a composite.
#[test]
fn embedded_faces_leave_composite_parts_unused() {
    use craft_geom::{Rect, Shape};
    use vectorcraft_doc::{CharStyle, CompositeFont, FILE_FONT_MIME, FileFont, FileFonts, ImageBlob};
    use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};

    const FAMILY: &str = "Embedded Composite Cleanup";
    let db = FontDb::with_font_dirs(vec![]);
    let font = [CompositeFont::new(FAMILY, "No Such Composite Part", "Regular")];
    let _fonts = db.lend_document_composite_fonts(&font);
    let style = CharStyle { font_family: FAMILY.into(), ..Default::default() };
    let mut t = TextObject::point(Point::ZERO, "x", style);
    assert!(!super::part_fonts(&db, &t)[0].is_empty());

    let info = FileFontInfo { family: FAMILY.into(), style: "Regular".into(), ..Default::default() };
    let glyph = FileGlyph { ch: 'x', outline: Rect::new(0.0, 0.0, 600.0, 700.0).to_path(0.1), advance: 700.0 };
    let blob = ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &[glyph]).unwrap());
    let file = FileFont { family: FAMILY.into(), style: "Regular".into(), key: "carried".into() };
    t.file_fonts = Some(Box::new(FileFonts::new(vec![file], "x")));
    assert!(db.bind_file_fonts(&mut t, |_| Some(&blob)));
    assert!(db.file_faces(&t)[0].is_some());
    assert!(super::part_fonts(&db, &t)[0].is_empty());
}

/// Type that an embedded face draws keeps its PostScript name, which the installed face of its family does
/// not have. Drawn in the installed face, the same type takes the replacement font, and so does type of a
/// family that is not installed, also while an embedded face draws it.
#[test]
fn a_kept_name_is_not_missing_while_an_embedded_face_draws_it() {
    use craft_geom::{Rect, Shape};
    use vectorcraft_doc::{CharStyle, FILE_FONT_MIME, FileFont, FileFonts, ImageBlob};
    use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};

    const STYLE: &str = "Kept Name";
    let db = FontDb::global();
    let to = super::Replacement { db, family: "Source Sans 3".into(), composite: false };
    for (family, taken) in [("Inter", false), ("No Such Embedded Family", true)] {
        let style =
            CharStyle { font_family: family.into(), font_style: STYLE.into(), font_postscript: Some("Kept-Name".into()), ..Default::default() };
        let mut t = TextObject::point(Point::ZERO, "x", style);
        assert_eq!(to.taken(&t), [true], "{family}");

        let info = FileFontInfo { family: family.into(), style: STYLE.into(), ..Default::default() };
        let glyph = FileGlyph { ch: 'x', outline: Rect::new(0.0, 0.0, 600.0, 700.0).to_path(0.1), advance: 700.0 };
        let blob = ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &[glyph]).unwrap());
        let file = FileFont { family: family.into(), style: STYLE.into(), key: "kept-name".into() };
        t.file_fonts = Some(Box::new(FileFonts::new(vec![file], "x")));
        assert!(db.bind_file_fonts(&mut t, |_| Some(&blob)), "{family}");
        assert!(db.file_faces(&t)[0].is_some(), "{family}");
        assert_eq!(to.taken(&t), [taken], "{family}");
    }
}

/// Threaded frames in the selection stay as they are and are reported as skipped; the other type
/// is broken. The document's threads are gone through once for the whole selection, not once
/// per object.
#[test]
fn break_text_skips_threaded_frames_and_reads_the_threads_once() {
    let mut s = session();
    let (a, b) = threaded(&mut s, "Threaded story text");
    let mut plain = vec![];
    for i in 0..6 {
        plain.push(text(&mut s, json!({"x": 20, "y": 30 + 30 * i, "text": "Two words", "size": 14})));
    }
    let was = glyphs(&s, &plain);
    let frames = (obj(&s, a), obj(&s, b));
    let before = doc_json(&s);
    let steps = undo_steps(&s);
    let mut all = vec![a, b];
    all.extend(&plain);
    select(&mut s, &all);
    let scans = thread_scans();
    let r = s.execute("addon.cleanup.breakText", &json!({"by": "words"})).unwrap();
    assert_eq!(thread_scans() - scans, 1, "the threads are gone through once");
    assert_eq!(ids(&json!({"ids": r["skipped"]})), [a, b]);
    assert_eq!((obj(&s, a), obj(&s, b)), frames, "the threaded frames stay as they are");
    let pieces = ids(&r);
    assert_eq!(pieces.len(), 12);
    assert_eq!(s.doc().unwrap().selection.objects.len(), 12, "the pieces are selected");
    assert_same_places(&was, &glyphs(&s, &pieces));
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(doc_json(&s), before);
}

/// Remove Breaks reads a threaded story whose frames are all selected as one text and each other
/// object on its own, going through the document's threads once for the whole selection.
#[test]
fn remove_breaks_reads_the_threads_once() {
    let mut s = session();
    let (a, b) = threaded(&mut s, "one\ntwo");
    let mut plain = vec![];
    for i in 0..6 {
        plain.push(text(&mut s, json!({"x": 20, "y": 30 + 30 * i, "text": "a\nb", "size": 12})));
    }
    let mut all = vec![a, b];
    all.extend(&plain);
    select(&mut s, &all);
    let scans = thread_scans();
    let r = s.execute("addon.cleanup.removeBreaks", &json!({"kind": "paragraph"})).unwrap();
    assert_eq!(thread_scans() - scans, 1, "the threads are gone through once");
    assert_eq!(r["removed"], 7);
    assert_eq!(obj(&s, a).plain_text(), "one two");
    for id in plain {
        assert_eq!(obj(&s, id).plain_text(), "a b");
    }
}

/// Remove Breaks reads each named frame of a story that is not all named on its own, in the order
/// named and each once, as one undo step, and goes through that story's frames once for all of them.
#[test]
fn remove_breaks_goes_through_a_partly_named_story_once() {
    for (kind, brk) in [("line", '\u{2028}'), ("paragraph", '\n')] {
        let mut s = session();
        let a = text(&mut s, json!({"x": 10, "y": 20, "text": "a\u{2028}b\n".repeat(40), "size": 12, "area": {"width": 150, "height": 60}}));
        let mut roots = vec![a];
        for i in 0..4 {
            let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 100 + 70 * i, "width": 150, "height": 60})).unwrap();
            roots.push(NodeId(r["id"].as_u64().unwrap()));
        }
        select(&mut s, &roots);
        s.execute("text.thread.create", &json!({})).unwrap();
        let f = s.doc().unwrap().doc.text_threads[0].clone();
        assert_eq!(f.len(), 5);
        let named = [f[4], f[1], f[3]];
        let breaks: Vec<usize> = named.iter().map(|id| obj(&s, *id).plain_text().matches(brk).count()).collect();
        assert_eq!(breaks.len(), 3, "{kind}");
        assert!(breaks.iter().all(|n| *n > 0), "{kind}: each named frame holds breaks: {breaks:?}");
        let before = doc_json(&s);
        let steps = undo_steps(&s);
        let builds = crate::cmd::threads::story_builds();
        let r = s.execute("addon.cleanup.removeBreaks", &json!({"kind": kind, "ids": [f[4].0, f[1].0, f[4].0, f[3].0]})).unwrap();
        assert_eq!(crate::cmd::threads::story_builds() - builds, 1, "{kind}: the story's frames are gone through once");
        assert_eq!(r["removed"].as_u64(), Some(breaks.iter().sum::<usize>() as u64), "{kind}");
        assert_eq!(ids(&r), named, "{kind}");
        assert_eq!(undo_steps(&s), steps + 1, "{kind}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(doc_json(&s), before, "{kind}");
    }
}

/// The export warning about missing fonts for the type `s`'s document writes; `None` without one.
fn substitution_warning(s: &Session) -> Option<String> {
    let d = &s.doc().unwrap().doc;
    let warnings = crate::cmd::fonts::export_font_warnings(d, &d.layers, None, crate::cmd::fileio::HiddenArtwork::Omitted);
    assert!(warnings.len() < 2, "{warnings:?}");
    warnings.into_iter().next()
}

#[test]
fn replace_missing_fonts_reaches_the_type_in_symbols() {
    let mut s = session();
    let gone = text(&mut s, json!({"x": 40, "y": 60, "text": "Lost", "size": 20, "font": "No Such Font Family"}));
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [gone.0]})).unwrap();
    let family = |s: &Session| crate::cmd::fonts::symbol_texts(&s.doc().unwrap().doc, None)[0].0.runs[0].style.font_family.clone();
    assert_eq!(family(&s), "No Such Font Family");
    let r = s.execute("addon.cleanup.replaceFonts", &json!({})).unwrap();
    assert_eq!((r["runs"].as_u64(), r["font"].as_str()), (Some(1), Some("Source Sans 3")), "{r}");
    assert_eq!(family(&s), "Source Sans 3");
    assert_eq!(substitution_warning(&s), None);
    assert_eq!(other(s.execute("addon.cleanup.replaceFonts", &json!({}))), "No fonts are missing");
    // A symbol being edited: its type on the editing layer is replaced once.
    let gone = text(&mut s, json!({"x": 40, "y": 60, "text": "Lost", "size": 20, "font": "No Such Font Family"}));
    s.execute("symbol.new", &json!({"name": "Mark 2", "ids": [gone.0]})).unwrap();
    s.execute("symbol.edit", &json!({"name": "Mark 2"})).unwrap();
    let r = s.execute("addon.cleanup.replaceFonts", &json!({})).unwrap();
    assert_eq!(r["runs"].as_u64(), Some(1), "{r}");
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    assert_eq!(substitution_warning(&s), None);
}

/// Replace Missing Fonts reaches the type in opacity masks (of a hidden object, disabled, in a
/// symbol's art) and in a pattern swatch nothing paints with, and the missing fonts list and Find
/// Font name that type's font until it is replaced, as does the export warning, through the mask
/// in the symbol's art that an instance shows.
#[test]
fn replace_missing_fonts_reaches_the_type_in_masks_and_patterns() {
    let mut s = session();
    let mask = |s: &mut Session, owner: NodeId, art: NodeId| {
        s.edit("Mask", |d, _| {
            let art = d.remove(art)?;
            d.node_mut(owner).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*art).clone(), true)));
            Ok(())
        })
        .unwrap();
    };
    let lost = |s: &mut Session| text(s, json!({"x": 40, "y": 60, "text": "Lost", "size": 20, "font": "No Such Font Family"}));
    let rect =
        |s: &mut Session| NodeId(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let (hidden, disabled, in_symbol) = (rect(&mut s), rect(&mut s), rect(&mut s));
    for owner in [hidden, disabled, in_symbol] {
        let t = lost(&mut s);
        mask(&mut s, owner, t);
    }
    s.execute("select.set", &json!({"ids": [hidden.0]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [disabled.0]})).unwrap();
    s.execute("transparency.disableOpacityMask", &json!({})).unwrap();
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [in_symbol.0]})).unwrap();
    let t = lost(&mut s);
    s.execute("object.pattern.make", &json!({"ids": [t.0], "name": "Unused", "edit": false})).unwrap();
    select(&mut s, &[t]);
    s.execute("edit.clear", &json!({})).unwrap();
    let mut on_layers = 0;
    s.doc().unwrap().doc.walk(|n| on_layers += usize::from(matches!(n.kind, NodeKind::Text(_))));
    assert_eq!(on_layers, 0, "the type is only in masks, a symbol and a pattern");
    let missing = |s: &Session| crate::cmd::fontfiles::missing_fonts(&s.doc().unwrap().doc).into_iter().map(|f| f.family).collect::<Vec<_>>();
    assert_eq!(missing(&s), ["No Such Font Family"]);
    assert!(substitution_warning(&s).is_some_and(|w| w.contains("No Such Font Family")));
    let listed = s.execute("text.fonts", &json!({})).unwrap();
    assert_eq!((listed[0]["family"].as_str(), listed[0]["objects"].as_u64()), (Some("No Such Font Family"), Some(4)), "{listed}");
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = steps(&s);
    let r = s.execute("addon.cleanup.replaceFonts", &json!({})).unwrap();
    assert_eq!(r["runs"].as_u64(), Some(4), "{r}");
    assert_eq!(steps(&s), before + 1);
    assert!(missing(&s).is_empty());
    assert_eq!(substitution_warning(&s), None);
    assert_eq!(other(s.execute("addon.cleanup.replaceFonts", &json!({}))), "No fonts are missing");
    assert_eq!(steps(&s), before + 1);
}

#[test]
fn hyphenated_lines_keep_their_hyphens_as_point_type() {
    let original = "Internationalization of typography requires extraordinary consideration";
    for (command, params) in [
        ("type.convertToPointType", json!({})),
        ("addon.cleanup.breakText", json!({"by": "lines"})),
        ("addon.cleanup.breakText", json!({"by": "words"})),
        ("addon.cleanup.breakText", json!({"by": "paragraphs"})),
    ] {
        let mut s = session();
        let id = text(&mut s, json!({"x": 40, "y": 40, "size": 16, "area": {"width": 120, "height": 400}, "text": original}));
        s.execute("text.setFormat", &json!({"ids": [id.0], "hyphenate": true})).unwrap();
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &obj(&s, id));
        // The lines that end inside a word.
        let hyphenated = lay.lines.iter().skip(1).filter(|l| !original[..l.start].ends_with(' ')).count();
        assert!(hyphenated > 0, "a word is hyphenated");
        select(&mut s, &[id]);
        let r = s.execute(command, &params).unwrap();
        let pieces: Vec<String> = ids(&r).iter().map(|p| obj(&s, *p).plain_text()).collect();
        // The conversion and a paragraph broken out keep their lines in one object.
        let joined = pieces.join("\n").replace('\u{2028}', "\n");
        assert_eq!(joined.matches('-').count(), hyphenated, "{command} {params}: {joined:?}");
        assert_eq!(joined.replace("-\n", "").replace('\n', " "), original, "{command} {params}");
    }
}

/// The text that does not fit the frame starts a line of the point type, also where the last line that fits
/// ends in a hyphen that layout draws.
#[test]
fn text_past_the_frame_starts_a_line_as_point_type() {
    let original = "Internationalization of typography requires extraordinary consideration";
    let (mut in_words, mut at_spaces) = (0, 0);
    for lines in 1..5 {
        let mut s = session();
        let height = 20.0 * f64::from(lines);
        let id = text(&mut s, json!({"x": 40, "y": 40, "size": 16, "area": {"width": 120, "height": height}, "text": original}));
        s.execute("text.setFormat", &json!({"ids": [id.0], "hyphenate": true})).unwrap();
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &obj(&s, id));
        let Some(last) = lay.lines.last().filter(|_| lay.overflow) else { continue };
        let left = original[last.end..].trim_start();
        let in_word = !original[..original.len() - left.len()].ends_with(' ');
        *(if in_word { &mut in_words } else { &mut at_spaces }) += 1;
        select(&mut s, &[id]);
        s.execute("type.convertToPointType", &json!({})).unwrap();
        let converted = obj(&s, id).plain_text();
        assert!(converted.ends_with(&format!("{}\u{2028}{left}", if in_word { "-" } else { "" })), "{height} pt: {converted:?}");
        assert_eq!(converted.replace("-\u{2028}", "").replace('\u{2028}', " "), original, "{height} pt");
    }
    assert!(in_words > 0 && at_spaces > 0, "{in_words} frames end inside a word, {at_spaces} at a space");
    // A break of the text's own is the only one there, and the spaces after it stay.
    for original in ["First\u{2028}  second", "First\n  second"] {
        let mut s = session();
        let id = text(&mut s, json!({"x": 40, "y": 40, "size": 16, "area": {"width": 120, "height": 30}, "text": original}));
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &obj(&s, id));
        let held: Vec<_> = lay.lines.iter().map(|l| l.start..l.end).collect();
        assert!(lay.overflow && held.len() == 1, "{original:?}: one line fits, not {held:?}");
        select(&mut s, &[id]);
        s.execute("type.convertToPointType", &json!({})).unwrap();
        assert_eq!(obj(&s, id).plain_text(), original);
    }
}

#[test]
fn written_hyphens_take_no_aki_or_tsume_and_leave_glyph_choices() {
    let original = "Internationalization of typography requires extraordinary consideration";
    for (command, params) in [("type.convertToPointType", json!({})), ("addon.cleanup.breakText", json!({"by": "lines"}))] {
        let mut s = session();
        let id = text(&mut s, json!({"x": 40, "y": 40, "size": 16, "area": {"width": 120, "height": 400}, "text": original}));
        s.execute("text.setFormat", &json!({"ids": [id.0], "hyphenate": true})).unwrap();
        s.execute("text.setFormat", &json!({"ids": [id.0], "akiLeft": 100, "akiRight": 100, "tsume": 50})).unwrap();
        // A glyph choice on the first character after a break inside a word.
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &obj(&s, id));
        let b = lay.lines.iter().skip(1).map(|l| l.start).find(|&b| !original[..b].ends_with(' ')).expect("a word is hyphenated");
        let ch = original[b..].chars().next().unwrap();
        s.edit("t", |d, _| {
            if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
                let choice = vectorcraft_doc::GlyphChoice { ch, gid: 1, font: String::new(), version: String::new() };
                vectorcraft_text::edit::style_range(&mut t.runs, b, b + 1, |st| st.glyph_alternate = Some(choice.clone()));
            }
            Ok(())
        })
        .unwrap();
        select(&mut s, &[id]);
        let r = s.execute(command, &params).unwrap();
        let runs: Vec<_> = ids(&r).iter().flat_map(|p| obj(&s, *p).runs).collect();
        let hyphens: Vec<_> = runs.iter().filter(|r| r.text.contains('-')).collect();
        assert!(!hyphens.is_empty(), "{command}");
        assert!(hyphens.iter().all(|r| r.style.aki_left == 0.0 && r.style.aki_right == 0.0 && r.style.tsume == 0.0), "{command}: {runs:?}");
        assert!(runs.iter().any(|r| r.style.tsume == 50.0), "{command}: {runs:?}");
        assert!(runs.iter().any(|r| r.style.glyph_alternate.is_some()), "{command}: {runs:?}");
    }
}

#[test]
fn written_hyphens_leave_right_aligned_kerned_and_tracked_lines_in_place() {
    let original = "Internationalization of typography requires extraordinary consideration";
    // Manual kerning throughout in both cases, so no font pair sets the written hyphen apart from the drawn one.
    for format in [json!({"kerning": 100}), json!({"kerning": 0, "tracking": -50})] {
        let mut s = session();
        let id = text(&mut s, json!({"x": 40, "y": 40, "size": 16, "area": {"width": 120, "height": 400}, "text": original}));
        s.execute("text.setFormat", &json!({"ids": [id.0], "hyphenate": true})).unwrap();
        let mut params = format.clone();
        params["ids"] = json!([id.0]);
        s.execute("text.setFormat", &params).unwrap();
        s.execute("text.setStyle", &json!({"ids": [id.0], "justify": "right"})).unwrap();
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &obj(&s, id));
        assert!(lay.lines.iter().skip(1).any(|l| !original[..l.start].ends_with(' ')), "{format}: a word is hyphenated");
        let was = glyphs(&s, &[id]);
        select(&mut s, &[id]);
        let converted = ids(&s.execute("type.convertToPointType", &json!({})).unwrap());
        // The drawn hyphens are not characters of the area type; the written ones are of the point type.
        let now: Vec<_> = glyphs(&s, &converted).into_iter().filter(|g| g.0 != '-').collect();
        assert_same_places(&was, &now);
    }
}

#[test]
fn ruby_after_a_hyphenated_wrap_stays_on_its_characters() {
    let original = "Internationalization of typography requires extraordinary consideration";
    let mut s = session();
    let id = text(&mut s, json!({"x": 40, "y": 40, "size": 16, "area": {"width": 120, "height": 400}, "text": original}));
    s.execute("text.setFormat", &json!({"ids": [id.0], "hyphenate": true})).unwrap();
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &obj(&s, id));
    let b = lay.lines.iter().skip(1).map(|l| l.start).find(|&b| !original[..b].ends_with(' ')).expect("a word is hyphenated");
    s.execute("type.ruby", &json!({"ids": [id.0], "text": "かん", "start": b, "end": b + 3})).unwrap();
    select(&mut s, &[id]);
    s.execute("type.convertToPointType", &json!({})).unwrap();
    let t = obj(&s, id);
    let spans: Vec<_> = t.ruby.iter().map(|r| t.plain_text().get(r.start..r.end).map(str::to_string)).collect();
    assert_eq!(spans, [original.get(b..b + 3).map(str::to_string)]);
}

#[test]
fn a_wrap_after_an_inline_graphic_keeps_the_next_glyph_choice() {
    let mut s = session();
    let id = text(&mut s, json!({"x": 40, "y": 40, "size": 16, "area": {"width": 20, "height": 400}, "text": "M"}));
    s.edit("t", |d, _| {
        if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
            let style = t.runs[0].style.clone();
            let mut chosen = style.clone();
            chosen.glyph_alternate = Some(vectorcraft_doc::GlyphChoice { ch: 'M', gid: 1, font: String::new(), version: String::new() });
            let graphic = vectorcraft_doc::TextRun::inline(vectorcraft_doc::text::InlineArt::new("Mark"), style);
            t.runs = vec![graphic, vectorcraft_doc::TextRun::new("M", chosen)];
        }
        Ok(())
    })
    .unwrap();
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &obj(&s, id));
    let graphic = vectorcraft_doc::text::INLINE_CHAR;
    assert_eq!(lay.lines.iter().map(|l| l.start).collect::<Vec<_>>(), [0, graphic.len_utf8()]);
    select(&mut s, &[id]);
    s.execute("type.convertToPointType", &json!({})).unwrap();
    let t = obj(&s, id);
    assert_eq!(t.plain_text(), format!("{graphic}\u{2028}M"));
    assert!(t.runs.iter().any(|r| r.text == "M" && r.style.glyph_alternate.is_some()), "{:?}", t.runs);
}
