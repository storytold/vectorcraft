//! Strokes on type keep every stroke option in PDF: the characters' cap, join, miter limit and
//! dash array, and the alignment of the object's own strokes.

use craft_geom::Point;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{AppearanceItem, CharStyle, Dash, Document, LineCap, LineJoin, Node, NodeKind, StrokeAlign, StrokeLayer, TextObject};

use crate::*;

#[test]
fn text_strokes_keep_cap_join_miter_dashes_and_alignment() {
    let style = CharStyle {
        size: 48.0,
        stroke: Paint::solid(Color::BLACK),
        stroke_width: 1.5,
        stroke_cap: LineCap::Round,
        stroke_join: LineJoin::Miter,
        stroke_miter_limit: 7.0,
        stroke_dash: Some(Dash { pattern: vec![4.0, 2.0], ..Default::default() }),
        ..Default::default()
    };
    let mut d = Document::new(240.0, 100.0);
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 70.0), "Wave", style))));
    let mut own = StrokeLayer::new(Paint::solid(Color::rgb8(0, 0, 255)), 3.0);
    own.align = StrokeAlign::Inside;
    n.appearance.items.push(AppearanceItem::Stroke(own));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let pdf = export(&d, &PdfOptions::uncompressed()).unwrap();
    assert!(String::from_utf8_lossy(&pdf).contains("7 M 1 J[4 2]0 d"), "the characters' miter limit, cap and dash array");
    let back = import(&pdf).unwrap();
    let mut strokes = vec![];
    back.walk(|n| strokes.extend(n.appearance.items.iter().filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s.clone()) } else { None })));
    let chars = strokes.iter().find(|s| s.dash.is_some()).expect("the characters' stroke");
    assert_eq!((chars.cap, chars.join), (LineCap::Round, LineJoin::Miter));
    assert!((chars.miter_limit - 7.0).abs() < 1e-3, "miter limit {}", chars.miter_limit);
    // An inside stroke is drawn twice as wide, clipped to the glyphs.
    assert!(strokes.iter().any(|s| s.dash.is_none() && (s.width - 6.0).abs() < 1e-3), "{strokes:?}");
}

/// Align Stroke on live type: the characters' stroke drawn twice as wide, clipped inside or
/// outside the glyphs, as on the canvas; the type stays text.
#[test]
fn an_aligned_character_stroke_is_clipped_to_its_side_of_the_glyphs() {
    for (align, clip) in [(StrokeAlign::Inside, false), (StrokeAlign::Outside, true)] {
        let style = CharStyle { size: 48.0, stroke: Paint::solid(Color::BLACK), stroke_width: 1.5, stroke_align: align, ..Default::default() };
        let mut d = Document::new(240.0, 100.0);
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 70.0), "Wave", style))));
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        let pdf = String::from_utf8_lossy(&export(&d, &PdfOptions::uncompressed()).unwrap()).into_owned();
        let ops: Vec<&str> = pdf.split_ascii_whitespace().collect();
        assert!(ops.windows(2).any(|w| w == ["3", "w"]), "{align:?}: twice the weight");
        assert!(ops.contains(&"BT"), "{align:?}: the type stays text");
        assert!(ops.contains(&if clip { "W*" } else { "W" }), "{align:?}: clipped to its side");
    }
}

/// Type whose own brushed stroke has no paint is written without its brush art, for each kind of
/// brush that draws art of its own.
#[test]
fn a_brushed_stroke_without_a_paint_writes_no_brush_art_on_type() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization, PatternBrush, Scatter, store};
    use vectorcraft_doc::{Appearance, ColorMode, NodeId};
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let art = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), Appearance::basic(cyan, Paint::None, 0.0));
    let colorization = Colorization::None;
    for (name, kind) in [
        ("scatter", BrushKind::Scatter(Scatter { art: art.clone(), colorization, ..Default::default() })),
        ("art", BrushKind::Art(ArtBrush { art: art.clone(), colorization, ..Default::default() })),
        ("pattern", BrushKind::Pattern(PatternBrush { side: art.clone(), colorization, ..Default::default() })),
    ] {
        for (paint, drawn) in [(Paint::solid(Color::BLACK), true), (Paint::None, false)] {
            let mut d = Document::new_with_mode(240.0, 100.0, ColorMode::Cmyk);
            store(&mut d, &[Brush { name: "Brush".into(), kind: kind.clone() }]);
            let style = CharStyle { size: 48.0, ..Default::default() };
            let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 70.0), "Wave", style))));
            let mut own = StrokeLayer::new(paint, 1.0);
            own.brush = Some("Brush".into());
            n.appearance.items.push(AppearanceItem::Stroke(own));
            let l = d.layers[0].id;
            d.insert(Some(l), 0, n).unwrap();
            let pdf = String::from_utf8_lossy(&export(&d, &PdfOptions::uncompressed()).unwrap()).into_owned();
            assert_eq!(pdf.contains("1 0 0 0 k"), drawn, "{name} brush, painted: {drawn}");
        }
    }
}

/// The cap, join and miter limit a PDF strokes its type with, whatever the rendering mode that
/// strokes it (stroke, fill and stroke, and either with a clip), and with replacement text
/// (`ActualText`) too: not butt caps and miter joins (#7741).
#[test]
fn imported_stroked_type_keeps_the_files_cap_join_and_miter_limit() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let page = |content: &str| {
        let resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
        pdf(&[PdfPage { resources: resources.into(), ..PdfPage::new(300.0, 200.0, content) }], None)
    };
    let styles = |content: &str| {
        let d = import(&page(content)).unwrap();
        let mut runs = vec![];
        d.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                runs.extend(t.runs.iter().map(|r| r.style.clone()));
            }
        });
        runs
    };
    let cases = [
        ("1 J 1 j", (LineCap::Round, LineJoin::Round, 10.0)),
        ("2 J 2 j 3 M", (LineCap::Square, LineJoin::Bevel, 3.0)),
        ("0 J 0 j 3 M", (LineCap::Butt, LineJoin::Miter, 3.0)),
    ];
    for (settings, want) in cases {
        for mode in ["1", "2", "5", "6"] {
            // A word shown at once, a glyph at a time (a stroke over the glyph just filled), and
            // in a span with replacement text.
            for text in ["(WAVE) Tj", "(W) Tj (A) Tj", "/Span << /ActualText (WAVE) >> BDC (WAVE) Tj EMC"] {
                let content = format!("0 g 0 0 0 RG 4 w {settings} BT {mode} Tr /F1 60 Tf 40 110 Td {text} 0 Tr ET");
                let runs = styles(&content);
                let stroked: Vec<_> = runs.iter().filter(|s| !s.stroke.is_none()).collect();
                assert!(!stroked.is_empty(), "{content}: stroked type comes in: {runs:?}");
                if matches!(mode, "2" | "6") && !text.starts_with("(WAVE)") {
                    assert!(stroked.iter().any(|s| !s.fill.is_none()), "{content}: the stroke is over the filled glyphs: {runs:?}");
                }
                for s in stroked {
                    assert!((s.stroke_width - 4.0).abs() < 1e-6, "{content}: width {}", s.stroke_width);
                    let got = (s.stroke_cap, s.stroke_join, s.stroke_miter_limit);
                    assert_eq!(got, want, "{content}");
                }
            }
        }
    }
    // Glyphs stroked with another join are a run of their own.
    let runs = styles("0 0 0 RG 4 w BT 1 Tr /F1 60 Tf 40 110 Td 1 j (WA) Tj 0 j (VE) Tj 0 Tr ET");
    let joins: Vec<_> = runs.iter().map(|s| s.stroke_join).collect();
    assert_eq!(joins, [LineJoin::Round, LineJoin::Miter]);
    // Filled and stroked a glyph at a time: the next glyph's fill joins the run before it, and its
    // stroke, with another join, restyles that glyph alone.
    for mode in ["2", "6"] {
        let content = format!("0 g 0 0 0 RG 4 w BT {mode} Tr /F1 60 Tf 40 110 Td 1 j (W) Tj 0 j (A) Tj 0 Tr ET");
        let runs = styles(&content);
        let d = import(&page(&content)).unwrap();
        let mut text = String::new();
        d.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                text.push_str(&t.plain_text());
            }
        });
        assert_eq!(text, "WA", "{content}");
        let joins: Vec<_> = runs.iter().map(|s| (!s.stroke.is_none()).then_some(s.stroke_join)).collect();
        assert_eq!(joins, [Some(LineJoin::Round), Some(LineJoin::Miter)], "{content}: {runs:?}");
    }
}

/// The dash array and phase a PDF strokes its type with come in on the characters, in points on
/// the page, whatever the rendering mode that strokes it and with replacement text too. An array
/// that is empty, all zeros or holds a negative value strokes solid (ISO 32000-1, 8.4.3.6), as
/// does a phase too large to read as a finite number.
#[test]
fn imported_stroked_type_keeps_the_files_dash_pattern() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    /// Type stroked alike: its text, its stroke's width if it has one, and the dash pattern with
    /// its offset, in thousandths of a point.
    type Stretch = (String, Option<i64>, Option<(Vec<i64>, i64)>);
    let milli = |v: f64| (v * 1000.0).round() as i64;
    let stretches = |content: &str| {
        let resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
        let bytes = pdf(&[PdfPage { resources: resources.into(), ..PdfPage::new(300.0, 200.0, content) }], None);
        let mut found: Vec<Stretch> = vec![];
        import(&bytes).unwrap().walk(|n| {
            let NodeKind::Text(t) = &n.kind else { return };
            for r in &t.runs {
                let width = (!r.style.stroke.is_none()).then(|| milli(r.style.stroke_width));
                let dash = r.style.stroke_dash.as_ref().map(|d| (d.pattern.iter().map(|v| milli(*v)).collect(), milli(d.offset)));
                match found.last_mut() {
                    Some((text, w, d)) if (&*w, &*d) == (&width, &dash) => text.push_str(&r.text),
                    _ => found.push((r.text.clone(), width, dash)),
                }
            }
        });
        found
    };
    let cases = [
        ("[4 2] 1 d", Some((vec![4000, 2000], 1000))),
        ("[3] 0 d", Some((vec![3000], 0))),
        ("1 J [1 5 2 5] 3 d", Some((vec![1000, 5000, 2000, 5000], 3000))),
        ("[] 0 d", None),
        ("[0 0] 0 d", None),
        ("[-4 2] 0 d", None),
        ("[4 2] 10000000000000000000000000000000000000000 d", None),
        // Kept within the range a character's stroke takes. A phase beyond it is the equal one
        // nearest 0, in an odd pattern (dashes and gaps swap on each repeat) as well.
        ("[4 2] 6000003 d", Some((vec![4000, 2000], 3000))),
        ("[3] 6000004 d", Some((vec![3000], -2000))),
        ("[3000000 3000000] 5000000 d", Some((vec![3_000_000_000, 3_000_000_000], -1_000_000_000))),
        ("[3000000 3000000] -5000000 d", Some((vec![3_000_000_000, 3_000_000_000], 1_000_000_000))),
        // A longer dash is cut, and the stroke starts as far from its end as in the file: 5000000
        // is more than the cut dash holds, 2000010 and 1 are not.
        ("[6000000 2] 0 d", Some((vec![4_000_000_000, 2000], 0))),
        ("[10000000 1000] 5000000 d", Some((vec![4_000_000_000, 1_000_000], 0))),
        ("[6000000 1000] 3999990 d", Some((vec![4_000_000_000, 1_000_000], 1_999_990_000))),
        ("[6000000 2] 5999999 d", Some((vec![4_000_000_000, 2000], -3000))),
        // No equal phase is within the range.
        ("[4000000 4000000 4000000 4000000] 8000000 d", None),
    ];
    for (settings, want) in cases {
        for mode in ["1", "2", "5", "6"] {
            for text in ["(WAVE) Tj", "(WA) Tj (V) Tj (E) Tj", "/Span << /ActualText (WAVE) >> BDC (WAVE) Tj EMC"] {
                let content = format!("0 g 0 0 0 RG 2 w {settings} BT {mode} Tr /F1 60 Tf 40 110 Td {text} 0 Tr ET");
                assert_eq!(stretches(&content), [("WAVE".to_string(), Some(2000), want.clone())], "{content}");
            }
        }
    }
    // Dashes are scaled with the page, as the width is.
    let content = "q 2 0 0 2 0 0 cm 0 0 0 RG 1 w [4 2] 1 d BT 1 Tr /F1 30 Tf 20 55 Td (WAVE) Tj ET Q";
    assert_eq!(stretches(content), [("WAVE".to_string(), Some(2000), Some((vec![8000, 4000], 2000)))], "{content}");
    // Glyphs stroked with another pattern, or the same one from another phase, are a run of their
    // own; type filled only has no dashes.
    let content = "0 g 0 0 0 RG 2 w BT 2 Tr /F1 40 Tf 20 110 Td [4 2] 0 d (WA) Tj [4 2] 3 d (VE) Tj [] 0 d (HE) Tj 0 Tr [4 2] 0 d (NN) Tj ET";
    let want = [
        ("WA".to_string(), Some(2000), Some((vec![4000, 2000], 0))),
        ("VE".to_string(), Some(2000), Some((vec![4000, 2000], 3000))),
        ("HE".to_string(), Some(2000), None),
        ("NN".to_string(), None, None),
    ];
    assert_eq!(stretches(content), want, "{content}");
}

