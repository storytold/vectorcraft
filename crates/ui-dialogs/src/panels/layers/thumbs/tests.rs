use craft::host::queue::Cancel; // PLAN: assumed path of craft-host's `Cancel`
use craft_geom::{Affine, Point, SubPath};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, LayerColor, NodeKind, OpacityMask, TextKind, TextObject};

use super::*;
use crate::panels::layers::model::RowId;
use craft::layers::ui::thumbs::LayerThumb;
use craft::ui::primitives::textures::{LoadedPicture, Revision, ThumbRender, ThumbRequest};
use craft_geom::PathData;
use std::sync::Arc;
use vectorcraft_doc::ColorMode;
use vectorcraft_doc::{Document, Node, NodeId};

/// An open zigzag of `anchors` anchors.
fn line(anchors: usize) -> PathData {
    let pts: Vec<Point> = (0..anchors).map(|i| Point::new(i as f64 * 0.01, (i % 2) as f64 * 50.0)).collect();
    PathData::single(SubPath::polyline(&pts, false))
}

/// An open stroked path `id` of `anchors` anchors.
fn path(id: u64, anchors: usize) -> Node {
    Node::path(NodeId(id), line(anchors), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0))
}

/// Area type `id` whose frame has `anchors` anchors.
fn area_type(id: u64, anchors: usize) -> Node {
    typed(id, TextKind::Area { frame: line(anchors) })
}

/// Type on a path `id` whose path has `anchors` anchors.
fn path_type(id: u64, anchors: usize) -> Node {
    typed(id, TextKind::OnPath { path: line(anchors), start: 0.0, end: None })
}

fn typed(id: u64, kind: TextKind) -> Node {
    let mut t = TextObject::point(Point::ZERO, "Type", CharStyle::default());
    t.kind = kind;
    Node::new(NodeId(id), NodeKind::Text(Box::new(t)))
}

fn rect(id: u64) -> Node {
    let r = craft_geom::rect_from_points(Point::new(0.0, 0.0), Point::new(10.0, 10.0));
    Node::path(NodeId(id), craft_geom::shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 1.0))
}

fn small(n: &Node) -> bool {
    small_node(n, LIGHT_THUMB_NODES, LIGHT_THUMB_ANCHORS, true, None)
}

/// Is `n`, an object of `doc`, small?
fn small_in(doc: &Document, n: &Node) -> bool {
    small_node(n, LIGHT_THUMB_NODES, LIGHT_THUMB_ANCHORS, true, Some(doc))
}

/// `n` with an opacity mask of `art`, disabled or not.
fn masked(mut n: Node, art: Node, disabled: bool) -> Node {
    let mut m = OpacityMask::new(art, true);
    m.disabled = disabled;
    n.extras_mut().mask = Some(Box::new(m));
    n
}

#[test]
fn the_anchors_of_an_opacity_mask_count_unless_it_is_disabled() {
    let long = || path(2, LIGHT_THUMB_ANCHORS + 1);
    assert!(!small(&masked(rect(1), long(), false)), "a small object with a long mask");
    assert!(small(&masked(rect(1), long(), true)), "a small object with a long mask that is disabled");
    let inner = Node::group(NodeId(3), vec![Arc::new(long())]);
    assert!(!small(&masked(rect(1), inner, false)), "a mask holding a long path");
    let child = Node::group(NodeId(1), vec![Arc::new(masked(rect(4), long(), false))]);
    assert!(!small(&child), "a group holding an object with a long mask");
    assert!(small_node(&masked(rect(1), long(), false), usize::MAX, LIGHT_THUMB_ANCHORS, false, None), "masks left out");
}

