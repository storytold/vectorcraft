//! External references: the drawing a reference names drawn where it is inserted, with its own
//! layers and blocks; references found by a given path; missing ones listed; nesting, cycles and
//! overlays; drawings in another unit.

use std::cell::RefCell;
use std::collections::HashMap;

use craft_geom::Point;
use kurbo::ParamCurve;
use vectorcraft_color::Paint;
use vectorcraft_doc::cancel::{CancelToken, scope};
use vectorcraft_doc::source::SourceError;
#[cfg(not(target_family = "wasm"))]
use vectorcraft_doc::source::with_free;
use vectorcraft_doc::{Document, Node, NodeKind, Unit};

#[cfg(not(target_family = "wasm"))]
use super::xref::TOO_MANY_REPEATS;
use super::*;

/// A DXF file: `header` variables, `tables`, `blocks` and `entities`, each `(code, value)` pairs.
fn drawing(header: &[(i32, &str)], tables: &[(i32, &str)], blocks: &[(i32, &str)], entities: &[(i32, &str)]) -> Vec<u8> {
    let mut p: Vec<(i32, &str)> = vec![(0, "SECTION"), (2, "HEADER")];
    p.extend_from_slice(header);
    p.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "TABLES")]);
    p.extend_from_slice(tables);
    p.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "BLOCKS")]);
    p.extend_from_slice(blocks);
    p.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "ENTITIES")]);
    p.extend_from_slice(entities);
    p.extend([(0, "ENDSEC"), (0, "EOF")]);
    p.iter().map(|(c, v)| format!("{c:>3}\n{v}\n")).collect::<String>().into_bytes()
}

/// An external reference block `name` naming `path`, with group 70 `flags` (4: attached, 12: an
/// overlay).
fn xref_block<'a>(name: &'a str, path: &'a str, flags: &'a str) -> Vec<(i32, &'a str)> {
    vec![(0, "BLOCK"), (8, "0"), (2, name), (70, flags), (10, "0"), (20, "0"), (3, name), (1, path), (0, "ENDBLK")]
}

fn insert(name: &'static str, x: &'static str, y: &'static str) -> Vec<(i32, &'static str)> {
    vec![(0, "INSERT"), (8, "0"), (2, name), (10, x), (20, y)]
}

/// A layer table of `name` in colour index `color`.
fn layer(name: &'static str, color: &'static str) -> Vec<(i32, &'static str)> {
    vec![(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, name), (70, "0"), (62, color), (6, "CONTINUOUS"), (0, "ENDTAB")]
}

/// A line 10 units along x from the origin on layer `Walls`, its colour the layer's.
const WALL: &[(i32, &str)] = &[(0, "LINE"), (8, "Walls"), (10, "0"), (20, "0"), (11, "10"), (21, "0")];

/// A host drawing whose layer `Walls` is red, inserting reference `Plan` (`plan.dxf`) at 100, 50.
fn host(flags: &'static str) -> Vec<u8> {
    drawing(&[], &layer("Walls", "1"), &xref_block("Plan", "plan.dxf", flags), &insert("Plan", "100", "50"))
}

/// `plan.dxf`: its own layer `Walls`, green, holding [`WALL`].
fn plan() -> Vec<u8> {
    drawing(&[], &layer("Walls", "3"), &[], WALL)
}

/// Files by path relative to `/x/`; the reads asked for, with the drawing they were
/// asked from.
struct Disk {
    files: HashMap<&'static str, Vec<u8>>,
    asked: RefCell<Vec<(String, Option<String>)>>,
}

impl Disk {
    fn new(files: &[(&'static str, Vec<u8>)]) -> Self {
        Disk { files: files.iter().cloned().collect(), asked: RefCell::new(vec![]) }
    }

    fn read(&self, stored: &str, from: Option<&str>, max: u64) -> XrefFile {
        self.asked.borrow_mut().push((stored.to_string(), from.map(str::to_string)));
        let folder = from.and_then(|p| p.strip_prefix("/x/")).and_then(|p| p.rsplit_once('/')).map(|(folder, _)| folder);
        let path = match folder {
            Some(folder) if !stored.starts_with('/') => format!("{folder}/{stored}"),
            _ => stored.to_string(),
        };
        match self.files.get(path.as_str()) {
            Some(b) if b.len() as u64 > max => XrefFile::TooLarge { path: format!("/x/{path}") },
            Some(b) => XrefFile::in_memory(format!("/x/{path}"), b.clone()),
            None => XrefFile::NotFound,
        }
    }

    fn import(&self, bytes: &[u8], o: &ImportOptions) -> Imported {
        let read = |s: &str, f: Option<&str>, m: u64| self.read(s, f, m);
        // A given path's read is recorded as asked from `<given>`.
        let given = |s: &str, m: u64| self.read(s, Some("<given>"), m);
        // `/x/alias/` is another path to `/x/`.
        let identity = |p: &str| p.replace("/alias/", "/");
        import_with(bytes, o, &Xrefs { path: Some("/x/host.dxf"), read: &read, given: &given, identity: &identity }).unwrap()
    }
}

/// Points at 1:1, not centred: drawing (x, y) lands at document (x, artboard height − y).
fn points() -> ImportOptions {
    ImportOptions { unit: Some(Unit::Points), scale: Some(1.0), center: false, ..ImportOptions::default() }
}

fn symbol<'d>(doc: &'d Document, name: &str) -> &'d Node {
    &doc.symbols.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("no symbol {name}: {:?}", names(doc))).art
}

fn names(doc: &Document) -> Vec<&str> {
    doc.symbols.iter().map(|s| s.name.as_str()).collect()
}

/// The ends of a path's first segment.
fn ends(n: &Node) -> (Point, Point) {
    let NodeKind::Path { path, .. } = &n.kind else { panic!("not a path: {:?}", n.kind) };
    let s = path.to_bezpath().segments().next().unwrap();
    (s.eval(0.0), s.eval(1.0))
}

fn stroke(n: &Node) -> [u8; 4] {
    match n.appearance.stroke().map(|s| &s.paint) {
        Some(Paint::Solid { color, .. }) => color.to_rgba8(1.0),
        other => panic!("not a solid stroke: {other:?}"),
    }
}

/// The one symbol instance of `doc` and its transform.
fn instance(doc: &Document) -> (String, craft_geom::Affine) {
    let mut out = vec![];
    doc.walk(|n| {
        if let NodeKind::SymbolInstance { symbol, xf } = &n.kind {
            out.push((symbol.clone(), *xf));
        }
    });
    let [one] = &out[..] else { panic!("{out:?}") };
    one.clone()
}

