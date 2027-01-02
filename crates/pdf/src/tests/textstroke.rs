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

/// The boxes of the underline and strikethrough bars of `t`, in the document.
fn bars(t: &TextObject) -> Vec<craft_geom::Rect> {
    use craft_geom::kurbo::Shape;
    let db = vectorcraft_text::FontDb::global();
    vectorcraft_text::decorations(&vectorcraft_text::layout(db, t), db, t)
        .iter()
        .map(|(_, bar)| t.xf.transform_rect_bbox(bar.bounding_box()))
        .collect()
}

/// Check the colors of points of `d` on the canvas and in its exported PDF.
#[track_caller]
fn assert_drawn_and_written(d: &Document, points: &[(Point, [u8; 4])]) {
    let back = import(&export(d, &PdfOptions::default()).unwrap()).unwrap();
    for (name, d) in [("canvas", d), ("PDF", &back)] {
        let img = vectorcraft_testkit::raster::render_region(d, craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0), 4.0);
        for (p, want) in points {
            let got = img.pixel((p.x * 4.0) as u32, (p.y * 4.0) as u32);
            assert!(vectorcraft_testkit::raster::channel_diff(got, *want) < 24, "{name} at {p:?}: {got:?}, want {want:?}");
        }
    }
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// Where a strikethrough crosses a letter, a stroke outside the type leaves the fill clear, as on
/// the canvas: a stroke of the characters and one of the type object itself.
#[test]
fn an_outside_stroke_stays_off_where_a_strikethrough_crosses_a_letter() {
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let fill = CharStyle { size: 120.0, fill: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), strikethrough: true, ..CharStyle::default() };
    let characters = CharStyle { stroke: blue.clone(), stroke_width: 6.0, stroke_align: StrokeAlign::Outside, ..fill.clone() };
    let object = StrokeLayer { align: StrokeAlign::Outside, ..StrokeLayer::new(blue, 6.0) };
    for (style, items) in [(characters, vec![]), (fill, vec![AppearanceItem::Stroke(object)])] {
        let t = TextObject::point(Point::new(60.0, 150.0), "I", style);
        let bars = bars(&t);
        assert_eq!(bars.len(), 1, "a strikethrough");
        // The middle of the bar is in the stem of the letter, and the stroke runs around its end.
        let (crossing, beside) = (bars[0].center(), Point::new(bars[0].x0 - 3.0, bars[0].center().y));
        let mut d = Document::new(200.0, 200.0);
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        n.appearance.items = items;
        d.insert(d.default_layer(), 0, n).unwrap();
        assert_drawn_and_written(&d, &[(crossing, RED), (beside, BLUE)]);
    }
}

/// The clip outside parts too thin to unite at their own size is exact when a pattern or the type's
/// transform enlarges them.
#[test]
fn the_clip_outside_a_shape_is_as_fine_as_its_size_on_the_page() {
    use craft_geom::{Affine, Rect, shapes};
    let inexact = |mut d: Document, n: Node| {
        d.insert(d.default_layer(), 0, n).unwrap();
        let warnings = export_with_report(&d, &PdfOptions::default()).unwrap().warnings;
        warnings.iter().any(|w| w == vectorcraft_doc::stroke_geometry::OUTSIDE_CLIP_INEXACT)
    };
    for (scale, want) in [(1.0, true), (100.0, false)] {
        // Bars that cross in the middle of a 100 pt tile.
        let mut cross = shapes::rectangle(Rect::new(0.0, 49.9998, 100.0, 50.0002));
        cross.subpaths.extend(shapes::rectangle(Rect::new(49.9998, 0.0, 50.0002, 100.0)).subpaths);
        let mut look = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.01);
        look.stroke_mut().unwrap().align = StrokeAlign::Outside;
        let mut d = Document::new(80.0, 80.0);
        let art = Node::path(vectorcraft_doc::NodeId(0), cross, look);
        let mut tile = vectorcraft_doc::PatternDef::new("Tile", vec![std::sync::Arc::new(art)]);
        tile.tile = Rect::new(0.0, 0.0, 100.0, 100.0);
        d.patterns.push(tile);
        let xf = Affine::translate((40.0, 40.0)) * Affine::scale(scale) * Affine::translate((-50.0, -50.0));
        let fill = vectorcraft_doc::Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf }, Paint::None, 0.0);
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0)), fill);
        assert_eq!(inexact(d, square), want, "a tile drawn {scale} times as large");
    }
    for (scale, want) in [(1.0, true), (200.0, false)] {
        // A strikethrough 0.0005 pt thick crosses two letters 100 pt apart.
        let style = CharStyle {
            size: 0.01,
            tracking: 1e7,
            strikethrough: true,
            stroke: Paint::solid(Color::BLACK),
            stroke_width: 0.001,
            stroke_align: StrokeAlign::Outside,
            ..Default::default()
        };
        let mut t = TextObject::point(Point::new(60.0, 150.0), "II", style);
        t.xf *= Affine::scale(scale);
        let mut d = Document::new(200.0, 200.0);
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        assert_eq!(inexact(d, n), want, "type drawn {scale} times as large");
    }
}

/// An underline reaches under trailing spaces, past the type's bounds: a stroke outside the type is
/// drawn around it there, and leaves its fill clear.
#[test]
fn an_outside_stroke_reaches_an_underline_under_trailing_spaces() {
    let style = CharStyle {
        size: 60.0,
        fill: Paint::solid(Color::rgb(1.0, 0.0, 0.0)),
        stroke: Paint::solid(Color::rgb(0.0, 0.0, 1.0)),
        stroke_width: 6.0,
        stroke_align: StrokeAlign::Outside,
        stroke_join: LineJoin::Round,
        underline: true,
        ..CharStyle::default()
    };
    let t = TextObject::point(Point::new(20.0, 100.0), "I        ", style);
    let bars = bars(&t);
    assert_eq!(bars.len(), 1, "an underline");
    let type_box = t.xf.transform_rect_bbox(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
    assert!(type_box.x1 + 20.0 < bars[0].x1, "the underline passes the type's bounds: {:?}, {type_box:?}", bars[0]);
    let (inside, below) = (Point::new(bars[0].x1 - 10.0, bars[0].center().y), Point::new(bars[0].x1 - 10.0, bars[0].y1 + 3.0));
    let mut d = Document::new(200.0, 200.0);
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    d.insert(d.default_layer(), 0, n).unwrap();
    assert_drawn_and_written(&d, &[(inside, RED), (below, BLUE)]);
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

/// `text` filled at opacity `fill`, and over it the same type stroked at opacity `stroke`: the objects of
/// a knockout group, in which the stroke replaces the fill below it.
fn fill_and_stroke(text: &str, fill: f32, stroke: f32) -> [TypeLook; 2] {
    [(text.to_string(), fill, (true, false), vec![]), (text.to_string(), stroke, (false, true), vec![])]
}

/// A glyph filled at one opacity and stroked at another (`ca` and `CA` differ) is a filled object and a
/// stroked one with those opacities, in a knockout group. Two such operators whose glyphs are close
/// enough for the second stroke to be over the first glyph are one group, the second glyph's fill over
/// the first one's stroke.
#[test]
fn a_glyph_stroked_at_another_opacity_than_its_fill_keeps_both_opacities() {
    let own = |text| fill_and_stroke(text, 64.0 / 255.0, 191.0 / 255.0);
    for (show, want) in [("(A) Tj", vec![own("A")]), ("(A) Tj (B) Tj", vec![own("A"), own("B")])] {
        let content = format!("/G gs 1 0 0 rg 0 0 1 RG 2 w BT /F1 20 Tf 2 Tr 1 0 0 1 10 20 Tm {show} 0 Tr ET");
        let d = import(&crate::tests::reader_compat::text_pdf(&content)).unwrap();
        assert_eq!(type_looks(&d), want.concat(), "{content}");
        assert_eq!(knocked_out(&d), [vec!["type"; 2 * want.len()]], "{content}");
    }
}

/// Lines of type whose see-through strokes replace the fills below them join as other lines do: the group
/// has all of them filled, and all of them stroked. A line whose stroke another text object draws at the
/// same opacities is no line of them, as its fill shows through.
#[test]
fn lines_whose_strokes_replace_their_fills_join_in_one_knockout_group() {
    const HALF: f32 = 128.0 / 255.0;
    let show = |mode: u8, y: usize| format!("BT /F1 24 Tf {mode} Tr 1 0 0 1 20 {y} Tm (AB) Tj ET ");
    let joined = "BT /F1 24 Tf 2 Tr 20 150 Td (AB) Tj 0 -30 Td (AB) Tj 0 -30 Td (AB) Tj ET".to_string();
    let mixed = show(2, 150) + &show(0, 120) + &show(1, 120);
    let mut one_of_each = fill_and_stroke("AB", 1.0, HALF).to_vec();
    one_of_each.push(("AB".to_string(), 1.0, (true, false), vec![("stroke", HALF)]));
    for (content, want) in [(joined, fill_and_stroke("AB\nAB\nAB", 1.0, HALF).to_vec()), (mixed, one_of_each)] {
        let d = with_states("/G << /ca 1 /CA 0.5 >>", &format!("0.5 w /G gs {content}"));
        assert_eq!(type_looks(&d), want, "{content}");
        assert_eq!(knocked_out(&d), [["type", "type"]], "{content}");
    }
}

/// Lines whose strokes may reach each other's fills keep a knockout group each: in one group the first
/// line's stroke would replace the fill of the second.
#[test]
fn lines_with_touching_painted_areas_keep_separate_knockout_groups() {
    let lines = "BT /F1 24 Tf 2 Tr 20 150 Td (H) Tj 0 -24 Td (H) Tj ET";
    // The miter limit extends the painted area boxes beyond the outlines of these strokes.
    for (width, groups) in [(4.0, 2), (0.5, 1)] {
        let content = format!("{width} w 0 j 4 M /G gs {lines}");
        let d = with_states("/G << /ca 1 /CA 0.5 >>", &content);
        assert_eq!(knocked_out(&d), vec![vec!["type", "type"]; groups], "{content}");
    }
}

/// A see-through stroke that replaces the fill below it is drawn as on the outlines of the glyphs: on
/// upright type, whose characters have it, and on type slanted by its text matrix, where it is the
/// object's own, as the pen is round.
#[test]
fn a_see_through_stroke_over_a_fill_it_replaces_draws_as_on_outlines() {
    use vectorcraft_testkit::raster::{assert_similar, render_artboard};
    const HALF: f32 = 128.0 / 255.0;
    let upright = fill_and_stroke("A", 1.0, HALF);
    let slanted = [upright[0].clone(), ("A".to_string(), HALF, (false, false), vec![("stroke", 1.0)])];
    for (slant, want) in [("0", upright), ("0.6", slanted)] {
        let content = format!("/G gs 1 0 0 rg 0 0 1 RG 4 w BT /F1 40 Tf 2 Tr 1 0 {slant} 1 10 10 Tm (A) Tj 0 Tr ET");
        let bytes = crate::tests::reader_compat::text_pdf_with("/ca 1 /CA 0.5", &content);
        let read = |text_as| import_with_report(&bytes, &ImportOptions { text_as, ..Default::default() }).unwrap().document;
        let (typed, outlined) = (read(TextAs::Text), read(TextAs::Outlines));
        assert_eq!((type_looks(&typed), type_looks(&outlined).len()), (want.to_vec(), 0), "{content}");
        assert_eq!(knocked_out(&typed), [["type", "type"]], "{content}");
        let (typed, outlined) = (render_artboard(&typed), render_artboard(&outlined));
        assert!(outlined.ink() > 100, "{content}: the type is drawn");
        assert_similar(&typed, &outlined, 4.0, 0.005);
    }
}

/// The knockout group of a fill and a stroke that replaces it is one of the import's objects. Without room
/// for it the two stay apart, and a warning tells that the fill shows through. Lines that join need one
/// group.
#[test]
fn a_stroke_without_room_for_its_knockout_group_is_told_with_a_warning() {
    // The limit is this thread's, and `import_with_report` may read the file on another.
    let grouped_and_told = |show: &str, text: &str, objects: usize| {
        let content = format!("/G gs 1 0 0 rg 0 0 1 RG 0.2 w BT /F1 10 Tf 2 Tr 10 44 Td {show} 0 Tr ET");
        let bytes = crate::tests::reader_compat::text_pdf_with("/ca 1 /CA 0.5", &content);
        let old = crate::import::TEST_MAX_OBJECTS.replace(objects);
        let r = crate::import::read(&bytes, &ImportOptions::default());
        crate::import::TEST_MAX_OBJECTS.set(old);
        let r = r.unwrap();
        assert_eq!(type_looks(&r.document), fill_and_stroke(text, 1.0, 128.0 / 255.0), "{objects} objects: {:?}", r.warnings);
        (knocked_out(&r.document).len(), r.warnings.iter().any(|w| w == crate::import::TYPE_STROKES_SHOW_FILLS))
    };
    let (one, three) = ("(A) Tj", "(A) Tj 0 -12 Td (A) Tj 0 -12 Td (A) Tj");
    assert_eq!([grouped_and_told(one, "A", 2), grouped_and_told(one, "A", 3)], [(0, true), (1, false)]);
    assert_eq!([grouped_and_told(three, "A\nA\nA", 6), grouped_and_told(three, "A\nA\nA", 7)], [(0, true), (1, false)]);
}

/// The see-through strokes of a span over parts of its line are in one knockout group with the filled type
/// they replace, and so is a stroke whose pen leans with the type. With text knockout off, a stroke still
/// replaces the fill of its own operator, and one of another operator stays over it.
#[test]
fn strokes_over_parts_of_a_line_and_leaning_strokes_replace_the_fill() {
    let span = in_span("AiB", "/G gs 2 Tr (A) Tj 0 Tr (i) Tj 2 Tr (B) Tj");
    let later = in_span("AiB", "/G gs 0 Tr (AiB) Tj 1 Tr 1 0 0 1 20 80 Tm (A) Tj");
    let leaning = "1 0 0.3 1 0 0 cm /G gs BT 2 Tr /F1 48 Tf 20 80 Td (A) Tj 0 Tr ET".to_string();
    let none: [Vec<&str>; 0] = [];
    for (state, content, want) in [
        ("/ca 1 /CA 0.5", &span, &[vec!["type"; 3]][..]),
        ("/ca 1 /CA 0.5 /TK false", &span, &[vec!["type"; 3]][..]),
        ("/ca 1 /CA 0.5", &later, &[vec!["type"; 2]][..]),
        ("/ca 1 /CA 0.5 /TK false", &later, &none[..]),
        ("/ca 0.5 /CA 0.5", &leaning, &[vec!["type"; 2]][..]),
    ] {
        assert_eq!(knocked_out(&with_states(&format!("/G << {state} >>"), content)), want, "{state}: {content}");
    }
}

/// A see-through stroke over the end of a line without replacement text, whose operator filled its glyphs,
/// is in a knockout group with the line, with text knockout on or off. A stroke of another operator is in
/// one over the line of its text object with text knockout on alone, and none is over a line it is clear of.
#[test]
fn a_stroke_over_part_of_a_line_that_replaces_its_fill_is_in_a_knockout_group() {
    const HALF: f32 = 128.0 / 255.0;
    let show = |show: &str| format!("/G gs BT /F1 48 Tf 1 0 0 1 20 80 Tm {show} 0 Tr ET");
    let end = show("0 Tr (AB) Tj 2 Tr (C) Tj");
    let start = show("0 Tr (ABC) Tj 1 Tr 1 0 0 1 20 80 Tm (A) Tj");
    let apart = show("0 Tr (ABC) Tj ET BT /F1 48 Tf 1 Tr 1 0 0 1 20 80 Tm (A) Tj");
    let clear = show("0 Tr (ABC) Tj 1 Tr 1 0 0 1 220 80 Tm (A) Tj");
    for (state, content, fill, stroked, groups) in [
        ("/ca 1 /CA 0.5", &end, 1.0, "C", 1),
        ("/ca 0.5 /CA 0.5", &end, HALF, "C", 1),
        ("/ca 1 /CA 0.5 /TK false", &end, 1.0, "C", 1),
        ("/ca 1 /CA 0.5", &start, 1.0, "A", 1),
        ("/ca 1 /CA 0.5 /TK false", &start, 1.0, "A", 0),
        ("/ca 1 /CA 0.5", &apart, 1.0, "A", 0),
        ("/ca 1 /CA 0.5", &clear, 1.0, "A", 0),
    ] {
        let d = with_states(&format!("/G << {state} >>"), content);
        let look = |text: &str, opacity, characters| -> TypeLook { (text.to_string(), opacity, characters, vec![]) };
        assert_eq!(type_looks(&d), [look("ABC", fill, (true, false)), look(stroked, HALF, (false, true))], "{state}: {content}");
        assert_eq!(knocked_out(&d), vec![vec!["type", "type"]; groups], "{state}: {content}");
    }
}

/// An opaque stroke of a span goes in the knockout group of its line with a see-through one after it that
/// touches it, below that one as in the file.
#[test]
fn an_opaque_stroke_before_a_see_through_one_of_its_line_goes_in_their_knockout_group() {
    let states = "/F << /ca 0.5 /CA 1 >> /R << /ca 0.5 /CA 0.25 >>";
    let content = in_span("AB", "/F gs 2 Tr (A) Tj /R gs (B) Tj");
    let d = with_states(states, &content);
    let opacities: Vec<f32> = type_looks(&d).into_iter().map(|look| look.1).collect();
    assert_eq!(opacities, [128.0 / 255.0, 1.0, 64.0 / 255.0], "{content}");
    assert_eq!(knocked_out(&d), [["type"; 3]], "{content}");
}

/// The blend mode of each type object of `d`, bottom first.
fn type_blends(d: &Document) -> Vec<BlendMode> {
    let mut blends = vec![];
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            blends.push(n.blend);
        }
    });
    blends
}

/// The stroke of blended type replaces the fill below it as that of other type does: one object draws both
/// where the opacities are the same or the stroke is opaque, and else they are in a knockout group, in
/// which each keeps the blend mode. So are a fill and a blended stroke of one text object, whose modes
/// differ. The stroke of another text object stays over the fill it blends with.
#[test]
fn the_stroke_of_blended_type_replaces_its_fill() {
    use BlendMode::{Multiply, Normal};
    const HALF: f32 = 128.0 / 255.0;
    let at = "/F1 48 Tf 1 0 0 1 20 80 Tm";
    let one = format!("/G gs BT {at} 2 Tr (A) Tj 0 Tr ET");
    let two = format!("BT {at} 0 Tr (A) Tj /G gs 1 Tr {at} (A) Tj 0 Tr ET");
    let apart = format!("/G gs BT {at} 0 Tr (A) Tj ET BT {at} 1 Tr (A) Tj 0 Tr ET");
    // The pen is round, so the stroke of slanted type is the object's own.
    let slanted = two.replace("1 0 0 1", "1 0 0.6 1");
    let [half, opaque] = [HALF, 1.0].map(|stroke| fill_and_stroke("A", 1.0, stroke).to_vec());
    let round = vec![opaque[0].clone(), ("A".to_string(), 1.0, (false, false), vec![("stroke", 1.0)])];
    for (state, content, want, blends, groups) in [
        ("/ca 1 /CA 1", &slanted, round, vec![Normal, Multiply], 1),
        ("/ca 1 /CA 0.5", &one, half.clone(), vec![Multiply; 2], 1),
        ("/ca 0.5 /CA 0.5", &one, vec![one_opacity("A", HALF)], vec![Multiply], 0),
        ("/ca 0.5 /CA 1", &one, vec![own_paint("A", HALF, 1.0)], vec![Multiply], 0),
        ("/ca 1 /CA 1", &two, opaque, vec![Normal, Multiply], 1),
        ("/ca 1 /CA 0.5", &apart, half, vec![Multiply; 2], 0),
    ] {
        let d = with_states(&format!("/G << /BM /Multiply {state} >>"), content);
        assert_eq!((type_looks(&d), type_blends(&d)), (want, blends), "{state}: {content}");
        assert_eq!(knocked_out(&d), vec![vec!["type", "type"]; groups], "{state}: {content}");
    }
}

/// Blended type filled and stroked at two opacities is drawn over art as its glyphs' outlines are.
#[test]
fn blended_type_filled_and_stroked_draws_as_on_outlines() {
    use vectorcraft_testkit::raster::{assert_similar, render_artboard};
    let content = "1 1 0.5 rg 0 0 100 100 re f /G gs 1 0.5 0 rg 0 0.5 1 RG 4 w BT /F1 40 Tf 2 Tr 1 0 0 1 10 10 Tm (A) Tj 0 Tr ET";
    let bytes = crate::tests::reader_compat::text_pdf_with("/ca 1 /CA 0.5 /BM /Multiply", content);
    let read = |text_as| import_with_report(&bytes, &ImportOptions { text_as, ..Default::default() }).unwrap().document;
    let (typed, outlined) = (read(TextAs::Text), read(TextAs::Outlines));
    assert_eq!((type_looks(&typed).len(), type_looks(&outlined).len()), (2, 0));
    assert_similar(&render_artboard(&typed), &render_artboard(&outlined), 4.0, 0.005);
}