#[test]
fn the_first_thumbnail_goes_to_the_worker_by_anchors_as_well_as_objects() {
    assert!(!small(&path(1, LIGHT_THUMB_ANCHORS + 1)), "one long path");
    assert!(small(&path(1, LIGHT_THUMB_ANCHORS)), "a path of as many anchors as the limit");
    let group = |n: usize| Node::group(NodeId(1), (0..n).map(|i| Arc::new(rect(i as u64 + 2))).collect());
    assert!(small(&group(LIGHT_THUMB_NODES)), "many small objects");
    assert!(!small(&group(LIGHT_THUMB_NODES + 1)), "more objects than the limit");
    assert!(small(&Node::layer(NodeId(1), "Layer 1", LayerColor::Preset(0))), "an empty layer");
    let inner = Node::group(NodeId(2), vec![Arc::new(path(3, LIGHT_THUMB_ANCHORS + 1))]);
    assert!(!small(&Node::group(NodeId(1), vec![Arc::new(rect(4)), Arc::new(inner)])), "a group holding a long path");
    let halves = Node::group(NodeId(1), vec![Arc::new(path(2, LIGHT_THUMB_ANCHORS / 2)), Arc::new(path(3, LIGHT_THUMB_ANCHORS / 2 + 1))]);
    assert!(!small(&halves), "paths whose anchors together pass the limit");
    assert!(small(&area_type(1, LIGHT_THUMB_ANCHORS)), "area type whose frame has as many anchors as the limit");
    assert!(!small(&area_type(1, LIGHT_THUMB_ANCHORS + 1)), "area type with a long frame");
    assert!(small(&path_type(1, LIGHT_THUMB_ANCHORS)), "type on a path of as many anchors as the limit");
    assert!(!small(&path_type(1, LIGHT_THUMB_ANCHORS + 1)), "type on a long path");
    let both = Node::group(NodeId(1), vec![Arc::new(path(2, LIGHT_THUMB_ANCHORS / 2)), Arc::new(area_type(3, LIGHT_THUMB_ANCHORS / 2 + 1))]);
    assert!(!small(&both), "a path and an area frame whose anchors together pass the limit");
}

/// Point type `id` of `glyphs` glyphs.
fn glyphs(id: u64, glyphs: usize) -> Node {
    let t = TextObject::point(Point::ZERO, &"a".repeat(glyphs), CharStyle::default());
    Node::new(NodeId(id), NodeKind::Text(Box::new(t)))
}

/// A gradient mesh `id` of `rows` x `rows` patches.
fn mesh(id: u64, rows: u32) -> Node {
    let m = vectorcraft_doc::GradientMesh::from_surface(rows, rows, &|u, v| Point::new(u * 100.0, v * 100.0), &|_, _| Color::BLACK);
    Node::new(NodeId(id), NodeKind::Mesh(m))
}

/// An image `id` of `w` x `h` pixels.
fn image(id: u64, w: u32, h: u32) -> Node {
    let im = vectorcraft_doc::ImageObject {
        key: "im".into(),
        width: w,
        height: h,
        xf: Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    Node::new(NodeId(id), NodeKind::Image(Box::new(im)))
}

/// An instance `id` of symbol `name`.
fn instance(id: u64, name: &str) -> Node {
    Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
}

/// A document whose symbol `name` is `art`.
fn with_symbol(name: &str, art: Node) -> Document {
    let mut doc = Document::new(200.0, 200.0);
    doc.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
    doc
}

/// A placed document `id` showing file `key`, read already when `art` is given.
fn placed(id: u64, key: &str, art: Option<Node>) -> Node {
    let p = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("/art/placed.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: 100.0,
        height: 100.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    if let Some(art) = art {
        let frame = craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0);
        vectorcraft_doc::placed_document::prime(&p, Arc::new(key.as_bytes().to_vec()), (Document::new(100.0, 100.0), art, frame));
    }
    Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(p)))
}

#[test]
fn type_meshes_and_images_count_their_work_as_anchors() {
    let doc = Document::new(200.0, 200.0);
    let limit = LIGHT_THUMB_ANCHORS / GLYPH_ANCHORS;
    assert!(small_in(&doc, &glyphs(1, limit)), "type of as many glyphs as the limit");
    assert!(!small_in(&doc, &glyphs(1, limit + 1)), "type of more glyphs");
    assert!(!small_in(&doc, &glyphs(1, 5_000)), "long type");
    let beside = Node::group(NodeId(1), vec![Arc::new(glyphs(2, limit / 2)), Arc::new(path(3, LIGHT_THUMB_ANCHORS / 2 + 1))]);
    assert!(!small_in(&doc, &beside), "type and a path that together pass the limit");
    // (rows + 1)² points: 1,936 and 2,025.
    assert!(small_in(&doc, &mesh(1, 43)), "a small mesh");
    assert!(!small_in(&doc, &mesh(1, 44)), "a mesh of more points");
    let px = (LIGHT_THUMB_ANCHORS * IMAGE_PIXELS_PER_ANCHOR) as u32;
    assert!(small_in(&doc, &image(1, px / 100, 100)), "an image of as many pixels as the limit");
    assert!(!small_in(&doc, &image(1, px / 100, 101)), "a larger image");
    assert!(!small_in(&doc, &image(1, 4_000, 3_000)), "a photo");
    // Without the document only paths and frames count.
    assert!(small(&glyphs(1, 5_000)) && small(&mesh(1, 100)) && small(&image(1, 4_000, 3_000)));
}