#[test]
fn an_external_reference_draws_the_drawing_it_names_with_its_own_layers() {
    let disk = Disk::new(&[("plan.dxf", plan())]);
    let r = disk.import(&host("4"), &points());
    assert_eq!(r.missing_xrefs, vec![]);
    assert!(r.warnings.iter().all(|w| !w.contains("external")), "{:?}", r.warnings);
    // Found from the imported drawing's folder.
    assert_eq!(disk.asked.borrow().as_slice(), &[("plan.dxf".to_string(), Some("/x/host.dxf".to_string()))]);
    let doc = &r.document;
    let (name, xf) = instance(doc);
    assert_eq!(name, "Plan");
    let (a, b) = ends(symbol(doc, "Plan"));
    let h = doc.artboards[0].rect.height();
    assert!((xf * a).distance(Point::new(100.0, h - 50.0)) < 1e-9, "{:?}", xf * a);
    assert!((xf * b).distance(Point::new(110.0, h - 50.0)) < 1e-9, "{:?}", xf * b);
    // Its layer Walls is its own (green), not the host's Walls (red).
    assert_eq!(stroke(symbol(doc, "Plan")), [0, 255, 0, 255]);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn a_later_alias_draws_the_rewritten_file() {
    use std::sync::Arc;
    use vectorcraft_doc::source::OpenFile;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plan.dxf");
    std::fs::write(&path, plan()).unwrap();
    let mut longer = WALL.to_vec();
    longer[4].1 = "100";
    let revised = drawing(&[], &layer("Walls", "3"), &[], &longer);
    let read = |stored: &str, _: Option<&str>, _: u64| {
        if stored == "./plan.dxf" {
            std::fs::write(&path, &revised).unwrap();
        }
        let file = OpenFile::open(&path).unwrap();
        XrefFile::Read { path: stored.into(), file: XrefData::Disk(Arc::new(file)) }
    };
    let identity = |path: &str| path.trim_start_matches("./").to_owned();
    let xrefs = Xrefs { read: &read, identity: &identity, ..Xrefs::none() };
    let blocks = [xref_block("A", "plan.dxf", "4"), xref_block("B", "./plan.dxf", "4")].concat();
    let host = drawing(&[], &[], &blocks, &[insert("A", "0", "0"), insert("B", "0", "20")].concat());
    let r = import_with(&host, &points(), &xrefs).unwrap();
    let (a, b) = ends(symbol(&r.document, "A"));
    let (c, d) = ends(symbol(&r.document, "B"));
    assert!(c.distance(d) > a.distance(b));
}

#[test]
fn fitting_after_a_scale_refusal_reads_the_reference_once() {
    let disk = Disk::new(&[("plan.dxf", plan())]);
    let read = |stored: &str, from: Option<&str>, max: u64| disk.read(stored, from, max);
    let xrefs = Xrefs { path: Some("/x/host.dxf"), read: &read, ..Xrefs::none() };
    let o = ImportOptions { scale: Some(1e-6), ..points() };
    let (imported, refused) = import_or_fitted(Source::Borrowed(&host("4")), &o, &xrefs).unwrap();

    assert!(refused.is_some());
    assert_eq!(names(&imported.document), ["Plan"]);
    assert_eq!(disk.asked.borrow().len(), 1);
}

#[test]
fn referenced_regions_keep_their_drawings_binary_data_when_handles_collide() {
    const REGION: &[(i32, &str)] = &[(0, "REGION"), (5, "2A"), (8, "0"), (100, "AcDbModelerGeometry"), (290, "0")];
    let with_region = |blocks: &[(i32, &str)], entities: &[(i32, &str)], size: f64| {
        let bytes = drawing(&[(9, "$ACADVER"), (1, "AC1027")], &[], blocks, entities);
        let text = String::from_utf8(bytes).unwrap();
        let mut text = text.strip_suffix("  0\nEOF\n").unwrap().to_string();
        text.push_str("  0\nSECTION\n  2\nACDSDATA\n");
        for (code, value) in super::tests_region::square_acds(0.0, size) {
            text.push_str(&format!("{code:>3}\n{value}\n"));
        }
        text.push_str("  0\nENDSEC\n  0\nEOF\n");
        text.into_bytes()
    };
    let width = |node: &Node| {
        assert!(matches!(&node.kind, NodeKind::Path { .. }), "{:?}", node.kind);
        assert!(node.appearance.fill().is_some_and(|f| !f.paint.is_none()), "regions are filled");
        assert!(node.appearance.stroke().is_none_or(|s| s.paint.is_none()), "regions have no stroke");
        node.geometric_bounds().unwrap().width()
    };
    for nested in [false, true] {
        // Cover model-space records, symbol blocks, and blocks drawn as grouped art.
        for block in [None, Some("Shape"), Some("*U1")] {
            let child = match block {
                None => with_region(&[], REGION, 10.0),
                Some(name) => {
                    let mut blocks = vec![(0, "BLOCK"), (2, name), (70, "0"), (10, "0"), (20, "0")];
                    blocks.extend_from_slice(REGION);
                    blocks.push((0, "ENDBLK"));
                    with_region(&blocks, &insert(name, "0", "0"), 10.0)
                }
            };
            let files = if nested {
                let plan = drawing(&[], &[], &xref_block("Rooms", "rooms.dxf", "4"), &insert("Rooms", "0", "0"));
                vec![("plan.dxf", plan), ("rooms.dxf", child)]
            } else {
                vec![("plan.dxf", child)]
            };
            let mut entities = REGION.to_vec();
            entities.extend(insert("Plan", "100", "50"));
            let host = with_region(&xref_block("Plan", "plan.dxf", "4"), &entities, 40.0);
            let r = Disk::new(&files).import(&host, &points());
            assert!(r.missing_xrefs.is_empty());
            assert!(r.warnings.is_empty(), "{:?}", r.warnings);
            let prefix = if nested { "Plan|Rooms" } else { "Plan" };
            let name = match block {
                Some("Shape") => format!("{prefix}|Shape"),
                _ => prefix.to_string(),
            };
            let child_width = width(symbol(&r.document, &name));
            let mut host_widths = vec![];
            r.document.walk(|n| {
                if matches!(&n.kind, NodeKind::Path { .. }) {
                    host_widths.push(width(n));
                }
            });
            let [host_width] = host_widths[..] else { panic!("{host_widths:?}") };
            assert!(host_width > child_width * 3.0, "host and {name} must use different data: {host_width}, {child_width}");
            assert!((child_width - 10.0).abs() < 1e-9, "{name}: {child_width}");
            assert!((host_width - 40.0).abs() < 1e-9, "host: {host_width}");
        }
    }
}

#[test]
fn referenced_leaders_use_their_drawings_blocks_and_points_the_hosts_style() {
    // Block record A1 is `Dot` in the reference and `HostDot` in the host.
    let record = |name: &'static str| vec![(0, "TABLE"), (2, "BLOCK_RECORD"), (0, "BLOCK_RECORD"), (5, "A1"), (2, name), (0, "ENDTAB")];
    let block = |name: &'static str| {
        let mut b = vec![(0, "BLOCK"), (8, "0"), (2, name), (70, "0"), (10, "0"), (20, "0")];
        b.extend([(0, "LINE"), (8, "0"), (10, "-1"), (20, "0"), (11, "0"), (21, "0"), (0, "ENDBLK")]);
        b
    };
    let style = |mode: &'static str| vec![(9, "$PDMODE"), (70, mode), (9, "$PDSIZE"), (40, "4")];
    let mut art = vec![(0, "LEADER"), (8, "0"), (10, "0"), (20, "0"), (10, "100"), (20, "0")];
    art.extend([(1001, "ACAD"), (1000, "DSTYLE"), (1002, "{"), (1070, "41"), (1040, "10"), (1070, "341"), (1005, "A1"), (1002, "}")]);
    // The reference hides its points; the host shows a plus reaching 4 each way.
    art.extend([(0, "POINT"), (8, "0"), (10, "50"), (20, "50")]);
    let child = drawing(&style("1"), &record("Dot"), &block("Dot"), &art);
    let mut blocks = xref_block("Plan", "plan.dxf", "4");
    blocks.extend(block("HostDot"));
    let host = drawing(&style("2"), &record("HostDot"), &blocks, &insert("Plan", "0", "0"));
    let r = Disk::new(&[("plan.dxf", child)]).import(&host, &points());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let mut names = names(&r.document);
    names.sort_unstable();
    assert_eq!(names, ["Plan", "Plan|Dot"]);
    let plan = symbol(&r.document, "Plan").children().unwrap();
    let [_, plus] = &plan[..] else { panic!("{} objects", plan.len()) };
    let b = plus.geometric_bounds().unwrap();
    assert!((b.width() - 8.0).abs() < 1e-9 && (b.height() - 8.0).abs() < 1e-9, "{b:?}");
}

/// The texts in `n`.
fn words(n: &Node) -> Vec<String> {
    match &n.kind {
        NodeKind::Text(t) => vec![t.plain_text()],
        _ => n.children().into_iter().flatten().flat_map(|c| words(c)).collect(),
    }
}

#[test]
fn a_references_attributes_show_as_the_host_says() {
    let mode = |mode: &'static str| vec![(9, "$ATTMODE"), (70, mode)];
    // A block of a line and two constant attributes, the second one invisible. Its insert has an
    // attribute on layer 0 and one on the reference's own layer `Notes`, which is off.
    let mut block = vec![(0, "BLOCK"), (8, "0"), (2, "Tag"), (70, "2"), (10, "0"), (20, "0")];
    block.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "9"), (21, "0")]);
    for (text, tag, flags) in [("fixed", "A", "2"), ("fixed too", "B", "3")] {
        block.extend([(0, "ATTDEF"), (8, "0"), (10, "3"), (20, "1"), (40, "2"), (1, text), (2, tag), (70, flags)]);
    }
    block.push((0, "ENDBLK"));
    let mut art = vec![(0, "INSERT"), (8, "0"), (66, "1"), (2, "Tag"), (10, "0"), (20, "0")];
    for (text, tag, layer) in [("own", "C", "0"), ("off", "D", "Notes")] {
        art.extend([(0, "ATTRIB"), (8, layer), (10, "3"), (20, "5"), (40, "2"), (1, text), (2, tag), (70, "1")]);
    }
    art.push((0, "SEQEND"));
    let cases: [(&'static str, &'static str, &[&str]); 3] = [("2", "0", &["fixed", "fixed too", "own"]), ("1", "2", &["fixed"]), ("0", "2", &[])];
    for (host, reference, want) in cases {
        let child = drawing(&mode(reference), &layer("Notes", "-1"), &block, &art);
        let host = drawing(&mode(host), &[], &xref_block("Plan", "plan.dxf", "4"), &insert("Plan", "0", "0"));
        let r = Disk::new(&[("plan.dxf", child)]).import(&host, &points());
        let mut texts: Vec<String> = ["Plan", "Plan|Tag"].iter().flat_map(|name| words(symbol(&r.document, name))).collect();
        texts.sort_unstable();
        assert_eq!(texts, want, "{:?}", r.warnings);
    }
}