/// A see-through stroke over the fills of several lines of its text object replaces them all, that of its
/// own line included: the lines and the strokes are in one knockout group in the order drawn, also where
/// only the mitered corners of the stroke may reach the later line. When the lower line is stroked first,
/// it joins the upper fill right away if the stroke reaches it. At the wider spacing, the lower line gets
/// its own stroke first and joins the group when the upper line is stroked.
#[test]
fn a_stroke_over_several_filled_lines_of_its_text_object_is_in_one_group_with_them() {
    const HALF: f32 = 128.0 / 255.0;
    let content = |step: usize, strokes: [&str; 2]| {
        let line = |text: &str| format!("1 0 0 1 20 {} Tm ({text}) Tj ", if text == "AB" { 120 } else { 120 - step });
        let [first, second] = strokes.map(line);
        format!("/G gs BT /F1 48 Tf 0 Tr {}{}1 Tr {first}{second}0 Tr ET", line("AB"), line("CD"))
    };
    let filled = |text: &str, opacity| fill_and_stroke(text, opacity, HALF)[0].clone();
    let stroked = |text: &str| fill_and_stroke(text, 1.0, HALF)[1].clone();
    let in_order = vec![filled("AB", 1.0), filled("CD", 1.0), stroked("AB"), stroked("CD")];
    let lower_first = vec![filled("AB", 1.0), filled("CD", 1.0), stroked("CD"), stroked("AB")];
    // At one opacity, the line and its stroke stay one object in the group.
    let lower_joined = vec![filled("AB", HALF), one_opacity("CD", HALF), stroked("AB")];
    for (state, content, want) in [
        ("/ca 1 /CA 0.5", content(30, ["AB", "CD"]), in_order.clone()),
        ("/ca 1 /CA 0.5", content(45, ["AB", "CD"]), in_order),
        ("/ca 1 /CA 0.5", content(30, ["CD", "AB"]), lower_first.clone()),
        ("/ca 0.5 /CA 0.5", content(30, ["CD", "AB"]), lower_joined.clone()),
        ("/ca 1 /CA 0.5", content(45, ["CD", "AB"]), lower_first),
        ("/ca 0.5 /CA 0.5", content(45, ["CD", "AB"]), lower_joined),
    ] {
        let d = with_states(&format!("/G << {state} >>"), &content);
        assert_eq!(knocked_out(&d), [vec!["type"; want.len()]], "{state}: {content}");
        assert_eq!(type_looks(&d), want, "{state}: {content}");
    }
}

/// An overprinting stroke between a line and a see-through stroke of its text object stays between them: in a
/// knockout group it would replace the fill it prints over.
#[test]
fn an_overprinting_stroke_goes_in_no_knockout_group() {
    for (overprint, want) in [(true, 3), (false, 1)] {
        let mut d = Document::new(300.0, 100.0);
        let mut lines = vec![
            typed_line(&mut d, "AB", 20.0, red_fill(), 0.5),
            typed_line(&mut d, "A", 20.0, CharStyle { overprint_stroke: overprint, ..blue_stroke() }, 1.0),
            typed_line(&mut d, "B", 50.0, blue_stroke(), 0.25),
        ];
        lines.iter_mut().for_each(|(_, facts)| facts.knockout_object = Some(0));
        let nodes = rebuilt(&mut d, lines, |_| {});
        assert_eq!(nodes.len(), want, "overprints: {overprint}");
    }
}

/// A line of an earlier text object, with the glyph a stroke goes over at the same place, is not in the
/// knockout group of the text object of that stroke, which shows it.
#[test]
fn a_line_of_an_earlier_text_object_stays_below_the_knockout_group() {
    let mut d = Document::new(300.0, 100.0);
    let mut lines = vec![
        typed_line(&mut d, "AC", 20.0, red_fill(), 0.5),
        typed_line(&mut d, "AB", 20.0, red_fill(), 0.5),
        typed_line(&mut d, "A", 20.0, blue_stroke(), 0.25),
    ];
    for (at, (_, facts)) in lines.iter_mut().enumerate() {
        facts.knockout_object = Some(usize::from(at > 0));
        facts.strokes_own_fills = at == 2;
    }
    let nodes = rebuilt(&mut d, lines, |_| {});
    assert_eq!(nodes.iter().map(|n| n.children().map_or(1, Vec::len)).collect::<Vec<_>>(), [1, 2]);
    assert!(matches!(nodes[0].kind, NodeKind::Text(_)), "{:?}", nodes[0].kind);
}

/// A line below the lines of a knockout group joins it when a later stroke of their text object goes over it
/// too, and the group stays the only one.
#[test]
fn a_filled_line_joins_the_knockout_group_above_it() {
    let mut d = Document::new(300.0, 100.0);
    let mut lines = vec![
        typed_line(&mut d, "A", 20.0, red_fill(), 0.5),
        typed_line(&mut d, "B", 80.0, red_fill(), 0.5),
        typed_line(&mut d, "C", 85.0, blue_stroke(), 0.25),
        typed_line(&mut d, "DEF", 20.0, blue_stroke(), 0.25),
    ];
    lines.iter_mut().for_each(|(_, facts)| facts.knockout_object = Some(0));
    let nodes = rebuilt(&mut d, lines, |_| {});
    let texts = |n: &Node| {
        let text = |n: &Node| if let NodeKind::Text(t) = &n.kind { t.plain_text() } else { String::new() };
        n.children().map_or_else(|| vec![text(n)], |of| of.iter().map(|n| text(n)).collect())
    };
    assert_eq!(nodes.iter().map(|n| texts(n)).collect::<Vec<_>>(), [["A", "B", "C", "DEF"]]);
    assert_eq!(nodes[0].knockout, vectorcraft_doc::Knockout::On);
}

/// Two knockout groups of one text object become one when a later stroke of it goes over filled lines of both.
#[test]
fn a_stroke_over_two_knockout_groups_of_its_text_object_joins_them() {
    let mut d = Document::new(300.0, 100.0);
    let mut lines = vec![
        typed_line(&mut d, "A", 20.0, red_fill(), 0.5),
        typed_line(&mut d, "B", 25.0, blue_stroke(), 0.25),
        typed_line(&mut d, "D", 100.0, red_fill(), 0.5),
        typed_line(&mut d, "E", 105.0, blue_stroke(), 0.25),
        typed_line(&mut d, "FGHI", 20.0, blue_stroke(), 0.25),
    ];
    lines.iter_mut().for_each(|(_, facts)| facts.knockout_object = Some(0));
    let ids: Vec<_> = lines.iter().map(|(n, _)| n.id).collect();
    let last = lines.pop();
    let ids_in = |nodes: &[std::sync::Arc<Node>]| -> Vec<Vec<vectorcraft_doc::NodeId>> {
        nodes.iter().map(|n| n.children().map_or_else(|| vec![n.id], |of| of.iter().map(|n| n.id).collect())).collect()
    };
    let before = rebuilt(&mut d, lines.clone(), |_| {});
    assert_eq!(ids_in(&before), [&ids[..2], &ids[2..4]]);
    lines.extend(last);
    let after = rebuilt(&mut d, lines, |_| {});
    assert_eq!(ids_in(&after), [&ids[..]]);
}

/// A line that has its own stroke is replaced by a later stroke of its text object that goes over it, as a
/// line without one is: both lines are in one knockout group, each line and its stroke one object where one
/// draws both. So are lines a little further apart, of which only the strokes overlap. With text knockout
/// off there is no such group.
#[test]
fn a_stroke_over_a_line_with_its_own_stroke_is_in_one_group_with_it() {
    const HALF: f32 = 128.0 / 255.0;
    let content = |step| format!("/G gs BT /F1 24 Tf 2 Tr 1 0 0 1 20 150 Tm (H) Tj 0 -{step} Td (H) Tj 0 Tr ET");
    let apart = [fill_and_stroke("H", 1.0, HALF), fill_and_stroke("H", 1.0, HALF)].concat();
    let one = vec![one_opacity("H", HALF); 2];
    for (state, want, groups) in [
        ("/ca 1 /CA 0.5", apart.clone(), vec![vec!["type"; 4]]),
        ("/ca 0.5 /CA 0.5", one.clone(), vec![vec!["type"; 2]]),
        ("/ca 1 /CA 0.5 /TK false", apart, vec![vec!["type"; 2]; 2]),
        ("/ca 0.5 /CA 0.5 /TK false", one, vec![]),
    ] {
        // The letter is about 17 points high in the file and about 16 in the font that stands in for the file's.
        // The strokes reach 1.5 points past it on each side, so they overlap at both steps with either font.
        for step in ["15", "18"] {
            let d = with_states(&format!("/G << {state} >>"), &content(step));
            assert_eq!(type_looks(&d), want, "{state}, {step} points apart");
            assert_eq!(knocked_out(&d), groups, "{state}, {step} points apart");
        }
    }
}

/// A stroke over nothing but a stroke in the knockout group of its text object replaces that one, in the group.
#[test]
fn a_stroke_over_a_stroke_of_a_knockout_group_goes_in_it() {
    for (x, want) in [(51.5, vec![3]), (90.0, vec![2, 1])] {
        let mut d = Document::new(300.0, 100.0);
        let mut lines = vec![
            typed_line(&mut d, "A", 20.0, red_fill(), 0.5),
            typed_line(&mut d, "B", 25.0, blue_stroke(), 0.25),
            typed_line(&mut d, "C", x, blue_stroke(), 0.25),
        ];
        lines.iter_mut().for_each(|(_, facts)| facts.knockout_object = Some(0));
        let nodes = rebuilt(&mut d, lines, |_| {});
        assert_eq!(nodes.iter().map(|n| n.children().map_or(1, Vec::len)).collect::<Vec<_>>(), want, "stroke at {x}");
    }
}

/// Type with a stroke of its own among the lines of a knockout group counts as what the group draws: a later
/// stroke of the text object that is over that type alone goes in the group too.
#[test]
fn a_stroke_over_type_with_an_object_stroke_in_a_knockout_group_goes_in_it() {
    // The type with the object's stroke goes from 40 to 95, past the other lines, which end at 56. Half the
    // width of that stroke goes past it. The stroke is see-through: such an object of the file is compared
    // only as the strokes are matched with the type below them.
    for (x, width, want) in [(80.0, 1.0, vec![4]), (120.0, 1.0, vec![3, 1]), (100.0, 20.0, vec![4]), (110.0, 20.0, vec![3, 1])] {
        let mut d = Document::new(300.0, 100.0);
        let mut lines = vec![
            typed_line(&mut d, "A", 20.0, red_fill(), 0.5),
            typed_line(&mut d, "BC", 40.0, red_fill(), 0.5),
            typed_line(&mut d, "D", 30.0, blue_stroke(), 0.25),
            typed_line(&mut d, "E", x, blue_stroke(), 0.25),
        ];
        lines.iter_mut().for_each(|(_, facts)| facts.knockout_object = Some(0));
        let stroke = StrokeLayer { opacity: 0.5, ..StrokeLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), width) };
        lines[1].0.appearance.items.push(AppearanceItem::Stroke(stroke));
        let nodes = rebuilt(&mut d, lines, |_| {});
        let sizes: Vec<usize> = nodes.iter().map(|n| n.children().map_or(1, Vec::len)).collect();
        assert_eq!(sizes, want, "stroke at {x}, over one {width} points wide");
    }
}

/// The strokes of characters reach as far as the type's matrix stretches them, also where it squeezes them as
/// much the other way.
#[test]
fn a_stroke_over_a_stretched_stroke_of_a_knockout_group_goes_in_it() {
    // The stroke of the B goes 4 points past its ink, which ends at 50, and that of the C 1 point.
    for (x, want) in [(53.0, vec![3]), (57.0, vec![2, 1])] {
        let mut d = Document::new(300.0, 100.0);
        let mut lines = vec![
            typed_line(&mut d, "A", 20.0, red_fill(), 0.5),
            typed_line(&mut d, "B", 25.0, blue_stroke(), 0.25),
            typed_line(&mut d, "C", x, blue_stroke(), 0.25),
        ];
        lines.iter_mut().for_each(|(_, facts)| facts.knockout_object = Some(0));
        let NodeKind::Text(stretched) = &mut lines[1].0.kind else { panic!("the B is type") };
        stretched.xf *= kurbo::Affine::scale_non_uniform(4.0, 0.25);
        // Its letter is small, so that only the stroke's reach past the ink is near the C.
        stretched.runs[0].style.size = 5.0;
        let nodes = rebuilt(&mut d, lines, |_| {});
        assert_eq!(nodes.iter().map(|n| n.children().map_or(1, Vec::len)).collect::<Vec<_>>(), want, "stroke at {x}");
    }
}

/// What the glyphs of a Type 3 font on a line draw may be anywhere, so see-through type of the text object
/// drawn after the line is in one knockout group with it. A line without paint draws nothing.
#[test]
fn type_after_a_line_with_type3_glyphs_is_in_a_knockout_group_with_it() {
    let unpainted = || CharStyle { fill: Paint::None, ..red_fill() };
    for (below, above, type3, want) in [
        (red_fill(), blue_stroke(), true, vec![2]),
        (red_fill(), red_fill(), true, vec![2]),
        (unpainted(), red_fill(), true, vec![1, 1]),
        (red_fill(), blue_stroke(), false, vec![1, 1]),
        (red_fill(), red_fill(), false, vec![1, 1]),
    ] {
        let mut d = Document::new(300.0, 100.0);
        let what = format!("{:?} under {:?}, Type 3: {type3}", below.fill, above.fill);
        let mut lines = vec![typed_line(&mut d, "A", 20.0, below, 0.5), typed_line(&mut d, "C", 120.0, above, 0.25)];
        lines.iter_mut().for_each(|(_, facts)| facts.knockout_object = Some(0));
        lines[0].1.has_type3 = type3;
        let nodes = rebuilt(&mut d, lines, |_| {});
        assert_eq!(nodes.iter().map(|n| n.children().map_or(1, Vec::len)).collect::<Vec<_>>(), want, "{what}");
    }
}

/// Two lines of 24 point type on baselines that go up at 45 degrees, `step` points apart, in one text object
/// with strokes 0.5 points wide. `later`: the lines are both filled before either is stroked.
fn diagonal_lines(state: &str, step: u32, later: bool) -> Document {
    let shows = |mode: u8| format!("{mode} Tr 0.7071 0.7071 -0.7071 0.7071 80 40 Tm (HHHH) Tj 0 -{step} Td (HHHH) Tj");
    let shows = if later { format!("{} {}", shows(0), shows(1)) } else { shows(2) };
    with_states(&format!("/G << {state} >>"), &format!("0.5 w /G gs BT /F1 24 Tf {shows} 0 Tr ET"))
}

/// Lines of diagonal type whose paint is apart are in no knockout group with each other, though the upright
/// boxes round them overlap: they join into one type object, as upright lines do.
#[test]
fn diagonal_lines_whose_paint_is_apart_join_in_one_type_object() {
    const HALF: f32 = 128.0 / 255.0;
    let text = "HHHH\nHHHH";
    for (state, want, groups) in [
        ("/ca 0.5 /CA 0.5", vec![one_opacity(text, HALF)], vec![]),
        ("/ca 0.5 /CA 0.5 /BM /Multiply", vec![one_opacity(text, HALF)], vec![]),
        ("/ca 1 /CA 0.5", fill_and_stroke(text, 1.0, HALF).to_vec(), vec![vec!["type"; 2]]),
    ] {
        for later in [false, true] {
            let d = diagonal_lines(state, 30, later);
            assert_eq!(type_looks(&d), want, "{state}, all filled first: {later}");
            assert_eq!(knocked_out(&d), groups, "{state}, all filled first: {later}");
        }
    }
}

/// Lines of diagonal type so close that their letters overlap are in one knockout group, as upright ones are.
#[test]
fn diagonal_lines_that_overlap_are_in_one_knockout_group() {
    const HALF: f32 = 128.0 / 255.0;
    let apart = fill_and_stroke("HHHH", 1.0, HALF);
    let one = vec![one_opacity("HHHH", HALF); 2];
    for (state, want) in
        [("/ca 0.5 /CA 0.5", one.clone()), ("/ca 0.5 /CA 0.5 /BM /Multiply", one), ("/ca 1 /CA 0.5", [apart.clone(), apart].concat())]
    {
        // The letters are about 17 points high.
        let d = diagonal_lines(state, 14, false);
        assert_eq!(type_looks(&d), want, "{state}");
        assert_eq!(knocked_out(&d), [vec!["type"; want.len()]], "{state}");
    }
}

/// Lines close together, each filled and stroked by an operator of one text object, draw as their glyphs'
/// outlines do.
#[test]
fn close_lines_filled_and_stroked_one_after_another_draw_as_on_outlines() {
    use vectorcraft_testkit::raster::{assert_similar, render_artboard};
    let content = "/G gs 1 0 0 rg 0 0 1 RG 4 w BT /F1 30 Tf 2 Tr 1 0 0 1 10 40 Tm (A) Tj 0 -18 Td (B) Tj 0 Tr ET";
    for (state, types) in [("/ca 1 /CA 0.5", 4), ("/ca 0.5 /CA 0.5", 2), ("/ca 0.5 /CA 1", 4)] {
        let bytes = crate::tests::reader_compat::text_pdf_with(state, content);
        let read = |text_as| import_with_report(&bytes, &ImportOptions { text_as, ..Default::default() }).unwrap().document;
        let (typed, outlined) = (read(TextAs::Text), read(TextAs::Outlines));
        assert_eq!((type_looks(&typed).len(), type_looks(&outlined).len()), (types, 0), "{state}");
        let (typed, outlined) = (render_artboard(&typed), render_artboard(&outlined));
        assert!(outlined.ink() > 100, "{state}: the type is drawn");
        assert_similar(&typed, &outlined, 4.0, 0.005);
    }
}

/// A see-through line close below another one of its text object replaces it where they overlap: the two are
/// in one knockout group, filled, stroked, or both under an opaque stroke, whose lines are split into the
/// type filled and the type stroked. Opaque lines and lines of a text object with text knockout off are in
/// no group, and filled lines apart from each other join.
#[test]
fn a_see_through_line_over_a_line_of_its_text_object_is_in_one_group_with_it() {
    const HALF: f32 = 128.0 / 255.0;
    let line = |opacity, paint| ("H".to_string(), opacity, paint, vec![]);
    let (filled, stroked) = ((true, false), (false, true));
    for (state, mode, step, want, groups) in [
        ("/ca 0.5 /CA 1", 2, 15, [fill_and_stroke("H", HALF, 1.0), fill_and_stroke("H", HALF, 1.0)].concat(), vec![vec!["type"; 4]]),
        ("/ca 0.5 /CA 1 /TK false", 2, 15, vec![own_paint("H", HALF, 1.0); 2], vec![]),
        ("/ca 0.5 /CA 1", 2, 30, vec![own_paint("H\nH", HALF, 1.0)], vec![]),
        ("/ca 0.5", 0, 15, vec![line(HALF, filled); 2], vec![vec!["type"; 2]]),
        ("/ca 0.5 /TK false", 0, 15, vec![line(HALF, filled); 2], vec![]),
        ("/CA 0.5", 1, 15, vec![line(HALF, stroked); 2], vec![vec!["type"; 2]]),
        ("/CA 1", 1, 15, vec![line(1.0, stroked); 2], vec![]),
    ] {
        // The letter is about 17 points high in the file and about 16 in the font that stands in for the file's.
        let content = format!("/G gs BT /F1 24 Tf {mode} Tr 1 0 0 1 20 150 Tm (H) Tj 0 -{step} Td (H) Tj 0 Tr ET");
        let d = with_states(&format!("/G << {state} >>"), &content);
        assert_eq!(type_looks(&d), want, "{state}, mode {mode}, {step} points apart");
        assert_eq!(knocked_out(&d), groups, "{state}, mode {mode}, {step} points apart");
    }
}

/// Only type of one text object is in a group: another text object, type clear of the rest, and type that
/// overprints, which would not reach the art below a group, stay out of it and end it.
#[test]
fn see_through_type_is_in_no_group_past_other_type() {
    let sizes = |x: f64, objects: [usize; 3], overprint: bool| {
        let mut d = Document::new(300.0, 100.0);
        let middle = CharStyle { overprint_fill: overprint, ..red_fill() };
        let mut lines = vec![
            typed_line(&mut d, "A", 20.0, red_fill(), 0.5),
            typed_line(&mut d, "B", 200.0, middle, 1.0),
            typed_line(&mut d, "C", x, CharStyle { size: 30.0, ..red_fill() }, 0.5),
        ];
        lines.iter_mut().zip(objects).for_each(|((_, facts), object)| facts.knockout_object = Some(object));
        rebuilt(&mut d, lines, |_| {}).iter().map(|n| n.children().map_or(1, Vec::len)).collect::<Vec<_>>()
    };
    assert_eq!(sizes(30.0, [0; 3], false), [3], "over the first one");
    assert_eq!(sizes(100.0, [0; 3], false), [1, 1, 1], "clear of both");
    assert_eq!(sizes(30.0, [0, 1, 0], false), [1, 1, 1], "past another text object");
    assert_eq!(sizes(30.0, [0; 3], true), [1, 1, 1], "past type that overprints");
}