/// A path's dashes and phase are kept within the range a character's stroke takes, as those of
/// type are, unless the caller keeps them in range itself; a phase too large to read as a finite
/// number strokes it solid for both.
#[test]
fn imported_paths_keep_dashes_and_phase_in_range() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let short = Some((vec![4.0, 2.0], 1.0));
    let cases = [
        ("[4 2] 1 d", short.clone(), short),
        // 1000000 from the end of the dash, which is 3000000 into the cut one.
        ("[6000000 2] 5000000 d", Some((vec![4_000_000.0, 2.0], -1_000_002.0)), Some((vec![6_000_000.0, 2.0], 5_000_000.0))),
        ("[4 2] 10000000000000000000000000000000000000000 d", None, None),
    ];
    for (settings, kept, raw) in cases {
        let content = format!("0 0 0 RG 2 w {settings} 20 100 m 280 100 l S");
        let bytes = pdf(&[PdfPage::new(300.0, 200.0, content.as_str())], None);
        for (strokes_in_range, want) in [(true, kept), (false, raw)] {
            let opts = ImportOptions { strokes_in_range, ..Default::default() };
            let mut dashes = vec![];
            import_with_report(&bytes, &opts).unwrap().document.walk(|n| {
                dashes.extend(n.appearance.items.iter().filter_map(|i| {
                    let AppearanceItem::Stroke(s) = i else { return None };
                    Some(s.dash.as_ref().map(|d| (d.pattern.clone(), d.offset)))
                }));
            });
            assert_eq!(dashes, [want], "{content}, strokes_in_range: {strokes_in_range}");
        }
    }
}

/// A stroke weight a graphics state's `LW` sets comes in within the range a document takes. The
/// reader takes one too large for a finite number as 0, which comes in as a hairline.
#[test]
fn imported_stroke_weights_are_kept_in_range() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let huge = format!("1{}", "0".repeat(40));
    for (weight, want) in [("3", 3.0), ("90000000", vectorcraft_doc::MAX_COORD), (huge.as_str(), 0.25)] {
        let resources = format!("/ExtGState << /G << /LW {weight} >> >>");
        let bytes = pdf(&[PdfPage { resources, ..PdfPage::new(300.0, 200.0, "0 0 0 RG /G gs 20 100 m 280 100 l S") }], None);
        let mut widths = vec![];
        import(&bytes).unwrap().walk(|n| widths.extend(n.appearance.stroke().map(|s| s.width)));
        assert_eq!(widths, [want], "{weight}");
    }
}

/// The miter limit of a path and of type comes in within the range the Stroke panel takes, 1 to
/// 500, whether `M` or a graphics state's `ML` sets it: one too large to read as a finite number
/// is 500.
#[test]
fn imported_miter_limits_are_kept_in_range() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let huge = format!("1{}", "0".repeat(40));
    for (limit, want) in [("7", 7.0), ("500", 500.0), ("900", 500.0), (huge.as_str(), 500.0), ("0.5", 1.0)] {
        for set in [format!("{limit} M"), "/G gs".to_string()] {
            let resources = format!("/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /ExtGState << /G << /ML {limit} >> >>");
            let content = format!("0 0 0 RG 2 w {set} 20 100 m 280 100 l S BT 1 Tr /F1 40 Tf 20 20 Td (WA) Tj ET");
            let bytes = pdf(&[PdfPage { resources, ..PdfPage::new(300.0, 200.0, content.as_str()) }], None);
            let (mut paths, mut type_limits) = (vec![], vec![]);
            import(&bytes).unwrap().walk(|n| {
                if let NodeKind::Text(t) = &n.kind {
                    type_limits.extend(t.runs.iter().map(|r| r.style.stroke_miter_limit));
                }
                paths.extend(n.appearance.items.iter().filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s.miter_limit) } else { None }));
            });
            assert_eq!(paths, [want], "{limit}, {set}");
            assert_eq!(type_limits, [want], "{limit}, {set}");
        }
    }
}

/// Text imported as outlines gathers the glyphs drawn alike in one path: glyphs stroked with
/// other dashes, or another cap, at the same width are a path of their own.
#[test]
fn text_imported_as_outlines_keeps_each_dash_pattern() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    let content = "0 0 0 RG 2 w BT 1 Tr /F1 40 Tf 20 110 Td [4 2] 1 d (WA) Tj (V) Tj [] 0 d (E) Tj 1 J (H) Tj ET";
    let bytes = pdf(&[PdfPage { resources: resources.into(), ..PdfPage::new(300.0, 200.0, content) }], None);
    let opts = ImportOptions { text_as: TextAs::Outlines, ..Default::default() };
    let mut strokes = vec![];
    import_with_report(&bytes, &opts).unwrap().document.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. }) {
            strokes.extend(n.appearance.items.iter().filter_map(|i| {
                let AppearanceItem::Stroke(s) = i else { return None };
                Some((s.dash.as_ref().map(|d| (d.pattern.clone(), d.offset)), s.cap))
            }));
        }
    });
    assert_eq!(strokes, [(Some((vec![4.0, 2.0], 1.0)), LineCap::Butt), (None, LineCap::Butt), (None, LineCap::Round)]);
}

/// Fill and stroke rendering (mode 2, or 6 with a clip) draws a text-showing operator's glyphs
/// filled, then the same glyphs stroked: the type comes in once, filled and stroked, whether the
/// operator shows one glyph or a word, or a TJ array of strings with kerning between them, in an
/// outline font, with or without replacement text (`ActualText`). Stroke rendering (modes 1 and 5) stays stroke only. A Type 3 glyph is filled in
/// every one of those modes, once (#8015).
#[test]
fn a_word_filled_then_stroked_imports_as_one_filled_and_stroked_type() {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    // `/T3`: a Type 3 font whose glyphs take the text's paint (`d1`), `W A V E` mapped by ToUnicode.
    let t3 = first_extra(1);
    let glyph = crate::tests_import_fidelity::stream("", "600 0 0 0 600 700 d1 0 0 m 600 0 l 300 700 l h f");
    let to_unicode = crate::tests_import_fidelity::stream(
        "",
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def /CMapName /T3-UCS def /CMapType 2 def 1 begincodespacerange <00> <FF> endcodespacerange 4 beginbfchar\n<41> <0041>\n<45> <0045>\n<56> <0056>\n<57> <0057>\nendbfchar endcmap CMapName currentdict /CMap defineresource pop end end",
    );
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 600 700] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /g {} 0 R >> /Encoding << /Type /Encoding /Differences [65 /g 69 /g 86 /g 87 /g] >> /FirstChar 65 /LastChar 87 /Widths [600 0 0 0 600 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 600 600] /ToUnicode {} 0 R /Resources << >> >>",
        t3 + 1,
        t3 + 2
    );
    let page = |content: &str| {
        let resources = format!("/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /T3 {t3} 0 R >>");
        pdf_with(&[PdfPage { resources, ..PdfPage::new(300.0, 200.0, content) }], &[&font, &glyph, &to_unicode], None)
    };
    let objects = |content: &str| {
        let d = import(&page(content)).unwrap();
        let mut types = vec![];
        d.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                types.push((**t).clone());
            }
        });
        types
    };
    let cream = Paint::solid(Color::rgb8(0xff, 0xff, 0xcc));
    let black = Paint::solid(Color::BLACK);
    let shows =
        ["(WAVE) Tj", "[(WA) -50 (VE)] TJ", "(WA) Tj (VE) Tj", "(W) Tj (A) Tj (V) Tj (E) Tj", "/Span << /ActualText (WAVE) >> BDC (WAVE) Tj EMC"];
    for font in ["F1", "T3"] {
        for show in shows {
            for mode in ["0", "1", "2", "4", "5", "6"] {
                let content = format!("0 0 0 RG 1 1 0.8 rg 3 w 1 J 1 j BT {mode} Tr /{font} 60 Tf 40 110 Td {show} 0 Tr ET");
                let types = objects(&content);
                assert_eq!(types.len(), 1, "{content}: one type object: {types:#?}");
                let t = &types[0];
                assert_eq!(t.plain_text(), "WAVE", "{content}");
                // A Type 3 glyph paints itself: the reader fills it whatever the mode.
                let (fill, stroke) = match mode {
                    _ if font == "T3" => (true, false),
                    "0" | "4" => (true, false),
                    "1" | "5" => (false, true),
                    _ => (true, true),
                };
                for r in &t.runs {
                    let s = &r.style;
                    assert_eq!(s.fill, if fill { cream.clone() } else { Paint::None }, "{content}: fill: {:?}", t.runs);
                    if stroke {
                        assert_eq!(s.stroke, black, "{content}: stroke: {:?}", t.runs);
                        assert!((s.stroke_width - 3.0).abs() < 1e-6, "{content}: width {}", s.stroke_width);
                        assert_eq!((s.stroke_cap, s.stroke_join), (LineCap::Round, LineJoin::Round), "{content}");
                    } else {
                        assert!(s.stroke.is_none(), "{content}: no stroke: {:?}", t.runs);
                    }
                }
            }
        }
    }
    // A word filled, then stroked with another join part way through (one operator each):
    // each part keeps its own join, all of it filled.
    let content = "0 0 0 RG 1 1 0.8 rg 3 w BT 2 Tr /F1 60 Tf 40 110 Td 1 j (WA) Tj 0 j (VE) Tj 0 Tr ET";
    let types = objects(content);
    assert_eq!(types.len(), 1, "{content}: {types:#?}");
    let joins: Vec<_> = types[0].runs.iter().map(|r| (r.text.as_str(), r.style.fill == cream, r.style.stroke_join)).collect();
    assert_eq!(joins, [("WA", true, LineJoin::Round), ("VE", true, LineJoin::Miter)], "{content}");
    // Filled type, then stroked type of its own elsewhere: a stroke over no filled glyph.
    let content = "0 0 0 RG 1 1 0.8 rg 3 w BT 0 Tr /F1 60 Tf 40 110 Td (WAVE) Tj 1 Tr 0 -70 Td (WAVE) Tj 0 Tr ET";
    let types = objects(content);
    assert_eq!(types.len(), 2, "{content}: {types:#?}");
    let looks: Vec<_> = types.iter().flat_map(|t| &t.runs).map(|r| (r.style.fill == cream, !r.style.stroke.is_none())).collect();
    assert_eq!(looks, [(true, false), (false, true)], "{content}");
}

/// Helvetica PDF page drawing `content`, imported: each run of type as its text, size, and
/// whether it is filled and stroked, in text order.
fn word_runs(content: &str) -> Vec<(String, f64, bool, bool)> {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    let bytes = pdf(&[PdfPage { resources: resources.into(), ..PdfPage::new(300.0, 200.0, content) }], None);
    let d = import(&bytes).unwrap();
    let mut runs = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            runs.extend(t.runs.iter().map(|r| (r.text.clone(), r.style.size, !r.style.fill.is_none(), !r.style.stroke.is_none())));
        }
    });
    runs.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    runs
}

/// A stroke goes only over a glyph filled with the very same placement: a word filled, then its
/// first glyph stroked at another size from the same origin, is two pieces of type, the word
/// unstroked and the glyph at its own size (#8015).
#[test]
fn a_stroke_at_another_size_does_not_go_over_the_filled_glyph() {
    for mode in ["1", "2"] {
        let content = format!("0 0 0 RG 1 1 0.8 rg 3 w BT /F1 60 Tf 40 110 Td (WAVE) Tj ET BT {mode} Tr /F1 30 Tf 40 110 Td (W) Tj 0 Tr ET");
        let filled = mode == "2";
        assert_eq!(word_runs(&content), [("W".to_string(), 30.0, filled, true), ("WAVE".to_string(), 60.0, true, false)], "{content}");
    }
}

/// A stroke over one glyph of a filled word strokes that glyph alone, not the rest of the word
/// (#8015).
#[test]
fn a_stroke_over_one_glyph_of_a_filled_word_strokes_only_that_glyph() {
    // W alone stroked at the same size from the same origin: W is stroked, AVE not.
    let content = "0 0 0 RG 1 1 0.8 rg 3 w BT /F1 60 Tf 40 110 Td (WAVE) Tj ET BT 1 Tr /F1 60 Tf 40 110 Td (W) Tj 0 Tr ET";
    assert_eq!(word_runs(content), [("AVE".to_string(), 60.0, true, false), ("W".to_string(), 60.0, true, true)], "{content}");
    // Filled and stroked there instead: that W is drawn again, over the word, as type of its own.
    let content = "0 0 0 RG 1 1 0.8 rg 3 w BT /F1 60 Tf 40 110 Td (WAVE) Tj ET BT 2 Tr /F1 60 Tf 40 110 Td (W) Tj 0 Tr ET";
    assert_eq!(word_runs(content), [("W".to_string(), 60.0, true, true), ("WAVE".to_string(), 60.0, true, false)], "{content}");
}