#[test]
fn attributes_repeat_the_constants_of_the_drawing_read_not_of_a_saved_copy() {
    // A block of a line and constant attributes of the tag `A`, each a text and its layer.
    let block = |name: &'static str, flags: &'static str, path: &[(i32, &'static str)], constants: &[(&'static str, &'static str)]| {
        let mut b = vec![(0, "BLOCK"), (8, "0"), (2, name), (70, flags), (10, "0"), (20, "0")];
        b.extend_from_slice(path);
        b.extend([(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, "9"), (21, "0")]);
        for (text, layer) in constants {
            b.extend([(0, "ATTDEF"), (8, *layer), (10, "3"), (20, "1"), (40, "2"), (1, *text), (2, "A"), (70, "2")]);
        }
        b.push((0, "ENDBLK"));
        b
    };
    let child = drawing(&[], &layer("Off", "-1"), &block("Tag", "2", &[], &[("new", "0"), ("off", "Off")]), WALL);
    // The host saved both blocks with a constant that the drawing read no longer has.
    let mut blocks = block("Plan", "4", &[(3, "Plan"), (1, "plan.dxf")], &[("old", "0")]);
    blocks.extend(block("Plan|Tag", "18", &[], &[("old", "0")]));
    // Whether the drawing is found, and whether the insert's attribute comes in.
    let cases = [
        ("Plan", "old", true, true),
        ("Plan|Tag", "old", true, true),
        ("Plan|Tag", "new", true, false),
        ("Plan|Tag", "off", true, true),
        // Without the drawing, the reference shows nothing and the saved copy of its block shows.
        ("Plan", "old", false, true),
        ("Plan|Tag", "old", false, false),
    ];
    for (name, text, found, kept) in cases {
        let mut insert = vec![(0, "INSERT"), (8, "0"), (66, "1"), (2, name), (10, "0"), (20, "0")];
        insert.extend([(0, "ATTRIB"), (8, "0"), (10, "3"), (20, "5"), (40, "2"), (1, text), (2, "A"), (70, "0"), (0, "SEQEND")]);
        let host = drawing(&[], &[], &blocks, &insert);
        let files = [("plan.dxf", child.clone())];
        let r = Disk::new(if found { &files } else { &[] }).import(&host, &points());
        let own: Vec<String> = r.document.layers.iter().flat_map(|l| words(l)).collect();
        let want: &[&str] = if kept { &[text] } else { &[] };
        assert_eq!(own, want, "{text} of an insert of {name}, drawing found: {found}: {:?}", r.warnings);
    }
}

#[test]
fn the_names_a_references_multilines_copy_count_its_own_name() {
    // 40 multilines of two lines in a reference with a name of 500 bytes, which goes before the
    // layer (but layer 0) and the linetype (but the keywords) of every part: up to 5 a multiline,
    // so about 100 KB of names against the 64 KB that tests allow.
    let long: &'static str = "P".repeat(500).leak();
    for (layer, linetype, over) in [("Walls", "BYLAYER", true), ("0", "Dashed", true), ("0", "BYLAYER", false)] {
        let mut one = vec![(0, "MLINE"), (8, layer), (6, linetype), (2, "Wall"), (70, "1"), (71, "1")];
        for x in ["0", "100"] {
            one.extend([(11, x), (21, "0"), (12, "1"), (22, "0"), (13, "0"), (23, "1")]);
            one.extend([(74, "2"), (41, "5"), (41, "0"), (75, "0"), (74, "2"), (41, "-5"), (41, "0"), (75, "0")]);
        }
        let child = drawing(&[], &[], &[], &one.repeat(40));
        let host = drawing(&[], &[], &xref_block(long, "plan.dxf", "4"), &insert(long, "0", "0"));
        let r = Disk::new(&[("plan.dxf", child)]).import(&host, &points());
        let warned = r.warnings.iter().any(|w| w.contains("layer and linetype names"));
        assert_eq!(warned, over, "{layer} {linetype}: {:?}", r.warnings);
        let drawn = symbol(&r.document, long).children().unwrap().len();
        assert_eq!(drawn < 40, over, "{drawn} on {layer} in {linetype}");
        assert!(drawn > 1, "the first ones come in");
    }
}

#[test]
fn a_reference_not_found_is_listed_and_left_out() {
    let disk = Disk::new(&[]);
    let r = disk.import(&host("4"), &points());
    assert_eq!(r.missing_xrefs, vec![Xref { name: "Plan".into(), path: "plan.dxf".into() }]);
    assert!(r.warnings.iter().any(|w| w.contains("`Plan` (plan.dxf) wasn't found")), "{:?}", r.warnings);
    assert!(r.document.symbols.is_empty());
    // Without a way to read files, every reference is missing.
    let r = import(&host("4"), &points()).unwrap();
    assert_eq!(r.missing_xrefs.len(), 1);
}

#[test]
fn a_reference_naming_no_drawing_is_listed_with_an_empty_path_and_can_be_located() {
    for nested in [false, true] {
        for absent in [false, true] {
            let mut blocks = xref_block("Rooms", "", "4");
            if absent {
                blocks.retain(|(code, _)| *code != 1);
            }
            let pathless = drawing(&[], &[], &blocks, &insert("Rooms", "0", "0"));
            let bytes = if nested { host("4") } else { pathless.clone() };
            let disk = Disk::new(&[("plan.dxf", pathless), ("/moved/rooms.dxf", plan())]);
            let name = if nested { "Plan|Rooms" } else { "Rooms" };
            let r = disk.import(&bytes, &points());
            assert_eq!(r.missing_xrefs, vec![Xref { name: name.into(), path: String::new() }]);
            assert!(r.warnings.iter().any(|w| w == &format!("the external reference `{name}` names no drawing: it is left out")));
            let o = ImportOptions { xref_paths: vec![(name.into(), "/moved/rooms.dxf".into())], ..points() };
            let r = disk.import(&bytes, &o);
            assert!(r.missing_xrefs.is_empty());
            assert!(names(&r.document).contains(&name), "the located drawing comes in");
        }
    }
}

#[test]
fn a_given_path_is_read_instead_of_the_stored_one() {
    let disk = Disk::new(&[("/moved/plan.dxf", plan())]);
    let o = ImportOptions { xref_paths: vec![("PLAN".into(), "/moved/plan.dxf".into())], ..points() };
    let r = disk.import(&host("4"), &o);
    assert_eq!(r.missing_xrefs, vec![]);
    assert_eq!(disk.asked.borrow().as_slice(), &[("/moved/plan.dxf".to_string(), Some("<given>".to_string()))]);
    assert_eq!(names(&r.document), ["Plan"]);
}

#[test]
fn a_referenced_drawings_blocks_and_references_come_in_under_its_name() {
    // The host has its own Door (a line up); plan.dxf has another Door (a line across) and
    // references rooms.dxf, found from plan.dxf's folder.
    let host_door = [
        (0, "BLOCK"),
        (8, "0"),
        (2, "Door"),
        (70, "0"),
        (10, "0"),
        (20, "0"),
        (0, "LINE"),
        (8, "0"),
        (10, "0"),
        (20, "0"),
        (11, "0"),
        (21, "7"),
        (0, "ENDBLK"),
    ];
    let mut blocks = xref_block("Plan", "plan.dxf", "4");
    blocks.extend(host_door);
    let mut ents = insert("Plan", "0", "0");
    ents.extend(insert("Door", "50", "0"));
    let host = drawing(&[], &[], &blocks, &ents);
    let mut plan_blocks = vec![
        (0, "BLOCK"),
        (8, "0"),
        (2, "Door"),
        (70, "0"),
        (10, "0"),
        (20, "0"),
        (0, "LINE"),
        (8, "0"),
        (10, "0"),
        (20, "0"),
        (11, "3"),
        (21, "0"),
        (0, "ENDBLK"),
    ];
    plan_blocks.extend(xref_block("Rooms", "rooms.dxf", "4"));
    let mut plan_ents = insert("Door", "0", "0");
    plan_ents.extend(insert("Rooms", "0", "0"));
    let plan = drawing(&[], &[], &plan_blocks, &plan_ents);
    let disk = Disk::new(&[("plan.dxf", plan), ("rooms.dxf", drawing(&[], &[], &[], WALL))]);
    let r = disk.import(&host, &points());
    assert_eq!(r.missing_xrefs, vec![]);
    assert_eq!(disk.asked.borrow()[1], ("rooms.dxf".to_string(), Some("/x/plan.dxf".to_string())));
    let doc = &r.document;
    let mut got = names(doc);
    got.sort_unstable();
    assert_eq!(got, ["Door", "Plan", "Plan|Door", "Plan|Rooms"]);
    let across = ends(symbol(doc, "Plan|Door"));
    assert!((across.1 - across.0).x > 2.0, "plan.dxf's own Door: {across:?}");
    let up = ends(symbol(doc, "Door"));
    assert!((up.1 - up.0).x.abs() < 1e-9, "the host's Door: {up:?}");
}

#[test]
fn a_referenced_anonymous_block_stays_grouped_art() {
    // These synthetic blocks contain two lines so the anonymous art forms a group.
    let mut blocks = vec![(0, "BLOCK"), (2, "*D1"), (70, "1"), (10, "0"), (20, "0")];
    blocks.extend_from_slice(WALL);
    blocks.extend([(0, "LINE"), (8, "Walls"), (10, "0"), (20, "0"), (11, "0"), (21, "7"), (0, "ENDBLK")]);
    let plan = drawing(&[], &layer("Walls", "3"), &blocks, &insert("*D1", "0", "0"));
    let r = Disk::new(&[("plan.dxf", plan)]).import(&host("4"), &points());
    assert_eq!(names(&r.document), ["Plan"], "anonymous blocks don't become symbols");
    let NodeKind::Group { children, .. } = &symbol(&r.document, "Plan").kind else { panic!("anonymous art isn't grouped") };
    assert_eq!(children.len(), 2);
    assert!(children.iter().all(|n| matches!(&n.kind, NodeKind::Path { .. })));
}

#[test]
fn a_referenced_drawings_block_replaces_the_hosts_saved_copy_of_it() {
    // The host saved `Plan|Door` as a line up; plan.dxf's Door is now a line across.
    let block = |name: &'static str, flags: &'static str, x: &'static str, y: &'static str| {
        let head = [(0, "BLOCK"), (8, "0"), (2, name), (70, flags), (10, "0"), (20, "0")];
        let line = [(0, "LINE"), (8, "0"), (10, "0"), (20, "0"), (11, x), (21, y), (0, "ENDBLK")];
        [&head[..], &line[..]].concat()
    };
    let mut blocks = xref_block("Plan", "plan.dxf", "4");
    blocks.extend(block("Plan|Door", "48", "0", "7"));
    let host = drawing(&[], &[], &blocks, &insert("Plan", "0", "0"));
    let plan = drawing(&[], &[], &block("Door", "0", "3", "0"), &insert("Door", "0", "0"));
    let r = Disk::new(&[("plan.dxf", plan)]).import(&host, &points());
    let (a, b) = ends(symbol(&r.document, "Plan|Door"));
    assert!((b - a).x > 2.0 && (b - a).y.abs() < 1e-9, "{a:?} {b:?}");
}

#[test]
fn saved_dependent_references_are_read_only_through_their_owner() {
    for (name, flags) in [("Plan|Rooms", "20"), ("SavedRooms", "20"), ("Plan|Rooms", "4")] {
        let mut blocks = xref_block("Plan", "plans/plan.dxf", "4");
        blocks.extend(xref_block(name, "rooms.dxf", flags));
        let host = drawing(&[], &[], &blocks, &insert("Plan", "0", "0"));
        let plan = drawing(&[], &[], &xref_block("Rooms", "rooms.dxf", "4"), &insert("Rooms", "0", "0"));
        let disk = Disk::new(&[("plans/plan.dxf", plan), ("plans/rooms.dxf", drawing(&[], &[], &[], WALL))]);
        let r = disk.import(&host, &points());
        assert!(r.missing_xrefs.is_empty(), "{:?}", r.missing_xrefs);
        assert!(r.warnings.iter().all(|w| !w.contains("wasn't found")), "{:?}", r.warnings);
        assert_eq!(
            disk.asked.borrow().as_slice(),
            &[("plans/plan.dxf".to_string(), Some("/x/host.dxf".to_string())), ("rooms.dxf".to_string(), Some("/x/plans/plan.dxf".to_string())),]
        );
        let (a, b) = ends(symbol(&r.document, "Plan|Rooms"));
        assert!(b.distance(a) > 0.0, "the nested drawing's art comes in");
        assert_eq!(info(&host).unwrap().xrefs, vec![Xref { name: "Plan".into(), path: "plans/plan.dxf".into() }]);
    }
}

#[test]
fn a_referenced_drawings_linetype_replaces_the_hosts_saved_copy_of_it() {
    let linetype = |name: &'static str, dash: &'static str, gap: &'static str| {
        [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, name), (73, "2"), (49, dash), (49, gap), (0, "ENDTAB")]
    };
    let line = [(0, "LINE"), (8, "0"), (6, "DASHED"), (10, "0"), (20, "0"), (11, "100"), (21, "0")];
    let plan = drawing(&[(9, "$LTSCALE"), (40, "3")], &linetype("DASHED", "10", "-5"), &[], &line);
    let host =
        drawing(&[(9, "$LTSCALE"), (40, "2")], &linetype("Plan|DASHED", "1", "-1"), &xref_block("Plan", "plan.dxf", "4"), &insert("Plan", "0", "0"));
    let r = Disk::new(&[("plan.dxf", plan)]).import(&host, &points());
    let dash = symbol(&r.document, "Plan").appearance.stroke().and_then(|s| s.dash.clone());
    assert_eq!(dash.map(|d| d.pattern), Some(vec![30.0, 15.0]));
}