/// See-through lines of a text object draw as opaque ones in a group at that opacity do: each replaces what
/// is below it.
#[test]
fn overlapping_see_through_type_of_a_text_object_draws_as_one_element() {
    use vectorcraft_testkit::raster::{assert_similar, render_artboard};
    let mut d = Document::new(120.0, 100.0);
    let green = CharStyle { fill: Paint::solid(Color::rgb(0.0, 1.0, 0.0)), ..Default::default() };
    let mut typed = |opacity| {
        let mut lines = vec![typed_line(&mut d, "H", 20.0, red_fill(), opacity), typed_line(&mut d, "H", 30.0, green.clone(), opacity)];
        lines.iter_mut().for_each(|(_, facts)| facts.knockout_object = Some(0));
        rebuilt(&mut d, lines, |_| {})
    };
    let (knocked_out, opaque) = (typed(0.5), typed(1.0));
    assert_eq!((knocked_out.len(), opaque.len()), (1, 2));
    let faded = Node { opacity: 0.5, ..Node::group(d.alloc_id(), opaque) };
    let drawn = |n: Node| {
        let mut d = d.clone();
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n).unwrap();
        render_artboard(&d)
    };
    let (group, want) = (drawn((*knocked_out[0]).clone()), drawn(faded));
    assert!(want.ink() > 100, "the type is drawn");
    assert_similar(&group, &want, 4.0, 0.0);
}

/// Type without a fill or a stroke (text rendering mode 3) shows nothing below it and nothing shows through to
/// it, so it makes no group. Between lines of a group it goes in that with them.
#[test]
fn type_without_paint_makes_no_knockout_group() {
    let bare = || CharStyle { fill: Paint::None, ..Default::default() };
    let sizes = |lines: &[(f64, CharStyle, f32)]| {
        let mut d = Document::new(300.0, 100.0);
        let of_object = |(x, style, opacity): &(f64, CharStyle, f32)| {
            let (n, facts) = typed_line(&mut d, "H", *x, style.clone(), *opacity);
            (n, crate::import_text::LineFacts { knockout_object: Some(0), ..facts })
        };
        let lines = lines.iter().map(of_object).collect();
        rebuilt(&mut d, lines, |_| {}).iter().map(|n| n.children().map_or(1, Vec::len)).collect::<Vec<_>>()
    };
    assert_eq!(sizes(&[(20.0, red_fill(), 1.0), (30.0, bare(), 0.5)]), [1, 1], "over a filled line");
    assert_eq!(sizes(&[(20.0, bare(), 1.0), (30.0, red_fill(), 0.5)]), [1, 1], "below a filled line");
    assert_eq!(sizes(&[(20.0, red_fill(), 1.0), (30.0, red_fill(), 0.5)]), [2], "filled lines");
    assert_eq!(sizes(&[(20.0, red_fill(), 1.0), (25.0, bare(), 0.5), (30.0, red_fill(), 0.5)]), [3], "between filled lines");
}

/// Two lines of a text object that paint over each other are in one knockout group also after a line of another
/// text object that the first of them follows as in a paragraph. Lines that paint apart join as before.
#[test]
fn a_line_of_another_text_object_leaves_the_knockout_group_of_the_lines_after_it() {
    let sizes = |placed: &[(usize, f64, f64)]| {
        let mut d = Document::new(300.0, 200.0);
        let mut lines = vec![];
        for &(object, x, down) in placed {
            let (mut n, facts) = typed_line(&mut d, "H", x, red_fill(), 0.5);
            if let NodeKind::Text(t) = &mut n.kind {
                t.xf = kurbo::Affine::translate((0.0, down)) * t.xf;
            }
            let ink = facts.ink.iter().map(|ink| *ink + kurbo::Vec2::new(0.0, down)).collect();
            lines.push((n, crate::import_text::LineFacts { ink, knockout_object: Some(object), ..facts }));
        }
        rebuilt(&mut d, lines, |_| {}).iter().map(|n| n.children().map_or(1, Vec::len)).collect::<Vec<_>>()
    };
    let after_another = |x: f64| sizes(&[(0, 20.0, 0.0), (1, 20.0, 48.0), (1, x, 48.0)]);
    assert_eq!(after_another(30.0), [1, 2], "the last two overlap");
    assert_eq!(after_another(80.0), [1, 1], "the last is apart, and the first two are one object");
    // The lines of the other object may be between lines of this one.
    let around_another = |x: f64| sizes(&[(1, 20.0, 0.0), (0, 20.0, 48.0), (1, 20.0, 96.0), (1, x, 96.0)]);
    assert_eq!(around_another(30.0), [1, 2], "the first two are one object, and the last two overlap");
    assert_eq!(around_another(80.0), [1, 1], "the last is apart, and the first three are one object");
}

/// Replacement text (`ActualText`) that is wider than the glyph the file draws for it counts with the ink it is
/// laid out with: type of its text object over that alone is in one knockout group with it.
#[test]
fn type_over_wide_replacement_text_alone_is_in_a_knockout_group_with_it() {
    let font = b"<< /Type /Font /Subtype /TrueType /BaseFont /SourceSans3-Regular /Encoding /WinAnsiEncoding /FirstChar 65 /LastChar 66 /Widths [544 588] >>";
    for (first, want) in [("/Span << /ActualText (W) >> BDC (A) Tj EMC", vec![vec!["type"; 2]]), ("(A) Tj", vec![])] {
        // The ink of the A ends before that of the B starts, on a line whose letters reach into the first one.
        // The W is wider than both the A and the gap.
        let content = format!("/G gs 1 0 0 rg /F 30 Tf {first} 19 -16 Td (B) Tj");
        let d = import(&super::actual_text::custom_pdf(&content, font, "/ExtGState << /G << /ca 0.5 >> >>", &[])).unwrap();
        assert_eq!(knocked_out(&d), want, "{first}: {:?}", type_looks(&d));
    }
}

/// A line that only a mitered corner of a stroke of its text object reaches is in one group with it, whether
/// the line is see-through and drawn after the stroke, or the stroke is see-through and drawn after the line.
/// A line past the corner is not.
#[test]
fn a_line_that_a_mitered_corner_reaches_is_in_the_group_of_the_stroke() {
    use kurbo::Shape;
    let mut d = Document::new(300.0, 100.0);
    let wide = CharStyle { stroke_width: 8.0, ..blue_stroke() };
    let (stroked, facts) = typed_line(&mut d, "A", 60.0, wide, 1.0);
    // The boxes round the outline of the letter of a line, and round that with its stroke.
    let boxes = |n: &Node| {
        let NodeKind::Text(t) = &n.kind else { panic!("a line of type") };
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let outline = t.xf * laid.glyphs[0].outline.clone();
        let pen = kurbo::Stroke::new(8.0).with_join(kurbo::Join::Miter).with_miter_limit(10.0);
        let stroked = kurbo::stroke(outline.iter(), &pen, &kurbo::StrokeOpts::default(), 0.05);
        (outline.bounding_box(), stroked.bounding_box())
    };
    let (ink, painted) = boxes(&stroked);
    // The feet of the letter are cut at a slant, so their corners go further to the side than half the stroke.
    let (side, tip) = (ink.x1 + 4.0, painted.x1);
    assert!(tip - side > 0.5, "the corner goes past the side of the stroke: {side}, {tip}");
    for (left, want) in [((side + tip) / 2.0, vec![2]), (tip + 0.5, vec![1, 1])] {
        let (filled, _) = typed_line(&mut d, "H", 0.0, red_fill(), 0.5);
        let shift = left - boxes(&filled).0.x0;
        let (filled, _) = typed_line(&mut d, "H", shift, red_fill(), 0.5);
        let ink_filled = boxes(&filled).0;
        let of = |ink| crate::import_text::LineFacts { ink: vec![ink], knockout_object: Some(0), ..facts.clone() };
        let stroke_first = vec![(stroked.clone(), of(ink)), (filled.clone(), of(ink_filled))];
        let fill_first = vec![(Node { opacity: 1.0, ..filled }, of(ink_filled)), (Node { opacity: 0.5, ..stroked.clone() }, of(ink))];
        for lines in [stroke_first, fill_first] {
            let opacities = [lines[0].0.opacity, lines[1].0.opacity];
            let nodes = rebuilt(&mut d, lines, |_| {});
            let sizes: Vec<_> = nodes.iter().map(|n| n.children().map_or(1, Vec::len)).collect();
            assert_eq!(sizes, want, "from {left}, the corner ends at {tip}, opacities {opacities:?}");
        }
    }
}

/// Without room for the knockout group of two lines of a text object, each line and its stroke are still the
/// one object that draws both, and a warning tells that a fill shows through.
#[test]
fn a_line_keeps_its_own_stroke_without_room_for_the_group_of_its_text_object() {
    let content = "/G gs 1 0 0 rg 0 0 1 RG 4 w BT /F1 30 Tf 2 Tr 1 0 0 1 10 40 Tm (A) Tj 0 -18 Td (B) Tj 0 Tr ET";
    let bytes = crate::tests::reader_compat::text_pdf_with("/ca 0.5 /CA 0.5", content);
    for (objects, groups) in [(4, vec![]), (5, vec![vec!["type"; 2]])] {
        // The limit is this thread's, and `import_with_report` may read the file on another.
        let old = crate::import::TEST_MAX_OBJECTS.replace(objects);
        let r = crate::import::read(&bytes, &ImportOptions::default());
        crate::import::TEST_MAX_OBJECTS.set(old);
        let r = r.unwrap();
        assert_eq!(type_looks(&r.document), ["A", "B"].map(|text| one_opacity(text, 128.0 / 255.0)), "{objects} objects");
        assert_eq!(knocked_out(&r.document), groups, "{objects} objects");
        let told = r.warnings.iter().any(|w| w == crate::import::TYPE_STROKES_SHOW_FILLS);
        assert_eq!(told, groups.is_empty(), "{objects} objects: {:?}", r.warnings);
    }
}

/// The group of see-through lines of a text object, and the type stroked that a line in it is split into, are
/// objects of the import. Without room for the group the lines stay apart. Without room for the stroked type
/// the line stays one object in the group. A warning tells of both.
#[test]
fn see_through_lines_without_room_for_their_group_or_their_strokes_are_told_with_a_warning() {
    const HALF: f32 = 128.0 / 255.0;
    let filled = |text| fill_and_stroke(text, HALF, 1.0)[0].clone();
    let one = |text| vec![own_paint(text, HALF, 1.0)];
    let split = |text| fill_and_stroke(text, HALF, 1.0).to_vec();
    for (mode, objects, want, groups, warns) in [
        (0, 2, vec![filled("A"), filled("B")], vec![], true),
        (0, 3, vec![filled("A"), filled("B")], vec![vec!["type"; 2]], false),
        (2, 4, [one("A"), one("B")].concat(), vec![], true),
        (2, 5, [one("A"), one("B")].concat(), vec![vec!["type"; 2]], true),
        (2, 6, [split("A"), one("B")].concat(), vec![vec!["type"; 3]], true),
        (2, 7, [split("A"), split("B")].concat(), vec![vec!["type"; 4]], false),
    ] {
        let content = format!("/G gs 1 0 0 rg 0 0 1 RG 4 w BT /F1 30 Tf {mode} Tr 1 0 0 1 10 40 Tm (A) Tj 0 -18 Td (B) Tj 0 Tr ET");
        let bytes = crate::tests::reader_compat::text_pdf_with("/ca 0.5 /CA 1", &content);
        // The limit is this thread's, and `import_with_report` may read the file on another.
        let old = crate::import::TEST_MAX_OBJECTS.replace(objects);
        let r = crate::import::read(&bytes, &ImportOptions::default());
        crate::import::TEST_MAX_OBJECTS.set(old);
        let r = r.unwrap();
        assert_eq!(type_looks(&r.document), want, "mode {mode}, {objects} objects");
        assert_eq!(knocked_out(&r.document), groups, "mode {mode}, {objects} objects");
        let told = r.warnings.iter().any(|w| w == crate::import::TYPE_STROKES_SHOW_FILLS);
        assert_eq!(told, warns, "mode {mode}, {objects} objects: {:?}", r.warnings);
    }
}

/// A stroke replaces both overlapping fills of its text object: at the opacity of its own line's fill it is
/// one object with that line in the group. A fill of another text object stays below the line that takes the
/// stroke as its own.
#[test]
fn a_stroke_over_its_own_fill_also_replaces_an_earlier_fill_of_its_text_object() {
    for (first_object, opacity) in [(0, 0.5), (0, 0.25), (1, 0.5)] {
        let mut d = Document::new(300.0, 100.0);
        let mut lines = [
            typed_line(&mut d, "AC", 20.0, red_fill(), 0.5),
            typed_line(&mut d, "AB", 20.0, red_fill(), 0.5),
            typed_line(&mut d, "AB", 20.0, blue_stroke(), opacity),
        ];
        lines[0].1.knockout_object = Some(first_object);
        lines[1].1.knockout_object = Some(0);
        lines[2].1.knockout_object = Some(0);
        let ids = lines.each_ref().map(|(n, _)| n.id);
        let nodes = rebuilt(&mut d, Vec::from(lines), |_| {});
        if first_object == 0 {
            let [group] = nodes.as_slice() else { panic!("stroke opacity {opacity}: {nodes:?}") };
            assert_eq!(group.knockout, vectorcraft_doc::Knockout::On);
            let grouped = if opacity == 0.5 { &ids[..2] } else { &ids[..] };
            assert_eq!(group.children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>(), grouped, "stroke opacity {opacity}");
        } else {
            let [first, both] = nodes.as_slice() else { panic!("{nodes:?}") };
            assert_eq!([first.id, both.id], [ids[0], ids[1]]);
            let NodeKind::Text(t) = &both.kind else { panic!("{both:?}") };
            assert!(!t.first_style().fill.is_none());
            assert!(matches!(both.appearance.items.as_slice(), [AppearanceItem::Stroke(_)]));
        }
    }
}

/// The strokes of a text object with text knockout on that touch each other go in the knockout group of the
/// line below them in their order, past type clear of them. Type of another text object that they touch
/// keeps its place between the line and them.
#[test]
fn strokes_that_touch_go_in_one_knockout_group_past_type_clear_of_them_only() {
    let text = |n: &Node| if let NodeKind::Text(t) = &n.kind { t.plain_text() } else { String::new() };
    for (x, want) in [(200.0, vec![vec!["AB", "A", "B"], vec!["CD"]]), (40.0, vec![vec!["AB"], vec!["CD"], vec!["A"], vec!["B"]])] {
        let mut d = Document::new(300.0, 100.0);
        let mut lines = vec![
            typed_line(&mut d, "AB", 20.0, red_fill(), 0.5),
            typed_line(&mut d, "CD", x, red_fill(), 0.5),
            typed_line(&mut d, "A", 20.0, blue_stroke(), 1.0),
            typed_line(&mut d, "B", 50.0, blue_stroke(), 0.25),
        ];
        for (at, (_, facts)) in lines.iter_mut().enumerate() {
            facts.knockout_object = Some(usize::from(at == 1));
        }
        let nodes = rebuilt(&mut d, lines, |_| {});
        let texts: Vec<Vec<String>> =
            nodes.iter().map(|n| n.children().map_or_else(|| vec![text(n)], |of| of.iter().map(|n| text(n)).collect())).collect();
        assert_eq!(texts, want, "CD at {x}");
    }
}

/// A see-through stroke replaces a gradient fill, and a fill in two colors, in a knockout group.
#[test]
fn a_see_through_stroke_replaces_a_fill_of_more_than_one_color() {
    let gradient = "/P0 << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Extend [true true] \
                    /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >>";
    // The resources go on with the patterns after the graphics state.
    let resources = format!("/G << /ca 1 /CA 0.5 >> >> /Pattern << {gradient}");
    let colors = in_span("AB", "/G gs 1 0 0 rg 2 Tr (A) Tj 0 0 1 rg (B) Tj");
    let shaded = "/G gs /Pattern cs /P0 scn BT /F1 48 Tf 20 80 Td 2 Tr (AB) Tj 0 Tr ET".to_string();
    for (content, gradients, fills) in [(shaded, true, 1), (colors, false, 2)] {
        let d = with_states(&resources, &content);
        assert_eq!(knocked_out(&d), [["type", "type"]], "{content}");
        let mut runs = vec![];
        d.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                runs.push(t.runs.iter().map(|r| r.style.fill.clone()).collect::<Vec<_>>());
            }
        });
        let [filled, stroked] = runs.as_slice() else { panic!("{content}: {runs:?}") };
        assert_eq!(filled.len(), fills, "{content}: {filled:?}");
        assert_eq!(filled.iter().filter(|p| matches!(p, Paint::Gradient(_))).count(), usize::from(gradients), "{content}: {filled:?}");
        assert_eq!(stroked.iter().filter(|p| !p.is_none()).count(), 0, "{content}: {stroked:?}");
    }
}

/// A knockout group of type that reaches past the page's edge is in one clip to the page. Without room for
/// the group the filled type and the stroked type are in one clip, and a warning tells that the fill shows.
#[test]
fn a_knockout_group_past_the_pages_edge_is_clipped_to_the_page() {
    // Strokes over a whole line, over its last glyph, and over a line above that lies within the page.
    let whole = "2 Tr (AB) Tj";
    let part = "0 Tr (A) Tj 2 Tr (B) Tj";
    let lines = "2 Tr (A) Tj 0 12 Td (B) Tj";
    for (show, objects, grouped, count) in [(whole, 3, true, 2), (whole, 2, false, 2), (part, 3, true, 2), (lines, 5, true, 4)] {
        let content = format!("/G gs 1 0 0 rg 0 0 1 RG 2 w BT /F1 20 Tf 1 0 0 1 10 0.5 Tm {show} 0 Tr ET");
        let bytes = crate::tests::reader_compat::text_pdf_with("/ca 1 /CA 0.5", &content);
        let old = crate::import::TEST_MAX_OBJECTS.replace(objects);
        let r = crate::import::read(&bytes, &ImportOptions::default());
        crate::import::TEST_MAX_OBJECTS.set(old);
        let r = r.unwrap();
        let d = &r.document;
        let case = format!("{objects} objects: {content}");
        assert_eq!(r.warnings.iter().any(|w| w == crate::import::TYPE_STROKES_SHOW_FILLS), !grouped, "{case}: {:?}", r.warnings);
        let [clip] = &d.layers[0].children().unwrap()[..] else { panic!("{case}: {:?}", d.layers[0].children()) };
        let NodeKind::Group { children, clip: true } = &clip.kind else { panic!("{case}: {clip:?}") };
        assert!(matches!(children[0].kind, NodeKind::Path { clipping: true, .. }), "{case}: {children:?}");
        let types = |nodes: &[std::sync::Arc<Node>]| nodes.iter().filter(|n| matches!(n.kind, NodeKind::Text(_))).count();
        let (beside, inside) = (types(children), children[1].children().map_or(0, |of| types(of)));
        assert_eq!((children.len(), beside, inside), if grouped { (2, 0, count) } else { (3, count, 0) }, "{case}: {children:?}");
        assert_eq!(knocked_out(d).len(), usize::from(grouped), "{case}");
    }
}