#[test]
fn a_symbol_instance_and_a_placed_document_count_the_art_they_show() {
    let doc = with_symbol("Long", path(10, LIGHT_THUMB_ANCHORS + 1));
    assert!(!small_in(&doc, &instance(1, "Long")), "an instance of a symbol of a long path");
    assert!(small(&instance(1, "Long")), "without the document");
    assert!(small_in(&doc, &instance(1, "Missing")), "an instance of a symbol that doesn't exist");
    let doc = with_symbol("Short", path(10, LIGHT_THUMB_ANCHORS));
    assert!(small_in(&doc, &instance(1, "Short")), "an instance of a symbol of a path at the limit");
    let two = Node::group(NodeId(1), vec![Arc::new(instance(2, "Short")), Arc::new(instance(3, "Short"))]);
    assert!(!small_in(&doc, &two), "two instances whose art together passes the limit");
    let many = with_symbol("Group", Node::group(NodeId(10), (0..LIGHT_THUMB_NODES).map(|i| Arc::new(rect(i as u64 + 11))).collect()));
    assert!(!small_in(&many, &instance(1, "Group")), "a symbol of more objects than the limit");
    // Inline graphics in type draw their symbol too.
    let mut t = TextObject::point(Point::ZERO, "a", CharStyle::default());
    t.runs[0].inline = Some(vectorcraft_doc::InlineArt { symbol: "Long".into(), scale: 1.0, baseline_shift: 0.0, bounds: None });
    let long = with_symbol("Long", path(10, LIGHT_THUMB_ANCHORS + 1));
    assert!(!small_in(&long, &Node::new(NodeId(1), NodeKind::Text(Box::new(t)))), "type showing a long symbol inline");

    let doc = Document::new(200.0, 200.0);
    assert!(small_in(&doc, &placed(1, "thumbs-small-placed", Some(path(10, LIGHT_THUMB_ANCHORS)))), "a placed file of a short path");
    assert!(!small_in(&doc, &placed(1, "thumbs-long-placed", Some(path(10, LIGHT_THUMB_ANCHORS + 1)))), "a placed file of a long path");
    assert!(!small_in(&doc, &placed(1, "thumbs-unread-placed", None)), "a placed file not read yet");
}

#[test]
fn a_symbol_that_holds_itself_is_not_small_and_is_counted_to_an_end() {
    let doc = with_symbol("Loop", Node::group(NodeId(10), vec![Arc::new(rect(11)), Arc::new(instance(12, "Loop"))]));
    assert!(!small_in(&doc, &instance(1, "Loop")));
    assert!(!small_node(&instance(1, "Loop"), usize::MAX, usize::MAX, true, Some(&doc)), "without limits on objects and anchors");
    // Nested as deep as counted, the art is small.
    let mut doc = with_symbol("S0", rect(10));
    for i in 1..MAX_THUMB_NESTING {
        let art = Node::group(NodeId(10 + i as u64), vec![Arc::new(instance(100 + i as u64, &format!("S{}", i - 1)))]);
        doc.symbols.push(vectorcraft_doc::Symbol { name: format!("S{i}"), art: Arc::new(art), dynamic: false });
    }
    assert!(small_in(&doc, &instance(1, &format!("S{}", MAX_THUMB_NESTING - 1))), "symbols as deep as counted");
    let art = Node::group(NodeId(9), vec![Arc::new(instance(99, &format!("S{}", MAX_THUMB_NESTING - 1)))]);
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Deeper".into(), art: Arc::new(art), dynamic: false });
    assert!(!small_in(&doc, &instance(1, "Deeper")), "one level deeper");
}