#[test]
fn references_back_to_a_drawing_holding_them_and_overlays_inside_references_are_not_followed() {
    // plan.dxf references the host back, and overlays notes.dxf.
    let mut plan_blocks = xref_block("Back", "host.dxf", "4");
    plan_blocks.extend(xref_block("Notes", "notes.dxf", "12"));
    let mut plan_ents = insert("Back", "0", "0");
    plan_ents.extend(insert("Notes", "0", "0"));
    plan_ents.extend_from_slice(WALL);
    let plan = drawing(&[], &[], &plan_blocks, &plan_ents);
    let disk = Disk::new(&[("plan.dxf", plan), ("host.dxf", host("4")), ("notes.dxf", drawing(&[], &[], &[], WALL))]);
    let r = disk.import(&host("4"), &points());
    let asked: Vec<String> = disk.asked.borrow().iter().map(|(s, _)| s.clone()).collect();
    assert_eq!(asked, ["plan.dxf", "host.dxf"], "the overlay inside plan.dxf isn't read");
    assert!(r.warnings.iter().any(|w| w.contains("naming a drawing that holds them")), "{:?}", r.warnings);
    // plan.dxf's own art still comes in.
    assert!(names(&r.document).contains(&"Plan"));
}

#[test]
fn a_reference_back_by_another_path_to_the_same_file_is_not_followed() {
    // plan.dxf references the host as `alias/host.dxf`, another path to `/x/host.dxf`.
    let plan = drawing(&[], &[], &xref_block("Back", "alias/host.dxf", "4"), &insert("Back", "0", "0"));
    let disk = Disk::new(&[("plan.dxf", plan), ("alias/host.dxf", host("4"))]);
    let r = disk.import(&host("4"), &points());
    assert!(r.warnings.iter().any(|w| w.contains("naming a drawing that holds them")), "{:?}", r.warnings);
    // The host read again isn't followed: plan.dxf isn't read a second time inside it.
    let asked: Vec<String> = disk.asked.borrow().iter().map(|(s, _)| s.clone()).collect();
    assert_eq!(asked, ["plan.dxf", "alias/host.dxf"]);
}