/// Type filled and stroked at less than full opacity is in the file's colors and stroke width. The
/// fill and stroke of one operator are a knockout group, so that the fill doesn't show through a
/// stroke that isn't opaque (PDF Reference 1.7, section 7.6.3, "Special Path-Painting
/// Considerations"): at one opacity for both, it is one type object with that opacity. An opaque stroke
/// over a translucent fill is one object with a fill of its own. A see-through stroke at another opacity
/// than its fill is an object over the filled one in a knockout group. Opaque, the characters are filled
/// and stroked (#8015).
#[test]
fn translucent_fill_and_stroke_text_is_one_object_with_an_opacity_for_each() {
    const HALF: f32 = 128.0 / 255.0;
    for text in ["A", "AB"] {
        let content = format!("/G gs 1 0 0 rg 0 0 1 RG 2 w BT /F1 20 Tf 2 Tr 1 0 0 1 10 20 Tm ({text}) Tj 0 Tr ET");
        let look = |characters, own| vec![(text.to_string(), 1.0, characters, own)];
        for (state, want) in [
            ("/ca 0.5 /CA 0.5", vec![one_opacity(text, HALF)]),
            ("/ca 0.5 /CA 1", vec![own_paint(text, HALF, 1.0)]),
            ("/ca 1 /CA 0.5", fill_and_stroke(text, 1.0, HALF).to_vec()),
            ("/ca 1 /CA 1", look((true, true), vec![])),
        ] {
            let d = import(&crate::tests::reader_compat::text_pdf_with(state, &content)).unwrap();
            assert_eq!(type_looks(&d), want, "{state}: {content}");
            let art = d.layers[0].children().unwrap();
            assert_eq!(art.len(), 1, "{state}: {art:?}");
            let art = if want.len() == 2 { art[0].children().unwrap() } else { art };
            assert_eq!(art.len(), want.len(), "{state}: {art:?}");
            if let [_, over] = &art[..] {
                let NodeKind::Text(t) = &over.kind else { panic!("{state}: {art:?}") };
                let stroke = t.first_style().stroke_layer();
                assert_eq!(stroke.paint.color(), Some(Color::rgb(0.0, 0.0, 1.0)), "{state}");
                assert!((stroke.width - 2.0).abs() < 1e-6, "{state}: {}", stroke.width);
            }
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
    let (over_half, over_quarter) = (own_paint("A", HALF, HALF), own_paint("A", 64.0 / 255.0, HALF));
    let quarter = fill_and_stroke("A", 64.0 / 255.0, HALF).to_vec();
    for (show, knockout, half, quarter) in [
        (&one, "", one_opacity("A", HALF), quarter.clone()),
        (&one, "/TK false", one_opacity("A", HALF), quarter.clone()),
        (&two, "", one_opacity("A", HALF), quarter),
        (&two, "/TK false", over_half.clone(), vec![over_quarter.clone()]),
        (&apart, "", over_half, vec![over_quarter]),
    ] {
        let content = format!("/G gs 1 0 0 rg 0 0 1 RG 2 w {show}");
        for (fill, want) in [("0.5", vec![half]), ("0.25", quarter)] {
            let state = format!("/ca {fill} /CA 0.5 {knockout}");
            let d = import(&crate::tests::reader_compat::text_pdf_with(&state, &content)).unwrap();
            assert_eq!(type_looks(&d), want, "{state}: {content}");
            assert_eq!(knocked_out(&d).len(), want.len() - 1, "{state}: {content}");
        }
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
/// type is one object with an opacity for each where the stroke is opaque, whether one operator or two
/// draw them, and at one opacity for both it is one object at that opacity. A see-through stroke at
/// another opacity replaces the fill in a knockout group.
#[test]
fn the_stroke_of_an_actual_text_span_keeps_its_own_opacity() {
    const HALF: f32 = 128.0 / 255.0;
    let again = "0 Tr (AB) Tj 1 Tr 1 0 0 1 20 80 Tm (AB) Tj";
    for (text, show) in [("AB", "2 Tr (AB) Tj"), ("one", "2 Tr (AB) Tj"), ("AB", "2 Tr (A) Tj (B) Tj"), ("AB", again)] {
        let look = |opacity, characters, own| (text.to_string(), opacity, characters, own);
        for (state, want) in [
            ("/ca 0.5 /CA 1", vec![own_paint(text, HALF, 1.0)]),
            ("/ca 0.5 /CA 0.25", fill_and_stroke(text, HALF, 64.0 / 255.0).to_vec()),
            ("/ca 1 /CA 0.5", fill_and_stroke(text, 1.0, HALF).to_vec()),
            ("/ca 0.5 /CA 0.5", vec![look(HALF, (true, true), vec![])]),
            ("/ca 1 /CA 1", vec![look(1.0, (true, true), vec![])]),
        ] {
            let content = format!("/G gs BT /F1 48 Tf 1 0 0 1 20 80 Tm /Span << /ActualText ({text}) >> BDC {show} EMC 0 Tr ET");
            let d = with_states(&format!("/G << {state} >>"), &content);
            assert_eq!(type_looks(&d), want, "{state}: {content}");
            assert_eq!(knocked_out(&d).len(), want.len() - 1, "{state}: {content}");
            assert_eq!(d.layers[0].children().unwrap().len(), 1, "{state}: {content}");
        }
    }
    // Each line that the kerning of the operator starts is an object with both.
    let content = "/G gs BT 2 Tr /F1 48 Tf 20 80 Td /Span << /ActualText (ABCD) >> BDC [(AB) -3500 (CD)] TJ EMC 0 Tr ET";
    let want = [own_paint("AB", HALF, 1.0), own_paint("CD", HALF, 1.0)];
    assert_eq!(type_looks(&with_states("/G << /ca 0.5 /CA 1 >>", content)), want, "{content}");
}

/// Characters of a type object that are drawn alike: their text, whether they are filled, and the
/// color and width of their stroke.
type Drawn = (String, bool, Option<(Color, f64)>);

/// Characters `text`, filled or not, and stroked `width` points wide in black, or in blue.
fn drawn(text: &str, filled: bool, stroke: Option<(bool, f64)>) -> Drawn {
    (text.to_string(), filled, stroke.map(|(blue, width)| (Color::rgb(0.0, 0.0, if blue { 1.0 } else { 0.0 }), width)))
}

/// The type objects of `d`, bottom first: the opacity of each and its characters.
fn drawn_types(d: &Document) -> Vec<(f32, Vec<Drawn>)> {
    let mut types = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let mut runs: Vec<Drawn> = vec![];
            for r in &t.runs {
                let stroke = r.style.stroke.color().map(|color| (color, (r.style.stroke_width * 1000.0).round() / 1000.0));
                let filled = !r.style.fill.is_none();
                match runs.last_mut() {
                    Some(last) if last.1 == filled && last.2 == stroke => last.0.push_str(&r.text),
                    _ => runs.push((r.text.clone(), filled, stroke)),
                }
            }
            types.push((n.opacity, runs));
        }
    });
    types
}

/// `show` drawn in a span with replacement text `text`, in Helvetica at 48 points from (20, 80).
fn in_span(text: &str, show: &str) -> String {
    format!("BT /F1 48 Tf 1 0 0 1 20 80 Tm /Span << /ActualText ({text}) >> BDC {show} EMC 0 Tr ET")
}

/// A see-through stroke over one of two spans on a line stays an object of its own over the filled
/// line, with the text of the glyphs it goes over alone.
#[test]
fn a_see_through_stroke_over_part_of_a_line_of_spans_is_an_object_of_its_own() {
    let span = |c: &str| format!("/Span << /ActualText ({c}) >> BDC ({c}) Tj EMC");
    let content = format!("/G gs BT /F1 48 Tf 20 80 Td 0 Tr {} 2 Tr {} 0 Tr ET", span("A"), span("B"));
    let d = with_states("/G << /ca 1 /CA 0.5 >>", &content);
    let want = [(1.0, vec![drawn("AB", true, None)]), (128.0 / 255.0, vec![drawn("B", false, Some((false, 3.0)))])];
    assert_eq!(drawn_types(&d), want, "{content}");
}

/// The glyphs of a span under strokes of another color or width, or of which only some are stroked,
/// are in styles of their own: each takes its part of the replacement text, and its stroke goes over
/// that part alone. A text that can't be divided stays whole, in the look of the glyph it goes to.
#[test]
fn a_stroke_in_an_actual_text_span_goes_over_its_own_glyphs_alone() {
    let black = Some((false, 3.0));
    let b_apart = "1 0 0 1 60 80 Tm (B) Tj";
    for (text, show, want) in [
        ("AB", "2 Tr (A) Tj 0 0 1 RG (B) Tj".to_string(), vec![drawn("A", true, black), drawn("B", true, Some((true, 3.0)))]),
        ("AB", "2 Tr (A) Tj 1 w (B) Tj".to_string(), vec![drawn("A", true, black), drawn("B", true, Some((false, 1.0)))]),
        ("AB", "2 Tr (A) Tj 0 Tr (B) Tj".to_string(), vec![drawn("A", true, black), drawn("B", true, None)]),
        // One operator fills both glyphs, and another strokes one of them.
        ("AB", "0 Tr (AB) Tj 1 Tr 1 0 0 1 20 80 Tm (A) Tj".to_string(), vec![drawn("A", true, black), drawn("B", true, None)]),
        ("AB", format!("0 Tr (A) Tj {b_apart} 1 Tr {b_apart}"), vec![drawn("A", true, None), drawn("B", true, black)]),
        ("one two", "2 Tr (A) Tj 0 0 1 RG (B) Tj".to_string(), vec![drawn("one ", true, black), drawn("two", true, Some((true, 3.0)))]),
        ("one", "2 Tr (A) Tj 0 0 1 RG (B) Tj".to_string(), vec![drawn("one", true, black)]),
        // A space shows no stroke: before the text it keeps its own style, within it it is in that
        // of the glyphs before it.
        (" A", "0 Tr ( ) Tj 2 Tr (A) Tj".to_string(), vec![drawn(" ", true, None), drawn("A", true, black)]),
        ("A B", "2 Tr (A) Tj 0 Tr ( ) Tj 2 Tr (B) Tj".to_string(), vec![drawn("A B", true, black)]),
    ] {
        let content = in_span(text, &show);
        assert_eq!(drawn_types(&with_states("", &content)), [(1.0, want)], "{content}");
    }
}

/// The see-through strokes over some glyphs of a span are objects over the filled type, in the order
/// of the glyphs: one for each stretch of glyphs next to each other at one opacity, with their part
/// of the replacement text alone. One opacity over all of the text is one object.
#[test]
fn a_see_through_stroke_over_part_of_an_actual_text_span_repeats_no_other_text() {
    const HALF: f32 = 128.0 / 255.0;
    const QUARTER: f32 = 64.0 / 255.0;
    let (fill, stroke) = (|text: &str| drawn(text, true, None), |text: &str| drawn(text, false, Some((false, 3.0))));
    let b_apart = "1 0 0 1 60 80 Tm (B) Tj";
    for (text, show, want) in [
        ("AB", "/G gs 0 Tr (AB) Tj 1 Tr 1 0 0 1 20 80 Tm (A) Tj".to_string(), vec![(1.0, vec![fill("AB")]), (HALF, vec![stroke("A")])]),
        ("AB", format!("/G gs 0 Tr (A) Tj {b_apart} 1 Tr {b_apart}"), vec![(1.0, vec![fill("AB")]), (HALF, vec![stroke("B")])]),
        ("AB", "/G gs 2 Tr (A) Tj /H gs (B) Tj".to_string(), vec![(1.0, vec![fill("AB")]), (HALF, vec![stroke("A")]), (QUARTER, vec![stroke("B")])]),
        // The opaque stroke goes over the see-through one it touches. Clear of it, it stays on the
        // filled characters.
        ("AB", "/G gs 2 Tr (A) Tj /O gs (B) Tj".to_string(), vec![(1.0, vec![fill("AB")]), (HALF, vec![stroke("A")]), (1.0, vec![stroke("B")])]),
        (
            "ABBC",
            "/G gs 2 Tr (A) Tj 0 Tr (BB) Tj /O gs 2 Tr (C) Tj".to_string(),
            vec![(1.0, vec![fill("ABB"), drawn("C", true, Some((false, 3.0)))]), (HALF, vec![stroke("A")])],
        ),
        (
            "ABC",
            "/G gs 2 Tr (A) Tj 0 Tr (B) Tj 2 Tr (C) Tj".to_string(),
            vec![(1.0, vec![fill("ABC")]), (HALF, vec![stroke("A")]), (HALF, vec![stroke("C")])],
        ),
        ("one two", "/G gs 2 Tr (A) Tj 0 Tr (B) Tj".to_string(), vec![(1.0, vec![fill("one two")]), (HALF, vec![stroke("one ")])]),
        (
            "AB",
            "/G gs 2 Tr (A) Tj 1 w (B) Tj".to_string(),
            vec![(1.0, vec![fill("AB")]), (HALF, vec![stroke("A"), drawn("B", false, Some((false, 1.0)))])],
        ),
        // An opaque stroke over a see-through fill.
        ("AB", "/F gs 2 Tr (A) Tj 0 Tr (B) Tj".to_string(), vec![(HALF, vec![fill("AB")]), (1.0, vec![stroke("A")])]),
    ] {
        let content = in_span(text, &show);
        let states = "/G << /ca 1 /CA 0.5 >> /H << /CA 0.25 >> /O << /CA 1 >> /F << /ca 0.5 /CA 1 >>";
        assert_eq!(drawn_types(&with_states(states, &content)), want, "{content}");
    }
}

/// An opaque stroke over type drawn after a span, whose corners may reach the see-through stroke of
/// the span, is over that one, with the text it goes over: that type alone, or with another span
/// before or after it.
#[test]
fn an_opaque_stroke_over_type_after_a_see_through_stroke_of_a_span_is_kept() {
    let span = |c: &str| format!("/Span << /ActualText ({c}) >> BDC ({c}) Tj EMC");
    for (show, over) in [
        ("(B) Tj".to_string(), "B"),
        ("(BC D) Tj".to_string(), "BC D"),
        // Spaced so that the corners of the first stroke reach the second one, not the fill below it.
        (format!("3 Tc {} (C) Tj", span("B")), "BC"),
        (format!("3 Tc (B) Tj {}", span("C")), "BC"),
    ] {
        let content = format!("/G gs 1 w BT /F1 48 Tf 20 80 Td 2 Tr {} /O gs {show} 0 Tr ET", span("A"));
        let types = drawn_types(&with_states("/G << /ca 1 /CA 0.5 >> /O << /CA 1 >>", &content));
        let stroke = |text: &str| vec![drawn(text, false, Some((false, 1.0)))];
        let want = [(1.0, vec![drawn(&format!("A{over}"), true, None)]), (128.0 / 255.0, stroke("A")), (1.0, stroke(over))];
        assert_eq!(types, want, "{content}");
    }
}

/// An opaque stroke that meets the see-through stroke of a span before it is over that one, also where the
/// type drawn after it is near. That type starts another line where the opaque stroke would cover it.
#[test]
fn an_opaque_stroke_over_a_see_through_one_is_kept_with_type_right_after_it() {
    const HALF: f32 = 128.0 / 255.0;
    let fill = |text: &str| (1.0, vec![drawn(text, true, None)]);
    let strokes = [(HALF, vec![drawn("A", false, Some((false, 1.0)))]), (1.0, vec![drawn("B", false, Some((false, 13.0)))])];
    let [see_through, opaque] = strokes;
    for (spacing, want) in [
        // The C is clear of the stroke of the B, whose corners could reach it.
        (4, vec![fill("ABC"), see_through.clone(), opaque.clone()]),
        // The stroke of the B paints where the C does.
        (0, vec![fill("AB"), see_through, opaque, fill("C")]),
    ] {
        let span = "/Span << /ActualText (A) >> BDC (A) Tj EMC";
        let content = format!("/G gs 1 w BT /F1 48 Tf 20 80 Td 2 Tr 2 Tc {span} {spacing} Tc 13 w /O gs (B) Tj 0 Tr (C) Tj ET");
        let types = drawn_types(&with_states("/G << /ca 1 /CA 0.5 >> /O << /CA 1 >>", &content));
        assert_eq!(types, want, "{content}");
    }
}

/// Spaces stroked next to the glyph of such an opaque stroke, with the same stroke, don't keep it below the
/// see-through one, and neither does a glyph that stands for two characters.
#[test]
fn an_opaque_stroke_over_a_see_through_one_is_kept_with_blanks_and_several_characters() {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    const HALF: f32 = 128.0 / 255.0;
    let map = first_extra(1);
    let to_unicode = to_unicode_map(&[(b' ', " "), (b'A', "A"), (b'B', "B"), (b'C', "C"), (b'D', "BD")]);
    let helvetica = "/Type /Font /Subtype /Type1 /BaseFont /Helvetica";
    let resources = format!("/Font << /F1 << {helvetica} /ToUnicode {map} 0 R >> >> /ExtGState << /G << /ca 1 /CA 0.5 >> /O << /CA 1 >> >>");
    for (show, width, below, over) in [
        ("4 Tc (B ) Tj", 13, "AB C", "B"),
        ("4 Tc (B) Tj ( ) Tj", 13, "AB C", "B"),
        // The stroke of the B is so wide that it reaches the A before the space.
        ("0 Tc ( ) Tj 3 Tc (B ) Tj", 40, "A B C", "B"),
        ("4 Tc (D) Tj", 13, "ABDC", "BD"),
    ] {
        let content = format!(
            "0 0 0 RG 1 1 0.8 rg /G gs 1 w BT /F1 48 Tf 20 80 Td 2 Tr 0 Tc /Span << /ActualText (A) >> BDC (A) Tj EMC \
             {width} w /O gs {show} 0 Tr (C) Tj ET"
        );
        let page = PdfPage { resources: resources.clone(), ..PdfPage::new(300.0, 200.0, &content) };
        let d = import_with_report(&pdf_with(&[page], &[&to_unicode], None), &ImportOptions::default()).unwrap().document;
        let mut types = drawn_types(&d);
        for (text, ..) in types.iter_mut().flat_map(|(_, runs)| runs) {
            *text = text.trim().to_string();
        }
        let stroke = |text: &str, width: i32| vec![drawn(text, false, Some((false, f64::from(width))))];
        assert_eq!(types, [(1.0, vec![drawn(below, true, None)]), (HALF, stroke("A", 1)), (1.0, stroke(over, width))], "{content}");
    }
}

/// A glyph of a Type 3 font drawn over the see-through stroke of a span before it starts a line over that
/// stroke, with text of its own or in another span. In one span with the stroke it stays on the line, with
/// a warning.
#[test]
fn type_in_a_type3_font_over_a_see_through_stroke_of_a_span_is_over_it() {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    let t3 = first_extra(1);
    let [font, glyph, to_unicode] = type3_font(t3, 'B', 600.0, "0 0 600 700 re f");
    let resources =
        format!("/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /T3 {t3} 0 R >> /ExtGState << /G << /ca 1 /CA 0.5 >> >>");
    let span = |text: &str, shown: &str| format!("/Span << /ActualText ({text}) >> BDC {shown} EMC");
    let (a, b) = ("2 Tr (A) Tj 0 Tr", "/T3 48 Tf (B) Tj");
    let shows = [(span("A", a) + " " + b, false), (span("A", a) + " " + &span("B", b), false), (span("AB", &format!("{a} {b}")), true)];
    for (show, one_span) in &shows {
        // The B is 4 points from the A: half of a wide stroke reaches it.
        for (width, reaches) in [(20.0, true), (1.0, false)] {
            let content = format!("0 0 0 RG 1 1 0.8 rg /G gs {width} w BT /F1 48 Tf 20 80 Td 4 Tc {show} ET");
            let page = PdfPage { resources: resources.clone(), ..PdfPage::new(300.0, 200.0, &content) };
            let report = import_with_report(&pdf_with(&[page], &[&font, &glyph, &to_unicode], None), &ImportOptions::default()).unwrap();
            let texts: Vec<(String, bool)> =
                drawn_types(&report.document).into_iter().flat_map(|(_, runs)| runs).map(|(text, filled, _)| (text, filled)).collect();
            let look = |text: &str, filled: bool| (text.to_string(), filled);
            if *one_span {
                assert!(texts.contains(&look("AB", true)), "{content}: {texts:?}");
            } else if reaches {
                assert_eq!(texts, [look("A", true), look("A", false), look("B", true)], "{content}");
            } else {
                assert_eq!(texts, [look("AB", true), look("A", false)], "{content}");
            }
            let told = report.warnings.iter().filter(|w| w.as_str() == crate::import::SPAN_STROKES_OVER_FILLS).count();
            assert_eq!(told, usize::from(*one_span && reaches), "{content}: {:?}", report.warnings);
        }
    }
}

/// See-through type after a line of Type 3 glyphs alone is in a knockout group with it when both are of one
/// text object, also where the line is replacement text.
#[test]
fn see_through_type_after_a_type3_line_of_its_text_object_is_in_a_knockout_group() {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    let t3 = first_extra(1);
    let font = type3_font(t3, 'B', 600.0, "0 0 600 700 re f");
    let resources = format!("/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /T3 {t3} 0 R >> /ExtGState << /G << /ca 0.5 >> >>");
    let after = "/G gs /F1 24 Tf 0 -60 Td (H) Tj ET";
    for (content, grouped) in [
        (format!("BT /T3 24 Tf 20 150 Td (B) Tj {after}"), true),
        (format!("BT /T3 24 Tf 20 150 Td /Span << /ActualText (B) >> BDC (B) Tj EMC {after}"), true),
        (format!("BT /T3 24 Tf 20 150 Td (B) Tj ET BT 20 150 Td {after}"), false),
    ] {
        let page = PdfPage { resources: resources.clone(), ..PdfPage::new(300.0, 200.0, &content) };
        let bytes = pdf_with(&[page], &font.each_ref().map(String::as_str), None);
        let d = import_with_report(&bytes, &ImportOptions::default()).unwrap().document;
        assert_eq!(drawn_types(&d).len(), 2, "{content}: both are type");
        let want = if grouped { vec![vec!["type", "type"]] } else { vec![] };
        assert_eq!(knocked_out(&d), want, "{content}");
    }
}

/// An invisible Type 3 glyph on a line with painted type of another text object doesn't tell whose the line is:
/// see-through type is in a knockout group with the line when the painted type is of its text object. A line of
/// invisible Type 3 glyphs alone is of theirs, so it goes in a group that is drawn around it. They draw nothing,
/// so see-through type apart from the painted type is in no group.
#[test]
fn an_invisible_type3_glyph_leaves_its_line_to_the_text_object_of_the_painted_type() {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    let t3 = first_extra(1);
    let font = type3_font(t3, 'B', 600.0, "0 0 600 700 re f");
    let resources = format!("/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /T3 {t3} 0 R >> /ExtGState << /G << /ca 0.5 >> >>");
    // The B is 14.4 points wide and the H 17.328.
    let painted = "ET BT /F1 24 Tf 34.4 150 Td 0 Tr (H) Tj /G gs 1 0 0 1 34.4 150 Tm (H) Tj ET";
    let apart = "ET BT /F1 24 Tf 34.4 150 Td 0 Tr (H) Tj /G gs 1 0 0 1 34.4 90 Tm (H) Tj ET";
    for (content, types, group) in [
        (format!("BT /T3 24 Tf 20 150 Td 3 Tr (B) Tj {painted}"), &["BH", "H"][..], Some(2)),
        (format!("BT /T3 24 Tf 20 150 Td 3 Tr (B) Tj {apart}"), &["BH", "H"][..], None),
        (format!("BT /T3 24 Tf 20 150 Td 3 Tr /Span << /ActualText (B) >> BDC (B) Tj EMC {painted}"), &["BH", "H"][..], Some(2)),
        (
            "BT /F1 24 Tf 20 150 Td (H) Tj ET BT /T3 24 Tf 37.328 150 Td 3 Tr (B) Tj 0 Tr /G gs /F1 24 Tf 1 0 0 1 20 150 Tm (H) Tj ET".to_string(),
            &["HB", "H"][..],
            None,
        ),
        (
            "BT /F1 24 Tf 20 150 Td (H) Tj 3 Tr /T3 24 Tf 0 -60 Td (B) Tj 0 Tr /G gs /F1 24 Tf 0 60 Td (H) Tj ET".to_string(),
            &["H", "B", "H"][..],
            Some(3),
        ),
    ] {
        let page = PdfPage { resources: resources.clone(), ..PdfPage::new(300.0, 200.0, &content) };
        let bytes = pdf_with(&[page], &font.each_ref().map(String::as_str), None);
        let d = import_with_report(&bytes, &ImportOptions::default()).unwrap().document;
        let texts: Vec<String> = drawn_types(&d).into_iter().map(|(_, runs)| runs.into_iter().map(|run| run.0).collect()).collect();
        assert_eq!(texts, types, "{content}");
        let want: Vec<Vec<&str>> = group.map(|size| vec!["type"; size]).into_iter().collect();
        assert_eq!(knocked_out(&d), want, "{content}");
    }
}

/// A ToUnicode map of these one-byte codes to the characters each stands for.
pub(super) fn to_unicode_map(codes: &[(u8, &str)]) -> String {
    let rows: String = codes
        .iter()
        .map(|(code, text)| {
            let units: String = text.encode_utf16().map(|unit| format!("{unit:04X}")).collect();
            format!("<{code:02X}> <{units}>\n")
        })
        .collect();
    let map = format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Test-UCS def /CMapType 2 def \
         1 begincodespacerange <00> <FF> endcodespacerange {} beginbfchar\n{rows}endbfchar \
         endcmap CMapName currentdict /CMap defineresource pop end end",
        codes.len()
    );
    crate::tests_import_fidelity::stream("", &map)
}