/// A document of symbols `L0` to `L{levels}`: `L0` is an empty group, and each one above it a
/// group of `fan` instances of the one below.
fn fan_out(levels: usize, fan: usize) -> Document {
    let mut doc = with_symbol("L0", Node::group(NodeId(10), vec![]));
    let mut id = 100;
    for level in 1..=levels {
        let below = format!("L{}", level - 1);
        let kids = (0..fan)
            .map(|_| {
                id += 1;
                Arc::new(instance(id, &below))
            })
            .collect();
        id += 1;
        doc.symbols.push(vectorcraft_doc::Symbol { name: format!("L{level}"), art: Arc::new(Node::group(NodeId(id), kids)), dynamic: false });
    }
    doc
}

#[test]
fn symbols_that_each_hold_many_instances_are_counted_within_the_step_limit() {
    // 40 instances on each of 4 levels: 40⁴ (2,560,000) empty groups, and no anchors.
    let doc = fan_out(4, 40);
    let top = instance(1, "L4");
    assert!(!light_row(&top, Some(true), &doc), "a row drawn before, quick to render");
    assert!(!light_row(&top, None, &doc), "a row not drawn yet");
    let (small, steps) = weigh(&top, THUMB_COUNT_STEPS, usize::MAX, true, Some(&doc));
    assert!(!small && steps <= THUMB_COUNT_STEPS, "{steps} steps");
    let (small, steps) = weigh(&top, usize::MAX, usize::MAX, true, Some(&doc));
    assert!(!small && steps <= THUMB_COUNT_STEPS, "{steps} steps without a limit on objects");
    // 5 instances on each of 3 levels stay light once drawn quickly.
    let doc = fan_out(3, 5);
    assert!(light_row(&instance(1, "L3"), Some(true), &doc));
    assert!(!light_row(&instance(1, "L3"), Some(false), &doc), "drawn slowly");
}

#[test]
fn empty_subpaths_text_runs_and_symbol_lookups_take_steps() {
    let doc = Document::new(200.0, 200.0);
    let style = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let empty = Node::path(NodeId(1), PathData::new(vec![SubPath::default(); THUMB_COUNT_STEPS]), style.clone());
    assert!(!small_in(&doc, &empty), "a path of many empty subpaths");
    let fewer = Node::path(NodeId(1), PathData::new(vec![SubPath::default(); 100]), style);
    assert!(small_in(&doc, &fewer), "a path of a few");
    let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
    t.runs = vec![vectorcraft_doc::TextRun::new("", CharStyle::default()); THUMB_COUNT_STEPS];
    assert!(!small_in(&doc, &Node::new(NodeId(2), NodeKind::Text(Box::new(t)))), "type of many empty runs");
    let mut doc = with_symbol("S", rect(10));
    for i in 0..THUMB_COUNT_STEPS {
        doc.symbols.push(vectorcraft_doc::Symbol { name: format!("Other {i}"), art: Arc::new(rect(11)), dynamic: false });
    }
    assert!(small_in(&doc, &instance(1, "S")), "the first of many symbols");
    assert!(!small_in(&doc, &instance(1, &format!("Other {}", THUMB_COUNT_STEPS - 1))), "the last of many symbols");
}

/// A document with `n` on its layer, and `n` as the layer holds it.
fn doc_with(n: impl FnOnce(NodeId) -> Node) -> (Arc<Document>, Arc<Node>) {
    let mut doc = Document::new(200.0, 200.0);
    let layer = doc.layers.first().map(|l| l.id);
    let id = doc.alloc_id();
    doc.insert(layer, usize::MAX, n(id)).unwrap();
    let doc = Arc::new(doc);
    let node = node_arc(&doc, id).unwrap();
    (doc, node)
}

/// `n` of `doc` as `render` answers for a 24-point cell, weighed as a row not drawn before.
fn rendered(doc: &Arc<Document>, n: &Arc<Node>, request: &ThumbRequest) -> ThumbRender {
    render(n.clone(), doc.clone(), request, light_row(n, None, doc), None, false)
}