/// A type object as it is drawn: its text, the object's opacity, whether its characters are filled
/// and stroked, and the opacity of each fill and stroke of the object itself, bottom first.
type TypeLook = (String, f32, (bool, bool), Vec<(&'static str, f32)>);

/// The type objects of `d`, bottom first.
fn type_looks(d: &Document) -> Vec<TypeLook> {
    let mut looks = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let st = t.first_style();
            let own = n.appearance.items.iter().map(|i| (if matches!(i, AppearanceItem::Fill(_)) { "fill" } else { "stroke" }, i.opacity()));
            looks.push((t.plain_text(), n.opacity, (!st.fill.is_none(), st.has_stroke()), own.collect()));
        }
    });
    looks
}

/// `text` as one object at full opacity, whose own fill and stroke have opacities `fill` and
/// `stroke` over characters without paint.
fn own_paint(text: &str, fill: f32, stroke: f32) -> TypeLook {
    (text.to_string(), 1.0, (false, false), vec![("fill", fill), ("stroke", stroke)])
}

/// `text` as one object at `opacity`, whose own opaque stroke is over its characters' fill: the
/// stroke replaces the fill below it.
fn one_opacity(text: &str, opacity: f32) -> TypeLook {
    (text.to_string(), opacity, (true, false), vec![("stroke", 1.0)])
}

/// A glyph filled at one opacity and stroked at another (`ca` and `CA` differ) is one type object
/// whose fill and stroke have those opacities. Two such operators are two objects, the second
/// glyph's fill over the first one's stroke.
#[test]
fn a_glyph_stroked_at_another_opacity_than_its_fill_keeps_both_opacities() {
    let own = |text| own_paint(text, 64.0 / 255.0, 191.0 / 255.0);
    for (show, want) in [("(A) Tj", vec![own("A")]), ("(A) Tj (B) Tj", vec![own("A"), own("B")])] {
        let content = format!("/G gs 1 0 0 rg 0 0 1 RG 2 w BT /F1 20 Tf 2 Tr 1 0 0 1 10 20 Tm {show} 0 Tr ET");
        let d = import(&crate::tests::reader_compat::text_pdf(&content)).unwrap();
        assert_eq!(type_looks(&d), want, "{content}");
    }
}

/// Type filled and stroked at less than full opacity is one type object in the file's colors and
/// stroke width. The fill and stroke of one operator are a knockout group, so that the fill doesn't
/// show through a stroke that isn't opaque (PDF Reference 1.7, section 7.6.3, "Special
/// Path-Painting Considerations"): at one opacity for both, that is the object's. At two, the fill
/// and the stroke each keep theirs. With an opaque fill the characters keep it, and an opaque stroke
/// over a translucent fill stays opaque. Opaque, the characters are filled and stroked (#8015).
#[test]
fn translucent_fill_and_stroke_text_is_one_object_with_an_opacity_for_each() {
    const HALF: f32 = 128.0 / 255.0;
    for text in ["A", "AB"] {
        let content = format!("/G gs 1 0 0 rg 0 0 1 RG 2 w BT /F1 20 Tf 2 Tr 1 0 0 1 10 20 Tm ({text}) Tj 0 Tr ET");
        let look = |characters, own| vec![(text.to_string(), 1.0, characters, own)];
        for (state, want) in [
            ("/ca 0.5 /CA 0.5", vec![one_opacity(text, HALF)]),
            ("/ca 0.5 /CA 1", vec![own_paint(text, HALF, 1.0)]),
            ("/ca 1 /CA 0.5", look((true, false), vec![("stroke", HALF)])),
            ("/ca 1 /CA 1", look((true, true), vec![])),
        ] {
            let d = import(&crate::tests::reader_compat::text_pdf_with(state, &content)).unwrap();
            assert_eq!(type_looks(&d), want, "{state}: {content}");
            let art = d.layers[0].children().unwrap();
            assert_eq!(art.len(), 1, "{state}: {art:?}");
            let NodeKind::Text(t) = &art[0].kind else { panic!("{state}: {art:?}") };
            if want[0].2.0 {
                assert_eq!(t.first_style().fill.color(), Some(Color::rgb(1.0, 0.0, 0.0)), "{state}");
            }
            for item in &art[0].appearance.items {
                match item {
                    AppearanceItem::Fill(f) => assert_eq!(f.paint.color(), Some(Color::rgb(1.0, 0.0, 0.0)), "{state}"),
                    AppearanceItem::Stroke(s) => {
                        assert_eq!(s.paint.color(), Some(Color::rgb(0.0, 0.0, 1.0)), "{state}");
                        assert!((s.width - 2.0).abs() < 1e-6, "{state}: {}", s.width);
                    }
                }
            }
        }
    }
}

/// A stroke replaces the fill of the same type below it where one operator draws both, with text
/// knockout on or off, and where both are of one text object with text knockout on. It composites
/// with the fill of another text object, and of its own with text knockout off (PDF Reference 1.7,
/// sections 5.2.7 and 7.6.3).
#[test]
fn a_see_through_stroke_replaces_the_fill_of_its_operator_or_text_object() {
    const HALF: f32 = 128.0 / 255.0;
    let place = "1 0 0 1 10 20 Tm (A) Tj";
    let one = format!("BT /F1 20 Tf 2 Tr {place} ET");
    let two = format!("BT /F1 20 Tf 0 Tr {place} 1 Tr {place} ET");
    let apart = format!("BT /F1 20 Tf 0 Tr {place} ET BT /F1 20 Tf 1 Tr {place} ET");
    for (show, knockout, want) in [
        (&one, "", one_opacity("A", HALF)),
        (&one, "/TK false", one_opacity("A", HALF)),
        (&two, "", one_opacity("A", HALF)),
        (&two, "/TK false", own_paint("A", HALF, HALF)),
        (&apart, "", own_paint("A", HALF, HALF)),
    ] {
        let content = format!("/G gs 1 0 0 rg 0 0 1 RG 2 w {show}");
        let state = format!("/ca 0.5 /CA 0.5 {knockout}");
        let d = import(&crate::tests::reader_compat::text_pdf_with(&state, &content)).unwrap();
        assert_eq!(type_looks(&d), [want], "{state}: {content}");
    }
}

/// Type filled and stroked by several text-showing operators at the same see-through opacity is one
/// object for each: the next operator's fill doesn't go on the line of strokes over the one before,
/// nor do glyphs filled only or stroked only. Type filled only and type stroked only after it, at
/// the same opacity, stay one line. A line filled whole of which only the end is stroked stays a
/// filled object and a stroked one.
#[test]
fn translucent_type_of_several_operators_is_one_object_for_each() {
    const HALF: f32 = 128.0 / 255.0;
    let own = |text| one_opacity(text, HALF);
    let plain = |text: &str, fill, stroke| (text.to_string(), HALF, (fill, stroke), vec![]);
    for (show, want) in [
        ("2 Tr (AB) Tj (C) Tj", vec![own("AB"), own("C")]),
        ("2 Tr (A) Tj (B) Tj (C) Tj", vec![own("A"), own("B"), own("C")]),
        ("2 Tr (AB) Tj 0 Tr (C) Tj", vec![own("AB"), plain("C", true, false)]),
        ("2 Tr (AB) Tj 1 Tr (C) Tj", vec![own("AB"), plain("C", false, true)]),
        ("0 Tr (AB) Tj 1 Tr (C) Tj", vec![plain("ABC", true, false)]),
        ("1 Tr (AB) Tj 0 Tr (C) Tj", vec![plain("ABC", false, true)]),
        ("0 Tr (AB) Tj 2 Tr (C) Tj", vec![plain("ABC", true, false), plain("C", false, true)]),
        // Another word stroked where one was filled is one line of its own.
        ("0 Tr (AB) Tj 1 Tr 1 0 0 1 10 20 Tm (CA) Tj", vec![plain("AB", true, false), plain("CA", false, true)]),
    ] {
        let content = format!("/G gs 1 0 0 rg 0 0 1 RG 2 w BT /F1 20 Tf 1 0 0 1 10 20 Tm {show} 0 Tr ET");
        let d = import(&crate::tests::reader_compat::text_pdf_with("/ca 0.5 /CA 0.5", &content)).unwrap();
        assert_eq!(type_looks(&d), want, "{content}");
    }
}

/// See-through type narrower than the overlap a line of type takes between two glyphs is filled and
/// stroked once: its stroke is not another character after its fill. A span with replacement text
/// (`ActualText`) after such type is an object of its own.
#[test]
fn narrow_translucent_type_filled_and_stroked_is_not_doubled() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    const HALF: f32 = 128.0 / 255.0;
    let own = |text| one_opacity(text, HALF);
    let resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /ExtGState << /G << /ca 0.5 /CA 0.5 >> >>";
    for (show, want) in [
        ("(i) Tj", vec![own("i")]),
        ("(il) Tj", vec![own("il")]),
        ("(e) Tj (n) Tj", vec![own("e"), own("n")]),
        ("(i) Tj /Span << /ActualText (l) >> BDC (l) Tj EMC", vec![own("i"), ("l".to_string(), HALF, (true, true), vec![])]),
    ] {
        let content = format!("/G gs 0 0 0 RG 1 1 0.8 rg 3 w BT 2 Tr /F1 48 Tf 20 80 Td {show} 0 Tr ET");
        let bytes = pdf(&[PdfPage { resources: resources.into(), ..PdfPage::new(300.0, 200.0, content.as_str()) }], None);
        assert_eq!(type_looks(&import(&bytes).unwrap()), want, "{content}");
    }
}

/// A page drawing `content` in Helvetica (fill cream, stroke black, 3 points wide) with the graphics
/// states `states`, imported.
fn with_states(states: &str, content: &str) -> Document {
    report_with_states(states, content).document
}

/// [`with_states`] with the warnings.
fn report_with_states(states: &str, content: &str) -> ImportReport {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let resources = format!("/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /ExtGState << {states} >>");
    let content = format!("0 0 0 RG 1 1 0.8 rg 3 w {content}");
    import_with_report(&pdf(&[PdfPage { resources, ..PdfPage::new(300.0, 200.0, content.as_str()) }], None), &ImportOptions::default()).unwrap()
}

/// The stroke of type in a span with replacement text (`ActualText`) keeps its own opacity, as that
/// of any other type does: `ca` is of the fill and `CA` of the stroke (ISO 32000-1, 11.6.4.4). The
/// type is one object with an opacity for each, whether one operator or two draw them, and at one
/// opacity for both it is one object at that opacity.
#[test]
fn the_stroke_of_an_actual_text_span_keeps_its_own_opacity() {
    const HALF: f32 = 128.0 / 255.0;
    let again = "0 Tr (AB) Tj 1 Tr 1 0 0 1 20 80 Tm (AB) Tj";
    for (text, show) in [("AB", "2 Tr (AB) Tj"), ("one", "2 Tr (AB) Tj"), ("AB", "2 Tr (A) Tj (B) Tj"), ("AB", again)] {
        let look = |opacity, characters, own| (text.to_string(), opacity, characters, own);
        for (state, want) in [
            ("/ca 0.5 /CA 1", own_paint(text, HALF, 1.0)),
            ("/ca 0.5 /CA 0.25", own_paint(text, HALF, 64.0 / 255.0)),
            ("/ca 1 /CA 0.5", look(1.0, (true, false), vec![("stroke", HALF)])),
            ("/ca 0.5 /CA 0.5", look(HALF, (true, true), vec![])),
            ("/ca 1 /CA 1", look(1.0, (true, true), vec![])),
        ] {
            let content = format!("/G gs BT /F1 48 Tf 1 0 0 1 20 80 Tm /Span << /ActualText ({text}) >> BDC {show} EMC 0 Tr ET");
            let d = with_states(&format!("/G << {state} >>"), &content);
            assert_eq!(type_looks(&d), [want], "{state}: {content}");
            assert_eq!(d.layers[0].children().unwrap().len(), 1, "{state}: {content}");
        }
    }
    // Each line that the kerning of the operator starts is an object with both.
    let content = "/G gs BT 2 Tr /F1 48 Tf 20 80 Td /Span << /ActualText (ABCD) >> BDC [(AB) -3500 (CD)] TJ EMC 0 Tr ET";
    let want = [own_paint("AB", HALF, 1.0), own_paint("CD", HALF, 1.0)];
    assert_eq!(type_looks(&with_states("/G << /ca 0.5 /CA 1 >>", content)), want, "{content}");
}

/// A see-through stroke over one of two spans on a line stays an object of its own over the filled
/// line: it has the text of the line, with paint only where the file strokes it.
#[test]
fn a_see_through_stroke_over_part_of_a_line_of_spans_is_an_object_of_its_own() {
    let span = |c: &str| format!("/Span << /ActualText ({c}) >> BDC ({c}) Tj EMC");
    let content = format!("/G gs BT /F1 48 Tf 20 80 Td 0 Tr {} 2 Tr {} 0 Tr ET", span("A"), span("B"));
    let mut types = vec![];
    with_states("/G << /ca 1 /CA 0.5 >>", &content).walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let runs: Vec<(String, bool, bool)> =
                t.runs.iter().map(|r| (r.text.clone(), !r.style.fill.is_none(), !r.style.stroke.is_none())).collect();
            // Runs drawn alike count as one.
            let mut looks: Vec<(String, bool, bool)> = vec![];
            for (text, fill, stroke) in runs {
                match looks.last_mut() {
                    Some(last) if (last.1, last.2) == (fill, stroke) => last.0.push_str(&text),
                    _ => looks.push((text, fill, stroke)),
                }
            }
            types.push((n.opacity, looks));
        }
    });
    let run = |text: &str, fill, stroke| (text.to_string(), fill, stroke);
    let want = [(1.0, vec![run("AB", true, false)]), (128.0 / 255.0, vec![run("A", false, false), run("B", false, true)])];
    assert_eq!(types, want, "{content}");
}