/// A Type 3 font as object `first`, with its one glyph and its ToUnicode map as the two after it. The glyph
/// is the ASCII character `c`, advances `width` thousandths of an em and is drawn by `procedure`.
pub(super) fn type3_font(first: usize, c: char, width: f64, procedure: &str) -> [String; 3] {
    let code = u8::try_from(c).unwrap();
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 600 700] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /g {} 0 R >> \
         /Encoding << /Type /Encoding /Differences [{code} /g] >> /FirstChar {code} /LastChar {code} /Widths [{width}] /ToUnicode {} 0 R /Resources << >> >>",
        first + 1,
        first + 2
    );
    let glyph = crate::tests_import_fidelity::stream("", &format!("{width} 0 0 0 600 700 d1 {procedure}"));
    [font, glyph, to_unicode_map(&[(code, c.to_string().as_str())])]
}

/// The text of the type objects that `content` draws, bottom first, and whether each stretch is filled.
/// `content` has a Type 3 font `/T3` whose `B` strokes an upright line with the pen of the page: 14.4 points
/// from its origin at 48 points, where a unit of the pen is 0.048 points wide.
fn filled_with_type3_pen(content: &str) -> Vec<(String, bool)> {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    let t3 = first_extra(1);
    let [font, glyph, to_unicode] = type3_font(t3, 'B', 0.01, "300 0 m 300 700 l S");
    let resources =
        format!("/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /T3 {t3} 0 R >> /ExtGState << /G << /ca 1 /CA 0.5 >> >>");
    let page = PdfPage { resources, ..PdfPage::new(300.0, 420.0, content) };
    let d = import_with_report(&pdf_with(&[page], &[&font, &glyph, &to_unicode], None), &ImportOptions::default()).unwrap().document;
    drawn_types(&d).into_iter().flat_map(|(_, runs)| runs).map(|(text, filled, _)| (text, filled)).collect()
}

/// A glyph of a Type 3 font that strokes with the line width of the page is measured each time it is shown.
/// It counts with the widest line it had, so a thin one after a wide one also starts a line of its own.
#[test]
fn a_type3_glyph_stroked_with_the_pen_of_the_page_is_measured_at_its_widest() {
    let look = |text: &str, filled: bool| (text.to_string(), filled);
    let (joined, apart) = (vec![look("AB", true), look("A", false)], vec![look("A", true), look("A", false), look("B", true)]);
    for ([first, second], want) in [([1, 1000], [&joined, &apart]), ([1000, 1], [&apart, &apart]), ([1, 1], [&joined, &joined])] {
        let line = |x: u32, y: u32, pen: u32| {
            format!(
                "1 0 0 1 {x} {y} Tm 1 w 4 Tc /F1 48 Tf /Span << /ActualText (A) >> BDC 2 Tr (A) Tj 0 Tr EMC \
                 {pen} w /T3 48 Tf (B) Tj"
            )
        };
        let content = format!("0 0 0 RG 1 1 0.8 rg /G gs BT {} {} ET", line(20, 360, first), line(170, 40, second));
        assert_eq!(filled_with_type3_pen(&content), want.map(|line| line.clone()).concat(), "lines {first} and {second} wide");
    }
}

/// An import reads at most 1,024 Type 3 glyphs to tell whether they are over a stroke. A glyph past them
/// counts as it was read before.
#[test]
fn a_type3_glyph_past_the_most_read_joins_its_line() {
    let look = |text: String, filled: bool| (text, filled);
    for (thin, joins) in [(1023, false), (1024, true)] {
        let content = format!(
            "0 0 0 RG 1 1 0.8 rg /G gs BT 1 w /F1 48 Tf 20 80 Td 4 Tc /Span << /ActualText (A) >> BDC 2 Tr (A) Tj 0 Tr EMC \
             0 Tc /T3 48 Tf ({}) Tj 1000 w (B) Tj ET",
            "B".repeat(thin)
        );
        let line = |glyphs: usize| look(format!("A{}", "B".repeat(glyphs)), true);
        let stroke = look("A".into(), false);
        let want = if joins { vec![line(thin + 1), stroke] } else { vec![line(thin), stroke, look("B".into(), true)] };
        assert_eq!(filled_with_type3_pen(&content), want, "after {thin} thin glyphs");
    }
}

/// An upright hairline that a Type 3 glyph strokes over the see-through stroke of a span is over it.
#[test]
fn a_type3_hairline_over_a_see_through_stroke_of_a_span_is_over_it() {
    // The hairline of the B is at 44.4 points, and the A is from 20 to 52 points.
    let content = "0 0 0 RG 1 1 0.8 rg /G gs BT 1 w /F1 48 Tf 1 0 0 1 20 80 Tm /Span << /ActualText (A) >> BDC 2 Tr (A) Tj 0 Tr EMC \
                   0 w /T3 48 Tf 1 0 0 1 30 80 Tm (B) Tj ET";
    let look = |text: &str, filled: bool| (text.to_string(), filled);
    assert_eq!(filled_with_type3_pen(content), [look("A", true), look("A", false), look("B", true)]);
}

/// A Type 3 space on a line left out after the most glyphs read warns, as it may paint.
#[test]
fn a_type3_space_left_out_past_the_most_glyphs_read_warns() {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    let pen = first_extra(1);
    let space = pen + 3;
    let objects = [type3_font(pen, 'B', 0.01, "300 0 m 300 700 l S"), type3_font(space, ' ', 600.0, "0 0 600 700 re f")].concat();
    let extra: Vec<&str> = objects.iter().map(String::as_str).collect();
    let resources = format!(
        "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /T3 {pen} 0 R /T4 {space} 0 R >> /ExtGState << /G << /ca 1 /CA 0.5 >> >>"
    );
    // The glyphs read for the stroke of the A, then a span with more glyphs than wait for its end.
    let content = format!(
        "0 0 0 RG 1 1 0.8 rg /G gs BT 1 w /F1 48 Tf 1 0 0 1 20 340 Tm 4 Tc /Span << /ActualText (A) >> BDC 2 Tr (A) Tj 0 Tr EMC \
         0 Tc /T3 48 Tf ({}) Tj /F1 20 Tf 1 0 0 1 20 160 Tm /Span << /ActualText (one two) >> BDC {} 0 -100 Td /T4 20 Tf <20> Tj EMC ET",
        "B".repeat(1024),
        "(x) Tj 0 0 Td ".repeat(16_384)
    );
    let page = PdfPage { resources, ..PdfPage::new(300.0, 420.0, &content) };
    let report = import_with_report(&pdf_with(&[page], &extra, None), &ImportOptions::default()).unwrap();
    let told = report.warnings.iter().filter(|w| w.as_str() == crate::import::SPAN_TEXT_ON_FIRST_LINES).count();
    assert_eq!(told, 1, "{:?}", report.warnings);
}

/// After a span reaches its glyph limit, a Type 3 space on a later line warns if it paints ink.
#[test]
fn a_type3_space_after_a_span_reaches_its_glyph_limit_warns_if_it_paints() {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    let t3 = first_extra(1);
    let resources = format!("/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /T3 {t3} 0 R >>");
    for count in [16_384, 17_000] {
        let first = "(x) Tj 0 0 Td ".repeat(count);
        let content = format!("BT /F1 20 Tf 20 160 Td /Span << /ActualText (one two) >> BDC {first} 0 -100 Td /T3 20 Tf <20> Tj EMC ET");
        for (procedure, want) in [("0 0 600 700 re f", 1), ("", 0)] {
            let [font, glyph, to_unicode] = type3_font(t3, ' ', 600.0, procedure);
            let page = PdfPage { resources: resources.clone(), ..PdfPage::new(300.0, 200.0, &content) };
            let report = import_with_report(&pdf_with(&[page], &[&font, &glyph, &to_unicode], None), &ImportOptions::default()).unwrap();
            let told = report.warnings.iter().filter(|w| w.as_str() == crate::import::SPAN_TEXT_ON_FIRST_LINES).count();
            assert_eq!(told, want, "{count} glyphs, {procedure}: {:?}", report.warnings);
        }
    }
}

/// So does one that stands for so long a text that the span can't wait on it too, with few glyphs before it.
#[test]
fn a_type3_space_that_takes_a_span_past_its_byte_limit_warns_if_it_paints() {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    const LONG: usize = 60_000;
    let t3 = first_extra(1);
    let map = t3 + 3;
    let resources = format!("/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /ToUnicode {map} 0 R >> /T3 {t3} 0 R >>");
    let long_x = to_unicode_map(&[(b'x', &"x".repeat(LONG))]);
    let long_space = to_unicode_map(&[(b' ', &" ".repeat(LONG))]);
    // As many glyphs as fit in 8 MiB with room for the names of their look, and too few for the space.
    let first = "(x) Tj 0 0 Td ".repeat((8 << 20) / LONG);
    let content = format!("BT /F1 20 Tf 20 160 Td /Span << /ActualText (one two) >> BDC {first} 0 -100 Td /T3 20 Tf <20> Tj EMC ET");
    for (procedure, want) in [("0 0 600 700 re f", 1), ("", 0)] {
        let [font, glyph, _] = type3_font(t3, ' ', 600.0, procedure);
        let page = PdfPage { resources: resources.clone(), ..PdfPage::new(300.0, 200.0, &content) };
        let report = import_with_report(&pdf_with(&[page], &[&font, &glyph, &long_space, &long_x], None), &ImportOptions::default()).unwrap();
        let told = report.warnings.iter().filter(|w| w.as_str() == crate::import::SPAN_TEXT_ON_FIRST_LINES).count();
        assert_eq!(told, want, "{procedure}: {:?}", report.warnings);
    }
}

/// The characters of a stroke over part of a line are where the filled type below draws them, also
/// where letter spacing of the type before, or a font of other widths, spaces that type.
#[test]
fn a_see_through_stroke_over_part_of_a_line_is_over_its_fill() {
    let span = "/Span << /ActualText (def) >> BDC 2 Tr (def) Tj EMC";
    for (content, text) in [
        (format!("BT 0 Tr /F1 48 Tf 2 Tc 20 80 Td (abc) Tj {span} ET"), "def"),
        // The gap before the `c` reads as a space.
        (format!("BT 0 Tr /F1 48 Tf 20 80 Td (ab) Tj 75 0 Td (c) Tj {span} 0 Tr ET"), "def"),
        // Raised off the baseline of the type before.
        (format!("BT 0 Tr /F1 48 Tf 20 80 Td (abcd) Tj 10 Ts {span} 0 Tr ET"), "def"),
        ("BT /F1 48 Tf 20 80 Td /Span << /ActualText (Awe) >> BDC 0 Tr (A) Tj 2 Tr (we) Tj EMC 0 Tr ET".to_string(), "we"),
    ] {
        let mut types = vec![];
        with_states("/G << /ca 1 /CA 0.5 >>", &format!("/G gs {content}")).walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                types.push((**t).clone());
            }
        });
        let [fill, stroke] = types.as_slice() else { panic!("{content}: {} type objects", types.len()) };
        assert_eq!(stroke.plain_text(), text, "{content}");
        let first = fill.plain_text().find(text).expect("the stroked characters are filled");
        // Where each glyph from byte `from` of `t` on is, on the page.
        let places = |t: &vectorcraft_doc::TextObject, from: usize| -> Vec<kurbo::Point> {
            let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
            let glyphs = laid.glyphs.iter().filter(|g| g.byte >= from && g.byte < from + text.len());
            glyphs.map(|g| t.xf * kurbo::Shape::bounding_box(&g.outline).origin()).collect()
        };
        let (below, over) = (places(fill, first), places(stroke, 0));
        assert_eq!(over.len(), text.len(), "{content}");
        assert_eq!(below.len(), over.len(), "{content}");
        assert!(below.iter().zip(&over).all(|(a, b)| a.distance(*b) < 1e-3), "{content}: {below:?}, {over:?}");
    }
}

/// A see-through stroke over part of right-to-left type, or of type on a curve, whose characters are
/// set by the whole line, keeps the text of the line and is set as it is, with paint only where the
/// file strokes it.
#[test]
fn a_see_through_stroke_over_part_of_type_set_by_the_whole_line_keeps_its_text() {
    const HALF: f32 = 128.0 / 255.0;
    let stroke = Some((false, 0.5));
    // Alef and bet filled, then gimel and dalet filled and stroked.
    let right_to_left = "/Span << /ActualText <FEFF05D005D1> >> BDC 0 Tr (AB) Tj EMC /Span << /ActualText <FEFF05D205D3> >> BDC 2 Tr (CD) Tj EMC";
    // Each glyph turned two degrees further than the one before it.
    let (mut curve, mut x, mut y) = (String::new(), 0.0, 0.0);
    for (i, c) in ["A", "B", "C", "D"].into_iter().enumerate() {
        let (sin, cos) = (2.0 * i as f64).to_radians().sin_cos();
        let mode = if c == "B" { 2 } else { 0 };
        curve += &format!("{cos:.6} {sin:.6} {:.6} {cos:.6} {:.4} {:.4} Tm ", -sin, 40.0 + x, 80.0 + y);
        curve += &format!("{mode} Tr /Span << /ActualText ({c}) >> BDC ({c}) Tj EMC ");
        (x, y) = (x + 20.0 * cos, y + 20.0 * sin);
    }
    for (show, fill, over) in [
        // The span on the right is read first.
        (right_to_left, "\u{5D2}\u{5D3}\u{5D0}\u{5D1}", vec![drawn("\u{5D2}\u{5D3}", false, stroke), drawn("\u{5D0}\u{5D1}", false, None)]),
        (curve.as_str(), "ABCD", vec![drawn("A", false, None), drawn("B", false, stroke), drawn("CD", false, None)]),
    ] {
        let content = format!("/G gs 0.5 w BT /F1 24 Tf 40 80 Td {show} 0 Tr ET");
        let d = with_states("/G << /ca 1 /CA 0.5 >>", &content);
        assert_eq!(drawn_types(&d), [(1.0, vec![drawn(fill, true, None)]), (HALF, over)], "{content}");
        let mut places = vec![];
        d.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                places.push((t.xf, t.kind.clone()));
            }
        });
        assert_eq!(places.first(), places.last(), "{content}: set alike");
    }
}

/// The gaps between the characters of a stroke over part of a line read as those of the whole line
/// do: letter spacing there is not a row of spaces here.
#[test]
fn a_see_through_stroke_over_letter_spaced_type_reads_no_more_spaces() {
    let span = |c: &str| format!("/Span << /ActualText ({c}) >> BDC ({c}) Tj EMC ");
    let letters = |text: &str| text.chars().map(|c| span(&c.to_string())).collect::<String>();
    // A quarter of an em between the letters, and a space drawn among those before the spans.
    let content = format!("/G gs BT /F1 24 Tf 6 Tc 5 80 Td 0.5 w 0 Tr (AB CD) Tj 2 Tr {} 0 Tr ET", letters("EFGH"));
    let d = with_states("/G << /ca 1 /CA 0.5 >>", &content);
    let texts: Vec<String> = type_looks(&d).into_iter().map(|look| look.0).collect();
    assert_eq!(texts, ["AB CDEFGH", "EFGH"], "{content}");
}

/// See-through strokes at one opacity that touch across a glyph without one are one object, so neither
/// shows through the other: it has the text of the line, with paint where the file strokes it. Apart,
/// each has the text it goes over alone, also where a mitered corner within the miter limit could reach
/// the other but doesn't.
#[test]
fn see_through_strokes_that_touch_across_a_glyph_are_one_object() {
    const HALF: f32 = 128.0 / 255.0;
    let stroke = |text: &str, width| drawn(text, false, Some((false, width)));
    for (width, over) in [
        (20.0, vec![(HALF, vec![stroke("A", 20.0), drawn("i", false, None), stroke("B", 20.0)])]),
        (3.0, vec![(HALF, vec![stroke("A", 3.0)]), (HALF, vec![stroke("B", 3.0)])]),
    ] {
        let content = in_span("AiB", &format!("/G gs {width} w 2 Tr (A) Tj 0 Tr (i) Tj 2 Tr (B) Tj"));
        let want: Vec<_> = std::iter::once((1.0, vec![drawn("AiB", true, None)])).chain(over).collect();
        assert_eq!(drawn_types(&with_states("/G << /ca 1 /CA 0.5 >>", &content)), want, "{content}");
    }
}

/// The mitered corners at the feet of two `A`s, about 14 points past the glyphs for a stroke 20 points
/// wide, meet where the glyphs are about 22 points apart, so the two see-through strokes are one object
/// there. About 38 points apart, they are one each.
#[test]
fn see_through_strokes_whose_mitered_corners_meet_are_one_object() {
    const HALF: f32 = 128.0 / 255.0;
    let stroke = |text: &str| drawn(text, false, Some((false, 20.0)));
    for (x, over) in [
        (73.5, vec![(HALF, vec![stroke("A"), drawn("i", false, None), stroke("A")])]),
        (90.0, vec![(HALF, vec![stroke("A")]), (HALF, vec![stroke("A")])]),
    ] {
        let content = in_span("AiA", &format!("/G gs 20 w 2 Tr (A) Tj 0 Tr (i) Tj 2 Tr 1 0 0 1 {x} 80 Tm (A) Tj"));
        let want: Vec<_> = std::iter::once((1.0, vec![drawn("AiA", true, None)])).chain(over).collect();
        assert_eq!(drawn_types(&with_states("/G << /ca 1 /CA 0.5 >>", &content)), want, "{content}");
    }
}

/// The strokes over the start of a line, which end in a space, are no line of the paragraph below:
/// its lines are one object.
#[test]
fn strokes_over_part_of_a_line_leave_the_paragraph_after_it_whole() {
    let span = "/F gs /Span << /ActualText (one two) >> BDC 2 Tr (A) Tj 0 Tr (B) Tj EMC";
    let content = format!("0.5 w BT /F1 24 Tf 20 150 Td {span} /N gs 0 -30 Td (CC) Tj 0 -30 Td (DDD) Tj 0 -30 Td (EE) Tj ET");
    let types = drawn_types(&with_states("/F << /ca 0.5 /CA 1 >> /N << /ca 1 /CA 1 >>", &content));
    let texts: Vec<(f32, String)> = types.into_iter().map(|(opacity, runs)| (opacity, runs.into_iter().map(|run| run.0).collect())).collect();
    let want = [(128.0 / 255.0, "one two"), (1.0, "one "), (1.0, "CC\nDDD\nEE")].map(|(opacity, text)| (opacity, text.to_string()));
    assert_eq!(texts, want, "{content}");
}

/// See-through strokes over every other glyph of a long line have as much text as they stroke.
#[test]
fn many_see_through_strokes_on_a_line_have_the_text_of_their_glyphs() {
    const PAIRS: usize = 150;
    let show = "2 Tr (A) Tj 0 Tr (B) Tj ".repeat(PAIRS);
    // Thin enough that no stroke touches the next one, its mitered corners included.
    let content = format!("/G gs 0.2 w BT /F1 1 Tf 20 80 Td /Span << /ActualText ({}) >> BDC {show} EMC ET", "AB".repeat(PAIRS));
    let types = type_looks(&with_states("/G << /ca 1 /CA 0.5 >>", &content));
    let texts: Vec<&str> = types.iter().map(|look| look.0.as_str()).collect();
    let line = "AB".repeat(PAIRS);
    let want: Vec<&str> = std::iter::once(line.as_str()).chain(std::iter::repeat_n("A", PAIRS)).collect();
    assert_eq!(texts, want);
}

