use super::super::Clipboard;
use super::{Requirement, from_objects, requirement};
use craft_geom::{Affine, Point, Rect, shapes};
use craft_objects::model::{
    Anchor, CharAttrs, Colour, ColourSpace, Feature, Font, FontId, Frame, Generator, Node as CoNode, NodeId as CoId, NodeKind as CoKind,
    Paint as CoPaint, Paragraph, Run, Solid, Story, StoryId, SubPath, Text,
};
use craft_objects::{Limits, Payload, bundle};
use serde_json::json;
use vectorcraft_doc::{CharStyle, NodeKind, TextKind};

#[test]
fn requirement_recognizes_the_clipboard_writers_names() {
    assert_eq!(requirement("vectorcraft_effects"), Some(Requirement::Effects));
    assert_eq!(requirement("outer_glow"), None);
}

/// The area type "Ink" in `font` with the attributes `attrs`, as it is pasted.
fn pasted_ink(font: Font, attrs: CharAttrs) -> Clipboard {
    let mut payload = Payload::new(Generator { app: "Test".into(), version: "1".into() });
    payload.fonts = vec![font];
    payload.stories =
        vec![Story { text: "Ink".into(), paragraphs: vec![Paragraph::default()], runs: vec![Run::new(3, attrs)], frames: vec![CoId(1)] }];
    let corners = [(0.0, 0.0), (80.0, 0.0), (80.0, 40.0), (0.0, 40.0)];
    let path = vec![SubPath::new(corners.iter().map(|&(x, y)| Anchor::corner(Point::new(x, y))).collect(), true)];
    payload.nodes = vec![CoNode::new(CoId(1), CoKind::Text(Text::new(StoryId(0), Frame::Area { path })))];
    let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
    from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap()).0
}

/// A character stroke's weight pastes within the range the style commands take.
#[test]
fn a_pasted_character_strokes_weight_is_kept_in_range() {
    let max = vectorcraft_doc::MAX_COORD;
    for (weight, want) in [(2.0, 2.0), (2.0 * max, max), (-3.0, 0.0)] {
        let mut attrs = CharAttrs::new(FontId(0), 12.0);
        attrs.stroke_width = weight;
        let clip = pasted_ink(Font::new(CharStyle::default().font_family, "Regular"), attrs);
        let mut styles = vec![];
        for n in &clip.nodes {
            n.walk(&mut |c| {
                if let NodeKind::Text(t) = &c.kind {
                    styles.extend(t.runs.iter().map(|r| r.style.clone()));
                }
            });
        }
        let [style] = &styles[..] else { panic!("one run: {styles:?}") };
        assert_eq!(style.stroke_width, want);
        assert_eq!(style.check_ranges(|key| key == "stroke_width"), Ok(()), "{weight}");
    }
}

/// Type pasted in an installed font that a composite font of the document hides names the installed font by
/// another spelling, and the reply reports the new name.
#[test]
fn pasted_type_names_a_font_that_a_composite_font_hides_by_another_spelling() {
    const NAME: &str = "CF Payload";
    const POSTSCRIPT: &str = "CFPayload";
    let db = vectorcraft_text::FontDb::global();
    db.add_font(vectorcraft_text::test_fonts::named_copy(true, (NAME, "Regular", "1.0", POSTSCRIPT)).unwrap());
    let mut doc = vectorcraft_doc::Document::new(200.0, 200.0);
    doc.composite_fonts.push(vectorcraft_doc::CompositeFont::new(NAME, "Source Sans 3", "Regular"));
    let mut s = crate::Session::new();
    s.add_document(doc, None);
    let mut font = Font::new(NAME, "Regular");
    font.postscript_name = Some(POSTSCRIPT.into());
    s.clipboard = pasted_ink(font, CharAttrs::new(FontId(0), 12.0));
    let reply = s.execute("edit.paste", &json!({})).unwrap();
    let id = vectorcraft_doc::NodeId(reply["ids"][0].as_u64().unwrap());
    let NodeKind::Text(t) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("not type") };
    assert_eq!(t.runs[0].style.font_family, POSTSCRIPT);
    assert_eq!(reply["renamed"], json!([{"kind": "compositeFont", "from": NAME, "to": POSTSCRIPT}]), "{reply}");
}