/// A stroke over the glyphs of its span that comes after a change of blend mode, or after other art,
/// is type of its own with the replacement text, not left out for having no text.
#[test]
fn a_stroke_apart_from_the_fill_of_its_actual_text_span_is_type_of_its_own() {
    let text = "/F1 48 Tf 1 0 0 1 20 80 Tm (AB) Tj";
    for (between, blend) in [("/M gs", BlendMode::Multiply), ("100 20 m 150 20 l S", BlendMode::Normal)] {
        let content = format!("/Span << /ActualText (one) >> BDC BT 0 Tr {text} ET {between} BT 1 Tr {text} 0 Tr ET EMC");
        let mut types = vec![];
        with_states("/M << /BM /Multiply >>", &content).walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                let st = t.first_style();
                types.push((t.plain_text(), n.blend, !st.fill.is_none(), st.has_stroke()));
            }
        });
        let want = [("one".to_string(), BlendMode::Normal, true, false), ("one".to_string(), blend, false, true)];
        assert_eq!(types, want, "{content}");
    }
}

/// The replacement text of a span goes to one stroke over its glyphs: a second one, after other art,
/// doesn't repeat the text, whether the first one is on the line of the fill or type of its own.
#[test]
fn the_text_of_an_actual_text_span_goes_to_one_stroke() {
    let show = |mode: u8| format!("BT {mode} Tr /F1 48 Tf 1 0 0 1 20 80 Tm (AB) Tj 0 Tr ET 100 20 m 150 20 l S");
    let look = |characters| -> TypeLook { ("one".to_string(), 1.0, characters, vec![]) };
    for (modes, want) in [([2, 1, 1], vec![look((true, true))]), ([0, 1, 1], vec![look((true, false)), look((false, true))])] {
        let content = format!("/Span << /ActualText (one) >> BDC {} EMC", modes.map(show).join(" "));
        assert_eq!(type_looks(&with_states("", &content)), want, "{content}");
    }
}

/// Each further stroke over a filled glyph of a span stays on the page as an outline over the ones before
/// it, with its own color and blend mode, and the replacement text is not repeated: after a change of
/// blend mode before each stroke, in its text object or in others, with two strokes and with three; with
/// no such change; and where the glyph is filled twice, with such a change before the first stroke, before
/// the second one or none. A stroke that repeats the one before it adds none.
#[test]
fn each_further_stroke_of_a_glyph_of_an_actual_text_span_is_an_outline() {
    const PLACE: &str = "/F1 48 Tf 1 0 0 1 100 80 Tm";
    let look = |characters| -> TypeLook { ("one".to_string(), 1.0, characters, vec![]) };
    let apart = [look((true, false)), look((false, true))];
    let (first, second) = ("/M gs 0 0 1 RG 1 Tr (i) Tj", "/S gs 1 0 0 RG 1 Tr (i) Tj");
    let third = "/D gs 0 1 0 RG 1 Tr (i) Tj";
    let red = (BlendMode::Screen, Some(Color::rgb(1.0, 0.0, 0.0)));
    let green = (BlendMode::Darken, Some(Color::rgb(0.0, 1.0, 0.0)));
    let plain = (BlendMode::Normal, Some(Color::rgb(1.0, 0.0, 0.0)));
    for (between, shown, types, outlines) in [
        ("", vec!["0 Tr (i) Tj", first, second], apart.to_vec(), vec![red]),
        ("ET BT", vec!["0 Tr (i) Tj", first, second], apart.to_vec(), vec![red]),
        ("", vec!["0 Tr (i) Tj", first, second, third], apart.to_vec(), vec![red, green]),
        ("", vec!["2 Tr (i) Tj", second], vec![look((true, true))], vec![red]),
        ("", vec!["2 Tr (i) Tj", "1 0 0 RG 1 Tr (i) Tj"], vec![look((true, true))], vec![plain]),
        ("", vec!["0 Tr (i) Tj", "0 Tr (i) Tj", first, second], apart.to_vec(), vec![red]),
        ("", vec!["2 Tr (i) Tj", "1 0 0 RG 2 Tr (i) Tj"], vec![look((true, true))], vec![plain]),
        ("", vec!["2 Tr (i) Tj", "2 Tr (i) Tj"], vec![look((true, true))], vec![]),
        ("", vec!["2 Tr (i) Tj", "1 Tr (i) Tj"], vec![look((true, true))], vec![]),
        ("", vec!["0 Tr (i) Tj", "0 Tr (i) Tj", "1 Tr (i) Tj"], vec![look((true, true))], vec![]),
        ("", vec!["0 Tr (i) Tj", "0 Tr (i) Tj", "1 Tr (i) Tj", "1 0 0 RG 1 Tr (i) Tj"], vec![look((true, true))], vec![plain]),
        ("", vec!["0 Tr (i) Tj", "0 Tr (i) Tj", "1 Tr (i) Tj", second], vec![look((true, true))], vec![red]),
    ] {
        let shown: String = shown.iter().map(|show| format!("{between} {PLACE} {show} ")).collect();
        let content = format!("BT /Span << /ActualText (one) >> BDC {shown} EMC 0 Tr ET");
        let d = with_states("/M << /BM /Multiply >> /S << /BM /Screen >> /D << /BM /Darken >>", &content);
        assert_eq!(type_looks(&d), types, "{content}");
        let mut strokes = vec![];
        d.walk(|n| {
            if n.path_data().is_some() {
                strokes.push((n.blend, n.appearance.items.first().and_then(|i| i.paint().color())));
            }
        });
        assert_eq!(strokes, outlines, "{content}");
    }
}

/// A second stroke at the same rounded place comes in as an outline when its horizontal scale differs.
#[test]
fn a_stroke_at_a_slightly_different_scale_in_an_actual_text_span_is_an_outline() {
    const PLACE: &str = "1 0 0 1 100 80 Tm";
    for (scale, expected) in [("100.04", 1), ("100", 0)] {
        let content = format!("BT /F1 48 Tf /Span << /ActualText (one) >> BDC {PLACE} 2 Tr (i) Tj {PLACE} {scale} Tz 1 Tr (i) Tj EMC 0 Tr ET");
        let d = with_states("", &content);
        assert_eq!(type_looks(&d), [("one".to_string(), 1.0, (true, true), vec![])], "{content}");
        let (mut seen_type, mut outlines) = (false, 0);
        d.walk(|n| {
            seen_type |= matches!(n.kind, NodeKind::Text(_));
            if n.path_data().is_some() {
                assert!(seen_type, "{content}");
                outlines += 1;
            }
        });
        assert_eq!(outlines, expected, "{content}");
    }
}

/// Two strokes of a span's glyph whose weights are past the range of type are told apart by the weights
/// of the file: the second one comes in as an outline where it is wider, and adds none where it is not.
#[test]
fn a_wider_stroke_past_the_weight_limit_of_type_is_an_outline() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    const PLACE: &str = "1 0 0 1 100 80 Tm";
    for (weight, outlines) in [(6_000_000, vec![6_000_000.0]), (5_000_000, vec![])] {
        let strokes = format!("5000000 w {PLACE} 2 Tr (i) Tj {weight} w {PLACE} 1 Tr (i) Tj");
        let content = format!("0 0 0 RG 1 1 0 rg BT /F1 48 Tf /Span << /ActualText (one) >> BDC {strokes} EMC 0 Tr ET");
        let resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".to_string();
        let bytes = pdf(&[PdfPage { resources, ..PdfPage::new(300.0, 200.0, content.as_str()) }], None);
        let opts = ImportOptions { strokes_in_range: false, ..Default::default() };
        let d = import_with_report(&bytes, &opts).unwrap().document;
        assert_eq!(type_looks(&d), [("one".to_string(), 1.0, (true, true), vec![])], "{content}");
        let mut widths = vec![];
        d.walk(|n| {
            if n.path_data().is_some() {
                widths.extend(n.appearance.items.iter().filter_map(|i| {
                    let AppearanceItem::Stroke(s) = i else { return None };
                    Some(s.width)
                }));
            }
        });
        assert_eq!(widths, outlines, "{content}");
    }
}

/// A see-through stroke that knocks out an earlier stroke in its span brings the whole line in as
/// outlines. An opaque stroke can cover the earlier stroke while keeping the line as type, even over
/// a see-through fill.
#[test]
fn a_see_through_stroke_over_an_earlier_stroke_of_its_span_outlines_the_line() {
    let place = "1 0 0 1 100 80 Tm";
    let content = format!("/G gs BT /F1 48 Tf /Span << /ActualText (one) >> BDC {place} 2 Tr (i) Tj 1 0 0 RG {place} 2 Tr (i) Tj EMC ET");
    let red = Color::rgb(1.0, 0.0, 0.0);
    for (fill, stroke) in [("1", "0.5"), ("1", "1"), ("0.5", "1")] {
        let d = with_states(&format!("/G << /ca {fill} /CA {stroke} >>"), &content);
        let mut outlines = vec![];
        d.walk(|n| {
            if n.path_data().is_some() {
                outlines.extend(n.appearance.items.iter().filter_map(|i| i.paint().color()));
            }
        });
        if stroke == "0.5" {
            assert!(type_looks(&d).is_empty());
            assert!(outlines.contains(&red));
        } else {
            let types = type_looks(&d);
            if fill == "1" {
                assert_eq!(types, [("one".to_string(), 1.0, (true, true), vec![])]);
            } else {
                assert_eq!(types.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["one"]);
            }
            assert_eq!(outlines, [red]);
        }
    }
}

/// A glyph of a span filled again after a change of blend mode, or after other art, comes in as an outline
/// with the stroke over it, and the replacement text is not repeated.
#[test]
fn a_glyph_of_an_actual_text_span_filled_again_on_its_own_is_an_outline() {
    const PLACE: &str = "/F1 48 Tf 1 0 0 1 100 80 Tm";
    for (between, blend) in [("/S gs", BlendMode::Screen), ("ET 100 20 m 150 20 l S BT", BlendMode::Normal)] {
        let again = format!("{between} 1 0 0 rg 0 1 0 RG {PLACE} 2 Tr (i) Tj");
        let content = format!("BT /Span << /ActualText (one) >> BDC {PLACE} 2 Tr (i) Tj {again} EMC 0 Tr ET");
        let d = with_states("/S << /BM /Screen >>", &content);
        let want: TypeLook = ("one".to_string(), 1.0, (true, true), vec![]);
        assert_eq!(type_looks(&d), [want], "{content}");
        let (mut colors, mut blended) = (vec![], false);
        d.walk(|n| {
            blended |= n.blend == blend && !matches!(n.kind, NodeKind::Text(_));
            if n.path_data().is_some() {
                colors.extend(n.appearance.items.iter().filter_map(|i| i.paint().color()));
            }
        });
        let shown = |color| colors.iter().filter(|c| **c == color).count();
        assert_eq!((shown(Color::rgb(1.0, 0.0, 0.0)), shown(Color::rgb(0.0, 1.0, 0.0))), (1, 1), "{content}");
        assert!(blended, "{content}");
    }
}

/// The type of a span draws one stroke over all its text. A stroke over a glyph after the one that took
/// the text comes in as an outline when it is drawn unlike that one, on the line of the fills or, after a
/// change of blend mode, as type of its own.
#[test]
fn a_stroke_unlike_the_one_on_the_text_of_its_actual_text_span_is_an_outline() {
    let (a, b) = ("1 0 0 1 20 80 Tm (A) Tj", "1 0 0 1 60 80 Tm (B) Tj");
    let look = |characters| -> TypeLook { ("AB".to_string(), 1.0, characters, vec![]) };
    let red = |blend| (blend, Some(Color::rgb(1.0, 0.0, 0.0)));
    let black = (BlendMode::Normal, Some(Color::rgb(0.0, 0.0, 0.0)));
    for (shown, types, outlines) in [
        (format!("2 Tr {a} {b}"), vec![look((true, true))], vec![]),
        (format!("2 Tr {a} 1 0 0 RG {b}"), vec![look((true, true))], vec![red(BlendMode::Normal)]),
        (format!("2 Tr {a} 1 0 0 RG {b} 0 0 0 RG 1 Tr {a}"), vec![look((true, true))], vec![red(BlendMode::Normal), black]),
        (format!("0 Tr {a} 1 0 0 RG 2 Tr {b}"), vec![look((true, false))], vec![red(BlendMode::Normal)]),
        (format!("0 Tr {a} {b} /M gs 1 Tr {a} {b}"), vec![look((true, false)), look((false, true))], vec![]),
        (format!("0 Tr {a} {b} /M gs 1 Tr {a} 1 0 0 RG {b}"), vec![look((true, false)), look((false, true))], vec![red(BlendMode::Multiply)]),
    ] {
        let content = format!("BT /F1 48 Tf /Span << /ActualText (AB) >> BDC {shown} EMC 0 Tr ET");
        let d = with_states("/M << /BM /Multiply >>", &content);
        assert_eq!(type_looks(&d), types, "{content}");
        let mut strokes = vec![];
        d.walk(|n| {
            if n.path_data().is_some() {
                strokes.push((n.blend, n.appearance.items.first().and_then(|i| i.paint().color())));
            }
        });
        assert_eq!(strokes, outlines, "{content}");
    }
}