/// Type drawn after a span whose see-through stroke reaches it is an object of its own over that
/// stroke, as the file draws it. Clear of the stroke, or after an opaque one, which stays on the
/// characters, it goes on the same line.
#[test]
fn type_after_a_wide_see_through_stroke_of_a_span_is_over_the_stroke() {
    const HALF: f32 = 128.0 / 255.0;
    let span = |c: &str| format!("/Span << /ActualText ({c}) >> BDC ({c}) Tj EMC");
    let look = |text: &str, opacity, characters, own| -> TypeLook { (text.to_string(), opacity, characters, own) };
    let stroked = |text| fill_and_stroke(text, 1.0, HALF);
    let two = format!("2 Tr {} {}", span("A"), span("B"));
    let after = format!("2 Tr {} 0 Tr (B) Tj", span("A"));
    for (states, show, want) in [
        ("/G << /CA 0.5 >>", format!("12 w {two}"), [stroked("A"), stroked("B")].concat()),
        ("/G << /CA 0.5 >>", format!("0.5 w {two}"), stroked("AB").to_vec()),
        ("/G << /CA 1 >>", format!("12 w {two}"), vec![look("AB", 1.0, (true, true), vec![])]),
        ("/G << /CA 0.5 >>", format!("12 w {after}"), [&stroked("A")[..], &[look("B", 1.0, (true, false), vec![])]].concat()),
        ("/G << /CA 0.5 >>", format!("0.5 w {after}"), vec![look("AB", 1.0, (true, false), vec![]), look("A", HALF, (false, true), vec![])]),
    ] {
        let content = format!("/G gs BT /F1 48 Tf 20 80 Td {show} 0 Tr ET");
        assert_eq!(type_looks(&with_states(states, &content)), want, "{states}: {content}");
    }
    // Boxes round kerned letters, and round two words of a line that climbs, overlap, though the
    // letters and the words are apart.
    let content = format!("/G gs 0.5 w 2 Tr BT /F1 48 Tf 20 80 Td {} 28 0 Td {} 0 Tr ET", span("A"), span("V"));
    assert_eq!(type_looks(&with_states("/G << /CA 0.5 >>", &content)), stroked("AV"), "{content}");
    let word = |text: &str| format!("/Span << /ActualText ({text}) >> BDC (AAAA) Tj EMC");
    let words = format!("{} 33 0 Td {}", word("AAAA"), word("BBBB"));
    let content = format!("/G gs 0.5 w 2 Tr BT /F1 12 Tf 0.7071 0.7071 -0.7071 0.7071 50 50 Tm {words} 0 Tr ET");
    assert_eq!(type_looks(&with_states("/G << /CA 0.5 >>", &content)), stroked("AAAABBBB"), "{content}");
}

/// A `W` in place of the `i` a span draws is laid out wider than that glyph, and so is its see-through
/// stroke: type drawn after the span within the `W`, though clear of the `i`, is an object of its own
/// over the stroke. After an `i` that stays an `i`, it goes on the same line.
#[test]
fn type_after_a_see_through_stroke_is_over_replacement_text_wider_than_its_glyph() {
    for (text, want) in [("W", vec!["W", "l"]), ("i", vec!["il"])] {
        let span = format!("/Span << /ActualText ({text}) >> BDC (i) Tj EMC");
        let content = format!("/G gs 1 w BT 2 Tr /F1 48 Tf 1 0 0 1 20 80 Tm {span} 0 Tr 1 0 0 1 45 80 Tm (l) Tj ET");
        let looks = type_looks(&with_states("/G << /CA 0.5 >>", &content));
        // The filled objects, without the space read from the gap before the `l`.
        let filled: Vec<String> = looks.iter().filter(|look| look.2.0).map(|look| look.0.replace(' ', "")).collect();
        assert_eq!(filled, want, "{content}");
        // The `l` is on top of the stroke only as an object of its own.
        assert_eq!(looks.last().is_some_and(|look| look.0 == "l"), text == "W", "{content}");
    }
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
    // So it does when the strokes are at a size that rounds another way than that of the fill.
    let show = |mode: u8, size: &str| format!("{mode} Tr /F1 {size} Tf 1 0 0 1 20 80 Tm (AB) Tj");
    let (fill, stroke) = (show(0, "48.0049"), show(1, "48.0051"));
    let content = format!("/Span << /ActualText (one) >> BDC BT {fill} {stroke} ET 100 20 m 150 20 l S BT {stroke} 0 Tr ET EMC");
    assert_eq!(type_looks(&with_states("", &content)), [look((true, true))], "{content}");
}

/// The blend mode, kind of paint and color of an outline ([`outlines`]).
type Outline = (BlendMode, &'static str, Option<Color>);

/// The paths of `d`, bottom first, by their blend mode and the paint drawn first.
fn outlines(d: &Document) -> Vec<Outline> {
    let mut found = vec![];
    d.walk(|n| {
        if n.path_data().is_some() {
            found.extend(n.appearance.items.first().map(|i| {
                let kind = if matches!(i, AppearanceItem::Fill(_)) { "fill" } else { "stroke" };
                (n.blend, kind, i.paint().color())
            }));
        }
    });
    found
}

/// A page with `shows` in turn at one place, all in a span with the replacement text `one`: in one text
/// object, or in one each where `apart`.
fn shown_at_one_place(shows: &[&str], apart: bool) -> Document {
    report_at_one_place(shows, apart).document
}

/// [`shown_at_one_place`] with the warnings.
fn report_at_one_place(shows: &[&str], apart: bool) -> ImportReport {
    let between = if apart { "ET BT" } else { "" };
    let shown: Vec<String> = shows.iter().map(|show| format!("/F1 48 Tf 1 0 0 1 100 80 Tm {show} (i) Tj")).collect();
    let content = format!("BT /Span << /ActualText (one) >> BDC {} EMC 0 Tr ET", shown.join(&format!(" {between} ")));
    let states = "/M << /BM /Multiply >> /S << /BM /Screen >> /D << /BM /Darken >> /N << /BM /Normal >> \
                  /G << /ca 0.5 /CA 0.5 >> /K << /ca 0.5 /CA 0.5 /TK false >>";
    report_with_states(states, &content)
}

/// The objects of each knockout group of `d`, bottom first.
fn knocked_out(d: &Document) -> Vec<Vec<&'static str>> {
    let mut groups = vec![];
    d.walk(|n| {
        if n.knockout == vectorcraft_doc::Knockout::On {
            let kind = |n: &std::sync::Arc<Node>| if matches!(n.kind, NodeKind::Text(_)) { "type" } else { "outline" };
            groups.push(n.children().into_iter().flatten().map(kind).collect());
        }
    });
    groups
}

/// A see-through stroke that comes off a line of replacement text counts with the text it strokes alone: opaque type
/// under another span of that line is in no knockout group with it, and type under the stroke is.
#[test]
fn a_stroke_off_a_line_counts_only_the_replacement_text_it_strokes() {
    let font = b"<< /Type /Font /Subtype /TrueType /BaseFont /SourceSans3-Regular /Encoding /WinAnsiEncoding /FirstChar 46 /LastChar 66 /Widths [249 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 544 588] >>";
    // The stroke is in a group with its own fill, which it shows.
    for (x, size) in [(0, 2), (26, 3)] {
        let spans = "/Span << /ActualText (W) >> BDC (A) Tj EMC 2 Tr /Span << /ActualText (B) >> BDC (B) Tj EMC 0 Tr";
        let content = format!("/G gs 0.5 w 1 0 0 rg /F 30 Tf {x} 16 Td (.) Tj {} -16 Td {spans}", -x);
        let d = import(&super::actual_text::custom_pdf(&content, font, "/ExtGState << /G << /ca 1 /CA 0.5 >> >>", &[])).unwrap();
        assert_eq!(type_looks(&d).len(), 3, "{x}: {:?}", type_looks(&d));
        assert_eq!(knocked_out(&d), [vec!["type"; size]], "{x}: {:?}", type_looks(&d));
    }
}

/// A see-through or blended glyph of a span drawn over one of its text object is in a knockout group with
/// the type of that one, so that it replaces it (ISO 32000-1, 9.3.8), and so is each one after it. An
/// opaque one hides what is below it without a group. With text knockout off, and in another text object,
/// a see-through one shows the glyph below it.
#[test]
fn a_see_through_glyph_over_one_of_its_text_object_in_a_span_replaces_it() {
    let (stroke, fill) = ("/G gs 1 0 0 RG 1 Tr", "/G gs 1 0 0 rg 0 Tr");
    let (one, two) = (vec!["type", "outline"], vec!["type", "outline", "outline"]);
    for (shows, apart, want) in [
        (vec!["2 Tr", stroke], false, vec![one.clone()]),
        (vec!["0 Tr", fill], false, vec![one]),
        (vec!["2 Tr", "/G gs 1 0 0 rg 0 1 0 RG 2 Tr"], false, vec![two.clone()]),
        (vec!["2 Tr", stroke, "0 1 0 RG 1 Tr"], false, vec![two.clone()]),
        (vec!["2 Tr", "/S gs 1 0 0 RG 1 Tr", "/D gs 0 1 0 RG 1 Tr"], false, vec![two.clone()]),
        (vec!["2 Tr", "1 0 0 rg 0 Tr", "/G gs 0 0 1 rg 0 Tr"], false, vec![two]),
        (vec!["2 Tr", "1 0 0 rg 0 Tr"], false, vec![]),
        (vec!["2 Tr", stroke], true, vec![]),
        (vec!["0 Tr", fill], true, vec![]),
        (vec!["2 Tr", "/K gs 1 0 0 RG 1 Tr"], false, vec![]),
        (vec!["/K gs 0 Tr", "1 0 0 rg 0 Tr"], false, vec![]),
    ] {
        let report = report_at_one_place(&shows, apart);
        assert_eq!(knocked_out(&report.document), want, "{shows:?}, in text objects of their own: {apart}");
        let text: Vec<String> = type_looks(&report.document).into_iter().map(|look| look.0).collect();
        assert_eq!(text, ["one"], "{shows:?}, in text objects of their own: {apart}");
        assert!(!report.warnings.iter().any(|w| w.as_str() == crate::import::SPAN_LETTERS_SHOW_BELOW), "{shows:?}: {:?}", report.warnings);
    }
}

/// Type with glyphs of two text objects can't go in a knockout group with a glyph that replaces one of
/// them: a warning tells that the glyph shows it. There is none for an opaque glyph.
#[test]
fn a_see_through_glyph_over_type_of_two_text_objects_is_told_with_a_warning() {
    let b = "1 0 0 1 60 80 Tm (B) Tj";
    for (state, told) in [("/G gs", true), ("", false)] {
        let content =
            format!("/Span << /ActualText (AB) >> BDC BT /F1 48 Tf 1 0 0 1 20 80 Tm (A) Tj ET BT /F1 48 Tf {b} {state} 1 0 0 rg {b} ET EMC");
        let report = report_with_states("/G << /ca 0.5 >>", &content);
        let text: Vec<String> = type_looks(&report.document).into_iter().map(|look| look.0).collect();
        assert_eq!(text, ["AB"], "{content}");
        assert_eq!(knocked_out(&report.document), Vec::<Vec<&str>>::new(), "{content}");
        let warnings = report.warnings.iter().filter(|w| w.as_str() == crate::import::SPAN_LETTERS_SHOW_BELOW).count();
        assert_eq!(warnings, usize::from(told), "{content}: {:?}", report.warnings);
    }
}

/// Two redraws of a glyph form a knockout group even when the line below them has glyphs from two text objects.
#[test]
fn redraws_over_type_of_two_text_objects_form_a_group_with_a_warning() {
    let b = "1 0 0 1 60 80 Tm (B) Tj";
    let content =
        format!("/Span << /ActualText (AB) >> BDC BT /F1 48 Tf 1 0 0 1 20 80 Tm (A) Tj ET BT /F1 48 Tf {b} 1 0 0 rg {b} /M gs 0 0 1 rg {b} ET EMC");
    let report = report_with_states("/M << /BM /Multiply >>", &content);
    let text: Vec<String> = type_looks(&report.document).into_iter().map(|look| look.0).collect();
    assert_eq!(text, ["AB"], "{content}");
    assert_eq!(knocked_out(&report.document), vec![vec!["outline", "outline"]], "{content}");
    let warnings = report.warnings.iter().filter(|w| w.as_str() == crate::import::SPAN_LETTERS_SHOW_BELOW).count();
    assert_eq!(warnings, 1, "{content}: {:?}", report.warnings);
}

/// A redraw can join another redraw even when intervening art separates both from the type.
#[test]
fn redraws_separated_from_their_type_by_art_warn() {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};

    let glyph_id = first_extra(1);
    let glyph = crate::tests_import_fidelity::stream("", "600 0 0 0 600 700 d1 0 0 600 700 re f");
    let resources = format!(
        "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /T3 <<
            /Type /Font /Subtype /Type3 /FontBBox [0 0 600 700] /FontMatrix [0.001 0 0 0.001 0 0]
            /CharProcs << /A {glyph_id} 0 R >> /Encoding << /Type /Encoding /Differences [65 /A] >>
            /FirstChar 65 /LastChar 65 /Widths [600] /Resources << >> >> >>
         /ExtGState << /Off << /TK false >> /On << /TK true >> /M << /BM /Multiply >> >>"
    );
    let b = "/F1 48 Tf 1 0 0 1 60 80 Tm (B) Tj";
    let a = "1 0 0 1 200 80 Tm (A) Tj";
    let content = format!(
        "BT /Span << /ActualText (BA) >> BDC {b}
         /Off gs /T3 48 Tf {a} 0 1 0 rg {a}
         /On gs 1 0 0 rg {b} /M gs 0 0 1 rg {b} EMC ET"
    );
    let page = PdfPage { resources, ..PdfPage::new(300.0, 200.0, &content) };
    let options = ImportOptions { text_as: TextAs::Text, ..Default::default() };
    let report = import_with_report(&pdf_with(&[page], &[&glyph], None), &options).unwrap();
    let text: String = type_looks(&report.document).into_iter().map(|look| look.0).collect();
    assert_eq!(text, "BA");
    assert_eq!(knocked_out(&report.document), vec![vec!["outline", "outline"]]);
    assert!(report.warnings.iter().any(|w| w.as_str() == crate::import::SPAN_LETTERS_SHOW_BELOW), "{:?}", report.warnings);
}

/// A glyph of a span filled and stroked twice alike after a change of blend mode, over one from before it,
/// comes in as the outline of its fill and that of its stroke, once: opaque ones hide those below them, and
/// see-through ones of one text object replace them. See-through ones of two text objects show each other,
/// so all of them come in.
#[test]
fn a_glyph_filled_and_stroked_twice_after_its_span_was_placed_comes_in_once() {
    for (state, apart, want) in [("", false, 2), ("", true, 2), ("/G gs", false, 2), ("/G gs", true, 4)] {
        let again = format!("/N gs {state} 2 Tr");
        let shows = ["/M gs 2 Tr", again.as_str(), "2 Tr"];
        let d = shown_at_one_place(&shows, apart);
        let kinds: Vec<&str> = outlines(&d).iter().map(|outline| outline.1).collect();
        assert_eq!(kinds, ["fill", "stroke"].repeat(want / 2), "{shows:?}, in text objects of their own: {apart}");
    }
}

/// An operator that fills and strokes a glyph of a span again and a new one after it: the new one is type
/// filled and stroked, with its part of the text once, and the other one's fill and stroke are outlines.
#[test]
fn a_new_glyph_shown_with_one_drawn_again_in_a_span_keeps_its_stroke() {
    let [blue, red] = [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0]].map(|[r, g, b]| Some(Color::rgb(r, g, b)));
    for state in ["", "/G gs"] {
        let show = format!("2 Tr (A) Tj {state} 0 0 1 rg 1 0 0 RG 1 0 0 1 20 80 Tm (AB) Tj");
        let content = in_span("AB", &show);
        let d = with_states("/G << /ca 0.5 /CA 0.5 >>", &content);
        let types: Vec<(String, (bool, bool))> = type_looks(&d).into_iter().map(|look| (look.0, look.2)).collect();
        assert_eq!(types, [("A".to_string(), (true, true)), ("B".to_string(), (true, true))], "{content}");
        assert_eq!(outlines(&d), [(BlendMode::Normal, "fill", blue), (BlendMode::Normal, "stroke", red)], "{content}");
    }
}

/// The first stroke over a fill of its text object, after a change of blend mode in a span, is type that
/// replaces the fill where it is see-through or blended (ISO 32000-1, 9.3.8), so the two are in a knockout
/// group. In a text object of its own, and with text knockout off, it shows the fill. A warning tells it
/// where the fill is type of two text objects, which can't go in the group.
#[test]
fn a_first_stroke_of_a_span_after_a_change_of_blend_mode_replaces_the_fill_of_its_text_object() {
    let (a, b, both) = ("1 0 0 1 20 80 Tm (A) Tj", "1 0 0 1 60 80 Tm (B) Tj", "1 0 0 1 20 80 Tm (AB) Tj");
    let next = "0 Tr ET BT /F1 48 Tf";
    for (state, fills, before, grouped, told) in [
        ("/CA 0.5 /BM /Multiply", both.to_string(), "", true, 0),
        ("/BM /Multiply", both.to_string(), "", true, 0),
        ("/CA 0.5 /BM /Multiply", both.to_string(), next, false, 0),
        ("/CA 0.5 /BM /Multiply /TK false", both.to_string(), "", false, 0),
        ("/CA 0.5 /BM /Multiply", format!("{a} {next} {b}"), "", false, 1),
    ] {
        let strokes = if told == 1 { format!("{a} {b}") } else { both.to_string() };
        let content = in_span("AB", &format!("0 Tr {fills} {before} /G gs 1 Tr {strokes}"));
        let report = report_with_states(&format!("/G << {state} >>"), &content);
        let types: Vec<(String, (bool, bool))> = type_looks(&report.document).into_iter().map(|look| (look.0, look.2)).collect();
        assert_eq!(types, [("AB".to_string(), (true, false)), ("AB".to_string(), (false, true))], "{state}: {content}");
        let want = if grouped { vec![vec!["type", "type"]] } else { vec![] };
        assert_eq!(knocked_out(&report.document), want, "{state}: {content}");
        let warnings = report.warnings.iter().filter(|w| w.as_str() == crate::import::SPAN_LETTERS_SHOW_BELOW).count();
        assert_eq!(warnings, told, "{state}: {content}: {:?}", report.warnings);
    }

    // A separate Normal line between the fill and stroke cannot take the stroke.
    let content = in_span("AB", &format!("0 Tr /M gs {a} /N gs 1 0 0 1 120 80 Tm (B) Tj /G gs 1 Tr {a}"));
    let report = report_with_states("/M << /BM /Multiply >> /N << /BM /Normal >> /G << /CA 0.5 >>", &content);
    assert_eq!(knocked_out(&report.document), vec![vec!["type", "type", "type"]], "{content}");
    assert!(!report.warnings.iter().any(|w| w == crate::import::SPAN_LETTERS_SHOW_BELOW), "{content}: {:?}", report.warnings);
}

/// A see-through stroke of a span over a fill of its text object on another layer can't go in one object or
/// knockout group with it: a warning tells that the fill shows through. On the fill's own layer it can.
#[test]
fn a_see_through_stroke_of_a_span_over_a_fill_on_another_layer_is_told_with_a_warning() {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with_catalog};
    let [low, high] = [0, 1].map(|i| first_extra(1) + i);
    let resources = format!(
        "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /ExtGState << /G << /CA 0.5 >> >> \
         /Properties << /Low {low} 0 R /High {high} 0 R >>"
    );
    let layers = ["<< /Type /OCG /Name (Low) >>", "<< /Type /OCG /Name (High) >>"];
    let catalog = format!("/OCProperties << /OCGs [{low} 0 R {high} 0 R] /D << >> >> ");
    for (layer, told) in [("Low", 0), ("High", 1)] {
        let strokes = format!("/G gs 1 Tr /OC /{layer} BDC 1 0 0 1 20 80 Tm (AB) Tj EMC");
        let content = in_span("AB", &format!("0 Tr /OC /Low BDC 1 0 0 1 20 80 Tm (AB) Tj EMC {strokes}"));
        let page = PdfPage { resources: resources.clone(), ..PdfPage::new(300.0, 200.0, &content) };
        let report = import_with_report(&pdf_with_catalog(&[page], &layers, &catalog, None), &ImportOptions::default()).unwrap();
        let types: Vec<(String, (bool, bool))> = type_looks(&report.document).into_iter().map(|look| (look.0, look.2)).collect();
        assert_eq!(types, [("AB".to_string(), (true, false)), ("AB".to_string(), (false, true))], "stroke on {layer}");
        let warnings = report.warnings.iter().filter(|w| w.as_str() == crate::import::SPAN_LETTERS_SHOW_BELOW).count();
        assert_eq!(warnings, told, "stroke on {layer}: {:?}", report.warnings);
    }
}