/// `render` gives a heavy node as a job, whose pixels are those `render_thumb` makes here.
fn assert_job_matches_a_render_made_here(doc: &Arc<Document>, n: &Arc<Node>) {
    let request = ThumbRequest::for_cell(24.0, 1.0);
    let ThumbRender::Later(job) = rendered(doc, n, &request) else { panic!("a heavy node is made on a lane") };
    let Ok(LoadedPicture::Image(there)) = job(&Cancel::new()) else { panic!("the job draws the node") };
    let here =
        render_thumb(&mut vectorcraft_render::Renderer::new(), doc, n, request.side, None, &thumb_options()).expect("this thread draws the node");
    let here = crate::canvas::raster::color_image_owned(here);
    assert!(here.pixels.iter().any(|p| p.a() > 0), "the thumbnail shows the art");
    assert_eq!((there.size, &there.pixels), (here.size, &here.pixels), "the same pixels");
}

#[test]
fn a_long_paths_thumbnail_is_made_on_the_worker_and_matches_one_made_here() {
    let (doc, n) = doc_with(|id| path(id.0, 50_000));
    assert_job_matches_a_render_made_here(&doc, &n);
    // A small object's thumbnail is made on this thread, at once.
    let (doc, n) = doc_with(|id| rect(id.0));
    let request = ThumbRequest::for_cell(24.0, 1.0);
    assert!(matches!(rendered(&doc, &n, &request), ThumbRender::Ready(_)));
    // A cancelled job gives no picture.
    let (doc, n) = doc_with(|id| path(id.0, 50_000));
    let ThumbRender::Later(job) = rendered(&doc, &n, &request) else { panic!("a long path is made on a lane") };
    let cancel = Cancel::new();
    cancel.cancel();
    assert!(job(&cancel).is_err());
}

#[test]
fn an_instance_of_a_long_symbols_thumbnail_is_made_on_the_worker_and_matches_one_made_here() {
    let mut doc = with_symbol("Long", path(900, 50_000));
    let layer = doc.layers.first().map(|l| l.id);
    let id = doc.alloc_id();
    doc.insert(layer, usize::MAX, instance(id.0, "Long")).unwrap();
    let doc = Arc::new(doc);
    let n = node_arc(&doc, id).unwrap();
    assert_job_matches_a_render_made_here(&doc, &n);
}

#[test]
fn a_row_whose_object_becomes_a_long_path_is_drawn_again_on_the_worker() {
    let request = ThumbRequest::for_cell(24.0, 1.0);
    let (doc, small_node) = doc_with(|id| rect(id.0));
    let (long_doc, long_node) = doc_with(|id| path(id.0, 50_000));
    let key = NodeThumb { uid: 1, node: small_node.id };
    let before = NodeThumbs::new(&doc, |_| Some(small_node.clone()));
    let after = NodeThumbs::new(&long_doc, |_| Some(long_node.clone()));
    assert_ne!(before.revision(&key, &request), after.revision(&key, &request), "a changed node is a new picture");
    assert!(matches!(before.render(&key, &request), ThumbRender::Ready(_)));
    assert!(matches!(after.render(&key, &request), ThumbRender::Later(_)), "and a long path is made on a lane");
}

#[test]
fn a_rows_thumbnail_is_handed_to_its_image_without_a_copy() {
    let request = ThumbRequest::for_cell(24.0, 1.0);
    let (doc, n) = doc_with(|id| rect(id.0));
    crate::canvas::raster::clear_handed_over();
    let ThumbRender::Ready(here) = rendered(&doc, &n, &request) else { panic!("a small object's thumbnail is made at once") };
    crate::canvas::raster::assert_handed_over(&here, "a thumbnail made here");
    let (doc, n) = doc_with(|id| path(id.0, 50_000));
    let ThumbRender::Later(job) = rendered(&doc, &n, &request) else { panic!("a long path is made on a lane") };
    crate::canvas::raster::clear_handed_over();
    let Ok(LoadedPicture::Image(there)) = job(&Cancel::new()) else { panic!("the job draws the node") };
    crate::canvas::raster::assert_handed_over(&there, "a thumbnail made on a lane");
}