#[test]
fn cyclic_reads_use_the_drawing_and_byte_allowances() {
    let names: Vec<String> = (0..80).map(|i| format!("Back{i}")).collect();
    let blocks: Vec<_> = names.iter().flat_map(|name| xref_block(name, "host.dxf", "4")).collect();
    let host = drawing(&[], &[], &blocks, &[]);
    let disk = Disk::new(&[("host.dxf", host.clone())]);
    let allowances = RefCell::new(vec![]);
    let read = |s: &str, f: Option<&str>, max: u64| {
        allowances.borrow_mut().push(max);
        disk.read(s, f, max)
    };
    let none = Xrefs::none();
    let r = import_with(&host, &points(), &Xrefs { path: Some("/x/host.dxf"), read: &read, ..none }).unwrap();
    assert_eq!(disk.asked.borrow().len(), MAX_XREF_FILES, "{:?}", disk.asked.borrow());
    assert_eq!(r.checked_xrefs.len(), MAX_XREF_FILES, "the rest are not looked for");
    assert!(allowances.borrow().len() > 1);
    assert!(allowances.borrow().windows(2).all(|pair| pair[1] < pair[0]), "cyclic reads consume bytes");
    assert!(r.warnings.iter().any(|w| w.contains("past 64 drawings")), "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("naming a drawing that holds them")), "{:?}", r.warnings);
}

#[test]
fn an_overlay_in_the_imported_drawing_is_followed() {
    let disk = Disk::new(&[("plan.dxf", plan())]);
    let r = disk.import(&host("12"), &points());
    assert_eq!(names(&r.document), ["Plan"]);
}

#[test]
fn references_stop_eight_deep() {
    // d0.dxf references d1.dxf, which references d2.dxf, and so on.
    const PATHS: [&str; 12] =
        ["d0.dxf", "d1.dxf", "d2.dxf", "d3.dxf", "d4.dxf", "d5.dxf", "d6.dxf", "d7.dxf", "d8.dxf", "d9.dxf", "d10.dxf", "d11.dxf"];
    let chain = |next: &'static str| drawing(&[], &[], &xref_block("Next", next, "4"), &insert("Next", "0", "0"));
    let files: Vec<(&'static str, Vec<u8>)> = PATHS.windows(2).map(|w| (w[0], chain(w[1]))).collect();
    let disk = Disk::new(&files);
    let r = disk.import(&chain("d0.dxf"), &points());
    assert_eq!(disk.asked.borrow().len(), 8);
    assert!(r.warnings.iter().any(|w| w.contains("nested more than 8 deep")), "{:?}", r.warnings);
}

/// Drawings `d0.dxf` to `d6.dxf`, each referencing the next as `Next`, and `d7.dxf` holding `last`:
/// eight referenced drawings in all.
fn eight_deep(last: Vec<u8>) -> Disk {
    const PATHS: [&str; 8] = ["d0.dxf", "d1.dxf", "d2.dxf", "d3.dxf", "d4.dxf", "d5.dxf", "d6.dxf", "d7.dxf"];
    let chain = |next: &'static str| drawing(&[], &[], &xref_block("Next", next, "4"), &insert("Next", "0", "0"));
    let mut files: Vec<(&'static str, Vec<u8>)> = PATHS.windows(2).map(|w| (w[0], chain(w[1]))).collect();
    files.push(("d7.dxf", last));
    Disk::new(&files)
}

#[test]
fn a_named_block_in_the_eighth_referenced_drawing_is_drawn() {
    let mut door = vec![(0, "BLOCK"), (8, "0"), (2, "Door"), (70, "0"), (10, "0"), (20, "0")];
    door.extend_from_slice(WALL);
    door.push((0, "ENDBLK"));
    let disk = eight_deep(drawing(&[], &[], &door, &insert("Door", "0", "0")));
    let host = drawing(&[], &[], &xref_block("Next", "d0.dxf", "4"), &insert("Next", "0", "0"));
    let r = disk.import(&host, &points());
    assert_eq!(disk.asked.borrow().len(), 8);
    assert!(r.warnings.iter().all(|w| !w.contains("nested")), "{:?}", r.warnings);
    let door = format!("{}Door", "Next|".repeat(8));
    assert!(matches!(symbol(&r.document, &door).kind, NodeKind::Path { .. }), "{:?}", names(&r.document));
    assert!(placed(&r.document).contains(&door), "{:?}", placed(&r.document));
}

/// The symbols the art on `doc`'s layers places, directly or through other symbols.
fn placed(doc: &Document) -> Vec<String> {
    let mut todo = vec![];
    doc.walk(|n| {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            todo.push(symbol.clone());
        }
    });
    let mut seen: Vec<String> = vec![];
    while let Some(name) = todo.pop() {
        if seen.contains(&name) {
            continue;
        }
        if let Some(s) = doc.symbols.iter().find(|s| s.name == name) {
            s.art.walk(&mut |n: &Node| {
                if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                    todo.push(symbol.clone());
                }
            });
        }
        seen.push(name);
    }
    seen
}

#[test]
fn the_eighth_reference_placed_through_a_block_is_drawn() {
    let disk = eight_deep(drawing(&[], &[], &[], WALL));
    // The host places `Next` inside its own block `Wrap`.
    let mut blocks = vec![(0, "BLOCK"), (8, "0"), (2, "Wrap"), (70, "0"), (10, "0"), (20, "0")];
    blocks.extend(insert("Next", "0", "0"));
    blocks.push((0, "ENDBLK"));
    blocks.extend(xref_block("Next", "d0.dxf", "4"));
    let host = drawing(&[], &[], &blocks, &insert("Wrap", "0", "0"));
    let r = disk.import(&host, &points());
    assert_eq!(disk.asked.borrow().len(), 8);
    assert!(r.warnings.iter().all(|w| !w.contains("nested")), "{:?}", r.warnings);
    let eighth = ["Next"; 8].join("|");
    assert!(matches!(symbol(&r.document, &eighth).kind, NodeKind::Path { .. }), "{:?}", names(&r.document));
    assert!(placed(&r.document).contains(&eighth), "{:?}", placed(&r.document));
}

#[test]
fn a_given_path_matches_a_reference_name_in_any_case_beyond_ascii() {
    let host = drawing(&[], &[], &xref_block("Étage", "gone.dxf", "4"), &insert("Étage", "0", "0"));
    let disk = Disk::new(&[("moved/etage.dxf", plan())]);
    let o = ImportOptions { xref_paths: vec![("étage".into(), "moved/etage.dxf".into())], ..points() };
    let r = disk.import(&host, &o);
    assert!(r.missing_xrefs.is_empty(), "{:?}", r.missing_xrefs);
    let asked: Vec<String> = disk.asked.borrow().iter().map(|(s, _)| s.clone()).collect();
    assert_eq!(asked, ["moved/etage.dxf"]);
}

#[test]
fn references_past_the_lookup_limit_are_not_looked_for() {
    let gone: Vec<String> = (0..300).map(|i| format!("Gone{i:03}")).collect();
    let paths: Vec<String> = (0..300).map(|i| format!("gone{i:03}.dxf")).collect();
    let mut blocks: Vec<_> = gone.iter().zip(&paths).flat_map(|(name, path)| xref_block(name, path, "4")).collect();
    // `Zed`, after them all, is read from the path given for it.
    blocks.extend(xref_block("Zed", "gone.dxf", "4"));
    let disk = Disk::new(&[("plan.dxf", plan())]);
    let o = ImportOptions { xref_paths: vec![("Zed".into(), "plan.dxf".into())], ..points() };
    let r = disk.import(&drawing(&[], &[], &blocks, &insert("Zed", "0", "0")), &o);
    assert_eq!(disk.asked.borrow().len(), MAX_XREF_LOOKUPS + 1);
    // Those past the limit are listed too, so that a path can be given for them.
    assert_eq!(r.missing_xrefs.len(), gone.len());
    assert_eq!(r.checked_xrefs.split_last(), Some((&"Zed".to_string(), &gone[..MAX_XREF_LOOKUPS])), "only the others were looked for");
    assert!(names(&r.document).contains(&"Zed"), "{:?}", names(&r.document));
    assert!(r.warnings.iter().any(|w| w.contains("past the first 256 looked for")), "{:?}", r.warnings);
}

/// Where the free memory is known, a drawing has no limit on the references it names, found or not.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_drawing_may_name_any_number_of_references_while_there_is_memory() {
    let named: Vec<String> = (0..MAX_XREF_LOOKUPS + 10).map(|i| format!("Ref{i:03}")).collect();
    let blocks: Vec<_> = named.iter().flat_map(|name| xref_block(name, name, "4")).collect();
    let bytes = plan();
    // Every other one is there.
    let read = |stored: &str, _: Option<&str>, _: u64| {
        if stored.ends_with(['0', '2', '4', '6', '8']) { XrefFile::in_memory(stored, bytes.clone()) } else { XrefFile::NotFound }
    };
    let xrefs = Xrefs { read: &read, ..Xrefs::none() };
    let host = drawing(&[], &[], &blocks, &[]);
    let r = with_free(Some(u64::MAX), None, || import_with(&host, &points(), &xrefs)).unwrap();
    assert_eq!((r.read_xrefs.len(), r.missing_xrefs.len()), (named.len() / 2, named.len() / 2));
    let not_found = r.warnings.iter().filter(|w| w.contains("wasn't found")).count();
    assert_eq!(not_found, named.len() / 2, "{:?}", r.warnings);
    assert!(r.warnings.iter().all(|w| !w.contains("past")), "{:?}", r.warnings);
}

/// A few small drawings that name each other many times are not read without end.
#[cfg(not(target_family = "wasm"))]
#[test]
fn references_that_multiply_stop_in_proportion_to_the_drawings_read() {
    // Each of eight drawings names the next one five times: 5^8 references in all.
    let names = ["A", "B", "C", "D", "E"];
    let asked = std::cell::Cell::new(0usize);
    let read = |stored: &str, _: Option<&str>, _: u64| {
        asked.set(asked.get() + 1);
        let next = (stored.parse::<u32>().unwrap() + 1).to_string();
        let blocks: Vec<_> = names.iter().flat_map(|name| xref_block(name, &next, "4")).collect();
        XrefFile::in_memory(stored, drawing(&[], &[], &blocks, WALL))
    };
    let xrefs = Xrefs { read: &read, ..Xrefs::none() };
    let blocks: Vec<_> = names.iter().flat_map(|name| xref_block(name, "1", "4")).collect();
    let host = drawing(&[], &[], &blocks, &[]);
    let r = with_free(Some(u64::MAX), None, || import_with(&host, &points(), &xrefs)).unwrap();
    // The drawings are the host and eight others. Those five that each first names come on top.
    let most = MAX_XREF_FILES * 9 + names.len() * 8;
    assert!((names.len() * 8..=most).contains(&asked.get()), "{}", asked.get());
    assert!(r.warnings.iter().any(|w| w == TOO_MANY_REPEATS), "{:?}", r.warnings);
}

/// The references without a path of a drawing that is referenced many times are listed only up to the limit.
#[cfg(not(target_family = "wasm"))]
#[test]
fn references_without_a_path_are_not_listed_again_without_end() {
    let nameless: Vec<String> = (0..20).map(|i| format!("None{i}")).collect();
    let inner: Vec<_> = nameless.iter().flat_map(|name| xref_block(name, "", "4")).collect();
    let bytes = drawing(&[], &[], &inner, WALL);
    let read = |stored: &str, _: Option<&str>, _: u64| XrefFile::in_memory(stored, bytes.clone());
    let xrefs = Xrefs { read: &read, ..Xrefs::none() };
    let aliases: Vec<String> = (0..100).map(|i| format!("Ref{i}")).collect();
    let blocks: Vec<_> = aliases.iter().flat_map(|name| xref_block(name, "plan.dxf", "4")).collect();
    let host = drawing(&[], &[], &blocks, &[]);
    let r = with_free(Some(u64::MAX), None, || import_with(&host, &points(), &xrefs)).unwrap();
    // Two drawings were read: the host and the one that all the names stand for.
    assert_eq!(r.missing_xrefs.len(), nameless.len() + MAX_XREF_LOOKUPS * 2);
    assert!(r.warnings.iter().any(|w| w == TOO_MANY_REPEATS), "{:?}", r.warnings);
}