/// A glyph of a span drawn again after a new one of the same operator is over the stroke of the new one, as
/// the file fills and strokes them one at a time (ISO 32000-1, 9.3.6).
#[test]
fn a_glyph_drawn_again_in_a_span_is_over_the_stroke_of_a_new_one_before_it() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    // Each glyph is 12 points wide, and the adjustment goes back over two.
    let resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 105 /LastChar 108
        /Widths [250 250 250 250] >> >>";
    let show = "0 0 0 RG 1 1 0 rg 1 w 2 Tr 1 0 0 1 20 80 Tm (i) Tj 0 0 1 RG 1 0 0 1 32 80 Tm [(l) 500 (i)] TJ";
    let content = format!("BT /F1 48 Tf /Span << /ActualText (il) >> BDC {show} EMC 0 Tr ET");
    let page = PdfPage { resources: resources.to_string(), ..PdfPage::new(300.0, 200.0, &content) };
    let d = import_with_report(&pdf(&[page], None), &ImportOptions::default()).unwrap().document;
    let (mut text, mut outlined_before_type, mut outlined) = (String::new(), 0, 0);
    d.walk(|n| match &n.kind {
        NodeKind::Text(t) => {
            text += &t.plain_text();
            outlined_before_type = outlined;
        }
        _ => outlined += usize::from(n.path_data().is_some()),
    });
    assert_eq!((text.as_str(), outlined_before_type), ("il", 0), "{content}");
    let [yellow, blue] = [[1.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|[r, g, b]| Some(Color::rgb(r, g, b)));
    assert_eq!(outlines(&d), [(BlendMode::Normal, "fill", yellow), (BlendMode::Normal, "stroke", blue)], "{content}");
}

/// An operator that fills and strokes a glyph of a span again and a new one, before or after it, where the
/// replacement text can't be divided: the text of the first glyph draws the new one too, and its stroke in
/// another color stays on the page as an outline, below the glyph drawn again after it.
#[test]
fn a_new_glyph_without_text_shown_with_one_drawn_again_in_a_span_keeps_its_stroke() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    // Each glyph is 12 points wide, so both are at the same places in the two operators.
    let resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 105 /LastChar 108
        /Widths [250 250 250 250] >> >>";
    let yellow = (BlendMode::Normal, "fill", Some(Color::rgb(1.0, 1.0, 0.0)));
    let blue = (BlendMode::Normal, "stroke", Some(Color::rgb(0.0, 0.0, 1.0)));
    // The new glyph is before the one drawn again, at 20, or after it, at 32.
    for (first, both, want) in
        [("1 0 0 1 32 80 Tm (i) Tj", "(li) Tj", vec![blue, yellow, blue]), ("1 0 0 1 20 80 Tm (i) Tj", "(il) Tj", vec![yellow, blue])]
    {
        let show = format!("0 0 0 RG 1 1 0 rg 1 w 2 Tr {first} 0 0 1 RG 1 0 0 1 20 80 Tm {both}");
        let content = format!("BT /F1 48 Tf /Span << /ActualText (one) >> BDC {show} EMC 0 Tr ET");
        let page = PdfPage { resources: resources.to_string(), ..PdfPage::new(300.0, 200.0, &content) };
        let d = import_with_report(&pdf(&[page], None), &ImportOptions::default()).unwrap().document;
        assert_eq!(type_looks(&d), [("one".to_string(), 1.0, (true, true), vec![])], "{both}");
        let mut paints = outlines(&d);
        paints.dedup();
        assert_eq!(paints, want, "{both}");
        // The strokes are round both glyphs.
        let mut span: Option<craft_geom::Rect> = None;
        d.walk(|n| {
            let stroked = n.appearance.items.first().is_some_and(|i| matches!(i, AppearanceItem::Stroke(_)));
            if let Some(bounds) = n.path_data().filter(|_| stroked).and_then(|p| p.bounds()) {
                span = Some(span.map_or(bounds, |span| span.union(bounds)));
            }
        });
        assert!(span.is_some_and(|span| span.x0 < 31.0 && span.x1 > 34.0), "{both}: {span:?}");
    }
}