/// A frame of two 40 pt columns, a one-line paragraph, then an inline table `height` high,
/// pasted: the bounds of the table's cells.
fn inline_table_in_columns(height: f64) -> Rect {
    use craft_objects::model::{CellFormat, CellFormatId, Table, TableRow};
    let text = "Heading\n\u{FFFC}";
    let mut payload = Payload::new(Generator { app: "Test".into(), version: "1".into() });
    payload.fonts = vec![Font::new(CharStyle::default().font_family, "Regular")];
    let anchor = Paragraph { table: Some(CoId(5)), ..Paragraph::default() };
    payload.stories = vec![Story {
        text: text.into(),
        paragraphs: vec![Paragraph::default(), anchor],
        runs: vec![Run::new(text.len(), CharAttrs::new(FontId(0), 12.0))],
        frames: vec![CoId(1)],
    }];
    let mut table = Table::new(vec![80.0], vec![TableRow::new(height)]);
    let black = Colour { space: ColourSpace::Gray, components: vec![0.0], profile: None, spot: None };
    table.formats =
        vec![CellFormat { fills: vec![CoPaint::Solid(Solid { colour: black, opacity: 1.0, swatch: None, tint: None })], ..CellFormat::default() }];
    if let Some(cell) = table.cell_mut(0, 0) {
        cell.format = Some(CellFormatId(0));
    }
    let mut node = CoNode::new(CoId(5), CoKind::Table(table));
    node.name = "Table".into();
    payload.inline_tables.push(node);
    let path = SubPath::from_geom(&shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 40.0)));
    let mut frame = Text::new(StoryId(0), Frame::Area { path });
    (frame.columns, frame.gutter) = (std::num::NonZeroU32::new(2).unwrap(), 10.0);
    let mut n = CoNode::new(CoId(1), CoKind::Text(frame));
    n.transform = Some(Affine::translate((100.0, 300.0)));
    payload.nodes = vec![n];
    let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
    let (clip, _) = from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap());
    let mut bounds = None;
    for n in &clip.nodes {
        n.walk(&mut |c| {
            if c.name.as_deref() == Some("Table") {
                bounds = c.geometric_bounds();
            }
        });
    }
    bounds.expect("the table pastes as a group named after it")
}

/// An inline table goes in the column its paragraph ends in, below that paragraph, and whole to
/// the top of the next column when the room left there is too short for it.
#[test]
fn an_inline_table_goes_to_the_next_column_when_it_does_not_fit() {
    let fits = inline_table_in_columns(10.0);
    assert!((fits.x0 - 100.0).abs() < 1e-6 && fits.y0 > 305.0 && fits.y1 <= 340.0, "{fits:?}");
    let moved = inline_table_in_columns(30.0);
    assert!((moved.x0 - 205.0).abs() < 1e-6 && (moved.y0 - 300.0).abs() < 1e-6, "{moved:?}");
}

/// A table cell like DesignCraft's tightest (a 16.5 pt row, insets 4 at the top and bottom and 6
/// at the sides, 8.5 pt text on 11 pt leading) pastes as type that shows its line where the
/// cell's insets put it. Its exploded frame has no bottom inset, so the frame's inset is 0 and
/// its other sides move in by their insets.
#[test]
fn a_tight_table_cell_pastes_with_its_text_shown_at_its_insets() {
    use craft_objects::model::{CellFormat, CellFormatId, Insets, Leading, Table, TableRow};
    let text = "Ink Plum";
    let mut payload = Payload::new(Generator { app: "Test".into(), version: "1".into() });
    payload.fonts = vec![Font::new(CharStyle::default().font_family, "Regular")];
    let attrs = CharAttrs { leading: Leading::Points(11.0), ..CharAttrs::new(FontId(0), 8.5) };
    payload.stories =
        vec![Story { text: text.into(), paragraphs: vec![Paragraph::default()], runs: vec![Run::new(text.len(), attrs)], frames: vec![] }];
    let mut table = Table::new(vec![80.0], vec![TableRow::new(16.5)]);
    table.formats = vec![CellFormat { insets: Insets { top: 4.0, right: 6.0, bottom: 4.0, left: 6.0 }, ..CellFormat::default() }];
    if let Some(cell) = table.cell_mut(0, 0) {
        (cell.format, cell.story) = (Some(CellFormatId(0)), Some(StoryId(0)));
    }
    payload.nodes = vec![CoNode::new(CoId(1), CoKind::Table(table))];
    let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
    let (clip, report) = from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap());
    assert!(!report.dropped().contains(&Feature::TextInsets), "{:?}", report.dropped());
    let mut texts = vec![];
    for n in &clip.nodes {
        n.walk(&mut |c| {
            if let NodeKind::Text(t) = &c.kind {
                texts.push((**t).clone());
            }
        });
    }
    let [t] = texts.as_slice() else { panic!("one cell's type: {texts:?}") };
    assert_eq!(t.plain_text(), text);
    assert!(t.area.inset.abs() < 1e-9, "{}", t.area.inset);
    let TextKind::Area { frame } = &t.kind else { panic!("area type: {:?}", t.kind) };
    let bounds = frame.bounds().unwrap();
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(near(bounds.x0, 6.0) && near(bounds.x1, 74.0) && near(bounds.y0, 4.0) && near(bounds.y1, 16.5), "{bounds:?}");
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    assert!(!layout.overflow && layout.lines.len() == 1, "overset: {} lines, overflow {}", layout.lines.len(), layout.overflow);
}