/// Where a later glyph of the span is over a stroke that comes in as an outline, the whole line is
/// outlines in the file's order: over the type, the stroke would cover that glyph. With the glyph clear
/// of the stroke, the line stays type under it.
#[test]
fn an_outlined_stroke_overlapped_by_a_later_glyph_keeps_the_line_in_paint_order() {
    let (yellow, black, red) = (Color::rgb(1.0, 1.0, 0.0), Color::rgb(0.0, 0.0, 0.0), Color::rgb(1.0, 0.0, 0.0));
    let kept: Vec<TypeLook> = vec![("iii".to_string(), 1.0, (true, true), vec![])];
    for (x, types, want) in [(46, vec![], vec![yellow, black, yellow, red, yellow, black]), (70, kept, vec![red])] {
        let strokes = format!("2 Tr 1 0 0 1 20 80 Tm (i) Tj 1 0 0 RG 1 0 0 1 40 80 Tm (i) Tj 0 0 0 RG 1 0 0 1 {x} 80 Tm (i) Tj");
        let content = format!("1 1 0 rg BT /F1 48 Tf /Span << /ActualText (iii) >> BDC {strokes} EMC 0 Tr ET");
        let d = with_states("", &content);
        assert_eq!(type_looks(&d), types, "{content}");
        let mut colors = vec![];
        d.walk(|n| {
            if n.path_data().is_some() {
                colors.extend(n.appearance.items.iter().filter_map(|i| i.paint().color()));
            }
        });
        assert_eq!(colors, want, "{content}");
    }
}

/// A stroke over the second glyph of a span's one line, after a change of blend mode, has no text of
/// its own: the first glyph took all of it. It comes in as an outline, not left out, and so does a
/// stroke over the first glyph after it, which would draw the whole text. Once the first glyph is
/// stroked as type, that draws the second one's stroke. Type after the span leaves the outline. A
/// stroke at the first glyph's origin in another size is an outline too.
#[test]
fn a_stroke_over_a_later_glyph_of_an_actual_text_span_comes_in_as_an_outline() {
    let (a, b) = ("1 0 0 1 20 80 Tm (A) Tj", "1 0 0 1 60 80 Tm (B) Tj");
    let look = |text: &str, characters| -> TypeLook { (text.to_string(), 1.0, characters, vec![]) };
    let fill = look("AB", (true, false));
    let stroke = |text| look(text, (false, true));
    for (strokes, want, ink) in [
        (format!("{b} EMC"), vec![fill.clone()], Some((55.0, 70.0))),
        (format!("{b} {a} EMC"), vec![fill.clone()], Some((15.0, 25.0))),
        (format!("{a} {b} EMC"), vec![fill.clone(), stroke("AB")], None),
        (format!("/F1 52 Tf {a} EMC"), vec![fill.clone()], Some((15.0, 25.0))),
        (format!("{b} EMC (C) Tj"), vec![fill, stroke("C")], Some((55.0, 70.0))),
    ] {
        let content = format!("BT /F1 48 Tf /Span << /ActualText (AB) >> BDC 0 Tr {a} {b} /M gs 1 Tr {strokes} 0 Tr ET");
        let d = with_states("/M << /BM /Multiply >>", &content);
        assert_eq!(type_looks(&d), want, "{content}");
        let mut left: Option<f64> = None;
        d.walk(|n| {
            if let Some(bounds) = n.path_data().and_then(|p| p.bounds()) {
                left = Some(left.map_or(bounds.x0, |x| x.min(bounds.x0)));
            }
        });
        // Where the leftmost outline starts, as glyph `A` or `B` does.
        let starts = left.map(|x| ink.is_some_and(|(from, to)| (from..to).contains(&x)));
        assert_eq!(starts, ink.map(|_| true), "{content}: the outlines start at {left:?}");
    }
}

/// Glyphs filled at one origin keep a part of the replacement each: a stroke over one of them has the
/// text of that one, whether they are turned another way or are other glyphs of the font.
#[test]
fn a_stroke_takes_the_text_of_its_own_fill_among_those_at_one_origin() {
    let look = |text: &str, characters| -> TypeLook { (text.to_string(), 1.0, characters, vec![]) };
    let (level, turned) = ("1 0 0 1 100 80 Tm (A) Tj", "0 1 -1 0 100 80 Tm (A) Tj");
    let (i, l) = ("1 0 0 1 100 80 Tm 1 0 0 rg (i) Tj", "1 0 0 1 100 80 Tm 0 0 1 rg (l) Tj");
    let (fill, stroke, both) = ((true, false), (false, true), (true, true));
    for (text, fills, strokes, want) in [
        ("one two", [level, turned], format!("/M gs 1 Tr {turned}"), vec![look("one ", fill), look("two", fill), look("two", stroke)]),
        ("one two", [level, turned], format!("1 Tr {level}"), vec![look("one ", both), look("two", fill)]),
        ("il", [i, l], format!("/M gs 1 Tr {l}"), vec![look("il", fill), look("l", stroke)]),
        ("il", [i, l], format!("/M gs 1 Tr {i}"), vec![look("il", fill), look("i", stroke)]),
    ] {
        let content = format!("BT /F1 48 Tf /Span << /ActualText ({text}) >> BDC 0 Tr {} {strokes} EMC 0 Tr ET", fills.join(" "));
        assert_eq!(type_looks(&with_states("/M << /BM /Multiply >>", &content)), want, "{content}");
    }
}

/// See-through strokes of a line of spans that touch are drawn in the file's order: one after a
/// stroke at another opacity is an object of its own. Those apart share an object for each opacity,
/// also with stroked spaces between them. An opaque one stays on the filled line, unless it touches a
/// see-through one before it and no glyph after it: then it is an object over that one. An opacity
/// that comes after others in turn still has an object. Replacement text its glyphs don't draw may be
/// wider than they are.
#[test]
fn the_strokes_of_a_line_of_spans_keep_the_order_they_overlap_in() {
    const HALF: f32 = 128.0 / 255.0;
    const QUARTER: f32 = 64.0 / 255.0;
    const EIGHTH: f32 = 32.0 / 255.0;
    let (touching, apart) = ([20, 35, 50], [20, 90, 160]);
    let span = |state: &str, x: usize, text: &str| format!("/{state} gs 1 0 0 1 {x} 80 Tm /Span << /ActualText ({text}) >> BDC ({text}) Tj EMC ");
    let wider = |state: &str, x: usize| format!("/{state} gs 1 0 0 1 {x} 80 Tm /Span << /ActualText (A) >> BDC (i) Tj EMC ");
    let blank = |state: &str, x: usize| format!("/{state} gs 1 0 0 1 {x} 80 Tm /Span << /ActualText ( ) >> BDC (A) Tj EMC ");
    let spans = |states: [&str; 3], places: [usize; 3]| -> String { states.iter().zip(places).map(|(state, x)| span(state, x, "A")).collect() };
    let spaced = [("Q", 20, "A"), ("Q", 60, " "), ("H", 90, "A"), ("H", 130, " "), ("Q", 160, "A")];
    let in_turn: String = (0..8).map(|i| span(["H", "Q"][i % 2], 20 + 15 * i, "A")).collect();
    // Seven objects leave one of the eight for `E`, so the last stroke of `Q` goes on `Q`'s last.
    let mut turns: Vec<(f32, Vec<usize>)> = (0..7).map(|i| ([HALF, QUARTER][i % 2], vec![i])).collect();
    turns[5].1.push(7);
    turns.insert(0, (1.0, vec![]));
    turns.push((EIGHTH, vec![8]));
    for (shown, want) in [
        (spans(["Q", "H", "Q"], touching), vec![(1.0, vec![]), (QUARTER, vec![0]), (HALF, vec![1]), (QUARTER, vec![2])]),
        (spans(["Q", "H", "Q"], apart), vec![(1.0, vec![]), (QUARTER, vec![0, 2]), (HALF, vec![1])]),
        (spaced.map(|(state, x, text)| span(state, x, text)).concat(), vec![(1.0, vec![]), (QUARTER, vec![0, 2]), (HALF, vec![1])]),
        // A space in place of an `A` shows nothing: its stroke is over no other.
        (format!("{}{}{}", span("Q", 20, "A"), blank("H", 35), span("Q", 50, "A")), vec![(1.0, vec![]), (QUARTER, vec![0, 1]), (HALF, vec![])]),
        // Over the first stroke, the opaque one would cover the fill of the glyph after it too.
        (spans(["H", "O", "H"], touching), vec![(1.0, vec![1]), (HALF, vec![0, 2])]),
        (spans(["H", "O", "O"], touching), vec![(1.0, vec![1]), (HALF, vec![0]), (1.0, vec![2])]),
        (spans(["H", "O", "H"], [20, 35, 160]), vec![(1.0, vec![]), (HALF, vec![0, 2]), (1.0, vec![1])]),
        (spans(["H", "O", "H"], apart), vec![(1.0, vec![1]), (HALF, vec![0, 2])]),
        // Strokes at one opacity that touch share an object, as other type at one opacity does.
        (spans(["H", "H", "O"], touching), vec![(1.0, vec![]), (HALF, vec![0, 1]), (1.0, vec![2])]),
        (format!("{in_turn}{}", span("E", 140, "A")), turns),
        // An `A` in place of an `i` reaches the glyph after it, which the `i` doesn't: over the first
        // stroke, the opaque one would cover that glyph's fill.
        (format!("{}{}{}", span("H", 20, "A"), wider("O", 50), span("O", 65, "A")), vec![(1.0, vec![1, 2]), (HALF, vec![0])]),
        // Set far from that glyph, it is an object over the first stroke, as a drawn `A` is.
        (format!("{}{}{}", span("H", 20, "A"), wider("O", 35), span("H", 160, "A")), vec![(1.0, vec![]), (HALF, vec![0, 2]), (1.0, vec![1])]),
        // See-through strokes of such letters touch too.
        (
            format!("{}{}{}", wider("Q", 20), wider("H", 35), wider("Q", 50)),
            vec![(1.0, vec![]), (QUARTER, vec![0]), (HALF, vec![1]), (QUARTER, vec![2])],
        ),
    ] {
        let content = format!("1 j BT 2 Tr /F1 48 Tf {shown} 0 Tr ET");
        let graphics = "/Q << /CA 0.25 /TK false >> /H << /CA 0.5 /TK false >> /O << /CA 1 /TK false >> /E << /CA 0.125 /TK false >>";
        let mut stroked: Vec<(f32, Vec<usize>)> = vec![];
        with_states(graphics, &content).walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                let letters = t.runs.iter().flat_map(|r| r.text.chars().filter(|c| *c == 'A').map(move |_| r.style.has_stroke()));
                stroked.push((n.opacity, letters.enumerate().filter(|(_, stroke)| *stroke).map(|(i, _)| i).collect()));
            }
        });
        assert_eq!(stroked, want, "{content}");
    }
}

/// Overlapping spans with opaque fills and see-through strokes stay type with their replacement text
/// when text knockout is off, and a warning tells that their strokes are over all their fills. They come
/// in as outlines when a fill is see-through too, when a letter outside a span overlaps one, and when a
/// stroke stays on the line because the strokes have more than eight opacities.
#[test]
fn overlapping_spans_whose_strokes_alone_are_see_through_stay_type_with_a_warning() {
    let span = |x: usize| format!("1 0 0 1 {x} 80 Tm /Span << /ActualText (A) >> BDC (A) Tj EMC ");
    let ten: String = (1..=10).map(|i| format!("/G{i} gs {}", span(5 + 15 * i))).collect();
    let states: String = (1..=10).map(|i| format!("/G{i} << /CA 0.{i:02} /TK false >> ")).collect();
    let (touching, apart) = (span(20) + &span(35), span(20) + &span(90));
    let beside = span(20) + "1 0 0 1 35 80 Tm (A) Tj";
    let strokes = "/G << /ca 1 /CA 0.5 /TK false >>";
    for (states, shown, stays, warning) in [
        (strokes, format!("/G gs {touching}"), true, Some("replacement text")),
        (strokes, format!("/G gs {apart}"), true, None),
        ("/G << /ca 0.5 /CA 0.25 /TK false >>", format!("/G gs {touching}"), false, Some(OVERLAPPING_GLYPHS_NOTE)),
        (strokes, format!("/G gs {beside}"), false, Some(OVERLAPPING_GLYPHS_NOTE)),
        (states.as_str(), ten, false, Some(OVERLAPPING_GLYPHS_NOTE)),
    ] {
        let report = report_with_states(states, &format!("1 j BT 2 Tr /F1 48 Tf {shown} 0 Tr ET"));
        let mut letters = 0;
        report.document.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                letters += t.plain_text().matches('A').count();
            }
        });
        assert_eq!(letters > 0, stays, "{shown}: {:?}", report.warnings);
        let told: Vec<&String> = report.warnings.iter().filter(|w| w.contains("replacement text") || *w == OVERLAPPING_GLYPHS_NOTE).collect();
        assert_eq!(told.len(), usize::from(warning.is_some()), "{shown}: {told:?}");
        assert!(warning.is_none_or(|w| told[0].contains(w)), "{shown}: {told:?}");
    }
}