#[test]
fn a_reference_too_large_or_unreadable_is_listed_to_be_located() {
    let blocks = [xref_block("Big", "big.dxf", "4"), xref_block("Changed", "changed.dxf", "4"), xref_block("Junk", "junk.dxf", "4")].concat();
    let changed = SourceError::Changed.to_string();
    let read = |stored: &str, _: Option<&str>, _: u64| match stored {
        "big.dxf" => XrefFile::TooLarge { path: "/x/big.dxf".into() },
        "changed.dxf" => XrefFile::Unreadable { path: "/x/changed.dxf".into(), why: changed.clone() },
        _ => XrefFile::in_memory(format!("/x/{stored}"), b"not a drawing".to_vec()),
    };
    let none = Xrefs::none();
    let r = import_with(&drawing(&[], &[], &blocks, &[]), &points(), &Xrefs { path: Some("/x/host.dxf"), read: &read, ..none }).unwrap();
    let listed: Vec<(&str, &str)> = r.missing_xrefs.iter().map(|x| (x.name.as_str(), x.path.as_str())).collect();
    assert_eq!(listed, [("Big", "big.dxf"), ("Changed", "changed.dxf"), ("Junk", "junk.dxf")]);
    assert!(r.warnings.iter().any(|w| w.contains("`Changed`") && w.contains(&changed)), "{:?}", r.warnings);
}

#[test]
fn canceling_a_reference_lookup_skips_the_next_reference() {
    let blocks = [xref_block("A", "a.dxf", "4"), xref_block("B", "b.dxf", "4")].concat();
    let token = CancelToken::new();
    let asked = RefCell::new(vec![]);
    let read = |stored: &str, _: Option<&str>, _: u64| {
        asked.borrow_mut().push(stored.to_owned());
        token.cancel();
        XrefFile::NotFound
    };
    let xrefs = Xrefs { read: &read, ..Xrefs::none() };
    let result = scope(&token, None, || import_with(&drawing(&[], &[], &blocks, WALL), &points(), &xrefs));
    assert_eq!(result.err().as_deref(), Some(parts::CANCELED));
    assert_eq!(asked.into_inner(), ["a.dxf"]);
}

/// The text of a reference past what one chunk may have needs free memory. Without it the drawing opens, with
/// that text left out.
#[cfg(not(target_family = "wasm"))]
#[test]
fn art_from_a_reference_read_in_batches_needs_free_memory() {
    let long = "x".repeat(50 << 10);
    let note = |y| [(0, "TEXT"), (8, "0"), (10, "0"), (20, y), (40, "5"), (1, long.as_str())];
    let bytes = drawing(&[], &[], &[], &["0", "100"].map(note).concat());
    let read = |stored: &str, _: Option<&str>, _: u64| XrefFile::in_memory(stored, bytes.clone());
    let xrefs = Xrefs { read: &read, ..Xrefs::none() };
    let host = host("4");
    let room = Room { chunk_bytes: 50 << 10, ..super::tests_parts::NO_ROOM };
    let options = ImportOptions::default();
    let import = |free| with_free(Some(free), None, || import_impl(Source::Borrowed(&host), &options, &xrefs, false, room));
    let texts = |free| {
        let read = import(free).unwrap().0;
        let mut texts = 0;
        symbol(&read.document, "Plan").walk(&mut |n: &Node| texts += usize::from(matches!(n.kind, NodeKind::Text(_))));
        (texts, read.warnings.iter().any(|w| w.contains("64 MB of text")))
    };
    assert_eq!(texts(parts::CHUNK_MEMORY + vectorcraft_doc::source::SPARE_MEMORY), (2, false));
    assert_eq!(texts(0), (1, true));
}

#[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
#[test]
fn a_nested_dwg_reference_read_in_batches_matches_the_whole_read() {
    crate::dwg::allow_in_process();
    let host = host("4");
    let plan = drawing(&[], &[], &xref_block("Detail", "detail.dwg", "4"), &insert("Detail", "0", "0"));
    let detail = drawing(&[(9, "$ACADVER"), (1, "AC1018")], &layer("Walls", "3"), &[], &WALL.repeat(3));
    let detail = craft_dwg::dxf_to_dwg_as(&detail, "AC1018").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("detail.dwg");
    std::fs::write(&path, detail).unwrap();
    let read = |stored: &str, _: Option<&str>, _: u64| match stored {
        "plan.dxf" => XrefFile::in_memory(stored, plan.clone()),
        "detail.dwg" => XrefFile::Read {
            path: path.to_string_lossy().into_owned(),
            file: XrefData::Disk(std::sync::Arc::new(vectorcraft_doc::source::OpenFile::open(&path).unwrap())),
        },
        _ => XrefFile::NotFound,
    };
    let xrefs = Xrefs { read: &read, ..Xrefs::none() };
    let import = |room| import_impl(Source::Borrowed(&host), &points(), &xrefs, false, room).unwrap().0;
    let whole = import(Room::default());
    let batched = import(super::tests_parts::NO_ROOM);
    assert!(names(&whole.document).contains(&"Plan|Detail"));
    assert_eq!(serde_json::to_value(&batched.document).unwrap(), serde_json::to_value(&whole.document).unwrap());
}

#[test]
fn a_drawing_in_another_unit_comes_in_at_the_imported_drawings_scale() {
    // The host is in millimetres, plan.dxf in centimetres: its 10 units are 100 mm.
    let mm = [(9, "$INSUNITS"), (70, "4")];
    let host = drawing(&mm, &[], &xref_block("Plan", "plan.dxf", "4"), &insert("Plan", "0", "0"));
    let plan = drawing(&[(9, "$INSUNITS"), (70, "5")], &[], &[], WALL);
    let disk = Disk::new(&[("plan.dxf", plan)]);
    let r = disk.import(&host, &ImportOptions { unit: Some(Unit::Millimeters), scale: Some(1.0), center: false, ..ImportOptions::default() });
    let (_, xf) = instance(&r.document);
    let (a, b) = ends(symbol(&r.document, "Plan"));
    let len = (xf * b).distance(xf * a);
    assert!((len - Unit::Millimeters.points() * 100.0).abs() < 1e-6, "{len}");
}

#[test]
fn a_unitless_reference_is_in_the_unit_of_the_drawing_that_references_it() {
    // The host is in millimetres; unitless (imperial) a.dxf references b.dxf in centimetres. a.dxf
    // is read in millimetres, so b.dxf's 10 cm are 100 mm.
    let host = drawing(&[(9, "$INSUNITS"), (70, "4")], &[], &xref_block("A", "a.dxf", "4"), &insert("A", "0", "0"));
    let a = drawing(&[(9, "$INSUNITS"), (70, "0"), (9, "$MEASUREMENT"), (70, "0")], &[], &xref_block("B", "b.dxf", "4"), &insert("B", "0", "0"));
    let b = drawing(&[(9, "$INSUNITS"), (70, "5")], &[], &[], WALL);
    let o = ImportOptions { unit: Some(Unit::Millimeters), scale: Some(1.0), center: false, ..ImportOptions::default() };
    let r = Disk::new(&[("a.dxf", a), ("b.dxf", b)]).import(&host, &o);
    let (_, outer) = instance(&r.document);
    let mut inner = vec![];
    symbol(&r.document, "A").walk(&mut |n: &Node| {
        if let NodeKind::SymbolInstance { xf, .. } = &n.kind {
            inner.push(*xf);
        }
    });
    let [inner] = inner[..] else { panic!("{inner:?}") };
    let (a0, b0) = ends(symbol(&r.document, "A|B"));
    let xf = outer * inner;
    let len = (xf * b0).distance(xf * a0);
    assert!((len - Unit::Millimeters.points() * 100.0).abs() < 1e-6, "{len}");
}

#[test]
fn a_reference_with_a_full_name_past_the_limit_is_not_read() {
    let long = "P".repeat(xref::MAX_XREF_NAME + 1);
    let host = drawing(&[], &[], &xref_block(&long, "plan.dxf", "4"), &[(0, "INSERT"), (8, "0"), (2, &long), (10, "0"), (20, "0")]);
    let disk = Disk::new(&[("plan.dxf", drawing(&[], &[], &[], WALL))]);
    let r = disk.import(&host, &points());
    assert!(disk.asked.borrow().is_empty(), "the drawing isn't looked for: {:?}", disk.asked.borrow());
    assert!(r.warnings.iter().any(|w| w.contains("longer than 512 bytes")), "{:?}", r.warnings);
    // A name at the limit is read.
    let fits = "P".repeat(xref::MAX_XREF_NAME);
    let host = drawing(&[], &[], &xref_block(&fits, "plan.dxf", "4"), &[(0, "INSERT"), (8, "0"), (2, &fits), (10, "0"), (20, "0")]);
    let r = disk.import(&host, &points());
    assert!(names(&r.document).contains(&fits.as_str()), "{:?}", r.warnings);
}