/// A document put in CMYK draws its rows through ink planes: a row whose object is unchanged (a
/// Gray fill keeps its color) is drawn again, in the Layers and Links panels.
#[test]
fn rows_are_drawn_again_when_the_document_color_mode_changes() {
    let request = ThumbRequest::for_cell(24.0, 1.0);
    let (rgb, n) = doc_with(|id| rect(id.0));
    let mut edited = (*rgb).clone();
    edited.color_mode = ColorMode::Cmyk;
    let cmyk = Arc::new(edited);
    assert!(Arc::ptr_eq(&n, &node_arc(&cmyk, n.id).unwrap()), "the row's object is unchanged");
    let row = LayerThumb::pixels(RowId::Node(n.id), craft::layers::ui::thumbs::ThumbContents::LayerBounds);
    let ctx = egui::Context::default();
    let layers = |doc: &Arc<Document>| LayerThumbs::new(&ctx, doc, None).revision(&row, &request);
    let link = |doc: &Arc<Document>| NodeThumbs::new(doc, |id| node_arc(doc, id)).revision(&NodeThumb { uid: 1, node: n.id }, &request);
    assert_ne!(layers(&rgb), layers(&cmyk), "the Layers row");
    assert_ne!(link(&rgb), link(&cmyk), "the Links row");
    let before = (layers(&cmyk), link(&cmyk));
    let settings = vectorcraft_color::cms::ColorSettings { cmyk: vectorcraft_color::cms::FOGRA51_CMYK.into(), ..Default::default() };
    let cms = Arc::new(vectorcraft_color::cms::Cms::new(&settings).unwrap());
    vectorcraft_color::cms::with_active(cms, || {
        let after = (layers(&cmyk), link(&cmyk));
        assert_ne!(after.0, before.0, "Layers refreshes after a profile change");
        assert_ne!(after.1, before.1, "Links refreshes after a profile change");
        assert_eq!((layers(&cmyk), link(&cmyk)), after, "unchanged settings reuse revisions");
        let missing = NodeThumbs::new(&cmyk, |_| None);
        assert_eq!(missing.revision(&NodeThumb { uid: 1, node: n.id }, &request), Revision::default());
    });
}

/// Document Setup › Don't Fill Open Paths changes the picture of a row whose object is unchanged.
#[test]
fn rows_are_drawn_again_when_open_paths_stop_being_filled() {
    let request = ThumbRequest::for_cell(24.0, 1.0);
    let (off, n) = doc_with(|id| rect(id.0));
    let mut edited = (*off).clone();
    edited.setup.dont_fill_open_paths = true;
    let on = Arc::new(edited);
    assert!(Arc::ptr_eq(&n, &node_arc(&on, n.id).unwrap()), "the row's object is unchanged");
    let row = LayerThumb::pixels(RowId::Node(n.id), craft::layers::ui::thumbs::ThumbContents::LayerBounds);
    let ctx = egui::Context::default();
    let layers = |doc: &Arc<Document>| LayerThumbs::new(&ctx, doc, None).revision(&row, &request);
    assert_ne!(layers(&off), layers(&on));
    assert_eq!(layers(&on), layers(&on));
}

/// A row whose object is unchanged is drawn again, in the Layers and Links panels, when a definition the object draws by
/// name changes. A new title draws nothing again.
#[test]
fn rows_are_drawn_again_when_a_definition_they_draw_changes() {
    use vectorcraft_color::Swatch;
    type Edit = (&'static str, fn(&mut Document));
    let request = ThumbRequest::for_cell(24.0, 1.0);
    let mut start = with_symbol("Badge", rect(900));
    start.patterns.push(vectorcraft_doc::pattern::PatternDef::new("Checks", vec![Arc::new(rect(901))]));
    let ink = Swatch { name: "Ink One".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), global: true, spot: false };
    start.swatches.push(ink);
    let layer = start.layers.first().map(|l| l.id);
    let id = start.alloc_id();
    start.insert(layer, usize::MAX, instance(id.0, "Badge")).unwrap();
    let start = Arc::new(start);
    let edits: [Edit; _] = [
        ("symbol art", |d| d.symbols[0].art = Arc::new(rect(902))),
        ("pattern art", |d| d.patterns[0].art = vec![Arc::new(rect(903))]),
        ("spot flag", |d| d.swatch_mut("Ink One").unwrap().spot = true),
    ];
    let row = LayerThumb::pixels(RowId::Node(id), craft::layers::ui::thumbs::ThumbContents::LayerBounds);
    let ctx = egui::Context::default();
    let layers = |doc: &Arc<Document>| LayerThumbs::new(&ctx, doc, None).revision(&row, &request);
    let link = |doc: &Arc<Document>| NodeThumbs::new(doc, |id| node_arc(doc, id)).revision(&NodeThumb { uid: 1, node: id }, &request);
    let edited = |edit: fn(&mut Document)| {
        let mut doc = (*start).clone();
        edit(&mut doc);
        let doc = Arc::new(doc);
        assert!(Arc::ptr_eq(&node_arc(&doc, id).unwrap(), &node_arc(&start, id).unwrap()), "the row's object is unchanged");
        doc
    };
    for (what, edit) in edits {
        let doc = edited(edit);
        assert_ne!(layers(&doc), layers(&start), "the Layers row: {what}");
        assert_ne!(link(&doc), link(&start), "the Links row: {what}");
    }
    let renamed = edited(|d| d.title = "Another".into());
    assert_eq!((layers(&renamed), link(&renamed)), (layers(&start), link(&start)), "a title draws nothing");
}

