//! Points as the marks the drawing shows them with; leaders and multileaders with their arrowheads
//! and text or block; multilines with their cuts, caps, joints and fill; helixes.

use std::sync::Arc;

use craft_geom::{FillRule, Point, Rect};
use kurbo::{BezPath, PathEl, Shape};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Document, Justify, LineCap, Node, NodeKind, Unit};

use super::*;

type Tags = Vec<(i32, &'static str)>;
/// Tags whose values are made in the test.
type OwnedTags = Vec<(i32, String)>;

/// The parts of a drawing, each a run of `(code, value)` pairs.
#[derive(Default)]
struct Parts {
    header: Tags,
    tables: Tags,
    blocks: Tags,
    entities: Tags,
    objects: Tags,
}

impl Parts {
    fn entities(e: &[(i32, &'static str)]) -> Self {
        Self { entities: e.to_vec(), ..Self::default() }
    }

    fn open(self) -> Imported {
        self.open_layout(None)
    }

    fn open_layout(self, layout: Option<&str>) -> Imported {
        self.open_with(ImportOptions { layout: layout.map(str::to_string), ..ImportOptions::default() })
    }

    fn open_with(self, options: ImportOptions) -> Imported {
        let sections =
            [("HEADER", self.header), ("TABLES", self.tables), ("BLOCKS", self.blocks), ("ENTITIES", self.entities), ("OBJECTS", self.objects)];
        let mut s = String::new();
        for (name, tags) in sections {
            s.push_str(&format!("  0\nSECTION\n  2\n{name}\n"));
            for (code, value) in tags {
                s.push_str(&format!("{code:>3}\n{value}\n"));
            }
            s.push_str("  0\nENDSEC\n");
        }
        s.push_str("  0\nEOF\n");
        // Points at 1:1, not centred: drawing (x, y) lands at document (x, artboard height − y).
        let o = ImportOptions { unit: Some(Unit::Points), scale: Some(1.0), center: false, ..options };
        // A leader looks up texts and styles anywhere in the drawing, however it is read.
        if s.contains("\nLEADER\n") { super::tests_parts::alike(s.as_bytes(), &o) } else { import(s.as_bytes(), &o).unwrap() }
    }
}

/// The objects of the only layer.
fn art(doc: &Document) -> Vec<Arc<Node>> {
    let [layer] = &doc.layers[..] else { panic!("{} layers", doc.layers.len()) };
    layer.children().unwrap().clone()
}

/// The parts of the drawing's one entity, drawn as one group.
fn parts(doc: &Document) -> Vec<Arc<Node>> {
    let art = art(doc);
    let [group] = &art[..] else { panic!("{} objects", art.len()) };
    let NodeKind::Group { children, .. } = &group.kind else { panic!("not a group: {:?}", group.kind) };
    children.clone()
}

/// `n`'s bounds in drawing coordinates.
fn extent(doc: &Document, n: &Node) -> Rect {
    let (r, h) = (n.geometric_bounds().unwrap(), doc.artboards[0].rect.height());
    Rect::new(r.x0, h - r.y1, r.x1, h - r.y0)
}

fn near(a: Rect, b: Rect) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(a, b)| (a - b).abs() < 1e-2)
}

#[track_caller]
fn assert_extent(doc: &Document, n: &Node, x: (f64, f64), y: (f64, f64)) {
    let (got, want) = (extent(doc, n), Rect::new(x.0, y.0, x.1, y.1));
    assert!(near(got, want), "{got:?}, not {want:?}");
}

fn rgb(p: Option<&Paint>) -> [u8; 4] {
    match p {
        Some(Paint::Solid { color, .. }) => color.to_rgba8(1.0),
        other => panic!("not a solid paint: {other:?}"),
    }
}

fn stroke(n: &Node) -> [u8; 4] {
    rgb(n.appearance.stroke().map(|s| &s.paint))
}

fn fill(n: &Node) -> [u8; 4] {
    rgb(n.appearance.fill().map(|f| &f.paint))
}

fn elements(n: &Node) -> Vec<PathEl> {
    match &n.kind {
        NodeKind::Path { path, .. } => path.to_bezpath().elements().to_vec(),
        NodeKind::Compound { children, .. } => children.iter().flat_map(|c| elements(c)).collect(),
        other => panic!("not a path: {other:?}"),
    }
}

fn warned(r: &Imported, what: &str) -> bool {
    r.warnings.iter().any(|w| w.contains(what))
}

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

// ---------- points ----------

/// A line, then a point at (50, 60) turned `angle` degrees, in point mode `mode` at `size`.
fn point_drawing(mode: &'static str, size: &'static str, angle: &'static str) -> Parts {
    let mut p = Parts::entities(&[(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "100"), (21, "100")]);
    p.entities.extend([(0, "POINT"), (8, "0"), (62, "1"), (10, "50"), (20, "60"), (50, angle)]);
    p.header = vec![(9, "$PDMODE"), (70, mode), (9, "$PDSIZE"), (40, size)];
    p
}

#[test]
fn points_show_the_mark_of_the_drawings_point_mode() {
    for (mode, angle, x, y) in [
        ("2", "0", (46.0, 54.0), (56.0, 64.0)),
        ("3", "0", (46.0, 54.0), (56.0, 64.0)),
        // The tick runs up from the point; the angle turns it clockwise.
        ("4", "0", (50.0, 50.0), (60.0, 62.0)),
        ("4", "90", (50.0, 52.0), (60.0, 60.0)),
        // Frames: a circle, a square, and a plus reaching past its circle.
        ("33", "0", (48.0, 52.0), (58.0, 62.0)),
        ("65", "0", (48.0, 52.0), (58.0, 62.0)),
        ("34", "0", (46.0, 54.0), (56.0, 64.0)),
        // A dot in both frames.
        ("96", "0", (48.0, 52.0), (58.0, 62.0)),
    ] {
        let r = point_drawing(mode, "4", angle).open();
        let art = art(&r.document);
        let [_, mark] = &art[..] else { panic!("mode {mode}: {} objects", art.len()) };
        let got = extent(&r.document, mark);
        assert!(near(got, Rect::new(x.0, y.0, x.1, y.1)), "mode {mode} at {angle}: {got:?}");
        assert!(r.warnings.is_empty(), "mode {mode}: {:?}", r.warnings);
        assert_eq!(matches!(mark.kind, NodeKind::Group { .. }), mode == "96", "only the dot is an object of its own");
    }
}

#[test]
fn points_are_dots_unless_the_drawing_says_otherwise() {
    let plain = Parts::entities(&[(0, "POINT"), (8, "0"), (62, "1"), (10, "50"), (20, "60")]).open();
    let art_of_plain = art(&plain.document);
    let [dot] = &art_of_plain[..] else { panic!("{} objects", art_of_plain.len()) };
    assert_eq!(elements(dot).len(), 2, "a line of no length");
    assert_eq!(dot.appearance.stroke().unwrap().cap, LineCap::Round, "which a round cap shows");
    assert_eq!(stroke(dot), RED);
    assert_extent(&plain.document, dot, (50.0, 50.0), (60.0, 60.0));
    assert!(plain.warnings.is_empty(), "{:?}", plain.warnings);
    // Mode 1 shows nothing.
    let hidden = point_drawing("1", "4", "0").open();
    assert_eq!(art(&hidden.document).len(), 1);
    assert!(hidden.warnings.is_empty(), "{:?}", hidden.warnings);
}

#[test]
fn point_sizes_of_zero_or_less_follow_the_view() {
    let view = [(0, "TABLE"), (2, "VPORT"), (0, "VPORT"), (2, "*Active"), (12, "0"), (22, "0"), (40, "200"), (0, "ENDTAB")];
    for (size, reach) in [("0", 10.0), ("-20", 40.0)] {
        let mut p = point_drawing("2", size, "0");
        p.tables = view.to_vec();
        let r = p.open();
        assert_extent(&r.document, &art(&r.document)[1], (50.0 - reach, 50.0 + reach), (60.0 - reach, 60.0 + reach));
    }
    // A drawing that stores no view shows dots, and says so.
    let r = point_drawing("2", "0", "0").open();
    assert_eq!(elements(&art(&r.document)[1]).len(), 2);
    assert!(warned(&r, "point marks"), "{:?}", r.warnings);
    // So does a paper layout, whose view is not the model's; a size in units stays.
    for (size, width) in [("0", 0.0), ("4", 8.0)] {
        let mut p = point_drawing("2", size, "0");
        p.entities = vec![(0, "POINT"), (8, "0"), (67, "1"), (10, "50"), (20, "60")];
        p.tables = view.to_vec();
        p.tables.extend([(0, "TABLE"), (2, "BLOCK_RECORD"), (0, "BLOCK_RECORD"), (5, "A"), (2, "*Paper_Space"), (0, "ENDTAB")]);
        p.objects = vec![(0, "LAYOUT"), (100, "AcDbLayout"), (1, "Sheet"), (330, "A")];
        let r = p.open_layout(Some("Sheet"));
        assert!((extent(&r.document, &art_only(&r.document)).width() - width).abs() < 1e-9, "size {size}");
        assert_eq!(warned(&r, "point marks"), size == "0", "{:?}", r.warnings);
        // And so does a block, which is placed at any scale.
        let mut p = point_drawing("2", size, "0");
        p.entities = vec![(0, "INSERT"), (8, "0"), (2, "Mark"), (10, "0"), (20, "0"), (41, "3"), (42, "3")];
        p.tables = view.to_vec();
        p.blocks = vec![(0, "BLOCK"), (8, "0"), (2, "Mark"), (70, "0"), (10, "0"), (20, "0")];
        p.blocks.extend([(0, "POINT"), (8, "0"), (10, "5"), (20, "5"), (0, "ENDBLK")]);
        let r = p.open();
        assert_eq!(warned(&r, "point marks"), size == "0", "{:?}", r.warnings);
    }
}

#[test]
fn a_dimensions_definition_points_stay_out_of_its_art() {
    let mut p = Parts::entities(&[(0, "DIMENSION"), (8, "0"), (2, "*D1"), (10, "0"), (20, "0"), (70, "0")]);
    p.blocks = vec![(0, "BLOCK"), (8, "0"), (2, "*D1"), (70, "1"), (10, "0"), (20, "0")];
    p.blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "80"), (21, "0")]);
    p.blocks.extend([(0, "POINT"), (8, "Defpoints"), (10, "0"), (20, "-30"), (0, "ENDBLK")]);
    let r = p.open();
    let art = art(&r.document);
    let [line] = &art[..] else { panic!("{} objects", art.len()) };
    assert_extent(&r.document, line, (0.0, 80.0), (0.0, 0.0));
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    // Any other block keeps its points on that layer.
    let mut p = Parts::entities(&[(0, "INSERT"), (8, "0"), (2, "Marks"), (10, "0"), (20, "0")]);
    p.blocks = vec![(0, "BLOCK"), (8, "0"), (2, "Marks"), (70, "0"), (10, "0"), (20, "0")];
    p.blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "80"), (21, "0")]);
    p.blocks.extend([(0, "POINT"), (8, "Defpoints"), (10, "0"), (20, "-30"), (0, "ENDBLK")]);
    let r = p.open();
    let [marks] = &r.document.symbols[..] else { panic!("{} symbols", r.document.symbols.len()) };
    assert_eq!(marks.art.children().map(|c| c.len()), Some(2), "the line and the point's dot");
}

// ---------- leaders ----------

/// A red leader from its tip (0, 0) along (100, 0) to (120, 20).
const LEADER: &[(i32, &str)] =
    &[(0, "LEADER"), (8, "0"), (62, "1"), (3, "Notes"), (10, "0"), (20, "0"), (10, "100"), (20, "0"), (10, "120"), (20, "20")];

/// The extended data overriding dimension variables: pairs of a variable's code and its value.
fn overrides(vars: &[(&'static str, (i32, &'static str))]) -> Tags {
    let mut t = vec![(1001, "ACAD"), (1000, "DSTYLE"), (1002, "{")];
    t.extend(vars.iter().flat_map(|(code, value)| [(1070, *code), *value]));
    t.push((1002, "}"));
    t
}

/// Dimension style `Notes`: arrowheads of 5 and gaps of 2, both at scale 2; text above the line;
/// blue lines.
fn notes_style() -> Tags {
    let mut t = vec![(0, "TABLE"), (2, "DIMSTYLE"), (0, "DIMSTYLE"), (105, "27"), (2, "Notes"), (70, "0")];
    t.extend([(40, "2"), (41, "5"), (147, "2"), (77, "1"), (176, "5"), (0, "ENDTAB")]);
    t
}