#[test]
fn a_unitless_drawing_is_read_in_the_unit_its_measurement_names() {
    // A unitless metric host is in millimetres: plan.dxf's 10 cm are 100 mm. A unitless plan.dxf
    // keeps its numbers, whatever its `$MEASUREMENT`.
    let metric = [(9, "$INSUNITS"), (70, "0"), (9, "$MEASUREMENT"), (70, "1")];
    let host = drawing(&metric, &[], &xref_block("Plan", "plan.dxf", "4"), &insert("Plan", "0", "0"));
    let o = ImportOptions { unit: Some(Unit::Millimeters), scale: Some(1.0), center: false, ..ImportOptions::default() };
    for (plan_header, want_mm) in [
        (vec![(9, "$INSUNITS"), (70, "5")], 100.0),
        (vec![(9, "$INSUNITS"), (70, "0"), (9, "$MEASUREMENT"), (70, "0")], 10.0),
        (vec![(9, "$INSUNITS"), (70, "0"), (9, "$MEASUREMENT"), (70, "1")], 10.0),
    ] {
        let plan = drawing(&plan_header, &[], &[], WALL);
        let r = Disk::new(&[("plan.dxf", plan)]).import(&host, &o);
        let (_, xf) = instance(&r.document);
        let (a, b) = ends(symbol(&r.document, "Plan"));
        let len = (xf * b).distance(xf * a);
        assert!((len - Unit::Millimeters.points() * want_mm).abs() < 1e-6, "{plan_header:?}: {len}");
    }
}

#[test]
fn a_referenced_drawings_default_lineweight_draws_its_own_art() {
    // The host draws the default at 0.25 mm, plan.dxf at 0.50 mm: a line at the default and one on
    // a layer at the default both come in 0.50 mm wide, and a line at 0.13 mm keeps its width.
    let layer = |name: &'static str, lw: &'static str| [(0, "LAYER"), (2, name), (70, "0"), (62, "7"), (6, "CONTINUOUS"), (370, lw)];
    let mut thin = vec![(0, "TABLE"), (2, "LAYER")];
    thin.extend(layer("Thin", "-3"));
    thin.extend(layer("Fine", "13"));
    thin.push((0, "ENDTAB"));
    let plan_ents = [
        (0, "LINE"),
        (8, "0"),
        (370, "-3"),
        (10, "0"),
        (20, "0"),
        (11, "10"),
        (21, "0"),
        (0, "LINE"),
        (8, "Thin"),
        (10, "0"),
        (20, "5"),
        (11, "10"),
        (21, "5"),
        (0, "LINE"),
        (8, "0"),
        (370, "13"),
        (10, "0"),
        (20, "9"),
        (11, "10"),
        (21, "9"),
        (0, "LINE"),
        (8, "Fine"),
        (10, "0"),
        (20, "12"),
        (11, "10"),
        (21, "12"),
    ];
    let plan = drawing(&[(9, "$LWDEFAULT"), (370, "50")], &thin, &[], &plan_ents);
    // The second host saved its own copies of the layers, `Plan|Thin` and `Plan|Fine`, at the
    // default: the line on `Fine` then draws at plan.dxf's default.
    let mut saved = vec![(0, "TABLE"), (2, "LAYER")];
    saved.extend(layer("Plan|Thin", "-3"));
    saved.extend(layer("Plan|Fine", "-3"));
    saved.push((0, "ENDTAB"));
    let mm = 72.0 / 25.4;
    for (tables, fine) in [(&[][..], 0.13), (&saved[..], 0.5)] {
        let host = drawing(&[(9, "$LWDEFAULT"), (370, "25")], tables, &xref_block("Plan", "plan.dxf", "4"), &insert("Plan", "0", "0"));
        let r = Disk::new(&[("plan.dxf", plan.clone())]).import(&host, &points());
        let mut widths = vec![];
        symbol(&r.document, "Plan").walk(&mut |c: &Node| {
            if let (NodeKind::Path { .. }, Some(s)) = (&c.kind, c.appearance.stroke()) {
                widths.push(s.width);
            }
        });
        let want = [0.5 * mm, 0.5 * mm, 0.13 * mm, fine * mm];
        assert!(widths.len() == 4 && widths.iter().zip(want).all(|(w, x)| (w - x).abs() < 1e-9), "{widths:?}");
    }
}

#[test]
fn blocks_inside_a_reference_in_another_unit_keep_its_unit_scale_in_dashes_and_widths() {
    // The host is in millimetres, plan.dxf in centimetres. plan.dxf draws a DASHED line (10 on, 5
    // off) and a polyline 2 units wide directly, and the same two inside its block Door.
    let dashed = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    let line = [(0, "LINE"), (8, "0"), (6, "DASHED"), (10, "0"), (20, "0"), (11, "100"), (21, "0")];
    let wide = [(0, "LWPOLYLINE"), (8, "0"), (90, "2"), (43, "2"), (10, "0"), (20, "5"), (10, "10"), (20, "5")];
    let mut door = vec![(0, "BLOCK"), (8, "0"), (2, "Door"), (70, "0"), (10, "0"), (20, "0")];
    door.extend(line);
    door.extend(wide);
    door.push((0, "ENDBLK"));
    let mut plan_ents = line.to_vec();
    plan_ents.extend(wide);
    plan_ents.extend(insert("Door", "0", "0"));
    let plan = drawing(&[(9, "$INSUNITS"), (70, "5")], &dashed, &door, &plan_ents);
    let host = drawing(&[(9, "$INSUNITS"), (70, "4")], &[], &xref_block("Plan", "plan.dxf", "4"), &insert("Plan", "0", "0"));
    let r = Disk::new(&[("plan.dxf", plan)])
        .import(&host, &ImportOptions { unit: Some(Unit::Millimeters), scale: Some(1.0), center: false, ..ImportOptions::default() });
    // The dashes and stroke widths of a symbol's paths, in the order drawn.
    let strokes = |n: &Node| {
        let mut out = vec![];
        n.walk(&mut |c: &Node| {
            if let (NodeKind::Path { .. }, Some(s)) = (&c.kind, c.appearance.stroke()) {
                out.push((s.dash.as_ref().map(|d| d.pattern.clone()), s.width));
            }
        });
        out
    };
    let direct = strokes(symbol(&r.document, "Plan"));
    let nested = strokes(symbol(&r.document, "Plan|Door"));
    let mm = Unit::Millimeters.points();
    assert_eq!(direct.len(), 2, "{direct:?}");
    let (dash, width) = (direct[0].0.clone().unwrap(), direct[1].1);
    assert!((dash[0] - 100.0 * mm).abs() < 1e-6 && (width - 20.0 * mm).abs() < 1e-6, "{direct:?}");
    assert_eq!(nested.len(), 2, "{nested:?}");
    let close = |a: &[f64], b: &[f64]| a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6);
    assert!(close(nested[0].0.as_deref().unwrap_or_default(), &dash), "{nested:?} {direct:?}");
    assert!((nested[1].1 - width).abs() < 1e-6, "{nested:?} {direct:?}");
    // Door's instance scales its art back: its line is 1,000 mm long, as Plan's own is.
    let mut door_xf = None;
    symbol(&r.document, "Plan").walk(&mut |n: &Node| {
        if let NodeKind::SymbolInstance { xf, .. } = &n.kind {
            door_xf = Some(*xf);
        }
    });
    let (_, plan_xf) = instance(&r.document);
    let xf = plan_xf * door_xf.unwrap();
    let mut first = None;
    symbol(&r.document, "Plan|Door").walk(&mut |n: &Node| {
        if first.is_none() && matches!(n.kind, NodeKind::Path { .. }) {
            first = Some(ends(n));
        }
    });
    let (a, b) = first.unwrap();
    assert!(((xf * b).distance(xf * a) - 1000.0 * mm).abs() < 1e-6, "{a:?} {b:?} {xf:?}");
}

#[test]
fn a_referenced_drawings_dashes_keep_its_own_linetype_scale() {
    // plan.dxf draws its line DASHED (10 on, 5 off) at $LTSCALE 3; the host's $LTSCALE is 1.
    let dashed = [(0, "TABLE"), (2, "LTYPE"), (0, "LTYPE"), (2, "DASHED"), (73, "2"), (40, "15"), (49, "10"), (49, "-5"), (0, "ENDTAB")];
    let line = [(0, "LINE"), (8, "0"), (6, "DASHED"), (10, "0"), (20, "0"), (11, "100"), (21, "0")];
    let plan = drawing(&[(9, "$LTSCALE"), (40, "3")], &dashed, &[], &line);
    let host = drawing(&[(9, "$LTSCALE"), (40, "1")], &[], &xref_block("Plan", "plan.dxf", "4"), &insert("Plan", "0", "0"));
    let r = Disk::new(&[("plan.dxf", plan)]).import(&host, &points());
    let dash = symbol(&r.document, "Plan").appearance.stroke().and_then(|s| s.dash.clone());
    assert_eq!(dash.map(|d| d.pattern), Some(vec![30.0, 15.0]));
}