/// A deferred picture retains its requested settings even when another frame changes them.
#[test]
fn deferred_thumbnails_keep_the_requested_color_settings() {
    use vectorcraft_color::cms::{Cms, ColorSettings, DEVICE_CMYK, with_active};
    let mut d = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
    let n = Node::path(
        d.alloc_id(),
        craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0)),
        Appearance::basic(Paint::solid(Color::gray(0.9)), Paint::None, 0.0),
    );
    let (n, doc) = (Arc::new(n), Arc::new(d));
    let request = ThumbRequest::for_cell(24.0, 1.0);
    let requested = Arc::new(Cms::default());
    let settings = ColorSettings { cmyk: DEVICE_CMYK.into(), ..Default::default() };
    let other = Arc::new(Cms::new(&settings).unwrap());
    let ready = |cms| {
        with_active(cms, || {
            let ThumbRender::Ready(img) = render(n.clone(), doc.clone(), &request, true, None, false) else { panic!("the node draws") };
            img
        })
    };
    let expected = ready(requested.clone());
    assert_ne!(expected.pixels, ready(other.clone()).pixels, "the two settings show different inks");
    let make = || with_active(requested.clone(), || render(n.clone(), doc.clone(), &request, false, None, false));
    let ThumbRender::Later(job) = make() else { panic!("a deferred picture") };
    let Ok(LoadedPicture::Image(actual)) = with_active(other, || job(&Cancel::new())) else { panic!("the job draws") };
    assert_eq!(actual.pixels, expected.pixels, "the ready picture belongs to its requested revision");
    let ThumbRender::Later(job) = make() else { panic!("a deferred picture") };
    let cancel = Cancel::new();
    cancel.cancel();
    assert!(job(&cancel).is_err(), "captured settings do not revive a canceled request");
}

/// The thumbnail `source` makes at once for row `key`.
fn made_now(source: &LayerThumbs<'_>, key: &LayerThumb<RowId>, request: &ThumbRequest) -> egui::ColorImage {
    let ThumbRender::Ready(img) = source.render(key, request) else { panic!("a small object's thumbnail is made at once") };
    img
}

#[test]
fn layers_stop_starting_synchronous_thumbnails_in_one_frame() {
    let mut doc = Document::new(200.0, 200.0);
    let layer = doc.layers.first().map(|layer| layer.id);
    let rows: Vec<_> = (0..24)
        .map(|_| {
            let id = doc.alloc_id();
            doc.insert(layer, usize::MAX, rect(id.0)).unwrap();
            LayerThumb::pixels(RowId::Node(id), craft::layers::ui::thumbs::ThumbContents::LayerBounds)
        })
        .collect();
    let doc = Arc::new(doc);
    let request = ThumbRequest::for_cell(24.0, 1.0);
    let ctx = egui::Context::default();
    let source = LayerThumbs::new(&ctx, &doc, None);
    let synchronous = rows.iter().filter(|key| matches!(source.render_with_clock(key, &request, || 0.0), ThumbRender::Ready(_))).count();
    assert_eq!(synchronous, SYNC_THUMB_COUNT, "a single frame rendered {synchronous} thumbnails on the UI thread");
    assert!(rows.len() > synchronous);
}