/// An area frame of `corners` (closed, straight) with `insets`, pasted: its frame's bounds, its
/// inset and whether the insets were reported as dropped.
fn pasted_area_frame(corners: &[(f64, f64)], insets: craft_objects::model::Insets) -> (Rect, f64, bool) {
    let text = "Ink";
    let mut payload = Payload::new(Generator { app: "Test".into(), version: "1".into() });
    payload.fonts = vec![Font::new(CharStyle::default().font_family, "Regular")];
    payload.stories = vec![Story {
        text: text.into(),
        paragraphs: vec![Paragraph::default()],
        runs: vec![Run::new(text.len(), CharAttrs::new(FontId(0), 12.0))],
        frames: vec![CoId(1)],
    }];
    let path = vec![SubPath::new(corners.iter().map(|&(x, y)| Anchor::corner(Point::new(x, y))).collect(), true)];
    let mut frame = Text::new(StoryId(0), Frame::Area { path });
    frame.insets = insets;
    payload.nodes = vec![CoNode::new(CoId(1), CoKind::Text(frame))];
    let bytes = bundle::encode(&payload, &Limits::DEFAULT).unwrap();
    let (clip, report) = from_objects(bundle::decode(&bytes, &Limits::DEFAULT).unwrap());
    let mut found = None;
    for n in &clip.nodes {
        n.walk(&mut |c| {
            if let NodeKind::Text(t) = &c.kind
                && let TextKind::Area { frame } = &t.kind
            {
                found = Some((frame.bounds().unwrap(), t.area.inset));
            }
        });
    }
    let (bounds, inset) = found.expect("one area type");
    (bounds, inset, report.dropped().contains(&Feature::TextInsets))
}

/// Unequal insets move only a true rectangle's sides, and only when the smallest is not
/// negative: a negative inset, or a path that retraces its sides, keeps its frame and the top
/// inset and reports the rest.
#[test]
fn unequal_insets_keep_the_frame_unless_it_is_a_rectangle_with_no_negative_inset() {
    use craft_objects::model::Insets;
    let rect = [(0.0, 0.0), (80.0, 0.0), (80.0, 40.0), (0.0, 40.0)];
    let (bounds, inset, dropped) = pasted_area_frame(&rect, Insets { top: 4.0, right: 6.0, bottom: 2.0, left: 6.0 });
    assert!(!dropped && (inset - 2.0).abs() < 1e-9 && bounds == Rect::new(4.0, 2.0, 76.0, 40.0), "{bounds:?} {inset}");
    let (bounds, inset, dropped) = pasted_area_frame(&rect, Insets { top: 4.0, right: 6.0, bottom: -2.0, left: 6.0 });
    assert!(dropped && (inset - 4.0).abs() < 1e-9 && bounds == Rect::new(0.0, 0.0, 80.0, 40.0), "{bounds:?} {inset}");
    let retraced = [(0.0, 0.0), (80.0, 0.0), (80.0, 40.0), (80.0, 0.0)];
    let (_, inset, dropped) = pasted_area_frame(&retraced, Insets { top: 4.0, right: 6.0, bottom: 2.0, left: 6.0 });
    assert!(dropped && (inset - 4.0).abs() < 1e-9, "{inset}");
}