#[test]
fn reads_stop_at_the_byte_allowance() {
    // `at.dxf` and `over.dxf` stand for files of the sizes given here: `at.dxf` takes the whole
    // allowance, and `over.dxf` one byte more than what is left after `at.dxf`'s real bytes.
    let at = plan();
    let left = MAX_XREF_BYTES - at.len() as u64;
    let sizes = HashMap::from([("at.dxf", MAX_XREF_BYTES), ("over.dxf", left + 1)]);
    let disk = Disk::new(&[("at.dxf", at), ("over.dxf", plan())]);
    let allowances = RefCell::new(vec![]);
    let read = |s: &str, f: Option<&str>, max: u64| {
        allowances.borrow_mut().push((s.to_string(), max));
        match sizes.get(s) {
            Some(size) if *size > max => XrefFile::TooLarge { path: format!("/x/{s}") },
            _ => disk.read(s, f, u64::MAX),
        }
    };
    let mut blocks = xref_block("At", "at.dxf", "4");
    blocks.extend(xref_block("Over", "over.dxf", "4"));
    let mut entities = insert("At", "0", "0");
    entities.extend(insert("Over", "0", "0"));
    let host = drawing(&[], &[], &blocks, &entities);
    let none = Xrefs::none();
    let r = import_with(&host, &points(), &Xrefs { path: None, read: &read, ..none }).unwrap();
    assert_eq!(allowances.into_inner(), [("at.dxf".to_string(), MAX_XREF_BYTES), ("over.dxf".to_string(), left)]);
    // The file at the allowance is drawn; the one a byte over it is left out.
    assert_eq!(names(&r.document), ["At"]);
    assert!(r.warnings.iter().any(|w| w.contains("256 MB")), "{:?}", r.warnings);
}

#[test]
fn info_lists_the_references() {
    let i = info(&host("4")).unwrap();
    assert_eq!(i.xrefs, vec![Xref { name: "Plan".into(), path: "plan.dxf".into() }]);
}

#[test]
fn a_missing_reference_tried_at_a_given_path_is_listed_with_its_stored_path() {
    let disk = Disk::new(&[]);
    let o = ImportOptions { xref_paths: vec![("Plan".into(), "/moved/plan.dxf".into())], ..points() };
    let r = disk.import(&host("4"), &o);
    assert_eq!(r.missing_xrefs, vec![Xref { name: "Plan".into(), path: "plan.dxf".into() }]);
    assert!(r.warnings.iter().any(|w| w.contains("`Plan` (/moved/plan.dxf) wasn't found")), "{:?}", r.warnings);
}

#[test]
fn a_saved_layer_of_a_nested_reference_at_the_default_draws_at_its_own_drawings_default() {
    // The host draws the default at 0.10 mm, plan.dxf at 0.25 mm and rooms.dxf, which plan.dxf
    // references, at 0.50 mm. The host saved `Plan|Rooms|Walls` at the default.
    let walls = [(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, "Walls"), (70, "0"), (62, "7"), (6, "CONTINUOUS"), (370, "-3"), (0, "ENDTAB")];
    let rooms = drawing(&[(9, "$LWDEFAULT"), (370, "50")], &walls, &[], WALL);
    let plan = drawing(&[(9, "$LWDEFAULT"), (370, "25")], &[], &xref_block("Rooms", "rooms.dxf", "4"), &insert("Rooms", "0", "0"));
    let saved =
        [(0, "TABLE"), (2, "LAYER"), (0, "LAYER"), (2, "Plan|Rooms|Walls"), (70, "0"), (62, "7"), (6, "CONTINUOUS"), (370, "-3"), (0, "ENDTAB")];
    let host = drawing(&[(9, "$LWDEFAULT"), (370, "10")], &saved, &xref_block("Plan", "plan.dxf", "4"), &insert("Plan", "0", "0"));
    let r = Disk::new(&[("plan.dxf", plan), ("rooms.dxf", rooms)]).import(&host, &points());
    let mut widths = vec![];
    symbol(&r.document, "Plan|Rooms").walk(&mut |c: &Node| {
        if let (NodeKind::Path { .. }, Some(s)) = (&c.kind, c.appearance.stroke()) {
            widths.push(s.width);
        }
    });
    let want = 0.5 * 72.0 / 25.4;
    assert!(widths.len() == 1 && (widths[0] - want).abs() < 1e-9, "{widths:?}");
}

#[test]
fn a_referenced_drawings_image_paths_keep_drives_urls_and_shares() {
    let from = |drawing: Option<&str>, stored: &str| super::reader::from_folder_of(drawing, stored);
    let plan = r"D:\plans\plan.dxf";
    assert_eq!(from(Some(plan), r"\pics\door.png"), r"D:\pics\door.png", "a root path takes the drawing's drive");
    assert_eq!(from(Some(plan), r"D:pics\door.png"), r"D:\plans\pics\door.png", "a drive-relative path on its drive");
    assert_eq!(from(Some(plan), "file:pics/door.png"), r"D:\plans\pics\door.png", "a relative file: URL");
    assert_eq!(from(Some(plan), r"C:\pics\door.png"), r"C:\pics\door.png");
    // Another share is refused by the rule: the image names no file, rather than a file the
    // imported drawing's folder would find.
    assert_eq!(from(Some(plan), r"\\server\pics\door.png"), "");
    assert_eq!(from(Some(plan), ""), "");
    assert_eq!(from(None, "pics/door.png"), "pics/door.png");
}

/// A drawing of `blocks`, `entities` and `objects`, with no tables.
fn with_objects(blocks: &[(i32, &str)], entities: &[(i32, &str)], objects: &[(i32, &str)]) -> Vec<u8> {
    let mut p: Vec<(i32, &str)> = vec![(0, "SECTION"), (2, "HEADER"), (9, "$ACADVER"), (1, "AC1015"), (0, "ENDSEC")];
    p.extend([(0, "SECTION"), (2, "BLOCKS")]);
    p.extend_from_slice(blocks);
    p.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "ENTITIES")]);
    p.extend_from_slice(entities);
    p.extend([(0, "ENDSEC"), (0, "SECTION"), (2, "OBJECTS")]);
    p.extend_from_slice(objects);
    p.extend([(0, "ENDSEC"), (0, "EOF")]);
    p.iter().map(|(c, v)| format!("{c:>3}\n{v}\n")).collect::<String>().into_bytes()
}

/// Groups of a DXF file: `(code, value)` pairs.
type Pairs<'a> = Vec<(i32, &'a str)>;

/// An IMAGE of IMAGEDEF `def`, 30 × 10 pixels, at `x`, and the IMAGEDEF naming `file`.
fn image_and_def<'a>(def: &'a str, file: &'a str, x: &'a str) -> (Pairs<'a>, Pairs<'a>) {
    let e = vec![
        (0, "IMAGE"),
        (8, "0"),
        (100, "AcDbRasterImage"),
        (10, x),
        (20, "0"),
        (11, "1"),
        (21, "0"),
        (12, "0"),
        (22, "1"),
        (13, "30"),
        (23, "10"),
        (340, def),
    ];
    let o = vec![(0, "IMAGEDEF"), (5, def), (100, "AcDbRasterImageDef"), (1, file), (10, "30"), (20, "10")];
    (e, o)
}

#[test]
fn a_referenced_drawings_images_name_its_own_files_from_its_folder() {
    // plan.dxf and the host each have an IMAGEDEF with handle 2A, naming different files, and
    // plan.dxf has an image whose IMAGEDEF (3B) the host doesn't have.
    let (pe, po) = image_and_def("2A", "pics/door.png", "0");
    let (pe2, po2) = image_and_def("3B", "/abs/window.png", "40");
    let plan = with_objects(&[], &[pe, pe2].concat(), &[po, po2].concat());
    let (he, ho) = image_and_def("2A", "host.png", "100");
    let blocks = xref_block("Plan", "plans/plan.dxf", "4");
    let host = with_objects(&blocks, &[he, insert("Plan", "0", "0")].concat(), &ho);
    let r = Disk::new(&[("plans/plan.dxf", plan)]).import(&host, &points());
    assert!(r.missing_xrefs.is_empty(), "{:?}", r.missing_xrefs);
    let mut links = vec![];
    let mut collect = |n: &Node| {
        if let NodeKind::Image(im) = &n.kind {
            links.push(im.link.as_ref().map(|l| l.path.clone()).unwrap_or_default());
        }
    };
    symbol(&r.document, "Plan").walk(&mut collect);
    // Compared with `/` as the separator on every platform.
    let mut links: Vec<String> = links.iter().map(|l| l.replace('\\', "/")).collect();
    links.sort();
    assert_eq!(links, ["/abs/window.png", "/x/plans/pics/door.png"], "{:?}", r.warnings);
    let mut host_links = vec![];
    r.document.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            host_links.push(im.link.as_ref().map(|l| l.path.clone()).unwrap_or_default());
        }
    });
    assert_eq!(host_links, ["host.png"]);
}