/// With text knockout on, a glyph covers the strokes of the earlier ones of its text object. A line of
/// spans whose strokes come off it stays type, and a warning tells that they are over its fills when one
/// is over a later letter, also where one operator shows both letters, which the file fills and strokes one
/// at a time, and where another text object goes on with the line. There is none for letters apart, for a
/// stroke over an earlier letter only, and for strokes at the opacity of the fills.
#[test]
fn strokes_over_later_letters_of_their_text_object_are_told_with_a_warning() {
    let span = |mode: u8, x: usize| format!("{mode} Tr 1 0 0 1 {x} 80 Tm /Span << /ActualText (A) >> BDC (A) Tj EMC ");
    let touching = span(2, 20) + &span(2, 35);
    let another_object = format!("{touching} ET BT /F1 48 Tf {}", span(2, 160));
    let one_operator = |kern: i32| format!("2 Tr 1 0 0 1 20 80 Tm /Span << /ActualText (AA) >> BDC [(A) {kern} (A)] TJ EMC ");
    let see_through = "/ca 1 /CA 0.5";
    for (state, shown, told) in [
        (see_through, &touching, true),
        (see_through, &one_operator(300), true),
        (see_through, &one_operator(-300), false),
        ("/ca 0.5 /CA 0.25", &touching, true),
        ("/ca 0.5 /CA 1", &touching, true),
        (see_through, &another_object, true),
        (see_through, &(span(2, 20) + &span(2, 90)), false),
        (see_through, &(span(0, 20) + &span(2, 35)), false),
        ("/ca 0.5 /CA 0.5", &touching, false),
    ] {
        let report = report_with_states(&format!("/G << {state} >>"), &format!("1 j /G gs BT /F1 48 Tf {shown} 0 Tr ET"));
        let mut outlines = 0;
        report.document.walk(|n| outlines += usize::from(n.path_data().is_some()));
        assert_eq!(outlines, 0, "{state} {shown}: {:?}", report.warnings);
        assert!(type_looks(&report.document)[0].0.matches('A').count() > 1, "{state} {shown}");
        let warnings = report.warnings.iter().filter(|w| w.contains("replacement text")).count();
        assert_eq!(warnings, usize::from(told), "{state} {shown}: {:?}", report.warnings);
    }
}

/// The strokes of the spans on a line come off it in at most eight opacities, each an object laid out
/// on its own. Those of further opacities stay on the characters of the filled line.
#[test]
fn the_strokes_of_one_line_come_off_it_in_a_bounded_number_of_opacities() {
    let states: String = (1..=10).map(|i| format!("/G{i} << /CA 0.{i:02} >> ")).collect();
    let spans: String = (1..=10).map(|i| format!("/G{i} gs /Span << /ActualText (A) >> BDC (A) Tj EMC ")).collect();
    let content = format!("BT 2 Tr /F1 20 Tf 20 80 Td {spans} 0 Tr ET");
    let mut stroked = vec![];
    with_states(&states, &content).walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            assert_eq!(t.plain_text(), "A".repeat(10));
            stroked.push(t.runs.iter().filter(|r| r.style.has_stroke()).map(|r| r.text.len()).sum::<usize>());
        }
    });
    assert_eq!(stroked, [2, 1, 1, 1, 1, 1, 1, 1, 1], "{content}");
}

/// Type `text` at `x`, a line of its own in 40 points, drawn in `style` at `opacity`, with the ink
/// of its glyphs: 25 points wide and 30 apart.
fn typed_line(d: &mut Document, text: &str, x: f64, style: CharStyle, opacity: f32) -> (Node, crate::import_text::LineFacts) {
    let t = TextObject::point(Point::new(x, 60.0), text, CharStyle { size: 40.0, ..style });
    let ink = (0..text.len()).map(|i| x + 30.0 * i as f64).map(|x| craft_geom::Rect::new(x, 30.0, x + 25.0, 60.0)).collect();
    let n = Node { opacity, ..Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))) };
    (n, crate::import_text::LineFacts { ink, ..Default::default() })
}

/// Characters filled red.
fn red_fill() -> CharStyle {
    CharStyle { fill: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), ..Default::default() }
}

/// Characters stroked blue, 2 points wide, without a fill.
fn blue_stroke() -> CharStyle {
    CharStyle { fill: Paint::None, stroke: Paint::solid(Color::rgb(0.0, 0.0, 1.0)), stroke_width: 2.0, ..Default::default() }
}

/// The nodes that imported `lines` of type come in as, in a group first changed by `group`.
fn rebuilt(d: &mut Document, lines: Vec<(Node, crate::import_text::LineFacts)>, group: impl Fn(&mut Node)) -> Vec<std::sync::Arc<Node>> {
    let facts = lines.iter().map(|(n, f)| (n.id, f.clone())).collect();
    let children = lines.into_iter().map(|(n, _)| std::sync::Arc::new(n)).collect();
    let mut g = Node::new(d.alloc_id(), NodeKind::Group { children, clip: false });
    group(&mut g);
    let mut nodes = vec![std::sync::Arc::new(g)];
    crate::import_lines::rebuild(&mut nodes, &facts, &Default::default(), &Default::default());
    nodes[0].children().unwrap().to_vec()
}

/// A filled line and the same line stroked over it join only where one object looks the same: not
/// when both are opaque, when the fill overprints, is a gradient or has more than one color, when
/// the stroke is blended, when the text or its place differs, or in a knockout group, where the
/// stroke hides the fill below it.
#[test]
fn translucent_type_one_object_cannot_draw_alike_stays_fill_and_stroke_apart() {
    let mut d = Document::new(300.0, 100.0);
    let mut pair =
        |fill: CharStyle, fill_opacity: f32, stroke: (&str, f64, f32), change: &dyn Fn(&mut Node, &mut Node), group: &dyn Fn(&mut Node)| {
            let mut below = typed_line(&mut d, "AB", 20.0, fill, fill_opacity);
            let mut above = typed_line(&mut d, stroke.0, stroke.1, blue_stroke(), stroke.2);
            change(&mut below.0, &mut above.0);
            rebuilt(&mut d, vec![below, above], group).len()
        };
    let over = ("AB", 20.0, 0.5);
    let (as_is, plain) = (|_: &mut Node, _: &mut Node| {}, |_: &mut Node| {});
    assert_eq!(pair(red_fill(), 0.5, over, &as_is, &plain), 1, "the same type filled, then stroked");
    assert_eq!(pair(red_fill(), 1.0, ("AB", 20.0, 1.0), &as_is, &plain), 2, "opaque");
    assert_eq!(pair(CharStyle { overprint_fill: true, ..red_fill() }, 0.5, over, &as_is, &plain), 2, "an overprinting fill");
    let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
    assert_eq!(pair(CharStyle { fill: gradient, ..red_fill() }, 0.5, over, &as_is, &plain), 2, "a gradient fill");
    assert_eq!(pair(red_fill(), 0.5, ("AC", 20.0, 0.5), &as_is, &plain), 2, "another text");
    assert_eq!(pair(red_fill(), 0.5, ("AB", 21.0, 0.5), &as_is, &plain), 2, "another place");
    let multiply = |_: &mut Node, above: &mut Node| above.blend = vectorcraft_color::BlendMode::Multiply;
    assert_eq!(pair(red_fill(), 0.5, over, &multiply, &plain), 2, "a blended stroke");
    let green_b = |below: &mut Node, _: &mut Node| {
        if let NodeKind::Text(t) = &mut below.kind {
            let mut b = t.runs[0].clone();
            t.runs[0].text = "A".into();
            (b.text, b.style.fill) = ("B".into(), Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
            t.runs.push(b);
        }
    };
    assert_eq!(pair(red_fill(), 0.5, over, &green_b, &plain), 2, "a translucent fill in two colors");
    assert_eq!(pair(red_fill(), 1.0, over, &green_b, &plain), 1, "an opaque fill in two colors, which the characters keep");
    let knockout = |g: &mut Node| g.knockout = vectorcraft_doc::Knockout::On;
    assert_eq!(pair(red_fill(), 0.5, over, &as_is, &knockout), 2, "in a knockout group");
}

/// Type drawn between a filled line and the same line stroked keeps its place in the stack: the
/// stroke goes down to its fill past type clear of it, and stays on top of type it is drawn over.
#[test]
fn a_translucent_stroke_joins_its_fill_past_type_clear_of_it_only() {
    for (x, want) in [(200.0, vec!["AB", "CD"]), (40.0, vec!["AB", "CD", "AB"])] {
        let mut d = Document::new(300.0, 100.0);
        let lines = vec![
            typed_line(&mut d, "AB", 20.0, red_fill(), 0.5),
            typed_line(&mut d, "CD", x, red_fill(), 0.5),
            typed_line(&mut d, "AB", 20.0, blue_stroke(), 0.5),
        ];
        let texts: Vec<String> =
            rebuilt(&mut d, lines, |_| {}).iter().map(|n| if let NodeKind::Text(t) = &n.kind { t.plain_text() } else { String::new() }).collect();
        assert_eq!(texts, want, "CD at {x}");
    }
}

/// One object with a fill and a stroke at opacities of their own is drawn as the filled type and
/// the stroked type over it are, when the type stands upright.
#[test]
fn a_joined_translucent_fill_and_stroke_draw_as_the_two_did() {
    use vectorcraft_testkit::raster::{assert_similar, render_artboard};
    for (fill, stroke) in [(0.25, 0.75), (0.5, 1.0), (1.0, 0.5)] {
        let mut d = Document::new(120.0, 100.0);
        let lines = vec![typed_line(&mut d, "AB", 20.0, red_fill(), fill), typed_line(&mut d, "AB", 20.0, blue_stroke(), stroke)];
        let apart: Vec<_> = lines.iter().map(|(n, _)| n.clone()).collect();
        let joined = rebuilt(&mut d, lines, |_| {});
        assert_eq!(joined.len(), 1, "{fill}, {stroke}");
        let drawn = |nodes: Vec<Node>| {
            let mut d = d.clone();
            let layer = d.layers[0].id;
            for (i, n) in nodes.into_iter().enumerate() {
                d.insert(Some(layer), i, n).unwrap();
            }
            render_artboard(&d)
        };
        let (two, one) = (drawn(apart), drawn(joined.iter().map(|n| (**n).clone()).collect()));
        assert!(two.ink() > 100, "{fill}, {stroke}: the type is drawn");
        assert_similar(&two, &one, 4.0, 0.0);
    }
}

/// Slanted type filled and stroked at half opacity is one object where the file's pen is round:
/// only the text matrix slants it, or the stroke is a hairline. A CTM that shears the pen, or
/// stretches it under slanted type, keeps the filled and the stroked type apart. Type that stands
/// upright is one object under either CTM.
#[test]
fn slanted_translucent_type_is_one_object_where_the_files_pen_is_round() {
    const HALF: f32 = 128.0 / 255.0;
    let one = vec![one_opacity("A", HALF)];
    let two = vec![("A".to_string(), HALF, (true, false), vec![]), ("A".to_string(), HALF, (false, true), vec![])];
    for (ctm, text_matrix, width, want) in [
        ("1 0 0 1 0 0", "1 0 0.3 1 10 20", 2, &one),
        ("0 1 -1 0 60 0", "1 0 0.3 1 10 20", 2, &one),
        ("1 0 0.3 1 0 0", "1 0 0 1 10 20", 2, &two),
        ("2 0 0 1 0 0", "1 0 0.3 1 10 20", 2, &two),
        ("1 0 0.3 1 0 0", "1 0 0 1 10 20", 0, &one),
        ("1 0 0.3 1 0 0", "1 0 -0.3 1 10 20", 2, &one),
        ("2 0 0 1 0 0", "1 0 0 1 10 20", 2, &one),
    ] {
        let content = format!("{ctm} cm /G gs 1 0 0 rg 0 0 1 RG {width} w BT /F1 20 Tf 2 Tr {text_matrix} Tm (A) Tj 0 Tr ET");
        let d = import(&crate::tests::reader_compat::text_pdf_with("/ca 0.5 /CA 0.5", &content)).unwrap();
        assert_eq!(type_looks(&d), *want, "{content}");
    }
}

/// See-through type filled and stroked at the page's edge is one object in one clip to the page,
/// where both the filled and the stroked type reach past the edge or the stroke alone does.
#[test]
fn translucent_type_past_the_pages_edge_is_one_object_clipped_to_the_page() {
    const HALF: f32 = 128.0 / 255.0;
    for (y, clipped) in [(20.0, false), (5.5, true), (1.0, true)] {
        let content = format!("/G gs 1 0 0 rg 0 0 1 RG 2 w BT /F1 20 Tf 2 Tr 1 0 0 1 10 {y} Tm (AB) Tj 0 Tr ET");
        let d = import(&crate::tests::reader_compat::text_pdf_with("/ca 0.5 /CA 0.5", &content)).unwrap();
        assert_eq!(type_looks(&d), [one_opacity("AB", HALF)], "{content}");
        let art = d.layers[0].children().unwrap();
        assert_eq!(art.len(), 1, "{content}: {art:?}");
        let NodeKind::Group { children, clip: true } = &art[0].kind else {
            assert!(!clipped, "{content}: {art:?}");
            continue;
        };
        assert!(clipped, "{content}: {art:?}");
        assert!(matches!(children[0].kind, NodeKind::Path { clipping: true, .. }), "{content}: {children:?}");
        assert!(matches!(children[1].kind, NodeKind::Text(_)) && children.len() == 2, "{content}: {children:?}");
    }
}

/// Type slanted by its text matrix, joined into one object, is drawn as its glyphs' outlines are:
/// the pen doesn't lean with the glyphs.
#[test]
fn a_joined_stroke_on_slanted_type_draws_as_on_its_outlines() {
    use vectorcraft_testkit::raster::{assert_similar, render_artboard};
    let content = "/G gs 1 0 0 rg 0 0 1 RG 4 w BT /F1 40 Tf 2 Tr 1 0 0.6 1 10 10 Tm (A) Tj 0 Tr ET";
    let bytes = crate::tests::reader_compat::text_pdf_with("/ca 0.5 /CA 0.5", content);
    let read = |text_as| import_with_report(&bytes, &ImportOptions { text_as, ..Default::default() }).unwrap().document;
    let (typed, outlined) = (read(TextAs::Text), read(TextAs::Outlines));
    assert_eq!((type_looks(&typed).len(), type_looks(&outlined).len()), (1, 0));
    let (typed, outlined) = (render_artboard(&typed), render_artboard(&outlined));
    assert!(outlined.ink() > 100, "the type is drawn");
    assert_similar(&typed, &outlined, 4.0, 0.005);
}

/// A stroke goes only over a glyph filled with the same text: "AB" filled, its "A" stroked, then
/// an "X" stroked where the "B" stands is type of its own, and the "B" stays unstroked (#8015).
#[test]
fn a_stroke_of_another_glyph_where_one_was_filled_stays_its_own_type() {
    let content = "0 0 0 RG 1 1 0.8 rg 3 w BT /F1 60 Tf 1 0 0 1 40 110 Tm (AB) Tj 1 Tr 1 0 0 1 40 110 Tm (A) Tj (X) Tj 0 Tr ET";
    let want = [("A".to_string(), 60.0, true, true), ("B".to_string(), 60.0, true, false), ("X".to_string(), 60.0, false, true)];
    assert_eq!(word_runs(content), want, "{content}");
}

/// Helvetica PDF page drawing `content` (fill cream, stroke black, 3 points wide), imported: each
/// type object's runs in drawing order, as their text and whether they are filled and stroked.
fn type_runs(content: &str) -> Vec<Vec<(String, bool, bool)>> {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    let content = format!("0 0 0 RG 1 1 0.8 rg 3 w {content}");
    let bytes = pdf(&[PdfPage { resources: resources.into(), ..PdfPage::new(300.0, 200.0, &content) }], None);
    let d = import(&bytes).unwrap();
    let mut types = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            types.push(t.runs.iter().map(|r| (r.text.clone(), !r.style.fill.is_none(), !r.style.stroke.is_none())).collect());
        }
    });
    types
}