#[test]
fn a_leader_is_its_line_and_a_filled_arrowhead() {
    let mut p = Parts::entities(LEADER);
    p.entities.extend(overrides(&[("41", (1040, "12"))]));
    let r = p.open();
    let parts = parts(&r.document);
    let [line, arrow] = &parts[..] else { panic!("{} parts", parts.len()) };
    // The line starts at the back of the arrowhead, 12 long and 4 wide.
    assert_extent(&r.document, line, (12.0, 120.0), (0.0, 20.0));
    assert_extent(&r.document, arrow, (0.0, 12.0), (-2.0, 2.0));
    assert_eq!((stroke(line), fill(arrow)), (RED, RED), "no style sets another color");
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

#[test]
fn a_leader_whose_style_says_by_block_takes_its_stored_color() {
    let by_block = overrides(&[("41", (1040, "12")), ("176", (1070, "0"))]);
    let green = overrides(&[("41", (1040, "12")), ("176", (1070, "3"))]);
    for (stored, vars, want) in [
        (Some("5"), &by_block, BLUE),
        // The style's own color comes first.
        (Some("5"), &green, GREEN),
        // "By block", "by layer" and no color leave the entity's.
        (Some("0"), &by_block, RED),
        (Some("256"), &by_block, RED),
        (None, &by_block, RED),
    ] {
        let mut p = Parts::entities(LEADER);
        p.entities.extend(stored.map(|v| (77, v)));
        p.entities.extend(vars.iter().copied());
        let r = p.open();
        let parts = parts(&r.document);
        let [line, arrow] = &parts[..] else { panic!("{} parts", parts.len()) };
        assert_eq!((stroke(line), fill(arrow)), (want, want), "group 77 is {stored:?}");
    }
}

#[test]
fn a_leader_takes_its_look_and_hook_line_from_its_dimension_style() {
    // With text 30 wide: the hook line runs the gap and the text's width on from the last point.
    for (more, end) in [
        (vec![(73, "0"), (75, "1"), (41, "30")], 154.0),
        (vec![(73, "0"), (75, "1"), (74, "1"), (41, "30")], 120.0),
        (vec![(73, "0"), (75, "0"), (41, "30")], 120.0),
        (vec![(73, "3"), (75, "1"), (41, "30")], 120.0),
    ] {
        let mut p = Parts::entities(LEADER);
        p.entities.extend(more.iter().copied());
        p.tables = notes_style();
        let r = p.open();
        let parts = parts(&r.document);
        let [line, arrow] = &parts[..] else { panic!("{} parts", parts.len()) };
        assert_extent(&r.document, line, (10.0, end), (0.0, 20.0));
        assert_extent(&r.document, arrow, (0.0, 10.0), (-10.0 / 6.0, 10.0 / 6.0));
        assert_eq!((stroke(line), fill(arrow)), (BLUE, BLUE));
        // Group 74 turns the hook line back under the text: to 120 − (2 × 2 + 30).
        let last = elements(line).last().copied();
        let back = more.contains(&(74, "1"));
        let Some(PathEl::LineTo(at)) = last else { panic!("{last:?}") };
        assert!((at.x - if back { 86.0 } else { end }).abs() < 1e-9, "{at:?} with {more:?}");
    }
    // Without the text's width or the text, the line ends at the last point, and the import says so.
    let mut p = Parts::entities(LEADER);
    p.entities.extend([(73, "0"), (75, "1"), (41, "0")]);
    p.tables = notes_style();
    let r = p.open();
    assert_extent(&r.document, &parts(&r.document)[0], (10.0, 120.0), (0.0, 20.0));
    assert!(warned(&r, "gives no width"), "{:?}", r.warnings);
    // Text beside the line (position 0) has no hook line; a box around the text (a gap below 0)
    // keeps the gap's size.
    for (code, value, end) in [("77", (1070, "0"), 120.0), ("147", (1040, "-2"), 154.0)] {
        let mut p = Parts::entities(LEADER);
        p.entities.extend([(73, "0"), (75, "1"), (41, "30")]);
        p.entities.extend(overrides(&[(code, value)]));
        p.tables = notes_style();
        let r = p.open();
        assert_extent(&r.document, &parts(&r.document)[0], (10.0, end), (0.0, 20.0));
    }
}

/// [`LEADER`] in style `Notes`, storing `width` for its text, which is the entity of handle `to`;
/// then multiline text `B7`, with `more`.
fn leader_to_text(to: &'static str, width: &'static str, more: &[(i32, &'static str)]) -> Parts {
    let mut p = Parts::entities(LEADER);
    p.entities.extend([(73, "0"), (75, "1"), (41, width), (340, to)]);
    p.entities.extend([(0, "MTEXT"), (5, "B7"), (8, "0"), (10, "124"), (20, "30"), (40, "7"), (1, "Drill two holes")]);
    p.entities.extend(more.iter().copied());
    p.tables = notes_style();
    p
}

/// Where the line of the drawing's leader ends: its art is a group, its line first.
fn leader_end(doc: &Document) -> f64 {
    let art = art(doc);
    let line = art.iter().find_map(|n| match &n.kind {
        NodeKind::Group { children, .. } => children.first(),
        _ => None,
    });
    extent(doc, line.unwrap()).x1
}

#[test]
fn a_leader_without_the_width_of_its_text_takes_it_from_the_text() {
    // From (120, 20) the line runs the gap (2 × 2) and the width on.
    for (width, more, end) in [
        // The width the text's lines take up, not that of the column they are set in.
        ("0", vec![(41, "80"), (42, "50")], 174.0),
        // The leader's own width comes first.
        ("30", vec![(41, "80"), (42, "50")], 154.0),
    ] {
        let r = leader_to_text("B7", width, &more).open();
        let got = leader_end(&r.document);
        assert!((got - end).abs() < 1e-9, "{got}, not {end}, with {width} and {more:?}");
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    }
    // A leader that points to no text of the drawing, or to one that can't be measured: it shows
    // nothing, holds a tab (which reaches as far at every type size), or is too long.
    let long: &'static str = "x".repeat(5 << 10).leak();
    // Codes that show nothing count too.
    let codes: &'static str = "\\H7;".repeat(5 << 8).leak();
    for (to, height, more) in [
        ("B8", "7", vec![(42, "50")]),
        ("0", "7", vec![(42, "50")]),
        ("B7", "0", vec![]),
        ("B7", "7", vec![(3, "1^I")]),
        ("B7", "7", vec![(3, long)]),
        ("B7", "7", vec![(3, codes)]),
    ] {
        let mut p = leader_to_text(to, "0", &more);
        p.entities.iter_mut().filter(|t| t.0 == 40).for_each(|t| t.1 = height);
        let r = p.open();
        let got = leader_end(&r.document);
        assert!((got - 120.0).abs() < 1e-9, "{got} for {to}");
        assert!(warned(&r, "gives no width"), "{:?}", r.warnings);
    }
}

#[test]
fn a_leader_to_text_that_stores_no_width_is_as_long_as_the_text_comes_in() {
    // In the default font, the font of the text's style and one the text names; two lines count as
    // their longer one. Neither the column nor the groups of an embedded object give the width.
    let style = [(0, "TABLE"), (2, "STYLE"), (0, "STYLE"), (2, "Mono"), (1001, "ACAD"), (1000, "JetBrains Mono"), (0, "ENDTAB")];
    let plain = vec![(41, "500"), (42, "0"), (101, "Embedded Object"), (42, "50")];
    let widths = [plain, vec![(3, "Hole\\P")], vec![(7, "Mono")], vec![(3, "\\fJetBrains Mono;")]].map(|more| {
        let mut p = leader_to_text("B7", "0", &more);
        p.tables.extend(style);
        let r = p.open();
        let art = art(&r.document);
        let text = art.iter().find_map(|n| match &n.kind {
            NodeKind::Text(t) => Some(t),
            _ => None,
        });
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text.unwrap());
        // The text comes in at one point per drawing unit.
        let width = layout.lines.iter().map(|l| l.x1 - l.x0).fold(0.0, f64::max);
        let got = leader_end(&r.document);
        assert!((got - (124.0 + width)).abs() < 1e-3, "{got}, not {}, with {more:?}", 124.0 + width);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        width
    });
    let [plain, two_lines, styled, named] = widths;
    assert!(plain > 7.0 && (plain - two_lines).abs() < 1e-3, "{widths:?}");
    assert!((styled - plain).abs() > 1.0 && (styled - named).abs() < 1e-3, "the fonts differ in width: {widths:?}");
}

#[test]
fn a_leader_in_a_block_takes_the_width_of_the_text_in_the_block() {
    let mut p = leader_to_text("B7", "0", &[(42, "50")]);
    p.blocks = vec![(0, "BLOCK"), (8, "0"), (2, "Note"), (70, "0"), (10, "0"), (20, "0")];
    p.blocks.append(&mut p.entities);
    p.blocks.push((0, "ENDBLK"));
    p.entities = vec![(0, "INSERT"), (8, "0"), (2, "Note"), (10, "0"), (20, "0")];
    let r = p.open();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let [note] = &r.document.symbols[..] else { panic!("{} symbols", r.document.symbols.len()) };
    let leader = &note.art.children().unwrap()[0];
    let line = leader.children().unwrap()[0].geometric_bounds().unwrap();
    assert!((line.x1 - 174.0).abs() < 1e-9, "{line:?}");
}

#[test]
fn a_spline_leaders_hook_line_is_straight() {
    let mut p = Parts::entities(LEADER);
    p.entities.extend([(72, "1"), (73, "0"), (75, "1"), (41, "30")]);
    p.tables = notes_style();
    let r = p.open();
    let els = elements(&parts(&r.document)[0]);
    let [.., PathEl::CurveTo(_, _, corner), PathEl::LineTo(end)] = els[..] else { panic!("{els:?}") };
    assert!((corner.x - 120.0).abs() < 1e-9 && (end.x - 154.0).abs() < 1e-9 && corner.y == end.y, "{els:?}");
}

#[test]
fn an_arrowhead_longer_than_half_the_first_segment_is_not_drawn() {
    // The first segment is 100 long.
    for (size, parts_drawn) in [("50", 2), ("51", 1)] {
        let mut p = Parts::entities(LEADER);
        p.entities.extend(overrides(&[("41", (1040, size))]));
        let r = p.open();
        let NodeKind::Group { .. } = &art(&r.document)[0].kind else {
            assert_eq!(parts_drawn, 1, "size {size}");
            assert_extent(&r.document, &art_only(&r.document), (0.0, 120.0), (0.0, 20.0));
            continue;
        };
        assert_eq!(parts(&r.document).len(), parts_drawn, "size {size}");
    }
}

#[test]
fn variables_a_dimension_style_leaves_out_do_not_depend_on_the_drawings_units() {
    let mut p = Parts::entities(LEADER);
    p.header = vec![(9, "$MEASUREMENT"), (70, "1")];
    p.tables = vec![(0, "TABLE"), (2, "DIMSTYLE"), (0, "DIMSTYLE"), (105, "27"), (2, "Notes"), (70, "0"), (0, "ENDTAB")];
    let r = p.open();
    let arrow = extent(&r.document, &parts(&r.document)[1]);
    assert!((arrow.width() - 0.18).abs() < 1e-9, "{arrow:?}");
}

#[test]
fn a_leader_without_an_arrowhead_keeps_its_whole_path() {
    let mut p = Parts::entities(LEADER);
    p.entities.extend([(71, "0"), (72, "1")]);
    let r = p.open();
    let art = art(&r.document);
    let [curve] = &art[..] else { panic!("{} objects", art.len()) };
    let els = elements(curve);
    assert!(els.len() > 1 && els[1..].iter().all(|e| matches!(e, PathEl::CurveTo(..))), "a spline path: {els:?}");
    let first = *els.first().unwrap();
    assert!(matches!(first, PathEl::MoveTo(p) if p.x.abs() < 1e-9), "{first:?}");

    // One point, or several at one place, is no leader.
    let r =
        Parts::entities(&[(0, "LINE"), (10, "0"), (20, "0"), (11, "9"), (21, "9"), (0, "LEADER"), (10, "5"), (20, "5"), (10, "5"), (20, "5")]).open();
    assert_eq!(art_len(&r.document), 1);
    assert!(warned(&r, "two different points"), "{:?}", r.warnings);
}

fn art_len(doc: &Document) -> usize {
    art(doc).len()
}

/// Block records `A1` (`_Dot`, a line from (−1, 0) to the tip) and `A2` (`_None`, not defined).
fn arrow_blocks(p: &mut Parts) {
    p.tables.extend([(0, "TABLE"), (2, "BLOCK_RECORD"), (0, "BLOCK_RECORD"), (5, "A1"), (2, "_Dot")]);
    p.tables.extend([(0, "BLOCK_RECORD"), (5, "A2"), (2, "_None"), (0, "ENDTAB")]);
    p.blocks.extend([(0, "BLOCK"), (8, "0"), (2, "_Dot"), (70, "0"), (10, "0"), (20, "0")]);
    p.blocks.extend([(0, "LINE"), (8, "0"), (10, "-1"), (20, "0"), (11, "0"), (21, "0"), (0, "ENDBLK")]);
}

#[test]
fn a_leaders_arrowhead_can_be_a_block() {
    let mut p = Parts::entities(LEADER);
    p.entities.extend(overrides(&[("41", (1040, "10")), ("341", (1005, "A1"))]));
    arrow_blocks(&mut p);
    let r = p.open();
    let parts = parts(&r.document);
    let [line, arrow] = &parts[..] else { panic!("{} parts", parts.len()) };
    assert_extent(&r.document, line, (10.0, 120.0), (0.0, 20.0));
    let NodeKind::SymbolInstance { symbol, xf } = &arrow.kind else { panic!("{:?}", arrow.kind) };
    assert_eq!(symbol, "_Dot");
    // The block lies along the line, scaled to the arrowhead's length, its tip at the leader's.
    let art = &r.document.symbols.iter().find(|s| s.name == *symbol).unwrap().art;
    let ends: Vec<Point> =
        elements(art).iter().filter_map(|e| if let PathEl::MoveTo(p) | PathEl::LineTo(p) = e { Some(*xf * *p) } else { None }).collect();
    let h = r.document.artboards[0].rect.height();
    let [back, tip] = &ends[..] else { panic!("{ends:?}") };
    assert!(back.distance(Point::new(10.0, h)) < 1e-6 && tip.distance(Point::new(0.0, h)) < 1e-6, "{ends:?}");

    // The block that means "no arrowhead" leaves the line whole.
    let mut p = Parts::entities(LEADER);
    p.entities.extend(overrides(&[("41", (1040, "10")), ("341", (1005, "A2"))]));
    arrow_blocks(&mut p);
    let r = p.open();
    assert_extent(&r.document, &art_only(&r.document), (0.0, 120.0), (0.0, 20.0));
}

#[test]
fn an_arrowhead_whose_block_is_missing_is_a_filled_arrow_with_a_warning() {
    // The arrowheads are 10 long on leaders and 5 long on multileaders.
    let leader = |block: &'static str| {
        let mut e = LEADER.to_vec();
        e.extend(overrides(&[("41", (1040, "10")), ("341", (1005, block))]));
        Parts::entities(&e)
    };
    let multileader = |block: &'static str| note(&[(170, "1"), (172, "0"), (342, block)]);
    // `A3` is a block record without a block, `A9` is nothing, and `0` stands for the filled arrow.
    for (block, missing) in [("A3", true), ("A9", true), ("0", false)] {
        for mut p in [leader(block), multileader(block)] {
            arrow_blocks(&mut p);
            p.tables.extend([(0, "TABLE"), (2, "BLOCK_RECORD"), (0, "BLOCK_RECORD"), (5, "A3"), (2, "_Open30"), (0, "ENDTAB")]);
            let r = p.open();
            let parts = parts(&r.document);
            let [_, arrow] = &parts[..] else { panic!("{} parts", parts.len()) };
            assert_eq!(fill(arrow), RED, "{block}");
            assert_eq!(warned(&r, "arrowhead block is missing"), missing, "{block}: {:?}", r.warnings);
        }
    }
    // One too long for the line is not drawn, so there is nothing to report.
    let mut p = Parts::entities(LEADER);
    p.entities.extend(overrides(&[("41", (1040, "51")), ("341", (1005, "A9"))]));
    let r = p.open();
    assert_extent(&r.document, &art_only(&r.document), (0.0, 120.0), (0.0, 20.0));
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

#[test]
fn a_box_around_a_leaders_text_is_reported() {
    // The gap asks for the box when it is below 0, above the line or beside it (position 0), but
    // only a leader (type 0) to a text the drawing has shows one.
    for (kind, to, gap, position, boxed) in [
        ("0", "B7", "-2", "1", true),
        ("0", "B7", "-2", "0", true),
        ("0", "B7", "2", "1", false),
        ("0", "B7", "0", "1", false),
        ("0", "B8", "-2", "1", false),
        ("3", "B7", "-2", "1", false),
    ] {
        let mut p = leader_to_text(to, "30", &[]);
        p.entities.iter_mut().filter(|t| t.0 == 73).for_each(|t| t.1 = kind);
        let text = p.entities.iter().position(|t| *t == (0, "MTEXT")).unwrap();
        p.entities.splice(text..text, overrides(&[("147", (1040, gap)), ("77", (1070, position))]));
        let r = p.open();
        assert_eq!(warned(&r, "boxes around"), boxed, "type {kind} to {to}, gap {gap}, position {position}: {:?}", r.warnings);
    }
    // Text that is invisible (group 60) or blank has no box; the gap can be the style's own.
    for (more, text, boxed) in [(vec![], "Drill", true), (vec![(60, "1")], "Drill", false), (vec![], " ", false)] {
        let mut p = leader_to_text("B7", "30", &more);
        p.entities.iter_mut().filter(|t| t.0 == 1).for_each(|t| t.1 = text);
        p.tables.iter_mut().filter(|t| t.0 == 147).for_each(|t| t.1 = "-2");
        let r = p.open();
        assert_eq!(warned(&r, "boxes around"), boxed, "{text:?} with {more:?}: {:?}", r.warnings);
    }
    // A block doesn't draw its text on a layer that is off, unless that is layer 0. Outside blocks
    // the text comes in on its hidden layer.
    for (layer, in_block, boxed) in [("Off", true, false), ("On", true, true), ("0", true, true), ("Off", false, true)] {
        let mut p = leader_to_text("B7", "30", &[]);
        let text = p.entities.iter().position(|t| *t == (0, "MTEXT")).unwrap();
        p.entities[text..].iter_mut().filter(|t| t.0 == 8).for_each(|t| t.1 = layer);
        p.tables.iter_mut().filter(|t| t.0 == 147).for_each(|t| t.1 = "-2");
        p.tables.extend([(0, "TABLE"), (2, "LAYER")]);
        for (name, color) in [("0", "-7"), ("On", "7"), ("Off", "-7")] {
            p.tables.extend([(0, "LAYER"), (2, name), (70, "0"), (62, color), (6, "CONTINUOUS")]);
        }
        p.tables.push((0, "ENDTAB"));
        if in_block {
            p.blocks = vec![(0, "BLOCK"), (8, "0"), (2, "Note"), (70, "0"), (10, "0"), (20, "0")];
            p.blocks.append(&mut p.entities);
            p.blocks.push((0, "ENDBLK"));
            p.entities = vec![(0, "INSERT"), (8, "On"), (2, "Note"), (10, "0"), (20, "0")];
        }
        let r = p.open();
        assert_eq!(warned(&r, "boxes around"), boxed, "on layer {layer}, in a block: {in_block}: {:?}", r.warnings);
    }
}

#[test]
fn leader_lines_take_the_linetype_their_look_names() {
    let mut leader = LEADER.to_vec();
    leader.extend(overrides(&[("41", (1040, "12")), ("345", (1005, "E1"))]));
    let solid = Parts::entities(&leader).open();
    assert!(!dashed(&parts(&solid.document)[0]), "the drawing defines no such linetype");
    for entities in [leader, note(&[(170, "1"), (172, "0"), (341, "E1")]).entities] {
        for (name, dashes) in [("Dashed", true), ("ByBlock", false)] {
            let mut p = Parts::entities(&entities);
            p.tables = vec![(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (5, "E1"), (2, name), (73, "2"), (40, "15"), (49, "10"), (49, "-5")];
            p.tables.push((0, "ENDTAB"));
            let r = p.open();
            let parts = parts(&r.document);
            let [line, arrow] = &parts[..] else { panic!("{} parts", parts.len()) };
            assert_eq!((dashed(line), dashed(arrow)), (dashes, false), "{name}");
        }
    }
}

/// Is a stroke of `n` or of what it holds dashed?
fn dashed(n: &Node) -> bool {
    n.appearance.stroke().is_some_and(|s| s.dash.is_some()) || n.children().is_some_and(|c| c.iter().any(|c| dashed(c)))
}

/// The drawing's one object.
fn art_only(doc: &Document) -> Arc<Node> {
    let art = art(doc);
    let [only] = &art[..] else { panic!("{} objects", art.len()) };
    only.clone()
}

// ---------- multileaders ----------

/// The start of a red MULTILEADER: its context with blue text `Note\PTwo` 3 high at (60, 52).
const NOTE: &[(i32, &str)] = &[
    (0, "MULTILEADER"),
    (8, "0"),
    (62, "1"),
    (100, "AcDbMLeader"),
    (300, "CONTEXT_DATA{"),
    (10, "60"),
    (20, "50"),
    (41, "3"),
    (140, "5"),
    (290, "1"),
    (304, r"Note\PTwo"),
    (12, "60"),
    (22, "52"),
    (13, "1"),
    (23, "0"),
    (45, "1"),
    (171, "1"),
    (90, "-1023410171"),
    (296, "0"),
];

/// Two lines, from (0, 0) and (0, 100), to a landing at (50, 50) with a dogleg of 8; then the end
/// of the context.
const TWO_LINES: &[(i32, &str)] = &[
    (302, "LEADER{"),
    (290, "1"),
    (291, "1"),
    (10, "50"),
    (20, "50"),
    (11, "1"),
    (21, "0"),
    (40, "8"),
    (304, "LEADER_LINE{"),
    (10, "0"),
    (20, "0"),
    (305, "}"),
    (304, "LEADER_LINE{"),
    (10, "0"),
    (20, "100"),
    (305, "}"),
    (303, "}"),
    (301, "}"),
];

fn note(own: &[(i32, &'static str)]) -> Parts {
    Parts::entities(&[NOTE, TWO_LINES, own].concat())
}

fn text(n: &Node) -> String {
    let NodeKind::Text(t) = &n.kind else { panic!("not text: {:?}", n.kind) };
    t.plain_text()
}

#[test]
fn a_multileader_is_its_lines_arrowheads_and_text() {
    // The dogleg is drawn once; a drawing without it runs the lines to where it would end.
    for (dogleg, second_end) in [("1", 50.0), ("0", 58.0)] {
        let r = note(&[(170, "1"), (172, "2"), (291, dogleg)]).open();
        let parts = parts(&r.document);
        let [lines, arrows, words] = &parts[..] else { panic!("{} parts", parts.len()) };
        let NodeKind::Compound { children, .. } = &lines.kind else { panic!("{:?}", lines.kind) };
        let [first, second] = &children[..] else { panic!("{} lines", children.len()) };
        assert!((extent(&r.document, first).x1 - 58.0).abs() < 1e-6);
        assert!((extent(&r.document, second).x1 - second_end).abs() < 1e-6, "dogleg {dogleg}");
        // An arrowhead at each tip, that the lines stop at the back of.
        let tips = extent(&r.document, arrows);
        assert!(tips.x0.abs() < 1e-6 && tips.y0.abs() < 1e-6 && (tips.y1 - 100.0).abs() < 1e-6, "{tips:?}");
        assert!(extent(&r.document, lines).x0 > 3.0);
        assert_eq!((stroke(first), fill(arrows)), (RED, RED));
        assert_eq!(text(words), "Note\nTwo");
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    }
}

#[test]
fn a_caret_line_feed_keeps_multileader_paragraphs_separate() {
    let mut note = NOTE.to_vec();
    let (_, content) = note.iter_mut().find(|(code, _)| *code == 304).unwrap();
    *content = "Note^JTwo^J^JFour";
    let r = Parts::entities(&[note.as_slice(), TWO_LINES, &[(170, "0"), (172, "2")]].concat()).open();
    assert_eq!(text(&art_only(&r.document)), "Note\nTwo\n\nFour");
}

#[test]
fn a_multileaders_text_takes_its_own_color_and_place() {
    let r = note(&[(170, "0"), (172, "2")]).open();
    // Without lines the text is the only part, so it is not in a group.
    let only = art_only(&r.document);
    let NodeKind::Text(t) = &only.kind else { panic!("not text: {:?}", only.kind) };
    assert_eq!(rgb(Some(&t.first_style().fill)), BLUE);
    // Hung from its location: the first line's capitals start there and reach down 3.
    let h = r.document.artboards[0].rect.height();
    assert!((t.xf * Point::ZERO).distance(Point::new(60.0, h - 49.0)) < 1e-6, "{:?}", t.xf);
}

#[test]
fn a_multileaders_text_hangs_from_any_attachment_point() {
    // Two lines 3 high and 5 apart: around (60, 52) from its middle, then above it, right-aligned.
    for (attach, justify, baseline) in [("5", Justify::Center, 53.0), ("9", Justify::Right, 57.0)] {
        let mut e = [NOTE, TWO_LINES, &[(170, "0"), (172, "2")]].concat();
        e.iter_mut().filter(|t| t.0 == 171).for_each(|t| t.1 = attach);
        let r = Parts::entities(&e).open();
        let only = art_only(&r.document);
        let NodeKind::Text(t) = &only.kind else { panic!("not text: {:?}", only.kind) };
        assert_eq!(t.para.justify, justify);
        let h = r.document.artboards[0].rect.height();
        assert!((t.xf * Point::ZERO).distance(Point::new(60.0, h - baseline)) < 1e-6, "{attach}: {:?}", t.xf);
    }
}

#[test]
fn a_multileaders_text_wider_than_its_box_is_reported() {
    // `Note` is over 5 wide at 3 high. The width does not have the content's scale (40) in it.
    let boxed: [(&[(i32, &str)], bool); 3] = [(&[(43, "5")], true), (&[(43, "50")], false), (&[(40, "10"), (43, "5")], false)];
    for (width, over) in boxed {
        let r = Parts::entities(&[NOTE, width, TWO_LINES, &[(170, "0"), (172, "2")]].concat()).open();
        assert_eq!(text(&art_only(&r.document)), "Note\nTwo");
        assert_eq!(warned(&r, "its own line breaks"), over, "{width:?}: {:?}", r.warnings);
    }
}

#[test]
fn an_arrowhead_of_one_multileader_line_is_reported() {
    // The second line's arrowhead, listed after the context: another block, none named, and the
    // multileader's own.
    for (arrow, other) in [("A2", true), ("0", true), ("A1", false)] {
        let mut p = note(&[(170, "1"), (172, "0"), (342, "A1"), (94, "1"), (345, arrow)]);
        arrow_blocks(&mut p);
        let r = p.open();
        assert_eq!(warned(&r, "a look of their own"), other, "{arrow}: {:?}", r.warnings);
    }
}

#[test]
fn multileaders_report_what_is_left_out() {
    let with = |tag: (i32, &'static str)| note(&[(170, "1"), (172, "2"), tag]).open();
    assert!(warned(&with((292, "1")), "frames"));
    // The leader is on the text's left: that side's attachment underlines it.
    assert!(warned(&with((173, "6")), "lines under"));
    assert!(!warned(&with((95, "6")), "lines under"));
    // Text that stores only its angle, a quarter turn, with the leader below it.
    let up = NOTE.iter().filter(|t| t.0 != 23).map(|t| if t.0 == 13 { (42, "1.5707963267948966") } else { *t });
    let mut e: Tags = up.chain(TWO_LINES.iter().copied()).chain([(170, "1"), (172, "2"), (173, "6")]).collect();
    let direction = NOTE.len() - 1 + 5;
    assert_eq!(e[direction..direction + 2], [(11, "1"), (21, "0")]);
    (e[direction].1, e[direction + 1].1) = ("0", "1");
    let r = Parts::entities(&e).open();
    assert!(warned(&r, "lines under"), "{:?}", r.warnings);
    let r = note(&[(170, "1"), (172, "3")]).open();
    assert!(warned(&r, "tolerances"), "{:?}", r.warnings);
    // A line that overrides the multileader's color (2), and one with a break.
    for (tag, what) in [((93, "2"), "a look of their own"), ((11, "10"), "breaks")] {
        let mut lines = TWO_LINES.to_vec();
        lines.insert(11, tag);
        let r = Parts::entities(&[NOTE, &lines, &[(170, "1"), (172, "2")]].concat()).open();
        assert!(warned(&r, what), "{:?}", r.warnings);
    }
}

#[test]
fn fills_and_frames_of_multiline_text_are_reported() {
    // Group 292 of a multileader's context is the fill, and 291 which color it has; at the entity's
    // level they are its frame and its dogleg.
    let lines = [(170, "1"), (172, "2")];
    for (tag, filled) in [((291, "1"), false), ((292, "1"), true), ((292, "0"), false)] {
        let r = Parts::entities(&[NOTE, &[tag], TWO_LINES, &lines].concat()).open();
        assert_eq!(warned(&r, "fills behind"), filled, "{tag:?}: {:?}", r.warnings);
        assert!(!warned(&r, "frames"), "{:?}", r.warnings);
    }
    for tag in [(291, "1"), (292, "1")] {
        let r = note(&[&lines[..], &[tag]].concat()).open();
        assert!(!warned(&r, "fills behind"), "{tag:?}: {:?}", r.warnings);
    }
    // Group 90 of multiline text: 1 and 2 are fills, 16 is a frame.
    let text = [(0, "MTEXT"), (8, "Off"), (10, "4"), (20, "30"), (40, "7"), (1, "Drill two holes")];
    for (flags, filled, framed) in [("0", false, false), ("1", true, false), ("2", true, false), ("16", false, true), ("17", true, true)] {
        let r = Parts::entities(&[&text[..], &[(90, flags)]].concat()).open();
        let got = (warned(&r, "fills behind multiline"), warned(&r, "frames around multiline"));
        assert_eq!(got, (filled, framed), "{flags}: {:?}", r.warnings);
    }
    // A block's text or multileader on a layer that is off never shows: its fill, its frame and the
    // line under a multileader's text (173) are not missed.
    let mut leader = [NOTE, &[(292, "1")], TWO_LINES, &lines, &[(292, "1"), (173, "6")]].concat();
    leader[1] = (8, "Off");
    let text = [&text[..], &[(90, "17")]].concat();
    for (art, color, back, under) in
        [(&text, "7", true, false), (&text, "-7", false, false), (&leader, "7", true, true), (&leader, "-7", false, false)]
    {
        let mut p = Parts::entities(&[(0, "INSERT"), (8, "0"), (2, "Holes"), (10, "0"), (20, "0")]);
        p.tables = vec![(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, "Off"), (70, "0"), (62, color), (6, "CONTINUOUS"), (0, "ENDTAB")];
        p.blocks = vec![(0, "BLOCK"), (8, "0"), (2, "Holes"), (70, "0"), (10, "0"), (20, "0")];
        p.blocks.extend(art.iter().copied().chain([(0, "ENDBLK")]));
        let r = p.open();
        let got = (warned(&r, "fills behind"), warned(&r, "frames around"), warned(&r, "lines under"));
        assert_eq!(got, (back, back, under), "layer color {color}: {:?}", r.warnings);
    }
}

#[test]
fn a_multileader_line_without_points_shows_nothing() {
    let mut lines = TWO_LINES.to_vec();
    // The first line loses its point; the second still draws the dogleg.
    lines.drain(9..11);
    let r = Parts::entities(&[NOTE, &lines, &[(170, "1"), (172, "0"), (291, "1")]].concat()).open();
    let parts = parts(&r.document);
    let [line, arrow] = &parts[..] else { panic!("{} parts", parts.len()) };
    let b = extent(&r.document, line);
    assert!((b.x1 - 58.0).abs() < 1e-6 && matches!(line.kind, NodeKind::Path { .. }), "{b:?}");
    assert!(matches!(arrow.kind, NodeKind::Path { .. }), "one arrowhead");
}

#[test]
fn arrowheads_at_one_place_stay_filled() {
    // Both lines start at (0, 0).
    let mut lines = TWO_LINES.to_vec();
    lines[14] = (20, "0");
    let r = Parts::entities(&[NOTE, &lines, &[(170, "1"), (172, "0")]].concat()).open();
    let parts = parts(&r.document);
    let NodeKind::Compound { children, rule } = &parts[1].kind else { panic!("{:?}", parts[1].kind) };
    assert_eq!((children.len(), *rule), (2, FillRule::NonZero));
}

#[test]
fn a_multileaders_lines_can_be_splines() {
    let mut p = note(&[(170, "2"), (172, "0"), (342, "A2")]);
    arrow_blocks(&mut p);
    let r = p.open();
    let lines = art_only(&r.document);
    let els = elements(&lines);
    assert_eq!(els.iter().filter(|e| matches!(e, PathEl::CurveTo(..))).count(), 2, "{els:?}");
    assert_extent(&r.document, &lines, (0.0, 58.0), (0.0, 100.0));
}

/// A block `Tag` (record `B1`) with base point (1, 1): a line and `n` attribute definitions at
/// (3, 1), of handles `C0`, `C1`….
fn tag_block(n: usize) -> (OwnedTags, OwnedTags) {
    let own = |t: &[(i32, &str)]| t.iter().map(|(c, v)| (*c, v.to_string())).collect::<Vec<_>>();
    let tables = own(&[(0, "TABLE"), (2, "BLOCK_RECORD"), (0, "BLOCK_RECORD"), (5, "B1"), (2, "Tag"), (0, "ENDTAB")]);
    let mut blocks = own(&[(0, "BLOCK"), (8, "0"), (2, "Tag"), (70, "2"), (10, "1"), (20, "1")]);
    blocks.extend(own(&[(0, "LINE"), (8, "0"), (10, "1"), (20, "1"), (11, "9"), (21, "1")]));
    for i in 0..n {
        blocks.extend(own(&[(0, "ATTDEF"), (8, "0"), (10, "3"), (20, "1"), (40, "2"), (1, "default"), (2, "NO"), (70, "0")]));
        blocks.push((5, format!("C{i:X}")));
    }
    blocks.push((0, "ENDBLK".to_string()));
    (tables, blocks)
}

/// A drawing of `tables`, `blocks` and `entities`.
fn owned_drawing(tables: &[(i32, String)], blocks: &[(i32, String)], entities: &[(i32, String)]) -> Imported {
    drawing_in_mode(None, tables, blocks, entities)
}

/// [`owned_drawing`] with `$ATTMODE` `mode`.
fn drawing_in_mode(mode: Option<&str>, tables: &[(i32, String)], blocks: &[(i32, String)], entities: &[(i32, String)]) -> Imported {
    let o = ImportOptions { unit: Some(Unit::Points), scale: Some(1.0), center: false, ..ImportOptions::default() };
    import(drawing_text(mode, tables, blocks, entities).as_bytes(), &o).unwrap()
}

/// The DXF text of a drawing with `$ATTMODE` `mode`, `tables`, `blocks` and `entities`.
fn drawing_text(mode: Option<&str>, tables: &[(i32, String)], blocks: &[(i32, String)], entities: &[(i32, String)]) -> String {
    let header: OwnedTags = mode.map(|m| vec![(9, "$ATTMODE".to_string()), (70, m.to_string())]).unwrap_or_default();
    let mut s = String::new();
    for (name, tags) in [("HEADER", &header[..]), ("TABLES", tables), ("BLOCKS", blocks), ("ENTITIES", entities)] {
        s.push_str(&format!("  0\nSECTION\n  2\n{name}\n"));
        for (code, value) in tags {
            s.push_str(&format!("{code:>3}\n{value}\n"));
        }
        s.push_str("  0\nENDSEC\n");
    }
    s.push_str("  0\nEOF\n");
    s
}

/// A multileader without lines placing block `B1` at (60, 50), twice the size, with the values of
/// its attribute definitions `C0` to `C(n - 1)`.
fn block_note(n: usize) -> OwnedTags {
    let mut e: OwnedTags = [
        (0, "MULTILEADER"),
        (8, "0"),
        (100, "AcDbMLeader"),
        (300, "CONTEXT_DATA{"),
        (290, "0"),
        (296, "1"),
        (341, "B1"),
        (15, "60"),
        (25, "50"),
        (16, "2"),
        (26, "2"),
        (36, "2"),
        (46, "0"),
        (301, "}"),
        (170, "0"),
        (172, "1"),
    ]
    .iter()
    .map(|(c, v)| (*c, v.to_string()))
    .collect();
    for i in 0..n {
        e.extend([(330, format!("C{i:X}")), (177, "1".to_string()), (44, "0".to_string()), (302, format!("No {i}"))]);
    }
    e
}

/// The texts of `doc`.
fn texts(doc: &Document) -> Vec<Node> {
    let mut out = vec![];
    doc.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            out.push(n.clone());
        }
    });
    out
}

#[test]
fn a_multileaders_block_comes_in_with_the_text_of_its_attributes() {
    let (tables, blocks) = tag_block(1);
    let r = owned_drawing(&tables, &blocks, &block_note(1));
    assert_eq!(r.document.symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Tag"]);
    let texts = texts(&r.document);
    let [value] = &texts[..] else { panic!("{} texts", texts.len()) };
    let NodeKind::Text(t) = &value.kind else { panic!() };
    assert_eq!(t.plain_text(), "No 0", "the multileader's value, not the definition's");
    // The definition is 2 right of the block's base point: 4 at twice the size.
    let h = r.document.artboards[0].rect.height();
    assert!((t.xf * Point::ZERO).distance(Point::new(64.0, h - 50.0)) < 1e-6, "{:?}", t.xf);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

/// The first attribute definition of `blocks` (of [`tag_block`]) with `flags`.
fn with_flags(blocks: &[(i32, String)], flags: &str) -> OwnedTags {
    let mut out = blocks.to_vec();
    out.iter_mut().find(|t| t.0 == 70 && t.1 == "0").unwrap().1 = flags.to_string();
    out
}

/// An insert of block `Tag` with an attribute `NO`, its value `value`.
fn tag_insert(value: &str) -> OwnedTags {
    let mut e = vec![(0, "INSERT"), (8, "0"), (66, "1"), (2, "Tag"), (10, "60"), (20, "50")];
    e.extend([(0, "ATTRIB"), (8, "0"), (10, "62"), (20, "50"), (40, "2"), (1, value), (2, "no"), (70, "0"), (0, "SEQEND")]);
    e.into_iter().map(|(c, v)| (c, v.to_string())).collect()
}

/// What the texts among `nodes` say.
fn words<'a>(nodes: impl IntoIterator<Item = &'a Node>) -> Vec<String> {
    nodes.into_iter().filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(t.plain_text()) } else { None }).collect()
}

/// The texts in the art of the only symbol of `r`.
fn symbol_words(r: &Imported) -> Vec<String> {
    let [symbol] = &r.document.symbols[..] else { panic!("{} symbols", r.document.symbols.len()) };
    words(symbol.art.children().into_iter().flatten().map(|n| &**n))
}

#[test]
fn a_block_shows_its_constant_attributes_once() {
    // The text is in the block's art, whether or not what places the block repeats it.
    let (tables, blocks) = tag_block(1);
    let constant = with_flags(&blocks, "2");
    let bare = tag_insert("").into_iter().take_while(|t| t.1 != "ATTRIB").filter(|t| t.0 != 66).collect();
    let mut repeated = block_note(1);
    repeated.last_mut().unwrap().1 = "default".to_string();
    for entities in [bare, tag_insert("default"), block_note(0), repeated] {
        let r = owned_drawing(&tables, &constant, &entities);
        assert_eq!(symbol_words(&r), ["default"]);
        assert!(texts(&r.document).is_empty(), "a copy with {entities:?}");
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    }
    // Two constant attributes with one tag: neither text repeats.
    let mut two = tag_block(2).1;
    for t in two.iter_mut().filter(|t| t.0 == 70 && t.1 == "0") {
        t.1 = "2".to_string();
    }
    two.iter_mut().rfind(|t| t.1 == "default").unwrap().1 = "second".to_string();
    for value in ["default", "second"] {
        let r = owned_drawing(&tables, &two, &tag_insert(value));
        assert_eq!(symbol_words(&r), ["default", "second"]);
        assert!(texts(&r.document).is_empty(), "a copy of {value}");
    }
    // Another text of an insert comes in; a multileader's is left out with a warning.
    let r = owned_drawing(&tables, &constant, &tag_insert("copy"));
    assert_eq!((symbol_words(&r), words(&texts(&r.document))), (vec!["default".to_string()], vec!["copy".to_string()]));
    let r = owned_drawing(&tables, &constant, &block_note(1));
    assert!(texts(&r.document).is_empty());
    assert!(warned(&r, "the constant attributes of their block"), "{:?}", r.warnings);
}

#[test]
fn attributes_the_block_does_not_show_stay_the_inserts() {
    let (tables, blocks) = tag_block(1);
    let off = [(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, "Off"), (70, "0"), (62, "-1"), (6, "CONTINUOUS"), (0, "ENDTAB")];
    let tables: OwnedTags = tables.into_iter().chain(off.map(|(c, v)| (c, v.to_string()))).collect();
    let mut on_off = blocks.clone();
    let at = on_off.iter().position(|t| t.1 == "ATTDEF").unwrap();
    on_off[at + 1].1 = "Off".to_string();
    // A multileader's value is on the definition's layer.
    assert!(texts(&owned_drawing(&tables, &on_off, &block_note(1)).document).is_empty());
    // The definition is not constant, is invisible, or is constant on a layer that is off.
    let on_off = with_flags(&on_off, "2");
    for blocks in [blocks.clone(), with_flags(&blocks, "3"), on_off] {
        let r = owned_drawing(&tables, &blocks, &tag_insert("default"));
        assert!(symbol_words(&r).is_empty());
        assert_eq!(words(&texts(&r.document)), ["default"]);
    }
    // A second attribute has the constant one's tag: the insert's value can be either's.
    let r = owned_drawing(&tables, &with_flags(&tag_block(2).1, "2"), &tag_insert("default"));
    assert_eq!((symbol_words(&r).len(), texts(&r.document).len()), (1, 1));
}

/// [`tag_insert`] with a second attribute, which is invisible.
fn insert_with_an_invisible_attribute() -> OwnedTags {
    let mut e = tag_insert("shown");
    let own = [(0, "ATTRIB"), (8, "0"), (10, "62"), (20, "40"), (40, "2"), (1, "hidden"), (2, "note"), (70, "1")];
    let end = e.len() - 1;
    e.splice(end..end, own.map(|(c, v)| (c, v.to_string())));
    e
}

#[test]
fn the_drawings_attribute_mode_says_which_attributes_show() {
    let (tables, blocks) = tag_block(1);
    // Without a mode, and with one that is not listed or damaged, each attribute shows as it is set.
    let cases: [(Option<&str>, &[&str]); 6] = [
        (None, &["shown"]),
        (Some("0"), &[]),
        (Some("1"), &["shown"]),
        (Some("2"), &["shown", "hidden"]),
        (Some("7"), &["shown"]),
        (Some("bad"), &["shown"]),
    ];
    for (mode, want) in cases {
        let r = drawing_in_mode(mode, &tables, &blocks, &insert_with_an_invisible_attribute());
        assert_eq!(words(&texts(&r.document)), want, "{mode:?}");
        assert_eq!(r.document.symbols.len(), 1, "the block itself shows in mode {mode:?}");
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    }
}

#[test]
fn the_attribute_mode_holds_for_constant_attributes() {
    let (tables, blocks) = tag_block(1);
    let (constant, invisible) = (with_flags(&blocks, "2"), with_flags(&blocks, "3"));
    // The block's own text, and what comes in of an insert's attribute that repeats it.
    for (blocks, mode, own, repeated) in
        [(&constant, "0", 0, 0), (&constant, "2", 1, 0), (&invisible, "0", 0, 0), (&invisible, "1", 0, 1), (&invisible, "2", 1, 0)]
    {
        let r = drawing_in_mode(Some(mode), &tables, blocks, &tag_insert("default"));
        assert_eq!((symbol_words(&r).len(), texts(&r.document).len()), (own, repeated), "mode {mode} with {blocks:?}");
    }
    // One visible and one invisible attribute of a tag, with one text: the visible one shows it.
    let mut two = tag_block(2).1;
    for (t, flags) in two.iter_mut().filter(|t| t.0 == 70 && t.1 == "0").zip(["2", "3"]) {
        t.1 = flags.to_string();
    }
    let r = drawing_in_mode(Some("1"), &tables, &two, &tag_insert("default"));
    assert_eq!((symbol_words(&r).len(), texts(&r.document).len()), (1, 0));
    // The same of two invisible ones, the second left out for its layer, which is off.
    // (The first flags are the block's own.)
    for t in two.iter_mut().filter(|t| t.0 == 70).skip(1) {
        t.1 = "3".to_string();
    }
    let off = [(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, "Off"), (70, "0"), (62, "-1"), (6, "CONTINUOUS"), (0, "ENDTAB")];
    let tables: OwnedTags = tables.into_iter().chain(off.map(|(c, v)| (c, v.to_string()))).collect();
    let second = two.iter().rposition(|t| t.1 == "ATTDEF").unwrap();
    two[second + 1].1 = "Off".to_string();
    let r = drawing_in_mode(Some("2"), &tables, &two, &tag_insert("default"));
    assert_eq!((symbol_words(&r).len(), texts(&r.document).len()), (1, 0));
}

#[test]
fn the_attribute_mode_holds_for_multileaders() {
    let (tables, blocks) = tag_block(1);
    let invisible = with_flags(&blocks, "1");
    let cases: [(&OwnedTags, &str, &[&str]); 4] =
        [(&blocks, "0", &[]), (&blocks, "2", &["No 0"]), (&invisible, "1", &[]), (&invisible, "2", &["No 0"])];
    for (blocks, mode, want) in cases {
        let r = drawing_in_mode(Some(mode), &tables, blocks, &block_note(1));
        assert_eq!(words(&texts(&r.document)), want, "mode {mode} with {blocks:?}");
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    }
    // A constant attribute that does not show is not reported as differing from the value.
    for (flags, mode, over) in [("2", "0", false), ("3", "1", false), ("3", "2", true)] {
        let r = drawing_in_mode(Some(mode), &tables, &with_flags(&blocks, flags), &block_note(1));
        assert_eq!(warned(&r, "the constant attributes of their block"), over, "flags {flags}, mode {mode}: {:?}", r.warnings);
    }
}

#[test]
fn a_constant_attribute_that_shows_no_text_takes_no_value() {
    let (tables, blocks) = tag_block(1);
    let mut blank = with_flags(&blocks, "2");
    blank.iter_mut().filter(|t| t.1 == "default").for_each(|t| t.1 = " ".to_string());
    // Placed out of range, the block does not have it.
    let far = |blocks: &OwnedTags| -> OwnedTags {
        blocks.iter().cloned().map(|t| if t == (10, "3".to_string()) { (10, "1e13".to_string()) } else { t }).collect()
    };
    let (far_text, far_blank) = (far(&with_flags(&blocks, "2")), far(&blank));
    for (constant, reported) in [(&blank, true), (&far_text, false), (&far_blank, false)] {
        let r = owned_drawing(&tables, constant, &block_note(1));
        assert!(symbol_words(&r).is_empty());
        assert!(texts(&r.document).is_empty(), "the multileader's value for {constant:?}");
        assert_eq!(warned(&r, "the constant attributes of their block"), reported, "{:?}", r.warnings);
    }
    // One that is not constant shows the multileader's value, whatever its own text is.
    blank.iter_mut().filter(|t| **t == (70, "2".to_string())).for_each(|t| t.1 = "0".to_string());
    assert_eq!(words(&texts(&owned_drawing(&tables, &blank, &block_note(1)).document)), ["No 0"]);
    // Next to one with its tag that shows a text, it does not bring in an insert's copy of that text.
    let mut two = with_flags(&with_flags(&tag_block(2).1, "2"), "2");
    two.iter_mut().rfind(|t| t.1 == "default").unwrap().1 = " ".to_string();
    let r = owned_drawing(&tables, &two, &tag_insert("default"));
    assert_eq!(symbol_words(&r), ["default"]);
    assert!(texts(&r.document).is_empty(), "the insert's copy");
}

/// `entities` with the first `kind` on `layer`.
fn on_layer(entities: &[(i32, String)], kind: &str, layer: &str) -> OwnedTags {
    let mut out = entities.to_vec();
    let at = out.iter().position(|t| t.0 == 0 && t.1 == kind).unwrap();
    out[at + 1] = (8, layer.to_string());
    out
}

/// The tables and blocks of [`tag_block`] with one attribute definition, and the layers `Off`,
/// `Frozen` and `Notes`, which shows.
fn tag_block_and_hidden_layers() -> (OwnedTags, OwnedTags) {
    let (tables, blocks) = tag_block(1);
    let mut layers = vec![(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, "Off"), (70, "0"), (62, "-1"), (6, "CONTINUOUS")];
    layers.extend([(0, "LAYER"), (2, "Frozen"), (70, "1"), (62, "7"), (6, "CONTINUOUS")]);
    layers.extend([(0, "LAYER"), (2, "Notes"), (70, "0"), (62, "7"), (6, "CONTINUOUS"), (0, "ENDTAB")]);
    let tables = tables.into_iter().chain(layers.into_iter().map(|(c, v)| (c, v.to_string()))).collect();
    (tables, blocks)
}

#[test]
fn attributes_on_hidden_layers_stay_out() {
    let (tables, blocks) = tag_block_and_hidden_layers();
    let insert = tag_insert("A-1");
    for (layer, shown) in [("off", 0), ("Frozen", 0), ("Notes", 1)] {
        // Mode 2 shows invisible attributes, not the ones on hidden layers.
        for mode in ["1", "2"] {
            let r = drawing_in_mode(Some(mode), &tables, &blocks, &on_layer(&insert, "ATTRIB", layer));
            assert_eq!(texts(&r.document).len(), shown, "{layer} in mode {mode}");
            assert_eq!(r.document.symbols.len(), 1);
        }
    }
    // An insert or multileader on the hidden layer comes in whole, on a layer that is hidden.
    let whole = on_layer(&on_layer(&insert, "INSERT", "Off"), "ATTRIB", "OFF");
    let note = on_layer(&block_note(1), "MULTILEADER", "Off");
    for (blocks, entities) in [(blocks.clone(), whole), (on_layer(&blocks, "ATTDEF", "OFF"), note)] {
        let r = owned_drawing(&tables, &blocks, &entities);
        assert_eq!(texts(&r.document).len(), 1);
        let [layer] = &r.document.layers[..] else { panic!("{} layers", r.document.layers.len()) };
        assert!(!layer.visible);
    }
}

#[test]
fn merged_layers_leave_out_attributes_on_hidden_layers() {
    let (tables, blocks) = tag_block_and_hidden_layers();
    let insert = tag_insert("A-1");
    let o = ImportOptions { merge_layers: true, ..ImportOptions::default() };
    // The layers of the attribute and of its insert, how many attributes come in, and whether the insert shows.
    let cases =
        [("Off", "Notes", 0, true), ("Frozen", "Notes", 0, true), ("Notes", "0", 1, true), ("Off", "Off", 1, false), ("Frozen", "Frozen", 1, false)];
    for (attribute, placed, count, visible) in cases {
        let entities = on_layer(&on_layer(&insert, "INSERT", placed), "ATTRIB", attribute);
        let r = import(drawing_text(None, &tables, &blocks, &entities).as_bytes(), &o).unwrap();
        assert_eq!(texts(&r.document).len(), count, "{attribute} on {placed}");
        let art = art(&r.document);
        assert_eq!(art.iter().map(|n| n.visible).collect::<Vec<_>>(), [visible], "{attribute} on {placed}");
    }
}

#[test]
fn one_shown_constant_attribute_of_several_alike_is_enough() {
    // Two constant attributes with one tag and text, the first or the second on a layer that is off:
    // the block shows the other, so an insert that repeats the text adds nothing.
    let (tables, blocks) = tag_block(2);
    let off = [(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, "Off"), (70, "0"), (62, "-1"), (6, "CONTINUOUS"), (0, "ENDTAB")];
    let tables: OwnedTags = tables.into_iter().chain(off.map(|(c, v)| (c, v.to_string()))).collect();
    let constant = with_flags(&with_flags(&blocks, "2"), "2");
    let definitions: Vec<usize> = (0..constant.len()).filter(|i| constant[*i].1 == "ATTDEF").collect();
    assert_eq!(definitions.len(), 2);
    for at in definitions {
        let mut blocks = constant.clone();
        blocks[at + 1].1 = "Off".to_string();
        let r = owned_drawing(&tables, &blocks, &tag_insert("default"));
        assert_eq!(symbol_words(&r), ["default"]);
        assert!(texts(&r.document).is_empty(), "a copy with the definition at {at} off");
    }
}

#[test]
fn a_blank_constant_attribute_takes_no_value() {
    // The block shows nothing for it, so a multileader's value is left out with a warning.
    let (tables, blocks) = tag_block(1);
    let mut blank = with_flags(&blocks, "2");
    blank.iter_mut().filter(|t| t.1 == "default").for_each(|t| t.1 = " ".to_string());
    let r = owned_drawing(&tables, &blank, &block_note(1));
    assert!(texts(&r.document).is_empty(), "the multileader's value");
    assert!(warned(&r, "the constant attributes of their block"), "{:?}", r.warnings);
    // An invisible one asks for nothing.
    let r = owned_drawing(&tables, &with_flags(&blocks, "3"), &block_note(1));
    assert!(texts(&r.document).is_empty() && r.warnings.is_empty(), "{:?}", r.warnings);
    // Without a text of its own but not constant, it shows the multileader's.
    blank.iter_mut().filter(|t| t.0 == 70).for_each(|t| t.1 = "0".to_string());
    assert_eq!(words(&texts(&owned_drawing(&tables, &blank, &block_note(1)).document)), ["No 0"]);
    // Next to one with the same tag that shows its text, it doesn't make an insert's copy come in.
    let mut two = with_flags(&with_flags(&tag_block(2).1, "2"), "2");
    two.iter_mut().rfind(|t| t.1 == "default").unwrap().1 = " ".to_string();
    let r = owned_drawing(&tables, &two, &tag_insert("default"));
    assert_eq!(symbol_words(&r), ["default"]);
    assert!(texts(&r.document).is_empty(), "the insert's copy");
}

#[test]
fn codes_in_an_inserts_attribute_are_read_only_for_multiline_constants() {
    let (tables, blocks) = tag_block(1);
    let line = with_flags(&blocks, "2");
    // The constant text is a single line: the braces are part of the insert's text.
    let r = owned_drawing(&tables, &line, &tag_insert("{default}"));
    assert_eq!((symbol_words(&r), words(&texts(&r.document))), (vec!["default".to_string()], vec!["{default}".to_string()]));
    // It is multiline text: the braces are codes, and the insert repeats it.
    let mut lines = line.clone();
    let embedded = [(101, "Embedded Object"), (10, "3"), (20, "1"), (40, "2"), (71, "1"), (1, "default")];
    lines.splice(lines.len() - 1..lines.len() - 1, embedded.map(|(c, v)| (c, v.to_string())));
    let r = owned_drawing(&tables, &lines, &tag_insert("{default}"));
    assert_eq!(symbol_words(&r), ["default"]);
    assert!(texts(&r.document).is_empty());
}

#[test]
fn an_invisible_constant_definition_leaves_the_shown_one_of_its_tag() {
    // Two constant attributes with one tag and text, the first or the second an invisible entity
    // (group 60): the block shows the other, so an insert that repeats the text adds nothing.
    let (tables, blocks) = tag_block(2);
    let constant = with_flags(&with_flags(&blocks, "2"), "2");
    let definitions: Vec<usize> = (0..constant.len()).filter(|i| constant[*i].1 == "ATTDEF").collect();
    assert_eq!(definitions.len(), 2);
    for at in definitions {
        let mut blocks = constant.clone();
        blocks.insert(at + 2, (60, "1".to_string()));
        let r = owned_drawing(&tables, &blocks, &tag_insert("default"));
        assert_eq!(symbol_words(&r), ["default"]);
        assert!(texts(&r.document).is_empty(), "a copy with the definition at {at} invisible");
    }
}

#[test]
fn attributes_on_layer_0_are_on_the_layer_of_what_they_belong_to() {
    // Layer 0 is off, and the insert or multileader is on a layer that is on: its attribute on
    // layer 0 shows, in that layer's color (index 1, red).
    let (tables, blocks) = tag_block(1);
    let layers = [(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, "0"), (70, "0"), (62, "-7"), (6, "CONTINUOUS")];
    let notes = [(0, "LAYER"), (2, "Notes"), (70, "0"), (62, "1"), (6, "CONTINUOUS"), (0, "ENDTAB")];
    let tables: OwnedTags = tables.into_iter().chain(layers.into_iter().chain(notes).map(|(c, v)| (c, v.to_string()))).collect();
    for (kind, entities) in [("INSERT", tag_insert("A-1")), ("MULTILEADER", block_note(1))] {
        let r = owned_drawing(&tables, &blocks, &on_layer(&entities, kind, "Notes"));
        let texts = texts(&r.document);
        let [text] = &texts[..] else { panic!("{} texts of {kind}", texts.len()) };
        let NodeKind::Text(t) = &text.kind else { panic!("not text: {:?}", text.kind) };
        assert_eq!(rgb(Some(&t.first_style().fill)), RED, "{kind}");
    }
}

#[test]
fn multiline_attributes_keep_their_lines() {
    let embedded = [(101, "Embedded Object"), (10, "3"), (20, "1"), (40, "2"), (71, "1"), (1, "LINE A\\PLINE B")];
    let embedded = embedded.map(|(c, v)| (c, v.to_string()));
    // Of a constant definition, in the block's art.
    let (tables, blocks) = tag_block(1);
    let mut constant = with_flags(&blocks, "2");
    constant.splice(constant.len() - 1..constant.len() - 1, embedded.clone());
    // An insert that repeats it with its codes on one line adds nothing.
    let r = owned_drawing(&tables, &constant, &tag_insert("LINE A\\PLINE B"));
    assert_eq!(symbol_words(&r), ["LINE A\nLINE B"]);
    assert!(texts(&r.document).is_empty());
    // Codes without text show nothing.
    let mut blank = constant.clone();
    blank.iter_mut().filter(|t| t.0 == 1).for_each(|t| t.1 = "{\\fArial|b0|i0;}".to_string());
    assert!(symbol_words(&owned_drawing(&tables, &blank, &tag_insert(""))).is_empty());
    // Of a multileader: its value, set as the definition's lines.
    let mut lines = blocks.clone();
    lines.splice(lines.len() - 1..lines.len() - 1, embedded.clone());
    let mut note = block_note(1);
    note.last_mut().unwrap().1 = "one\\Ptwo".to_string();
    let r = owned_drawing(&tables, &lines, &note);
    assert_eq!(words(&texts(&r.document)), ["one\ntwo"]);
    // Lines without a place and a height take the attribute's: (62, 50), 2 high from the top down.
    let mut bare = tag_insert("LINE A\\PLINE B");
    bare.splice(bare.len() - 1..bare.len() - 1, embedded.iter().filter(|t| ![10, 20, 40].contains(&t.0)).cloned());
    let r = owned_drawing(&tables, &blocks, &bare);
    let found = texts(&r.document);
    let NodeKind::Text(t) = &found[0].kind else { panic!() };
    assert_eq!(t.plain_text(), "LINE A\nLINE B");
    let h = r.document.artboards[0].rect.height();
    assert!((t.xf * Point::ZERO).distance(Point::new(62.0, h - 48.0)) < 1e-6, "{:?}", t.xf);
    // Of an insert, in the attribute's own style: its lines name none.
    let style = [(0, "TABLE"), (2, "STYLE"), (0, "STYLE"), (2, "Notes"), (3, "DejaVuSans.ttf"), (0, "ENDTAB")];
    let tables: OwnedTags = tables.into_iter().chain(style.map(|(c, v)| (c, v.to_string()))).collect();
    let mut insert = tag_insert("LINE A\\PLINE B");
    let end = insert.len() - 1;
    insert.splice(end..end, std::iter::once((7, "Notes".to_string())).chain(embedded));
    let r = owned_drawing(&tables, &blocks, &insert);
    let texts = texts(&r.document);
    assert_eq!(words(&texts), ["LINE A\nLINE B"]);
    let NodeKind::Text(t) = &texts[0].kind else { panic!() };
    assert_eq!(t.first_style().font_family, "DejaVuSans");
    for (width, over) in [("1", true), ("500", false)] {
        let mut insert = insert.clone();
        insert.insert(insert.len() - 1, (41, width.to_string()));
        let r = owned_drawing(&tables, &blocks, &insert);
        assert_eq!(warned(&r, "its own line breaks"), over, "insert at width {width}: {:?}", r.warnings);

        let mut lines = lines.clone();
        lines.insert(lines.len() - 1, (41, width.to_string()));
        let r = owned_drawing(&tables, &lines, &note);
        assert_eq!(warned(&r, "its own line breaks"), over, "multileader at width {width}: {:?}", r.warnings);
    }
}

#[test]
fn fills_and_frames_of_multiline_attributes_are_reported() {
    let (tables, blocks) = tag_block(1);
    let reported = |r: &Imported| (warned(r, "fills behind"), warned(r, "frames around"));
    for (flags, want) in [("0", (false, false)), ("1", (true, false)), ("16", (false, true))] {
        let embedded = [(101, "Embedded Object"), (10, "3"), (20, "1"), (40, "2"), (71, "1"), (90, flags), (1, "LINE A\\PLINE B")];
        // Before the ENDBLK or SEQEND, so in the attribute or its definition.
        let with_lines = |entities: &[(i32, String)]| {
            let mut out = entities.to_vec();
            out.splice(out.len() - 1..out.len() - 1, embedded.map(|(c, v)| (c, v.to_string())));
            out
        };
        // Of a constant definition, in the block's art.
        let r = owned_drawing(&tables, &with_lines(&with_flags(&blocks, "2")), &tag_insert(""));
        assert_eq!(symbol_words(&r), ["LINE A\nLINE B"]);
        assert_eq!(reported(&r), want, "{:?}", r.warnings);
        // Of a multileader, whose definition holds the flags.
        let r = owned_drawing(&tables, &with_lines(&blocks), &block_note(1));
        assert_eq!(words(&texts(&r.document)), ["No 0"]);
        assert_eq!(reported(&r), want, "{:?}", r.warnings);
        // Of an insert.
        let r = owned_drawing(&tables, &blocks, &with_lines(&tag_insert("LINE A\\PLINE B")));
        assert_eq!(words(&texts(&r.document)), ["LINE A\nLINE B"]);
        assert_eq!(reported(&r), want, "{:?}", r.warnings);
        // Empty lines show the attribute's own text, which has neither.
        let mut own = with_lines(&tag_insert("A-1"));
        own.iter_mut().filter(|t| t.1 == "LINE A\\PLINE B").for_each(|t| t.1.clear());
        let r = owned_drawing(&tables, &blocks, &own);
        assert_eq!(words(&texts(&r.document)), ["A-1"]);
        assert_eq!(reported(&r), (false, false), "{:?}", r.warnings);
    }
}

#[test]
fn missing_multileader_blocks_and_attributes_are_reported() {
    // The value of a definition the block does not have.
    let (tables, blocks) = tag_block(1);
    let r = owned_drawing(&tables, &blocks, &block_note(2));
    assert_eq!(texts(&r.document).len(), 1);
    assert!(warned(&r, "attributes of multileaders"), "{:?}", r.warnings);
    // An invisible attribute is left out as the drawing asks, without a word.
    let r = owned_drawing(&tables, &with_flags(&blocks, "1"), &block_note(1));
    assert!(texts(&r.document).is_empty());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    // A block record the drawing does not define.
    let r = owned_drawing(&[], &blocks, &block_note(1));
    assert!(r.document.symbols.is_empty());
    assert!(warned(&r, "whose block is missing"), "{:?}", r.warnings);
}

#[test]
fn the_attributes_of_multileaders_are_limited() {
    // 26 multileaders of 40 attributes: 1,040, past the 1,000 that tests allow.
    let (tables, blocks) = tag_block(40);
    let entities: Vec<(i32, String)> = (0..26).flat_map(|_| block_note(40)).collect();
    let r = owned_drawing(&tables, &blocks, &entities);
    assert_eq!(texts(&r.document).len(), 1000);
    assert!(warned(&r, "attributes in all"), "{:?}", r.warnings);
}

#[test]
fn a_multileader_past_its_limits_is_reported() {
    // Leaders of one line each: 256 are kept. With splines (2) and without lines (0) too.
    let root = [&TWO_LINES[..12], &[(303, "}")]].concat();
    for (leaders, kind, over) in [(256, "1", false), (257, "1", true), (257, "2", true), (257, "0", false)] {
        let e = [NOTE, &root.repeat(leaders), &[(301, "}"), (170, kind), (172, "2")]].concat();
        let r = Parts::entities(&e).open();
        assert_eq!(warned(&r, "256 leaders"), over, "{leaders} of type {kind}: {:?}", r.warnings);
    }
    // Values for one attribute: 4,096 are kept. An application's groups before the multileader's
    // own hold no value.
    let (tables, blocks) = tag_block(1);
    for (values, over) in [(4_096, false), (4_097, true)] {
        let mut e = block_note(1);
        let value = e.split_off(e.len() - 4);
        e.splice(2..2, [(102, "{APP"), (330, "C0"), (302, "note"), (102, "}")].map(|(c, v)| (c, v.to_string())));
        e.extend([(1001, "APP"), (1000, "note")].map(|(c, v)| (c, v.to_string())));
        e.extend(std::iter::repeat_n(value, values).flatten());
        let r = owned_drawing(&tables, &blocks, &e);
        assert_eq!(words(&texts(&r.document)), ["No 0"]);
        assert_eq!(warned(&r, "4,096 attribute values"), over, "{values}: {:?}", r.warnings);
    }
}

// ---------- multilines ----------

/// A red multiline of style `Wall` through (0, 0), (100, 0) and (200, 0), its two lines 5 above and
/// 5 below. `cut`: the first line's gap from 30 to 60 in the first segment. `flags`: group 71.
fn wall(cut: bool, flags: &'static str) -> Tags {
    let mut e = vec![(0, "MLINE"), (8, "0"), (62, "1"), (2, "Wall"), (40, "1"), (70, "1"), (71, flags), (72, "3"), (73, "2")];
    for (i, x) in ["0", "100", "200"].into_iter().enumerate() {
        e.extend([(11, x), (21, "0"), (12, "1"), (22, "0"), (13, "0"), (23, "1")]);
        if cut && i == 0 {
            e.extend([(74, "4"), (41, "5"), (41, "0"), (41, "30"), (41, "60")]);
        } else {
            e.extend([(74, "2"), (41, "5"), (41, "0")]);
        }
        e.extend([(75, "0"), (74, "2"), (41, "-5"), (41, "0"), (75, "0")]);
    }
    e
}

/// Multiline style `Wall` with handle `D1` and style flags `flags`: a blue fill, a green line above
/// and one in the multiline's color below.
fn wall_style(flags: &'static str) -> Tags {
    let mut t = vec![(0, "MLINESTYLE"), (5, "D1"), (100, "AcDbMlineStyle"), (2, "Wall"), (70, flags), (3, ""), (62, "5")];
    t.extend([(51, "90"), (52, "90"), (71, "2"), (49, "0.5"), (62, "3"), (6, "BYLAYER"), (49, "-0.5"), (62, "256"), (6, "BYLAYER")]);
    t
}

#[test]
fn a_multiline_is_its_parallel_lines() {
    // It names no style.
    let mut e = wall(false, "1");
    e.retain(|t| t.0 != 2);
    let r = Parts::entities(&e).open();
    let rails = parts(&r.document);
    let [above, below] = &rails[..] else { panic!("{} parts", rails.len()) };
    assert_extent(&r.document, above, (0.0, 200.0), (5.0, 5.0));
    assert_extent(&r.document, below, (0.0, 200.0), (-5.0, -5.0));
    assert_eq!((stroke(above), stroke(below)), (RED, RED), "without a style, in its own color");
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

#[test]
fn a_multiline_whose_style_is_missing_is_plain_lines_with_a_warning() {
    // A style of its name (2) or handle (340) that the drawing does not define.
    let handle_only = wall(false, "1").into_iter().map(|t| if t.0 == 2 { (340, "D9") } else { t }).collect();
    for e in [wall(false, "1"), handle_only] {
        let r = Parts::entities(&e).open();
        let rails = parts(&r.document);
        assert_eq!(rails.iter().map(|n| stroke(n)).collect::<Vec<_>>(), [RED, RED]);
        assert!(warned(&r, "whose style is missing"), "{:?}", r.warnings);
    }
    // The name finds the style that the handle does not.
    let mut p = Parts::entities(&wall(false, "1"));
    p.entities.push((340, "D9"));
    p.objects = wall_style("0");
    let r = p.open();
    assert_eq!(stroke(&parts(&r.document)[0]), GREEN);
    assert!(!warned(&r, "whose style is missing"), "{:?}", r.warnings);
}

#[test]
fn names_past_the_limit_are_not_reported_as_missing() {
    // A lookup keeps names of up to 1,024 bytes.
    let own = |t: &[(i32, &str)]| t.iter().map(|(c, v)| (*c, v.to_string())).collect::<OwnedTags>();
    for (bytes, long) in [(1024, false), (1025, true)] {
        // The linetype of a multiline style, named (2) or by its handle (340).
        let name: &'static str = Box::leak("L".repeat(bytes).into_boxed_str());
        let by_handle = wall(false, "1").into_iter().map(|t| if t.0 == 2 { (340, "D1") } else { t }).collect();
        for e in [wall(false, "1"), by_handle] {
            let mut p = Parts::entities(&e);
            p.objects = wall_style("0");
            p.objects.iter_mut().filter(|t| t.0 == 6).for_each(|t| t.1 = name);
            let r = p.open();
            assert_eq!(stroke(&parts(&r.document)[0]), if long { RED } else { GREEN });
            assert_eq!(warned(&r, "style has a linetype name longer"), long, "{:?}", r.warnings);
            assert!(!warned(&r, "whose style is missing"), "{:?}", r.warnings);
        }
        // The block of a multileader.
        let (tables, blocks) = tag_block(1);
        let renamed = |t: &[(i32, String)]| t.iter().map(|t| if t.1 == "Tag" { (t.0, "T".repeat(bytes)) } else { t.clone() }).collect::<OwnedTags>();
        let (tables, blocks) = (renamed(&tables), renamed(&blocks));
        let r = owned_drawing(&tables, &blocks, &block_note(1));
        assert_eq!(warned(&r, "whose block has a name longer"), long, "{:?}", r.warnings);
        assert!(!warned(&r, "whose block is missing"), "{:?}", r.warnings);
        // The arrowhead of a leader.
        let mut leader = own(LEADER);
        leader.extend(own(&overrides(&[("41", (1040, "10")), ("341", (1005, "B1"))])));
        let r = owned_drawing(&tables, &blocks, &leader);
        assert_eq!(warned(&r, "arrowhead block has a name longer"), long, "{:?}", r.warnings);
        assert!(!warned(&r, "arrowhead block is missing"), "{:?}", r.warnings);
        // A record without a block is missing one, however long its name is.
        let r = owned_drawing(&tables, &[], &leader);
        assert!(warned(&r, "arrowhead block is missing"), "{:?}", r.warnings);
        assert!(!warned(&r, "has a name longer"), "{:?}", r.warnings);
    }
}

#[test]
fn cuts_in_a_multilines_lines_stay_open() {
    let r = Parts::entities(&wall(true, "1")).open();
    let rails = parts(&r.document);
    let NodeKind::Compound { children, .. } = &rails[0].kind else { panic!("{:?}", rails[0].kind) };
    let [before, after] = &children[..] else { panic!("{} pieces", children.len()) };
    assert_extent(&r.document, before, (0.0, 30.0), (5.0, 5.0));
    assert_extent(&r.document, after, (60.0, 200.0), (5.0, 5.0));
    assert_extent(&r.document, &rails[1], (0.0, 200.0), (-5.0, -5.0));
}

#[test]
fn cuts_are_measured_from_where_a_multilines_line_starts() {
    // The first line starts 10 along its first segment: a cut from 30 to 60 is at 40 to 70.
    let mut e = wall(true, "1");
    let start = e.iter().position(|t| *t == (41, "0")).unwrap();
    e[start].1 = "10";
    let r = Parts::entities(&e).open();
    let rails = parts(&r.document);
    let NodeKind::Compound { children, .. } = &rails[0].kind else { panic!("{:?}", rails[0].kind) };
    let [before, after] = &children[..] else { panic!("{} pieces", children.len()) };
    assert_extent(&r.document, before, (10.0, 40.0), (5.0, 5.0));
    assert_extent(&r.document, after, (70.0, 200.0), (5.0, 5.0));
}

#[test]
fn cuts_in_a_tilted_multiline_are_measured_along_it() {
    // The first segment climbs 75 over its 100, 125 in all: 30 and 60 along it are 24 and 48 from
    // above. The second is level. The first line lies 5 along the miter, so a miter height of 15 also adds 75.
    for (offset, height) in [(2, (31, "75")), (6, (33, "15"))] {
        let mut e = wall(true, "1");
        let climbs: Vec<usize> = e.iter().enumerate().filter(|(_, t)| t.0 == 11 && t.1 != "0").map(|(i, _)| i).collect();
        climbs.into_iter().rev().for_each(|i| e.insert(i + offset, height));
        let r = Parts::entities(&e).open();
        let rails = parts(&r.document);
        let NodeKind::Compound { children, .. } = &rails[0].kind else { panic!("{:?}", rails[0].kind) };
        let [before, after] = &children[..] else { panic!("{} pieces", children.len()) };
        assert_extent(&r.document, before, (0.0, 24.0), (5.0, 5.0));
        assert_extent(&r.document, after, (48.0, 200.0), (5.0, 5.0));
    }
}

#[test]
fn a_multilines_cut_fill_is_reported() {
    // The parameters of the first line's fill, without a cut and from 30 to 60.
    let own = [vec![(75, "1"), (42, "0")], vec![(75, "3"), (42, "0"), (42, "30"), (42, "60")]];
    for (params, cut) in own.into_iter().zip([false, true]) {
        let mut e = wall(false, "1");
        let at = e.iter().position(|t| t.0 == 75).unwrap();
        e.splice(at..=at, params);
        let mut p = Parts::entities(&e);
        p.objects = wall_style("1");
        let r = p.open();
        assert_eq!(warned(&r, "come in uncut"), cut, "{:?}", r.warnings);
    }
}

#[test]
fn a_multilines_style_fills_joins_and_caps_it() {
    // Filled (1), joints (2), a line across the start (16), an arc around the end (1024).
    let mut p = Parts::entities(&wall(false, "1"));
    p.objects = wall_style("1043");
    let r = p.open();
    let all = parts(&r.document);
    let [area, above, below, low, high] = &all[..] else { panic!("{} parts", all.len()) };
    assert_eq!((fill(area), stroke(above), stroke(below)), (BLUE, GREEN, RED));
    assert_extent(&r.document, area, (0.0, 205.0), (-5.0, 5.0));
    // Each half of the joint, the line and the arc has the color of the line it starts from.
    for (half, color, y) in [(low, RED, (-5.0, 0.0)), (high, GREEN, (0.0, 5.0))] {
        assert_eq!(stroke(half), color);
        let NodeKind::Compound { children, .. } = &half.kind else { panic!("{:?}", half.kind) };
        let [joint, line, arc] = &children[..] else { panic!("{} pieces", children.len()) };
        assert_extent(&r.document, joint, (100.0, 100.0), y);
        assert_extent(&r.document, line, (0.0, 0.0), y);
        assert_extent(&r.document, arc, (200.0, 205.0), y);
    }

    // The multiline can leave out the caps of its start (4) and of its end (8).
    let mut p = Parts::entities(&wall(false, "13"));
    p.objects = wall_style("1043");
    let r = p.open();
    let all = parts(&r.document);
    let [area, _, _, low, high] = &all[..] else { panic!("{} parts", all.len()) };
    assert_extent(&r.document, area, (0.0, 200.0), (-5.0, 5.0));
    assert_extent(&r.document, low, (100.0, 100.0), (-5.0, 0.0));
    assert_extent(&r.document, high, (100.0, 100.0), (0.0, 5.0));

    // Lines that look the same share whole joints and arcs.
    let mut p = Parts::entities(&wall(false, "1"));
    p.objects = wall_style("1026").into_iter().map(|t| if t == (62, "3") { (62, "256") } else { t }).collect();
    let r = p.open();
    let all = parts(&r.document);
    let [_, _, ends] = &all[..] else { panic!("{} parts", all.len()) };
    assert_eq!(stroke(ends), RED);
    assert_extent(&r.document, ends, (100.0, 205.0), (-5.0, 5.0));
}

#[test]
fn a_multilines_style_handle_goes_before_its_name() {
    let mut p = Parts::entities(&wall(false, "1"));
    p.entities.push((340, "D2"));
    p.objects = wall_style("0");
    p.objects.extend([
        (0, "MLINESTYLE"),
        (5, "D2"),
        (100, "AcDbMlineStyle"),
        (2, "Other"),
        (70, "0"),
        (49, "0.5"),
        (62, "5"),
        (49, "-0.5"),
        (62, "5"),
    ]);
    let r = p.open();
    let rails = parts(&r.document);
    assert_eq!(rails.iter().map(|n| stroke(n)).collect::<Vec<_>>(), [BLUE, BLUE]);
}

#[test]
fn a_closed_multiline_closes_its_lines_and_fills_between_them() {
    // A square of 100 with its lines 10 in and out along the corners' bisectors.
    let mut e = vec![(0, "MLINE"), (8, "0"), (2, "Wall"), (70, "1"), (71, "3")];
    for (x, y, mx, my) in [("0", "0", "-1", "-1"), ("100", "0", "1", "-1"), ("100", "100", "1", "1"), ("0", "100", "-1", "1")] {
        e.extend([(11, x), (21, y), (13, mx), (23, my), (74, "2"), (41, "10"), (41, "0"), (75, "0"), (74, "2"), (41, "-10"), (41, "0"), (75, "0")]);
    }
    let mut p = Parts::entities(&e);
    p.objects = wall_style("1041");
    let r = p.open();
    let all = parts(&r.document);
    let [area, outer, inner] = &all[..] else { panic!("{} parts, caps included?", all.len()) };
    for (n, side) in [(outer, (-10.0, 110.0)), (inner, (10.0, 90.0))] {
        assert_extent(&r.document, n, side, side);
        assert!(matches!(elements(n).last(), Some(PathEl::ClosePath)), "{:?}", elements(n));
    }
    let NodeKind::Compound { children, .. } = &area.kind else { panic!("{:?}", area.kind) };
    let [a, b] = &children[..] else { panic!("{} outlines", children.len()) };
    let area_of = |n: &Node| BezPath::from_vec(elements(n)).area();
    assert!(area_of(a) * area_of(b) < 0.0, "one outline runs the other way round, a hole in the other");
}

#[test]
fn damaged_multilines_are_left_out_or_cut_short() {
    let line = [(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "9"), (21, "9")];
    // The second vertex has one line fewer.
    let mut e = line.to_vec();
    e.extend([(0, "MLINE"), (11, "0"), (21, "0"), (23, "1"), (74, "1"), (41, "5"), (74, "1"), (41, "-5")]);
    e.extend([(11, "50"), (21, "0"), (23, "1"), (74, "1"), (41, "5")]);
    let r = Parts::entities(&e).open();
    assert_eq!(art_len(&r.document), 1);
    assert!(warned(&r, "points or lines are missing"), "{:?}", r.warnings);
    // A multiline has 16 lines at most.
    let mut e = vec![(0, "MLINE")];
    for x in ["0", "50"] {
        e.extend([(11, x), (21, "0"), (23, "1")]);
        e.extend([[(74, "1"), (41, "5")]; 20].concat());
    }
    let r = Parts::entities(&e).open();
    assert_eq!(parts(&r.document).len(), 16);
    assert!(warned(&r, "16 lines"), "{:?}", r.warnings);
}

#[test]
fn the_names_multilines_copy_are_limited() {
    // Two lines on a layer with a name of 10,000 bytes: up to 5 parts copy it, so the second
    // multiline goes past the 64 KB that tests allow.
    let one: OwnedTags = wall(false, "1").into_iter().map(|(c, v)| (c, if c == 8 { "L".repeat(10_000) } else { v.to_string() })).collect();
    let r = owned_drawing(&[], &[], &one);
    assert_eq!((art_len(&r.document), warned(&r, "256 MB")), (1, false));
    let r = owned_drawing(&[], &[], &[one.clone(), one].concat());
    assert_eq!((art_len(&r.document), warned(&r, "256 MB")), (1, true));
}

#[test]
fn a_blocks_hidden_multilines_take_no_names() {
    // A multiline in each of two blocks, on layers with names of 10,000 bytes, the first one off:
    // counted together their names go past the 64 KB that tests allow.
    let own = |t: &[(i32, &str)]| t.iter().map(|(c, v)| (*c, v.to_string())).collect::<OwnedTags>();
    let mut tables = own(&[(0, "TABLE"), (2, "LAYER")]);
    let (mut blocks, mut inserts) = (vec![], vec![]);
    for (block, layer, color) in [("Survey", "H", "-1"), ("Mark", "S", "1")] {
        let layer = layer.repeat(10_000);
        tables.extend(own(&[(0, "LAYER"), (2, layer.as_str()), (70, "0"), (62, color), (6, "CONTINUOUS")]));
        blocks.extend(own(&[(0, "BLOCK"), (8, "0"), (2, block), (70, "0"), (10, "0"), (20, "0")]));
        blocks.extend(wall(false, "1").into_iter().map(|(c, v)| (c, if c == 8 { layer.clone() } else { v.to_string() })));
        blocks.extend(own(&[(0, "ENDBLK")]));
        inserts.extend(own(&[(0, "INSERT"), (8, "0"), (2, block), (10, "0"), (20, "0")]));
    }
    tables.extend(own(&[(0, "ENDTAB")]));
    let r = owned_drawing(&tables, &blocks, &inserts);
    assert_eq!(r.document.symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Mark"]);
    assert!(!warned(&r, "256 MB"), "{:?}", r.warnings);
}

#[test]
fn the_names_multilines_copy_count_in_upper_case() {
    // A linetype of 1,024 bytes that takes 1,536 in upper case, as the parts keep it: up to 5 parts
    // of a multiline copy it, so 8 of the 10 multilines fit in the 64 KB that tests allow.
    let long: &'static str = "\u{149}".repeat(512).leak();
    let mut p = Parts::entities(&wall(false, "1").repeat(10));
    p.objects = wall_style("0");
    p.objects.iter_mut().filter(|t| t.0 == 6).for_each(|t| t.1 = long);
    let r = p.open();
    assert_eq!((art_len(&r.document), warned(&r, "256 MB")), (8, true));
}

// ---------- the rest ----------

#[test]
fn the_path_points_of_annotations_are_limited() {
    // A plus is 4 path elements: 1,000 of them are the 4,000 that tests allow.
    for (points, over) in [(1_000, false), (1_001, true)] {
        let mut p = Parts::entities(&[(0, "POINT"), (8, "0"), (10, "50"), (20, "60")].repeat(points));
        p.header = vec![(9, "$PDMODE"), (70, "2"), (9, "$PDSIZE"), (40, "4")];
        let r = p.open();
        assert_eq!((art_len(&r.document), warned(&r, "path points in all")), (1_000, over));
    }
}

#[test]
fn a_blocks_hidden_annotations_do_not_count() {
    // 1,000 pluses on a layer that is off, which the block does not draw, then one in another block.
    let mut p = Parts::entities(&[(0, "INSERT"), (8, "0"), (2, "Survey"), (10, "0"), (20, "0")]);
    p.entities.extend([(0, "INSERT"), (8, "0"), (2, "Mark"), (10, "0"), (20, "0")]);
    p.header = vec![(9, "$PDMODE"), (70, "2"), (9, "$PDSIZE"), (40, "4")];
    p.tables = vec![(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, "Off"), (70, "0"), (62, "-1"), (6, "CONTINUOUS"), (0, "ENDTAB")];
    p.blocks = vec![(0, "BLOCK"), (8, "0"), (2, "Survey"), (70, "0"), (10, "0"), (20, "0")];
    p.blocks.extend([(0, "POINT"), (8, "Off"), (10, "50"), (20, "60")].repeat(1_000));
    p.blocks.extend([(0, "ENDBLK"), (0, "BLOCK"), (8, "0"), (2, "Mark"), (70, "0"), (10, "0"), (20, "0")]);
    p.blocks.extend([(0, "POINT"), (8, "0"), (10, "50"), (20, "60"), (0, "ENDBLK")]);
    let r = p.open();
    assert_eq!(r.document.symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Mark"]);
    assert!(!warned(&r, "path points in all"), "{:?}", r.warnings);
}

#[test]
fn the_first_layer_of_a_name_says_whether_a_blocks_points_show() {
    let mut p = Parts::entities(&[(0, "INSERT"), (8, "0"), (2, "Mark"), (10, "0"), (20, "0")]);
    p.tables = vec![(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, "Walls"), (70, "0"), (62, "1"), (6, "CONTINUOUS")];
    p.tables.extend([(0, "LAYER"), (2, "WALLS"), (70, "0"), (62, "-1"), (6, "CONTINUOUS"), (0, "ENDTAB")]);
    p.blocks = vec![(0, "BLOCK"), (8, "0"), (2, "Mark"), (70, "0"), (10, "0"), (20, "0")];
    p.blocks.extend([(0, "POINT"), (8, "Walls"), (10, "50"), (20, "60"), (0, "ENDBLK")]);
    p.header = vec![(9, "$PDMODE"), (70, "2"), (9, "$PDSIZE"), (40, "4")];
    assert_eq!(p.open().document.symbols.len(), 1);
}

#[test]
fn merged_layers_hide_and_lock_the_group_of_an_entitys_parts() {
    // A leader's line and arrowhead on a layer that is off, locked or neither.
    for (name, flags, color, state) in [("Off", "0", "-1", (false, false)), ("Locked", "4", "1", (true, true)), ("Notes", "0", "1", (true, false))] {
        let mut p = Parts::entities(LEADER);
        p.entities.extend(overrides(&[("41", (1040, "12"))]));
        p.entities.iter_mut().filter(|t| t.0 == 8).for_each(|t| t.1 = name);
        p.tables = vec![(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, name), (70, flags), (62, color), (6, "CONTINUOUS"), (0, "ENDTAB")];
        let r = p.open_with(ImportOptions { merge_layers: true, ..ImportOptions::default() });
        let art = art(&r.document);
        let [group] = &art[..] else { panic!("{} objects on {name}", art.len()) };
        assert_eq!((group.visible, group.locked), state, "{name}");
        let NodeKind::Group { children, .. } = &group.kind else { panic!("not a group: {:?}", group.kind) };
        assert_eq!(children.iter().map(|n| (n.visible, n.locked)).collect::<Vec<_>>(), [(true, false); 2], "{name}");
    }
}

#[test]
fn parts_left_ungrouped_at_the_object_limit_are_reported() {
    // A leader's line and arrowhead, then arrays of 110,000 lines, past the 100,000 objects that
    // tests allow: none is left for the leader's group.
    let mut p = Parts::entities(LEADER);
    p.entities.extend(overrides(&[("41", (1040, "12"))]));
    p.blocks = vec![(0, "BLOCK"), (8, "0"), (2, "*U1"), (70, "1"), (10, "0"), (20, "0")];
    p.blocks.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "1"), (21, "0"), (0, "ENDBLK")]);
    let array = [(0, "INSERT"), (8, "0"), (2, "*U1"), (10, "0"), (20, "0"), (70, "100"), (71, "100"), (44, "2"), (45, "2")];
    p.entities.extend(array.repeat(11));
    let r = p.open();
    let art = art(&r.document);
    let kinds: Vec<bool> = art.iter().take(2).map(|n| matches!(n.kind, NodeKind::Path { .. })).collect();
    assert_eq!(kinds, [true, true], "the line, then the arrowhead");
    assert!(warned(&r, "are not grouped"), "{:?}", r.warnings);
}

#[test]
fn a_helix_is_its_spline_seen_from_above() {
    let mut e = vec![(0, "HELIX"), (8, "0"), (100, "AcDbSpline"), (70, "8"), (71, "3")];
    e.extend(["0", "0", "0", "0", "1", "1", "1", "1"].map(|k| (40, k)));
    for (x, y) in [("0", "0"), ("0", "40"), ("60", "40"), ("60", "0")] {
        e.extend([(10, x), (20, y), (30, "7")]);
    }
    e.extend([(100, "AcDbHelix"), (90, "29"), (10, "500"), (20, "500"), (40, "30"), (41, "1")]);
    let r = Parts::entities(&e).open();
    assert_extent(&r.document, &art_only(&r.document), (0.0, 60.0), (0.0, 30.0));
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    // One without a spline can't be drawn, and is reported.
    let r = Parts::entities(&[(0, "LINE"), (10, "0"), (20, "0"), (11, "9"), (21, "9"), (0, "HELIX"), (8, "0")]).open();
    assert_eq!(art_len(&r.document), 1);
    assert!(warned(&r, "HELIX"), "{:?}", r.warnings);
}

#[test]
fn a_part_out_of_range_leaves_the_whole_entity_out() {
    let mut e = vec![(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "9"), (21, "9")];
    e.extend([(0, "LEADER"), (8, "0"), (10, "0"), (20, "0"), (10, "2e12"), (20, "0")]);
    let r = Parts::entities(&e).open();
    assert_eq!(art_len(&r.document), 1, "no arrowhead without its line: {:?}", r.warnings);
}