#[test]
fn thumbnail_render_cost_defers_the_rest_of_the_frame_with_identical_pixels() {
    let (doc, node) = doc_with(|id| rect(id.0));
    let key = LayerThumb::pixels(RowId::Node(node.id), craft::layers::ui::thumbs::ThumbContents::LayerBounds);
    let request = ThumbRequest::for_cell(24.0, 1.0);
    let ctx = egui::Context::default();
    let now = std::cell::Cell::new(0.0);
    let clock = || {
        let tick = now.get();
        now.set(tick + 5.0);
        tick
    };
    let mut synchronous = 0;
    let mut deferred = 0;
    let mut expected = None;
    ctx.options_mut(|options| options.max_passes = std::num::NonZeroUsize::MIN.saturating_add(1));
    let mut frame = ctx.run_ui(Default::default(), |ui| {
        let source = LayerThumbs::new(ui.ctx(), &doc, Some(PAPER));
        if ui.ctx().current_pass_index() == 0 {
            for _ in 0..5 {
                match source.render_with_clock(&key, &request, clock) {
                    ThumbRender::Ready(image) => {
                        synchronous += 1;
                        expected = Some(image);
                    }
                    ThumbRender::Later(job) => {
                        deferred += 1;
                        let Ok(LoadedPicture::Image(image)) = job(&Cancel::new()) else { panic!("the deferred row draws") };
                        let before = expected.as_ref().expect("the row first rendered synchronously");
                        assert_eq!((image.size, &image.pixels), (before.size, &before.pixels));
                    }
                    _ => panic!("a rectangle has a thumbnail"),
                }
            }
            ui.ctx().request_discard("test another pass within the frame");
        } else {
            assert!(matches!(source.render_with_clock(&key, &request, clock), ThumbRender::Later(_)), "the next pass shares the spent budget");
        }
    });
    frame.textures_delta.clear();
    assert_eq!(frame.platform_output.num_completed_passes, 2);
    assert_eq!((synchronous, deferred), (2, 3), "only the first two simulated renders fit the frame");
    ctx.run_ui(Default::default(), |ui| {
        let source = LayerThumbs::new(ui.ctx(), &doc, Some(PAPER));
        assert!(matches!(source.render_with_clock(&key, &request, clock), ThumbRender::Ready(_)), "the next frame starts a fresh budget");
    })
    .textures_delta
    .clear();
}

#[test]
fn layer_thumbnails_show_art_on_white_paper_unless_the_canvas_shows_the_transparency_grid() {
    let mut session = vectorcraft_engine::Session::new();
    session.execute("file.new", &serde_json::json!({"width": 200, "height": 200})).unwrap();
    // A thin black line down the middle: the thumbnail's corners are outside its art.
    let (doc, n) = doc_with(|id| path(id.0, 3));
    let key = LayerThumb::pixels(RowId::Node(n.id), craft::layers::ui::thumbs::ThumbContents::LayerBounds);
    let request = ThumbRequest::for_cell(24.0, 1.0);
    let ctx = egui::Context::default();
    let paper = |session: &vectorcraft_engine::Session| layer_paper(session.active().unwrap(), session.prefs.transparency_grid_by_default);
    let hidden = LayerThumbs::new(&ctx, &doc, paper(&session));
    let img = made_now(&hidden, &key, &request);
    assert_eq!(img.pixels[0], egui::Color32::WHITE, "with the grid hidden, white paper fills the corner");
    assert!(img.pixels.iter().any(|p| p.r() < 128), "and the line draws over it");
    session.prefs.transparency_grid_by_default = true;
    let ctx = egui::Context::default();
    let shown = LayerThumbs::new(&ctx, &doc, paper(&session));
    let img = made_now(&shown, &key, &request);
    assert_eq!(img.pixels[0].a(), 0, "with the grid shown, the corner is transparent and the checkerboard shows through");
    assert_ne!(hidden.revision(&key, &request), shown.revision(&key, &request), "showing the grid draws the thumbnails again");
    session.execute("view.transparencyGrid", &serde_json::json!({})).unwrap();
    let explicit_off = LayerThumbs::new(&ctx, &doc, paper(&session));
    assert_eq!(explicit_off.paper, hidden.paper, "explicitly hiding the grid restores white paper despite the default");
    assert_eq!(explicit_off.revision(&key, &request), hidden.revision(&key, &request), "the white-paper thumbnail is reusable");
}