/// Each further stroke over a filled glyph of a span stays on the page over the ones before it, with its
/// own color and blend mode, and the replacement text is not repeated: as an outline, or, where it is
/// opaque and right after type of that glyph alone, as the stroke of the type object itself. One drawn as
/// the one before it adds nothing.
#[test]
fn each_further_stroke_of_a_glyph_of_an_actual_text_span_is_kept() {
    let look = |characters, own: &[(&'static str, f32)]| -> TypeLook { ("one".to_string(), 1.0, characters, own.to_vec()) };
    let (fill, stroke, both) = (look((true, false), &[]), look((false, true), &[]), look((true, true), &[]));
    let own = look((true, true), &[("stroke", 1.0)]);
    let (multiply, screen, darken) = ("/M gs 0 0 1 RG 1 Tr", "/S gs 1 0 0 RG 1 Tr", "/D gs 0 1 0 RG 1 Tr");
    let red = (BlendMode::Screen, "stroke", Some(Color::rgb(1.0, 0.0, 0.0)));
    let green = |blend| (blend, "stroke", Some(Color::rgb(0.0, 1.0, 0.0)));
    for (shows, apart, types, strokes) in [
        (vec!["0 Tr", multiply, screen], false, vec![fill.clone(), stroke.clone()], vec![red]),
        (vec!["0 Tr", multiply, screen], true, vec![fill.clone(), stroke.clone()], vec![red]),
        (vec!["0 Tr", multiply, screen, darken], false, vec![fill.clone(), stroke.clone()], vec![red, green(BlendMode::Darken)]),
        (vec!["0 Tr", "0 Tr", multiply, screen], false, vec![fill, stroke.clone()], vec![red]),
        (vec!["2 Tr", screen], false, vec![both.clone()], vec![red]),
        (vec!["2 Tr", "1 0 0 RG 1 Tr"], false, vec![own.clone()], vec![]),
        (vec!["1 Tr", "1 0 0 RG 1 Tr"], false, vec![look((false, true), &[("stroke", 1.0)])], vec![]),
        (vec!["2 Tr", "1 0 0 RG 1 Tr", "0 1 0 RG 1 Tr"], false, vec![own], vec![green(BlendMode::Normal)]),
        (vec!["2 Tr", "1 Tr"], false, vec![both.clone()], vec![]),
        (vec!["2 Tr", "2 Tr"], true, vec![both.clone()], vec![]),
        (vec!["0 Tr", "0 Tr", "1 Tr"], false, vec![both], vec![]),
        (vec!["1 Tr", "1 Tr"], false, vec![stroke], vec![]),
    ] {
        let d = shown_at_one_place(&shows, apart);
        assert_eq!(type_looks(&d), types, "{shows:?}, in text objects of their own: {apart}");
        assert_eq!(outlines(&d), strokes, "{shows:?}, in text objects of their own: {apart}");
    }
}

/// The stroke of its own that type takes from a further stroke has the color of that stroke, and its
/// weight in the file, also past the most the characters of type have.
#[test]
fn a_further_stroke_on_the_type_of_a_span_keeps_its_color_and_weight() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let place = "1 0 0 1 100 80 Tm";
    for (weight, width) in [(6_000_000, 6_000_000.0), (2, 2.0)] {
        let strokes = format!("5000000 w {place} 2 Tr (i) Tj {weight} w 1 0 0 RG {place} 1 Tr (i) Tj");
        let content = format!("0 0 0 RG 1 1 0 rg BT /F1 48 Tf /Span << /ActualText (one) >> BDC {strokes} EMC 0 Tr ET");
        let resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".to_string();
        let bytes = pdf(&[PdfPage { resources, ..PdfPage::new(300.0, 200.0, content.as_str()) }], None);
        let opts = ImportOptions { strokes_in_range: false, ..Default::default() };
        let d = import_with_report(&bytes, &opts).unwrap().document;
        let mut own = vec![];
        d.walk(|n| {
            if matches!(n.kind, NodeKind::Text(_)) {
                own.extend(n.appearance.items.iter().filter_map(|i| {
                    let AppearanceItem::Stroke(s) = i else { return None };
                    Some((s.width, s.paint.color()))
                }));
            }
        });
        assert_eq!(own, [(width, Some(Color::rgb(1.0, 0.0, 0.0)))], "{content}");
    }
}

/// A glyph of a span filled where the span drew it before comes in as an outline, with the strokes over
/// it, where the fill is over a stroke or is drawn unlike the one before it: in another color, after a
/// change of blend mode, or see-through in another text object. The type keeps what was drawn first.
#[test]
fn a_glyph_of_an_actual_text_span_filled_over_itself_is_an_outline() {
    let red = Some(Color::rgb(1.0, 0.0, 0.0));
    let black = Some(Color::rgb(0.0, 0.0, 0.0));
    let (normal, screen) = (BlendMode::Normal, BlendMode::Screen);
    for (shows, characters, want) in [
        (["0 Tr", "1 0 0 rg 0 Tr"], (true, false), vec![(normal, "fill", red)]),
        (["1 Tr", "1 0 0 rg 0 Tr"], (false, true), vec![(normal, "fill", red)]),
        (["1 0 0 rg 2 Tr", "0 Tr"], (true, true), vec![(normal, "fill", red)]),
        (["1 0 0 rg 0 0 1 RG 2 Tr", "0 0 0 RG 2 Tr"], (true, true), vec![(normal, "fill", red), (normal, "stroke", black)]),
        (["1 0 0 rg 0 Tr", "/S gs 0 Tr"], (true, false), vec![(screen, "fill", red)]),
    ] {
        let d = shown_at_one_place(&shows, false);
        assert_eq!(type_looks(&d), [("one".to_string(), 1.0, characters, vec![])], "{shows:?}");
        assert_eq!(outlines(&d), want, "{shows:?}");
    }
    // A see-through one drawn alike replaces the one before it in one text object, and shows it in another.
    for (apart, paths) in [(false, 0), (true, 2)] {
        let d = shown_at_one_place(&["/G gs 2 Tr", "2 Tr"], apart);
        assert_eq!(outlines(&d).len(), paths, "in text objects of their own: {apart}");
    }
}

/// A glyph of a span drawn again just as before comes in as an outline where another glyph of the span
/// drawn between the two is over it, and adds nothing where that one is clear of it. Nor does a word
/// filled and stroked again as a whole, whose strokes reach the letters next to them.
#[test]
fn a_glyph_of_an_actual_text_span_drawn_again_over_another_one_is_an_outline() {
    let a = "1 0 0 rg 1 0 0 1 20 80 Tm (A) Tj";
    let red = (BlendMode::Normal, "fill", Some(Color::rgb(1.0, 0.0, 0.0)));
    for (x, want) in [(35, vec![red]), (90, vec![])] {
        let content = in_span("AB", &format!("0 Tr {a} 0 0 1 rg 1 0 0 1 {x} 80 Tm (B) Tj {a}"));
        assert_eq!(outlines(&with_states("", &content)), want, "{content}");
    }
    for opacity in ["1", "0.5"] {
        let content = format!("/G gs {}", in_span("AB", "2 Tr (AB) Tj 1 0 0 1 20 80 Tm (AB) Tj"));
        let d = with_states(&format!("/G << /ca {opacity} /CA {opacity} >>"), &content);
        assert_eq!(outlines(&d).len(), 0, "{opacity}: {content}");
        assert_eq!(type_looks(&d).iter().map(|look| look.0.as_str()).collect::<Vec<_>>(), ["AB"], "{opacity}: {content}");
    }
}

/// The glyphs of a span after one stroked again keep the characters they draw, on type over the outline.
#[test]
fn the_glyphs_after_a_further_stroke_of_an_actual_text_span_keep_their_text() {
    let a = "1 0 0 1 20 80 Tm (A) Tj";
    let again = format!("1 Tr 0 1 0 RG {a} 1 0 0 RG {a}");
    let content = in_span("AB", &format!("2 Tr {a} {again} 2 Tr 0 0 0 RG 1 0 0 1 60 80 Tm (B) Tj"));
    let d = with_states("", &content);
    let look = |text: &str, own| -> TypeLook { (text.to_string(), 1.0, (true, true), own) };
    assert_eq!(type_looks(&d), [look("A", vec![("stroke", 1.0)]), look("B", vec![])], "{content}");
    assert_eq!(outlines(&d), [(BlendMode::Normal, "stroke", Some(Color::rgb(1.0, 0.0, 0.0)))], "{content}");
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

/// A stroke over the second glyph of a span, whose text went to the first one, is an outline where it is
/// unlike the stroke over the first glyph, or where that one has none. One like it is drawn by the type.
/// So it is on one line with a text that can't be divided. After a change of blend mode the two strokes are
/// type of their own where they are alike, and both are outlines where they aren't: the text of the type
/// would show the first stroke on the second glyph too.
#[test]
fn a_stroke_over_another_glyph_of_an_actual_text_span_unlike_that_of_its_type_is_an_outline() {
    let [black, blue] = [0.0, 1.0].map(|b| Some(Color::rgb(0.0, 0.0, b)));
    let (a, b) = ("1 0 0 1 20 80 Tm (A) Tj", "1 0 0 1 60 80 Tm (B) Tj");
    let after = |own: &str| in_span("AB", &format!("0 Tr {a} {b} /M gs 1 Tr {a} {own} {b}"));
    let (fill, stroke) = ((1.0, vec![drawn("AB", true, None)]), (1.0, vec![drawn("AB", false, Some((false, 3.0)))]));
    for (own, types, want) in [
        ("", vec![fill.clone(), stroke], vec![]),
        ("0 0 1 RG", vec![fill.clone()], vec![black, blue]),
        ("1 w", vec![fill.clone()], vec![black, black]),
        ("/S gs", vec![fill], vec![black, black]),
    ] {
        let content = after(own);
        let d = with_states("/M << /BM /Multiply >> /S << /BM /Screen >>", &content);
        assert_eq!(drawn_types(&d), types, "{content}");
        let want: Vec<_> = want.into_iter().map(|color| ("stroke", color)).collect();
        let strokes: Vec<_> = outlines(&d).into_iter().map(|(_, kind, color)| (kind, color)).collect();
        assert_eq!(strokes, want, "{content}");
        // The blend modes of the objects over the fill, a knockout group of outlines among them.
        let mut blends = vec![];
        d.walk(|n| blends.extend((n.blend != BlendMode::Normal).then_some(n.blend)));
        blends.dedup();
        let modes: &[BlendMode] = if own == "/S gs" { &[BlendMode::Multiply, BlendMode::Screen] } else { &[BlendMode::Multiply] };
        assert_eq!(blends, modes, "{content}");
    }
    let stroked = Some((false, 3.0));
    for (show, stroke, want) in [
        ("2 Tr (A) Tj (B) Tj", stroked, None),
        ("2 Tr (A) Tj 0 0 1 RG (B) Tj", stroked, Some(blue)),
        ("2 Tr (A) Tj 1 w (B) Tj", stroked, Some(black)),
        ("0 Tr (AB) Tj 1 Tr 1 0 0 1 20 80 Tm (A) Tj 0 0 1 RG (B) Tj", stroked, Some(blue)),
        ("0 Tr (A) Tj 2 Tr (B) Tj", None, Some(black)),
    ] {
        let content = in_span("one", show);
        let d = with_states("", &content);
        assert_eq!(drawn_types(&d), [(1.0, vec![drawn("one", true, stroke)])], "{content}");
        let want: Vec<Outline> = want.into_iter().map(|color| (BlendMode::Normal, "stroke", color)).collect();
        assert_eq!(outlines(&d), want, "{content}");
    }
}

/// Strokes over two of the four glyphs of a span, after a change of blend mode or other art, are outlines
/// of those two over the filled type: the text comes in once, and no other glyph gets a stroke.
#[test]
fn strokes_over_some_glyphs_of_an_actual_text_span_apart_from_their_fills_are_outlines() {
    let show = |mode: u8, glyphs: &str| format!("BT {mode} Tr /F1 48 Tf 1 0 0 1 20 80 Tm ({glyphs}) Tj 0 Tr ET");
    for between in ["/M gs", "100 20 m 150 20 l S"] {
        let content = format!("/Span << /ActualText (ABCD) >> BDC {} {between} {} EMC", show(0, "ABCD"), show(1, "AB"));
        let d = with_states("/M << /BM /Multiply >>", &content);
        assert_eq!(drawn_types(&d), [(1.0, vec![drawn("ABCD", true, None)])], "{content}");
        let mut ink: Option<craft_geom::Rect> = None;
        d.walk(|n| {
            // The other art is below the type.
            if let Some(bounds) = n.path_data().and_then(|p| p.bounds()).filter(|b| b.y1 < 150.0) {
                ink = Some(ink.map_or(bounds, |ink| ink.union(bounds)));
            }
        });
        // `A` starts at 20, and `B` is from 52 to 84.
        assert!(ink.is_some_and(|ink| ink.x0 > 15.0 && ink.x0 < 25.0 && ink.x1 > 70.0 && ink.x1 < 86.0), "{content}: {ink:?}");
    }
}

/// A glyph without text of its own keeps its stroke where its line has the text of another baseline, and
/// where its line has no text. The text comes in once.
#[test]
fn a_stroke_over_a_glyph_whose_text_is_on_an_earlier_line_of_the_span_is_an_outline() {
    let [red, blue, black] = [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]].map(|[r, g, b]| Some(Color::rgb(r, g, b)));
    let (a, c, b) = ("1 0 0 1 20 80 Tm (A) Tj", "1 0 0 1 60 80 Tm (C) Tj", "1 0 0 1 20 30 Tm (B) Tj");
    let over = (BlendMode::Normal, "fill", red);
    let line = |text: &str, stroked: bool| (1.0, vec![drawn(text, true, stroked.then_some((true, 3.0)))]);
    // `A` is drawn again in red and ends its line. The text of the next baseline goes to `B`.
    let fills = format!("0 Tr {a} 1 0 0 rg {a} {c} {b} 0 0 1 RG 1 Tr");
    for (show, types, want) in [
        (format!("{fills} {c}"), vec![line("A", false), line("B", false)], vec![over, (BlendMode::Normal, "stroke", blue)]),
        (format!("{fills} {c} {b}"), vec![line("A", false), line("B", true)], vec![over, (BlendMode::Normal, "stroke", blue)]),
        // A change of blend mode waits with the glyphs: each takes its part of the text.
        (format!("0 0 1 RG 2 Tr {a} /M gs 0 0 0 RG {c}"), vec![line("A", true), (1.0, vec![drawn("B", true, Some((false, 3.0)))])], vec![]),
        // The text went to `A` before the path was drawn.
        (
            format!("0 0 1 RG 2 Tr {a} ET 0 0 1 1 re f BT /M gs 0 0 0 RG {c}"),
            vec![line("AB", true)],
            vec![(BlendMode::Normal, "fill", Some(Color::rgb(1.0, 1.0, 0.8))), (BlendMode::Multiply, "stroke", black)],
        ),
    ] {
        let content = in_span("AB", &show);
        let d = with_states("/M << /BM /Multiply >>", &content);
        assert_eq!(drawn_types(&d), types, "{content}");
        assert_eq!(outlines(&d), want, "{content}");
    }
}

/// The replacement text goes to a visible glyph of the span where there is one, not to an invisible one
/// before it.
#[test]
fn the_text_of_an_invisible_glyph_of_a_span_goes_to_the_visible_one_after_it() {
    let at = "1 0 0 1 20 80 Tm";
    for (text, show) in [
        ("A", format!("3 Tr (A) Tj 0 Tr {at} (A) Tj")),
        ("AB", format!("3 Tr (AB) Tj 0 Tr {at} (AB) Tj")),
        ("one", "3 Tr (A) Tj 0 Tr 1 0 0 1 60 80 Tm (B) Tj".to_string()),
    ] {
        let content = in_span(text, &show);
        let d = with_states("", &content);
        assert_eq!(drawn_types(&d), [(1.0, vec![drawn(text, true, None)])], "{content}");
        assert_eq!(outlines(&d).len(), 0, "{content}");
    }
}

/// A glyph of a span drawn after a path, when an invisible one has the text, is an outline at the place of
/// that one or at another. The invisible type stays, and the text comes in once. After a change of blend
/// mode alone the visible glyph takes the text.
#[test]
fn a_visible_glyph_after_the_text_of_a_span_went_to_an_invisible_one_is_an_outline() {
    for x in [20, 60] {
        for (mode, want) in [(0, vec!["fill"]), (1, vec!["stroke"]), (2, vec!["fill", "stroke"])] {
            let shown = format!("/M gs {mode} Tr 1 0 0 1 {x} 80 Tm (A) Tj");
            let content = in_span("A", &format!("3 Tr (A) Tj ET 0 0 1 1 re f BT {shown}"));
            let d = with_states("/M << /BM /Multiply >>", &content);
            assert_eq!(drawn_types(&d), [(1.0, vec![drawn("A", false, None)])], "{content}");
            let kinds: Vec<&str> = outlines(&d).into_iter().map(|(_, kind, _)| kind).collect();
            // The path between the glyphs is first.
            assert_eq!(kinds.split_first(), Some((&"fill", want.as_slice())), "{content}");

            let content = in_span("A", &format!("3 Tr (A) Tj {shown}"));
            let d = with_states("/M << /BM /Multiply >>", &content);
            let stroke = want.contains(&"stroke").then_some((false, 3.0));
            assert_eq!(drawn_types(&d), [(1.0, vec![drawn("A", want.contains(&"fill"), stroke)])], "{content}");
            assert_eq!(outlines(&d).len(), 0, "{content}");
        }
    }
}

/// Those outlines are over the whole text. A warning tells it where a later letter covers them in the
/// file, and none does where the letters are clear of each other.
#[test]
fn a_stroke_outlined_over_a_later_letter_of_an_actual_text_span_is_told_with_a_warning() {
    let show = |x: usize| format!("1 0 0 1 {x} 80 Tm (A) Tj");
    for (x, told) in [(75, true), (100, false)] {
        // Three glyphs for a text of one character, which stays whole.
        let content = in_span("A", &format!("2 Tr {} 0 0 1 RG {} 0 Tr {}", show(20), show(60), show(x)));
        let report = report_with_states("", &content);
        assert_eq!(outlines(&report.document), [(BlendMode::Normal, "stroke", Some(Color::rgb(0.0, 0.0, 1.0)))], "{content}");
        let warnings = report.warnings.iter().filter(|w| w.contains("replacement text")).count();
        assert_eq!(warnings, usize::from(told), "{content}: {:?}", report.warnings);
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

/// A stroke of another glyph than the one a span filled at that origin, in the same font and size, is
/// not on the text of that fill: it comes in as an outline of its own. One of the same glyph is.
#[test]
fn a_stroke_of_another_glyph_at_the_origin_of_a_fill_comes_in_as_an_outline() {
    for (glyph, characters, outlined) in [("A", (true, true), false), ("B", (true, false), true)] {
        let at = "1 0 0 1 20 80 Tm";
        let content = format!("BT /F1 48 Tf /Span << /ActualText (A) >> BDC 0 Tr {at} (A) Tj 1 Tr {at} ({glyph}) Tj EMC 0 Tr ET");
        let d = with_states("", &content);
        assert_eq!(type_looks(&d), [("A".to_string(), 1.0, characters, vec![])], "{content}");
        let mut paths = false;
        d.walk(|n| paths |= n.path_data().and_then(|p| p.bounds()).is_some());
        assert_eq!(paths, outlined, "{content}: an outline of the stroke");
    }
}

/// A stroked letter of a span, in another blend mode than a space filled before it at its origin and
/// turned another way, is no stroke of the space: it is type of its own with the text.
#[test]
fn a_stroked_letter_at_the_origin_of_a_space_is_type_of_its_own() {
    let content = "BT /F1 48 Tf /Span << /ActualText (A) >> BDC 0 Tr 1 0 0 1 100 80 Tm ( ) Tj \
         /M gs 1 Tr 0 1 -1 0 100 80 Tm (A) Tj EMC 0 Tr ET";
    let mut looks = type_looks(&with_states("/M << /BM /Multiply >>", content));
    looks.retain(|look| !look.0.trim().is_empty());
    assert_eq!(looks, [("A".to_string(), 1.0, (false, true), vec![])]);
}

/// The letters stroked at each opacity ([`letters_stroked`]).
type Layers = Vec<(f32, Vec<usize>)>;

/// The strokes of the letters `A` of `d`, a filled line of type with one at each of `places`: which
/// of them that line strokes, then those of each layer of strokes over it, the lowest first, with
/// their opacity.
fn letters_stroked(d: &Document, places: &[usize]) -> Layers {
    let mut layers: Layers = vec![];
    d.walk(|n| {
        let NodeKind::Text(t) = &n.kind else { return };
        let text = t.plain_text();
        let stroked = t.runs.iter().flat_map(|r| r.text.chars().map(move |_| r.style.has_stroke()));
        let letters: Vec<usize> = text.char_indices().zip(stroked).filter(|((_, c), on)| *on && *c == 'A').map(|((byte, _), _)| byte).collect();
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let glyphs = layout.glyphs.iter().filter(|g| letters.contains(&g.byte)).map(|g| (t.xf * g.origin).x);
        let mut on: Vec<usize> = glyphs.map(|x| places.iter().position(|place| (*place as f64 - x).abs() < 5.0).unwrap()).collect();
        assert_eq!(on.len(), letters.len(), "{text}");
        // Objects of strokes next to each other at one opacity are of one layer.
        match layers.last_mut() {
            Some((opacity, all)) if *opacity == n.opacity && t.runs.iter().all(|r| r.style.fill.is_none()) => all.append(&mut on),
            _ => layers.push((n.opacity, on)),
        }
    });
    layers
}

/// See-through strokes of a line that touch are drawn in the file's order, whether one span draws the
/// line or several do: one after a stroke at another opacity is over it. Those apart are on one layer
/// for each opacity, also with stroked spaces between them. An opaque one stays on the filled line,
/// unless it touches a see-through one before it and no glyph after it: then it is an object over that
/// one. An opacity that comes after others in turn still has a layer. Replacement text its glyphs
/// don't draw may be wider than they are.
#[test]
fn the_strokes_of_a_line_of_spans_keep_the_order_they_overlap_in() {
    const HALF: f32 = 128.0 / 255.0;
    const QUARTER: f32 = 64.0 / 255.0;
    const EIGHTH: f32 = 32.0 / 255.0;
    let (touching, apart): (&[usize], &[usize]) = (&[20, 35, 50], &[20, 90, 160]);
    // Type after a span that its see-through stroke reaches starts another line, so one span draws the
    // letters that touch.
    let show = |state: &str, x: usize, glyph: &str| format!("/{state} gs 1 0 0 1 {x} 80 Tm ({glyph}) Tj ");
    let in_a_span = |text: &str, shown: &str| format!("/Span << /ActualText ({text}) >> BDC {shown}EMC ");
    let one = |states: &[&str], places: &[usize]| {
        let shown: String = states.iter().zip(places).map(|(state, x)| show(state, *x, "A")).collect();
        in_a_span(&"A".repeat(states.len()), &shown)
    };
    let span = |state: &str, x: usize, text: &str| in_a_span(text, &show(state, x, text));
    let wider = |state: &str, x: usize| in_a_span("A", &show(state, x, "i"));
    let spans = |states: [&str; 3]| -> String { states.iter().zip(apart).map(|(state, x)| span(state, *x, "A")).collect() };
    let spaced = [("Q", 20, "A"), ("Q", 60, " "), ("H", 90, "A"), ("H", 130, " "), ("Q", 160, "A")];
    let nine: Vec<usize> = (0..9).map(|i| 20 + 15 * i).collect();
    // Seven layers leave one of the eight for `E`, so the last stroke of `Q` goes on `Q`'s last.
    let mut turns: Layers = (0..7).map(|i| ([HALF, QUARTER][i % 2], vec![i])).collect();
    turns[5].1.push(7);
    turns.insert(0, (1.0, vec![]));
    turns.push((EIGHTH, vec![8]));
    let last_apart: &[usize] = &[20, 35, 160];
    // Near enough for the boxes round the letters to overlap, though the slanted letters are apart.
    let blank = [span("Q", 20, "A"), in_a_span(" ", &show("H", 47, "V")), span("Q", 74, "A")].concat();
    let first = span("H", 20, "A") + &wider("O", 53);
    // The boxes round letters an `A` apart overlap, though each `i` is clear of the `A` before it. How
    // wide the `A` is depends on the installed font that stands in for Helvetica.
    let a = TextObject::point(Point::ORIGIN, "A", CharStyle { font_family: "Helvetica".into(), size: 48.0, ..Default::default() });
    let width: f64 = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &a).glyphs.iter().map(|g| g.advance).sum();
    let step = width.ceil() as usize;
    let boxes_touch: &[usize] = &[20, 20 + step, 20 + 2 * step];
    let all_wider = ["Q", "H", "Q"].iter().zip(boxes_touch).map(|(state, x)| wider(state, *x)).collect::<String>();
    let cases: [(String, &[usize], Layers); _] = [
        (one(&["Q", "H", "Q"], touching), touching, vec![(1.0, vec![]), (QUARTER, vec![0]), (HALF, vec![1]), (QUARTER, vec![2])]),
        (spans(["Q", "H", "Q"]), apart, vec![(1.0, vec![]), (QUARTER, vec![0, 2]), (HALF, vec![1])]),
        (spaced.map(|(state, x, text)| span(state, x, text)).concat(), apart, vec![(1.0, vec![]), (QUARTER, vec![0, 2]), (HALF, vec![1])]),
        // A space in place of a `V` shows nothing: its stroke is over no other, and has no object.
        (blank, &[20, 74], vec![(1.0, vec![]), (QUARTER, vec![0, 1])]),
        // Over the first stroke, the opaque one would cover the fill of the glyph after it too.
        (one(&["H", "O", "H"], touching), touching, vec![(1.0, vec![1]), (HALF, vec![0, 2])]),
        (one(&["H", "O", "P"], touching), touching, vec![(1.0, vec![1]), (HALF, vec![0]), (1.0, vec![2])]),
        (one(&["H", "O", "H"], last_apart), last_apart, vec![(1.0, vec![]), (HALF, vec![0, 2]), (1.0, vec![1])]),
        (spans(["H", "O", "H"]), apart, vec![(1.0, vec![1]), (HALF, vec![0, 2])]),
        // Strokes at one opacity that touch share a layer, as other type at one opacity does.
        (one(&["H", "I", "O"], touching), touching, vec![(1.0, vec![]), (HALF, vec![0, 1]), (1.0, vec![2])]),
        (one(&["H", "Q", "H", "Q", "H", "Q", "H", "Q", "E"], &nine), &nine, turns),
        // An `A` in place of an `i` reaches the glyph after it, which the `i` doesn't: over the first
        // stroke, the opaque one would cover that glyph's fill.
        (first.clone() + &span("O", 68, "A"), &[20, 53, 68], vec![(1.0, vec![1, 2]), (HALF, vec![0])]),
        // Set far from that glyph, it is an object over the first stroke, as a drawn `A` is.
        (first + &span("H", 160, "A"), &[20, 53, 160], vec![(1.0, vec![]), (HALF, vec![0, 2]), (1.0, vec![1])]),
        // See-through strokes of such letters touch too.
        (all_wider, boxes_touch, vec![(1.0, vec![]), (QUARTER, vec![0]), (HALF, vec![1]), (QUARTER, vec![2])]),
    ];
    for (shown, places, want) in cases {
        let content = format!("1 j BT 2 Tr /F1 48 Tf {shown} 0 Tr ET");
        // `I` and `P` stroke as `H` and `O` do in another width.
        let graphics = "/Q << /CA 0.25 /LW 3 /TK false >> /H << /CA 0.5 /LW 3 /TK false >> /I << /CA 0.5 /LW 2 /TK false >> \
                        /O << /CA 1 /LW 3 /TK false >> /P << /CA 1 /LW 2 /TK false >> /E << /CA 0.125 /LW 3 /TK false >>";
        assert_eq!(letters_stroked(&with_states(graphics, &content), places), want, "{content}");
    }
}

/// Overlapping letters of a span with opaque fills and see-through strokes stay type with their
/// replacement text when text knockout is off, and a warning tells that their strokes are over all their
/// fills. They come in as outlines when a fill is see-through too, and when a stroke stays on the line
/// because the strokes have more than eight opacities. A span or a letter after a span that its stroke
/// reaches is type of its own over it, as in the file, with no warning.
#[test]
fn overlapping_spans_whose_strokes_alone_are_see_through_stay_type_with_a_warning() {
    let letter = |x: usize| format!("1 0 0 1 {x} 80 Tm (A) Tj ");
    let span = |text: &str, shown: &str| format!("/Span << /ActualText ({text}) >> BDC {shown}EMC ");
    let ten: String = (1..=10).map(|i| format!("/G{i} gs {}", letter(5 + 15 * i))).collect();
    let states: String = (1..=10).map(|i| format!("/G{i} << /CA 0.{i:02} /TK false >> ")).collect();
    let (touching, apart) = (letter(20) + &letter(35), letter(20) + &letter(90));
    let (two, beside) = (span("A", &letter(20)) + &span("A", &letter(35)), span("A", &letter(20)) + &letter(35));
    let strokes = "/G << /ca 1 /CA 0.5 /TK false >>";
    let see_through = "/G << /ca 0.5 /CA 0.25 /TK false >>";
    for (states, shown, stays, warning) in [
        (strokes, format!("/G gs {}", span("AA", &touching)), true, Some("replacement text")),
        (strokes, format!("/G gs {}", span("AA", &apart)), true, None),
        (strokes, format!("/G gs {two}"), true, None),
        (strokes, format!("/G gs {beside}"), true, None),
        (see_through, format!("/G gs {two}"), true, None),
        (see_through, format!("/G gs {}", span("AA", &touching)), false, Some(OVERLAPPING_GLYPHS_NOTE)),
        (states.as_str(), span(&"A".repeat(10), &ten), false, Some(OVERLAPPING_GLYPHS_NOTE)),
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

/// With text knockout on, a glyph covers the strokes of the earlier ones of its text object. The type of a
/// span whose strokes come off its line stays type, and a warning tells that they are over its fills when
/// one is over a later letter, also where one operator shows both letters, which the file fills and
/// strokes one at a time. There is none for letters apart, for a stroke over an earlier letter only, for
/// strokes at the opacity of the fills, and for letters of two spans, whose second one starts a line over
/// the stroke.
#[test]
fn strokes_over_later_letters_of_their_text_object_are_told_with_a_warning() {
    let show = |mode: u8, x: usize| format!("{mode} Tr 1 0 0 1 {x} 80 Tm (A) Tj ");
    let span = |text: &str, shown: &str| format!("/Span << /ActualText ({text}) >> BDC {shown}EMC ");
    let touching = span("AA", &(show(2, 20) + &show(2, 35)));
    let one_operator = |kern: i32| span("AA", &format!("2 Tr 1 0 0 1 20 80 Tm [(A) {kern} (A)] TJ "));
    let see_through = "/ca 1 /CA 0.5";
    for (state, shown, told) in [
        (see_through, touching.clone(), true),
        (see_through, one_operator(300), true),
        (see_through, one_operator(-300), false),
        ("/ca 0.5 /CA 0.25", touching.clone(), true),
        ("/ca 0.5 /CA 1", touching.clone(), true),
        (see_through, span("AA", &(show(2, 20) + &show(2, 90))), false),
        (see_through, span("AA", &(show(0, 20) + &show(2, 35))), false),
        ("/ca 0.5 /CA 0.5", touching, false),
        (see_through, span("A", &show(2, 20)) + &span("A", &show(2, 35)), false),
    ] {
        let report = report_with_states(&format!("/G << {state} >>"), &format!("1 j /G gs BT /F1 48 Tf {shown} 0 Tr ET"));
        assert_eq!(outlines(&report.document).len(), 0, "{state} {shown}: {:?}", report.warnings);
        let letters: usize = type_looks(&report.document).iter().map(|(text, ..)| text.matches('A').count()).sum();
        assert!(letters > 1, "{state} {shown}: {letters}");
        let warnings = report.warnings.iter().filter(|w| w.contains("replacement text")).count();
        assert_eq!(warnings, usize::from(told), "{state} {shown}: {:?}", report.warnings);
    }
}

/// The strokes of the spans on a line come off it in at most eight opacities, each an object with the
/// text it goes over. Those of further opacities stay on the characters of the filled line.
#[test]
fn the_strokes_of_one_line_come_off_it_in_a_bounded_number_of_opacities() {
    let states: String = (1..=10).map(|i| format!("/G{i} << /CA 0.{i:02} >> ")).collect();
    let spans: String = (1..=10).map(|i| format!("/G{i} gs /Span << /ActualText (A) >> BDC (A) Tj EMC ")).collect();
    // Letter spacing keeps each stroke clear of the next span.
    let content = format!("BT 2 Tr 1 w 2 Tc /F1 20 Tf 20 80 Td {spans} 0 Tr ET");
    let mut stroked = vec![];
    with_states(&states, &content).walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let strokes = t.runs.iter().filter(|r| r.style.has_stroke()).map(|r| r.text.len()).sum::<usize>();
            stroked.push((t.plain_text(), strokes));
        }
    });
    let mut want = vec![("A".repeat(10), 2)];
    want.extend(std::iter::repeat_n(("A".to_string(), 1), 8));
    assert_eq!(stroked, want, "{content}");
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
    crate::import_lines::rebuild(&mut nodes, &facts, &Default::default(), &Default::default(), &mut || Some(d.alloc_id()));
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
    for (y, clipped) in [(20.0, false), (5.5, false), (0.5, true), (-1.0, true)] {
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

#[test]
fn opaque_strokes_on_slanted_type_keep_the_file_pen() {
    use vectorcraft_testkit::raster::{assert_similar, render_artboard};
    for mode in [1, 2] {
        let content = format!("0 0 1 RG 1 0 0 rg 4 w BT /F1 40 Tf {mode} Tr 1 0 0.6 1 10 30 Tm (A) Tj ET");
        let bytes = crate::tests::reader_compat::text_pdf_with("/ca 1 /CA 1", &content);
        let read = |text_as| import_with_report(&bytes, &ImportOptions { text_as, ..Default::default() }).unwrap().document;
        let (typed, outlined) = (read(TextAs::Text), read(TextAs::Outlines));
        let looks = type_looks(&typed);
        assert_eq!(looks.len(), 1, "rendering mode {mode}");
        assert_eq!(looks[0].2, (mode == 2, false), "the stroke is no longer on the characters");
        assert_eq!(looks[0].3, [("stroke", 1.0)]);
        let (typed, outlined) = (render_artboard(&typed), render_artboard(&outlined));
        assert!(outlined.ink() > 100, "the type is drawn");
        assert_similar(&typed, &outlined, 4.0, 0.005);
    }
}

#[test]
fn a_shifted_glyph_keeps_the_same_round_stroke_on_slanted_type() {
    use vectorcraft_testkit::raster::{assert_similar, render_artboard};
    let content = "0 0 1 RG 1 0 0 rg 3 w BT /F1 28 Tf 2 Tr 1 0 0.6 1 10 25 Tm [(A) -250] TJ 4 Ts (A) Tj ET";
    // The outlines keep the file's widths and type takes the font's, so both have to be the same here.
    let bytes = crate::tests::reader_compat::text_pdf_with_widths("/ca 1 /CA 1", [690, 654, 730], content);
    let read = |text_as| import_with_report(&bytes, &ImportOptions { text_as, ..Default::default() }).unwrap().document;
    let (typed, outlined) = (read(TextAs::Text), read(TextAs::Outlines));
    let looks = type_looks(&typed);
    assert_eq!(looks.len(), 1);
    assert_eq!(looks[0].3, [("stroke", 1.0)]);
    assert_similar(&render_artboard(&typed), &render_artboard(&outlined), 4.0, 0.005);
}

/// A see-through fill under an opaque stroke over an opaque word: with text knockout on, both replace the word
/// in a knockout group. With it off, one object draws both over the word, which shows through the fill.
#[test]
fn a_stroke_stays_with_the_fill_of_its_show_over_an_earlier_opaque_word() {
    use vectorcraft_testkit::raster::{assert_similar, render_artboard};
    const HALF: f32 = 128.0 / 255.0;
    let content = "1 0 0 rg 0 0 1 RG 4 w BT /F1 40 Tf 0 Tr 1 0 0 1 10 30 Tm (A) Tj /G gs 0 1 0 rg 2 Tr 1 0 0 1 10 30 Tm (A) Tj ET";
    let word = fill_and_stroke("A", 1.0, 1.0)[0].clone();
    for (knockout, later, groups) in
        [(true, fill_and_stroke("A", HALF, 1.0).to_vec(), vec![vec!["type"; 3]]), (false, vec![own_paint("A", HALF, 1.0)], vec![])]
    {
        let bytes = crate::tests::reader_compat::text_pdf_with(&format!("/ca 0.5 /CA 1 /TK {knockout}"), content);
        let read = |text_as| import_with_report(&bytes, &ImportOptions { text_as, ..Default::default() }).unwrap().document;
        let (typed, outlined) = (read(TextAs::Text), read(TextAs::Outlines));
        assert_eq!(type_looks(&typed), [vec![word.clone()], later].concat(), "text knockout: {knockout}");
        assert_eq!(knocked_out(&typed), groups, "text knockout: {knockout}");
        let (typed, outlined) = (render_artboard(&typed), render_artboard(&outlined));
        assert!(outlined.ink() > 100, "the type is drawn");
        assert_similar(&typed, &outlined, 4.0, 0.005);
    }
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

/// An operator that fills and strokes more glyphs than strokes are held ([`MAX_HELD`]), and then the
/// same glyphs at the same places again, strokes each copy.
#[test]
fn a_long_stroke_pass_over_glyphs_drawn_twice_strokes_both_copies() {
    // Helvetica's A and B are 667 units wide each: 4,097 of them back to where the first one starts.
    let word = format!("A{}", "B".repeat(4096));
    let content = format!("BT 2 Tr /F1 2 Tf 20 80 Td [({word}) {} ({word})] TJ 0 Tr ET", 667 * 4097);
    let runs = type_runs(&content).concat();
    let letters = |both: bool| runs.iter().filter(|(_, fill, stroke)| (*fill && *stroke) == both).map(|run| run.0.len()).sum::<usize>();
    assert_eq!((letters(true), letters(false)), (2 * 4097, 0));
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

/// So does one with nothing drawn between them: its strokes go over the glyphs that their own operator
/// filled, not over the ones filled before at the same places.
#[test]
fn type_filled_and_stroked_over_a_finished_glyph_with_nothing_between_is_filled_and_stroked() {
    let types = type_runs(&dense_then_title("{title}", 70, 1, ""));
    let title = |stroked: bool| vec![("Title".to_string(), true, stroked)];
    assert_eq!((types.len(), types.first(), types.last()), (72, Some(&title(false)), Some(&title(true))));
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