/// A glyph filled only (mode 0) right after one filled and stroked (mode 2) is filled only: it
/// joins the same type object, but not the stroked run, whether the glyphs before were filled
/// only, filled and stroked, or both, and a glyph filled and stroked after it is stroked again
/// (#8300).
#[test]
fn a_glyph_filled_only_after_one_filled_and_stroked_is_not_stroked() {
    let run = |text: &str, stroked: bool| (text.to_string(), true, stroked);
    let cases = [
        ("2 Tr (B) Tj 0 Tr (C) Tj", vec![run("B", true), run("C", false)]),
        ("0 Tr (A) Tj 2 Tr (B) Tj 0 Tr (C) Tj", vec![run("A", false), run("B", true), run("C", false)]),
        ("2 Tr (B) Tj 0 Tr (C) Tj 2 Tr (D) Tj", vec![run("B", true), run("C", false), run("D", true)]),
        ("2 Tr (AB) Tj 0 Tr (CD) Tj", vec![run("AB", true), run("CD", false)]),
        ("0 Tr (A) Tj 2 Tr (BC) Tj", vec![run("A", false), run("BC", true)]),
    ];
    for (show, want) in cases {
        let content = format!("BT /F1 48 Tf 20 80 Td {show} 0 Tr ET");
        assert_eq!(type_runs(&content), [want], "{content}");
    }
}

/// Fill and stroke rendering glyph by glyph, and a word filled whole then stroked whole at the
/// same place, still come in as one run filled and stroked (#8300).
#[test]
fn glyphs_filled_and_stroked_one_by_one_stay_one_run() {
    for content in [
        "BT /F1 48 Tf 20 80 Td 2 Tr (A) Tj (B) Tj (C) Tj 0 Tr ET",
        "BT /F1 48 Tf 1 0 0 1 20 80 Tm 0 Tr (ABC) Tj 1 Tr 1 0 0 1 20 80 Tm (ABC) Tj 0 Tr ET",
    ] {
        assert_eq!(type_runs(content), [vec![("ABC".to_string(), true, true)]], "{content}");
    }
}

/// Fill and stroke rendering of a `TJ` whose kerning starts a new line part way through: the
/// reader fills every glyph of the operator before it strokes them, and each part comes in as
/// type filled and stroked, in the order drawn, not as each part filled and then each part
/// stroked over it (#8543). So too a `TJ` that jumps back to start a line before it and one whose
/// kerning starts two new lines. In a span with replacement text (`ActualText`) each part takes its
/// share of the text, filled and stroked; small kerning keeps one line as before.
#[test]
fn a_tj_whose_kerning_starts_a_new_line_is_filled_and_stroked() {
    // Each type object as its text, and whether all of it is filled and all of it stroked.
    let objects = |content: &str| -> Vec<(String, bool, bool)> {
        type_runs(content)
            .into_iter()
            .map(|runs| (runs.iter().map(|r| r.0.as_str()).collect(), runs.iter().all(|r| r.1), runs.iter().all(|r| r.2)))
            .collect()
    };
    let both = |text: &str| (text.to_string(), true, true);
    for mode in ["2", "6"] {
        let cases = [
            ("/F1 48 Tf 20 80 Td [(AB) -3500 (CD)] TJ", vec![both("AB"), both("CD")]),
            ("/F1 24 Tf 20 80 Td [(AB) -3500 (CD) -3500 (EF)] TJ", vec![both("AB"), both("CD"), both("EF")]),
            ("/F1 24 Tf 200 80 Td [(AB) 6000 (CD)] TJ", vec![both("AB"), both("CD")]),
            ("/F1 48 Tf 20 80 Td [(AB) -100 (CD)] TJ", vec![both("ABCD")]),
            // In a span with replacement text, which each part takes its characters or words of.
            ("/F1 48 Tf 20 80 Td /Span << /ActualText (ABCD) >> BDC [(AB) -3500 (CD)] TJ EMC", vec![both("AB"), both("CD")]),
            ("/F1 24 Tf 20 160 Td /Span << /ActualText (one two) >> BDC (AB) Tj 0 -100 Td (CD) Tj EMC", vec![both("one "), both("two")]),
            // A line that starts with a space.
            ("/F1 24 Tf 20 160 Td /Span << /ActualText (AB CD) >> BDC (AB) Tj 0 -100 Td ( CD) Tj EMC", vec![both("AB "), both("CD")]),
        ];
        for (show, want) in cases {
            let content = format!("BT {mode} Tr {show} 0 Tr ET");
            assert_eq!(objects(&content), want, "{content}: {:?}", type_runs(&content));
        }
    }
}

/// Stroke rendering (modes 1 and 5) of a `TJ` whose kerning starts a new line stays stroke only,
/// one type object per line (#8543).
#[test]
fn a_stroked_tj_whose_kerning_starts_a_new_line_stays_stroke_only() {
    for mode in ["1", "5"] {
        let content = format!("BT {mode} Tr /F1 48 Tf 20 80 Td [(AB) -3500 (CD)] TJ 0 Tr ET");
        let want = [vec![("AB".to_string(), false, true)], vec![("CD".to_string(), false, true)]];
        assert_eq!(type_runs(&content), want, "{content}");
    }
}

/// Translucent type filled and stroked by a `TJ` whose kerning starts a new line is one object for
/// each part at the file's opacity, its stroke replacing its fill, though the file fills both parts
/// before it strokes the first (#8015, #8543).
#[test]
fn a_translucent_tj_whose_kerning_starts_a_new_line_is_one_object_for_each_part() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /ExtGState << /G << /ca 0.5 /CA 0.5 >> >>";
    let content = "/G gs 0 0 0 RG 1 1 0.8 rg 3 w BT 2 Tr /F1 48 Tf 20 80 Td [(AB) -3500 (CD)] TJ 0 Tr ET";
    let bytes = pdf(&[PdfPage { resources: resources.into(), ..PdfPage::new(300.0, 200.0, content) }], None);
    let part = |text| one_opacity(text, 128.0 / 255.0);
    assert_eq!(type_looks(&import(&bytes).unwrap()), [part("AB"), part("CD")], "{content}");
}

/// Fill and stroke rendering of a `TJ` whose kerning goes back to draw a glyph again where it
/// drew one before, on a line of its own: the reader strokes the glyphs in the order it filled
/// them, so each copy is filled and stroked, whether the copy drawn last ends the operator (the
/// open line) or a line after it does (a finished one), and however often it comes back
/// (#8543). A glyph filled and stroked by an operator of its own where one filled before stands
/// still strokes only the one filled last (#8015).
#[test]
fn a_tj_that_draws_a_glyph_again_where_it_drew_one_strokes_each_copy() {
    let both = |text: &str| vec![(text.to_string(), true, true)];
    // Helvetica at 48 points: A and B are 667 units wide, so 4834 back after B (3500 on from A)
    // draws A again where the first A stands.
    for mode in ["2", "6"] {
        let cases = [
            ("[(A) -3500 (B) 4834 (A)] TJ", vec![both("A"), both("B"), both("A")]),
            ("[(A) -3500 (B) 4834 (A) -6000 (C)] TJ", vec![both("A"), both("B"), both("A"), both("C")]),
            ("[(A) -3500 (B) 4834 (A) -3500 (B)] TJ", vec![both("A"), both("B"), both("A"), both("B")]),
            ("[(A) -3500 (B) 4834 (A) -3500 (B) 4834 (A)] TJ", vec![both("A"), both("B"), both("A"), both("B"), both("A")]),
        ];
        for (show, want) in cases {
            let content = format!("BT {mode} Tr /F1 48 Tf 20 80 Td {show} 0 Tr ET");
            assert_eq!(type_runs(&content), want, "{content}");
        }
    }
    let content = "BT 0 Tr /F1 48 Tf 20 80 Td [(A) -3500 (B) 4834] TJ 2 Tr (A) Tj 0 Tr ET";
    let want = [vec![("A".to_string(), true, false)], vec![("B".to_string(), true, false)], both("A")];
    assert_eq!(type_runs(content), want, "{content}");
}

/// A stroke pass longer than the importer holds at once ([`MAX_HELD`] strokes) is matched to its
/// own operator's glyphs, in the order filled: an `A` filled by an operator of its own, then `A`
/// and 4,096 `B`s filled and stroked from the same place, strokes the second `A`, not the first
/// (#8543).
#[test]
fn a_long_stroke_pass_strokes_its_own_glyphs_not_one_filled_before() {
    let bs = "B".repeat(4096);
    let content = format!("BT /F1 2 Tf 1 0 0 1 20 80 Tm 0 Tr (A) Tj 1 0 0 1 20 80 Tm 2 Tr (A{bs}) Tj 0 Tr ET");
    let looks: Vec<Vec<(String, bool, bool)>> = type_runs(&content);
    let want = [vec![("A".to_string(), true, false)], vec![(format!("A{bs}"), true, true)]];
    assert!(looks == want, "{:?}", looks.iter().map(|t| t.iter().map(|r| (r.0.len(), r.1, r.2)).collect::<Vec<_>>()).collect::<Vec<_>>());
}

/// Stroked type of its own (a stroke over no glyph filled) ends the stroke pass of the glyphs
/// filled before it: an `A` filled, a `B` filled on a line of its own, a `C` stroked after the
/// `B`, then a stroke over the `A` is type of its own, drawn last, not a stroke joined to the
/// `A` drawn under the `B` and `C` (#8543).
#[test]
fn a_stroke_after_stroked_type_of_its_own_does_not_join_a_glyph_filled_before() {
    let content = "BT /F1 48 Tf 1 0 0 1 20 80 Tm 0 Tr (A) Tj 1 0 0 1 20 140 Tm (B) Tj 1 Tr (C) Tj 1 0 0 1 20 80 Tm (A) Tj 0 Tr ET";
    let run = |text: &str, fill: bool, stroke: bool| (text.to_string(), fill, stroke);
    let want = [vec![run("A", true, false)], vec![run("B", true, false), run("C", false, true)], vec![run("A", false, true)]];
    assert_eq!(type_runs(content), want, "{content}");
}

/// A stroke in an ActualText span goes over a glyph that span filled, not one an earlier span
/// filled at the same place: each span's replacement text comes in (#8543).
#[test]
fn a_stroke_in_an_actual_text_span_does_not_take_an_earlier_spans_glyph() {
    let content = "BT /F1 48 Tf 0 Tr /Span << /ActualText (First) >> BDC 1 0 0 1 20 80 Tm (A) Tj EMC 1 0 0 1 20 140 Tm (B) Tj \
                   /Span << /ActualText (Second) >> BDC 1 Tr 1 0 0 1 20 80 Tm (A) Tj EMC 0 Tr ET";
    let run = |text: &str, fill: bool, stroke: bool| vec![(text.to_string(), fill, stroke)];
    assert_eq!(type_runs(content), [run("First", true, false), run("B", true, false), run("Second", false, true)], "{content}");
}

/// Fill and stroke rendering of a `TJ` that draws a glyph again where it drew one, in an
/// ActualText span: the strokes go over the glyphs in the order filled, so the replacement text,
/// whole on the first glyph's line as the span goes back along its baseline, is filled and stroked,
/// not left to the copy drawn last, which shows no text (#8543).
#[test]
fn a_tj_that_draws_a_glyph_again_in_an_actual_text_span_strokes_the_replacement() {
    for mode in ["2", "6"] {
        for show in ["[(A) 667 (A)] TJ", "[(A) -500 (B) 1834 (A)] TJ", "[(A) -3500 (B) 4834 (A)] TJ"] {
            let content = format!("BT {mode} Tr /F1 48 Tf 20 80 Td /Span << /ActualText (ABA) >> BDC {show} EMC 0 Tr ET");
            assert_eq!(type_runs(&content), [vec![("ABA".to_string(), true, true)]], "{content}");
        }
    }
}

/// The lines of type one operator's fill pass finishes are kept for its stroke pass up to 64 at
/// a time: a `TJ` whose kerning starts 65 lines comes in as 65 type objects filled and stroked,
/// and one that starts 66 as a filled object and a stroked one for each part, the fills first,
/// as the file draws them (#8543).
#[test]
fn a_tj_over_more_lines_than_are_kept_comes_in_as_fill_and_stroke_apart() {
    let content = |n: usize| format!("BT 2 Tr /F1 4 Tf 20 80 Td [{}] TJ 0 Tr ET", vec!["(A)"; n].join(" -3500 "));
    let both = vec![("A".to_string(), true, true)];
    assert_eq!(type_runs(&content(65)), vec![both; 65]);
    let (fill, stroke) = (vec![("A".to_string(), true, false)], vec![("A".to_string(), false, true)]);
    let want: Vec<_> = std::iter::repeat_n(fill, 66).chain(std::iter::repeat_n(stroke, 66)).collect();
    assert_eq!(type_runs(&content(66)), want);
}

/// A `TJ` over more lines than are kept whose last part draws its first glyph again at the first
/// glyph's origin still comes in as a filled object and a stroked one for each part: the stroke
/// over the first glyph, whose line was finished, doesn't take the last part's fill (#8543).
#[test]
fn a_tj_over_more_lines_than_are_kept_that_ends_where_it_began_stays_fill_and_stroke_apart() {
    // Helvetica's A is 667 units wide: 65 As and 64 kerns of 3,500 back to the first A's origin.
    let parts = vec!["(A)"; 65].join(" -3500 ");
    let content = format!("BT 2 Tr /F1 4 Tf 20 80 Td [{parts} 267355 (A)] TJ 0 Tr ET");
    let (fill, stroke) = (vec![("A".to_string(), true, false)], vec![("A".to_string(), false, true)]);
    let want: Vec<_> = std::iter::repeat_n(fill, 66).chain(std::iter::repeat_n(stroke, 66)).collect();
    assert_eq!(type_runs(&content), want);
}

/// Type filled and stroked right after a `TJ` over more lines than are kept is filled and
/// stroked as before, whether the `TJ` was filled and stroked or filled only (#8543).
#[test]
fn type_after_a_tj_over_more_lines_than_are_kept_is_filled_and_stroked() {
    let parts = vec!["(A)"; 66].join(" -3500 ");
    for mode in ["2", "0"] {
        let content = format!("BT /F1 4 Tf 20 80 Td {mode} Tr [{parts}] TJ 2 Tr /F1 48 Tf 1 0 0 1 40 150 Tm (B) Tj 0 Tr ET");
        let types = type_runs(&content);
        assert_eq!(types.len(), if mode == "2" { 133 } else { 67 }, "{content}");
        assert_eq!(types.last(), Some(&vec![("B".to_string(), true, true)]), "{content}");
    }
}

/// The start and end of an ActualText span end the stroke pass of the glyphs filled before them,
/// for the stroke over the glyph filled last too: a stroke after the span over the glyph its
/// replacement text came with, or over a glyph filled before an empty span, is type of its own,
/// and the glyph keeps its fill only (#8543).
#[test]
fn a_stroke_after_an_actual_text_span_does_not_take_a_glyph_filled_before_it() {
    let run = |text: &str, fill: bool, stroke: bool| vec![(text.to_string(), fill, stroke)];
    let cases = [
        "/Span << /ActualText (A) >> BDC 1 0 0 1 20 80 Tm (A) Tj EMC 1 Tr 1 0 0 1 20 80 Tm (A) Tj",
        "1 0 0 1 20 80 Tm (A) Tj /Span << /ActualText (B) >> BDC EMC 1 Tr 1 0 0 1 20 80 Tm (A) Tj",
    ];
    for show in cases {
        let content = format!("BT /F1 48 Tf 0 Tr {show} 0 Tr ET");
        assert_eq!(type_runs(&content), [run("A", true, false), run("A", false, true)], "{content}");
    }
}

/// A glyph stroked twice where it was drawn, by stroke rendering or by fill and stroke rendering
/// then stroke rendering, is one type object, as before: a stroke over the glyph drawn last
/// restyles it when nothing ended its stroke pass (#7741, #8015).
#[test]
fn a_glyph_stroked_again_where_it_was_drawn_stays_one_type_object() {
    for (show, fill) in [("1 Tr (A) Tj", false), ("2 Tr (A) Tj", true)] {
        let content = format!("BT /F1 48 Tf {show} 1 Tr 1 0 0 1 20 80 Tm (A) Tj 0 Tr ET").replace("Tf ", "Tf 1 0 0 1 20 80 Tm ");
        assert_eq!(type_runs(&content), [vec![("A".to_string(), fill, true)]], "{content}");
    }
}

/// The last glyph of a run stroked again where it was drawn, in another stroke color, splits off
/// into its own run with that stroke; the glyphs before it keep theirs.
#[test]
fn the_last_glyph_stroked_again_in_another_color_splits_off_with_that_stroke() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    // Helvetica's A is 667 units wide, so in 48-point type B stands at 20 + 32.016.
    let content = "0 0 0 RG 1 1 0.8 rg 3 w BT /F1 48 Tf 1 0 0 1 20 80 Tm 2 Tr (AB) Tj 1 0 0 RG 1 Tr 1 0 0 1 52.016 80 Tm (B) Tj 0 Tr ET";
    let resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    let d = import(&pdf(&[PdfPage { resources: resources.into(), ..PdfPage::new(300.0, 200.0, content) }], None)).unwrap();
    let mut types = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            types.push(t.runs.iter().map(|r| (r.text.clone(), !r.style.fill.is_none(), r.style.stroke.color())).collect::<Vec<_>>());
        }
    });
    let want = [vec![("A".to_string(), true, Some(Color::BLACK)), ("B".to_string(), true, Some(Color::rgb(1.0, 0.0, 0.0)))]];
    assert_eq!(types, want);
}

/// A stroke pass longer than the importer holds at once ([`MAX_HELD`] strokes) goes over its own
/// operator's glyphs, filled right before it, also when an operator before it filled the same
/// glyphs at the same places: `A` and 4,095 `B`s filled, then `A` and 4,096 `B`s filled and
/// stroked from the same place strokes the second operator's glyphs, not the first one's (#8543).
#[test]
fn a_long_stroke_pass_does_not_take_the_same_glyphs_filled_by_an_operator_before() {
    let (before, now) = ("B".repeat(4095), "B".repeat(4096));
    let content = format!("BT /F1 2 Tf 1 0 0 1 20 80 Tm 0 Tr (A{before}) Tj 1 0 0 1 20 80 Tm 2 Tr (A{now}) Tj 0 Tr ET");
    let looks: Vec<Vec<(String, bool, bool)>> = type_runs(&content);
    let want = [vec![(format!("A{before}"), true, false)], vec![(format!("A{now}"), true, true)]];
    assert!(looks == want, "{:?}", looks.iter().map(|t| t.iter().map(|r| (r.0.len(), r.1, r.2)).collect::<Vec<_>>()).collect::<Vec<_>>());
}

/// A page drawing `first`, then `lines` lines of type filled only, each of `glyphs` `A`s, then
/// `Title` filled and stroked by one `Tj` (mode 2) at 40, 150 in 24-point type, after `between`.
/// Each line starts right of the one before it, so that they don't make one type object.
fn dense_then_title(first: &str, lines: usize, glyphs: usize, between: &str) -> String {
    let line = format!("({}) Tj 0.1 -1 Td", "A".repeat(glyphs));
    let dense = vec![line; lines].join(" ");
    let title = "/F1 24 Tf 1 0 0 1 40 150 Tm (Title) Tj";
    format!("BT 0 Tr {first} /F1 1 Tf 1 0 0 1 10 190 Tm {dense} ET {between} BT 2 Tr {title} 0 Tr ET").replace("{title}", title)
}

/// Type filled and stroked after a page of type filled only, more lines than a fill pass keeps
/// for its stroke pass, comes in as one type object filled and stroked, with or without a path
/// drawn between them: neither the lines finished past the 64 kept nor more than 4,096 glyphs'
/// worth of them make the title's first stroke the start of a stroke pass over them (#8549).
#[test]
fn type_filled_and_stroked_after_a_dense_page_of_filled_type_is_filled_and_stroked() {
    let title = vec![("Title".to_string(), true, true)];
    for (lines, glyphs) in [(150, 50), (70, 1)] {
        for between in ["", "0 0 m 10 10 l S"] {
            let types = type_runs(&dense_then_title("", lines, glyphs, between));
            assert_eq!(types.len(), lines + 1, "{lines} lines of {glyphs}, {between:?}");
            assert_eq!(types.last(), Some(&title), "{lines} lines of {glyphs}, {between:?}");
        }
    }
}

/// Type filled and stroked where a glyph filled only stood, on a line finished past the 64 kept,
/// comes in as one type object filled and stroked when a path is drawn between them: nothing is
/// drawn between an operator's fill pass and its stroke pass, so the path ends the stroke pass
/// of every glyph filled before it (#8549).
#[test]
fn type_filled_and_stroked_over_a_finished_glyph_after_a_path_is_filled_and_stroked() {
    let content = dense_then_title("{title}", 70, 1, "0 0 m 10 10 l S");
    let types = type_runs(&content);
    assert_eq!(types.len(), 72, "{content}");
    assert_eq!(types.first(), Some(&vec![("Title".to_string(), true, false)]), "{content}");
    assert_eq!(types.last(), Some(&vec![("Title".to_string(), true, true)]), "{content}");
}

/// A `TJ` over more lines than are kept, with a glyph kept as an outline after the lines it
/// finished past the 64 kept, whose last part draws its first glyph again at the first glyph's
/// origin, still comes in as a filled object and a stroked one for each part: the glyph after
/// the outline starts a line in the middle of the fill pass, which keeps the glyphs of the lines
/// finished, so the stroke over the first glyph doesn't take the last part's fill (#8549).
#[test]
fn an_outline_glyph_in_a_tj_over_more_lines_than_are_kept_leaves_fill_and_stroke_apart() {
    // Helvetica's A is 667 units wide and code 1 draws no character (kept as an outline) and
    // advances none: 66 As and 65 kerns of 3,500 back to the first A's origin.
    let parts = vec!["(A)"; 66].join(" -3500 ");
    let content = format!("BT 2 Tr /F1 4 Tf 20 80 Td [{parts} (\\001) 271522 (A)] TJ 0 Tr ET");
    let (fill, stroke) = (vec![("A".to_string(), true, false)], vec![("A".to_string(), false, true)]);
    let want: Vec<_> = std::iter::repeat_n(fill, 67).chain(std::iter::repeat_n(stroke, 67)).collect();
    assert_eq!(type_runs(&content), want);
}
