use super::*;
use crate::testutil::*;
use vectorcraft_doc::{Appearance, Document, Node, NodeKind, Selection};

/// With key-object transforms enabled, the Selection tool's actual handle geometry and drag
/// matrix use the key object's box. The default continues to use the complete selection box.
#[test]
fn selection_box_drag_uses_the_key_object_box_only_when_enabled() {
    let (mut d, key) = doc_with_rect();
    let second = d.alloc_id();
    d.insert(
        Some(d.layers[0].id),
        1,
        Node::path(second, craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 400.0)), Appearance::default_art()),
    )
    .unwrap();
    let mut selection = Selection::default();
    selection.set([key, second]);
    selection.key = Some(key);
    let p = paint();

    for (enabled, handle, destination, expected_scale) in
        [(false, Point::new(400.0, 400.0), Point::new(500.0, 500.0), 4.0 / 3.0), (true, Point::new(200.0, 200.0), Point::new(300.0, 300.0), 2.0)]
    {
        let c = ToolContext {
            transform_key_object_each: enabled,
            smart_guides: false,
            snap_to_point: false,
            snap_to_grid: false,
            ..cx(&d, &selection, &p)
        };
        assert_eq!(selection_box(&c).unwrap().rect, Rect::new(100.0, 100.0, 400.0, 400.0));
        if enabled {
            assert_eq!(shown_transform_box(&c).unwrap().rect, Rect::new(100.0, 100.0, 200.0, 200.0));
            assert_eq!(shown_box(&c).unwrap().rect, selection_box(&c).unwrap().rect, "shape-widget bounds stay full-selection");
        } else {
            assert_eq!(shown_transform_box(&c), shown_box(&c));
        }
        assert!(crate::select::bbox_handle_at(&c, handle), "enabled={enabled}");
        let mut tool = SelectionTool::default();
        assert_eq!(tool.pointer(&c, &ev(PointerKind::Down, handle.x, handle.y)), vec![Action::Begin("Scale".into())]);
        let preview = tool.pointer(&c, &ev(PointerKind::Drag, destination.x, destination.y));
        assert!(
            matches!(preview.as_slice(), [Action::Preview(command, params)] if command == "object.transform" && (params["matrix"][0].as_f64().unwrap() - expected_scale).abs() < 1e-9),
            "enabled={enabled}: {preview:?}"
        );
    }
}

mod each;
mod turned;

/// #6618: the Selection tool isolates a live blend from a key or an intermediate step,
/// subject to Double Click To Isolate, without expanding the blend.
#[test]
fn double_click_isolates_a_live_blend_when_enabled() {
    use craft_geom::shapes;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
    use vectorcraft_doc::{Appearance, Document, Node, NodeKind};

    let mut d = Document::new(600.0, 400.0);
    let layer = d.layers[0].id;
    let blend = d.alloc_id();
    let keys = [100.0, 300.0]
        .into_iter()
        .map(|x| std::sync::Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 100.0, x + 40.0, 140.0)), Appearance::default_art())))
        .collect();
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
    d.insert(Some(layer), 0, Node::new(blend, NodeKind::Blend { children: keys, spec })).unwrap();
    let mut selected = Selection::default();
    selected.set([blend]);
    let paint = paint();
    for x in [120.0, 220.0, 320.0] {
        let event = ev(PointerKind::DoubleClick, x, 120.0);
        let enabled = cx(&d, &selected, &paint);
        assert_eq!(
            SelectionTool::default().pointer(&enabled, &event),
            vec![Action::Exec("object.isolate".into(), json!({"id": blend.0}))],
            "a double-click at {x} isolates the live blend"
        );
        let disabled = ToolContext { double_click_isolate: false, ..enabled };
        assert!(SelectionTool::default().pointer(&disabled, &event).is_empty(), "disabled at {x}");
    }
}

/// A press of the Selection tool on empty canvas starts no selection of the clipping path of a layer
/// whose Exclude and Transform effects draw the art elsewhere, also where the clipping path is
/// stored. A press on the drawn result selects the object it is drawn from. A selected object is not
/// held by the part of it that the clipping path would hide without the effects.
#[test]
fn a_press_on_empty_canvas_leaves_the_clipping_path_of_a_moved_layer_alone() {
    use vectorcraft_doc::{Appearance, Effect, Node};
    vectorcraft_doc::hit::set_drawn_art(vectorcraft_effects::preview::drawn_art);
    let mut d = Document::new(500.0, 500.0);
    let layer = d.layers[0].id;
    let (mask, art) = (d.alloc_id(), d.alloc_id());
    let square = |x0: f64, x1: f64| craft_geom::shapes::rectangle(Rect::new(x0, 100.0, x1, 200.0));
    d.insert(Some(layer), 0, Node::path(mask, square(100.0, 160.0), Appearance::default())).unwrap();
    d.insert(Some(layer), 1, Node::path(art, square(100.0, 200.0), Appearance::default_art())).unwrap();
    let n = d.node_mut(layer).unwrap();
    n.set_clips(true);
    let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
    n.appearance.effects.extend([effect("pathfinder.exclude", json!({})), effect("distort.transform", json!({"moveH": 200}))]);
    let (mut s, p) = (Selection::default(), paint());
    // The ids of the `select.set` that a press at `x` runs.
    let pressed = |d: &Document, s: &Selection, x: f64| {
        let actions = SelectionTool::default().pointer(&cx(d, s, &p), &ev(PointerKind::Down, x, 150.0));
        actions.iter().find_map(|a| match a {
            Action::Exec(c, v) if c == "select.set" => Some(v["ids"].clone()),
            _ => None,
        })
    };
    // Exclude leaves the art from 160 to 200, which the Transform effect draws from 360 to 400.
    let ids = |id: NodeId| Some(json!([id.0]));
    assert_eq!([100.0, 160.0].map(|x| pressed(&d, &s, x)), [None, None], "the stored outline");
    assert_eq!(pressed(&d, &s, 380.0), ids(art), "the drawn result");
    s.set([art]);
    assert_eq!(selected_hidden_at(&d, Point::new(180.0, 150.0), cx(&d, &s, &p).selection_hit_options(), &s.objects), None);
    s.clear();
    d.node_mut(layer).unwrap().appearance.effects.iter_mut().for_each(|e| e.visible = false);
    assert_eq!(pressed(&d, &s, 160.0), ids(mask), "the plain clipping layer");
}

/// While an opacity mask is edited, a press on a selected Shaper original shape moves it, over the
/// art the group shows and over a part of the shape the group does not show. A press on an original
/// shape that is not selected selects the Shaper Group or starts a marquee, as before.
#[test]
fn a_press_on_a_selected_shaper_source_moves_it_while_a_mask_is_edited() {
    let (mut d, g, sources, _) = doc_with_shaper_group();
    let rect = d.layers[0].children().unwrap()[0].id;
    let layer = d.layers[0].id;
    d.mask_edit = Some(vectorcraft_doc::MaskEdit { object: rect, layer });
    let ids: Vec<NodeId> = d.node(sources).unwrap().children().unwrap().iter().map(|n| n.id).collect();
    let (mut s, p) = (Selection::default(), paint());
    s.set([ids[1]]);
    let c = ToolContext { isolation: Some(layer), ..cx(&d, &s, &p) };
    for x in [75.0, 125.0] {
        let mut t = SelectionTool::default();
        assert_eq!(t.cursor(&c, Point::new(x, 350.0), Mods::default()), Cursor::SelectionMove, "at {x}");
        let down = t.pointer(&c, &ev(PointerKind::Down, x, 350.0));
        assert!(!down.iter().any(|a| matches!(a, Action::Exec(c, _) if c == "select.set")), "at {x}: {down:?}");
        let drag = t.pointer(&c, &ev(PointerKind::Drag, x + 20.0, 350.0));
        assert!(drag.iter().any(|a| matches!(a, Action::Preview(c, _) if c == "object.transform")), "at {x}: {drag:?}");
    }
    s.set([ids[0]]);
    let c = ToolContext { isolation: Some(layer), ..cx(&d, &s, &p) };
    let down = SelectionTool::default().pointer(&c, &ev(PointerKind::Down, 125.0, 350.0));
    assert!(down.is_empty(), "{down:?}");
    let down = SelectionTool::default().pointer(&c, &ev(PointerKind::Down, 75.0, 350.0));
    assert!(down.iter().any(|a| matches!(a, Action::Exec(c, v) if c == "select.set" && v["ids"] == json!([g.0]))), "{down:?}");
}

/// While an opacity mask is edited, a selected Shaper original shape that is not the first selected
/// object still moves on a press, and an object in front of the Shaper Group keeps the press.
#[test]
fn a_selected_shaper_source_moves_after_other_objects_and_behind_front_art() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, _, sources, _) = doc_with_shaper_group();
    let rect = d.layers[0].children().unwrap()[0].id;
    let layer = d.layers[0].id;
    d.mask_edit = Some(vectorcraft_doc::MaskEdit { object: rect, layer });
    let ids: Vec<NodeId> = d.node(sources).unwrap().children().unwrap().iter().map(|n| n.id).collect();
    let (mut s, p) = (Selection::default(), paint());
    s.set([rect, ids[1]]);
    let c = ToolContext { isolation: Some(layer), ..cx(&d, &s, &p) };
    let mut t = SelectionTool::default();
    assert_eq!(t.cursor(&c, Point::new(125.0, 350.0), Mods::default()), Cursor::SelectionMove);
    let down = t.pointer(&c, &ev(PointerKind::Down, 125.0, 350.0));
    assert!(!down.iter().any(|a| matches!(a, Action::Exec(c, _) if c == "select.set")), "{down:?}");
    let drag = t.pointer(&c, &ev(PointerKind::Drag, 145.0, 350.0));
    assert!(drag.iter().any(|a| matches!(a, Action::Preview(c, _) if c == "object.transform")), "{drag:?}");
    let front = d.alloc_id();
    let square = craft_geom::shapes::rectangle(Rect::new(110.0, 340.0, 140.0, 360.0));
    d.insert(Some(layer), 2, Node::path(front, square, Appearance::default_art())).unwrap();
    s.set([ids[1]]);
    let c = ToolContext { isolation: Some(layer), ..cx(&d, &s, &p) };
    assert_ne!(SelectionTool::default().cursor(&c, Point::new(125.0, 350.0), Mods::default()), Cursor::SelectionMove);
    let down = SelectionTool::default().pointer(&c, &ev(PointerKind::Down, 125.0, 350.0));
    assert!(down.iter().any(|a| matches!(a, Action::Exec(c, v) if c == "select.set" && v["ids"] == json!([front.0]))), "{down:?}");
}

fn ev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
    PointerEvent::new(kind, x, y)
}

#[test]
fn nearby_anchor_labels_follow_isolation_at_the_same_document_revision() {
    let _held = hold_outside_inputs();
    let mut d = Document::new(200.0, 200.0);
    let layer = d.layers[0].id;
    let first = d.alloc_id();
    let second = d.alloc_id();
    let anchor = Point::new(40.0, 40.0);
    for (id, at) in [(first, anchor), (second, Point::new(80.0, 80.0))] {
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[at], false));
        d.insert(Some(layer), 0, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    }
    let (selection, paint, memo) = (Selection::default(), paint(), PreviewMemo::default());
    let c = ToolContext { revision: (1, 1), preview_memo: Some(&memo), anchor_path_labels: true, ..cx(&d, &selection, &paint) };
    let p = anchor - Vec2::new(3.0, 3.0);
    let label = Some((anchor, "anchor"));
    assert_eq!(SelectionTool::nearby_guide_anchor(&c, p), label);
    let measured = memo.measurements();
    assert_eq!(SelectionTool::nearby_guide_anchor(&c, p), label, "repeated hover with the same scope");
    assert_eq!(memo.measurements(), measured, "the second hover reuses the source boxes");
    for (id, expected) in [(second, None), (first, label), (NodeId(u64::MAX), None)] {
        let isolated = ToolContext { isolation: Some(id), ..c };
        assert_eq!(SelectionTool::nearby_guide_anchor(&isolated, p), expected, "isolation scope {id:?}");
    }
    assert_eq!(SelectionTool::nearby_guide_anchor(&c, p), label);
}

thread_local! {
    /// How many covering-art hit tests [`SelectionTool::nearby_guide_anchor`] made on this thread.
    pub(super) static COVERING_ART_TESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Adds an open path with an anchor at each of `anchors` to `d`'s first layer, under its other art.
fn add_anchors_below(d: &mut Document, anchors: &[Point]) -> NodeId {
    let id = d.alloc_id();
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(anchors, false));
    d.insert(Some(d.layers[0].id), 0, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    id
}

/// Hovering back and forth over anchors, most of them covered by a filled rectangle, tests each
/// anchor for covering art once, and labels the same anchors as testing them on every move.
#[test]
fn hovering_over_the_same_anchors_tests_each_for_covering_art_once() {
    let (mut d, _) = doc_with_rect();
    let anchors: Vec<Point> = (0..26).map(|i| Point::new(84.0 + 4.0 * f64::from(i), 130.0)).collect();
    add_anchors_below(&mut d, &anchors);
    let (selection, paint, memo) = (Selection::default(), paint(), PreviewMemo::default());
    let every_move = ToolContext { revision: (1, 1), anchor_path_labels: true, ..cx(&d, &selection, &paint) };
    let kept = ToolContext { preview_memo: Some(&memo), ..every_move };
    let hover = |c: &ToolContext| {
        let before = COVERING_ART_TESTS.with(std::cell::Cell::get);
        let mut tool = SelectionTool::default();
        let labels: Vec<HoverPoint> = (0..120)
            .map(|i| {
                let step = i % 40;
                tool.pointer(c, &ev(PointerKind::Move, 84.0 + 5.0 * f64::from(step.min(40 - step)), 127.0));
                tool.hover
            })
            .collect();
        (labels, COVERING_ART_TESTS.with(std::cell::Cell::get) - before)
    };
    let (expected, tested_every_move) = hover(&every_move);
    // A test running beside this one can read a placed file, and each read drops the kept answers once.
    let reads = vectorcraft_doc::placed_document::reads_revision();
    let (labels, tested) = hover(&kept);
    let passes = 1 + (vectorcraft_doc::placed_document::reads_revision() - reads) as usize;
    assert!(expected.contains(&None) && expected.iter().any(Option::is_some), "some anchors are covered and some are not: {expected:?}");
    assert_eq!(labels, expected);
    assert!(tested_every_move >= 120, "without a memo each move tests the anchors near it again: {tested_every_move}");
    assert!(tested <= passes * anchors.len(), "{tested} covering-art tests for {} anchors ({tested_every_move} without a memo)", anchors.len());

    // Reading a placed file can change what covers an anchor without a new revision.
    read_a_placed_preview();
    let before = COVERING_ART_TESTS.with(std::cell::Cell::get);
    SelectionTool::default().pointer(&kept, &ev(PointerKind::Move, 150.0, 127.0));
    assert!(COVERING_ART_TESTS.with(std::cell::Cell::get) > before, "the anchors are tested again once a placed file is read");
}

/// Reads the saved preview of a placed document, which `placed_document::reads_revision` counts.
fn read_a_placed_preview() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType};
    let image = Image::from_raw(1, 1, ChannelLayout::Rgba, SampleType::U8, vec![0, 0, 0, 255]).unwrap();
    let png = craft_image_codecs::encode(&image, Format::Png, &EncodeOptions::default()).unwrap();
    let mut blob = vectorcraft_doc::ImageBlob::new("application/pdf", Vec::new());
    blob.proxy = Some(std::sync::Arc::new(png));
    let mut d = Document::new(200.0, 200.0);
    let id = add_linked_page(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), "page.pdf");
    let NodeKind::PlacedDocument(placed) = &d.node(id).unwrap().kind else { panic!("not a placed document") };
    assert!(vectorcraft_doc::placed_document::read_saved_preview(placed, &blob).is_some(), "the preview is read");
}

/// An edit that uncovers or covers an anchor changes its label on the next move, and so does a
/// hit-test option that changes what covers it, at the same revision.
#[test]
fn an_anchor_label_follows_the_art_covering_it() {
    let (mut d, cover) = doc_with_rect();
    let anchor = Point::new(120.0, 130.0);
    add_anchors_below(&mut d, &[anchor]);
    let mut clear = d.clone();
    clear.node_mut(cover).unwrap().transform(Affine::translate((200.0, 0.0)), false);
    let (selection, paint, memo) = (Selection::default(), paint(), PreviewMemo::default());
    let covered = ToolContext { revision: (1, 1), preview_memo: Some(&memo), anchor_path_labels: true, ..cx(&d, &selection, &paint) };
    let p = anchor - Vec2::new(3.0, 3.0);
    let label = Some((anchor, "anchor"));
    assert_eq!(SelectionTool::nearby_guide_anchor(&covered, p), None);
    let uncovered = ToolContext { revision: (1, 2), doc: &clear, ..covered };
    assert_eq!(SelectionTool::nearby_guide_anchor(&uncovered, p), label, "the rectangle moved away");
    let covered = ToolContext { revision: (1, 3), ..covered };
    assert_eq!(SelectionTool::nearby_guide_anchor(&covered, p), None, "the rectangle moved back");
    let outline = ToolContext { outline: true, ..covered };
    assert_eq!(SelectionTool::nearby_guide_anchor(&outline, p), label, "nothing covers an anchor in Outline view");
    assert_eq!(SelectionTool::nearby_guide_anchor(&covered, p), None);
}

thread_local! {
    /// How many times this thread has found images that do not decode: with any, no image does.
    static UNDECODABLE_IMAGES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// An anchor under an image is labeled on the next move once the image turns out not to decode, at the
/// same document revision.
#[test]
fn an_anchor_label_shows_once_the_image_over_it_does_not_decode() {
    vectorcraft_doc::hit::set_image_decodes(|_| UNDECODABLE_IMAGES.get() == 0, || UNDECODABLE_IMAGES.get());
    let _held = hold_outside_inputs();
    let (mut d, cover) = doc_with_rect();
    let anchor = Point::new(120.0, 130.0);
    add_anchors_below(&mut d, &[anchor]);
    d.images.insert("k".into(), vectorcraft_doc::ImageBlob::new("image/png", vec![1]));
    let xf = Affine::IDENTITY;
    let im = vectorcraft_doc::ImageObject { key: "k".into(), width: 200, height: 200, xf, link: None, placement: Default::default(), pixels: None };
    d.node_mut(cover).unwrap().kind = NodeKind::Image(Box::new(im));
    let (selection, paint, memo) = (Selection::default(), paint(), PreviewMemo::default());
    let c = ToolContext { revision: (1, 1), preview_memo: Some(&memo), anchor_path_labels: true, ..cx(&d, &selection, &paint) };
    let p = anchor - Vec2::new(3.0, 3.0);
    assert_eq!(SelectionTool::nearby_guide_anchor(&c, p), None, "the image covers the anchor");
    UNDECODABLE_IMAGES.set(1);
    assert_eq!(SelectionTool::nearby_guide_anchor(&c, p), Some((anchor, "anchor")));
}

/// Two paths with an anchor at the same place, one over some art and one under it, each keep their
/// own answer.
#[test]
fn anchors_at_the_same_place_are_tested_for_covering_art_by_path() {
    let mut coverage = AnchorCoverage::new(vectorcraft_doc::hit::HitOptions::default());
    let at = Point::new(1.0, 2.0);
    assert!(coverage.uncovered(NodeId(1), at, || true));
    assert!(!coverage.uncovered(NodeId(2), at, || false), "another path's anchor at the same place");
    assert!(coverage.uncovered(NodeId(1), at, || false), "kept");
}

/// The checked anchors of a large drawing do not pile up while the pointer crosses it, and the
/// anchors of two full hovers are kept together.
#[test]
fn the_kept_anchor_checks_have_a_limit_above_two_full_hovers() {
    let mut coverage = AnchorCoverage::new(vectorcraft_doc::hit::HitOptions::default());
    let two_hovers = 2 * ANCHOR_BUDGET as u64;
    for id in 0..two_hovers {
        assert!(coverage.uncovered(NodeId(id), Point::ZERO, || true));
    }
    assert!((0..two_hovers).all(|id| coverage.uncovered(NodeId(id), Point::ZERO, || false)), "every answer is kept");
    let last = 2 * AnchorCoverage::KEPT as u64;
    for id in two_hovers..=last {
        assert!(coverage.uncovered(NodeId(id), Point::ZERO, || true));
        assert!(coverage.uncovered.len() <= AnchorCoverage::KEPT);
    }
    assert!(coverage.uncovered(NodeId(last), Point::ZERO, || false), "the last one is kept");
}

/// A Selection tool press on a clip group's mask edge, where the art it clips lies over it,
/// selects the clip group, as a press on the art inside does.
#[test]
fn a_press_on_a_masks_edge_selects_its_clip_group() {
    let (d, g, _, _) = doc_with_masked_square();
    let (s, p) = (Selection::default(), paint());
    for x in [500.0, 501.5, 450.0] {
        let a = SelectionTool::default().pointer(&cx(&d, &s, &p), &ev(PointerKind::Down, x, 450.0));
        assert!(a.iter().any(|a| matches!(a, Action::Exec(c, v) if c == "select.set" && v["ids"] == json!([g.0]))), "at {x}: {a:?}");
    }
    // Just outside the mask, beyond the tolerance, the clipped-away art isn't there.
    let a = SelectionTool::default().pointer(&cx(&d, &s, &p), &ev(PointerKind::Down, 520.0, 450.0));
    assert!(!a.iter().any(|a| matches!(a, Action::Exec(c, _) if c == "select.set")), "{a:?}");
}

/// #3748: in isolation mode a press on the art that the isolated clip group hides outside its
/// mask selects that art, and a drag from there moves it. Outside isolation mode the same
/// press starts a marquee.
#[test]
fn isolation_drags_the_art_a_clip_group_hides() {
    let (d, g, _, art) = doc_with_masked_square();
    let (none, p) = (Selection::default(), paint());
    let mut picked = Selection::default();
    picked.add(art);
    let mut t = SelectionTool::default();
    let a = t.pointer(&ToolContext { isolation: Some(g), ..cx(&d, &none, &p) }, &ev(PointerKind::Down, 530.0, 450.0));
    assert_eq!(a, vec![Action::Exec("select.set".into(), json!({ "ids": [art.0] }))]);
    let a = t.pointer(&ToolContext { isolation: Some(g), ..cx(&d, &picked, &p) }, &ev(PointerKind::Drag, 430.0, 450.0));
    let Some(Action::Preview(c, v)) = a.get(1) else { panic!("{a:?}") };
    assert_eq!((c.as_str(), v["matrix"][4].as_f64(), v["matrix"][5].as_f64()), ("object.transform", Some(-100.0), Some(0.0)));
    let mut t = SelectionTool::default();
    assert!(t.pointer(&cx(&d, &none, &p), &ev(PointerKind::Down, 530.0, 450.0)).is_empty());
    assert!(matches!(t.state, State::Marquee { .. }), "not isolated");
}

/// The art of a selected clipped object (picked in the Layers panel), pressed where its mask
/// hides it, is grabbed: a drag moves the selection (the art, not its clip group) and a click
/// keeps it selected. With nothing of it selected, or with Shift, a press there starts a marquee.
#[test]
fn a_press_where_a_mask_hides_a_selected_object_drags_it() {
    let (d, _, _, art) = doc_with_masked_square();
    let p = paint();
    let mut picked = Selection::default();
    picked.add(art);
    let shift = |kind, x, y| {
        let mut e = ev(kind, x, y);
        e.mods.shift = true;
        e
    };
    let changes_selection = |a: &[Action]| a.iter().any(|a| matches!(a, Action::Exec(c, _) if c.starts_with("select.")));
    // (370, 450): on the art, outside the mask (400..500).
    let mut t = SelectionTool::default();
    let c = cx(&d, &picked, &p);
    assert!(t.pointer(&c, &ev(PointerKind::Down, 370.0, 450.0)).is_empty());
    let a = t.pointer(&c, &ev(PointerKind::Drag, 390.0, 470.0));
    assert!(a.iter().any(|a| matches!(a, Action::Begin(n) if n == "Move")), "{a:?}");
    assert!(a.iter().any(|a| matches!(a, Action::Preview(c, _) if c == "object.transform")), "{a:?}");
    assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 390.0, 470.0)), vec![Action::Commit]);
    // A click there keeps the selection.
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Down, 370.0, 450.0));
    assert!(!changes_selection(&t.pointer(&c, &ev(PointerKind::Up, 370.0, 450.0))));
    // Nothing selected: a marquee, and a click deselects.
    let none = Selection::default();
    let c = cx(&d, &none, &p);
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Down, 370.0, 450.0));
    assert!(!t.pointer(&c, &ev(PointerKind::Drag, 390.0, 470.0)).iter().any(|a| matches!(a, Action::Begin(_))));
    // Shift: a marquee that adds to the selection.
    let c = cx(&d, &picked, &p);
    let mut t = SelectionTool::default();
    t.pointer(&c, &shift(PointerKind::Down, 370.0, 450.0));
    assert!(!t.pointer(&c, &shift(PointerKind::Drag, 390.0, 470.0)).iter().any(|a| matches!(a, Action::Begin(_))));
    // An object a click hits there wins: a press on a square over that point selects it.
    let mut d = d;
    let (front, l) = (d.alloc_id(), d.layers[0].id);
    let square = craft_geom::shapes::rectangle(Rect::new(350.0, 430.0, 390.0, 470.0));
    d.insert(Some(l), 2, vectorcraft_doc::Node::path(front, square, vectorcraft_doc::Appearance::default_art())).unwrap();
    let a = SelectionTool::default().pointer(&cx(&d, &picked, &p), &ev(PointerKind::Down, 370.0, 450.0));
    assert!(a.iter().any(|a| matches!(a, Action::Exec(c, v) if c == "select.set" && v["ids"] == json!([front.0]))), "{a:?}");
}

/// #8538: while guides are locked or hidden (`guides` off), a Selection tool marquee that touches
/// only a guide path in a group selects nothing, so a drag can't move the guide; one that touches
/// the group's other member selects the group. With guides unlocked, the guide takes the group.
#[test]
fn a_marquee_over_a_locked_guide_in_a_group_selects_nothing() {
    let mut d = Document::new(800.0, 600.0);
    let l = d.layers[0].id;
    let (gid, guide_id, art_id) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let mut guide = vectorcraft_doc::Node::path(
        guide_id,
        craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 120.0, 120.0)),
        vectorcraft_doc::Appearance::default_art(),
    );
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    let art = vectorcraft_doc::Node::path(
        art_id,
        craft_geom::shapes::rectangle(Rect::new(300.0, 100.0, 320.0, 120.0)),
        vectorcraft_doc::Appearance::default_art(),
    );
    d.insert(Some(l), 0, vectorcraft_doc::Node::group(gid, vec![std::sync::Arc::new(guide), std::sync::Arc::new(art)])).unwrap();
    let (none, p) = (Selection::default(), paint());
    let marquee = |guides: bool, x0: f64, x1: f64| {
        let c = ToolContext { guides_pickable: guides, ..cx(&d, &none, &p) };
        let mut t = SelectionTool::default();
        t.pointer(&c, &ev(PointerKind::Down, x0, 50.0));
        t.pointer(&c, &ev(PointerKind::Drag, x1, 110.0));
        let up = t.pointer(&c, &ev(PointerKind::Up, x1, 110.0));
        up.iter().find_map(|a| match a {
            Action::Exec(c, v) if c == "select.set" => Some(v["ids"].clone()),
            _ => None,
        })
    };
    assert_eq!(marquee(false, 90.0, 130.0), Some(json!([])), "locked: only the guide");
    assert_eq!(marquee(false, 290.0, 330.0), Some(json!([gid.0])), "locked: the group's art");
    assert_eq!(marquee(true, 90.0, 130.0), Some(json!([gid.0])), "unlocked: the guide");
}

/// #8538: an enclosing marquee measures a group without the locked or hidden guides in it, as the
/// marquee leaves them out: a group whose art lies inside is taken though a guide in it reaches
/// past the marquee. While guides can be picked, the guide counts.
#[test]
fn an_enclosing_marquee_measures_a_group_without_its_locked_guides() {
    let mut d = Document::new(800.0, 600.0);
    let l = d.layers[0].id;
    let (gid, guide_id, art_id) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let square = |id, r| vectorcraft_doc::Node::path(id, craft_geom::shapes::rectangle(r), vectorcraft_doc::Appearance::default_art());
    let mut guide = square(guide_id, Rect::new(500.0, 100.0, 520.0, 120.0));
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    let art = square(art_id, Rect::new(100.0, 100.0, 120.0, 120.0));
    d.insert(Some(l), 0, vectorcraft_doc::Node::group(gid, vec![std::sync::Arc::new(guide), std::sync::Arc::new(art)])).unwrap();
    let (none, p) = (Selection::default(), paint());
    let r = Rect::new(50.0, 50.0, 200.0, 200.0);
    assert_eq!(crate::select::inside(&ToolContext { guides_pickable: false, ..cx(&d, &none, &p) }, r, vec![gid]), [gid], "locked or hidden");
    assert!(crate::select::inside(&ToolContext { guides_pickable: true, ..cx(&d, &none, &p) }, r, vec![gid]).is_empty(), "shown and unlocked");
}

thread_local! {
    pub(super) static HOVER_POINTS_MEASURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn selection_reuses_a_hover_anchor_for_the_cursor_and_measures_after_changes() {
    let _held = hold_outside_inputs();
    let (d, id) = doc_with_rect();
    let selection = Selection::default();
    let paint = paint();
    let memo = PreviewMemo::default();
    let context = ToolContext { revision: (1, 1), preview_memo: Some(&memo), smart_guides: true, snap_to_point: true, ..cx(&d, &selection, &paint) };
    let mut tool = SelectionTool::default();
    let at = Point::new(100.0, 100.0);
    let count = || HOVER_POINTS_MEASURED.with(std::cell::Cell::get);
    let start = count();
    tool.pointer(&context, &ev(PointerKind::Move, at.x, at.y));
    assert_eq!(tool.cursor(&context, at, Mods::default()), Cursor::ArrowHollow);
    assert_eq!(count() - start, 1, "the pointer move and cursor share the anchor query");

    let center = Point::new(150.0, 150.0);
    assert_eq!(SelectionTool::hover_point(&context, center), Some((center, "center")));
    let no_guides = ToolContext { smart_guides: false, ..context };
    assert_eq!(SelectionTool::hover_point(&no_guides, center), None);

    assert_eq!(SelectionTool::hover_point(&context, at), Some((at, "anchor")));
    let mut moved = d.clone();
    moved.node_mut(id).unwrap().transform(Affine::translate((150.0, 0.0)), false);
    let after_edit = ToolContext { revision: (1, 2), doc: &moved, ..context };
    assert_eq!(SelectionTool::hover_point(&after_edit, at), None);
    let after_miss = count();
    assert_eq!(SelectionTool::hover_point(&after_edit, at), None);
    assert_eq!(count(), after_miss, "the cursor also reuses a miss");
}

/// What `run` gives with the outside inputs held as they are ([`hold_outside_inputs`]): a count of hit tests must not
/// include one that a change another test made caused.
fn undisturbed<T>(run: impl FnOnce() -> T) -> T {
    let _held = hold_outside_inputs();
    run()
}

/// The kept hit tells art hit only inside an unfilled closed path from other hits: asked with Select Inside Unfilled
/// Shapes off, it answers as a hit test without it does, and one asked for first without it then looks inside the path.
#[test]
fn a_kept_hit_inside_an_unfilled_path_answers_with_and_without_its_preference() {
    let mut d = Document::new(500.0, 500.0);
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let path = craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0));
    d.insert(Some(layer), 0, Node::path(id, path, vectorcraft_doc::Appearance::default())).unwrap();
    let (s, p) = (Selection::default(), paint());
    // With Smart Guides off nothing looks inside the path after a miss, so the miss does not note the path.
    for (smart_guides, both) in [(true, 2), (false, 3)] {
        let (with_first, after_first, without_first, after_both) = undisturbed(|| {
            let memo = PreviewMemo::default();
            let off = ToolContext { revision: (1, 1), preview_memo: Some(&memo), unfilled_interiors: false, smart_guides, ..cx(&d, &s, &p) };
            let on = ToolContext { unfilled_interiors: true, ..off };
            let leaf = |c: &ToolContext, x: f64| hit_under(c, Point::new(x, 120.0)).map(|h| h.leaf);
            let with_first = (leaf(&on, 120.0), leaf(&off, 120.0));
            let after_first = memo.hit_tests();
            (with_first, after_first, (leaf(&off, 130.0), leaf(&on, 130.0), leaf(&on, 130.0)), memo.hit_tests())
        });
        assert_eq!(with_first, (Some(id), None), "Smart Guides {smart_guides}");
        assert_eq!(after_first, 1, "one test answers both, Smart Guides {smart_guides}");
        assert_eq!(without_first, (None, Some(id), Some(id)), "Smart Guides {smart_guides}");
        assert_eq!(after_both, both, "tests after a miss is asked for again with the preference, Smart Guides {smart_guides}");
    }
}

/// With Select Inside Unfilled Shapes off, Distance Guides and a held Shaper original shape ask for the art under the
/// pointer before Smart Guides look for a center inside an unfilled closed path. Both share one hit test over empty
/// space, inside an unfilled path and over filled art, and the hover is the one found without a kept hit.
#[test]
fn a_hover_hit_tests_once_when_smart_guides_look_inside_unfilled_paths_last() {
    let (mut d, a, filled) = two_rects(Rect::new(300.0, 120.0, 400.0, 180.0));
    let (layer, unfilled) = (d.layers[0].id, d.alloc_id());
    let path = craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 400.0));
    d.insert(Some(layer), 0, Node::path(unfilled, path, vectorcraft_doc::Appearance::default())).unwrap();
    let mut masked = d.clone();
    masked.mask_edit = Some(vectorcraft_doc::MaskEdit { object: a, layer });
    let (s, p) = (Selection { objects: vec![a], ..Default::default() }, paint());
    let inside = Point::new(350.0, 350.0);
    let points = [Point::new(250.0, 250.0), inside, Point::new(350.0, 150.0)];
    // What a move to `at` and the cursor there give.
    let hover = |c: &ToolContext, e: PointerEvent| {
        let mut tool = SelectionTool::default();
        tool.pointer(c, &e);
        let cursor = tool.cursor(c, e.pos, e.mods);
        (tool.distance, tool.hover, cursor, hit_under(c, e.pos).map(|h| h.leaf))
    };
    for (name, doc, held) in [("Distance Guides", &d, true), ("a mask being edited", &masked, false)] {
        let plain = ToolContext { unfilled_interiors: false, ..cx(doc, &s, &p) };
        let event = |at: Point| if held { alt(PointerKind::Move, at.x, at.y) } else { ev(PointerKind::Move, at.x, at.y) };
        let (found, tests) = undisturbed(|| {
            let memo = PreviewMemo::default();
            let kept = ToolContext { revision: (1, 1), preview_memo: Some(&memo), ..plain };
            let mut counts = Vec::new();
            let found = points.map(|at| {
                let before = memo.hit_tests();
                let found = hover(&kept, event(at));
                counts.push(memo.hit_tests() - before);
                found
            });
            (found, counts)
        });
        assert_eq!(tests, [1, 1, 1], "{name}: hit tests over empty space, inside an unfilled path and over filled art");
        assert_eq!(found, points.map(|at| hover(&plain, event(at))), "{name}: the hover without a kept hit");
        if held {
            let board = Some(DistanceTo::Artboard(0));
            assert_eq!(found.map(|f| f.0), [board, board, Some(DistanceTo::Object(filled))]);
            assert_eq!(found[1].1, Some((inside, "center")));
            assert_eq!(found.map(|f| f.3), [None, None, Some(filled)]);
            // With the preference on, the unfilled path is what the distance is measured to.
            let on = ToolContext { unfilled_interiors: true, ..plain };
            assert_eq!(hover(&on, event(inside)).0, Some(DistanceTo::Object(unfilled)));
        }
    }
}

/// Art read from a placed file can change what is hit with the document as it was, so a read makes the next hit be
/// found again.
#[test]
fn a_kept_hit_is_found_again_after_a_placed_file_is_read() {
    let (d, id) = doc_with_rect();
    let (s, p, memo) = (Selection::default(), paint(), PreviewMemo::default());
    let c = ToolContext { revision: (1, 1), preview_memo: Some(&memo), ..cx(&d, &s, &p) };
    let tests = || {
        let before = memo.hit_tests();
        assert_eq!(hit_under(&c, Point::new(150.0, 150.0)).map(|h| h.leaf), Some(id));
        memo.hit_tests() - before
    };
    let again = undisturbed(|| {
        tests();
        tests()
    });
    assert_eq!(again, 0, "the kept hit answers while nothing changes");
    let page = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("/art/kept-hit-page.pdf"),
        key: "kept-hit-page".into(),
        width: 20.0,
        height: 20.0,
        xf: Affine::IDENTITY,
        bounding: false,
        page_box: Default::default(),
        placement: Default::default(),
    };
    let read = (Document::new(20.0, 20.0), Node::group(NodeId(0), vec![]), Rect::new(0.0, 0.0, 20.0, 20.0));
    vectorcraft_doc::placed_document::prime(&page, std::sync::Arc::new(b"page".to_vec()), read);
    assert_eq!(tests(), 1, "the document is hit-tested again after the read");
}

/// The kept hover point and the kept bounds are measured again once a placed file is read, as the kept hit is: a press
/// under a resting pointer grabs the point the read art gives.
#[test]
fn a_kept_hover_point_is_measured_again_after_a_placed_file_is_read() {
    let (d, id) = doc_with_rect();
    let (s, p, memo) = (Selection { objects: vec![id], ..Default::default() }, paint(), PreviewMemo::default());
    let c = ToolContext { revision: (1, 1), preview_memo: Some(&memo), ..cx(&d, &s, &p) };
    let corner = Point::new(100.0, 100.0);
    // How many times the hover point and the bounds are measured to answer once more.
    let measured = || {
        let before = (HOVER_POINTS_MEASURED.with(std::cell::Cell::get), memo.measurements());
        assert_eq!(SelectionTool::hover_point(&c, corner), Some((corner, "anchor")));
        assert!(selection_bounds(&c).is_some());
        (HOVER_POINTS_MEASURED.with(std::cell::Cell::get) - before.0, memo.measurements() - before.1)
    };
    let again = undisturbed(|| {
        measured();
        measured()
    });
    assert_eq!(again, (0, 0), "the kept answers hold while nothing changes");
    read_a_placed_preview();
    let (points, bounds) = measured();
    assert_eq!(points, 1, "the hover point is measured again after the read");
    assert!(bounds > 0, "the bounds are measured again after the read");
}

/// A press near a blend key's anchor grabs the blend by that anchor where the blend draws the key,
/// a quarter turn from where it is stored.
#[test]
fn a_turned_blend_key_is_grabbed_by_its_drawn_anchor() {
    let mut d = Document::new(500.0, 500.0);
    let id = d.alloc_id();
    let bar = craft_geom::shapes::rectangle(Rect::new(70.0, 90.0, 130.0, 110.0));
    let m = add_turned_blend_key(&mut d, Node::path(id, bar, vectorcraft_doc::Appearance::default_art()));
    let (none, p) = (Selection::default(), paint());
    let corner = m * Point::new(130.0, 110.0);
    // With the blend isolated, the key itself is grabbed.
    for isolation in [None, d.parent_of(id)] {
        let c = ToolContext { smart_guides: true, isolation, ..cx(&d, &none, &p) };
        let (at, label) = SelectionTool::hover_point(&c, corner + Vec2::new(0.5, -0.5)).unwrap();
        assert!(label == "anchor" && at.distance(corner) < 1e-6, "{label} at {at:?}, not {corner:?}, isolating {isolation:?}");
    }
}

/// #955: grabbed by an anchor and dropped near another object's anchor, the anchor lands
/// exactly on it with Smart Guides, even where lining the bounds up would leave it beside it.
#[test]
fn a_move_grabbed_by_an_anchor_lands_it_on_another_anchor() {
    let (mut d, id) = doc_with_rect();
    let l = d.layers[0].id;
    let tri = d.alloc_id();
    let pts = [Point::new(350.3, 250.0), Point::new(300.0, 320.0), Point::new(420.0, 330.0)];
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&pts, true));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(tri, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (none, mut picked) = (Selection::default(), Selection::default());
    picked.add(id);
    let p = paint();
    let mut t = SelectionTool::default();
    // Grab the rectangle (not selected yet: no bounding box) by its bottom-right corner
    // (200, 200); the press selects it, then drop it beside the tip.
    let before = cx(&d, &none, &p);
    t.pointer(&before, &ev(PointerKind::Move, 201.0, 201.0));
    t.pointer(&before, &ev(PointerKind::Down, 201.0, 201.0));
    let a = t.pointer(&cx(&d, &picked, &p), &ev(PointerKind::Drag, 350.0, 249.8));
    let Some(Action::Preview(_, v)) = a.get(1) else { panic!("{a:?}") };
    let (x, y) = (v["matrix"][4].as_f64().unwrap(), v["matrix"][5].as_f64().unwrap());
    assert!((200.0 + x - 350.3).abs() < 1e-9 && (200.0 + y - 250.0).abs() < 1e-9, "the corner lands at ({}, {})", 200.0 + x, 200.0 + y);
}

/// #11235: a group or a compound path grabbed by the anchor of a path inside it, and dropped near
/// another object's anchor, lands that anchor exactly on it, as a single path does (#955). The
/// anchor grabbed, (200, 200), is not a corner of the container's bounds.
#[test]
fn a_group_or_compound_grabbed_by_a_members_anchor_lands_it_on_another_anchor() {
    use vectorcraft_doc::{Appearance, Node};
    for compound in [false, true] {
        let mut d = Document::new(500.0, 500.0);
        let l = d.layers[0].id;
        let (whole, a, b, tri) = (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
        let square = |id, r| std::sync::Arc::new(Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art()));
        let members = vec![square(a, Rect::new(100.0, 100.0, 200.0, 200.0)), square(b, Rect::new(150.0, 50.0, 260.0, 120.0))];
        let mut container =
            if compound { Node::new(whole, NodeKind::Compound { children: members, rule: Default::default() }) } else { Node::group(whole, members) };
        container.appearance = Appearance::default_art().into();
        d.insert(Some(l), 0, container).unwrap();
        let pts = [Point::new(350.3, 250.0), Point::new(300.0, 320.0), Point::new(420.0, 330.0)];
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&pts, true));
        d.insert(Some(l), 1, Node::path(tri, path, Appearance::default_art())).unwrap();
        let (none, mut picked, p) = (Selection::default(), Selection::default(), paint());
        picked.add(whole);
        let before = cx(&d, &none, &p);
        assert_eq!(SelectionTool::hover_point(&before, Point::new(199.0, 199.0)), Some((Point::new(200.0, 200.0), "anchor")), "compound {compound}");
        let mut t = SelectionTool::default();
        t.pointer(&before, &ev(PointerKind::Move, 199.0, 199.0));
        t.pointer(&before, &ev(PointerKind::Down, 199.0, 199.0));
        let acts = t.pointer(&cx(&d, &picked, &p), &ev(PointerKind::Drag, 350.0, 249.8));
        let Some(Action::Preview(_, v)) = acts.iter().find(|a| matches!(a, Action::Preview(..))) else { panic!("compound {compound}: {acts:?}") };
        let (x, y) = (v["matrix"][4].as_f64().unwrap(), v["matrix"][5].as_f64().unwrap());
        let corner = Point::new(200.0 + x, 200.0 + y);
        assert!(corner.distance(Point::new(350.3, 250.0)) < 1e-9, "compound {compound}: the anchor lands at {corner:?}");
    }
}

/// #11235: the anchor nearest the pointer is found in a path nested in groups, but not in a hidden
/// path or a guide, and the search looks at no more anchors than its budget allows.
#[test]
fn the_anchor_near_a_press_comes_from_nested_visible_paths_within_a_budget() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node};
    let mut d = Document::new(500.0, 500.0);
    let square = |d: &mut Document, r| Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), Appearance::default_art());
    let mut hidden = square(&mut d, Rect::new(299.0, 299.0, 310.0, 310.0));
    hidden.visible = false;
    let mut guide = square(&mut d, Rect::new(299.5, 299.5, 310.0, 310.0));
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    let far = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0));
    let near = square(&mut d, Rect::new(298.0, 298.0, 400.0, 400.0));
    let inner = Node::group(d.alloc_id(), vec![Arc::new(near)]);
    let g = Node::group(d.alloc_id(), vec![Arc::new(far), Arc::new(hidden), Arc::new(guide), Arc::new(inner)]);
    let p = Point::new(300.0, 300.0);
    let mut budget = 100;
    assert_eq!(anchor_near(&g, p, 5.0, &mut budget, None), Some(Point::new(298.0, 298.0)));
    // The two visible rectangles' 8 anchors; the hidden one and the guide are not looked at.
    assert_eq!(budget, 92);
    // With room for the first rectangle's anchors only, the nested one is not reached.
    let mut budget = 4;
    assert_eq!(anchor_near(&g, p, 5.0, &mut budget, None), None);
    assert_eq!(budget, 0);
}

/// #11235: a press on a group's path that has more anchors than half the search budget, all far
/// from the press, still finds the anchor of a later path in the group: the path hit is searched
/// once, not again with the rest of the group.
#[test]
fn the_anchor_search_does_not_search_the_hit_path_twice() {
    use vectorcraft_doc::{Appearance, Node};
    let mut d = Document::new(600.0, 600.0);
    let l = d.layers[0].id;
    let c = Point::new(300.0, 300.0);
    let n = ANCHOR_BUDGET * 3 / 4;
    let ring: Vec<Point> = (0..n)
        .map(|i| {
            let a = std::f64::consts::TAU * i as f64 / n as f64;
            Point::new(c.x + 100.0 * a.cos(), c.y + 100.0 * a.sin())
        })
        .collect();
    let many = Node::path(d.alloc_id(), craft_geom::PathData::single(craft_geom::SubPath::polyline(&ring, true)), Appearance::default_art());
    let near = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(304.0, 304.0, 380.0, 380.0)), Appearance::default_art());
    let g = Node::group(d.alloc_id(), vec![std::sync::Arc::new(many), std::sync::Arc::new(near)]);
    d.insert(Some(l), 0, g).unwrap();
    let (s, p) = (Selection::default(), paint());
    assert_eq!(SelectionTool::hover_point(&cx(&d, &s, &p), c), Some((Point::new(304.0, 304.0), "anchor")));
}

#[test]
fn the_anchor_search_keeps_the_first_rounded_distance_tie_at_the_reach() {
    use vectorcraft_doc::{Appearance, Node};

    let first = Point::new(4.0, 5e-8);
    let second = Point::new(4.0, 0.0);
    let pointer = Point::ZERO;
    assert!((first - pointer).hypot2() > (second - pointer).hypot2());
    assert_eq!(first.distance(pointer), second.distance(pointer));

    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[first, second], false));
    let node = Node::path(NodeId(1), path, Appearance::default_art());
    let mut budget = 3;
    assert_eq!(anchor_near(&node, pointer, 4.0, &mut budget, None), Some(first));
    assert_eq!(budget, 1);
}

/// #11235: while a mask is edited, a press on a selected Shaper original shape over the art the
/// group shows grabs that shape by its own anchor, not by an anchor of the art shown.
#[test]
fn a_selected_shaper_source_is_grabbed_by_its_own_anchor() {
    let (mut d, _, sources, _) = doc_with_shaper_group();
    let rect = d.layers[0].children().unwrap()[0].id;
    let layer = d.layers[0].id;
    d.mask_edit = Some(vectorcraft_doc::MaskEdit { object: rect, layer });
    let ids: Vec<NodeId> = d.node(sources).unwrap().children().unwrap().iter().map(|n| n.id).collect();
    let (mut s, p) = (Selection::default(), paint());
    s.set([ids[1]]);
    let c = ToolContext { isolation: Some(layer), ..cx(&d, &s, &p) };
    // (100, 300) is a corner of the art shown; the selected shape's corners are at x 50 and 150.
    assert_eq!(SelectionTool::hover_point(&c, Point::new(99.0, 301.0)), None);
    assert_eq!(SelectionTool::hover_point(&c, Point::new(149.0, 301.0)), Some((Point::new(150.0, 300.0), "anchor")));
}

/// A document with the rectangle of [`doc_with_rect`] (100..200 square) and a straight path from
/// `a` to `b` for each pair, and the rectangle's id.
fn doc_with_rect_and_lines(lines: &[(Point, Point)]) -> (vectorcraft_doc::Document, NodeId) {
    let (mut d, id) = doc_with_rect();
    let l = d.layers[0].id;
    for &(a, b) in lines {
        let n = d.alloc_id();
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[a, b], false));
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(n, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    }
    (d, id)
}

/// The rectangle of `d` grabbed at `(gx, gy)` (hovered first, so a press near an anchor grabs it)
/// and dragged to `to`, with Smart Guides on or off (`smart`): the point it was grabbed at after the
/// move, and the label shown.
fn grabbed_and_dragged(d: &vectorcraft_doc::Document, id: NodeId, smart: bool, grab: (f64, f64), to: (f64, f64)) -> (Point, Option<String>) {
    grabbed_and_dragged_in(d, id, smart, false, grab, to)
}

/// [`grabbed_and_dragged`] in Preview or, with `outline`, in Outline view.
fn grabbed_and_dragged_in(
    d: &vectorcraft_doc::Document,
    id: NodeId,
    smart: bool,
    outline: bool,
    (gx, gy): (f64, f64),
    to: (f64, f64),
) -> (Point, Option<String>) {
    let (none, mut picked, p) = (Selection::default(), Selection::default(), paint());
    picked.add(id);
    let (before, after) =
        (ToolContext { smart_guides: smart, outline, ..cx(d, &none, &p) }, ToolContext { smart_guides: smart, outline, ..cx(d, &picked, &p) });
    let mut t = SelectionTool::default();
    t.pointer(&before, &ev(PointerKind::Move, gx, gy));
    t.pointer(&before, &ev(PointerKind::Down, gx, gy));
    let a = t.pointer(&after, &ev(PointerKind::Drag, to.0, to.1));
    let Some(Action::Preview(_, v)) = a.iter().find(|a| matches!(a, Action::Preview(..))) else { panic!("{a:?}") };
    let start = SelectionTool::hover_point(&before, Point::new(gx, gy)).map_or(Point::new(gx, gy), |(q, _)| q);
    let label = t.overlays(&after).iter().find_map(|o| match o {
        Overlay::Label { text, .. } => Some(text.clone()),
        _ => None,
    });
    (start + Vec2::new(v["matrix"][4].as_f64().unwrap(), v["matrix"][5].as_f64().unwrap()), label)
}

/// #7411: grabbed by an anchor and dropped near a point along another path, away from its anchors
/// and center, the anchor lands on the path ("path") with Smart Guides. A selection grabbed
/// elsewhere, or with Smart Guides off, does not land on the path.
#[test]
fn a_move_grabbed_by_an_anchor_lands_it_on_another_path() {
    let (a, b) = (Point::new(300.0, 400.0), Point::new(500.0, 300.0));
    let (d, id) = doc_with_rect_and_lines(&[(a, b)]);
    let off_line = |q: Point| ((b - a).cross(q - a) / (b - a).hypot()).abs();
    // Grab the rectangle by its bottom-right corner (200, 200) and drop it half a point beside
    // the line, at (430, 335) on it.
    let (corner, label) = grabbed_and_dragged(&d, id, true, (201.0, 201.0), (430.0, 335.5));
    assert!(off_line(corner) < 1e-9, "the corner lands at {corner:?}, {} off the line", off_line(corner));
    assert!((corner.x - 430.0).abs() < 0.5, "{corner:?}");
    assert_eq!(label.as_deref(), Some("path"));
    // Near the middle of a segment, the corner lands on that point. The line's other segment keeps it
    // off the center of the line's bounds.
    let mut bent = d.clone();
    let (l, n) = (bent.layers[0].id, bent.alloc_id());
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::new(300.0, 480.0), Point::new(400.0, 440.0), b], false));
    bent.insert(Some(l), 1, vectorcraft_doc::Node::path(n, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (corner, label) = grabbed_and_dragged(&bent, id, true, (201.0, 201.0), (351.5, 461.5));
    assert!(corner.distance(Point::new(350.0, 460.0)) < 1e-9, "the corner lands at {corner:?}");
    assert_eq!(label.as_deref(), Some("midpoint"));
    // Grabbed by its fill instead, the pointer stays half a point beside the line.
    let (grip, _) = grabbed_and_dragged(&d, id, true, (150.0, 170.0), (430.0, 335.5));
    assert!(off_line(grip) > 0.4, "the grip lands at {grip:?}");
    // With Smart Guides off, the corner stays where it was dragged.
    let (corner, _) = grabbed_and_dragged(&d, id, false, (201.0, 201.0), (430.0, 335.5));
    assert!(off_line(corner) > 0.4, "the corner lands at {corner:?}");
}

/// #8568: a selection held by a point of its path's edge (pressed on the edge, or on the fill just
/// beside it) lands that point on another path ("path") with Smart Guides, in Preview and in
/// Outline view.
#[test]
fn a_move_held_by_a_paths_edge_lands_it_on_another_path() {
    let (a, b) = (Point::new(300.0, 400.0), Point::new(500.0, 300.0));
    let (d, id) = doc_with_rect_and_lines(&[(a, b)]);
    let off_line = |q: Point| ((b - a).cross(q - a) / (b - a).hypot()).abs();
    for outline in [false, true] {
        // Hold the rectangle by its bottom edge at (150, 200), away from its corners and center,
        // and drop that point half a point beside the line.
        let (edge, label) = grabbed_and_dragged_in(&d, id, true, outline, (150.0, 200.0), (430.0, 335.5));
        assert!(off_line(edge) < 1e-9, "outline {outline}: the edge lands at {edge:?}, {} off the line", off_line(edge));
        assert!((edge.x - 430.0).abs() < 0.5, "outline {outline}: {edge:?}");
        assert_eq!(label.as_deref(), Some("path"), "outline {outline}");
        // With Smart Guides off, the edge stays where it was dragged.
        let (edge, _) = grabbed_and_dragged_in(&d, id, false, outline, (150.0, 200.0), (430.0, 335.5));
        assert!(off_line(edge) > 0.4, "outline {outline}: the edge lands at {edge:?}");
    }
    // Pressed on the fill 3 points inside the bottom edge, the press holds the edge at
    // (150, 200), and that point lands on the line.
    let (edge, label) = pressed_and_dragged(&d, id, (150.0, 197.0), Point::new(150.0, 200.0), (430.0, 332.5), false);
    assert!(off_line(edge) < 1e-9, "the edge lands at {edge:?}, {} off the line", off_line(edge));
    assert_eq!(label.as_deref(), Some("path"));
}

/// The rectangle of `d` pressed at `press` (not hovered first) and dragged to `to`, Alt held for a
/// copy with `alt`: where its point `at` goes, and the label shown.
fn pressed_and_dragged(
    d: &vectorcraft_doc::Document,
    id: NodeId,
    press: (f64, f64),
    at: Point,
    to: (f64, f64),
    alt: bool,
) -> (Point, Option<String>) {
    pressed_and_dragged_with(d, id, press, at, to, alt, true)
}

/// [`pressed_and_dragged`] with Smart Guides › Alignment Guides on or off (`lines`).
fn pressed_and_dragged_with(
    d: &vectorcraft_doc::Document,
    id: NodeId,
    press: (f64, f64),
    at: Point,
    to: (f64, f64),
    alt: bool,
    lines: bool,
) -> (Point, Option<String>) {
    let (none, mut picked, p) = (Selection::default(), Selection::default(), paint());
    picked.add(id);
    let (before, after) =
        (ToolContext { alignment_guides: lines, ..cx(d, &none, &p) }, ToolContext { alignment_guides: lines, ..cx(d, &picked, &p) });
    let mut t = SelectionTool::default();
    t.pointer(&before, &ev(PointerKind::Down, press.0, press.1));
    let a = t.pointer(&after, &ev(PointerKind::Drag, to.0, to.1).with_mods(Mods { alt, ..Mods::default() }));
    let Some(Action::Preview(_, v)) = a.iter().find(|a| matches!(a, Action::Preview(..))) else { panic!("{a:?}") };
    let label = t.overlays(&after).iter().find_map(|o| match o {
        Overlay::Label { text, .. } => Some(text.clone()),
        _ => None,
    });
    (at + Vec2::new(v["matrix"][4].as_f64().unwrap(), v["matrix"][5].as_f64().unwrap()), label)
}

/// #8568: a selection held by its edge that lands on a straight path still lines its bounds up
/// along that path: on a level path the held point keeps the path's y, and the bounds line up on
/// x with the other art, else with a ruler guide. A press on the fill farther inside than 6 points
/// holds no edge and lines the bounds up as before, and so does an edge hold with no path in reach.
#[test]
fn a_move_held_by_an_edge_on_a_straight_path_still_lines_its_bounds_up_along_it() {
    let (mut d, id) = doc_with_rect_and_lines(&[(Point::new(300.0, 300.0), Point::new(500.0, 300.0))]);
    // Held by the top edge at (130, 100) and dropped at (331, 300.5): the point lands on the path,
    // and the left side (at 301) lines up with the path's start at x 300.
    let top = Point::new(130.0, 100.0);
    let (edge, label) = pressed_and_dragged(&d, id, (130.0, 100.0), top, (331.0, 300.5), false);
    assert!(edge.distance(Point::new(330.0, 300.0)) < 1e-9, "the edge lands at {edge:?}");
    assert_eq!(label.as_deref(), Some("path"));
    // With Alignment Guides off, no line shows, and the bounds still line up.
    let (edge, _) = pressed_and_dragged_with(&d, id, (130.0, 100.0), top, (331.0, 300.5), false, false);
    assert!(edge.distance(Point::new(330.0, 300.0)) < 1e-9, "the edge lands at {edge:?}");
    // A fill press 3 points inside the edge holds it the same way.
    let (edge, _) = pressed_and_dragged(&d, id, (130.0, 103.0), top, (331.0, 303.5), false);
    assert!(edge.distance(Point::new(330.0, 300.0)) < 1e-9, "the edge lands at {edge:?}");
    // A fill press 10 points inside holds no edge: the bounds line up on x, and the pressed point
    // does not land on the path.
    let (grip, _) = pressed_and_dragged(&d, id, (130.0, 110.0), Point::new(130.0, 110.0), (331.0, 300.5), false);
    assert!(grip.distance(Point::new(330.0, 300.5)) < 1e-9, "the grip lands at {grip:?}");
    // Held by the edge with no path in reach, the bounds line up on x.
    let (edge, _) = pressed_and_dragged(&d, id, (130.0, 100.0), top, (331.0, 280.0), false);
    assert!(edge.distance(Point::new(330.0, 280.0)) < 1e-9, "the edge lands at {edge:?}");
    // With a ruler guide at x 320 and nothing else in line, the left side (at 321) goes onto it
    // while the point stays on the path.
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 320.0));
    let (edge, label) = pressed_and_dragged(&d, id, (130.0, 100.0), top, (351.0, 300.5), false);
    assert!(edge.distance(Point::new(350.0, 300.0)) < 1e-9, "the edge lands at {edge:?}");
    assert_eq!(label.as_deref(), Some("path"));
}

/// A selection held by its edge lands that point on the middle of a curve, and on the middle of a
/// straight segment when its bounds have nothing in line to slide to.
#[test]
fn a_move_held_by_an_edge_lands_it_on_the_middle_of_a_segment() {
    let mut straight = craft_geom::BezPath::new();
    straight.move_to((280.0, 420.0));
    straight.line_to((400.0, 380.0));
    let mut curved = craft_geom::BezPath::new();
    curved.move_to((280.0, 420.0));
    curved.curve_to((320.0, 360.0), (360.0, 360.0), (400.0, 420.0));
    for (name, mut path, middle) in [("straight", straight, Point::new(340.0, 400.0)), ("curved", curved, Point::new(340.0, 375.0))] {
        path.line_to((480.0, 250.0));
        let (mut d, id) = doc_with_rect();
        let (l, n) = (d.layers[0].id, d.alloc_id());
        let path = craft_geom::PathData::from_bezpath(&path);
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(n, path, vectorcraft_doc::Appearance::default_art())).unwrap();
        let bottom = Point::new(150.0, 200.0);
        let (edge, label) = pressed_and_dragged(&d, id, (150.0, 200.0), bottom, (middle.x + 1.0, middle.y + 1.5), false);
        assert!(edge.distance(middle) < 1e-4, "{name}: the edge lands at {edge:?}");
        assert_eq!(label.as_deref(), Some("midpoint"), "{name}");
    }
}

/// #8568: near the end of a steep straight path, the bounds of a selection held by its edge line
/// up by the shortest slide that keeps the held point on the path, not by a shorter one that
/// would take it past the path's end.
#[test]
fn a_move_held_by_an_edge_slides_only_within_the_path() {
    let (a, b) = (Point::new(300.0, 300.0), Point::new(310.0, 400.0));
    // Two upright paths far below: lining the left side up with the one at 269.95 slides the
    // held point 6.5 back along the path, past its start, and with the one at 271.343 slides it
    // 7.5 on.
    let (d, id) = doc_with_rect_and_lines(&[
        (a, b),
        (Point::new(269.95, 440.0), Point::new(269.95, 490.0)),
        (Point::new(271.343, 440.0), Point::new(271.343, 490.0)),
    ]);
    let u = (b - a) / (b - a).hypot();
    // Dropped on the path 6 points from its start, the top edge's point at (130, 100) leaves the
    // left side at 30 points before it.
    let q = a + u * 6.0;
    let (edge, label) = pressed_and_dragged(&d, id, (130.0, 100.0), Point::new(130.0, 100.0), (q.x, q.y), false);
    let off_line = (b - a).cross(edge - a) / (b - a).hypot();
    assert!(off_line.abs() < 1e-9, "the edge lands at {edge:?}, {off_line} off the path");
    assert!((edge.x - 30.0 - 271.343).abs() < 1e-9, "the left side lands at {}", edge.x - 30.0);
    assert_eq!(label.as_deref(), Some("path"));
}

/// #8568: a straight path drawn with its handles pulled out along it counts as straight, also
/// with a handle reaching past the far end while the curve stays between its ends: a selection
/// held by its edge slides along it to line its bounds up, as along a plain line.
#[test]
fn a_move_held_by_an_edge_slides_along_a_straight_path_with_handles() {
    use craft_geom::{Anchor, AnchorKind, PathData, SubPath};
    let (a, b) = (Point::new(300.0, 300.0), Point::new(500.0, 300.0));
    for (out, into) in [(350.0, 450.0), (520.0, 480.0)] {
        let (mut d, id) = doc_with_rect();
        let l = d.layers[0].id;
        let n = d.alloc_id();
        let anchors = vec![
            Anchor { p: a, h_in: a, h_out: Point::new(out, 300.0), kind: AnchorKind::Corner },
            Anchor { p: b, h_in: Point::new(into, 300.0), h_out: b, kind: AnchorKind::Corner },
        ];
        let path = PathData::single(SubPath::new(anchors, false));
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(n, path, vectorcraft_doc::Appearance::default_art())).unwrap();
        let (edge, label) = pressed_and_dragged(&d, id, (130.0, 100.0), Point::new(130.0, 100.0), (331.0, 300.5), false);
        assert!(edge.distance(Point::new(330.0, 300.0)) < 1e-9, "handles at {out} and {into}: the edge lands at {edge:?}");
        assert_eq!(label.as_deref(), Some("path"));
    }
}

/// #8568: an artboard's ruler guide ends at the artboard's edge. A selection held by its edge
/// slides along a shallow path onto such a guide when the slide brings its bounds within reach of
/// the guide's end, even though they start out beyond it.
#[test]
fn a_move_held_by_an_edge_slides_onto_an_artboard_guide_it_reaches() {
    let (a, b) = (Point::new(640.0, 300.0), Point::new(440.0, 310.0));
    let (mut d, id) = doc_with_rect_and_lines(&[(a, b)]);
    let u = (b - a) / (b - a).hypot();
    // Held by the left edge at (100, 130) and dropped on the path where x is 507: the top is 30
    // above the point, and the middle at x 557 is beyond the guide's end at 500 by more than half
    // the width and the Snapping Tolerance. A slide of 6 along the path puts the top on the guide.
    let q = a + u * ((a.x - 507.0) / -u.x);
    let guide = q.y - 30.0 + u.y * 6.0;
    let board = d.artboards[0].id;
    d.add_ruler_guide(&vectorcraft_doc::Guide { artboard: Some(board), ..vectorcraft_doc::Guide::new(false, guide) });
    let (edge, label) = pressed_and_dragged(&d, id, (100.0, 130.0), Point::new(100.0, 130.0), (q.x, q.y), false);
    assert!(edge.distance(q + u * 6.0) < 1e-9, "the edge lands at {edge:?}, not {:?}", q + u * 6.0);
    assert_eq!(label.as_deref(), Some("path"));
}

/// #8568: a selection held by its edge lands that point where two other paths cross, and where a
/// path crosses a ruler guide ("intersect"), as an anchor does.
#[test]
fn a_move_held_by_an_edge_lands_it_where_paths_cross() {
    let bottom = Point::new(150.0, 200.0);
    let (mut d, id) =
        doc_with_rect_and_lines(&[(Point::new(300.0, 400.0), Point::new(500.0, 300.0)), (Point::new(460.0, 250.0), Point::new(460.0, 420.0))]);
    let (edge, label) = pressed_and_dragged(&d, id, (150.0, 200.0), bottom, (460.4, 320.5), false);
    assert!(edge.distance(Point::new(460.0, 320.0)) < 1e-9, "the edge lands at {edge:?}");
    assert_eq!(label.as_deref(), Some("intersect"));
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 440.0));
    let (edge, label) = pressed_and_dragged(&d, id, (150.0, 200.0), bottom, (440.5, 330.5), false);
    assert!(edge.distance(Point::new(440.0, 330.0)) < 1e-9, "the edge lands at {edge:?}");
    assert_eq!(label.as_deref(), Some("intersect"));
}

/// #8568: an Alt copy held by its edge snaps to the original too: dragged along the original's
/// top edge, the held point stays on that edge and the copy's right side lines up with another
/// path.
#[test]
fn a_copy_held_by_an_edge_slides_along_the_originals_edge() {
    let (d, id) = doc_with_rect_and_lines(&[(Point::new(230.0, 300.0), Point::new(230.0, 400.0))]);
    let (edge, label) = pressed_and_dragged(&d, id, (130.0, 100.0), Point::new(130.0, 100.0), (161.0, 100.5), true);
    assert!(edge.distance(Point::new(160.0, 100.0)) < 1e-9, "the edge lands at {edge:?}");
    assert_eq!(label.as_deref(), Some("path"));
}

/// #7411: a selection grabbed by an anchor lands it where two other paths cross ("intersect"), and
/// on another object's anchor near the path rather than on the path.
#[test]
fn a_move_grabbed_by_an_anchor_lands_it_where_paths_cross() {
    let (d, id) =
        doc_with_rect_and_lines(&[(Point::new(300.0, 400.0), Point::new(500.0, 300.0)), (Point::new(460.0, 250.0), Point::new(460.0, 420.0))]);
    let (corner, label) = grabbed_and_dragged(&d, id, true, (201.0, 201.0), (460.4, 320.5));
    assert!(corner.distance(Point::new(460.0, 320.0)) < 1e-9, "the corner lands at {corner:?}");
    assert_eq!(label.as_deref(), Some("intersect"));
    // The end of the upright path (460, 250) is an anchor: the corner lands on it.
    let (corner, label) = grabbed_and_dragged(&d, id, true, (201.0, 201.0), (460.5, 251.0));
    assert!(corner.distance(Point::new(460.0, 250.0)) < 1e-9, "the corner lands at {corner:?}");
    assert_eq!(label.as_deref(), Some("anchor"));
}

/// #7411: a selection grabbed by an anchor lands it where another path crosses a ruler guide
/// ("intersect"), and a ruler guide running past does not pull it off a path it landed on.
#[test]
fn a_move_grabbed_by_an_anchor_lands_it_where_a_path_crosses_a_ruler_guide() {
    let (a, b) = (Point::new(300.0, 400.0), Point::new(500.0, 300.0));
    let (mut d, id) = doc_with_rect_and_lines(&[(a, b)]);
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 440.0));
    let (corner, label) = grabbed_and_dragged(&d, id, true, (201.0, 201.0), (440.5, 330.5));
    assert!(corner.distance(Point::new(440.0, 330.0)) < 1e-9, "the corner lands at {corner:?}");
    assert_eq!(label.as_deref(), Some("intersect"));
    // Beyond reach of the crossing, the corner stays on the path with the guide 3.7 points beside
    // it.
    let off_line = |q: Point| ((b - a).cross(q - a) / (b - a).hypot()).abs();
    let (corner, label) = grabbed_and_dragged(&d, id, true, (201.0, 201.0), (436.43, 332.12));
    assert!(off_line(corner) < 1e-9, "the corner lands at {corner:?}");
    assert_eq!(label.as_deref(), Some("path"));
}

/// The object `id` of `d` pressed inside at `press` and dragged by `by` with `mods`, Smart Guides ›
/// Snap Moved Objects by Nearest Point on (`nearest`) or off: how far it (or with Alt its copy) goes,
/// and the label shown.
fn moved_from_inside(
    d: &vectorcraft_doc::Document,
    id: NodeId,
    press: (f64, f64),
    by: (f64, f64),
    mods: Mods,
    nearest: bool,
) -> (Vec2, Option<String>) {
    let (mut s, p) = (Selection::default(), paint());
    s.add(id);
    let c = ToolContext { snap_moved_nearest: nearest, ..cx(d, &s, &p) };
    moved_with(&c, &c, press, by, mods)
}

/// A press at `press` with `down`'s settings and a drag by `by` with `drag`'s: the move, and the label
/// shown.
fn moved_with(down: &ToolContext, drag: &ToolContext, press: (f64, f64), by: (f64, f64), mods: Mods) -> (Vec2, Option<String>) {
    let mut t = SelectionTool::default();
    t.pointer(down, &ev(PointerKind::Down, press.0, press.1));
    dragged_with(&mut t, drag, press, by, mods)
}

/// A drag of `t`, pressed at `press`, to `by` from there with `drag`'s settings: the move, and the
/// label shown.
fn dragged_with(t: &mut SelectionTool, drag: &ToolContext, press: (f64, f64), by: (f64, f64), mods: Mods) -> (Vec2, Option<String>) {
    let a = t.pointer(drag, &ev(PointerKind::Drag, press.0 + by.0, press.1 + by.1).with_mods(mods));
    let Some(Action::Preview(_, v)) = a.iter().find(|a| matches!(a, Action::Preview(..))) else { panic!("{a:?}") };
    let label = t.overlays(drag).iter().find_map(|o| match o {
        Overlay::Label { text, .. } => Some(text.clone()),
        _ => None,
    });
    (Vec2::new(v["matrix"][4].as_f64().unwrap(), v["matrix"][5].as_f64().unwrap()), label)
}

/// The ends of a straight path.
type Ends = ((f64, f64), (f64, f64));

/// `d` with open paths along `lines` added, and an artboard whose edges and center are out of reach.
fn with_lines(mut d: vectorcraft_doc::Document, lines: &[Ends]) -> vectorcraft_doc::Document {
    d.artboards[0].rect = Rect::new(0.0, 0.0, 1100.0, 1100.0);
    let l = d.layers[0].id;
    for &(a, b) in lines {
        let n = d.alloc_id();
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::from(a), Point::from(b)], false));
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(n, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    }
    d
}

/// Snap Moved Objects by Nearest Point: a triangle dragged from inside it lands its nearest anchor on
/// another path's end, and with no anchor in reach its nearest edge on that end, square to the edge.
/// With the option off, or beyond Snapping Tolerance, neither happens.
#[test]
fn a_move_from_inside_lands_the_nearest_anchor_or_edge_on_an_anchor() {
    let (d, id) = doc_with_tilted_triangle();
    let d = with_lines(d, &[((300.0, 400.0), (400.0, 450.0))]);
    let none = Mods::default();
    let moved = |by: (f64, f64), nearest: bool| moved_from_inside(&d, id, (140.0, 140.0), by, none, nearest);
    // The anchor (200, 130), which is not at a corner of the bounds, comes to (298, 399).
    let (m, label) = moved((98.0, 269.0), true);
    assert!(moved_by(m, (100.0, 270.0)), "{m:?}");
    assert_eq!(label.as_deref(), Some("anchor"));
    let (m, _) = moved((98.0, 269.0), false);
    assert!(moved_by(m, (100.0, 269.0)), "{m:?}: with the option off only the right side lines up with it");
    // At (295, 397) it is 5.8 pt from the end of the path.
    let (m, label) = moved((95.0, 267.0), true);
    assert!(moved_by(m, (95.0, 267.0)), "{m:?}: out of reach");
    assert_eq!(label, None);
    // The middle of the edge from (200, 130) to (140, 200) comes to (299, 399), 1.4 pt from the end
    // along the edge's normal (70, 60).
    let (m, label) = moved((129.0, 234.0), true);
    let way = Vec2::new(70.0, 60.0) * (130.0 / 8500.0);
    assert!(moved_by(m, (129.0 + way.x, 234.0 + way.y)), "{m:?}");
    assert_eq!(label.as_deref(), Some("anchor"));
    let (m, _) = moved((129.0, 234.0), false);
    assert!(moved_by(m, (129.0, 234.0)), "{m:?}: with the option off");
}

/// Snap Moved Objects by Nearest Point: a square dragged from inside it lands its nearest corner on a
/// slanted path, slides along the path until its side lines up with another path, and lands where the
/// path crosses a ruler guide. A point of the path under the pointer does not pull it.
#[test]
fn a_move_from_inside_lands_the_nearest_anchor_on_a_path() {
    let slope = ((300.0, 400.0), (500.0, 300.0));
    let (square, id) = doc_with_rect();
    let none = Mods::default();
    let press = (130.0, 160.0);
    // The bottom right corner comes to (440, 328), 2 pt above the slope.
    let d = with_lines(square.clone(), &[slope]);
    let (m, label) = moved_from_inside(&d, id, press, (240.0, 128.0), none, true);
    assert!(moved_by(m, (240.8, 129.6)), "{m:?}");
    assert_eq!(label.as_deref(), Some("path"));
    let (m, _) = moved_from_inside(&d, id, press, (240.0, 128.0), none, false);
    assert!(moved_by(m, (240.0, 128.0)), "{m:?}: with the option off");
    // The right side at x 443, the corner still on the slope.
    let beside = with_lines(square.clone(), &[slope, ((443.0, 100.0), (443.0, 150.0))]);
    let mut guided = d.clone();
    guided.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 443.0));
    for (d, text) in [(&beside, "path"), (&guided, "intersect")] {
        let (m, label) = moved_from_inside(d, id, press, (240.0, 128.0), none, true);
        assert!(moved_by(m, (243.0, 128.5)), "{m:?} on {text}");
        assert_eq!(label.as_deref(), Some(text));
    }
    // The pointer ends 1 pt above a path that passes 30 pt or more from every corner of the square.
    let across = with_lines(square, &[((260.0, 290.0), (660.0, 330.0))]);
    let (m, label) = moved_from_inside(&across, id, (130.0, 159.0), (290.0, 146.0), none, true);
    assert!(moved_by(m, (290.0, 146.0)), "{m:?}: the pressed point is on no edge");
    assert_eq!(label, None);
}

/// Snap Moved Objects by Nearest Point: the slanted edge of a triangle lands on the corner of an image
/// that is not turned, where no bounds line up.
#[test]
fn a_move_from_inside_lands_its_edge_on_the_corner_of_an_upright_image() {
    let (d, id) = doc_with_tilted_triangle();
    let mut d = with_lines(d, &[]);
    let xf = craft_geom::Affine::translate((300.0, 165.0));
    let image =
        vectorcraft_doc::ImageObject { key: "k".into(), width: 160, height: 160, xf, link: None, placement: Default::default(), pixels: None };
    let (l, n) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(l), 1, vectorcraft_doc::Node::new(n, vectorcraft_doc::NodeKind::Image(Box::new(image)))).unwrap();
    // The middle (170, 165) of the edge from (200, 130) to (140, 200) comes to 1.5 pt from the corner.
    let short = Vec2::new(70.0, 60.0).normalize() * 1.5;
    let by = (130.0 - short.x, -short.y);
    let (m, label) = moved_from_inside(&d, id, (140.0, 140.0), by, Mods::default(), true);
    assert!(moved_by(m, (130.0, 0.0)), "{m:?}");
    assert_eq!(label.as_deref(), Some("corner"));
    let (m, _) = moved_from_inside(&d, id, (140.0, 140.0), by, Mods::default(), false);
    assert!(moved_by(m, by), "{m:?} with the option off");
}

/// Snap Moved Objects by Nearest Point: of the bounds lining up with other art and the art landing on
/// it, the nearer happens, and the bounds line up when both are as near. With one axis in line, the
/// art also slides along the other onto other art.
#[test]
fn a_move_from_inside_lines_up_or_lands_whichever_is_nearer() {
    let (square, id) = doc_with_rect();
    let press = (130.0, 160.0);
    // The bottom right corner comes to (440, 328), 1.8 pt from the first slope and 2 pt from the
    // second, whose nearest point is (441.2, 329.6). The other paths lie far off, in line with the
    // right side or the bottom.
    let by = (240.0, 128.0);
    let (slope, two_away) = (((300.0, 400.0), (500.0, 300.0)), ((281.2, 449.6), (521.2, 269.6)));
    let upright = |x: f64| ((x, 100.0), (x, 150.0));
    let level = |y: f64| ((700.0, y), (750.0, y));
    let cases = [
        (vec![slope, upright(441.0), level(328.5)], (241.0, 128.5), None, "in line on both axes 1.1 pt away"),
        (vec![slope, upright(441.0)], (241.0, 129.5), Some("path"), "in line 1 pt away, then down onto the slope"),
        (vec![slope, level(329.0)], (242.0, 129.0), Some("path"), "in line 1 pt away, then right onto the slope"),
        (vec![slope, upright(443.0)], (243.0, 128.5), Some("path"), "on the slope, then along it into line"),
        (vec![two_away, upright(442.0), level(328.0)], (242.0, 128.0), None, "in line 2 pt away, as near as the slope"),
        (vec![two_away, upright(442.5), level(328.0)], (242.5, 128.625), Some("path"), "in line 2.5 pt away: the slope is nearer"),
    ];
    for (lines, want, text, what) in cases {
        let d = with_lines(square.clone(), &lines);
        let (m, label) = moved_from_inside(&d, id, press, by, Mods::default(), true);
        assert!(moved_by(m, want), "{m:?}: {what}");
        assert_eq!(label.as_deref(), text, "{what}");
    }
    let mut d = with_lines(square, &[slope]);
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 441.0));
    let (m, _) = moved_from_inside(&d, id, press, by, Mods::default(), true);
    assert!(moved_by(m, (241.0, 129.5)), "{m:?}: on a ruler guide 1 pt away, then down onto the slope");
}

/// Snap Moved Objects by Nearest Point leaves lining up by the center alone, and the guide that shows
/// it reaches the art where it ends up after it slid onto other art.
#[test]
fn a_move_from_inside_still_lines_up_by_its_center() {
    let (square, id) = doc_with_rect();
    let press = (130.0, 160.0);
    // The center comes to (390, 278), 1 pt beside the middle of a level path.
    let d = with_lines(square.clone(), &[((371.0, 700.0), (411.0, 700.0))]);
    for nearest in [true, false] {
        let (m, _) = moved_from_inside(&d, id, press, (240.0, 128.0), Mods::default(), nearest);
        assert!(moved_by(m, (241.0, 128.0)), "{m:?}, nearest {nearest}");
    }
    // The bottom right corner goes 1 pt right into line and 1.5 pt down onto the slope.
    let d = with_lines(square, &[((300.0, 400.0), (500.0, 300.0)), ((441.0, 100.0), (441.0, 150.0))]);
    let (mut s, p) = (Selection::default(), paint());
    s.add(id);
    let c = cx(&d, &s, &p);
    let (m, guides) = MoveSnap::new(&c).snap(&c, Point::from(press), Vec2::new(240.0, 128.0), false);
    assert!(moved_by(m, (241.0, 129.5)), "{m:?}");
    let ends: Vec<_> = guides.iter().filter_map(|o| if let Overlay::Line { a, b, .. } = o { Some((*a, *b)) } else { None }).collect();
    let [(a, b)] = ends[..] else { panic!("{ends:?}") };
    assert!((a.x - b.x).abs() < 1e-9 && (a.y.max(b.y) - (200.0 + m.y)).abs() < 1e-9, "down to the bottom of the art: {a:?} {b:?}");
}

/// The labels among `guides`, and the ends of the lines (x and y of each) to a ten-thousandth.
fn labels_and_lines(guides: &[Overlay]) -> (Vec<&str>, Vec<[f64; 4]>) {
    let labels = guides.iter().filter_map(|o| if let Overlay::Label { text, .. } = o { Some(text.as_str()) } else { None });
    let lines = guides.iter().filter_map(|o| if let Overlay::Line { a, b, .. } = o { Some([a.x, a.y, b.x, b.y]) } else { None });
    (labels.collect(), lines.map(|ends| ends.map(|v| (v * 1e4).round() / 1e4)).collect())
}

/// An ellipse centered on (300, 250), 200 pt wide and 300 pt high, and a 60 × 40 pt rectangle away from
/// it whose top left corner is (620, 610): the document and the id of the rectangle.
fn doc_with_ellipse_and_rect() -> (Document, NodeId) {
    use craft_geom::shapes;
    let mut d = Document::new(1000.0, 1000.0);
    let l = d.layers[0].id;
    let mut add = |path| {
        let id = d.alloc_id();
        d.insert(Some(l), 0, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
        id
    };
    add(shapes::ellipse(Rect::new(200.0, 100.0, 400.0, 400.0)));
    let id = add(shapes::rectangle(Rect::new(620.0, 610.0, 680.0, 650.0)));
    (d, id)
}

/// #16613: a rectangle grabbed by its corner and dropped on an ellipse's center shows "center" and the
/// lines through the center, with and without Shift and Snap to Pixel. Alignment Guides and Anchor/Path
/// Labels each hide their part.
#[test]
fn a_corner_dropped_on_a_center_shows_the_lines_through_it() {
    let (d, id) = doc_with_ellipse_and_rect();
    let (mut s, p) = (Selection::default(), paint());
    s.add(id);
    let lines = vec![[300.0, 100.0, 300.0, 400.0], [200.0, 250.0, 400.0, 250.0]];
    let on = cx(&d, &s, &p);
    for (what, c, want) in [
        ("Snap to Pixel", ToolContext { snap_to_pixel: true, ..on }, (vec!["center"], lines.clone())),
        ("no lines", ToolContext { alignment_guides: false, ..on }, (vec!["center"], vec![])),
        ("no labels", ToolContext { anchor_path_labels: false, ..on }, (vec![], lines.clone())),
        ("both on", on, (vec!["center"], lines)),
    ] {
        // Past the center by 1.5 pt on the line through it, which Shift keeps to.
        let (corner, by) = (Point::new(620.0, 650.0), Vec2::new(-320.96, -401.2));
        let mut snap = MoveSnap::by_anchor(&c);
        for (shift, (m, guides)) in [(false, snap.snap(&c, corner, by, false)), (true, snap.snap_along(&c, corner, by, false))] {
            assert!(moved_by(m, (-320.0, -400.0)), "{what}, shift {shift}: {m:?}");
            assert_eq!(labels_and_lines(&guides), want, "{what}, shift {shift}");
        }
    }
}

/// A Shift move whose grabbed corner lands on a center stays there, whichever Smart Guides show, though
/// a ruler guide runs 2 pt beside the far edge.
#[test]
fn a_shift_move_onto_a_center_ends_up_the_same_with_the_guides_off() {
    let (mut d, id) = doc_with_ellipse_and_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 362.0));
    let (mut s, p) = (Selection::default(), paint());
    s.add(id);
    for (alignment_guides, anchor_path_labels) in [(true, true), (true, false), (false, true), (false, false)] {
        let c = ToolContext { alignment_guides, anchor_path_labels, ..cx(&d, &s, &p) };
        let (m, _) = MoveSnap::by_anchor(&c).snap_along(&c, Point::new(620.0, 650.0), Vec2::new(-320.96, -401.2), false);
        assert!(moved_by(m, (-320.0, -400.0)), "lines {alignment_guides}, labels {anchor_path_labels}: {m:?}");
    }
}

/// #16613: the middle of the rectangle's top side on the ellipse's lowest anchor shows the lines the two
/// share, across both; its corner below the ellipse's left side lines up with the box round the ellipse.
#[test]
fn a_side_dropped_on_an_ellipse_shows_the_lines_they_share() {
    let (d, id) = doc_with_ellipse_and_rect();
    let (mut s, p) = (Selection::default(), paint());
    s.add(id);
    let c = cx(&d, &s, &p);
    let (m, guides) = MoveSnap::by_edge(&c).snap(&c, Point::new(650.0, 610.0), Vec2::new(-349.0, -211.0), false);
    assert!(moved_by(m, (-350.0, -210.0)), "{m:?}");
    assert_eq!(labels_and_lines(&guides), (vec!["anchor"], vec![[300.0, 100.0, 300.0, 440.0], [200.0, 400.0, 400.0, 400.0]]));
    let (m, guides) = MoveSnap::by_anchor(&c).snap(&c, Point::new(620.0, 610.0), Vec2::new(-419.0, -209.0), false);
    assert!(moved_by(m, (-420.0, -210.0)), "{m:?}");
    let (_, lines) = labels_and_lines(&guides);
    assert!(matches!(lines[..], [[a, _, b, _], [_, y, _, z]] if (a, b, y, z) == (200.0, 200.0, 400.0, 400.0)), "{lines:?}");
}

/// A corner dropped on a midpoint or crossing shows lines spanning the target art and moved bounds.
#[test]
fn a_corner_dropped_on_a_midpoint_or_crossing_shows_lines_across_both() {
    use craft_geom::{PathData, SubPath, shapes};
    use vectorcraft_doc::{Appearance, Node};

    let (mut d, id) = doc_with_ellipse_and_rect();
    let layer = d.layers[0].id;
    let rect = d.alloc_id();
    let path = shapes::rectangle(Rect::new(100.0, 700.0, 200.0, 800.0));
    d.insert(Some(layer), 0, Node::path(rect, path, Appearance::default_art())).unwrap();

    let (mut s, p) = (Selection::default(), paint());
    s.add(id);
    for (crossing, label, top) in [(false, "midpoint", 660.0), (true, "intersect", 600.0)] {
        if crossing {
            let line = d.alloc_id();
            let ends = [Point::new(150.0, 600.0), Point::new(150.0, 720.0)];
            let path = PathData::single(SubPath::polyline(&ends, false));
            d.insert(Some(layer), 0, Node::path(line, path, Appearance::default_art())).unwrap();
        }
        let c = cx(&d, &s, &p);
        let (m, guides) = MoveSnap::by_anchor(&c).snap(&c, Point::new(620.0, 650.0), Vec2::new(-469.0, 49.0), false);
        assert!(moved_by(m, (-470.0, 50.0)), "{label}: {m:?}");
        assert_eq!(labels_and_lines(&guides), (vec![label], vec![[150.0, top, 150.0, 800.0], [100.0, 700.0, 210.0, 700.0]]));
    }
}

/// Snap Moved Objects by Nearest Point: a corner that slides onto an anchor along the line the bounds are
/// in line with shows that line once.
#[test]
fn a_corner_that_slides_onto_an_anchor_shows_their_line_once() {
    let (mut d, id) = doc_with_ellipse_and_rect();
    let (l, n) = (d.layers[0].id, d.alloc_id());
    let ends = [Point::new(100.0, 700.0), Point::new(250.0, 760.0), Point::new(180.0, 900.0)];
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&ends, false));
    d.insert(Some(l), 0, vectorcraft_doc::Node::path(n, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (mut s, p) = (Selection::default(), paint());
    s.add(id);
    let c = ToolContext { snap_moved_nearest: true, ..cx(&d, &s, &p) };
    let (m, guides) = MoveSnap::new(&c).snap(&c, Point::new(650.0, 630.0), Vec2::new(-439.0, 251.0), false);
    assert!(moved_by(m, (-440.0, 250.0)), "{m:?}");
    assert_eq!(labels_and_lines(&guides), (vec!["anchor"], vec![[100.0, 900.0, 250.0, 900.0]]));
}

/// Snap Moved Objects by Nearest Point changes nothing for a selection pressed on an anchor or an
/// edge: the pressed point lands, and no other point of the art does.
#[test]
fn a_move_by_an_anchor_or_an_edge_is_the_same_with_nearest_point() {
    let (d, id) = doc_with_rect();
    // 1.8 pt from the bottom right corner when the square goes by (240, 128).
    let d = with_lines(d, &[((300.0, 400.0), (500.0, 300.0))]);
    let (s, p) = (Selection::default(), paint());
    let mut picked = Selection::default();
    picked.add(id);
    let moved = |press: (f64, f64), nearest: bool| {
        let set = |s| ToolContext { snap_moved_nearest: nearest, ..cx(&d, s, &p) };
        moved_with(&set(&s), &set(&picked), press, (240.0, 128.0), Mods::default())
    };
    for nearest in [true, false] {
        let (m, label) = moved((200.0, 200.0), nearest);
        assert!(moved_by(m, (240.8, 129.6)), "{m:?}: by the corner, nearest {nearest}");
        assert_eq!(label.as_deref(), Some("path"));
        let (m, label) = moved((200.0, 170.0), nearest);
        assert!(moved_by(m, (240.0, 128.0)), "{m:?}: by the right side, nearest {nearest}");
        assert_eq!(label, None);
    }
}

/// Snap Moved Objects by Nearest Point: a Shift move stops where the bounds line up when that is
/// nearer than where the art meets other art, and where they meet when that is nearer.
#[test]
fn a_shift_move_from_inside_lines_up_or_lands_whichever_is_nearer() {
    let (triangle, id) = doc_with_tilted_triangle();
    let shift = Mods { shift: true, ..Mods::default() };
    // The lowest anchor meets the slope 2 pt on; the right side, at x 298, is in line 1 or 3 pt on.
    for (x, want, text) in [(299.0, 99.0, None), (301.0, 100.0, Some("path"))] {
        let d = with_lines(triangle.clone(), &[((190.0, 100.0), (290.0, 300.0)), ((x, 700.0), (x, 750.0))]);
        let (m, label) = moved_from_inside(&d, id, (140.0, 140.0), (98.0, 0.0), shift, true);
        assert!(moved_by(m, (want, 0.0)), "{m:?} with a path at {x}");
        assert_eq!(label.as_deref(), text, "with a path at {x}");
    }
    // In line where it is, it stays there, also while the guides that show it are off.
    let d = with_lines(triangle, &[((190.0, 100.0), (290.0, 300.0)), ((298.0, 700.0), (298.0, 750.0))]);
    let (mut s, p) = (Selection::default(), paint());
    s.add(id);
    for alignment_guides in [true, false] {
        let c = ToolContext { alignment_guides, ..cx(&d, &s, &p) };
        let (m, _) = moved_with(&c, &c, (140.0, 140.0), (98.0, 0.0), shift);
        assert!(moved_by(m, (98.0, 0.0)), "{m:?}, alignment guides {alignment_guides}");
    }
}

/// Snap Moved Objects by Nearest Point: a level Shift move slides on until an anchor of the art meets
/// a path, or its edge meets an anchor.
#[test]
fn a_shift_move_from_inside_slides_until_the_art_meets_other_art() {
    let shift = Mods { shift: true, ..Mods::default() };
    let (triangle, id) = doc_with_tilted_triangle();
    // The lowest anchor (140, 200) meets the first path at (240, 200); the edge from (200, 130) to
    // (140, 200) meets the end of the second at (300, 165). The lowest anchor meets the end of the
    // third at (240, 200).
    for (line, by, want, text) in [
        (((190.0, 100.0), (290.0, 300.0)), 98.0, 100.0, "path"),
        (((300.0, 165.0), (400.0, 165.0)), 128.0, 130.0, "anchor"),
        (((240.0, 200.0), (240.0, 400.0)), 98.5, 100.0, "anchor"),
    ] {
        let d = with_lines(triangle.clone(), &[line]);
        let (m, label) = moved_from_inside(&d, id, (140.0, 140.0), (by, 0.0), shift, true);
        assert!(moved_by(m, (want, 0.0)), "{m:?} on {text}");
        assert_eq!(label.as_deref(), Some(text));
        let (m, _) = moved_from_inside(&d, id, (140.0, 140.0), (by, 0.0), shift, false);
        assert!(moved_by(m, (by, 0.0)), "{m:?} on {text} with the option off");
    }
}

/// Snap Moved Objects by Nearest Point: an Alt copy lands its anchor on an anchor of the original it
/// leaves behind; a move has no original to land on.
#[test]
fn a_copy_from_inside_lands_its_nearest_anchor_on_the_original() {
    let (d, id) = doc_with_tilted_triangle();
    let d = with_lines(d, &[]);
    // The copy's top left anchor comes to (201, 131), beside the original's (200, 130).
    let (press, by) = ((140.0, 140.0), (101.0, 31.0));
    let (m, label) = moved_from_inside(&d, id, press, by, Mods { alt: true, ..Mods::default() }, true);
    assert!(moved_by(m, (100.0, 30.0)), "{m:?}");
    assert_eq!(label.as_deref(), Some("anchor"));
    let (m, label) = moved_from_inside(&d, id, press, by, Mods::default(), true);
    assert!(moved_by(m, by), "{m:?}");
    assert_eq!(label, None);
}

/// Snap Moved Objects by Nearest Point gives way to View › Snap to Pixel, which puts the bounds on
/// whole pixels, does not land on hidden art, and stops when it or Smart Guides is turned off during
/// a drag.
#[test]
fn a_move_from_inside_lands_on_nothing_hidden_or_switched_off() {
    let (triangle, id) = doc_with_tilted_triangle();
    let d = with_lines(triangle.clone(), &[((300.4, 400.4), (400.0, 450.0))]);
    let (mut s, p) = (Selection::default(), paint());
    s.add(id);
    let on = ToolContext { snap_moved_nearest: true, ..cx(&d, &s, &p) };
    let (press, by, none) = ((140.0, 140.0), (299.0 - 170.0, 399.0 - 165.0), Mods::default());
    // The drag lands with everything on, then goes on with `drag`'s settings.
    let moved = |drag: &ToolContext| {
        let mut t = SelectionTool::default();
        t.pointer(&on, &ev(PointerKind::Down, press.0, press.1));
        dragged_with(&mut t, &on, press, by, none);
        dragged_with(&mut t, drag, press, by, none)
    };
    let (m, label) = moved(&on);
    assert!(!moved_by(m, by), "{m:?}");
    assert_eq!(label.as_deref(), Some("anchor"));
    for (drag, what) in [(ToolContext { snap_moved_nearest: false, ..on }, "the option"), (ToolContext { smart_guides: false, ..on }, "Smart Guides")]
    {
        let (m, label) = moved(&drag);
        assert!(moved_by(m, by), "{m:?}: {what} off");
        assert_eq!(label, None, "{what} off");
    }
    let pixels = ToolContext { snap_to_pixel: true, ..on };
    let (m, label) = moved_with(&pixels, &pixels, press, by, none);
    assert!(moved_by(m, by), "{m:?}: the bounds are on whole pixels already");
    assert_eq!(label, None);
    // A level Shift move whose edge comes to 2 pt from the end of a path.
    let level = with_lines(triangle, &[((300.0, 165.0), (400.0, 165.0))]);
    let shift = Mods { shift: true, ..none };
    let pixels = ToolContext { doc: &level, ..pixels };
    let (m, label) = moved_with(&pixels, &pixels, press, (128.0, 0.0), shift);
    assert!(moved_by(m, (128.0, 0.0)), "{m:?}: a Shift move");
    assert_eq!(label, None);

    let mut hidden = d.clone();
    let line = hidden.layers[0].children().unwrap()[1].id;
    hidden.node_mut(line).unwrap().visible = false;
    let (m, label) = moved_from_inside(&hidden, id, press, by, none, true);
    assert!(moved_by(m, by), "{m:?}: onto hidden art");
    assert_eq!(label, None);
}

/// Circles, each given as its center and radius; the first is the one to move. The edges and the
/// center of the artboard are out of reach.
fn doc_with_circles(circles: &[(f64, f64, f64)]) -> (Document, NodeId) {
    let mut d = Document::new(1100.0, 1100.0);
    let l = d.layers[0].id;
    let mut ids = vec![];
    for (i, &(x, y, r)) in circles.iter().enumerate() {
        let id = d.alloc_id();
        let path = craft_geom::shapes::ellipse(Rect::new(x - r, y - r, x + r, y + r));
        d.insert(Some(l), i, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
        ids.push(id);
    }
    (d, ids[0])
}

/// Is the move `d` the one by `want`? A circle of four curves strays a little from a true one.
fn about(d: Vec2, want: (f64, f64)) -> bool {
    (d - Vec2::from(want)).hypot() < 0.1
}

/// The circle to move, and one it touches from the top left when it goes by (162, 184).
const TWO_CIRCLES: [(f64, f64, f64); 2] = [(150.0, 150.0, 50.0), (400.0, 400.0, 60.0)];

/// A move that leaves those two 2 pt apart, where no bounds line up.
const TWO_APART: (f64, f64) = (160.4, 182.8);

/// Changes a setting.
type Change = fn(&mut ToolContext);

/// The circle `id` of `d` pressed at `press` and dragged by `by`, with the settings `set` changes.
fn circle_moved(d: &Document, id: NodeId, press: (f64, f64), by: (f64, f64), mods: Mods, set: impl Fn(&mut ToolContext)) -> (Vec2, Option<String>) {
    let (none, mut picked, p) = (Selection::default(), Selection::default(), paint());
    picked.add(id);
    let (mut down, mut drag) = (cx(d, &none, &p), cx(d, &picked, &p));
    set(&mut down);
    set(&mut drag);
    moved_with(&down, &drag, press, by, mods)
}

/// Snap Moved Objects Tangent to Paths: a circle grabbed inside, by its edge or by an anchor, each far
/// from the other circle, lands where the two touch, across a gap or a slight overlap within Snapping
/// Tolerance. It does not with the option, Snap to Tangent or Smart Guides off.
#[test]
fn a_moved_circle_lands_tangent_to_another_wherever_it_is_grabbed() {
    let (d, id) = doc_with_circles(&TWO_CIRCLES);
    let none = Mods::default();
    for press in [(130.0, 160.0), (110.0, 120.0), (100.0, 150.0)] {
        let (m, label) = circle_moved(&d, id, press, TWO_APART, none, |_| {});
        assert!(about(m, (162.0, 184.0)), "{m:?}: pressed at {press:?}");
        assert_eq!(label.as_deref(), Some("tangent"), "pressed at {press:?}");
        let off: [(&str, Change); 3] = [
            ("the option", |c| c.snap_moved_tangent = false),
            ("Snap to Tangent", |c| c.snap_tangent = false),
            ("Smart Guides", |c| c.smart_guides = false),
        ];
        for (what, set) in off {
            let (m, label) = circle_moved(&d, id, press, TWO_APART, none, set);
            assert!(about(m, TWO_APART), "{m:?}: pressed at {press:?} with {what} off");
            assert_eq!(label, None, "pressed at {press:?} with {what} off");
        }
        // Snap Moved Objects by Nearest Point does not have to be on.
        let (m, _) = circle_moved(&d, id, press, TWO_APART, none, |c| c.snap_moved_nearest = false);
        assert!(about(m, (162.0, 184.0)), "{m:?}: pressed at {press:?} with Nearest Point off");
    }
    // The gap along the line between the centers; below zero they overlap.
    for (gap, lands) in [(3.9, true), (4.1, false), (-3.0, true)] {
        let by = (162.0 - 0.8 * gap, 184.0 - 0.6 * gap);
        let (m, _) = circle_moved(&d, id, (130.0, 160.0), by, none, |_| {});
        assert!(about(m, if lands { (162.0, 184.0) } else { by }), "{m:?} from {gap} pt away");
    }
}

/// Snap Moved Objects Tangent to Paths: an Alt copy lands tangent to the original it leaves behind,
/// which a move has none of. Locked art counts and hidden art does not.
#[test]
fn a_moved_circle_lands_tangent_to_its_original_and_to_shown_art() {
    let (alone, id) = doc_with_circles(&TWO_CIRCLES[..1]);
    let (press, by) = ((130.0, 160.0), (81.6, 61.2));
    let (m, label) = circle_moved(&alone, id, press, by, Mods { alt: true, ..Mods::default() }, |_| {});
    assert!(about(m, (80.0, 60.0)), "{m:?}");
    assert_eq!(label.as_deref(), Some("tangent"));
    let (m, label) = circle_moved(&alone, id, press, by, Mods::default(), |_| {});
    assert!(moved_by(m, by), "{m:?}: a move");
    assert_eq!(label, None);

    let (mut d, id) = doc_with_circles(&TWO_CIRCLES);
    let other = d.layers[0].children().unwrap()[1].id;
    d.node_mut(other).unwrap().locked = true;
    let (m, _) = circle_moved(&d, id, press, TWO_APART, Mods::default(), |_| {});
    assert!(about(m, (162.0, 184.0)), "{m:?}: to locked art");
    d.node_mut(other).unwrap().visible = false;
    let (m, _) = circle_moved(&d, id, press, TWO_APART, Mods::default(), |_| {});
    assert!(moved_by(m, TWO_APART), "{m:?}: to hidden art");
}

/// Snap Moved Objects Tangent to Paths: the bounds line up instead when that is nearer. In line on one
/// axis alone, the circle also slides along the other until it touches.
#[test]
fn a_moved_circle_lines_up_or_touches_whichever_is_nearer() {
    let (circles, id) = doc_with_circles(&TWO_CIRCLES);
    // The left side comes to x 260.4 and the top to y 282.8.
    let upright = |x: f64| ((x, 900.0), (x, 950.0));
    let level = |y: f64| ((900.0, y), (950.0, y));
    let slid = 250.0 - (110.0_f64.powi(2) - 66.2 * 66.2).sqrt();
    for (lines, want, label, what) in [
        (vec![upright(261.2), level(283.4)], (161.2, 183.4), None, "in line 1 pt away"),
        (vec![upright(263.4), level(285.8)], (162.0, 184.0), Some("tangent"), "in line 4.2 pt away"),
        (vec![level(283.8)], (slid, 183.8), Some("tangent"), "in line 1 pt away, then along it"),
    ] {
        let d = with_lines(circles.clone(), &lines);
        for press in [(130.0, 160.0), (110.0, 120.0)] {
            let (m, shown) = circle_moved(&d, id, press, TWO_APART, Mods::default(), |_| {});
            assert!(about(m, want), "{m:?}: {what}, pressed at {press:?}");
            assert_eq!(shown.as_deref(), label, "{what}, pressed at {press:?}");
        }
    }
}

/// Snap Moved Objects Tangent to Paths: where lining up on both axes also makes the outlines touch, the
/// circle goes there, though it is farther than the nearest touch.
#[test]
fn a_moved_circle_lines_up_beside_what_it_touches() {
    // An equal circle: 1.8 pt apart and 1 pt off level.
    let (beside, id) = doc_with_circles(&[(150.0, 150.0, 50.0), (400.0, 300.0, 50.0)]);
    // A level path 1.5 pt below, and an upright one off by itself 2 pt to the side of the center.
    let (alone, _) = doc_with_circles(&TWO_CIRCLES[..1]);
    let on_level = with_lines(alone, &[((300.0, 400.0), (500.0, 400.0)), ((361.0, 900.0), (361.0, 950.0))]);
    for (d, by, want) in [(&beside, (148.2, 151.0), (150.0, 150.0)), (&on_level, (209.0, 198.5), (211.0, 200.0))] {
        let (m, label) = circle_moved(d, id, (130.0, 160.0), by, Mods::default(), |_| {});
        assert!((m - Vec2::from(want)).hypot() < 1e-6, "{m:?} for {want:?}");
        assert_eq!(label.as_deref(), Some("tangent"), "for {want:?}");
    }
    // Held by its edge beside the other circle, that point is 3 pt from it, with no anchor near.
    let (m, label) = circle_moved(&beside, id, (198.91, 160.4), (149.2, 150.6), Mods::default(), |_| {});
    assert!((m - Vec2::new(150.0, 150.0)).hypot() < 1e-6, "{m:?} held by the edge between them");
    assert_eq!(label.as_deref(), Some("tangent"));
}

/// Snap Moved Objects Tangent to Paths: a circle with a copy in place is touched as one is, also by a
/// circle held by the edge that faces it. Its curves do not cross those of the copy.
#[test]
fn a_moved_circle_lands_tangent_to_a_circle_with_a_copy_in_place() {
    let [moved, other] = TWO_CIRCLES;
    let (d, id) = doc_with_circles(&[moved, other, other]);
    // The point of the edge comes 2.9 pt from the circle, to the side of where the two touch.
    let (m, label) = circle_moved(&d, id, (185.355, 185.355), TWO_APART, Mods::default(), |_| {});
    assert!(about(m, (162.0, 184.0)), "{m:?}");
    assert_eq!(label.as_deref(), Some("tangent"));
}

/// Snap Moved Objects Tangent to Paths: the grabbed point stays on an anchor or a crossing it comes
/// near. A grabbed anchor also stays on a path nearer than the touch, and a point of the edge does not.
#[test]
fn a_grabbed_point_on_an_anchor_or_a_crossing_wins_over_a_touch() {
    let (circles, id) = doc_with_circles(&TWO_CIRCLES);
    let (inside, edge, anchor) = ((130.0, 160.0), (110.0, 120.0), (100.0, 150.0));
    let crossing = vec![((241.4, 323.8), (301.4, 353.8)), ((241.4, 343.8), (291.4, 318.8))];
    let touch = (162.0, 184.0);
    for (press, lines, want, label) in [
        // They come to (290.4, 342.8), (270.4, 302.8) and (260.4, 332.8).
        (inside, vec![((291.4, 342.8), (270.0, 335.0))], (161.4, 182.8), "anchor"),
        (edge, vec![((271.4, 302.8), (285.0, 320.0))], (161.4, 182.8), "anchor"),
        (anchor, vec![((261.4, 332.8), (285.0, 325.0))], (161.4, 182.8), "anchor"),
        (anchor, crossing, (161.4, 183.8), "intersect"),
        (anchor, vec![((200.0, 333.8), (275.0, 333.8))], (160.4, 183.8), "path"),
        (anchor, vec![((200.0, 335.8), (275.0, 335.8))], touch, "tangent"),
        (edge, vec![((230.4, 274.0), (278.4, 310.0))], touch, "tangent"),
    ] {
        let d = with_lines(circles.clone(), &lines);
        let (m, shown) = circle_moved(&d, id, press, TWO_APART, Mods::default(), |_| {});
        assert!(about(m, want), "{m:?}: pressed at {press:?} with {lines:?}");
        assert_eq!(shown.as_deref(), Some(label), "pressed at {press:?} with {lines:?}");
    }
}

/// Snap Moved Objects Tangent to Paths: the grabbed point stays where two ruler guides cross, also
/// farther off than the touch, with and without Shift. On one guide alone it gives way to the touch.
#[test]
fn a_grabbed_point_where_ruler_guides_cross_wins_over_a_touch() {
    let shift = Mods { shift: true, ..Mods::default() };
    let level_apart = [(150.0, 150.0, 50.0), (400.0, 216.0, 60.0)];
    let press = (130.0, 160.0);
    for (circles, by, mods, guides, crossed, touch) in [
        // The pressed point comes to (290.4, 342.8), 2 pt from the touch.
        (&TWO_CIRCLES, TWO_APART, Mods::default(), (293.4, 341.3), (163.4, 181.3), (162.0, 184.0)),
        // It comes to (289, 160), and slides 3 pt on to the touch.
        (&level_apart, (159.0, 0.0), shift, (292.9, 160.0), (162.9, 0.0), (162.0, 0.0)),
    ] {
        let (mut d, id) = doc_with_circles(circles);
        d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, guides.0));
        let (m, label) = circle_moved(&d, id, press, by, mods, |_| {});
        assert!(about(m, touch), "{m:?}: on one guide");
        assert_eq!(label.as_deref(), Some("tangent"));
        // Locked on its own, it is not what a press on it grabs.
        d.add_ruler_guide(&vectorcraft_doc::Guide { locked: true, ..vectorcraft_doc::Guide::new(false, guides.1) });
        let (m, label) = circle_moved(&d, id, press, by, mods, |_| {});
        assert!(moved_by(m, crossed), "{m:?}: where two cross");
        assert_ne!(label.as_deref(), Some("tangent"));
    }
}

/// Snap Moved Objects Tangent to Paths: an anchor of the selection nearer another anchor lands on it,
/// though lining up on both axes would also make the outlines touch. With Snap Moved Objects by Nearest
/// Point off, the selection lines up. A copy does the same.
#[test]
fn a_nearer_anchor_wins_over_lining_up_where_the_outlines_touch() {
    let (mut d, _) = doc_with_circles(&[(400.0, 300.0, 50.0)]);
    let (l, id) = (d.layers[0].id, d.alloc_id());
    let path = craft_geom::shapes::rounded_rectangle(Rect::new(100.0, 100.0, 160.0, 140.0), 10.0);
    d.insert(Some(l), 0, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    // The right side comes to x 347.8, 2.2 pt from the circle, and an anchor of the bottom side to
    // (297.8, 318), 0.5 pt from the end of the line.
    let d = with_lines(d, &[((298.2, 318.3), (305.0, 340.0))]);
    for alt in [false, true] {
        let mods = Mods { alt, ..Mods::default() };
        for (nearest, want, text) in [(true, (188.2, 178.3), "anchor"), (false, (190.0, 178.3), "tangent")] {
            let (m, label) = circle_moved(&d, id, (120.0, 125.0), (187.8, 178.0), mods, |c| c.snap_moved_nearest = nearest);
            assert!(moved_by(m, want), "{m:?}: nearest point {nearest}, a copy {alt}");
            assert_eq!(label.as_deref(), Some(text), "nearest point {nearest}, a copy {alt}");
        }
    }
}

/// Snap Moved Objects Tangent to Paths gives way to Snap to Last Location and to Snap to Pixel.
#[test]
fn a_touch_gives_way_to_the_last_location_and_to_pixels() {
    // They touch when the first goes by (1.6, 1.2).
    let (d, id) = doc_with_circles(&[(150.0, 150.0, 50.0), (239.6, 217.2, 60.0)]);
    let (mut s, p) = (Selection::default(), paint());
    s.add(id);
    for (back, want, text) in [(false, (1.6, 1.2), "tangent"), (true, (0.0, 0.0), "last location")] {
        let c = ToolContext { snap_to_last_location: back, ..cx(&d, &s, &p) };
        let (m, guides) = MoveSnap::new(&c).snap(&c, Point::new(130.0, 160.0), Vec2::new(0.8, 0.6), false);
        assert!(about(m, want), "{m:?}, last location {back}");
        assert!(guides.iter().any(|o| matches!(o, Overlay::Label { text: t, .. } if t == text)), "{guides:?}");
    }
    let (d, id) = doc_with_circles(&TWO_CIRCLES);
    let (m, label) = circle_moved(&d, id, (130.0, 160.0), TWO_APART, Mods::default(), |c| c.snap_to_pixel = true);
    assert!(moved_by(m, (160.0, 183.0)), "{m:?}: on whole pixels");
    assert_eq!(label, None);
}

/// Snap Moved Objects Tangent to Paths: a level Shift move slides on until the circles touch, but a
/// grabbed anchor that comes near another anchor lands on it.
#[test]
fn a_shift_move_slides_until_the_outlines_touch() {
    // The centers are 66 apart in height, so 88 apart in x where the circles touch: 162 pt on.
    let (circles, id) = doc_with_circles(&[(150.0, 150.0, 50.0), (400.0, 216.0, 60.0)]);
    let shift = Mods { shift: true, ..Mods::default() };
    let ended = with_lines(circles.clone(), &[((362.5, 150.0), (420.0, 100.0))]);
    for (d, press, on, want, label) in [
        (&circles, (130.0, 160.0), true, 162.0, Some("tangent")),
        (&circles, (130.0, 160.0), false, 159.0, None),
        (&circles, (200.0, 150.0), true, 162.0, Some("tangent")),
        (&ended, (200.0, 150.0), true, 162.5, Some("anchor")),
    ] {
        let (m, shown) = circle_moved(d, id, press, (159.0, 0.0), shift, |c| c.snap_moved_tangent = on);
        assert!(about(m, (want, 0.0)) && m.y == 0.0, "{m:?}: pressed at {press:?}, the option {on}");
        assert_eq!(shown.as_deref(), label, "pressed at {press:?}, the option {on}");
    }
}

/// Snap Moved Objects Tangent to Paths: a circle dragged into the notch between two others touches both
/// at once. A line along each tangent shows unless Alignment Guides are off, and a label at each touch
/// unless Anchor/Path Labels are.
#[test]
fn a_moved_circle_touches_two_circles_at_once() {
    let (d, id) = doc_with_circles(&[(150.0, 150.0, 50.0), (540.0, 700.0, 50.0), (700.0, 700.0, 50.0)]);
    let (mut s, p) = (Selection::default(), paint());
    s.add(id);
    let landed = |lines: bool, labels: bool| {
        let c = ToolContext { alignment_guides: lines, anchor_path_labels: labels, spacing_guides: false, ..cx(&d, &s, &p) };
        // It touches both with its center at (620, 760).
        let (m, guides) = MoveSnap::new(&c).snap(&c, Point::new(130.0, 160.0), Vec2::new(471.5, 611.0), false);
        assert!(about(m, (470.0, 610.0)), "{m:?}, lines {lines}, labels {labels}");
        guides
    };
    let shown = |guides: &[Overlay]| {
        let lines = guides.iter().filter(|o| matches!(o, Overlay::Line { .. })).count();
        let labels = guides.iter().filter(|o| matches!(o, Overlay::Label { text, .. } if text == "tangent")).count();
        (lines, labels)
    };
    assert_eq!(shown(&landed(false, true)), (0, 2));
    assert_eq!(shown(&landed(true, false)), (2, 0));
    let guides = landed(true, true);
    assert_eq!(shown(&guides), (2, 2));
    for o in &guides {
        let Overlay::Line { a, b, .. } = o else { continue };
        // Along the tangent: its middle is on the circle at (620, 760), square to the radius there.
        let radius = a.midpoint(*b) - Point::new(620.0, 760.0);
        assert!((radius.hypot() - 50.0).abs() < 0.2, "{a:?} {b:?}");
        assert!((*b - *a).normalize().dot(radius.normalize()).abs() < 0.01, "{a:?} {b:?}");
    }
}

/// Snap Moved Objects by Nearest Point: the anchor of a guide object in the moved selection lands on
/// other art while the guides show, and stops landing once they are hidden during the drag, also with
/// Shift.
#[test]
fn a_guide_hidden_during_a_move_from_inside_stops_landing() {
    let (square, id) = doc_with_rect();
    // The guide's end (130, 130), inside the square, comes 1.4 pt and 2 pt from the end of the path,
    // which is out of reach of the square's corners, edges and center.
    for (end, by, want, shift) in [((371.0, 259.0), (240.0, 128.0), (241.0, 129.0), false), ((372.0, 130.0), (240.0, 0.0), (242.0, 0.0), true)] {
        let mut d = with_lines(square.clone(), &[(end, (600.0, 560.0))]);
        let (l, n) = (d.layers[0].id, d.alloc_id());
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::new(130.0, 130.0), Point::new(160.0, 145.0)], false));
        let mut line = vectorcraft_doc::Node::path(n, path, vectorcraft_doc::Appearance::default_art());
        if let NodeKind::Path { guide, .. } = &mut line.kind {
            *guide = true;
        }
        d.insert(Some(l), 1, line).unwrap();
        let (mut s, p) = (Selection::default(), paint());
        s.add(id);
        s.add(n);
        let on = cx(&d, &s, &p);
        let (press, mods) = ((130.0, 160.0), Mods { shift, ..Mods::default() });
        let mut t = SelectionTool::default();
        t.pointer(&on, &ev(PointerKind::Down, press.0, press.1));
        let (m, label) = dragged_with(&mut t, &on, press, by, mods);
        assert!(moved_by(m, want), "{m:?}: guides shown, shift {shift}");
        assert_eq!(label.as_deref(), Some("anchor"), "shift {shift}");
        // The same drag goes on with the guides hidden.
        let hidden = ToolContext { guides_pickable: false, guides_visible: false, ..on };
        let (m, label) = dragged_with(&mut t, &hidden, press, by, mods);
        assert!(moved_by(m, by), "{m:?}: guides hidden during the drag, shift {shift}");
        assert_eq!(label, None, "shift {shift}");
    }
}

/// Snap Moved Objects by Nearest Point: Lock Guides during the drag deselects a guide object, which
/// stays behind, so its anchor stops landing, until the guides are unlocked again. A guide object in a
/// selected group still moves with the group, so its anchor still lands. An Alt copy lands by its anchor
/// too, also while the copies are the selection.
#[test]
fn a_guide_locked_during_a_move_from_inside_stops_landing() {
    let (square, id) = doc_with_rect();
    for (end, by, want, shift) in [((371.0, 259.0), (240.0, 128.0), (241.0, 129.0), false), ((372.0, 130.0), (240.0, 0.0), (242.0, 0.0), true)] {
        for grouped in [false, true] {
            let name = format!("shift {shift}, grouped {grouped}");
            let mut d = with_lines(square.clone(), &[(end, (600.0, 560.0))]);
            let (l, n) = (d.layers[0].id, d.alloc_id());
            let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::new(130.0, 130.0), Point::new(160.0, 145.0)], false));
            let mut line = vectorcraft_doc::Node::path(n, path, vectorcraft_doc::Appearance::default_art());
            if let NodeKind::Path { guide, .. } = &mut line.kind {
                *guide = true;
            }
            if grouped {
                line = vectorcraft_doc::Node::group(d.alloc_id(), vec![std::sync::Arc::new(line)]);
            }
            let held = line.id;
            d.insert(Some(l), 1, line).unwrap();
            let (mut s, p) = (Selection::default(), paint());
            s.add(id);
            let mut after_lock = s.clone();
            s.add(held);
            if grouped {
                after_lock.add(held);
            }
            let on = cx(&d, &s, &p);
            let locked = ToolContext { guides_pickable: false, selection: &after_lock, ..on };
            let (press, mods) = ((130.0, 160.0), Mods { shift, ..Mods::default() });
            let mut t = SelectionTool::default();
            t.pointer(&on, &ev(PointerKind::Down, press.0, press.1));
            let (m, _) = dragged_with(&mut t, &on, press, by, mods);
            assert!(moved_by(m, want), "{m:?}: guides unlocked, {name}");
            // The same drag goes on with the guides locked, then unlocked again.
            let (m, label) = dragged_with(&mut t, &locked, press, by, mods);
            assert!(moved_by(m, if grouped { want } else { by }), "{m:?}: guides locked during the drag, {name}");
            assert_eq!(label.as_deref(), grouped.then_some("anchor"), "{name}");
            let (m, _) = dragged_with(&mut t, &on, press, by, mods);
            assert!(moved_by(m, want), "{m:?}: guides unlocked again, {name}");
            // A copy's preview selects the copies, which have ids of their own.
            let mut copied = d.clone();
            let mut copies = Selection::default();
            for of in [id, held] {
                let mut copy = d.node(of).unwrap().clone();
                copy.id = copied.alloc_id();
                copies.add(copy.id);
                copied.insert(Some(l), 0, copy).unwrap();
            }
            let previewed = cx(&copied, &copies, &p);
            let (m, _) = dragged_with(&mut t, &previewed, press, by, Mods { alt: true, ..mods });
            assert!(moved_by(m, want), "{m:?}: a copy, {name}");
        }
    }
}

/// Snap Moved Objects by Nearest Point: an object that a command deletes, hides or locks during the
/// drag leaves it, and the rest of the selection no longer lands by that object's anchor: a guide object
/// or a path, selected itself or inside a selected group.
#[test]
fn art_changed_during_a_move_from_inside_stops_landing() {
    let (square, id) = doc_with_rect();
    let d = with_lines(square, &[((371.0, 259.0), (600.0, 560.0))]);
    let (press, by, want) = ((130.0, 160.0), (240.0, 128.0), (241.0, 129.0));
    for (guide, grouped) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut d = d.clone();
        let (l, n) = (d.layers[0].id, d.alloc_id());
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::new(130.0, 130.0), Point::new(160.0, 145.0)], false));
        let mut line = vectorcraft_doc::Node::path(n, path, vectorcraft_doc::Appearance::default_art());
        if let NodeKind::Path { guide: made, .. } = &mut line.kind {
            *made = guide;
        }
        if grouped {
            line = vectorcraft_doc::Node::group(d.alloc_id(), vec![std::sync::Arc::new(line)]);
        }
        let held = line.id;
        d.insert(Some(l), 1, line).unwrap();
        let (mut s, p) = (Selection::default(), paint());
        s.add(id);
        let alone = s.clone();
        s.add(held);
        let on = cx(&d, &s, &p);
        for change in ["deleted", "hidden", "locked"] {
            let name = format!("{change} during the drag, guide {guide}, grouped {grouped}");
            let mut t = SelectionTool::default();
            t.pointer(&on, &ev(PointerKind::Down, press.0, press.1));
            let (m, _) = dragged_with(&mut t, &on, press, by, Mods::default());
            assert!(moved_by(m, want), "{m:?}: before it was {name}");
            let mut changed = d.clone();
            match change {
                "deleted" => drop(changed.remove(n).unwrap()),
                "hidden" => changed.node_mut(n).unwrap().visible = false,
                _ => changed.node_mut(held).unwrap().locked = true,
            }
            // The group stays selected without what it held, but not once it is locked.
            let kept = if grouped && change != "locked" { &s } else { &alone };
            let after = ToolContext { interaction_doc: Some(&changed), interaction_base: Some((kept, 1)), ..cx(&changed, kept, &p) };
            let (m, _) = dragged_with(&mut t, &after, press, by, Mods::default());
            assert!(moved_by(m, by), "{m:?}: {name}");
        }
    }
}

/// Snap Moved Objects by Nearest Point: the path that the art lands on stops pulling once a command
/// deletes it during the drag. While the previews start from the same document, a preview's own changes
/// to it gather nothing again.
#[test]
fn a_target_deleted_during_a_move_from_inside_stops_pulling() {
    let (square, id) = doc_with_rect();
    let d = with_lines(square, &[((304.0, 403.0), (600.0, 560.0))]);
    let target = d.layers[0].children().unwrap().iter().map(|n| n.id).find(|n| *n != id).unwrap();
    let (mut s, p) = (Selection::default(), paint());
    s.add(id);
    let on = cx(&d, &s, &p);
    let (press, by, want) = ((130.0, 160.0), (102.0, 202.0), (104.0, 203.0));
    let mut t = SelectionTool::default();
    t.pointer(&on, &ev(PointerKind::Down, press.0, press.1));
    let mut gone = d.clone();
    gone.remove(target).unwrap();
    let (m, _) = dragged_with(&mut t, &on, press, by, Mods::default());
    assert!(moved_by(m, want), "{m:?}: before the command");
    let preview = ToolContext { revision: (0, 7), interaction_doc: Some(&d), interaction_base: Some((&s, 0)), ..cx(&gone, &s, &p) };
    let (m, _) = dragged_with(&mut t, &preview, press, by, Mods::default());
    assert!(moved_by(m, want), "{m:?}: the preview on show does not hold the target");
    let after = ToolContext { interaction_doc: Some(&gone), interaction_base: Some((&s, 8)), ..preview };
    let (m, _) = dragged_with(&mut t, &after, press, by, Mods::default());
    assert!(moved_by(m, by), "{m:?}: after the command");
}

/// #3716: a press a few pixels from an anchor grabs the object by that anchor, but the drag
/// threshold counts from where the pointer went down. A click that wobbles by a pixel selects
/// the object without moving it, instead of jumping the anchor onto the pointer.
#[test]
fn a_click_near_an_anchor_selects_without_moving() {
    let (d, id) = doc_with_rect();
    let (none, mut picked) = (Selection::default(), Selection::default());
    picked.add(id);
    let p = paint();
    let mut t = SelectionTool::default();
    // 5.7 px from the corner (200, 200): within reach of it, beyond the drag threshold.
    let a = t.pointer(&cx(&d, &none, &p), &ev(PointerKind::Down, 196.0, 196.0));
    assert!(a.iter().any(|a| matches!(a, Action::Exec(c, v) if c == "select.set" && v["ids"] == json!([id.0]))), "{a:?}");
    let a = t.pointer(&cx(&d, &picked, &p), &ev(PointerKind::Drag, 197.0, 196.0));
    assert!(a.is_empty(), "a 1 px wobble moves the object: {a:?}");
    let a = t.pointer(&cx(&d, &picked, &p), &ev(PointerKind::Up, 197.0, 196.0));
    assert!(!a.iter().any(|a| matches!(a, Action::Commit)), "{a:?}");
    // A drag past the threshold from the press still moves it by the corner (#812).
    let mut t = SelectionTool::default();
    t.pointer(&cx(&d, &none, &p), &ev(PointerKind::Down, 196.0, 196.0));
    let a = t.pointer(&cx(&d, &picked, &p), &ev(PointerKind::Drag, 230.0, 196.0));
    let Some(Action::Preview(_, v)) = a.get(1) else { panic!("{a:?}") };
    assert_eq!((v["matrix"][4].as_f64(), v["matrix"][5].as_f64()), (Some(30.0), Some(-4.0)), "the corner follows the pointer: {a:?}");
}

/// A corner-radius drag is a transform, so the sharp selection box hides while the radius changes.
#[test]
fn a_corner_drag_counts_as_transforming_once_it_moves() {
    use vectorcraft_doc::{Appearance, LiveShape, Node, NodeKind};
    let live = LiveShape::Rectangle {
        w: 100.0,
        h: 100.0,
        radii: [0.0; 4],
        kinds: Default::default(),
        radii_relative: false,
        xf: craft_geom::Affine::translate((100.0, 100.0)),
    };
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let id = d.alloc_id();
    let mut n = Node::path(id, live.to_path(), Appearance::default_art());
    if let NodeKind::Path { live: slot, .. } = &mut n.kind {
        *slot = Some(Box::new(live));
    }
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    assert!(!t.transforming());
    t.pointer(&cx, &ev(PointerKind::Down, 190.0, 191.0));
    assert!(!t.transforming(), "a press is still a click");
    t.pointer(&cx, &ev(PointerKind::Drag, 175.0, 176.0));
    assert!(t.transforming());
}

/// Escape during a corner widget drag cancels it, and the release after it commits nothing.
/// After an Alt-press on a widget, Escape drops the press, so its release cycles no corner kind.
#[test]
fn escape_cancels_a_corner_widget_drag() {
    use vectorcraft_doc::{Appearance, LiveShape, Node, NodeKind};
    let live = LiveShape::Rectangle {
        w: 100.0,
        h: 100.0,
        radii: [0.0; 4],
        kinds: Default::default(),
        radii_relative: false,
        xf: craft_geom::Affine::translate((100.0, 100.0)),
    };
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let id = d.alloc_id();
    let mut n = Node::path(id, live.to_path(), Appearance::default_art());
    if let NodeKind::Path { live: slot, .. } = &mut n.kind {
        *slot = Some(Box::new(live));
    }
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 190.0, 191.0)).is_empty());
    let a = t.pointer(&cx, &ev(PointerKind::Drag, 175.0, 176.0));
    assert_eq!(a.first(), Some(&Action::Begin("Corner Radius".into())), "{a:?}");
    assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel], "Escape cancels the drag");
    assert!(!t.busy() && !t.transforming());
    assert!(t.pointer(&cx, &ev(PointerKind::Drag, 170.0, 171.0)).is_empty(), "the drag is over");
    assert!(t.pointer(&cx, &ev(PointerKind::Up, 170.0, 171.0)).is_empty(), "the release commits nothing");
    let alt = Mods { alt: true, ..Default::default() };
    t.pointer(&cx, &ev(PointerKind::Down, 190.0, 191.0).with_mods(alt));
    assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
    assert!(t.pointer(&cx, &ev(PointerKind::Up, 190.0, 191.0).with_mods(alt)).is_empty(), "the Alt-click cycles no corner kind");
}

/// A type-on-path bracket drag is a transform, so the sharp selection box hides while the span moves.
#[test]
fn a_bracket_drag_counts_as_transforming_once_it_moves() {
    let (d, id) = crate::testutil::doc_with_path_type();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    assert!(!t.transforming());
    t.pointer(&cx, &ev(PointerKind::Down, 280.0, 290.0));
    assert!(!t.transforming(), "a press is still a click");
    t.pointer(&cx, &ev(PointerKind::Drag, 320.0, 290.0));
    assert!(t.transforming());
}

/// Escape during a drag of the brackets of type on a path cancels it, and the release after it
/// commits nothing.
#[test]
fn escape_cancels_a_bracket_drag() {
    let (d, id) = crate::testutil::doc_with_path_type();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 280.0, 290.0)).is_empty());
    let a = t.pointer(&cx, &ev(PointerKind::Drag, 320.0, 290.0));
    assert!(matches!(a.first(), Some(Action::Begin(_))), "{a:?}");
    assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel], "Escape cancels the drag");
    assert!(!t.busy() && !t.transforming());
    assert!(t.pointer(&cx, &ev(PointerKind::Drag, 330.0, 290.0)).is_empty(), "the drag is over");
    assert!(t.pointer(&cx, &ev(PointerKind::Up, 330.0, 290.0)).is_empty(), "the release commits nothing");
}

/// A bracket drag of type on a path reads where it is released, and a tool switch cancels it.
#[test]
fn a_bracket_drag_reads_its_release_and_a_tool_switch_cancels_it() {
    let (d, id) = crate::testutil::doc_with_path_type();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    check_widget_release_and_tool_switch(&cx, Point::new(280.0, 290.0), Point::new(320.0, 290.0), Point::new(340.0, 290.0));
}

/// A corner widget drag reads where it is released, and a tool switch cancels it.
#[test]
fn a_corner_widget_drag_reads_its_release_and_a_tool_switch_cancels_it() {
    let (d, id) = doc_with_live_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    check_widget_release_and_tool_switch(&cx, Point::new(190.0, 191.0), Point::new(175.0, 176.0), Point::new(165.0, 166.0));
}

/// #812: with Smart Guides on, hovering near an object's centre or an anchor labels it, and a
/// press there grabs the object by that point.
#[test]
fn hovering_labels_the_centre_and_anchors_and_a_press_grabs_by_them() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let label = |t: &SelectionTool| {
        t.overlays(&cx).iter().find_map(|o| match o {
            Overlay::Label { p, text, .. } => Some((*p, text.clone())),
            _ => None,
        })
    };
    let mut t = SelectionTool::default();
    t.pointer(&cx, &ev(PointerKind::Move, 152.0, 151.0));
    assert_eq!(label(&t), Some((Point::new(150.0, 150.0), "center".to_string())));
    t.pointer(&cx, &ev(PointerKind::Move, 102.0, 101.0));
    assert_eq!(label(&t), Some((Point::new(100.0, 100.0), "anchor".to_string())));
    t.pointer(&cx, &ev(PointerKind::Move, 130.0, 170.0));
    assert_eq!(label(&t), None, "away from both");
    // Grabbed by its centre, the object's centre follows the pointer.
    t.pointer(&cx, &ev(PointerKind::Move, 152.0, 151.0));
    t.pointer(&cx, &ev(PointerKind::Down, 152.0, 151.0));
    let a = t.pointer(&cx, &ev(PointerKind::Drag, 250.0, 250.0));
    assert!(a.iter().any(|a| matches!(a, Action::Preview(_, v) if v["matrix"][4] == 100.0 && v["matrix"][5] == 100.0)), "{a:?}");
    // With Smart Guides off, nothing is labelled.
    let off = ToolContext { smart_guides: false, ..cx };
    let mut t = SelectionTool::default();
    t.pointer(&off, &ev(PointerKind::Move, 152.0, 151.0));
    assert!(!t.overlays(&off).iter().any(|o| matches!(o, Overlay::Label { .. })));
}

/// A nearby guide anchor takes precedence over the display-only unfilled-center label.
#[test]
fn nearby_guide_anchor_label_precedes_unfilled_center_label() {
    let (mut d, _) = doc_with_live_rect();
    let layer = d.layers[0].id;
    let anchor = Point::new(150.0, 150.0);
    let id = d.alloc_id();
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[anchor], false));
    d.insert(Some(layer), 1, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();

    let selection = Selection::default();
    let p = paint();
    let cx = cx(&d, &selection, &p);
    let mut tool = SelectionTool::default();
    tool.pointer(&cx, &ev(PointerKind::Move, anchor.x, anchor.y));

    assert!(tool.overlays(&cx).iter().any(|overlay| matches!(overlay, Overlay::Label { p, text, .. } if *p == anchor && text == "anchor")));
    assert!(!tool.overlays(&cx).iter().any(|overlay| matches!(overlay, Overlay::Label { text, .. } if text == "center")));
}

/// An unselected unfilled path shows its center guide without making the rest of its interior a
/// press target.
#[test]
fn hovering_labels_an_unselected_unfilled_shapes_center_without_selecting_it() {
    let (d, _) = doc_with_live_rect();
    let selection = Selection::default();
    let p = paint();
    let cx = cx(&d, &selection, &p);
    let center = Point::new(150.0, 150.0);
    let mut tool = SelectionTool::default();

    tool.pointer(&cx, &ev(PointerKind::Move, center.x, center.y));
    assert!(
        tool.overlays(&cx).iter().any(|overlay| matches!(overlay, Overlay::Label { p, text, .. } if *p == center && text == "center")),
        "the unfilled path's center should be identified"
    );
    assert!(!tool.overlays(&cx).iter().any(|overlay| matches!(overlay, Overlay::SelectionMarquee { .. })), "hovering only identifies the center");

    let inside = Point::new(125.0, 175.0);
    let press = tool.pointer(&cx, &ev(PointerKind::Down, inside.x, inside.y));
    assert!(press.is_empty(), "the interior away from the center is not a selection hit: {press:?}");
    tool.pointer(&cx, &ev(PointerKind::Drag, inside.x + 10.0, inside.y + 10.0));
    assert!(matches!(tool.overlays(&cx).first(), Some(Overlay::SelectionMarquee { .. })), "the ordinary marquee still starts");
}

/// #13042: with nothing selected, a press on the center point of an unfilled shape that shows it
/// selects the shape, and a drag moves it by that point.
#[test]
fn a_press_on_an_unselected_unfilled_shapes_center_point_selects_and_drags_it() {
    let (d, id) = doc_with_live_rect();
    let selection = Selection::default();
    let p = paint();
    let c = cx(&d, &selection, &p);
    let mut t = SelectionTool::default();
    let down = t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0));
    assert_eq!(down, vec![Action::Exec("select.set".into(), json!({ "ids": [id.0] }))]);

    let mut picked = Selection::default();
    picked.add(id);
    let c = cx(&d, &picked, &p);
    let drag = t.pointer(&c, &ev(PointerKind::Drag, 190.0, 170.0));
    assert!(!t.overlays(&c).iter().any(|o| matches!(o, Overlay::SelectionMarquee { .. })), "no marquee starts");
    assert!(drag.iter().any(|a| matches!(a, Action::Preview(_, v) if v["matrix"][4] == 40.0 && v["matrix"][5] == 20.0)), "{drag:?}");
}

/// #13042: a shape whose center point is turned off (Attributes › Don't Show Center) keeps the
/// marquee at its center, as do a Shift press, a press beyond the center point's reach and a press
/// by path only or in Outline view.
#[test]
fn a_shape_without_a_shown_center_keeps_the_marquee_at_its_center() {
    let (mut d, id) = doc_with_live_rect();
    let selection = Selection::default();
    let p = paint();
    let marquee = |d: &vectorcraft_doc::Document, at: Point, mods: Mods| {
        let c = cx(d, &selection, &p);
        let mut t = SelectionTool::default();
        let down = t.pointer(&c, &PointerEvent { mods, ..ev(PointerKind::Down, at.x, at.y) });
        t.pointer(&c, &PointerEvent { mods, ..ev(PointerKind::Drag, at.x + 10.0, at.y + 10.0) });
        down.is_empty() && matches!(t.overlays(&c).first(), Some(Overlay::SelectionMarquee { .. }))
    };
    let center = Point::new(150.0, 150.0);
    assert!(marquee(&d, center, Mods { shift: true, ..Mods::default() }), "Shift extends the marquee");
    let c = cx(&d, &selection, &p);
    assert!(marquee(&d, Point::new(150.0 + 2.0 * c.point_tol(), 150.0), Mods::default()), "beyond the point's reach");
    for c in [ToolContext { path_only: true, ..cx(&d, &selection, &p) }, ToolContext { outline: true, ..cx(&d, &selection, &p) }] {
        let mut t = SelectionTool::default();
        assert!(t.pointer(&c, &ev(PointerKind::Down, center.x, center.y)).is_empty(), "by path only or in Outline view");
    }
    d.node_mut(id).unwrap().edit_attrs(|a| a.show_center = Some(false));
    assert!(marquee(&d, center, Mods::default()), "no center point is shown");
}

/// #13042: an unselected unfilled shape is labeled, and pressed, at the center point it shows (the
/// point a live triangle was drawn about), not at the middle of its bounding box.
#[test]
fn an_unselected_triangles_center_point_is_labeled_and_pressed_where_it_is_drawn() {
    use vectorcraft_doc::{Appearance, LiveShape, Node, NodeKind};
    let shape = LiveShape::Polygon {
        radius: 60.0,
        sides: 3,
        xf: craft_geom::Affine::translate((200.0, 200.0)),
        radii: vec![],
        kinds: vec![],
        radii_relative: false,
    };
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let (layer, id) = (d.layers[0].id, d.alloc_id());
    let mut n = Node::path(id, shape.to_path(), Appearance::default());
    if let NodeKind::Path { live: slot, .. } = &mut n.kind {
        *slot = Some(Box::new(shape));
    }
    d.insert(Some(layer), 0, n).unwrap();
    let selection = Selection::default();
    let p = paint();
    let c = cx(&d, &selection, &p);
    let drawn = Point::new(200.0, 200.0);
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Move, drawn.x, drawn.y + 1.0));
    assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { p, text, .. } if *p == drawn && text == "center")), "{:?}", t.overlays(&c));
    let mut t = SelectionTool::default();
    assert_eq!(t.pointer(&c, &ev(PointerKind::Down, drawn.x, drawn.y)), vec![Action::Exec("select.set".into(), json!({ "ids": [id.0] }))]);
    let mut t = SelectionTool::default();
    assert!(t.pointer(&c, &ev(PointerKind::Down, 200.0, 185.0)).is_empty(), "the bounding box's middle is not the center point");
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Move, 200.0, 185.0));
    assert!(!t.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "center")), "{:?}", t.overlays(&c));
}

/// #13042: an unfilled shape above, without a center point of its own there, leaves the press to
/// the center point of the shape below it.
#[test]
fn an_unfilled_shape_above_leaves_the_press_to_the_center_point_below() {
    let (mut d, id) = doc_with_live_rect();
    let layer = d.layers[0].id;
    let above = d.alloc_id();
    let frame = vectorcraft_doc::Node::path(
        above,
        craft_geom::shapes::rectangle(Rect::new(50.0, 50.0, 300.0, 300.0)),
        vectorcraft_doc::Appearance::default(),
    );
    d.insert(Some(layer), 1, frame).unwrap();
    let selection = Selection::default();
    let p = paint();
    let c = cx(&d, &selection, &p);
    let mut t = SelectionTool::default();
    assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0)), vec![Action::Exec("select.set".into(), json!({ "ids": [id.0] }))]);
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Move, 151.0, 150.0));
    let center = Point::new(150.0, 150.0);
    assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { p, text, .. } if *p == center && text == "center")), "{:?}", t.overlays(&c));
}

/// #13042: Smart Guides label the center point a press would take (within the press tolerance)
/// before an upper shape's center point that is only within the wider hover reach.
#[test]
fn hovering_labels_the_pressable_center_below_another_unfilled_shape() {
    use vectorcraft_doc::{Appearance, LiveShape, Node};

    let (mut d, lower) = doc_with_live_rect();
    let selection = Selection::default();
    let p = paint();
    let c = cx(&d, &selection, &p);
    let offset = (c.point_tol() + c.tol(HOVER_REACH)) / 2.0;
    let center = Point::new(150.0, 150.0);
    let shape = LiveShape::Rectangle {
        w: 100.0,
        h: 100.0,
        radii: [0.0; 4],
        kinds: Default::default(),
        radii_relative: false,
        xf: craft_geom::Affine::translate((center.x - 50.0 + offset, center.y - 50.0)),
    };
    let layer = d.layers[0].id;
    let upper = d.alloc_id();
    let mut node = Node::path(upper, shape.to_path(), Appearance::default());
    if let NodeKind::Path { live: slot, .. } = &mut node.kind {
        *slot = Some(Box::new(shape));
    }
    d.insert(Some(layer), 1, node).unwrap();

    let c = cx(&d, &selection, &p);
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Move, center.x, center.y));
    assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { p, text, .. } if *p == center && text == "center")), "{:?}", t.overlays(&c));
    assert_eq!(t.pointer(&c, &ev(PointerKind::Down, center.x, center.y)), vec![Action::Exec("select.set".into(), json!({ "ids": [lower.0] }))]);
}

/// [`doc_with_rect`] (100, 100)–(200, 200), selected, and a second rectangle `other`.
fn two_rects(other: Rect) -> (vectorcraft_doc::Document, NodeId, NodeId) {
    let (mut d, a) = doc_with_rect();
    let l = d.layers[0].id;
    let b = d.alloc_id();
    let path = craft_geom::shapes::rectangle(other);
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(b, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    (d, a, b)
}

fn alt(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
    ev(kind, x, y).with_mods(Mods { alt: true, ..Mods::default() })
}

/// A Distance Guides measured line: its ends and its label.
type DistanceLine = (Point, Point, String);

/// The Distance Guides overlays: each measured line, and the dashed lines out to it, in order.
fn distances(t: &SelectionTool, cx: &ToolContext) -> (Vec<DistanceLine>, Vec<(Point, Point)>) {
    let o = t.overlays(cx);
    let lines = o.iter().filter_map(|o| if let Overlay::Distance { a, b, text, .. } = o { Some((*a, *b, text.clone())) } else { None });
    let dashed = o.iter().filter_map(|o| if let Overlay::Line { a, b, dashed: true, .. } = o { Some((*a, *b)) } else { None });
    (lines.collect(), dashed.collect())
}

fn line(a: (f64, f64), b: (f64, f64), text: &str) -> DistanceLine {
    (Point::new(a.0, a.1), Point::new(b.0, b.1), text.to_string())
}

/// Alt held over an object beside the selection shows the horizontal gap between their
/// facing edges across the middle of where they overlap, and the vertical offsets of their
/// top and bottom edges across the selection's middle, with dashed lines out to the other
/// object's edges (helpx: Use Distance Guides for accurate placement).
#[test]
fn alt_over_an_object_beside_the_selection_measures_the_gap_and_the_edges() {
    let (d, a, _) = two_rects(Rect::new(300.0, 120.0, 400.0, 180.0));
    let s = Selection { objects: vec![a], ..Default::default() };
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    t.pointer(&cx, &alt(PointerKind::Move, 350.0, 150.0));
    let (lines, dashed) = distances(&t, &cx);
    assert_eq!(
        lines,
        vec![
            line((200.0, 150.0), (300.0, 150.0), "100.00 pt"),
            line((150.0, 100.0), (150.0, 120.0), "20.00 pt"),
            line((150.0, 200.0), (150.0, 180.0), "20.00 pt"),
        ]
    );
    let p = Point::new;
    assert_eq!(dashed, vec![(p(300.0, 120.0), p(150.0, 120.0)), (p(300.0, 180.0), p(150.0, 180.0))]);
    assert!(t.overlays(&cx).iter().all(|o| !matches!(o, Overlay::Distance { color, .. } if *color != cx.smart_guide_color)));
}

/// Below the selection: the vertical gap, and the left and right edges' offsets.
#[test]
fn alt_over_an_object_below_the_selection_measures_the_vertical_gap() {
    let (d, a, _) = two_rects(Rect::new(120.0, 300.0, 180.0, 400.0));
    let s = Selection { objects: vec![a], ..Default::default() };
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    t.pointer(&cx, &alt(PointerKind::Move, 150.0, 350.0));
    let (lines, dashed) = distances(&t, &cx);
    assert_eq!(
        lines,
        vec![
            line((100.0, 150.0), (120.0, 150.0), "20.00 pt"),
            line((200.0, 150.0), (180.0, 150.0), "20.00 pt"),
            line((150.0, 200.0), (150.0, 300.0), "100.00 pt"),
        ]
    );
    assert_eq!(dashed.len(), 2, "out to the left and right edges of the object below");
}

/// Alt held over an empty part of the artboard: the selection's distance from the artboard's
/// left, right, top and bottom edges, in the General unit.
#[test]
fn alt_over_the_artboard_measures_to_its_four_edges_in_the_general_unit() {
    let (d, a, _) = two_rects(Rect::new(300.0, 120.0, 400.0, 180.0));
    let s = Selection { objects: vec![a], ..Default::default() };
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    t.pointer(&cx, &alt(PointerKind::Move, 50.0, 450.0));
    let (lines, dashed) = distances(&t, &cx);
    assert_eq!(
        lines,
        vec![
            line((100.0, 150.0), (0.0, 150.0), "100.00 pt"),
            line((200.0, 150.0), (500.0, 150.0), "300.00 pt"),
            line((150.0, 100.0), (150.0, 0.0), "100.00 pt"),
            line((150.0, 200.0), (150.0, 500.0), "300.00 pt"),
        ]
    );
    assert!(dashed.is_empty());
    let mm = ToolContext { unit: vectorcraft_doc::Unit::Millimeters, ..cx };
    t.pointer(&mm, &alt(PointerKind::Move, 50.0, 450.0));
    let texts: Vec<String> = distances(&t, &mm).0.into_iter().map(|l| l.2).collect();
    assert_eq!(texts, ["35.28 mm", "105.83 mm", "35.28 mm", "105.83 mm"]);
    // Off the artboard, over nothing: no distances.
    t.pointer(&cx, &alt(PointerKind::Move, 600.0, 600.0));
    assert!(distances(&t, &cx).0.is_empty());
}

/// No Distance Guides without Alt, with nothing selected, over the selection itself, with
/// Smart Guides or Invoke Distance Guides off, or once Alt is let go.
#[test]
fn distance_guides_need_alt_a_selection_and_smart_guides() {
    let (d, a, _) = two_rects(Rect::new(300.0, 120.0, 400.0, 180.0));
    let s = Selection { objects: vec![a], ..Default::default() };
    let none = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let shown = |cx: &ToolContext, e: PointerEvent| {
        let mut t = SelectionTool::default();
        t.pointer(cx, &e);
        !distances(&t, cx).0.is_empty()
    };
    assert!(shown(&cx, alt(PointerKind::Move, 350.0, 150.0)));
    assert!(!shown(&cx, ev(PointerKind::Move, 350.0, 150.0)), "without Alt");
    assert!(!shown(&cx, ev(PointerKind::Move, 50.0, 450.0)), "without Alt, over the artboard");
    assert!(!shown(&crate::testutil::cx(&d, &none, &p), alt(PointerKind::Move, 350.0, 150.0)), "nothing selected");
    assert!(!shown(&cx, alt(PointerKind::Move, 150.0, 150.0)), "over the selection");
    assert!(
        !shown(&ToolContext { smart_guides: false, ..crate::testutil::cx(&d, &s, &p) }, alt(PointerKind::Move, 350.0, 150.0)),
        "View › Smart Guides off"
    );
    assert!(
        !shown(&ToolContext { distance_guides: false, ..crate::testutil::cx(&d, &s, &p) }, alt(PointerKind::Move, 350.0, 150.0)),
        "the preference off"
    );
    // Letting Alt go (the canvas sends a hover with the new modifiers) takes them away.
    let mut t = SelectionTool::default();
    t.pointer(&cx, &alt(PointerKind::Move, 350.0, 150.0));
    t.pointer(&cx, &ev(PointerKind::Move, 350.0, 150.0));
    assert!(distances(&t, &cx).0.is_empty());
    // So does the hover ending (the pointer leaving the canvas) with Alt still held.
    t.pointer(&cx, &alt(PointerKind::Move, 350.0, 150.0));
    assert!(!distances(&t, &cx).0.is_empty());
    assert!(t.wants_rehover(), "an Alt hover is hovered again when what lies under it changes");
    t.hover_ended(&cx);
    assert!(distances(&t, &cx).0.is_empty());
    assert!(!t.wants_rehover());
    t.pointer(&cx, &ev(PointerKind::Move, 350.0, 150.0));
    assert!(!t.wants_rehover(), "nor without Alt");
    // A press ends them too.
    t.pointer(&cx, &alt(PointerKind::Move, 350.0, 150.0));
    t.pointer(&cx, &alt(PointerKind::Down, 350.0, 150.0));
    assert!(distances(&t, &cx).0.is_empty());
}

#[test]
fn click_selects_object() {
    let (d, id) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    let a = t.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0));
    assert_eq!(a, vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))]);
    assert!(t.pointer(&cx, &ev(PointerKind::Up, 150.0, 150.0)).is_empty());
}

/// #414: a press on a ruler guide picks it over the art, and drags it.
#[test]
fn a_press_on_a_ruler_guide_picks_it_over_the_art() {
    let (mut d, _) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(false, 150.0));
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    assert_eq!(t.cursor(&cx, Point::new(160.0, 151.0), Mods::default()), Cursor::ResizeV);
    let a = t.pointer(&cx, &ev(PointerKind::Down, 160.0, 151.0));
    assert_eq!(a, vec![Action::Exec("guide.select".into(), json!({"indexes": [0]}))]);
    assert!(t.busy());
    let a = t.pointer(&cx, &ev(PointerKind::Drag, 160.0, 171.0));
    assert_eq!(a[1], Action::Preview("guide.move".into(), json!({"dx": 0.0, "dy": 20.0, "copy": false})));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 160.0, 171.0)), vec![Action::Commit]);
    assert!(!t.busy());
    // A double-click there doesn't go through to the art.
    assert!(t.pointer(&cx, &ev(PointerKind::DoubleClick, 160.0, 150.0)).is_empty());
}

/// A Cmd/Ctrl+Shift double-click releases the ruler guide or the guide path under the pointer;
/// without both keys, or while guides are hidden or locked, nothing is released.
#[test]
fn a_cmd_shift_double_click_releases_the_guide_under_the_pointer() {
    let (mut d, id) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(false, 300.0));
    let Some(vectorcraft_doc::NodeKind::Path { guide, .. }) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("the rectangle is a path") };
    *guide = true;
    let s = Selection::default();
    let p = paint();
    let both = Mods { cmd: true, shift: true, ..Mods::default() };
    let dbl = |c: &ToolContext, x: f64, y: f64, m: Mods| SelectionTool::default().pointer(c, &ev(PointerKind::DoubleClick, x, y).with_mods(m));
    let releases = |a: &[Action]| a.iter().any(|a| matches!(a, Action::Exec(c, _) if c == "view.guides.release"));
    let c = cx(&d, &s, &p);
    assert_eq!(dbl(&c, 350.0, 301.0, both), vec![Action::Exec("view.guides.release".into(), json!({"index": 0}))]);
    assert_eq!(dbl(&c, 200.0, 150.0, both), vec![Action::Exec("view.guides.release".into(), json!({"ids": [id.0]}))]);
    assert!(dbl(&c, 350.0, 301.0, Mods::default()).is_empty(), "a plain double-click on a ruler guide");
    for m in [Mods { cmd: true, ..Mods::default() }, Mods { shift: true, ..Mods::default() }, Mods::default()] {
        assert!(!releases(&dbl(&c, 200.0, 150.0, m)), "{m:?}");
    }
    let locked = ToolContext { guides_pickable: false, ..cx(&d, &s, &p) };
    assert!(!releases(&dbl(&locked, 350.0, 301.0, both)));
    assert!(!releases(&dbl(&locked, 200.0, 150.0, both)));
    // A double-click on art that is not a guide does not release it.
    let (plain, _) = doc_with_rect();
    assert!(!releases(&dbl(&cx(&plain, &s, &p), 200.0, 150.0, both)));
}

/// Just outside each corner of the box the rotate cursor bows toward that corner, its arc
/// opening toward the box: at the top right it opens to the bottom left.
#[test]
fn the_rotate_cursor_wraps_the_corner_it_is_at() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let t = SelectionTool::default();
    // The box runs from (100, 100) to (200, 200); 10 pt out from each corner, diagonally.
    for ((x, y), octant) in [((93.0, 93.0), 7), ((207.0, 93.0), 1), ((207.0, 207.0), 3), ((93.0, 207.0), 5)] {
        assert_eq!(t.cursor(&cx, Point::new(x, y), Mods::default()), Cursor::RotateToward(octant), "at ({x}, {y})");
    }
    assert_eq!(Cursor::rotate_about(Point::new(1.0, 1.0), Point::new(1.0, 1.0)), Cursor::Rotate, "on the centre");
    assert_eq!(Cursor::rotate_about(Point::ORIGIN, Point::new(0.0, -5.0)), Cursor::RotateToward(0), "straight up");
}

#[test]
fn a_rotated_large_selection_keeps_handles_outside_its_axis_aligned_bounds() {
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Node};

    let mut d = vectorcraft_doc::Document::new(4000.0, 500.0);
    let layer = d.layers[0].id;
    let mut ids = vec![];
    for i in 0..129 {
        let id = d.alloc_id();
        let x = 100.0 + i as f64 * 25.0;
        let mut node = Node::path(id, shapes::rectangle(Rect::new(x, 100.0, x + 20.0, 120.0)), Appearance::default_art());
        node.bbox_angle = 45.0;
        d.insert(Some(layer), usize::MAX, node).unwrap();
        ids.push(id);
    }
    let mut selection = Selection::default();
    selection.set(ids);
    let paint = paint();
    let cx = cx(&d, &selection, &paint);
    let bx = selection_box(&cx).unwrap();
    let bounds = selection_bounds(&cx).unwrap().inflate(cx.tol(32.0), cx.tol(32.0));
    let p = [Point::new(bx.rect.x0, bx.rect.y0), Point::new(bx.rect.x1, bx.rect.y0), Point::new(bx.rect.x1, bx.rect.y1)]
        .into_iter()
        .map(|q| bx.to_doc() * q)
        .find(|q| !bounds.contains(*q))
        .unwrap();
    assert!(matches!(box_hit(&cx, &bx, p), Some(BoxHit::Handle(_))));
    assert_ne!(SelectionTool::default().cursor(&cx, p, Mods::default()), Cursor::Arrow);
}

#[test]
fn a_large_selection_keeps_a_pie_widget_just_outside_the_art() {
    use craft_geom::{Affine, shapes};
    use vectorcraft_doc::{Appearance, LiveShape, Node, NodeKind};

    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let layer = d.layers[0].id;
    let live = LiveShape::Ellipse { w: 200.0, h: 100.0, pie: (0.0, 360.0), xf: Affine::translate((100.0, 100.0)), anchors: 4 };
    let id = d.alloc_id();
    let mut ellipse = Node::path(id, live.to_path(), Appearance::default_art());
    if let NodeKind::Path { live: slot, .. } = &mut ellipse.kind {
        *slot = Some(Box::new(live));
    }
    d.insert(Some(layer), 0, ellipse).unwrap();
    let mut ids = vec![id];
    for _ in 0..128 {
        let id = d.alloc_id();
        d.insert(Some(layer), usize::MAX, Node::path(id, shapes::rectangle(Rect::new(120.0, 120.0, 140.0, 140.0)), Appearance::default_art()))
            .unwrap();
        ids.push(id);
    }
    let mut selection = Selection::default();
    selection.set(ids);
    let paint = paint();
    let cx = cx(&d, &selection, &paint);
    assert_eq!(SelectionTool::default().cursor(&cx, Point::new(312.0, 150.0), Mods::default()), Cursor::ArrowHollow);
}

#[test]
fn turned_cursors_step_with_the_view() {
    assert_eq!(Cursor::ResizeH.turned(90.0), Cursor::ResizeV);
    assert_eq!(Cursor::ResizeNeSw.turned(45.0), Cursor::ResizeH);
    assert_eq!(Cursor::ResizeH.turned(45.0), Cursor::ResizeNwSe);
    assert_eq!(Cursor::ResizeNwSe.turned(-135.0), Cursor::ResizeV);
    assert_eq!(Cursor::RotateToward(0).turned(90.0), Cursor::RotateToward(2));
    assert_eq!(Cursor::RotateToward(1).turned(-45.0), Cursor::RotateToward(0));
    assert_eq!(Cursor::RotateToward(7).turned(180.0), Cursor::RotateToward(3));
    assert_eq!(Cursor::ResizeV.turned(20.0), Cursor::ResizeV, "under 22.5° it stays");
    assert_eq!(Cursor::Pen.turned(90.0), Cursor::Pen);
    assert_eq!(Cursor::Rotate.turned(90.0), Cursor::Rotate);
    assert_eq!(Cursor::ResizeH.turned(f64::NAN), Cursor::ResizeH);
    // `rotate_about_in_view` turns the pointer's direction by the view before it rounds: a
    // pointer 15° clockwise from straight up, in a view turned 15°, shows 30° from straight up
    // on screen, which rounds to the top right. `turned` rounds the 15° view to 0°.
    let (sn, cs) = 15f64.to_radians().sin_cos();
    let q = Point::new(sn, -cs);
    assert_eq!(Cursor::rotate_about_in_view(Point::ORIGIN, q, 15.0), Cursor::RotateToward(1));
    assert_eq!(Cursor::rotate_about(Point::ORIGIN, q).turned(15.0), Cursor::RotateToward(0));
    assert_eq!(Cursor::rotate_about_in_view(Point::ORIGIN, q, 0.0), Cursor::rotate_about(Point::ORIGIN, q));
    assert_eq!(Cursor::rotate_about_in_view(Point::ORIGIN, Point::new(0.0, -5.0), 90.0), Cursor::RotateToward(2));
    assert_eq!(Cursor::rotate_about_in_view(Point::ORIGIN, Point::new(0.0, -5.0), f64::NAN), Cursor::RotateToward(0));
    assert_eq!(Cursor::rotate_about_in_view(Point::ORIGIN, Point::ORIGIN, 90.0), Cursor::Rotate, "on the center");
}

/// #4980: with anchors selected on their own (the end anchor of a path the Pen is drawing, when
/// Cmd/Ctrl lends the Selection tool) the canvas shows no bounding box, so its handles neither
/// offer a resize pointer nor scale on a press: the press takes the path, as away from the box.
#[test]
fn hidden_box_handles_take_no_press_while_anchors_are_selected() {
    let (d, id) = doc_with_rect();
    let p = paint();
    let top_middle = Point::new(150.0, 100.0);
    let mut s = Selection::default();
    s.add(id);
    let mut t = SelectionTool::default();
    assert_eq!(t.cursor(&cx(&d, &s, &p), top_middle, Mods::default()), Cursor::ResizeV, "the shown box's handle");
    assert_eq!(t.pointer(&cx(&d, &s, &p), &ev(PointerKind::Down, 150.0, 100.0)), vec![Action::Begin("Scale".into())]);
    s.anchors.entry(id).or_default().insert((0, 1));
    let c = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    assert_eq!(t.cursor(&c, top_middle, Mods::default()), Cursor::SelectionMove);
    let down = t.pointer(&c, &ev(PointerKind::Down, 150.0, 100.0));
    assert!(!down.contains(&Action::Begin("Scale".into())), "{down:?}");
    assert!(!crate::select::bbox_handle_at(&c, top_middle));
}

/// In a rotated view the resize and rotate cursors turn with the view.
#[test]
fn box_cursors_turn_with_the_view() {
    let (mut d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(false, 300.0));
    let mut c = cx(&d, &s, &p);
    c.screen = turned_view(90.0);
    assert!((c.view_angle() - 90.0).abs() < 1e-9);
    let t = SelectionTool::default();
    // The box runs from (100, 100) to (200, 200). Its right side shows at the bottom, and its
    // top shows on the right.
    assert_eq!(t.cursor(&c, Point::new(200.0, 150.0), Mods::default()), Cursor::ResizeV, "right-middle");
    assert_eq!(t.cursor(&c, Point::new(150.0, 100.0), Mods::default()), Cursor::ResizeH, "top-middle");
    assert_eq!(t.cursor(&c, Point::new(207.0, 93.0), Mods::default()), Cursor::RotateToward(3), "out from the top right");
    // While a rotate drags, the cursor turns with the view too: straight up the page shows to
    // the right.
    let mut r = SelectionTool::default();
    assert_eq!(r.pointer(&c, &ev(PointerKind::Down, 207.0, 93.0)), vec![Action::Begin("Rotate".into())]);
    assert_eq!(r.cursor(&c, Point::new(150.0, 80.0), Mods::default()), Cursor::RotateToward(2), "rotating");
    // A horizontal ruler guide shows upright and moves left and right on screen.
    assert_eq!(t.cursor(&c, Point::new(400.0, 300.0), Mods::default()), Cursor::ResizeH, "guide");
    // A box turned 20° in a view turned 25° shows 5° off level: the right handle shows the
    // left-right arrow.
    let (center, a) = (Point::new(150.0, 150.0), 20f64.to_radians());
    let turn = Affine::translate(center.to_vec2()) * Affine::rotate(-a) * Affine::translate(-center.to_vec2());
    d.node_mut(id).unwrap().transform(turn, false);
    let mut c = cx(&d, &s, &p);
    c.screen = turned_view(25.0);
    let right = Point::new(150.0 + 50.0 * a.cos(), 150.0 - 50.0 * a.sin());
    assert_eq!(t.cursor(&c, right, Mods::default()), Cursor::ResizeH, "20° box, 25° view");
}

#[test]
fn drag_moves_with_single_undo() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0)).is_empty());
    assert!(!t.moving(), "a press is not a move yet");
    let a = t.pointer(&cx, &ev(PointerKind::Drag, 160.0, 150.0));
    assert_eq!(a[0], Action::Begin("Move".into()));
    assert!(t.moving());
    assert!(matches!(&a[1], Action::Preview(c, v) if c == "object.transform" && v["matrix"][4] == 10.0));
    let a = t.pointer(&cx, &ev(PointerKind::Up, 160.0, 150.0));
    assert_eq!(a, vec![Action::Commit]);
}

/// Escape during a move, or an Alt-drag copy, cancels it: the release after it commits nothing,
/// and the next drag is a new one. Escape with nothing to cancel sends nothing.
#[test]
fn escape_cancels_a_move_or_an_alt_drag_copy() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    for (what, m) in [("move", Mods::default()), ("copy", Mods { alt: true, ..Default::default() })] {
        let mut t = SelectionTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0).with_mods(m));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 160.0, 150.0).with_mods(m));
        assert!(matches!(&a[1], Action::Preview(_, v) if v["copy"] == m.alt), "{what}: {a:?}");
        // A move or a copy, which the canvas can show the bounding box for.
        assert!(t.transforming() && t.moving() && !t.resizing(), "{what}");
        assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel], "{what}: Escape cancels the drag");
        assert!(!t.busy() && !t.transforming() && !t.moving(), "{what}");
        assert!(t.overlays(&cx).iter().all(|o| !matches!(o, Overlay::Measure { .. })), "{what}: no readout stays");
        assert!(t.pointer(&cx, &ev(PointerKind::Drag, 170.0, 150.0).with_mods(m)).is_empty(), "{what}: the drag is over");
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 170.0, 150.0).with_mods(m)).is_empty(), "{what}: the release commits nothing");
        assert!(t.key(&cx, ToolKey::Escape, Mods::default()).is_empty(), "{what}: nothing to cancel");
    }
}

/// #1534: with Smart Guides on (the default), the point a selection is dragged by still snaps
/// to a ruler guide within the Snapping Tolerance; not with Snap to Point off.
#[test]
fn a_move_snaps_the_grabbed_point_to_a_ruler_guide_with_smart_guides_on() {
    let (mut d, id) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 173.4));
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let dx = |c: &ToolContext, to: f64| {
        let mut t = SelectionTool::default();
        t.pointer(c, &ev(PointerKind::Down, 150.0, 150.0));
        let a = t.pointer(c, &ev(PointerKind::Drag, to, 150.0));
        let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
        v["matrix"][4].as_f64().unwrap()
    };
    let c = cx(&d, &s, &p);
    assert!(c.smart_guides && c.snap_to_point);
    assert!((dx(&c, 172.0) - 23.4).abs() < 1e-9, "onto the guide");
    assert_eq!(dx(&c, 165.0), 15.0, "out of reach");
    assert_eq!(dx(&ToolContext { snap_to_point: false, ..cx(&d, &s, &p) }, 172.0), 22.0);
}

/// A drag of the Selection tool to (172, 150) with `m` held: how far the move goes across, and
/// whether it shows any snapping guide.
fn moved_across(t: &mut SelectionTool, c: &ToolContext, m: Mods) -> (f64, bool) {
    let a = t.pointer(c, &ev(PointerKind::Drag, 172.0, 150.0).with_mods(m));
    let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
    (v["matrix"][4].as_f64().unwrap(), !t.guides.is_empty())
}

/// #1745: Cmd/Ctrl pressed during a move suspends snapping while it is down. The grabbed point
/// passes the ruler guide by, lands on it again once Cmd/Ctrl is let go, and passes it by again
/// when Cmd/Ctrl is pressed once more.
#[test]
fn cmd_pressed_during_a_move_suspends_snapping() {
    let (mut d, id) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 173.4));
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = cx(&d, &s, &p);
    let cmd = Mods { cmd: true, ..Mods::default() };
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0));
    assert_eq!(moved_across(&mut t, &c, cmd), (22.0, false));
    let (x, guided) = moved_across(&mut t, &c, Mods::default());
    assert!((x - 23.4).abs() < 1e-9 && guided, "onto the guide: {x}");
    assert_eq!(moved_across(&mut t, &c, cmd), (22.0, false));
}

/// #1745: a Cmd/Ctrl already down at the press does not suspend snapping: neither one held for
/// the press itself nor one that lent the tool for the gesture (`lentByCmd`), whose press comes
/// without it. Once that Cmd/Ctrl is let go, pressing it again suspends snapping.
#[test]
fn cmd_held_since_the_press_keeps_a_move_snapping() {
    let (mut d, id) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 173.4));
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = cx(&d, &s, &p);
    let cmd = Mods { cmd: true, ..Mods::default() };
    for lent in [false, true] {
        let mut t = SelectionTool::default();
        let press = if lent {
            t.set_option("lentByCmd", &json!(true));
            Mods::default()
        } else {
            cmd
        };
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0).with_mods(press));
        let (x, guided) = moved_across(&mut t, &c, cmd);
        assert!((x - 23.4).abs() < 1e-9 && guided, "lent: {lent}: onto the guide: {x}");
        moved_across(&mut t, &c, Mods::default());
        assert_eq!(moved_across(&mut t, &c, cmd), (22.0, false), "lent: {lent}");
    }
}

/// #4312: a Shift move keeps to its line while its edges and centre land on a ruler guide, as a
/// move without Shift does (#5746).
#[test]
fn a_shift_move_lands_the_edges_on_a_ruler_guide() {
    let (mut d, id) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 333.0));
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = cx(&d, &s, &p);
    // Level; the left edge (100) would end 2 short of the guide, the pointer far from it.
    let (m, _) = shift_moved(&c, (150.0 + 231.0, 150.0));
    assert!(moved_by(m, (233.0, 0.0)), "{m:?}");
    // The right edge, 1 past the guide.
    let (m, _) = shift_moved(&c, (150.0 + 134.0, 150.0));
    assert!(moved_by(m, (133.0, 0.0)), "{m:?}");
    // Out of reach, or with Snap to Point off, the move stays as dragged.
    let (m, _) = shift_moved(&c, (150.0 + 221.0, 150.0));
    assert!(moved_by(m, (221.0, 0.0)), "{m:?}");
    let off = ToolContext { snap_to_point: false, ..cx(&d, &s, &p) };
    let (m, _) = shift_moved(&off, (150.0 + 231.0, 150.0));
    assert!(moved_by(m, (231.0, 0.0)), "{m:?}");
}

/// #4312: a diagonal Shift move reaches an artboard guide only where the move puts the bounds
/// within the guide's run: the middle at x 556 is beyond the guide's end at 500 by more than half
/// the width and the Snapping Tolerance, so the top (506) does not slide onto the guide at 503.
#[test]
fn a_diagonal_shift_move_reaches_an_artboard_guide_where_the_move_puts_it() {
    let (mut d, id) = doc_with_rect();
    d.artboards[0].rect = Rect::new(0.0, 0.0, 500.0, 1600.0);
    let board = d.artboards[0].id;
    d.add_ruler_guide(&vectorcraft_doc::Guide { artboard: Some(board), ..vectorcraft_doc::Guide::new(false, 503.0) });
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = cx(&d, &s, &p);
    let (m, _) = shift_moved(&c, (556.0, 556.0));
    assert!(moved_by(m, (406.0, 406.0)), "{m:?}");
}

/// With Smart Guides on, a moved selection reaches a ruler guide within the Snapping Tolerance
/// (4 px), as drawing and handle drags do; with Smart Guides off, Snap to Point reaches it within
/// its own distance (2 px).
#[test]
fn a_move_reaches_ruler_guides_within_the_snapping_tolerance() {
    let (mut d, id) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 340.0));
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let dx = |c: &ToolContext, to: f64| {
        let mut t = SelectionTool::default();
        t.pointer(c, &ev(PointerKind::Down, 150.0, 150.0));
        let a = t.pointer(c, &ev(PointerKind::Drag, to, 150.0));
        let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
        v["matrix"][4].as_f64().unwrap()
    };
    let c = cx(&d, &s, &p);
    assert!(c.smart_guides && c.snap_to_point && c.guides_pickable);
    // The right edge, 3 px short of the guide, lands on it, with or without Shift.
    assert_eq!(dx(&c, 150.0 + 137.0), 140.0);
    let (m, _) = shift_moved(&c, (150.0 + 137.0, 150.0));
    assert!(moved_by(m, (140.0, 0.0)), "{m:?}");
    // The grabbed point, 3 px from the guide, lands on it.
    assert_eq!(dx(&c, 337.0), 190.0);
    // 5 px away is out of reach.
    assert_eq!(dx(&c, 150.0 + 135.0), 135.0);
    // Smart Guides off: the grabbed point lands on the guide from 1.5 px, not from 3 px.
    let off = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    assert_eq!(dx(&off, 338.5), 190.0);
    assert_eq!(dx(&off, 337.0), 187.0);
}

/// With Snap to Slices on, the right edge of a moved, copied or resized selection lands on a user
/// slice's left edge.
#[test]
fn a_selection_snaps_to_slices_with_snap_to_slices_on() {
    let (mut d, id) = doc_with_rect();
    let slice = d.alloc_id();
    d.slices.push(vectorcraft_doc::Slice { id: slice, rect: Rect::new(260.0, 20.0, 290.0, 60.0), options: Default::default() });
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let alt = Mods { alt: true, ..Mods::default() };
    for on in [false, true] {
        let c = ToolContext { snap_to_slices: on, ..cx(&d, &s, &p) };
        // Each takes the edge to x = 257, 3 pt left of the slice.
        for (name, press, mods, entry, snapped, raw) in
            [("move", 150.0, Mods::default(), 4, 60.0, 57.0), ("copy", 150.0, alt, 4, 60.0, 57.0), ("resize", 200.0, Mods::default(), 0, 1.6, 1.57)]
        {
            let mut t = SelectionTool::default();
            t.pointer(&c, &ev(PointerKind::Down, press, 150.0));
            let a = t.pointer(&c, &ev(PointerKind::Drag, press + 57.0, 150.0).with_mods(mods));
            let Some(Action::Preview(_, v)) = a.last() else { panic!("{name}: {a:?}") };
            let expected = if on { snapped } else { raw };
            assert!((v["matrix"][entry].as_f64().unwrap() - expected).abs() < 1e-9, "{name}, {on}: {v}");
        }
    }
}

/// Alt pressed during a move makes a copy, which snaps to the original it leaves behind (as
/// gathered before the previews moved it); released, the move doesn't.
#[test]
fn an_alt_copy_snaps_to_the_original_left_behind() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, id) = doc_with_rect();
    // An artboard whose edges and centre are out of reach.
    d.artboards[0].rect = Rect::new(0.0, 0.0, 1000.0, 1000.0);
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let mut t = SelectionTool::default();
    let dx = |a: &[Action]| {
        let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
        v["matrix"][4].as_f64().unwrap()
    };
    t.pointer(&cx(&d, &s, &p), &ev(PointerKind::Down, 150.0, 150.0));
    assert_eq!(dx(&t.pointer(&cx(&d, &s, &p), &ev(PointerKind::Drag, 200.0, 150.0))), 50.0);
    // The previews moved the rectangle: the tool sees it 50 pt along.
    let mut moved = d.clone();
    let l = moved.layers[0].id;
    moved.remove(id).unwrap();
    let r = craft_geom::shapes::rectangle(Rect::new(150.0, 100.0, 250.0, 200.0));
    moved.insert(Some(l), 0, Node::path(id, r, Appearance::default_art())).unwrap();
    let c = cx(&moved, &s, &p);
    let alt = Mods { alt: true, ..Mods::default() };
    // The copy's left edge, 3 pt past the original's right edge (x = 200), lands on it.
    assert_eq!(dx(&t.pointer(&c, &ev(PointerKind::Drag, 253.0, 150.0).with_mods(alt))), 100.0);
    // Without Alt nothing stays behind there.
    assert_eq!(dx(&t.pointer(&c, &ev(PointerKind::Drag, 253.0, 150.0))), 103.0);
}

/// With Use Preview Bounds on, Smart Guides line up the moved selection's geometric bounds with
/// the other art's, as they do with it off: an edge lands exactly on the other path's edge, and the
/// edge of a stroke does not pull it there (#6436).
#[test]
fn a_move_lines_up_geometric_edges_with_use_preview_bounds_on() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node};
    // An artboard whose edges and center are out of reach, and two rectangles stroked 20 pt.
    let mut d = Document::new(1000.0, 1000.0);
    let l = d.layers[0].id;
    let mut add = |r: Rect| {
        let id = d.alloc_id();
        let wide = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 20.0);
        d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), wide)).unwrap();
        id
    };
    let a = add(Rect::new(100.0, 100.0, 200.0, 200.0));
    add(Rect::new(300.0, 100.0, 400.0, 200.0));
    let s = Selection { objects: vec![a], ..Default::default() };
    let p = paint();
    for preview in [false, true] {
        let c = ToolContext { preview_bounds: preview, ..cx(&d, &s, &p) };
        let dragged = |to: f64| {
            let mut t = SelectionTool::default();
            t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0));
            let a = t.pointer(&c, &ev(PointerKind::Drag, to, 150.0));
            let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
            (v["matrix"][4].as_f64().unwrap(), v["matrix"][5].as_f64().unwrap())
        };
        // The right edge, 1 pt short of the other rectangle's left edge (x = 300), lands on it.
        assert_eq!(dragged(249.0), (100.0, 0.0), "preview {preview}");
        // 9 pt short, it stays where it is dragged, though the edge of its stroke is 1 pt past there.
        assert_eq!(dragged(241.0), (91.0, 0.0), "preview {preview}");
    }
}

/// With Use Preview Bounds on, a scale handle drags the visual box, and Smart Guides line up the
/// selection's geometric edge with the other art's geometric edge, as a move does.
#[test]
fn a_scale_lines_up_geometric_edges_with_use_preview_bounds_on() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node};
    // An artboard whose edges and center are out of reach, and two rectangles stroked 20 pt.
    let mut d = Document::new(1000.0, 1000.0);
    let l = d.layers[0].id;
    let mut add = |r: Rect| {
        let id = d.alloc_id();
        let wide = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 20.0);
        d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), wide)).unwrap();
        id
    };
    let a = add(Rect::new(100.0, 100.0, 200.0, 200.0));
    add(Rect::new(300.0, 100.0, 400.0, 200.0));
    let s = Selection { objects: vec![a], ..Default::default() };
    let p = paint();
    // The right edge of the box the right-middle handle leaves: the geometric edge with the option
    // off, the visual edge 10 pt outside it with the option on.
    let right = |preview: bool, from: f64, to: f64| {
        let c = ToolContext { preview_bounds: preview, ..cx(&d, &s, &p) };
        let mut t = SelectionTool::default();
        t.pointer(&c, &ev(PointerKind::Down, from, 150.0));
        let a = t.pointer(&c, &ev(PointerKind::Drag, to, 150.0));
        match a.last() {
            Some(Action::Preview(cmd, v)) if cmd == "object.setBounds" => 90.0 + v["width"].as_f64().unwrap(),
            Some(Action::Preview(_, v)) => v["matrix"][0].as_f64().unwrap() * 200.0 + v["matrix"][4].as_f64().unwrap(),
            _ => panic!("{a:?}"),
        }
    };
    let near = |got: f64, want: f64| (got - want).abs() < 1e-9;
    // Option off: the edge 1 pt short of the other rectangle's left edge (x = 300) lands on it.
    assert!(near(right(false, 200.0, 299.0), 300.0), "{}", right(false, 200.0, 299.0));
    assert!(near(right(false, 200.0, 291.0), 291.0), "{}", right(false, 200.0, 291.0));
    // Option on: the geometric edge 1 pt short lands on it, which leaves the visual edge at 310.
    assert!(near(right(true, 210.0, 309.0), 310.0), "{}", right(true, 210.0, 309.0));
    // The visual edge 1 pt past it does not pull the box there: the geometric edge is 9 pt short.
    assert!(near(right(true, 210.0, 301.0), 301.0), "{}", right(true, 210.0, 301.0));
}

/// Smart Guides › Snap to Last Location: a move that comes within Snapping Tolerance of where it
/// began goes back there, labeled "last location", a Shift move too; farther out, with the option
/// or Smart Guides off, it stays where it is dragged, and an Alt copy snaps as it does with the
/// option off.
#[test]
fn snap_to_last_location_puts_a_move_back_where_it_began() {
    let (mut d, id) = doc_with_rect();
    // An artboard whose edges and center are out of reach.
    d.artboards[0].rect = Rect::new(0.0, 0.0, 1000.0, 1000.0);
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let on = ToolContext { snap_to_last_location: true, snapping_tolerance: 10.0, ..cx(&d, &s, &p) };
    let moved = |c: &ToolContext, to: (f64, f64), m: Mods| {
        let mut t = SelectionTool::default();
        t.pointer(c, &ev(PointerKind::Down, 150.0, 150.0).with_mods(m));
        let a = t.pointer(c, &ev(PointerKind::Drag, to.0, to.1).with_mods(m));
        let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
        let labels: Vec<String> =
            t.overlays(c).into_iter().filter_map(|o| if let Overlay::Label { text, .. } = o { Some(text) } else { None }).collect();
        (Vec2::new(v["matrix"][4].as_f64().unwrap(), v["matrix"][5].as_f64().unwrap()), labels)
    };
    let none = Mods::default();
    let (back, labels) = moved(&on, (156.0, 155.0), none);
    assert!(moved_by(back, (0.0, 0.0)), "{back:?}: 7.8 pt away, within 10");
    assert_eq!(labels, ["last location"]);
    let shift = Mods { shift: true, ..none };
    assert!(moved_by(moved(&on, (157.0, 150.0), shift).0, (0.0, 0.0)), "a Shift move goes back too");
    let (out, labels) = moved(&on, (159.0, 158.0), none);
    assert!(moved_by(out, (9.0, 8.0)), "{out:?}: 12 pt away, out of reach");
    assert!(labels.is_empty(), "{labels:?}");
    let off = ToolContext { snap_to_last_location: false, ..on };
    assert!(moved_by(moved(&off, (156.0, 155.0), none).0, (6.0, 5.0)), "the option off");
    let no_guides = ToolContext { smart_guides: false, ..on };
    assert!(moved_by(moved(&no_guides, (156.0, 155.0), none).0, (6.0, 5.0)), "Smart Guides off");
    // An Alt copy lines up with the original it leaves behind, as it does with the option off.
    let alt = Mods { alt: true, ..none };
    let (copy, labels) = moved(&on, (156.0, 155.0), alt);
    assert_eq!((copy, labels.contains(&"last location".to_string())), (moved(&off, (156.0, 155.0), alt).0, false), "{labels:?}");
}

/// View › Snap to Pixel wins over Smart Guides › Snap to Last Location, as over every other
/// snap: a short move of a square whose top-left is off the pixel grid puts that corner on whole
/// pixels, a Shift move on its own axis, and shows no "last location" label.
#[test]
fn snap_to_pixel_wins_over_snap_to_last_location() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    d.artboards[0].rect = Rect::new(0.0, 0.0, 1000.0, 1000.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let square = craft_geom::shapes::rectangle(Rect::new(100.3, 100.4, 200.3, 200.4));
    d.insert(Some(l), 0, vectorcraft_doc::Node::path(id, square, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = ToolContext { snap_to_pixel: true, snap_to_last_location: true, snapping_tolerance: 10.0, ..cx(&d, &s, &p) };
    let moved = |to: (f64, f64), m: Mods| {
        let mut t = SelectionTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0).with_mods(m));
        let a = t.pointer(&c, &ev(PointerKind::Drag, to.0, to.1).with_mods(m));
        let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
        let labels: Vec<String> =
            t.overlays(&c).into_iter().filter_map(|o| if let Overlay::Label { text, .. } = o { Some(text) } else { None }).collect();
        (Vec2::new(v["matrix"][4].as_f64().unwrap(), v["matrix"][5].as_f64().unwrap()), labels)
    };
    // By (6, 5) the top-left (106.3, 105.4) rounds to (106, 105).
    let (m, labels) = moved((156.0, 155.0), Mods::default());
    assert!(moved_by(m, (5.7, 4.6)), "{m:?}");
    assert!(labels.is_empty(), "{labels:?}");
    let (m, labels) = moved((157.0, 150.0), Mods { shift: true, ..Mods::default() });
    assert!(moved_by(m, (6.7, 0.0)), "{m:?}: a Shift move");
    assert!(labels.is_empty(), "{labels:?}");
}

/// A move shows the filled arrow, hollow while it snaps (here B's left side onto A's right
/// one); Alt, which leaves a copy behind, the double arrowhead.
#[test]
fn a_move_shows_the_filled_arrow_hollow_on_a_snap_and_alt_the_copy_cursor() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, _) = doc_with_rect();
    d.artboards[0].rect = Rect::new(0.0, 0.0, 1000.0, 1000.0);
    let l = d.layers[0].id;
    let b = d.alloc_id();
    let sq = craft_geom::shapes::rectangle(Rect::new(300.0, 300.0, 400.0, 400.0));
    d.insert(Some(l), 1, Node::path(b, sq, Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.add(b);
    let p = paint();
    let c = cx(&d, &s, &p);
    let none = Mods::default();
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Down, 350.0, 350.0));
    t.pointer(&c, &ev(PointerKind::Drag, 377.0, 371.0));
    assert_eq!(t.cursor(&c, Point::new(377.0, 371.0), none), Cursor::Arrow);
    t.pointer(&c, &ev(PointerKind::Drag, 253.0, 371.0));
    assert_eq!(t.cursor(&c, Point::new(253.0, 371.0), none), Cursor::ArrowHollow, "lined up with A");
    let alt = Mods { alt: true, ..none };
    t.pointer(&c, &ev(PointerKind::Drag, 377.0, 371.0).with_mods(alt));
    assert_eq!(t.cursor(&c, Point::new(377.0, 371.0), alt), Cursor::SelectionCopy);
    // Let go, Alt leaves the copy's cursor only with the preference that keeps the copy.
    let keeps = ToolContext { alt_drag_keeps_copy: true, ..cx(&d, &s, &p) };
    for (c, want) in [(&keeps, Cursor::SelectionCopy), (&c, Cursor::Arrow)] {
        t.pointer(c, &ev(PointerKind::Drag, 377.0, 371.0));
        assert_eq!(t.cursor(c, Point::new(377.0, 371.0), none), want);
    }
}

/// #740, #1816: with Snap to Grid on, a moved object lands on the grid (every 9 pt by default)
/// by whichever of its edges is nearest a gridline, on each axis.
#[test]
fn a_move_lands_the_nearest_edge_on_the_grid() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = ToolContext { snap_to_grid: true, smart_guides: true, ..cx(&d, &s, &p) };
    let moved = |to: (f64, f64)| {
        let mut t = SelectionTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0));
        let a = t.pointer(&cx, &ev(PointerKind::Drag, to.0, to.1));
        match a.get(1) {
            Some(Action::Preview(_, v)) => (v["matrix"][4].as_f64().unwrap(), v["matrix"][5].as_f64().unwrap()),
            other => panic!("{other:?}"),
        }
    };
    // Bounds 100–200 moved by (13, 4): the right and bottom edges (213, 204) are nearest
    // gridlines (216, 207).
    let (x, y) = moved((163.0, 154.0));
    assert!((x - 16.0).abs() < 1e-9 && (y - 7.0).abs() < 1e-9, "{x} {y}");
    // Moved by (7, 0): the right edge is on a gridline (207) and the top goes up to one (99).
    let (x, y) = moved((157.0, 150.0));
    assert!((x - 7.0).abs() < 1e-9 && (y + 1.0).abs() < 1e-9, "{x} {y}");
}

/// The selection Shift-dragged from (150, 150) to `to`: the move it previews, and its guide
/// lines.
fn shift_moved(cx: &ToolContext, to: (f64, f64)) -> (Vec2, Vec<(Point, Point)>) {
    let shift = |kind, x, y| ev(kind, x, y).with_mods(Mods { shift: true, ..Mods::default() });
    let mut t = SelectionTool::default();
    t.pointer(cx, &shift(PointerKind::Down, 150.0, 150.0));
    let a = t.pointer(cx, &shift(PointerKind::Drag, to.0, to.1));
    let Some(Action::Preview(_, v)) = a.get(1) else { panic!("{a:?}") };
    let lines = t.overlays(cx).into_iter().filter_map(|o| if let Overlay::Line { a, b, .. } = o { Some((a, b)) } else { None }).collect();
    (Vec2::new(v["matrix"][4].as_f64().unwrap(), v["matrix"][5].as_f64().unwrap()), lines)
}

/// `d` is `want` within 1e-9 on each axis.
fn moved_by(d: Vec2, want: (f64, f64)) -> bool {
    (d.x - want.0).abs() < 1e-9 && (d.y - want.1).abs() < 1e-9
}

/// A Shift-constrained move snapped to the grid stays on its line: a level or upright one lands
/// on the grid along its own axis only, and a diagonal one slides along the diagonal until an
/// edge is on a gridline on the axis that needs the shorter way there.
#[test]
fn a_shift_move_snapped_to_the_grid_stays_on_its_line() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = ToolContext { snap_to_grid: true, ..cx(&d, &s, &p) };
    // Level by 13.04: the right edge (213.04) lands on the gridline 216, and the top stays at
    // 100, between the gridlines 99 and 108.
    let (m, _) = shift_moved(&cx, (163.0, 151.0));
    assert!(moved_by(m, (16.0, 0.0)), "{m:?}");
    let (m, _) = shift_moved(&cx, (151.0, 163.0));
    assert!(moved_by(m, (0.0, 16.0)), "{m:?}");
    // Up and to the right by 13 on each axis: the bottom edge (187) is 2 from the gridline 189,
    // and the right edge (213) is 3 from 216, so the move goes back along the diagonal by 2 on
    // each axis.
    let (m, _) = shift_moved(&cx, (163.0, 137.0));
    assert!(moved_by(m, (11.0, -11.0)), "{m:?}");
}

/// #1816: on a 20 pt grid (gridlines every 100, 5 subdivisions), the 100 pt square at 100–200
/// sits on the grid with its center half a step off. A move by (8, 8) brings the left and top
/// edges back onto the gridlines at 100, so the square stays where it was; a move by (31, 29)
/// lands its edges on the nearest gridlines (140, 120). The center does not snap.
#[test]
fn a_move_keeps_an_object_on_the_grid_when_its_center_is_off_it() {
    let (mut d, id) = doc_with_rect();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 100.0, subdivisions: 5 };
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = ToolContext { snap_to_grid: true, ..cx(&d, &s, &p) };
    let moved = |cx: &ToolContext<'_>, to: (f64, f64)| {
        let mut t = SelectionTool::default();
        t.pointer(cx, &ev(PointerKind::Down, 150.0, 150.0));
        let a = t.pointer(cx, &ev(PointerKind::Drag, to.0, to.1));
        let Some(Action::Preview(_, v)) = a.get(1) else { panic!("{a:?}") };
        Vec2::new(v["matrix"][4].as_f64().unwrap(), v["matrix"][5].as_f64().unwrap())
    };
    let m = moved(&cx, (158.0, 158.0));
    assert!(moved_by(m, (0.0, 0.0)), "{m:?}");
    let m = moved(&cx, (181.0, 179.0));
    assert!(moved_by(m, (40.0, 20.0)), "{m:?}");
    let mut tool = SelectionTool::default();
    tool.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0));
    tool.pointer(&cx, &ev(PointerKind::Drag, 181.0, 179.0));
    let marks = tool.overlays(&cx);
    assert!(marks.iter().any(|o| matches!(o, Overlay::GridSnapGuide { a, b, .. } if a.x == 140.0 && b.x == 140.0)));
    assert!(marks.iter().any(|o| matches!(o, Overlay::GridSnapGuide { a, b, .. } if a.y == 120.0 && b.y == 120.0)));
    tool.pointer(&cx, &ev(PointerKind::Up, 181.0, 179.0));
    assert!(!tool.overlays(&cx).iter().any(|o| matches!(o, Overlay::GridSnapGuide { .. })));
    // With Shift, level and diagonal moves by 8 come back to where they started too.
    let (m, _) = shift_moved(&cx, (158.0, 150.0));
    assert!(moved_by(m, (0.0, 0.0)), "{m:?}");
    let (m, _) = shift_moved(&cx, (158.0, 158.0));
    assert!(moved_by(m, (0.0, 0.0)), "{m:?}");

    let near = ToolContext { force_snap_to_grid: false, ..cx };
    let m = moved(&near, (158.0, 158.0));
    assert!(moved_by(m, (8.0, 8.0)), "a move away from grid lines is free: {m:?}");
    let m = moved(&near, (171.0, 158.0));
    assert!(moved_by(m, (20.0, 8.0)), "only the edge near the grid line snaps: {m:?}");
    let (m, _) = shift_moved(&near, (171.0, 150.0));
    assert!(moved_by(m, (20.0, 0.0)), "the pull from a nearby grid line stays on the constrained axis: {m:?}");
}

/// Grid reach is measured perpendicular to the gridline, before traveling along Shift's line.
#[test]
fn a_proximity_grid_shift_move_uses_axis_distance() {
    let (mut d, id) = doc_with_rect();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 100.0, subdivisions: 5 };
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = ToolContext { snap_to_grid: true, force_snap_to_grid: false, ..cx(&d, &s, &p) };
    for (to, want) in [
        ((168.5, 168.5), (20.0, 20.0)),
        ((131.5, 168.5), (-20.0, 20.0)),
        ((168.0, 168.0), (20.0, 20.0)),
        ((167.9, 167.9), (17.9, 17.9)),
        ((158.0, 158.0), (8.0, 8.0)),
        ((150.0, 168.5), (0.0, 20.0)),
    ] {
        let (m, _) = shift_moved(&c, to);
        assert!(moved_by(m, want), "{to:?}: {m:?}, expected {want:?}");
    }
    let delta = Vec2::new(197.9, 18.5);
    let rotated = ToolContext { constrain_angle: -delta.y.atan2(delta.x).to_degrees(), ..c };
    let (m, _) = shift_moved(&rotated, (150.0 + delta.x, 150.0 + delta.y));
    assert!((m.y - 20.0).abs() < 1e-9, "the eligible y gridline wins: {m:?}");
    assert!((m.x * delta.y - m.y * delta.x).abs() < 1e-9, "the move stays on its line: {m:?}");
    let zoomed = ToolContext { zoom: 2.0, ..c };
    let (m, _) = shift_moved(&zoomed, (168.5, 168.5));
    assert!(moved_by(m, (18.5, 18.5)), "outside the zoomed reach: {m:?}");
    let forced = ToolContext { force_snap_to_grid: true, ..zoomed };
    let (m, _) = shift_moved(&forced, (158.0, 158.0));
    assert!(moved_by(m, (0.0, 0.0)), "forced mode keeps reaching across the cell: {m:?}");
}

/// A Shift-constrained move with Snap to Pixel on puts the top-left on a whole pixel on the
/// axis its line runs along, and on a diagonal on the axis that needs the shorter way there.
#[test]
fn a_shift_move_snapped_to_pixels_stays_on_its_line() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let square = craft_geom::shapes::rectangle(Rect::new(100.3, 100.4, 200.3, 200.4));
    d.insert(Some(l), 0, vectorcraft_doc::Node::path(id, square, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = ToolContext { snap_to_pixel: true, ..cx(&d, &s, &p) };
    // Pressed at (150, 150), the square is grabbed by its center (150.3, 150.4).
    let (m, _) = shift_moved(&cx, (163.0, 151.0));
    assert!(moved_by(m, (12.7, 0.0)), "{m:?}");
    let (m, _) = shift_moved(&cx, (151.0, 163.0));
    assert!(moved_by(m, (0.0, 12.6)), "{m:?}");
    // By 13.16 on each axis, the top-left (113.46, 113.56) is 0.44 from a whole pixel on y and
    // 0.46 on x.
    let (m, _) = shift_moved(&cx, (163.0, 164.0));
    assert!(moved_by(m, (13.6, 13.6)), "{m:?}");
}

/// With Snap to Pixel on, a selection moved freely, with Shift or as a copy goes to whole pixels,
/// and Smart Guides show the other square's edge it lines up with there, but not one between pixels.
#[test]
fn a_move_to_whole_pixels_shows_the_guides_of_what_it_lines_up_with() {
    let p = paint();
    for edge in [280.0, 280.4] {
        let (mut d, id) = doc_with_rect();
        let (l, other) = (d.layers[0].id, d.alloc_id());
        let square = craft_geom::shapes::rectangle(Rect::new(edge, 400.0, edge + 50.0, 450.0));
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(other, square, vectorcraft_doc::Appearance::default_art())).unwrap();
        let mut s = Selection::default();
        s.add(id);
        for smart_guides in [true, false] {
            let c = ToolContext { snap_to_pixel: true, smart_guides, ..cx(&d, &s, &p) };
            for (shift, alt) in [(false, false), (true, false), (false, true)] {
                let mods = Mods { shift, alt, ..Mods::default() };
                let case = format!("edge={edge} smart_guides={smart_guides} shift={shift} alt={alt}");
                let mut snap = MoveSnap::new(&c);
                let (start, drag) = (Point::new(150.0, 150.0), Vec2::new(80.3, 20.2));
                let (moved, guides) = match mods.shift {
                    true => snap.snap_along(&c, start, Vec2::new(drag.x, 0.0), mods.alt),
                    false => snap.snap(&c, start, drag, mods.alt),
                };
                assert!(moved_by(moved, (80.0, if shift { 0.0 } else { 20.0 })), "{case}: {moved:?}");
                let xs: Vec<(f64, f64)> =
                    guides.iter().filter_map(|o| if let Overlay::Line { a, b, .. } = o { Some((a.x, b.x)) } else { None }).collect();
                assert_eq!(!xs.is_empty(), smart_guides && edge == 280.0, "{case}: {guides:?}");
                for (a, b) in xs {
                    assert!((a - 280.0).abs() < 1e-9 && (b - 280.0).abs() < 1e-9, "{case}: {guides:?}");
                }
            }
        }
    }
}

/// With Snap to Pixel on, a square grabbed by its center and moved freely, with Shift or as a copy
/// shows the label of another path's anchor that the center lies on, on a whole pixel, but not of one
/// between pixels.
#[test]
fn a_grabbed_point_moved_to_a_whole_pixel_shows_the_anchor_it_lies_on() {
    let p = paint();
    let start = Point::new(150.0, 150.0);
    for (shift, alt) in [(false, false), (true, false), (false, true)] {
        for fraction in [0.0, 0.4] {
            let (to, anchor_y) = if shift { (Vec2::new(110.0, 0.0), 150.0) } else { (Vec2::new(110.0, 120.0), 270.0) };
            let corners = [Point::new(230.0, 410.0), Point::new(260.0 + fraction, anchor_y), Point::new(400.0, 240.0)];
            let (mut d, id) = doc_with_rect();
            let (l, other) = (d.layers[0].id, d.alloc_id());
            let triangle = craft_geom::PathData::single(craft_geom::SubPath::polyline(&corners, true));
            d.insert(Some(l), 1, vectorcraft_doc::Node::path(other, triangle, vectorcraft_doc::Appearance::default_art())).unwrap();
            let mut s = Selection::default();
            s.add(id);
            for smart_guides in [true, false] {
                let c = ToolContext { snap_to_pixel: true, smart_guides, ..cx(&d, &s, &p) };
                let case = format!("shift={shift} alt={alt} fraction={fraction} smart_guides={smart_guides}");
                let mut snap = MoveSnap::new(&c);
                let (moved, guides) = match shift {
                    true => snap.snap_along(&c, start, Vec2::new(109.8, 0.0), alt),
                    false => snap.snap(&c, start, Vec2::new(109.8, 119.8), alt),
                };
                assert!(moved_by(moved, (to.x, to.y)), "{case}: {moved:?}");
                let labels: Vec<(Point, &str)> =
                    guides.iter().filter_map(|o| if let Overlay::Label { p, text, .. } = o { Some((*p, text.as_str())) } else { None }).collect();
                let on_anchor = smart_guides && fraction == 0.0;
                assert_eq!(labels, if on_anchor { vec![(start + to, "anchor")] } else { vec![] }, "{case}");
            }
            // The level move also puts the square's center in line with the top of the triangle, which
            // shows with the labels off.
            if shift {
                let c = ToolContext { snap_to_pixel: true, anchor_path_labels: false, ..cx(&d, &s, &p) };
                let (_, guides) = MoveSnap::new(&c).snap_along(&c, start, Vec2::new(109.8, 0.0), alt);
                let level = |o: &Overlay| matches!(o, Overlay::Line { a, b, .. } if a.y == 150.0 && b.y == 150.0);
                assert!(!guides.is_empty() && guides.iter().all(level), "fraction={fraction}: {guides:?}");
            }
        }
    }
}

/// With Use Preview Bounds on, Snap to Pixel puts the drawn edge of a 1 pt stroke on a whole pixel,
/// and Smart Guides show the geometric edges half a point beside it that line up, for a move and for
/// a resize. With it off, the geometric edge goes to a whole pixel, and the other one lies between.
#[test]
fn stroked_art_on_whole_pixels_shows_the_guides_of_its_geometric_edges() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node};
    // An artboard whose edges and center are out of reach.
    let mut d = Document::new(2000.0, 2000.0);
    let l = d.layers[0].id;
    let mut add = |r: Rect| {
        let id = d.alloc_id();
        let hairline = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 1.0);
        d.insert(Some(l), 0, Node::path(id, craft_geom::shapes::rectangle(r), hairline)).unwrap();
        id
    };
    let a = add(Rect::new(100.5, 100.5, 200.5, 200.5));
    add(Rect::new(300.5, 400.5, 350.5, 450.5));
    let s = Selection { objects: vec![a], ..Default::default() };
    let p = paint();
    for preview_bounds in [true, false] {
        let c = ToolContext { snap_to_pixel: true, preview_bounds, ..cx(&d, &s, &p) };
        let right = if preview_bounds { 201.0 } else { 200.5 };
        for (what, from) in [("move", 150.0), ("resize", right)] {
            let mut t = SelectionTool::default();
            t.pointer(&c, &ev(PointerKind::Down, from, 150.5));
            t.pointer(&c, &ev(PointerKind::Drag, from + 99.8, 150.5));
            let overlays = t.overlays(&c);
            let at = |x: f64| (x - 300.5).abs() < 1e-6;
            let shown = overlays.iter().any(|o| matches!(o, Overlay::Line { a, b, .. } if at(a.x) && at(b.x)));
            assert_eq!(shown, preview_bounds, "{what}, preview {preview_bounds}: {overlays:?}");
        }
    }
}

/// With Measure Type by Glyph Bounds, Snap to Pixel puts the ink of moved point type on whole pixels,
/// and Smart Guides show an edge the ink meets there, but nothing for one between pixels that the em
/// box meets, with Use Preview Bounds on or off. An edge in reach of the ink alone does not pull the
/// type off the whole pixel it goes to.
#[test]
fn type_measured_by_glyph_bounds_lines_up_on_whole_pixels_by_its_ink() {
    use vectorcraft_doc::{Appearance, CharStyle, Node, NodeKind, TextObject};
    // An artboard whose edges and center are out of reach.
    let mut d = Document::new(2000.0, 2000.0);
    let (l, id) = (d.layers[0].id, d.alloc_id());
    let text = TextObject::point(Point::new(100.0, 300.0), "Hg", CharStyle { size: 60.0, ..Default::default() });
    d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
    let s = Selection { objects: vec![id], ..Default::default() };
    let p = paint();
    let left = |glyph_bounds| selection_bounds(&ToolContext { glyph_bounds, ..cx(&d, &s, &p) }).unwrap().x0;
    let (em, ink) = (left(false), left(true));
    let on_pixel = (ink + 80.2).round();
    let between = em + (on_pixel - ink);
    assert!((between - between.round()).abs() > 1e-3, "the em box lies between pixels: {between}");
    let with_edge_at = |x: f64| {
        let mut d = d.clone();
        let other = d.alloc_id();
        let square = craft_geom::shapes::rectangle(Rect::new(x, 700.0, x + 500.0, 760.0));
        d.insert(Some(l), 0, Node::path(other, square, Appearance::default_art())).unwrap();
        d
    };
    let start = Point::new(120.0, 290.0);
    let beside = on_pixel + 3.0;
    let reach = cx(&d, &s, &p).snap_tol();
    assert!((beside - ink - 80.2).abs() < reach && (beside - em - 80.2).abs() > reach, "in reach of the ink alone: {beside}");
    for (edge, lines_up) in [(on_pixel, true), (between, false), (beside, false)] {
        let d = with_edge_at(edge);
        for (preview_bounds, shift) in [(false, false), (false, true), (true, false), (true, true)] {
            let c = ToolContext { snap_to_pixel: true, glyph_bounds: true, preview_bounds, ..cx(&d, &s, &p) };
            let mut snap = MoveSnap::new(&c);
            let by = Vec2::new(80.2, 0.0);
            let (moved, guides) = if shift { snap.snap_along(&c, start, by, false) } else { snap.snap(&c, start, by, false) };
            assert!((ink + moved.x - on_pixel).abs() < 1e-6, "edge {edge}, preview {preview_bounds}, shift {shift}: {moved:?}");
            let at = |p: &Point| (p.x - edge).abs() < 1e-6;
            let shown = guides.iter().any(|o| matches!(o, Overlay::Line { a, b, .. } if at(a) && at(b)));
            assert_eq!(shown, lines_up, "edge {edge}, preview {preview_bounds}, shift {shift}: {guides:?}");
        }
    }
}

/// A Shift-constrained move that Smart Guides line up with another object stays on its line:
/// a level or upright one lines up along its own axis only, with the guide of that axis, and
/// a diagonal one slides along the diagonal to the target that needs the shorter way.
#[test]
fn a_shift_move_lined_up_by_smart_guides_stays_on_its_line() {
    let with = |r: Rect| {
        let (mut d, id) = doc_with_rect();
        let l = d.layers[0].id;
        let other = d.alloc_id();
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(other, craft_geom::shapes::rectangle(r), vectorcraft_doc::Appearance::default_art()))
            .unwrap();
        (d, id)
    };
    let p = paint();
    // Level by 100.02: the right edge lines up with the other square's left (300). That
    // square's top (203), 3 below the selection's bottom and within reach, does not pull it
    // down.
    let (d, id) = with(Rect::new(300.0, 203.0, 350.0, 253.0));
    let mut s = Selection::default();
    s.add(id);
    let (m, lines) = shift_moved(&cx(&d, &s, &p), (250.0, 152.0));
    assert!(moved_by(m, (100.0, 0.0)), "{m:?}");
    assert!(!lines.is_empty() && lines.iter().all(|(a, b)| a.x == b.x), "only upright guides: {lines:?}");
    let (d, id) = with(Rect::new(203.0, 300.0, 253.0, 350.0));
    let mut s = Selection::default();
    s.add(id);
    let (m, lines) = shift_moved(&cx(&d, &s, &p), (152.0, 250.0));
    assert!(moved_by(m, (0.0, 100.0)), "{m:?}");
    assert!(!lines.is_empty() && lines.iter().all(|(a, b)| a.y == b.y), "only level guides: {lines:?}");
    // By 110.5 on each axis: the right edge (310.5) is 0.5 from the other square's left and the
    // bottom 3 from its top, so the move goes on by 0.5 on each axis.
    let (d, id) = with(Rect::new(311.0, 313.5, 361.0, 363.5));
    let mut s = Selection::default();
    s.add(id);
    let (m, lines) = shift_moved(&cx(&d, &s, &p), (260.5, 260.5));
    assert!(moved_by(m, (111.0, 111.0)), "{m:?}");
    assert!(matches!(lines[..], [(a, b)] if a.x == 311.0 && b.x == 311.0), "{lines:?}");
}

/// A level Shift-constrained move that Spacing Guides space evenly keeps its line: the gap to
/// the next square becomes 60, the gap between the other two, and their tops (102), 2 below
/// the selection's, do not pull it down.
#[test]
fn a_shift_move_spaced_by_smart_guides_stays_on_its_line() {
    let (mut d, id) = doc_with_rect();
    let l = d.layers[0].id;
    for x in [330.0, 440.0] {
        let other = d.alloc_id();
        let sq = craft_geom::shapes::rectangle(Rect::new(x, 102.0, x + 50.0, 202.0));
        d.insert(Some(l), 1, vectorcraft_doc::Node::path(other, sq, vectorcraft_doc::Appearance::default_art())).unwrap();
    }
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let (m, lines) = shift_moved(&cx(&d, &s, &p), (221.0, 151.0));
    assert!(moved_by(m, (70.0, 0.0)), "{m:?}");
    assert!(!lines.is_empty(), "the equal gaps are marked");
}

/// A Shift-constrained move that snaps by its grabbed point stays on its line: with Smart
/// Guides off and Snap to Point on, it stops where the line passes nearest an anchor, or
/// where it crosses a ruler guide; with Smart Guides on, Snap to Point still slides it along
/// the line onto a ruler guide.
#[test]
fn a_shift_move_snapped_by_its_grabbed_point_stays_on_its_line() {
    let (mut d, id) = doc_with_rect();
    let l = d.layers[0].id;
    let other = d.alloc_id();
    let sq = craft_geom::shapes::rectangle(Rect::new(300.0, 151.5, 350.0, 201.5));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(other, sq, vectorcraft_doc::Appearance::default_art())).unwrap();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 420.5));
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let off = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    // The grabbed point (299, 150) is 1.8 from the anchor (300, 151.5): it stops at (300, 150),
    // the point of the line nearest the anchor.
    let (m, _) = shift_moved(&off, (299.0, 151.0));
    assert!(moved_by(m, (150.0, 0.0)), "{m:?}");
    // On the diagonal, 1 short of the ruler guide at 420.5: it goes on to it on both axes.
    let (m, _) = shift_moved(&off, (419.5, 419.5));
    assert!(moved_by(m, (270.5, 270.5)), "{m:?}");
    // Smart Guides on, the selection alone with a ruler guide 1.5 below the grabbed point.
    let (mut d, id) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(false, 330.5));
    let mut s = Selection::default();
    s.add(id);
    let (m, _) = shift_moved(&cx(&d, &s, &p), (329.0, 329.0));
    assert!(moved_by(m, (180.5, 180.5)), "{m:?}");
}

#[test]
fn shift_drag_on_a_selected_object_moves_it_constrained() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    let shift = |kind, x, y| ev(kind, x, y).with_mods(Mods { shift: true, ..Mods::default() });
    // Pressing keeps the selection: nothing is toggled yet.
    assert!(t.pointer(&cx, &shift(PointerKind::Down, 150.0, 150.0)).is_empty());
    let a = t.pointer(&cx, &shift(PointerKind::Drag, 190.0, 160.0));
    assert_eq!(a[0], Action::Begin("Move".into()));
    assert!(
        matches!(&a[1], Action::Preview(c, v) if c == "object.transform"
            && v["matrix"][4].as_f64().is_some_and(|x| x > 39.0) && v["matrix"][5] == 0.0),
        "moved right, constrained to horizontal: {a:?}"
    );
    assert_eq!(t.pointer(&cx, &shift(PointerKind::Up, 190.0, 160.0)), vec![Action::Commit]);
}

#[test]
fn shift_click_toggles_an_object_on_release() {
    let (d, id) = doc_with_rect();
    let p = paint();
    let shift = |kind, x, y| ev(kind, x, y).with_mods(Mods { shift: true, ..Mods::default() });
    let toggle = vec![Action::Exec("select.toggle".into(), json!({"id": id.0}))];
    // Selected: it leaves the selection when the click is released.
    let mut s = Selection::default();
    s.add(id);
    let cx1 = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    assert!(t.pointer(&cx1, &shift(PointerKind::Down, 150.0, 150.0)).is_empty());
    assert_eq!(t.pointer(&cx1, &shift(PointerKind::Up, 150.0, 150.0)), toggle);
    // Not selected: it joins the selection at once, ready to be dragged.
    let s = Selection::default();
    let cx2 = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    assert_eq!(t.pointer(&cx2, &shift(PointerKind::Down, 150.0, 150.0)), toggle);
    assert!(t.pointer(&cx2, &shift(PointerKind::Up, 150.0, 150.0)).is_empty());
}

/// A Shift-drag that starts on a highlighted object of the Global Edit selects that object and
/// moves it; only a Shift-click leaves it out of the edit.
#[test]
fn shift_drag_on_a_global_edit_match_selects_and_moves_it() {
    let (d, a, b) = two_rects(Rect::new(300.0, 100.0, 400.0, 200.0));
    let p = paint();
    let s = Selection::default();
    let members = [(a, Affine::IDENTITY), (b, Affine::IDENTITY)];
    let cx = ToolContext { global_edit: &members, ..cx(&d, &s, &p) };
    let shift = |kind, x, y| ev(kind, x, y).with_mods(Mods { shift: true, ..Mods::default() });
    let mut t = SelectionTool::default();
    assert!(t.pointer(&cx, &shift(PointerKind::Down, 350.0, 150.0)).is_empty());
    let mut actions = t.pointer(&cx, &shift(PointerKind::Drag, 390.0, 150.0));
    assert_eq!(actions[..2], [Action::Exec("select.toggle".into(), json!({"id": b.0})), Action::Begin("Move".into())]);
    actions.extend(t.pointer(&cx, &shift(PointerKind::Drag, 395.0, 150.0)));
    actions.extend(t.pointer(&cx, &shift(PointerKind::Up, 395.0, 150.0)));
    assert!(
        actions.iter().any(|a| matches!(a, Action::Preview(c, v) if c == "object.transform" && v["matrix"][4].as_f64().is_some_and(|x| x > 39.0))),
        "moved right: {actions:?}"
    );
    assert_eq!(actions.last(), Some(&Action::Commit));
    assert!(!actions.iter().any(|a| matches!(a, Action::Exec(c, _) if c == "select.globalEditExclude")), "{actions:?}");
    // A Shift-click on it leaves it out instead.
    let mut t = SelectionTool::default();
    assert!(t.pointer(&cx, &shift(PointerKind::Down, 350.0, 150.0)).is_empty());
    assert_eq!(t.pointer(&cx, &shift(PointerKind::Up, 350.0, 150.0)), vec![Action::Exec("select.globalEditExclude".into(), json!({"id": b.0}))]);
}

/// The first preview of a Shift-drag from a Global Edit match snaps, the match's bounds taken in
/// with the selection's: with Snap to Grid, a move of 13 right brings the right edge (413) onto
/// the gridline 414.
#[test]
fn shift_drag_on_a_global_edit_match_snaps_from_its_first_event() {
    let (d, a, b) = two_rects(Rect::new(300.0, 100.0, 400.0, 200.0));
    let p = paint();
    let s = Selection::default();
    let members = [(a, Affine::IDENTITY), (b, Affine::IDENTITY)];
    let cx = ToolContext { global_edit: &members, snap_to_grid: true, ..cx(&d, &s, &p) };
    let shift = |kind, x, y| ev(kind, x, y).with_mods(Mods { shift: true, ..Mods::default() });
    let mut t = SelectionTool::default();
    assert!(t.pointer(&cx, &shift(PointerKind::Down, 350.0, 150.0)).is_empty());
    let actions = t.pointer(&cx, &shift(PointerKind::Drag, 363.0, 150.0));
    let Some(Action::Preview(_, v)) = actions.get(2) else { panic!("{actions:?}") };
    let m = Vec2::new(v["matrix"][4].as_f64().unwrap(), v["matrix"][5].as_f64().unwrap());
    assert!(moved_by(m, (14.0, 0.0)), "{m:?}");
}

/// #541: a click on one object of a selection of several makes it the key object; a click on
/// the key again lets it go. A drag moves them all, a lone object has no key unless ruler
/// guides are selected with it.
#[test]
fn a_click_on_a_selected_object_makes_it_the_key() {
    let (d, id) = doc_with_area_type();
    let rect = d.layers[0].children().and_then(|c| c.first()).map(|n| n.id).unwrap();
    let p = paint();
    let click = |s: &Selection, x, y| {
        let c = cx(&d, s, &p);
        let mut t = SelectionTool::default();
        assert!(t.pointer(&c, &ev(PointerKind::Down, x, y)).is_empty());
        t.pointer(&c, &ev(PointerKind::Up, x, y))
    };
    let mut s = Selection::default();
    s.add(rect);
    s.add(id);
    assert_eq!(click(&s, 150.0, 150.0), vec![Action::Exec("select.key".into(), json!({"id": rect.0}))]);
    s.key = Some(rect);
    assert_eq!(click(&s, 150.0, 150.0), vec![Action::Exec("select.key".into(), json!({}))], "the key again: no key");
    // A drag moves the selection and leaves the key alone.
    let c = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0));
    t.pointer(&c, &ev(PointerKind::Drag, 170.0, 150.0));
    assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 170.0, 150.0)), vec![Action::Commit]);
    // One object selected: a click on it does nothing, unless ruler guides are selected
    // with it for it to be the key of (#2143).
    let mut one = Selection::default();
    one.add(rect);
    assert!(click(&one, 150.0, 150.0).is_empty());
    one.guides = vec![vectorcraft_doc::NodeId(999)];
    assert_eq!(click(&one, 150.0, 150.0), vec![Action::Exec("select.key".into(), json!({"id": rect.0}))]);
}

#[test]
fn alt_click_sets_the_key_but_alt_drag_still_copies() {
    let (mut doc, text) = doc_with_area_type();
    let rect = doc.layers[0].children().and_then(|children| children.first()).map(|node| node.id).unwrap();
    doc.node_mut(rect).unwrap().edit_attrs(|attrs| attrs.show_center = Some(true));
    let paint = paint();
    let mut selection = Selection::default();
    selection.add(rect);
    selection.add(text);
    for (x, y, center) in [(150.0, 150.0, Some(rect)), (125.0, 125.0, None)] {
        let context = cx(&doc, &selection, &paint);
        assert_eq!(hit_center(&context, Point::new(x, y), context.point_tol()).map(|(id, _)| id), center);
        let mut tool = SelectionTool::default();
        assert!(tool.pointer(&context, &alt(PointerKind::Down, x, y)).is_empty());
        assert_eq!(tool.pointer(&context, &alt(PointerKind::Up, x, y)), vec![Action::Exec("select.key".into(), json!({"id": rect.0}))]);
    }
    selection.key = Some(rect);
    let context = cx(&doc, &selection, &paint);
    let mut tool = SelectionTool::default();
    tool.pointer(&context, &alt(PointerKind::Down, 150.0, 150.0));
    assert_eq!(tool.pointer(&context, &alt(PointerKind::Up, 150.0, 150.0)), vec![Action::Exec("select.key".into(), json!({}))]);
    tool.pointer(&context, &alt(PointerKind::Down, 150.0, 150.0));
    let drag = tool.pointer(&context, &alt(PointerKind::Drag, 170.0, 150.0));
    assert!(
        drag.iter()
            .any(|action| matches!(action, Action::Preview(command, params) if command == "object.transform" && params["copy"] == json!(true)))
    );
    assert_eq!(tool.pointer(&context, &alt(PointerKind::Up, 170.0, 150.0)), vec![Action::Commit]);
}

/// In isolation mode a click makes only a selected top-level object the key, as `select.key`
/// takes no other: a click on a sublayer's art inside an isolated layer picks the sublayer,
/// a click inside an isolated group that is also selected picks an object inside it, and a
/// click inside an isolated compound path picks a member.
#[test]
fn a_click_makes_only_a_selected_top_level_object_the_key() {
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Document, LayerColor, Node, NodeKind};
    let p = paint();
    let click = |d: &Document, s: &Selection, isolation: NodeId| {
        let c = ToolContext { isolation: Some(isolation), ..cx(d, s, &p) };
        let mut t = SelectionTool::default();
        assert!(t.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0)).is_empty());
        t.pointer(&c, &ev(PointerKind::Up, 150.0, 150.0))
    };
    let path = |id: NodeId, r: Rect| Node::path(id, shapes::rectangle(r), Appearance::default_art());
    let (under, beside) = (Rect::new(100.0, 100.0, 200.0, 200.0), Rect::new(300.0, 300.0, 340.0, 340.0));
    // An isolated layer whose art under the click is in a sublayer.
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let (sub, a, b) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    d.insert(Some(l), 0, Node::layer(sub, "Sub", LayerColor::Preset(1))).unwrap();
    d.insert(Some(sub), 0, path(a, under)).unwrap();
    d.insert(Some(l), 1, path(b, beside)).unwrap();
    let mut s = Selection::default();
    s.add(sub);
    s.add(b);
    assert!(click(&d, &s, l).is_empty(), "a sublayer is not a key object");
    // An isolated group that is also selected.
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let (g, a, b) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    d.insert(Some(l), 0, Node::group(g, vec![])).unwrap();
    d.insert(Some(g), 0, path(a, under)).unwrap();
    d.insert(Some(g), 1, path(b, beside)).unwrap();
    let mut s = Selection::default();
    s.add(a);
    s.add(g);
    assert!(click(&d, &s, g).is_empty(), "an object inside the selected group is not a key object");
    s.key = Some(a);
    assert_eq!(click(&d, &s, g), vec![Action::Exec("select.key".into(), json!({}))], "the key again: no key");
    // With the group not selected, the object becomes the key.
    let mut s = Selection::default();
    s.add(a);
    s.add(b);
    assert_eq!(click(&d, &s, g), vec![Action::Exec("select.key".into(), json!({"id": a.0}))]);
    // An isolated compound path. Make Compound Path clears its members' appearance, so these
    // members have none, and the click is on a's outline.
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let (c, a, b) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let member = |id: NodeId, r: Rect| std::sync::Arc::new(Node::path(id, shapes::rectangle(r), Appearance::default()));
    let children = vec![member(a, Rect::new(150.0, 100.0, 250.0, 200.0)), member(b, beside)];
    let mut compound = Node::new(c, NodeKind::Compound { children, rule: Default::default() });
    compound.appearance = Appearance::default_art().into();
    d.insert(Some(l), 0, compound).unwrap();
    let mut s = Selection::default();
    s.add(a);
    s.add(b);
    assert!(click(&d, &s, c).is_empty(), "a compound-path member is not a key object");
}

#[test]
fn marquee_selects() {
    let (d, id) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 50.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 120.0, 120.0));
    assert_eq!(t.overlays(&cx).len(), 1);
    let a = t.pointer(&cx, &ev(PointerKind::Up, 120.0, 120.0));
    assert_eq!(a, vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))]);
}

/// Escape during a marquee drag ends it: the marquee is removed, and its release selects nothing.
#[test]
fn escape_cancels_a_marquee() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 50.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 120.0, 120.0));
    assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel], "Escape cancels the marquee");
    assert!(!t.busy());
    assert!(t.overlays(&cx).iter().all(|o| !matches!(o, Overlay::Marquee(_) | Overlay::SelectionMarquee { .. })), "the marquee is removed");
    assert!(t.pointer(&cx, &ev(PointerKind::Up, 120.0, 120.0)).is_empty(), "the release selects nothing");
}

/// Shift-drag a marquee: the objects it reaches toggle (#483), so selected ones can be
/// taken out of the selection; a Shift-click on empty canvas leaves the selection alone.
#[test]
fn shift_marquee_toggles() {
    let (d, id) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    let shift = Mods { shift: true, ..Default::default() };
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 50.0).with_mods(shift));
    t.pointer(&cx, &ev(PointerKind::Drag, 120.0, 120.0).with_mods(shift));
    let a = t.pointer(&cx, &ev(PointerKind::Up, 120.0, 120.0).with_mods(shift));
    assert_eq!(a, vec![Action::Exec("select.toggle".into(), json!({"ids": [id.0]}))]);
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 50.0).with_mods(shift));
    assert!(t.pointer(&cx, &ev(PointerKind::Up, 50.0, 50.0).with_mods(shift)).is_empty());
}

/// E pressed during a marquee drag makes the marquee take only the objects entirely inside it
/// (a group whole), and E pressed again makes it take what it touches. Only a marquee takes E.
#[test]
fn e_during_a_marquee_takes_only_the_objects_inside() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, inside) = doc_with_rect();
    let l = d.layers[0].id;
    let rect = |id, r| Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art());
    let (touched, g, a, b) = (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
    d.insert(Some(l), 1, rect(touched, Rect::new(250.0, 100.0, 350.0, 200.0))).unwrap();
    // A group with one member inside the marquee and one outside it.
    d.insert(Some(l), 2, Node::group(g, vec![])).unwrap();
    d.insert(Some(g), 0, rect(a, Rect::new(100.0, 220.0, 120.0, 240.0))).unwrap();
    d.insert(Some(g), 1, rect(b, Rect::new(100.0, 300.0, 120.0, 320.0))).unwrap();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let e = ToolKey::Letter('e');
    let drag = |presses: usize, mods: Mods| {
        let mut t = SelectionTool::default();
        assert!(!t.claims_key(&cx, e), "no marquee yet");
        t.pointer(&cx, &ev(PointerKind::Down, 50.0, 50.0).with_mods(mods));
        t.pointer(&cx, &ev(PointerKind::Drag, 300.0, 250.0).with_mods(mods));
        for _ in 0..presses {
            assert!(t.claims_key(&cx, e));
            assert!(t.key(&cx, e, Mods::default()).is_empty());
        }
        let out = t.pointer(&cx, &ev(PointerKind::Up, 300.0, 250.0).with_mods(mods));
        assert!(!t.claims_key(&cx, e), "the marquee is over");
        out
    };
    let set = |ids: &[NodeId]| vec![Action::Exec("select.set".into(), json!({ "ids": json_ids(ids) }))];
    assert_eq!(drag(0, Mods::default()), set(&[inside, touched, g]));
    assert_eq!(drag(1, Mods::default()), set(&[inside]));
    assert_eq!(drag(2, Mods::default()), set(&[inside, touched, g]), "E again: what it touches");
    let shift = Mods { shift: true, ..Mods::default() };
    assert_eq!(drag(1, shift), vec![Action::Exec("select.toggle".into(), json!({ "ids": [inside.0] }))]);
    // The next marquee starts out taking what it touches.
    let mut t = SelectionTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 50.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 300.0, 250.0));
    t.key(&cx, e, Mods::default());
    t.pointer(&cx, &ev(PointerKind::Up, 300.0, 250.0));
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 50.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 300.0, 250.0)), set(&[inside, touched, g]));
    // A press on an object starts a move, which does not take E.
    let mut t = SelectionTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0));
    assert!(t.busy() && !t.claims_key(&cx, e));
}

/// Each rule selects what its feedback promises, with E reversing it for just this gesture.
#[test]
fn marquee_rules_and_feedback_agree() {
    use crate::MarqueeMode::{Directional, Enclosed, Touching};
    let (d, id) = doc_with_rect();
    let (s, paint) = (Selection::default(), paint());
    for (mode, right, expected) in
        [(Touching, true, true), (Touching, false, true), (Enclosed, true, false), (Directional, true, false), (Directional, false, true)]
    {
        let c = ToolContext { marquee_mode: mode, ..cx(&d, &s, &paint) };
        for inverted in [false, true] {
            let mut tool = SelectionTool::default();
            let (a, b) = if right { ((50.0, 50.0), (150.0, 150.0)) } else { ((150.0, 50.0), (50.0, 150.0)) };
            tool.pointer(&c, &ev(PointerKind::Down, a.0, a.1));
            tool.pointer(&c, &ev(PointerKind::Drag, b.0, b.1));
            if inverted {
                tool.key(&c, ToolKey::Letter('e'), Mods::default());
            }
            let selected = expected != inverted;
            assert!(
                tool.overlays(&c).iter().any(|o| matches!(o, Overlay::SelectionMarquee { enclosed, .. } if *enclosed != selected)),
                "{mode:?} right={right} E={inverted}"
            );
            let out = tool.pointer(&c, &ev(PointerKind::Up, b.0, b.1));
            assert_eq!(out, vec![Action::Exec("select.set".into(), json!({"ids": if selected { vec![id.0] } else { vec![] }}))]);
            assert!(!tool.overlays(&c).iter().any(|o| matches!(o, Overlay::SelectionMarquee { .. })));
        }
    }
}

/// A press shows no marquee, and so no rule label, until the pointer has gone past the drag
/// threshold in either direction. The marquee then stays for the rest of the drag, also near the
/// press, where the release still counts as a click. The next press starts without one again.
#[test]
fn a_marquee_shows_only_once_the_drag_passes_the_threshold() {
    let (d, _) = doc_with_rect();
    let (s, paint) = (Selection::default(), paint());
    let shown = |t: &SelectionTool, c: &ToolContext| {
        t.overlays(c).iter().find_map(|o| if let Overlay::SelectionMarquee { rect, .. } = o { Some(*rect) } else { None })
    };
    let none = vec![Action::Exec("select.none".into(), json!({}))];
    // The threshold is a distance on the screen.
    for zoom in [0.5, 1.0, 4.0] {
        let c = ToolContext { zoom, ..cx(&d, &s, &paint) };
        let at = |kind, x: f64, y: f64| ev(kind, 20.0 + x / zoom, 20.0 + y / zoom);
        for far in [(10.0, 0.0), (0.0, -10.0), (10.0, 10.0)] {
            let mut t = SelectionTool::default();
            t.pointer(&c, &at(PointerKind::Down, 0.0, 0.0));
            assert_eq!(shown(&t, &c), None, "zoom {zoom}: the press");
            // Less than 3 pixels wide and high, though the pointer is more than 3 pixels away.
            t.pointer(&c, &at(PointerKind::Drag, 2.5, 2.5));
            assert_eq!(shown(&t, &c), None, "zoom {zoom}: a small move");
            assert_eq!(t.pointer(&c, &at(PointerKind::Up, 2.5, 2.5)), none, "zoom {zoom}: a click");

            t.pointer(&c, &at(PointerKind::Down, 0.0, 0.0));
            for (x, y) in [far, (1.0, 1.0)] {
                t.pointer(&c, &at(PointerKind::Drag, x, y));
                let rect = Rect::from_points(at(PointerKind::Down, 0.0, 0.0).pos, at(PointerKind::Drag, x, y).pos);
                assert_eq!(shown(&t, &c), Some(rect), "zoom {zoom}: the drag at ({x}, {y})");
            }
            assert_eq!(t.pointer(&c, &at(PointerKind::Up, 1.0, 1.0)), none, "zoom {zoom}: back at the press");
            t.pointer(&c, &at(PointerKind::Down, 0.0, 0.0));
            assert_eq!(shown(&t, &c), None, "zoom {zoom}: the next press");
        }
        // From exactly 3 pixels on, the marquee shows and the release selects by it.
        let mut t = SelectionTool::default();
        t.pointer(&c, &at(PointerKind::Down, 0.0, 0.0));
        t.pointer(&c, &at(PointerKind::Drag, 3.0, 0.0));
        assert!(shown(&t, &c).is_some_and(|r| r.width() == 3.0 / zoom), "zoom {zoom}: at the threshold");
        let out = t.pointer(&c, &at(PointerKind::Up, 3.0, 0.0));
        assert_eq!(out, vec![Action::Exec("select.set".into(), json!({ "ids": [] }))], "zoom {zoom}: not a click");
    }
}

/// E pressed before the pointer moves switches the rule, and the marquee shows that rule once the
/// drag starts.
#[test]
fn e_before_the_drag_sets_the_rule_the_marquee_shows() {
    let (d, _) = doc_with_rect();
    let (s, paint) = (Selection::default(), paint());
    let c = cx(&d, &s, &paint);
    let marquees = |t: &SelectionTool| -> Vec<bool> {
        t.overlays(&c).iter().filter_map(|o| if let Overlay::SelectionMarquee { enclosed, .. } = o { Some(*enclosed) } else { None }).collect()
    };
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Down, 50.0, 50.0));
    let e = ToolKey::Letter('e');
    assert!(t.claims_key(&c, e));
    assert!(t.key(&c, e, Mods::default()).is_empty());
    assert_eq!(marquees(&t), Vec::<bool>::new(), "no marquee before the drag");
    t.pointer(&c, &ev(PointerKind::Drag, 150.0, 150.0));
    assert_eq!(marquees(&t), vec![true], "only what lies inside");
    let out = t.pointer(&c, &ev(PointerKind::Up, 150.0, 150.0));
    assert_eq!(out, vec![Action::Exec("select.set".into(), json!({ "ids": [] }))], "the rect is not all inside");
}

/// Screen direction survives view rotation; near the press's x position, the last mode is kept.
#[test]
fn directional_marquee_uses_screen_direction_and_a_dead_zone() {
    let (d, _) = doc_with_rect();
    let (s, paint) = (Selection::default(), paint());
    for angle in [0.0, 45.0, 90.0, 180.0, 270.0] {
        for zoom in [0.25, 1.0, 4.0] {
            let mut screen = turned_view(angle).unwrap();
            screen.right /= zoom;
            screen.down /= zoom;
            let c = ToolContext { marquee_mode: crate::MarqueeMode::Directional, screen: Some(screen), zoom, ..cx(&d, &s, &paint) };
            let start = screen.at(20.0, 20.0);
            assert!(marquee_direction(&c, start, screen.at(24.0, 60.0), false));
            assert!(!marquee_direction(&c, start, screen.at(16.0, 60.0), true));
            for x in [18.0, 20.0, 22.0] {
                assert!(marquee_direction(&c, start, screen.at(x, 60.0), true));
                assert!(!marquee_direction(&c, start, screen.at(x, 60.0), false));
            }
        }
    }
}

/// With E pressed during the drag, a marquee takes only the artboard guides that lie entirely
/// inside it, and no canvas guide, which runs across the whole canvas.
#[test]
fn e_during_a_marquee_takes_only_the_guides_inside() {
    let (mut d, id) = doc_with_rect();
    let board = d.artboards[0].id;
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 150.0));
    d.add_ruler_guide(&vectorcraft_doc::Guide { artboard: Some(board), ..vectorcraft_doc::Guide::new(false, 150.0) });
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let marquee = |to: f64| {
        let mut t = SelectionTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, -10.0, -10.0));
        t.pointer(&cx, &ev(PointerKind::Drag, to, to));
        t.key(&cx, ToolKey::Letter('e'), Mods::default());
        t.pointer(&cx, &ev(PointerKind::Up, to, to))
    };
    let guides = |a: &[Action]| a.iter().find_map(|a| matches!(a, Action::Exec(c, _) if c == "guide.select").then(|| a.clone()));
    // The artboard runs from 0 to 500: a marquee to (510, 510) holds its guide.
    let a = marquee(510.0);
    assert_eq!(a.first(), Some(&Action::Exec("select.set".into(), json!({ "ids": [id.0] }))));
    assert_eq!(guides(&a), Some(Action::Exec("guide.select".into(), json!({ "indexes": [1], "toggle": true }))));
    // A marquee to (250, 250) crosses both guides and holds neither.
    assert_eq!(guides(&marquee(250.0)), None);
}

#[test]
fn marquee_selects_ruler_guides() {
    let (mut d, id) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(false, 80.0));
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 50.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 120.0, 120.0));
    let a = t.pointer(&cx, &ev(PointerKind::Up, 120.0, 120.0));
    assert_eq!(
        a,
        vec![Action::Exec("select.set".into(), json!({"ids": [id.0]})), Action::Exec("guide.select".into(), json!({"indexes": [0], "toggle": true})),]
    );
}

#[test]
fn marquee_selects_only_guide() {
    let (mut d, _) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 20.0));
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 10.0, 10.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 30.0, 30.0));
    let a = t.pointer(&cx, &ev(PointerKind::Up, 30.0, 30.0));
    assert_eq!(
        a,
        vec![Action::Exec("select.set".into(), json!({"ids": []})), Action::Exec("guide.select".into(), json!({"indexes": [0], "toggle": true})),]
    );
    // Past the drawing area edge, a marquee over the guide's extended line does not select it.
    let da = d.drawing_area();
    let mut t2 = SelectionTool::default();
    t2.pointer(&cx, &ev(PointerKind::Down, 10.0, da.y1 + 50.0));
    t2.pointer(&cx, &ev(PointerKind::Drag, 30.0, da.y1 + 100.0));
    let outside = t2.pointer(&cx, &ev(PointerKind::Up, 30.0, da.y1 + 100.0));
    assert_eq!(outside, vec![Action::Exec("select.set".into(), json!({"ids": []}))]);
}

#[test]
fn marquee_ignores_locked_guides() {
    let (mut d, id) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(false, 80.0));
    let s = Selection::default();
    let p = paint();
    let mut cx_locked = cx(&d, &s, &p);
    cx_locked.guides_pickable = false;
    let mut t = SelectionTool::default();
    t.pointer(&cx_locked, &ev(PointerKind::Down, 50.0, 50.0));
    t.pointer(&cx_locked, &ev(PointerKind::Drag, 120.0, 120.0));
    let a = t.pointer(&cx_locked, &ev(PointerKind::Up, 120.0, 120.0));
    assert_eq!(a, vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))]);
}

/// #3036: with Lock Guides on, a guide object neither takes the press nor stops a marquee
/// from starting over it; with guides unlocked, the press still picks it.
#[test]
fn marquee_passes_through_locked_guide_objects() {
    let (mut d, id) = doc_with_rect();
    let l = d.layers[0].id;
    let g = d.alloc_id();
    let pts = [Point::new(20.0, 20.0), Point::new(400.0, 20.0), Point::new(400.0, 400.0), Point::new(20.0, 400.0)];
    let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&pts, true));
    let mut guide = vectorcraft_doc::Node::path(g, path, vectorcraft_doc::Appearance::default_art());
    let vectorcraft_doc::NodeKind::Path { guide: flag, .. } = &mut guide.kind else { panic!("a path") };
    *flag = true;
    d.insert(Some(l), 1, guide).unwrap();
    let s = Selection::default();
    let p = paint();
    let locked = ToolContext { guides_pickable: false, ..cx(&d, &s, &p) };
    for (x, y) in [(20.0, 60.0), (50.0, 50.0)] {
        let mut t = SelectionTool::default();
        assert!(t.pointer(&locked, &ev(PointerKind::Down, x, y)).is_empty(), "press at ({x}, {y})");
        t.pointer(&locked, &ev(PointerKind::Drag, 250.0, 250.0));
        assert!(matches!(t.state, State::Marquee { .. }), "press at ({x}, {y})");
        // The rectangle is rubber-band selected (the engine leaves locked guides out).
        let a = t.pointer(&locked, &ev(PointerKind::Up, 250.0, 250.0));
        let Some(Action::Exec(c, v)) = a.first() else { panic!("press at ({x}, {y}): {a:?}") };
        assert_eq!(c, "select.set", "press at ({x}, {y})");
        assert!(v["ids"].as_array().unwrap().contains(&json!(id.0)), "press at ({x}, {y}): {a:?}");
    }
    let unlocked = ToolContext { guides_pickable: true, ..cx(&d, &s, &p) };
    let mut t = SelectionTool::default();
    assert_eq!(t.pointer(&unlocked, &ev(PointerKind::Down, 20.0, 60.0)), vec![Action::Exec("select.set".into(), json!({"ids": [g.0]}))]);
}

#[test]
fn handle_drag_scales() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    assert_eq!(t.cursor(&cx, Point::new(200.0, 200.0), Mods::default()), Cursor::ResizeNwSe);
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, 200.0, 200.0)), vec![Action::Begin("Scale".into())]);
    let a = t.pointer(&cx, &ev(PointerKind::Drag, 300.0, 300.0));
    assert!(matches!(&a[0], Action::Preview(_, v) if v["matrix"][0] == 2.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 300.0, 300.0)), vec![Action::Commit]);
}

/// At Selection & Anchor Display › Size 7 the canvas draws the box's handles 12 points square, so a
/// press 5.5 screen points out from a corner handle's centre along each axis, on the drawn square,
/// scales the selection at any zoom. At the default Size the handle is drawn 8 points square and
/// the same press turns the selection from the rotate zone.
#[test]
fn a_press_on_a_large_handles_outer_rim_scales() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    for zoom in [1.0, 2.0] {
        let rim = 200.0 + 5.5 / zoom;
        let base = ToolContext { zoom, ..cx(&d, &s, &p) };
        let mut t = SelectionTool::default();
        assert_eq!(t.pointer(&base, &ev(PointerKind::Down, rim, rim)), vec![Action::Begin("Rotate".into())], "{zoom}");
        let large = ToolContext { anchor_size: 7, ..base };
        assert!(crate::select::bbox_handle_at(&large, Point::new(rim, rim)), "{zoom}");
        let mut t = SelectionTool::default();
        assert_eq!(t.cursor(&large, Point::new(rim, rim), Mods::default()), Cursor::ResizeNwSe, "{zoom}");
        assert_eq!(t.pointer(&large, &ev(PointerKind::Down, rim, rim)), vec![Action::Begin("Scale".into())], "{zoom}");
    }
    // The drawn square stays square to the screen in a view turned 45°: a press 5.5 screen points
    // right of and below the corner handle's centre, 7.8 pt along the box's own axes, scales.
    let screen = turned_view(45.0);
    let f = screen.unwrap_or_else(|| panic!("a turned view"));
    let turned = ToolContext { screen, anchor_size: 7, ..cx(&d, &s, &p) };
    let rim = Point::new(200.0, 200.0) + f.right * 5.5 + f.down * 5.5;
    let mut t = SelectionTool::default();
    assert_eq!(t.pointer(&turned, &ev(PointerKind::Down, rim.x, rim.y)), vec![Action::Begin("Scale".into())]);
}

#[test]
fn backquote_move_uses_release_state_and_one_commit() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0));
    let drag = t.pointer(&cx, &PointerEvent { backquote: true, ..ev(PointerKind::Drag, 170.0, 150.0) });
    assert!(matches!(drag.as_slice(), [Action::Begin(_), Action::Preview(_, v)] if v["objects"] == false && v["patterns"] == true));
    let up = t.pointer(&cx, &PointerEvent { backquote: true, ..ev(PointerKind::Up, 170.0, 150.0) });
    assert!(matches!(up.as_slice(), [Action::Preview(_, v), Action::Commit] if v["objects"] == false && v["patterns"] == true));
    let mut t = SelectionTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0));
    t.pointer(&cx, &PointerEvent { backquote: true, ..ev(PointerKind::Drag, 170.0, 150.0) });
    let up = t.pointer(&cx, &ev(PointerKind::Up, 170.0, 150.0));
    assert!(matches!(up.as_slice(), [Action::Preview(_, v), Action::Commit] if v.get("objects").is_none() && v.get("patterns").is_none()));
}

#[test]
fn backquote_box_scale_and_rotate_use_pattern_matrix_at_release() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = ToolContext { preview_bounds: true, ..cx(&d, &s, &p) };
    for (from, to) in [((200.0, 200.0), (300.0, 300.0)), ((210.0, 210.0), (150.0, 230.0))] {
        let mut t = SelectionTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, from.0, from.1));
        let drag = t.pointer(&cx, &PointerEvent { backquote: true, ..ev(PointerKind::Drag, to.0, to.1) });
        assert!(
            matches!(drag.as_slice(), [Action::Preview(c, v)] if c == "object.transform" && v["objects"] == false && v["patterns"] == true),
            "{drag:?}"
        );
        let up = t.pointer(&cx, &PointerEvent { backquote: true, ..ev(PointerKind::Up, to.0, to.1) });
        assert!(
            matches!(up.as_slice(), [Action::Preview(c, v), Action::Commit] if c == "object.transform" && v["objects"] == false && v["patterns"] == true),
            "{up:?}"
        );
        let mut t = SelectionTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, from.0, from.1));
        t.pointer(&cx, &PointerEvent { backquote: true, ..ev(PointerKind::Drag, to.0, to.1) });
        let up = t.pointer(&cx, &ev(PointerKind::Up, to.0, to.1));
        assert!(
            matches!(up.as_slice(), [Action::Preview(_, v), Action::Commit] if v.get("objects").is_none() && v.get("patterns").is_none()),
            "{up:?}"
        );
    }
}

#[test]
fn ctrl_shift_reserves_pattern_art_and_its_box_without_stealing_other_cmd_presses() {
    let (mut d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let tool = SelectionTool::default();
    let chord = Mods { ctrl: true, cmd: true, shift: true, ..Default::default() };
    assert!(!tool.keeps_cmd_press(&cx(&d, &s, &p), Point::new(150.0, 150.0), chord));
    d.node_mut(id).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tiles"));
    let c = cx(&d, &s, &p);
    for at in [Point::new(150.0, 150.0), Point::new(200.0, 200.0), Point::new(210.0, 210.0)] {
        assert!(tool.keeps_cmd_press(&c, at, chord), "the patterned art or its transform box at {at:?}");
        assert!(!tool.keeps_cmd_press(&c, at, Mods { shift: false, ..chord }));
        assert!(!tool.keeps_cmd_press(&c, at, Mods { alt: true, ..chord }));
    }
    assert!(!tool.keeps_cmd_press(&c, Point::new(350.0, 350.0), chord));
    let mut mask = d.node(id).unwrap().clone();
    mask.id = d.alloc_id();
    let n = d.node_mut(id).unwrap();
    n.appearance = vectorcraft_doc::Appearance::default_art().into();
    n.extras_mut().mask = Some(Box::new(vectorcraft_doc::node::OpacityMask::new(mask, true)));
    assert!(tool.keeps_cmd_press(&cx(&d, &s, &p), Point::new(200.0, 200.0), chord));
    d.node_mut(id).unwrap().extras_mut().mask.as_mut().unwrap().linked = false;
    assert!(!tool.keeps_cmd_press(&cx(&d, &s, &p), Point::new(200.0, 200.0), chord));
}

#[test]
fn ctrl_shift_links_patterns_during_move_scale_and_rotation_and_replays_release() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = ToolContext { preview_bounds: true, ..cx(&d, &s, &p) };
    let chord = Mods { ctrl: true, cmd: true, shift: true, ..Default::default() };
    for (from, to) in [((150.0, 150.0), (170.0, 150.0)), ((200.0, 200.0), (300.0, 300.0)), ((210.0, 210.0), (150.0, 230.0))] {
        for release_chord in [true, false] {
            let mut tool = SelectionTool::default();
            tool.pointer(&c, &ev(PointerKind::Down, from.0, from.1));
            let drag = tool.pointer(&c, &ev(PointerKind::Drag, to.0, to.1).with_mods(chord));
            assert!(drag.iter().any(|a| matches!(a, Action::Preview(_, v) if v["patterns"] == true && v.get("objects").is_none())), "{drag:?}");
            let mods = if release_chord { chord } else { Mods::default() };
            let up = tool.pointer(&c, &ev(PointerKind::Up, to.0, to.1).with_mods(mods));
            let [Action::Preview(_, params), Action::Commit] = up.as_slice() else { panic!("one final preview and commit: {up:?}") };
            assert!(params.get("objects").is_none());
            assert_eq!(params.get("patterns").and_then(Value::as_bool), release_chord.then_some(true));
        }
    }
    // Backquote still moves just pattern tiles, even with the link chord held.
    let mut tool = SelectionTool::default();
    tool.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0));
    let drag = tool.pointer(&c, &PointerEvent { backquote: true, ..ev(PointerKind::Drag, 170.0, 150.0).with_mods(chord) });
    assert!(drag.iter().any(|a| matches!(a, Action::Preview(_, v) if v["patterns"] == true && v["objects"] == false)));
}

/// Escape during a bounding-box scale or rotation cancels it, and the release after it commits
/// nothing.
#[test]
fn escape_cancels_a_scale_or_a_rotation() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    // (what, the press, its Begin, the drag)
    for (what, from, begin, to) in [("scale", (200.0, 200.0), "Scale", (300.0, 300.0)), ("rotate", (210.0, 210.0), "Rotate", (150.0, 230.0))] {
        let mut t = SelectionTool::default();
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, from.0, from.1)), vec![Action::Begin(begin.into())], "{what}");
        assert!(matches!(t.pointer(&cx, &ev(PointerKind::Drag, to.0, to.1)).as_slice(), [Action::Preview(..)]), "{what}");
        assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel], "{what}: Escape cancels the drag");
        assert!(!t.busy() && !t.transforming(), "{what}");
        assert!(t.overlays(&cx).iter().all(|o| !matches!(o, Overlay::Measure { .. })), "{what}: no readout stays");
        assert!(t.pointer(&cx, &ev(PointerKind::Drag, to.0 + 5.0, to.1)).is_empty(), "{what}: the drag is over");
        assert!(t.pointer(&cx, &ev(PointerKind::Up, to.0 + 5.0, to.1)).is_empty(), "{what}: the release commits nothing");
    }
}

/// The Selection tool turning a 100 pt square about its center by a drag from just outside its
/// bottom-right corner to `deg` degrees further on (clockwise on the canvas) with `mods` held
/// during the drag: the preview's turn, tick count, and measure label.
fn box_turn(c: &ToolContext, deg: f64, mods: Mods) -> (f64, usize, Option<String>) {
    let center = Point::new(150.0, 150.0);
    let press = Point::new(210.0, 210.0);
    let mut t = SelectionTool::default();
    assert_eq!(t.pointer(c, &ev(PointerKind::Down, press.x, press.y)), vec![Action::Begin("Rotate".into())]);
    let to = center + Vec2::from_angle((45.0 + deg).to_radians()) * (press - center).hypot();
    let a = t.pointer(c, &ev(PointerKind::Drag, to.x, to.y).with_mods(mods));
    let Some(Action::Preview(_, v)) = a.iter().find(|a| matches!(a, Action::Preview(cmd, _) if cmd == "object.transform")) else {
        panic!("a rotate preview: {a:?}")
    };
    let m: Vec<f64> = v["matrix"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
    let m = Affine::new([m[0], m[1], m[2], m[3], m[4], m[5]]);
    assert!((m * center).distance(center) < 1e-9);
    let overlays = t.overlays(c);
    let is_tick = |o: &Overlay| matches!(o, Overlay::Line { color, dashed: false, .. } if *color == c.smart_guide_color);
    let ticks = overlays.iter().filter(|o| is_tick(o)).count();
    let label = overlays.into_iter().find_map(|o| if let Overlay::Measure { text, .. } = o { Some(text) } else { None });
    assert_eq!(t.pointer(c, &ev(PointerKind::Up, to.x, to.y).with_mods(mods)), vec![Action::Commit]);
    assert!(!t.overlays(c).iter().any(is_tick));
    let [a, b, ..] = m.as_coeffs();
    (b.atan2(a).to_degrees(), ticks, label)
}

/// #12272: with Smart Guides › Angle Ticks While Rotating on, a bounding-box rotation shows a tick
/// every 5° around its pivot and a turn near one takes its angle; off, or with Smart Guides off, the
/// turn follows the pointer and no tick shows.
#[test]
fn a_bounding_box_rotation_snaps_to_angle_ticks_with_the_preference_on() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let on = ToolContext { rotation_angle_ticks: true, ..cx(&d, &s, &p) };
    let mods = Mods::default();
    let (turn, ticks, _) = box_turn(&on, 31.0, mods);
    assert!((turn - 30.0).abs() < 1e-9, "{turn}");
    assert_eq!(ticks, 72);
    // A turn 1° either way snaps to the 0° tick, which the readout shows as 0.0°, not -0.0°.
    for deg in [1.0, -1.0] {
        let (turn, _, label) = box_turn(&on, deg, mods);
        assert!(turn.abs() < 1e-9, "{deg}: {turn}");
        assert_eq!(label.as_deref(), Some("0.0°"), "{deg}");
    }
    // 2° from a tick lies 2.96 pt away at 84.9 pt: within a 4 px Snapping Tolerance at 100%, beyond
    // a 2 px one.
    assert!((box_turn(&on, 32.0, mods).0 - 30.0).abs() < 1e-9);
    assert!((box_turn(&ToolContext { snapping_tolerance: 2.0, ..on }, 32.0, mods).0 - 32.0).abs() < 1e-9);
    let on = ToolContext { rotation_angle_ticks: true, ..cx(&d, &s, &p) };
    for off in [ToolContext { rotation_angle_ticks: false, ..cx(&d, &s, &p) }, ToolContext { smart_guides: false, ..on }] {
        let (turn, ticks, _) = box_turn(&off, 31.0, mods);
        assert!((turn - 31.0).abs() < 1e-9, "{turn}");
        assert_eq!(ticks, 0);
    }
}

/// #973: a bounding-box rotation takes Shift's step from Smart Guides › Shift Step While Rotating, with Smart Guides off
/// too, and its ticks from Angle Tick Step. A step that does not divide a full turn stops at the same turn either way
/// round, however the pointer got there.
#[test]
fn a_bounding_box_rotation_turns_in_the_steps_of_the_preferences() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let shift = Mods { shift: true, ..Mods::default() };
    for (step, deg, want) in [(45.0, 31.0, 45.0), (15.0, 31.0, 30.0), (15.0, -98.0, -105.0), (50.0, 179.0, 150.0), (50.0, -179.0, -150.0)] {
        for smart_guides in [true, false] {
            let c = ToolContext { rotation_shift_step: step, smart_guides, ..cx(&d, &s, &p) };
            let (turn, ticks, _) = box_turn(&c, deg, shift);
            assert!((turn - want).abs() < 1e-9, "{step}° steps, {deg}°: {turn}");
            assert_eq!(ticks, 0);
        }
    }
    // 21° is near a tick at 5° steps, and at 15° steps between two.
    for (step, deg, want, count) in [(5.0, 21.0, 20.0, 72), (15.0, 31.0, 30.0, 24), (15.0, 21.0, 21.0, 24), (50.0, 151.0, 150.0, 7)] {
        let c = ToolContext { rotation_angle_ticks: true, rotation_tick_step: step, ..cx(&d, &s, &p) };
        let (turn, ticks, _) = box_turn(&c, deg, Mods::default());
        assert!((turn - want).abs() < 1e-9, "ticks every {step}°, {deg}°: {turn}");
        assert_eq!(ticks, count, "ticks every {step}°");
    }
}

/// Cmd/Ctrl pressed during a bounding-box rotation suspends snapping to the angle ticks.
#[test]
fn cmd_pressed_during_a_bounding_box_rotation_suspends_angle_snapping() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let on = ToolContext { rotation_angle_ticks: true, ..cx(&d, &s, &p) };
    let cmd = Mods { cmd: true, ..Mods::default() };
    let (turn, _, _) = box_turn(&on, 31.0, cmd);
    assert!((turn - 31.0).abs() < 1e-9, "{turn}");
}

/// #13044: with Smart Guides › Level Guides While Rotating on, a bounding-box rotation that comes
/// within Snapping Tolerance of putting a side of the selected triangle level takes that turn and
/// shows a line through the side, from either side of it; farther, with Shift's 45° steps, with
/// Cmd/Ctrl, with the preference off or with Smart Guides off, the turn follows the pointer and no
/// line shows.
#[test]
fn a_bounding_box_rotation_snaps_to_a_level_with_the_preference_on() {
    let (d, id) = doc_with_tilted_triangle();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let on = ToolContext { rotation_level_guides: true, ..cx(&d, &s, &p) };
    let level = -(30f64.atan2(100.0).to_degrees());
    let none = Mods::default();
    for deg in [-16.0, -18.0] {
        let (turn, lines, _) = box_turn(&on, deg, none);
        assert!((turn - level).abs() < 1e-9, "{deg}: {turn}");
        assert_eq!(lines, 1, "{deg}");
    }
    // 3.7° short of the level lies 5.5 pt away at 84.9 pt, beyond a 4 px Snapping Tolerance.
    assert_eq!(box_turn(&on, -13.0, none).1, 0);
    assert!((box_turn(&on, -13.0, none).0 + 13.0).abs() < 1e-9);
    assert!(box_turn(&on, -16.0, Mods { shift: true, ..none }).0.abs() < 1e-9, "Shift steps by 45°");
    assert!((box_turn(&on, -16.0, Mods { cmd: true, ..none }).0 + 16.0).abs() < 1e-9, "Cmd/Ctrl suspends the snap");
    let guides_off = ToolContext { rotation_level_guides: true, smart_guides: false, ..cx(&d, &s, &p) };
    for off in [cx(&d, &s, &p), guides_off] {
        let (turn, lines, _) = box_turn(&off, -16.0, none);
        assert!((turn + 16.0).abs() < 1e-9, "{turn}");
        assert_eq!(lines, 0);
    }
}

#[test]
fn handle_drag_snaps_to_the_other_objects_with_smart_guides() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let r = Rect::new(250.0, 100.0, 300.0, 150.0);
    d.insert(Some(l), 1, Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let mut c = cx(&d, &s, &p);
    let height = |a: &[Action]| {
        let Action::Preview(_, v) = &a[0] else { panic!("{a:?}") };
        v["matrix"][3].as_f64().unwrap() * 50.0
    };
    // The bottom handle, dragged near the neighbour's bottom edge (y = 200), lands on it.
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Down, 275.0, 150.0));
    let a = t.pointer(&c, &ev(PointerKind::Drag, 275.0, 197.0));
    assert!((height(&a) - 100.0).abs() < 1e-9, "{a:?}");
    assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Line { .. })));
    t.pointer(&c, &ev(PointerKind::Up, 275.0, 197.0));
    assert!(!t.overlays(&c).iter().any(|o| matches!(o, Overlay::Line { .. })));
    // Smart Guides off: the edge follows the pointer.
    c.smart_guides = false;
    t.pointer(&c, &ev(PointerKind::Down, 275.0, 150.0));
    let a = t.pointer(&c, &ev(PointerKind::Drag, 275.0, 197.0));
    assert!((height(&a) - 97.0).abs() < 1e-9, "{a:?}");
}

/// The box the 100–200 rectangle's bounds become under the scale a handle drag previews.
fn scaled(a: &[Action]) -> Rect {
    let Some(Action::Preview(_, v)) = a.last() else { panic!("{a:?}") };
    let m: Vec<f64> = v["matrix"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
    Affine::new([m[0], m[1], m[2], m[3], m[4], m[5]]).transform_rect_bbox(Rect::new(100.0, 100.0, 200.0, 200.0))
}

fn near(a: Rect, b: Rect) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-9)
}

/// #2054: with Snap to Grid on, a handle drag lands what the handle moves on the nearest
/// gridline (every 9 pt by default) while the opposite side stays put; Shift keeps the
/// proportions, and Alt keeps the center.
#[test]
fn handle_drag_lands_what_it_moves_on_the_grid() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = ToolContext { snap_to_grid: true, ..cx(&d, &s, &p) };
    let drag = |from: (f64, f64), to: (f64, f64), mods: Mods| {
        let mut t = SelectionTool::default();
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, from.0, from.1).with_mods(mods)), vec![Action::Begin("Scale".into())]);
        scaled(&t.pointer(&c, &ev(PointerKind::Drag, to.0, to.1).with_mods(mods)))
    };
    let none = Mods::default();
    // The right side, dragged to x = 213, lands on the gridline at 216.
    let r = drag((200.0, 150.0), (213.0, 150.0), none);
    assert!(near(r, Rect::new(100.0, 100.0, 216.0, 200.0)), "{r:?}");
    // The bottom-right corner, dragged to (213, 204), lands on (216, 207).
    let r = drag((200.0, 200.0), (213.0, 204.0), none);
    assert!(near(r, Rect::new(100.0, 100.0, 216.0, 207.0)), "{r:?}");
    // Shift: the corner, at (212, 212) on its diagonal nearest the pointer, lands on (216, 216),
    // still square.
    let r = drag((200.0, 200.0), (213.0, 211.0), Mods { shift: true, ..none });
    assert!(near(r, Rect::new(100.0, 100.0, 216.0, 216.0)), "{r:?}");
    // Alt: the right side lands on 216 and the left side mirrors it about the center.
    let r = drag((200.0, 150.0), (213.0, 150.0), Mods { alt: true, ..none });
    assert!(near(r, Rect::new(84.0, 100.0, 216.0, 200.0)), "{r:?}");
}

/// #2054: with Snap to Pixel on, what a handle drag moves lands on whole pixels.
#[test]
fn handle_drag_lands_what_it_moves_on_whole_pixels() {
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = ToolContext { snap_to_pixel: true, ..cx(&d, &s, &p) };
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Down, 200.0, 200.0));
    let r = scaled(&t.pointer(&c, &ev(PointerKind::Drag, 212.4, 230.7)));
    assert!(near(r, Rect::new(100.0, 100.0, 212.0, 231.0)), "{r:?}");
}

/// Pixel Snapping Options › While Scaling off: a handle drag keeps the fractional size it is
/// dragged to with Snap to Pixel on, and turned back on, the drag lands on whole pixels again; While
/// Drawing and While Moving do not change it.
#[test]
fn handle_drag_follows_the_while_scaling_option() {
    use crate::PixelSnap;
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let drag = |pixel_snap: PixelSnap| {
        let c = ToolContext { snap_to_pixel: true, pixel_snap, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
        let mut t = SelectionTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 200.0, 200.0));
        scaled(&t.pointer(&c, &ev(PointerKind::Drag, 212.4, 230.7)))
    };
    let r = drag(PixelSnap { scaling: false, ..PixelSnap::default() });
    assert!(near(r, Rect::new(100.0, 100.0, 212.4, 230.7)), "{r:?}");
    let r = drag(PixelSnap { drawing: false, moving: false, scaling: true });
    assert!(near(r, Rect::new(100.0, 100.0, 212.0, 231.0)), "{r:?}");
}

/// Pixel Snapping Options › While Moving off: a move keeps its fractional offset with Snap to
/// Pixel on, and Smart Guides › Snap to Last Location works again for it.
#[test]
fn move_follows_the_while_moving_option() {
    use crate::PixelSnap;
    let (d, id) = doc_with_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let pixel_snap = PixelSnap { moving: false, ..PixelSnap::default() };
    let c = ToolContext { snap_to_pixel: true, pixel_snap, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let mut snap = MoveSnap::new(&c);
    let (dv, _) = snap.snap(&c, Point::new(150.0, 150.0), Vec2::new(3.3, 4.6), false);
    assert!((dv - Vec2::new(3.3, 4.6)).hypot() < 1e-9, "{dv:?}");
    let on = ToolContext { pixel_snap: PixelSnap::default(), ..c };
    let (dv, _) = MoveSnap::new(&on).snap(&on, Point::new(150.0, 150.0), Vec2::new(3.3, 4.6), false);
    assert!((dv - Vec2::new(3.0, 5.0)).hypot() < 1e-9, "{dv:?}");
    let back = ToolContext { smart_guides: true, snap_to_last_location: true, snapping_tolerance: 10.0, ..c };
    assert!(Targets::for_move(&back, &back.selection.objects).snap_back(None, Vec2::new(1.0, 1.0), back.snap_tol()).is_some());
    let pixels = ToolContext { pixel_snap: PixelSnap::default(), ..back };
    assert!(Targets::for_move(&pixels, &pixels.selection.objects).snap_back(None, Vec2::new(1.0, 1.0), pixels.snap_tol()).is_none());
}

#[test]
fn a_move_snaps_to_its_neighbors_only_when_copying() {
    use vectorcraft_doc::{Appearance, Node};

    let (mut d, id) = doc_with_rect();
    // The center of the default page, (250, 250), is 1 pt from where the move puts the center of the selection.
    d.artboards[0].rect = Rect::new(0.0, 0.0, 1000.0, 1000.0);
    let neighbor = d.alloc_id();
    let path = craft_geom::shapes::rectangle(Rect::new(200.0, 200.0, 300.0, 300.0));
    d.insert(Some(d.layers[0].id), 1, Node::path(neighbor, path, Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let smart = ToolContext { snap_moved_nearest: false, snap_moved_tangent: false, ..cx(&d, &s, &p) };
    let point = ToolContext { smart_guides: false, ..smart };
    let held = Point::new(200.0, 200.0);
    let by = Vec2::new(99.0, 99.0);
    for context in [&smart, &point] {
        let mut snap = MoveSnap::with_neighbors(context, false, vec![neighbor]);
        assert_eq!(snap.snap(context, held, by, false), (by, vec![]));
        assert_eq!(snap.snap(context, held, by, true).0, Vec2::new(100.0, 100.0));
    }
}

/// A neighbor that a command locks during the move no longer moves, so the move snaps to it, until it is unlocked.
#[test]
fn a_move_snaps_to_a_neighbor_locked_on_the_way() {
    use vectorcraft_doc::{Appearance, Node};

    let (mut d, id) = doc_with_rect();
    // The center of the default page, (250, 250), is 1 pt from where the move puts the center of the selection.
    d.artboards[0].rect = Rect::new(0.0, 0.0, 1000.0, 1000.0);
    let neighbor = d.alloc_id();
    let path = craft_geom::shapes::rectangle(Rect::new(200.0, 200.0, 300.0, 300.0));
    d.insert(Some(d.layers[0].id), 1, Node::path(neighbor, path, Appearance::default_art())).unwrap();
    let mut locked = d.clone();
    locked.node_mut(neighbor).unwrap().locked = true;
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let smart = ToolContext { snap_moved_nearest: false, snap_moved_tangent: false, ..cx(&d, &s, &p) };
    let point = ToolContext { smart_guides: false, ..smart };
    let (held, by) = (Point::new(200.0, 200.0), Vec2::new(99.0, 99.0));
    for context in [&smart, &point] {
        let mut snap = MoveSnap::with_neighbors(context, false, vec![neighbor]);
        for (revision, doc, to) in [(1, &d, by), (2, &locked, Vec2::new(100.0, 100.0)), (3, &d, by)] {
            let now = ToolContext { doc, interaction_doc: Some(doc), interaction_base: Some((&s, revision)), ..*context };
            assert_eq!(snap.snap(&now, held, by, false).0, to, "revision {revision}");
        }
    }
}

/// A shape that changes with the move is no object to space the selection evenly with either: 21 pt after a square
/// that stands 20 pt after another, the selection goes to 20 pt only when that square stays.
#[test]
fn a_move_is_not_spaced_evenly_with_a_neighbor_that_moves_too() {
    use vectorcraft_doc::{Appearance, Document, Node};

    let mut d = Document::new(500.0, 500.0);
    let [_, neighbor, id] = [(20.0, 300.0), (80.0, 300.0), (271.0, 311.0)].map(|(x, y)| {
        let id = d.alloc_id();
        let path = craft_geom::shapes::rectangle(Rect::new(x, y, x + 40.0, y + 40.0));
        d.insert(Some(d.layers[0].id), 0, Node::path(id, path, Appearance::default_art())).unwrap();
        id
    });
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let c = ToolContext { spacing_guides: true, snap_moved_nearest: false, snap_moved_tangent: false, ..cx(&d, &s, &p) };
    let (held, by, even) = (Point::new(285.0, 325.0), Vec2::new(-130.0, 0.0), Vec2::new(-131.0, 0.0));
    assert_eq!(MoveSnap::new(&c).snap(&c, held, by, false).0, even, "the square stays");
    let mut snap = MoveSnap::with_neighbors(&c, false, vec![neighbor]);
    assert_eq!(snap.snap(&c, held, by, false), (by, vec![]), "the square moves too");
    assert_eq!(snap.snap(&c, held, by, true).0, even, "a copy leaves the square");
}

/// A moved selection lines up with a guide object, and the point it is held by lands on its anchors
/// and edges, until the guides are hidden, before the move or during it: with Smart Guides or Snap
/// to Point, moved or copied, freely or along Shift's line.
#[test]
fn a_move_leaves_hidden_guide_objects_alone() {
    let (mut d, id) = doc_with_rect();
    let corner = Point::new(310.0, 320.0);
    let triangle = [corner, Point::new(410.0, 380.0), Point::new(330.0, 440.0)];
    add_guide_object(&mut d, craft_geom::PathData::single(craft_geom::SubPath::polyline(&triangle, true)));
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 550.0));
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let smart = cx(&d, &s, &p);
    let points = ToolContext { smart_guides: false, ..smart };
    let held = Point::new(100.0, 100.0);
    // The held corner 1.4 pt from the guide object's anchor, the left side 2 pt from its left edge,
    // and the held corner beside its first edge.
    let onto_anchor = corner + Vec2::new(1.0, 1.0) - held;
    let beside = Vec2::new(212.0, 60.0);
    let on_edge = corner.lerp(triangle[1], 0.3) + Vec2::new(-1.0, 1.7) - held;
    for (shown, by_anchor, by) in [(&smart, false, onto_anchor), (&smart, false, beside), (&smart, true, on_edge), (&points, false, onto_anchor)] {
        let gather = |c: &ToolContext| if by_anchor { MoveSnap::by_anchor(c) } else { MoveSnap::new(c) };
        let hidden = guides_hidden(shown);
        for copy in [false, true] {
            let mut snap = gather(shown);
            assert_ne!(snap.snap(shown, held, by, copy).0, by, "shown: {by:?}, copy {copy}");
            assert_eq!(snap.snap(&hidden, held, by, copy), (by, vec![]), "hidden during the move: {by:?}, copy {copy}");
            assert_ne!(snap.snap(shown, held, by, copy).0, by, "shown again: {by:?}, copy {copy}");
            let mut snap = gather(&hidden);
            assert_eq!(snap.snap(&hidden, held, by, copy), (by, vec![]), "hidden before it: {by:?}, copy {copy}");
            assert_ne!(snap.snap(shown, held, by, copy).0, by, "shown during the move: {by:?}, copy {copy}");
        }
    }
    let level = Vec2::new(212.0, 0.0);
    let mut snap = MoveSnap::new(&smart);
    assert_eq!(snap.snap_along(&smart, held, level, false).0, Vec2::new(210.0, 0.0));
    assert_eq!(snap.snap_along(&guides_hidden(&smart), held, level, false), (level, vec![]));
    assert_eq!(snap.snap_along(&smart, held, level, false).0, Vec2::new(210.0, 0.0));
    // A ruler guide pulls while it shows, locked or not, freely and along Shift's line.
    let towards_ruler = Vec2::new(449.0, 0.0);
    for shown in [&smart, &points] {
        let locked = ToolContext { guides_pickable: false, ..*shown };
        let mut snap = MoveSnap::new(shown);
        for (c, x) in [(shown, 450.0), (&guides_hidden(shown), towards_ruler.x), (&locked, 450.0)] {
            assert_eq!(snap.snap(c, held, towards_ruler, false).0.x, x);
            assert_eq!(snap.snap_along(c, held, towards_ruler, false).0.x, x);
        }
        assert_eq!(MoveSnap::new(&locked).snap(&locked, held, towards_ruler, false).0.x, 450.0, "locked before the move");
    }
}

/// #2054: with Smart Guides off, View › Snap to Point lands a dragged handle on another
/// object's anchor or a ruler guide within its distance (2 px); with Smart Guides on, the
/// ruler guides still pull it within the Snapping Tolerance (4 px), as a move does (#1534).
#[test]
fn handle_drag_snaps_to_anchors_and_ruler_guides_with_snap_to_point() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, id) = doc_with_rect();
    let l = d.layers[0].id;
    let other = d.alloc_id();
    let sq = craft_geom::shapes::rectangle(Rect::new(250.0, 250.0, 300.0, 300.0));
    d.insert(Some(l), 1, Node::path(other, sq, Appearance::default_art())).unwrap();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 230.5));
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let drag = |c: &ToolContext, from: (f64, f64), to: (f64, f64)| {
        let mut t = SelectionTool::default();
        t.pointer(c, &ev(PointerKind::Down, from.0, from.1));
        scaled(&t.pointer(c, &ev(PointerKind::Drag, to.0, to.1)))
    };
    let off = ToolContext { smart_guides: false, ..cx(&d, &s, &p) };
    assert!(off.snap_to_point);
    // The corner, 1.4 px from the other square's corner, lands on it.
    let r = drag(&off, (200.0, 200.0), (249.0, 251.0));
    assert!(near(r, Rect::new(100.0, 100.0, 250.0, 250.0)), "{r:?}");
    // The right side, 1 px from the ruler guide, lands on it.
    let r = drag(&off, (200.0, 150.0), (231.5, 150.0));
    assert!(near(r, Rect::new(100.0, 100.0, 230.5, 200.0)), "{r:?}");
    // Snap to Point off: the side follows the pointer.
    let r = drag(&ToolContext { snap_to_point: false, ..off }, (200.0, 150.0), (231.5, 150.0));
    assert!(near(r, Rect::new(100.0, 100.0, 231.5, 200.0)), "{r:?}");
    // Smart Guides on: the ruler guide, 2.5 px away, pulls the side too.
    let r = drag(&cx(&d, &s, &p), (200.0, 150.0), (233.0, 150.0));
    assert!(near(r, Rect::new(100.0, 100.0, 230.5, 200.0)), "{r:?}");
    // Lock Guides leaves it pulling, and hiding the guides does not.
    let r = drag(&ToolContext { guides_pickable: false, ..off }, (200.0, 150.0), (231.5, 150.0));
    assert!(near(r, Rect::new(100.0, 100.0, 230.5, 200.0)), "locked: {r:?}");
    let r = drag(&guides_hidden(&off), (200.0, 150.0), (231.5, 150.0));
    assert!(near(r, Rect::new(100.0, 100.0, 231.5, 200.0)), "hidden: {r:?}");
}

/// #1745: Cmd/Ctrl pressed during a handle drag suspends its snapping while it is down, as for a
/// move; one that lent the tool for the gesture does not.
#[test]
fn cmd_pressed_during_a_handle_drag_suspends_snapping() {
    let (mut d, id) = doc_with_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 230.5));
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = cx(&d, &s, &p);
    let cmd = Mods { cmd: true, ..Mods::default() };
    let right = |t: &mut SelectionTool, m: Mods| scaled(&t.pointer(&c, &ev(PointerKind::Drag, 232.0, 150.0).with_mods(m))).x1;
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Down, 200.0, 150.0));
    assert!((right(&mut t, cmd) - 232.0).abs() < 1e-9, "follows the pointer");
    assert!((right(&mut t, Mods::default()) - 230.5).abs() < 1e-9, "onto the guide");
    let mut t = SelectionTool::default();
    t.set_option("lentByCmd", &json!(true));
    t.pointer(&c, &ev(PointerKind::Down, 200.0, 150.0));
    assert!((right(&mut t, cmd) - 230.5).abs() < 1e-9, "a lent tool's Cmd/Ctrl keeps snapping");
}

/// Smart Guides › Measurement Labels, Transform Tools and Snapping Tolerance (#394): the
/// readouts while moving and while scaling each follow their option; the tolerance sets how
/// far a dragged handle is pulled.
#[test]
fn smart_guide_display_preferences_drive_the_readouts_and_the_pull() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    d.insert(Some(l), 1, Node::path(id, craft_geom::shapes::rectangle(Rect::new(250.0, 100.0, 300.0, 150.0)), Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let measures = |t: &SelectionTool, c: &ToolContext| t.overlays(c).iter().filter(|o| matches!(o, Overlay::Measure { .. })).count();
    let height = |a: &[Action]| {
        let Action::Preview(_, v) = &a[0] else { panic!("{a:?}") };
        v["matrix"][3].as_f64().unwrap() * 50.0
    };
    // Moving: the offset readout is a measurement label.
    for on in [true, false] {
        let c = ToolContext { measurement_labels: on, ..cx(&d, &s, &p) };
        let mut t = SelectionTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 275.0, 125.0));
        t.pointer(&c, &ev(PointerKind::Drag, 285.0, 135.0));
        assert_eq!(measures(&t, &c), usize::from(on), "measurement labels {on}");
        t.pointer(&c, &ev(PointerKind::Up, 285.0, 135.0));
    }
    // Scaling by a handle: the size readout belongs to Transform Tools.
    for on in [true, false] {
        let c = ToolContext { transform_tools_guides: on, ..cx(&d, &s, &p) };
        let mut t = SelectionTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 275.0, 150.0));
        t.pointer(&c, &ev(PointerKind::Drag, 275.0, 180.0));
        assert_eq!(measures(&t, &c), usize::from(on), "transform tools {on}");
        t.pointer(&c, &ev(PointerKind::Up, 275.0, 180.0));
    }
    // Snapping Tolerance: 6 px from the neighbour's bottom edge is beyond 4, within 8.
    for (tol, want) in [(4.0, 94.0), (8.0, 100.0), (0.0, 94.0)] {
        let c = ToolContext { snapping_tolerance: tol, ..cx(&d, &s, &p) };
        let mut t = SelectionTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 275.0, 150.0));
        let a = t.pointer(&c, &ev(PointerKind::Drag, 275.0, 194.0));
        assert!((height(&a) - want).abs() < 1e-9, "tolerance {tol}: {a:?}");
        t.pointer(&c, &ev(PointerKind::Up, 275.0, 194.0));
    }
}

#[test]
fn handle_drag_of_a_turned_box_snaps_on_the_page() {
    use vectorcraft_doc::{Appearance, Node};
    let matrix = |a: &[Action]| {
        let Action::Preview(_, v) = &a[0] else { panic!("{a:?}") };
        let m: Vec<f64> = v["matrix"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        Affine::new([m[0], m[1], m[2], m[3], m[4], m[5]])
    };
    // A 50 pt square beside the 100..200 rect, turned about its centre (275, 125).
    for (turn, low) in [(90.0_f64, 150.0), (45.0, 125.0 + 25.0 * std::f64::consts::SQRT_2)] {
        let (mut d, _) = doc_with_rect();
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let r = Rect::new(250.0, 100.0, 300.0, 150.0);
        d.insert(Some(l), 1, Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art())).unwrap();
        let c = Point::new(275.0, 125.0);
        d.node_mut(id)
            .unwrap()
            .transform(Affine::translate(c.to_vec2()) * Affine::rotate(turn.to_radians()) * Affine::translate(-c.to_vec2()), false);
        let mut s = Selection::default();
        s.add(id);
        let p = paint();
        let cx = cx(&d, &s, &p);
        let bx = selection_box(&cx).unwrap();
        assert_ne!(bx.angle, 0.0);
        // The handle at the lowest point of the shape: a side at 90°, a corner at 45°.
        let grab = Point::new(275.0, low);
        assert!(Handle::ALL.iter().any(|h| (bx.to_doc() * h.pos(bx.rect)).distance(grab) < 1e-6), "{bx:?}");
        let mut t = SelectionTool::default();
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, grab.x, grab.y)), vec![Action::Begin("Scale".into())]);
        // Dragged near the neighbour's bottom edge (y = 200), it lands on it.
        let a = t.pointer(&cx, &ev(PointerKind::Drag, 275.0, 197.0));
        let landed = matrix(&a) * grab;
        assert!((landed.y - 200.0).abs() < 1e-6 && (landed.x - 275.0).abs() < 1e-6, "{turn}: {landed:?}");
        assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Line { .. })));
        t.pointer(&cx, &ev(PointerKind::Up, 275.0, 197.0));
    }
}

#[test]
fn handle_drag_on_area_type_resizes_its_frame() {
    let (d, text) = doc_with_area_type();
    let p = paint();
    let mut s = Selection::default();
    s.add(text);
    let cx1 = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    // Bottom-right handle of the 120 × 40 frame at (300, 300).
    assert_eq!(t.pointer(&cx1, &ev(PointerKind::Down, 420.0, 340.0)), vec![Action::Begin("Resize Type Area".into())]);
    let a = t.pointer(&cx1, &ev(PointerKind::Drag, 460.0, 400.0));
    assert!(matches!(&a[0], Action::Preview(c, v) if c == "object.transform" && v["typeAreas"] == true), "{a:?}");
    assert_eq!(t.pointer(&cx1, &ev(PointerKind::Up, 460.0, 400.0)), vec![Action::Commit]);
    // With another object the step is a scale, still resizing the type area.
    let rect = d.layers[0].children().unwrap()[0].id;
    s.add(rect);
    let cx2 = cx(&d, &s, &p);
    assert_eq!(t.pointer(&cx2, &ev(PointerKind::Down, 420.0, 340.0)), vec![Action::Begin("Scale".into())]);
    let a = t.pointer(&cx2, &ev(PointerKind::Drag, 460.0, 400.0));
    assert!(matches!(&a[0], Action::Preview(_, v) if v["typeAreas"] == true), "{a:?}");
    t.pointer(&cx2, &ev(PointerKind::Up, 460.0, 400.0));
    // Without area type the drag scales as before.
    let mut s = Selection::default();
    s.add(rect);
    let cx3 = cx(&d, &s, &p);
    t.pointer(&cx3, &ev(PointerKind::Down, 200.0, 200.0));
    let a = t.pointer(&cx3, &ev(PointerKind::Drag, 300.0, 300.0));
    assert!(matches!(&a[0], Action::Preview(_, v) if v.get("typeAreas").is_none()), "{a:?}");
}

#[test]
fn turned_box_handles_turn_and_scale_along_the_object() {
    let (mut d, id) = doc_with_rect();
    let c = Point::new(150.0, 150.0);
    let turn = Affine::translate(c.to_vec2()) * Affine::rotate(-std::f64::consts::FRAC_PI_4) * Affine::translate(-c.to_vec2());
    d.node_mut(id).unwrap().transform(turn, false);
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    // The Right handle sits up and to the right, where a diagonal cursor fits it.
    let k = 50.0 * std::f64::consts::FRAC_1_SQRT_2;
    let right = Point::new(150.0 + k, 150.0 - k);
    let mut t = SelectionTool::default();
    assert_eq!(t.cursor(&cx, right, Mods::default()), Cursor::ResizeNeSw);
    // The page box's corner is no handle any more.
    assert_ne!(t.cursor(&cx, Point::new(150.0 + 2.0 * k, 150.0 - 2.0 * k), Mods::default()), Cursor::ResizeNeSw);
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, right.x, right.y)), vec![Action::Begin("Scale".into())]);
    let a = t.pointer(&cx, &ev(PointerKind::Drag, right.x + k, right.y - k));
    let Action::Preview(_, v) = &a[0] else { panic!("{a:?}") };
    // Doubling the width along 45° about the left side: the left handle stays put.
    let m: Vec<f64> = v["matrix"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
    let m = Affine::new([m[0], m[1], m[2], m[3], m[4], m[5]]);
    let left = Point::new(150.0 - k, 150.0 + k);
    assert!((m * left).distance(left) < 1e-9);
    assert!((m * right).distance(Point::new(right.x + k, right.y - k)) < 1e-9);
}

#[test]
fn click_empty_deselects() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 400.0, 400.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 400.0, 400.0)), vec![Action::Exec("select.none".into(), json!({}))]);
}

/// [`doc_with_area_type`] with more text than its frame holds, selected; the rectangle's id and
/// where the frame's out port is.
fn overflowing_area_type() -> (vectorcraft_doc::Document, NodeId, NodeId, Point) {
    let (mut d, id) = doc_with_area_type();
    let rect = d.children(Some(d.layers[0].id)).unwrap()[0].id;
    let Some(vectorcraft_doc::NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("not text") };
    let style = vectorcraft_doc::CharStyle { size: 20.0, ..Default::default() };
    t.runs = vec![vectorcraft_doc::TextRun::new("Words that fill more than the frame holds. ".repeat(20), style)];
    // On the frame's right side, above its bottom-right corner (120 × 40 at 100%).
    let port = t.xf * Point::new(120.0, 40.0 - crate::text::PORT_RISE_PX);
    (d, id, rect, port)
}

/// Type on a path whose text overflows has its out port just past its end bracket, along the
/// path: a click there loads the pointer with its text, as area type's does.
#[test]
fn the_out_port_of_type_on_a_path_loads_its_text() {
    let (mut d, id) = doc_with_area_type();
    let Some(vectorcraft_doc::NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("not text") };
    let line = craft_geom::kurbo::Line::new((0.0, 200.0), (100.0, 200.0));
    t.kind = vectorcraft_doc::TextKind::OnPath {
        path: craft_geom::PathData::from_bezpath(&craft_geom::kurbo::Shape::to_path(&line, 0.1)),
        start: 0.0,
        end: Some(0.8),
    };
    t.xf = craft_geom::Affine::IDENTITY;
    t.runs = vec![vectorcraft_doc::TextRun::new("Words that run past the end of the path. ".repeat(5), vectorcraft_doc::CharStyle::default())];
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    // The end bracket stands at 80, 200; the port past it, along the path.
    let port = Point::new(80.0 + crate::text::PORT_RISE_PX, 200.0);
    assert!(t.pointer(&cx, &ev(PointerKind::Down, port.x, port.y)).is_empty());
    assert!(t.pointer(&cx, &ev(PointerKind::Up, port.x, port.y)).is_empty());
    assert_eq!(t.cursor(&cx, Point::new(30.0, 420.0), Mods::default()), Cursor::LoadedText);
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 30.0, 420.0)).is_empty());
    assert_eq!(
        t.pointer(&cx, &ev(PointerKind::Up, 30.0, 420.0)),
        vec![Action::Exec("text.thread.add".into(), json!({"from": id.0, "at": [30.0, 420.0]}))]
    );
}

/// #2572: a click on the out port loads the pointer with the text; a click on empty canvas then
/// threads it into a new frame there, a click on a closed path into the path, a drag into the
/// rectangle it draws.
#[test]
fn a_click_on_the_out_port_loads_the_text_and_the_next_click_or_drag_threads_it() {
    let (d, id, rect, port) = overflowing_area_type();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    let thread = |params: Value| vec![Action::Exec("text.thread.add".into(), params)];
    let load = |t: &mut SelectionTool| {
        assert!(t.pointer(&cx, &ev(PointerKind::Down, port.x, port.y)).is_empty());
        assert!(t.pointer(&cx, &ev(PointerKind::Up, port.x, port.y)).is_empty());
        assert_eq!(t.cursor(&cx, Point::new(30.0, 420.0), Mods::default()), Cursor::LoadedText);
    };
    load(&mut t);
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 30.0, 420.0)).is_empty());
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 30.0, 420.0)), thread(json!({"from": id.0, "at": [30.0, 420.0]})));
    assert_ne!(t.cursor(&cx, Point::new(30.0, 420.0), Mods::default()), Cursor::LoadedText, "the text is placed");
    load(&mut t);
    t.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 150.0, 150.0)), thread(json!({"from": id.0, "to": rect.0})));
    load(&mut t);
    t.pointer(&cx, &ev(PointerKind::Down, 20.0, 20.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 80.0, 90.0));
    assert!(t.overlays(&cx).contains(&Overlay::Marquee(Rect::new(20.0, 20.0, 80.0, 90.0))), "the new frame's outline");
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 80.0, 90.0)), thread(json!({"from": id.0, "rect": [20.0, 20.0, 60.0, 70.0]})));
    // The bounding box's corner handle below the port still resizes the frame.
    let corner = Point::new(port.x, port.y + crate::text::PORT_RISE_PX);
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, corner.x, corner.y)), vec![Action::Begin("Resize Type Area".into())]);
}

/// Loaded text shows the link cursor over an object a click threads it into (a closed path,
/// area type in no thread), and the loaded text elsewhere: empty canvas, an open path, point type,
/// the frame it came from and a frame already in a thread, where a click makes a new frame
/// instead. Held down on a target, the press keeps the link cursor until its drag draws a frame;
/// placing the text or Escape ends both.
#[test]
fn loaded_text_shows_the_link_cursor_where_a_click_threads_it_into_the_object() {
    use craft_geom::shapes;
    use vectorcraft_doc::{Node, NodeKind, TextKind, TextObject};
    let (mut d, id, rect, port) = overflowing_area_type();
    let l = d.layers[0].id;
    let add = |d: &mut vectorcraft_doc::Document, n: NodeKind| {
        let nid = d.alloc_id();
        d.insert(Some(l), 0, Node::new(nid, n)).unwrap();
        nid
    };
    let area = |x: f64, y: f64| {
        let mut t = TextObject::point(Point::new(x, y), "", Default::default());
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 40.0)) };
        NodeKind::Text(Box::new(t))
    };
    let free = add(&mut d, area(300.0, 100.0));
    let threaded = add(&mut d, area(100.0, 380.0));
    let next = add(&mut d, area(250.0, 440.0));
    d.text_threads.push(vec![threaded, next]);
    let line = craft_geom::kurbo::Line::new((50.0, 250.0), (250.0, 250.0));
    let open = Node::path(
        d.alloc_id(),
        craft_geom::PathData::from_bezpath(&craft_geom::kurbo::Shape::to_path(&line, 0.1)),
        vectorcraft_doc::Appearance::default_art(),
    );
    d.insert(Some(l), 0, open).unwrap();
    let point = TextObject::point(Point::new(40.0, 480.0), "Point", Default::default());
    let point_at = point.bounds().expect("point type has bounds").center();
    add(&mut d, NodeKind::Text(Box::new(point)));
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    let load = |t: &mut SelectionTool| {
        t.pointer(&cx, &ev(PointerKind::Down, port.x, port.y));
        t.pointer(&cx, &ev(PointerKind::Up, port.x, port.y));
    };
    let at = |t: &SelectionTool, x: f64, y: f64| t.cursor(&cx, Point::new(x, y), Mods::default());
    let thread = |params: Value| vec![Action::Exec("text.thread.add".into(), params)];
    load(&mut t);
    assert_eq!(at(&t, 150.0, 150.0), Cursor::LoadedTextLink, "a closed path");
    assert_eq!(at(&t, 360.0, 120.0), Cursor::LoadedTextLink, "area type in no thread");
    assert_eq!(at(&t, 30.0, 420.0), Cursor::LoadedText, "empty canvas");
    assert_eq!(at(&t, 150.0, 250.0), Cursor::LoadedText, "an open path");
    assert_eq!(at(&t, point_at.x, point_at.y), Cursor::LoadedText, "point type");
    assert_eq!(at(&t, 360.0, 320.0), Cursor::LoadedText, "the frame the text came from");
    assert_eq!(at(&t, 160.0, 400.0), Cursor::LoadedText, "a frame already in a thread");
    // A click where the pointer shows the loaded text makes a new frame there.
    t.pointer(&cx, &ev(PointerKind::Down, 160.0, 400.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 160.0, 400.0)), thread(json!({"from": id.0, "at": [160.0, 400.0]})));
    load(&mut t);
    t.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0));
    assert_eq!(at(&t, 150.0, 150.0), Cursor::LoadedTextLink, "held down on the path");
    t.pointer(&cx, &ev(PointerKind::Drag, 151.0, 151.0));
    assert_eq!(at(&t, 151.0, 151.0), Cursor::LoadedTextLink, "a drag too small to draw a frame");
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 151.0, 151.0)), thread(json!({"from": id.0, "to": rect.0})));
    assert!(!matches!(at(&t, 150.0, 150.0), Cursor::LoadedText | Cursor::LoadedTextLink), "the text is placed");
    load(&mut t);
    t.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 230.0, 240.0));
    assert_eq!(at(&t, 230.0, 240.0), Cursor::LoadedText, "the drag draws a new frame");
    t.pointer(&cx, &ev(PointerKind::Up, 230.0, 240.0));
    load(&mut t);
    t.pointer(&cx, &ev(PointerKind::Down, 360.0, 120.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 360.0, 120.0)), thread(json!({"from": id.0, "to": free.0})));
    load(&mut t);
    assert!(t.key(&cx, ToolKey::Escape, Mods::default()).is_empty());
    assert!(!matches!(at(&t, 150.0, 150.0), Cursor::LoadedText | Cursor::LoadedTextLink), "Escape drops the text");
}

/// In an isolated compound path, loaded text shows no link cursor over a member path, which
/// `text.thread.add` does not take for `to`: a click there makes a new frame.
#[test]
fn loaded_text_shows_no_link_cursor_over_a_compound_paths_member() {
    use vectorcraft_doc::{Appearance, Node, NodeKind};
    let (mut d, id, _, port) = overflowing_area_type();
    let l = d.layers[0].id;
    let (c, member) = (d.alloc_id(), d.alloc_id());
    let path = Node::path(member, craft_geom::shapes::rectangle(Rect::new(300.0, 100.0, 400.0, 200.0)), Appearance::default_art());
    let mut compound = Node::new(c, NodeKind::Compound { children: vec![std::sync::Arc::new(path)], rule: Default::default() });
    compound.appearance = Appearance::default_art().into();
    d.insert(Some(l), 0, compound).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = ToolContext { isolation: Some(c), ..cx(&d, &s, &p) };
    let mut t = SelectionTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, port.x, port.y));
    t.pointer(&cx, &ev(PointerKind::Up, port.x, port.y));
    assert_eq!(t.cursor(&cx, Point::new(350.0, 150.0), Mods::default()), Cursor::LoadedText);
    t.pointer(&cx, &ev(PointerKind::Down, 350.0, 150.0));
    assert_eq!(
        t.pointer(&cx, &ev(PointerKind::Up, 350.0, 150.0)),
        vec![Action::Exec("text.thread.add".into(), json!({"from": id.0, "at": [350.0, 150.0]}))]
    );
}

/// Loaded text clicked just inside a layer's clipping mask, where art is drawn over the mask's
/// edge, threads into that art, not into the unpainted mask: placing text acts on what is drawn,
/// so it takes the ordinary hit, not the selection tools' clipping-path outline.
#[test]
fn loaded_text_threads_into_the_art_on_a_layer_masks_edge() {
    let (mut d, id, _, port) = overflowing_area_type();
    let art = d.alloc_id();
    let picture = vectorcraft_doc::Node::path(
        art,
        craft_geom::shapes::rectangle(Rect::new(350.0, 350.0, 550.0, 550.0)),
        vectorcraft_doc::Appearance::default_art(),
    );
    add_masked_layer(&mut d, Rect::new(400.0, 400.0, 500.0, 500.0), picture);
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    assert!(cx.selection_hit_options().clip_outlines, "the selection tools would take the mask here");
    let mut t = SelectionTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, port.x, port.y));
    t.pointer(&cx, &ev(PointerKind::Up, port.x, port.y));
    t.pointer(&cx, &ev(PointerKind::Down, 498.5, 450.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 498.5, 450.0)), vec![Action::Exec("text.thread.add".into(), json!({"from": id.0, "to": art.0}))]);
}

/// A double-click on type where a layer's clipping mask edge runs through it edits the type,
/// though a press there selects the mask: what a double-click edits is what is drawn.
#[test]
fn a_double_click_on_type_at_a_layer_masks_edge_edits_it() {
    let (d, _, at) = doc_with_type_on_a_layer_masks_edge();
    let (s, p) = (Selection::default(), paint());
    let a = SelectionTool::default().pointer(&cx(&d, &s, &p), &ev(PointerKind::DoubleClick, at.x, at.y));
    assert_eq!(a, vec![Action::SwitchTool("type".into())]);
}

/// A Cmd/Ctrl+Shift double-click releases a guide path where it crosses a layer's clipping
/// mask edge (its left side, x = 450, just inside the mask's bottom): the mask, unpainted and
/// never a guide, doesn't stand in front of it.
#[test]
fn a_guide_on_a_layer_masks_edge_is_released() {
    let (mut d, _) = doc_with_rect();
    let id = d.alloc_id();
    let mut guide_path = vectorcraft_doc::Node::path(id, craft_geom::shapes::rectangle(Rect::new(450.0, 350.0, 550.0, 550.0)), Default::default());
    let vectorcraft_doc::NodeKind::Path { guide, .. } = &mut guide_path.kind else { panic!("a path") };
    *guide = true;
    add_masked_layer(&mut d, Rect::new(400.0, 400.0, 500.0, 500.0), guide_path);
    let (s, p) = (Selection::default(), paint());
    let both = Mods { cmd: true, shift: true, ..Mods::default() };
    let a = SelectionTool::default().pointer(&cx(&d, &s, &p), &ev(PointerKind::DoubleClick, 450.0, 498.5).with_mods(both));
    assert_eq!(a, vec![Action::Exec("view.guides.release".into(), json!({"ids": [id.0]}))]);
}

/// Escape drops the loaded text, and the next click is an ordinary one.
#[test]
fn escape_drops_the_loaded_text() {
    let (d, id, _, port) = overflowing_area_type();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, port.x, port.y));
    t.pointer(&cx, &ev(PointerKind::Up, port.x, port.y));
    assert!(t.claims_key(&cx, ToolKey::Escape), "Escape is the loaded pointer's");
    assert!(t.key(&cx, ToolKey::Escape, Mods::default()).is_empty());
    assert!(!t.claims_key(&cx, ToolKey::Escape));
    assert_ne!(t.cursor(&cx, Point::new(30.0, 420.0), Mods::default()), Cursor::LoadedText);
    t.pointer(&cx, &ev(PointerKind::Down, 30.0, 420.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 30.0, 420.0)), vec![Action::Exec("select.none".into(), json!({}))]);
}

/// A dropped press with the pointer loaded with text threads nothing, and the text stays loaded:
/// the next click threads it. A dropped press on the port loads no text.
#[test]
fn a_dropped_press_keeps_the_text_loaded() {
    let (d, id, _, port) = overflowing_area_type();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, port.x, port.y));
    t.drop_press(&cx);
    t.pointer(&cx, &ev(PointerKind::Up, port.x, port.y));
    assert_ne!(t.cursor(&cx, Point::new(30.0, 420.0), Mods::default()), Cursor::LoadedText, "the dropped press loads no text");
    t.pointer(&cx, &ev(PointerKind::Down, port.x, port.y));
    t.pointer(&cx, &ev(PointerKind::Up, port.x, port.y));
    // The engine sends the release after the drop.
    t.pointer(&cx, &ev(PointerKind::Down, 20.0, 20.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 80.0, 90.0));
    assert!(t.drop_press(&cx).is_empty());
    assert!(t.pointer(&cx, &ev(PointerKind::Up, 80.0, 90.0)).is_empty(), "the release threads nothing");
    assert!(
        !t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Marquee(_) | Overlay::SelectionMarquee { .. })),
        "the new frame's outline is removed"
    );
    assert_eq!(t.cursor(&cx, Point::new(30.0, 420.0), Mods::default()), Cursor::LoadedText);
    // A press on the port that loaded the text puts it down; dropped, it leaves the text loaded.
    t.pointer(&cx, &ev(PointerKind::Down, port.x, port.y));
    assert!(t.drop_press(&cx).is_empty());
    t.pointer(&cx, &ev(PointerKind::Up, port.x, port.y));
    assert_eq!(t.cursor(&cx, Point::new(30.0, 420.0), Mods::default()), Cursor::LoadedText, "a dropped press on the port");
    t.pointer(&cx, &ev(PointerKind::Down, 30.0, 420.0));
    assert_eq!(
        t.pointer(&cx, &ev(PointerKind::Up, 30.0, 420.0)),
        vec![Action::Exec("text.thread.add".into(), json!({"from": id.0, "at": [30.0, 420.0]}))]
    );
}

/// The loaded text is dropped when a command locks or hides the type it came from, also while the button that places
/// the text is down: the release threads nothing.
#[test]
fn text_loaded_from_type_that_is_locked_or_hidden_is_dropped() {
    let (d, id, _, port) = overflowing_area_type();
    let (mut locked, mut hidden) = (d.clone(), d.clone());
    locked.node_mut(id).unwrap().locked = true;
    hidden.node_mut(id).unwrap().visible = false;
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let before = cx(&d, &s, &p);
    for (case, changed) in [("locked", &locked), ("hidden", &hidden)] {
        let after = cx(changed, &s, &p);
        let mut t = SelectionTool::default();
        for pressed in [false, true] {
            t.pointer(&before, &ev(PointerKind::Down, port.x, port.y));
            t.pointer(&before, &ev(PointerKind::Up, port.x, port.y));
            assert!(t.holds_loaded_text(), "{case}: loaded");
            if pressed {
                t.pointer(&before, &ev(PointerKind::Down, 30.0, 420.0));
                assert_eq!(t.pointer(&after, &ev(PointerKind::Up, 30.0, 420.0)), vec![], "{case}: the release threads nothing");
            } else {
                assert_eq!(t.after_command(&after), vec![], "{case}");
            }
            assert!(!t.holds_loaded_text() && !t.busy(), "{case}, pressed {pressed}: the text is dropped");
        }
    }
}

/// [`doc_with_area_type`], its text fitting its frame; where its in and out ports are.
fn fitting_area_type() -> (vectorcraft_doc::Document, NodeId, Point, Point) {
    let (d, id) = doc_with_area_type();
    let Some(vectorcraft_doc::NodeKind::Text(t)) = d.node(id).map(|n| &n.kind) else { panic!("not text") };
    assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).overflow, "the text fits");
    // On the left side below the top-left corner, on the right side above the bottom-right one.
    let (input, output) = (t.xf * Point::new(0.0, crate::text::PORT_RISE_PX), t.xf * Point::new(120.0, 40.0 - crate::text::PORT_RISE_PX));
    (d, id, input, output)
}

/// #2572: selected area type has both ports to click whether its text fits or not; other
/// points of its frame, and type that isn't selected, have none.
#[test]
fn every_selected_area_type_has_an_in_and_an_out_port() {
    use crate::text::{Port, port_at};
    let (d, id, input, output) = fitting_area_type();
    let p = paint();
    let mut s = Selection::default();
    assert_eq!(port_at(&cx(&d, &s, &p), output), None, "not selected");
    s.set([id]);
    let cx = cx(&d, &s, &p);
    assert_eq!(port_at(&cx, output), Some((id, Port::Out)));
    assert_eq!(port_at(&cx, input), Some((id, Port::In)));
    assert_eq!(port_at(&cx, Point::new(input.x + 4.0, input.y + 4.0)), Some((id, Port::In)), "the box around it");
    assert_eq!(port_at(&cx, Point::new(input.x + 12.0, input.y)), None);
    assert_eq!(port_at(&cx, Point::new(output.x, output.y + crate::text::PORT_RISE_PX)), None, "the corner");
}

/// #2572: a click on the out port of type that fits loads its text as well; the next click
/// threads it into a new frame after it.
#[test]
fn a_click_on_the_out_port_of_type_that_fits_starts_threading() {
    let (d, id, _, output) = fitting_area_type();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    assert!(t.pointer(&cx, &ev(PointerKind::Down, output.x, output.y)).is_empty());
    assert!(t.pointer(&cx, &ev(PointerKind::Up, output.x, output.y)).is_empty());
    assert_eq!(t.cursor(&cx, Point::new(30.0, 420.0), Mods::default()), Cursor::LoadedText);
    t.pointer(&cx, &ev(PointerKind::Down, 30.0, 420.0));
    assert_eq!(
        t.pointer(&cx, &ev(PointerKind::Up, 30.0, 420.0)),
        vec![Action::Exec("text.thread.add".into(), json!({"from": id.0, "at": [30.0, 420.0]}))]
    );
}

/// #2572: a click on the in port loads the text to thread backwards: the next click on empty
/// canvas, on a closed path or a drag makes the frame the story flows from into this one
/// (`before`). The corner handle above the in port still resizes the frame.
#[test]
fn a_click_on_the_in_port_threads_into_a_frame_before_it() {
    let (d, id, input, _) = fitting_area_type();
    let rect = d.children(Some(d.layers[0].id)).unwrap()[0].id;
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    let thread = |params: Value| vec![Action::Exec("text.thread.add".into(), params)];
    let load = |t: &mut SelectionTool| {
        assert!(t.pointer(&cx, &ev(PointerKind::Down, input.x, input.y)).is_empty());
        assert!(t.pointer(&cx, &ev(PointerKind::Up, input.x, input.y)).is_empty());
        assert_eq!(t.cursor(&cx, Point::new(30.0, 420.0), Mods::default()), Cursor::LoadedText);
    };
    load(&mut t);
    t.pointer(&cx, &ev(PointerKind::Down, 30.0, 420.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 30.0, 420.0)), thread(json!({"from": id.0, "at": [30.0, 420.0], "before": true})));
    load(&mut t);
    t.pointer(&cx, &ev(PointerKind::Down, 150.0, 150.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 150.0, 150.0)), thread(json!({"from": id.0, "to": rect.0, "before": true})));
    load(&mut t);
    t.pointer(&cx, &ev(PointerKind::Down, 20.0, 20.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 80.0, 90.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 80.0, 90.0)), thread(json!({"from": id.0, "rect": [20.0, 20.0, 60.0, 70.0], "before": true})));
    let corner = Point::new(input.x, input.y - crate::text::PORT_RISE_PX);
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, corner.x, corner.y)), vec![Action::Begin("Resize Type Area".into())]);
}

/// A double-click on a threaded port breaks the thread there, its in port before the frame
/// and its out port after it; it doesn't thread the loaded text into a new frame. A
/// double-click on a port with no thread does nothing (it doesn't switch to the Type tool).
#[test]
fn a_double_click_on_a_threaded_port_breaks_the_thread() {
    let (mut d, id, input, output) = fitting_area_type();
    let rect = d.children(Some(d.layers[0].id)).unwrap()[0].id;
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let double_click = |d: &vectorcraft_doc::Document, at: Point| {
        let cx = cx(d, &s, &p);
        let mut t = SelectionTool::default();
        let kinds = [PointerKind::Down, PointerKind::Up, PointerKind::Down, PointerKind::Up, PointerKind::DoubleClick];
        let out: Vec<Action> = kinds.into_iter().flat_map(|k| t.pointer(&cx, &ev(k, at.x, at.y))).collect();
        assert_ne!(t.cursor(&cx, Point::new(30.0, 420.0), Mods::default()), Cursor::LoadedText, "no text stays loaded");
        out
    };
    let breaks = |port: &str| vec![Action::Exec("text.thread.break".into(), json!({"id": id.0, "port": port}))];
    d.text_threads = vec![vec![id, rect]];
    assert_eq!(double_click(&d, output), breaks("out"));
    assert_eq!(double_click(&d, input), vec![], "no frame before it");
    d.text_threads = vec![vec![rect, id]];
    assert_eq!(double_click(&d, input), breaks("in"));
    assert_eq!(double_click(&d, output), vec![], "no frame after it");
    d.text_threads.clear();
    assert_eq!(double_click(&d, output), vec![]);
}

/// The memo answers for the revision, the selected objects and Use Preview Bounds it measured
/// for, and measures again when any of them changes.
#[test]
fn the_preview_memo_measures_once_per_revision_selection_and_preview_bounds() {
    let _held = hold_outside_inputs();
    let (d, id) = doc_with_rect();
    let mut moved = d.clone();
    if let Some(n) = moved.node_mut(id) {
        n.transform(Affine::translate((50.0, 0.0)), false);
    }
    let (mut s, p, memo) = (Selection::default(), paint(), PreviewMemo::default());
    s.set([id]);
    let at = |d, s, revision, preview_bounds| {
        let c = ToolContext { revision, preview_bounds, preview_memo: Some(&memo), ..cx(d, s, &p) };
        (selection_bounds(&c).map(|r| r.x1), object_bounds(&c, id).map(|r| r.x1))
    };
    assert_eq!(at(&d, &s, (1, 1), false), (Some(200.0), Some(200.0)));
    assert_eq!(memo.measurements(), 2);
    // The inputs held above stay as they are while another test reads a placed file.
    read_a_placed_preview();
    // The same revision with the moved square: the memo answers with what it measured.
    assert_eq!(at(&moved, &s, (1, 1), false), (Some(200.0), Some(200.0)));
    assert_eq!(memo.measurements(), 2);
    assert_eq!(at(&moved, &s, (1, 2), false), (Some(250.0), Some(250.0)), "a new revision");
    assert_eq!(memo.measurements(), 4);
    assert_eq!(at(&moved, &s, (1, 2), true), (Some(250.5), Some(250.5)), "Use Preview Bounds counts the stroke");
    assert_eq!(memo.measurements(), 6);
    let none = Selection::default();
    assert_eq!(at(&moved, &none, (1, 2), true), (None, Some(250.5)), "another selection");
    assert_eq!(memo.measurements(), 8);
    // Without a memo, every call measures.
    let c = cx(&moved, &s, &p);
    assert_eq!(selection_bounds(&c).map(|r| r.x1), Some(250.0));
}

/// With Measure Type by Glyph Bounds, the bounding box of selected point type is the ink of its
/// glyphs; the memo measures again when only that setting changes.
#[test]
fn the_bounding_box_of_point_type_follows_measure_type_by_glyph_bounds() {
    use vectorcraft_doc::{CharStyle, Document, Node, NodeKind, TextObject};
    let _held = hold_outside_inputs();
    let mut d = Document::new(500.0, 500.0);
    let (l, id) = (d.layers[0].id, d.alloc_id());
    let text = TextObject::point(Point::new(100.0, 300.0), "Hg", CharStyle { size: 60.0, ..Default::default() });
    let ink = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text).ink_bounds().unwrap();
    d.insert(Some(l), 0, Node::new(id, NodeKind::Text(Box::new(text.clone())))).unwrap();
    let (mut s, p, memo) = (Selection::default(), paint(), PreviewMemo::default());
    s.set([id]);
    let at = |glyph_bounds| {
        let c = ToolContext { revision: (1, 1), glyph_bounds, preview_memo: Some(&memo), ..cx(&d, &s, &p) };
        (selection_box(&c).map(|b| b.rect), object_bounds(&c, id))
    };
    let em = d.node(id).and_then(|n| n.geometric_bounds());
    assert_eq!(at(false), (em, em));
    let glyphs = Some(text.xf.transform_rect_bbox(ink));
    assert_eq!(at(true), (glyphs, glyphs));
    assert_ne!(glyphs, em);
    assert_eq!(memo.measurements(), 4, "the same revision measured again for the setting");
}

/// A double-click on a smart connector gives it its label where it was clicked and takes the Type tool to edit it,
/// in place of isolating the connector as a path; a connector that has its label only has it selected.
#[test]
fn a_double_click_on_a_connector_gives_it_a_label_to_edit() {
    use vectorcraft_doc::connector::{Connector, Label, Route};
    use vectorcraft_doc::{Appearance, Node, NodeKind, TextObject};
    let (mut d, _) = doc_with_rect();
    let layer = d.layers[0].id;
    let mut wire = Node::path(d.alloc_id(), craft_geom::shapes::line(Point::new(300.0, 300.0), Point::new(500.0, 300.0)), Appearance::default_art());
    wire.extras_mut().connector = Some(Connector { route: Route::Straight, start: None, end: None, keep_copied_route: false, radius: None });
    let wire = d.insert(Some(layer), usize::MAX, wire).unwrap();
    let (s, p) = (Selection::default(), paint());
    let double = |d: &vectorcraft_doc::Document| SelectionTool::default().pointer(&cx(d, &s, &p), &ev(PointerKind::DoubleClick, 400.0, 300.0));
    let label = Action::Exec("connector.label".into(), json!({"id": wire.0, "at": [400.0, 300.0]}));
    assert_eq!(double(&d), vec![label.clone(), Action::SwitchTool("type".into())]);
    let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(100.0, 350.0), "yes", Default::default()))));
    text.extras_mut().connector_label = Some(Label { connector: wire, at: 0.5, offset: Vec2::ZERO, placed: Point::ZERO });
    d.insert(Some(layer), usize::MAX, text).unwrap();
    assert_eq!(double(&d), vec![label]);
}

/// A selection of only smart connectors shows their handles in place of the bounding box, so a press where a
/// corner of that box would be scales nothing: it is a press on empty canvas, as it is with nothing selected.
#[test]
fn a_press_on_the_hidden_box_of_a_connector_does_not_scale_it() {
    use vectorcraft_doc::connector::{Connector, Route};
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, rect) = doc_with_rect();
    let layer = d.layers[0].id;
    let mut wire = Node::path(d.alloc_id(), craft_geom::shapes::line(Point::new(300.0, 300.0), Point::new(500.0, 400.0)), Appearance::default_art());
    wire.extras_mut().connector = Some(Connector { route: Route::Straight, start: None, end: None, keep_copied_route: false, radius: None });
    let wire = d.insert(Some(layer), usize::MAX, wire).unwrap();
    let p = paint();
    // A corner of the connector's box that is not on its line.
    let corner = Point::new(500.0, 300.0);
    let press = |selected: &[vectorcraft_doc::NodeId], at: Point| {
        let mut selection = Selection::default();
        selection.set(selected.iter().copied());
        let c = ToolContext { show_bbox: true, smart_guides: false, snap_to_point: false, snap_to_grid: false, ..cx(&d, &selection, &p) };
        let mut tool = SelectionTool::default();
        let down = tool.pointer(&c, &ev(PointerKind::Down, at.x, at.y));
        let drag = tool.pointer(&c, &ev(PointerKind::Drag, at.x + 40.0, at.y - 40.0));
        (crate::select::bbox_handle_at(&c, at), down, drag)
    };
    let transforms = |actions: &[Action]| actions.iter().any(|a| matches!(a, Action::Preview(command, _) if command == "object.transform"));

    let (on_handle, down, drag) = press(&[rect], Point::new(200.0, 200.0));
    assert!(on_handle && down == vec![Action::Begin("Scale".into())] && transforms(&drag), "a shape is scaled by its box: {down:?} {drag:?}");

    let (on_handle, down, drag) = press(&[wire], corner);
    let (_, empty_down, empty_drag) = press(&[], corner);
    assert!(!on_handle && !transforms(&drag), "{down:?} {drag:?}");
    assert_eq!((down, drag), (empty_down, empty_drag), "the press is one on empty canvas");
}

/// A double-click on a symbol instance edits its symbol in symbol editing mode (`symbol.edit`), and
/// one outside the symbol's art in that mode leaves it, as it leaves isolation mode. An instance
/// inside the art of the symbol being edited is not entered.
#[test]
fn a_double_click_on_a_symbol_instance_edits_its_symbol() {
    use vectorcraft_doc::{Appearance, Node, NodeKind, Symbol, SymbolEdit};
    let (mut d, rect) = doc_with_rect();
    let art = Node::path(NodeId(0), craft_geom::shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)), Appearance::default_art());
    d.symbols.push(Symbol { dynamic: false, name: "Dot".into(), art: std::sync::Arc::new(art) });
    let (l, id) = (d.layers[0].id, d.alloc_id());
    let xf = Affine::translate((300.0, 300.0)) * Affine::scale(2.0);
    d.insert(Some(l), usize::MAX, Node::new(id, NodeKind::SymbolInstance { symbol: "Dot".into(), xf })).unwrap();
    let (s, p) = (Selection::default(), paint());
    let double = |d: &vectorcraft_doc::Document, isolation: Option<NodeId>, x: f64, y: f64| {
        let c = ToolContext { isolation, ..cx(d, &s, &p) };
        SelectionTool::default().pointer(&c, &ev(PointerKind::DoubleClick, x, y))
    };
    assert_eq!(double(&d, None, 300.0, 300.0), vec![Action::Exec("symbol.edit".into(), json!({"id": id.0}))]);
    assert_eq!(double(&d, None, 150.0, 150.0), vec![Action::Exec("object.isolate".into(), json!({"id": rect.0}))]);
    // In symbol editing mode, with the instance on the editing layer.
    d.symbol_edit = Some(SymbolEdit {
        symbol: "Other".into(),
        layer: l,
        instance: None,
        xf: Affine::IDENTITY,
        group: false,
        changed: false,
        back_isolation: None,
        back_layer: None,
    });
    assert_eq!(double(&d, Some(l), 300.0, 300.0), vec![]);
    assert_eq!(double(&d, Some(l), 450.0, 50.0), vec![Action::Exec("object.exitIsolation".into(), json!({}))]);
}

/// A double-click between the keys of a blend acts on the art underneath with Select Blends and
/// Envelopes by Artwork on, as a press there does; with it off, the blend's bounds take the press,
/// so the double-click isolates the blend (#6618).
#[test]
fn a_double_click_in_a_blends_gap_acts_on_the_art_underneath() {
    use vectorcraft_doc::{Appearance, Node, NodeKind, live};
    let (mut d, rect) = doc_with_rect();
    let mut key = |x: f64| {
        let square = craft_geom::shapes::rectangle(Rect::new(x, 140.0, x + 10.0, 160.0));
        std::sync::Arc::new(Node::path(d.alloc_id(), square, Appearance::default_art()))
    };
    let children = vec![key(0.0), key(290.0)];
    // Its one step is drawn from x = 145 to 155.
    let spec = live::BlendSpec { spacing: live::BlendSpacing::Steps(1), ..Default::default() };
    let (l, blend) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(l), usize::MAX, Node::new(blend, NodeKind::Blend { children, spec: Box::new(spec) })).unwrap();
    let (s, p) = (Selection::default(), paint());
    let double = |by_art| {
        let c = ToolContext { painted_live_art_only: by_art, ..cx(&d, &s, &p) };
        SelectionTool::default().pointer(&c, &ev(PointerKind::DoubleClick, 120.0, 150.0))
    };
    assert_eq!(double(false), vec![Action::Exec("object.isolate".into(), json!({"id": blend.0}))], "the blend's bounds take it");
    assert_eq!(double(true), vec![Action::Exec("object.isolate".into(), json!({"id": rect.0}))]);
}

#[test]
fn a_double_click_on_repeated_art_opens_its_options() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Node, NodeKind, RepeatSpec};
    let mut doc = Document::new(200.0, 200.0);
    let layer = doc.layers[0].id;
    let source = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 14.0, 14.0)), Appearance::default_art());
    let boundary = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 120.0, 120.0)), Appearance::default_art());
    let id = doc.alloc_id();
    let repeat = RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
    doc.insert(Some(layer), 0, Node::new(id, NodeKind::Repeat(repeat))).unwrap();
    let (selection, paint) = (Selection::default(), paint());
    let actions = SelectionTool::default().pointer(&cx(&doc, &selection, &paint), &ev(PointerKind::DoubleClick, 70.0, 70.0));
    assert_eq!(actions, [Action::Dialog("repeaterOptions".into(), json!({ "id": id.0 }))]);
}

/// #4891 for the Selection tool: a press on a selected object's centre point (Attributes › Show
/// Center) moves the selection, also where no art is painted (an unfilled shape), which the press
/// would otherwise take for a marquee; anywhere else a press still starts one. With Object
/// Selection by Path Only, so that the inside of the unfilled shape takes no press of its own.
#[test]
fn a_press_on_the_centre_point_moves_an_unfilled_shape() {
    let (d, id) = doc_with_live_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = ToolContext { path_only: true, ..cx(&d, &s, &p) };
    let centre = Point::new(150.0, 150.0);
    let mut t = SelectionTool::default();
    assert_eq!(t.cursor(&c, centre, Mods::default()), Cursor::SelectionMove);
    // Cmd/Ctrl selects the object behind, not the centre point, so the pointer says neither.
    assert_ne!(t.cursor(&c, centre, Mods { cmd: true, ..Mods::default() }), Cursor::SelectionMove);
    assert!(t.pointer(&c, &ev(PointerKind::Down, centre.x, centre.y)).is_empty());
    let a = t.pointer(&c, &ev(PointerKind::Drag, 170.0, 160.0));
    assert_eq!(a.first(), Some(&Action::Begin("Move".into())), "{a:?}");
    assert!(
        matches!(a.last(), Some(Action::Preview(cmd, v)) if cmd == "object.transform" && v["matrix"] == json!([1.0, 0.0, 0.0, 1.0, 20.0, 10.0])),
        "{a:?}"
    );
    assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 170.0, 160.0)), vec![Action::Commit]);
    // Empty canvas away from it: a marquee, as before.
    let mut t = SelectionTool::default();
    assert_eq!(t.cursor(&c, Point::new(400.0, 400.0), Mods::default()), Cursor::Arrow);
    t.pointer(&c, &ev(PointerKind::Down, 400.0, 400.0));
    let a = t.pointer(&c, &ev(PointerKind::Drag, 450.0, 450.0));
    assert!(a.is_empty(), "{a:?}");
    assert!(matches!(t.overlays(&c).first(), Some(Overlay::SelectionMarquee { .. })), "a marquee");
}

/// A drag inside an unselected unfilled shape, away from its path, makes a marquee and leaves the
/// shape where it is by default; with Select Inside Unfilled Shapes on, the press selects the shape
/// and the drag moves it (#9175).
#[test]
fn a_drag_inside_an_unfilled_shape_makes_a_marquee_unless_asked() {
    let (d, id) = doc_with_live_rect();
    let none = Selection::default();
    let p = paint();
    let inside = Point::new(130.0, 130.0);
    let c = cx(&d, &none, &p);
    let mut t = SelectionTool::default();
    assert!(t.pointer(&c, &ev(PointerKind::Down, inside.x, inside.y)).is_empty(), "nothing is selected");
    let a = t.pointer(&c, &ev(PointerKind::Drag, 170.0, 160.0));
    assert!(a.is_empty(), "nothing moves: {a:?}");
    assert!(matches!(t.overlays(&c).first(), Some(Overlay::SelectionMarquee { .. })), "a marquee");
    let c = ToolContext { unfilled_interiors: true, ..cx(&d, &none, &p) };
    let mut t = SelectionTool::default();
    let a = t.pointer(&c, &ev(PointerKind::Down, inside.x, inside.y));
    assert_eq!(a, vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))]);
    let a = t.pointer(&c, &ev(PointerKind::Drag, 170.0, 160.0));
    assert!(a.iter().any(|a| *a == Action::Begin("Move".into())), "the shape moves: {a:?}");
    assert!(!t.overlays(&c).iter().any(|o| matches!(o, Overlay::SelectionMarquee { .. })), "no marquee");
}

/// A Shift-press on a selected object's centre point moves the selection too, held to 45° steps,
/// and a Shift-click there (no drag) takes the object out of the selection, as a Shift-press on
/// the object itself does.
#[test]
fn a_shift_press_on_the_centre_point_moves_or_deselects() {
    let (d, id) = doc_with_live_rect();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Mods::default() };
    let centre = Point::new(150.0, 150.0);
    let mut t = SelectionTool::default();
    assert!(t.pointer(&c, &ev(PointerKind::Down, centre.x, centre.y).with_mods(shift)).is_empty());
    let a = t.pointer(&c, &ev(PointerKind::Drag, 170.0, 160.0).with_mods(shift));
    assert_eq!(a.first(), Some(&Action::Begin("Move".into())), "{a:?}");
    let Some(Action::Preview(cmd, v)) = a.last().filter(|a| matches!(a, Action::Preview(c, _) if c == "object.transform")) else { panic!("{a:?}") };
    assert_eq!(cmd, "object.transform");
    let [_, _, _, _, dx, dy] = [0, 1, 2, 3, 4, 5].map(|i| v["matrix"][i].as_f64().unwrap_or_default());
    // A 45° move, within the rounding of the matrix's own floats.
    assert!(dx != 0.0 && (dx - dy).abs() < 1e-9, "held to 45°: {dx} {dy}");
    assert_eq!(t.pointer(&c, &ev(PointerKind::Up, 170.0, 160.0).with_mods(shift)), vec![Action::Commit]);
    // A Shift-click there takes the object out of the selection on release.
    let mut t = SelectionTool::default();
    assert!(t.pointer(&c, &ev(PointerKind::Down, centre.x, centre.y).with_mods(shift)).is_empty());
    assert_eq!(
        t.pointer(&c, &ev(PointerKind::Up, centre.x, centre.y).with_mods(shift)),
        vec![Action::Exec("select.toggle".into(), json!({"id": id.0}))]
    );
}

/// On a box too thin for its centre point to clear the handles, the handles take the pointer and
/// the press, as they take the press itself: the centre is within their 5 pt reach.
#[test]
fn a_thin_shapes_centre_point_gives_the_handles_the_pointer() {
    use vectorcraft_doc::{Appearance, LiveShape, Node, NodeKind};
    let shape = LiveShape::Rectangle {
        w: 100.0,
        h: 8.0,
        radii: [0.0; 4],
        kinds: Default::default(),
        radii_relative: false,
        xf: craft_geom::Affine::translate((100.0, 100.0)),
    };
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let (layer, id) = (d.layers[0].id, d.alloc_id());
    let mut n = Node::path(id, shape.to_path(), Appearance::default());
    if let NodeKind::Path { live: slot, .. } = &mut n.kind {
        *slot = Some(Box::new(shape));
    }
    d.insert(Some(layer), 0, n).unwrap();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = cx(&d, &s, &p);
    let centre = Point::new(150.0, 104.0);
    assert!(hit_center(&c, centre, c.point_tol()).is_some(), "the centre point is there");
    let mut t = SelectionTool::default();
    assert_eq!(t.cursor(&c, centre, Mods::default()), Cursor::ResizeV, "the top and bottom handles take it");
    assert_eq!(t.pointer(&c, &ev(PointerKind::Down, centre.x, centre.y)), vec![Action::Begin("Scale".into())]);
}

/// A ruler guide under a selected object's centre point keeps the pointer and the press, as it
/// keeps them over the art.
#[test]
fn a_ruler_guide_under_the_centre_point_keeps_the_pointer() {
    let (mut d, id) = doc_with_live_rect();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 150.0));
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = cx(&d, &s, &p);
    let centre = Point::new(150.0, 150.0);
    assert!(hit_center(&c, centre, c.point_tol()).is_some());
    let mut t = SelectionTool::default();
    let cursor = t.cursor(&c, centre, Mods::default());
    assert_ne!(cursor, Cursor::SelectionMove, "the guide's cursor, not the move arrow");
    let down = t.pointer(&c, &ev(PointerKind::Down, centre.x, centre.y));
    let drag = t.pointer(&c, &ev(PointerKind::Drag, 170.0, 150.0));
    assert!(drag.iter().any(|a| matches!(a, Action::Preview(cmd, _) if cmd == "guide.move")), "the guide drags: {down:?} {drag:?}");
}

/// #11385: a live triangle's centre point is the point it was drawn about, not the middle of its
/// bounding box (15 pt higher), and a press there takes it.
#[test]
fn a_live_triangles_centre_point_is_where_it_was_drawn_about() {
    let (d, id) = doc_with_live_triangle();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = cx(&d, &s, &p);
    let drawn_about = Point::new(200.0, 200.0);
    let [(got, at)] = shown_centers(&c)[..] else { panic!("one centre point: {:?}", shown_centers(&c)) };
    assert_eq!(got, id);
    assert!(at.distance(drawn_about) < 1e-9, "{at:?}");
    assert!(hit_center(&c, Point::new(200.0, 185.0), c.point_tol()).is_none(), "the box's middle is not the centre point");
}

/// #11385: a turned object's centre point is the middle of its box turned with it, so it stays put
/// when the object turns about it; the middle of a box square to the page moves.
#[test]
fn a_turned_objects_centre_point_stays_put() {
    let (mut d, id) = doc_with_live_triangle();
    let n = d.node_mut(id).unwrap();
    // A plain path: the triangle without its live shape, showing its centre point.
    if let NodeKind::Path { live, .. } = &mut n.kind {
        *live = None;
    }
    n.edit_attrs(|a| a.show_center = Some(true));
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let before = shown_centers(&cx(&d, &s, &p))[0].1;
    assert!(before.distance(Point::new(200.0, 185.0)) < 1e-9, "{before:?}");
    let turn = Affine::translate(before.to_vec2()) * Affine::rotate(-37f64.to_radians()) * Affine::translate(-before.to_vec2());
    d.node_mut(id).unwrap().transform(turn, false);
    let after = shown_centers(&cx(&d, &s, &p))[0].1;
    assert!(after.distance(before) < 1e-9, "{before:?} → {after:?}");
}

/// The center point of a selected symbol instance is found again without measuring the symbol's art
/// again.
#[test]
fn a_symbol_instances_center_point_keeps_the_measurements_of_its_art() {
    let _steady = (vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global()), vectorcraft_plugins::steady::steady_plugins());
    let (mut d, rect) = doc_with_live_rect();
    let art = d.remove(rect).unwrap();
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art });
    let id = d.alloc_id();
    let mut n = vectorcraft_doc::Node::new(id, NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
    n.edit_attrs(|a| a.show_center = Some(true));
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = cx(&d, &s, &p);
    let before = vectorcraft_doc::art_boxes_measured();
    assert_eq!(shown_centers(&c), [(id, Point::new(150.0, 150.0))]);
    let first = vectorcraft_doc::art_boxes_measured();
    assert!(first > before, "the first time measures the art");
    assert_eq!(shown_centers(&c), [(id, Point::new(150.0, 150.0))]);
    assert_eq!(vectorcraft_doc::art_boxes_measured(), first, "the second time uses the kept measurements");
}

/// The center point of an unselected group that holds a symbol instance is pressed and labeled a
/// second time without measuring the symbol's art again, as is an interior of the group away from
/// that point.
#[test]
fn an_unselected_center_point_keeps_the_measurements_of_symbol_art() {
    let _steady = (vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global()), vectorcraft_plugins::steady::steady_plugins());
    let (mut d, rect) = doc_with_live_rect();
    let unfilled = d.remove(rect).unwrap();
    let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let art = Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::default_art());
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art: std::sync::Arc::new(art) });
    let xf = Affine::translate((200.0, 140.0));
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Art".into(), xf });
    let id = d.alloc_id();
    let mut group = Node::group(id, vec![unfilled, std::sync::Arc::new(instance)]);
    group.edit_attrs(|a| a.show_center = Some(true));
    d.insert(Some(d.layers[0].id), 0, group).unwrap();
    let (none, p) = (Selection::default(), paint());
    let c = cx(&d, &none, &p);
    // The instance widens the group from x 200 to 220, which moves its center from x 150 to 160.
    let center = Point::new(160.0, 150.0);
    let press = || assert_eq!(unselected_center_at(&c, center, c.point_tol(), false), Some((id, center)));
    let label = || assert_eq!(SelectionTool::measure_hover_point(&c, center, c.tol(HOVER_REACH)), (None, Some((center, "center"))));
    let away = || assert_eq!(SelectionTool::measure_hover_point(&c, Point::new(120.0, 180.0), c.tol(HOVER_REACH)), (None, None));
    let measured = |f: &dyn Fn()| {
        let before = vectorcraft_doc::art_boxes_measured();
        f();
        vectorcraft_doc::art_boxes_measured() - before
    };
    assert!(measured(&press) > 0, "the first press measures the art");
    assert_eq!([measured(&press), measured(&label), measured(&away)], [0, 0, 0], "the next ones use the kept measurements");
}

/// An enclosing marquee measures the art of a symbol instance once for all of its moves.
#[test]
fn an_enclosing_marquee_keeps_the_measurements_of_symbol_art() {
    let _steady = (vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global()), vectorcraft_plugins::steady::steady_plugins());
    let (mut d, rect) = doc_with_live_rect();
    let art = d.remove(rect).unwrap();
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art });
    let id = d.alloc_id();
    d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY })).unwrap();
    let (none, p) = (Selection::default(), paint());
    let c = cx(&d, &none, &p);
    let before = vectorcraft_doc::art_boxes_measured();
    assert_eq!(inside(&c, Rect::new(90.0, 90.0, 210.0, 210.0), vec![id]), [id], "round the art");
    let first = vectorcraft_doc::art_boxes_measured();
    assert!(first > before, "the first move measures the art");
    assert!(inside(&c, Rect::new(90.0, 90.0, 190.0, 210.0), vec![id]).is_empty(), "across the art");
    assert_eq!(vectorcraft_doc::art_boxes_measured(), first, "the next move uses the kept measurements");
}

/// The center point of an object inside a turned blend key takes a press where the key is drawn.
#[test]
fn the_center_point_of_an_object_in_a_turned_blend_key_is_where_it_is_drawn() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let mut rect = |r: Rect| Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), vectorcraft_doc::Appearance::default_art());
    let (wide, mut small) = (rect(Rect::new(70.0, 90.0, 130.0, 110.0)), rect(Rect::new(110.0, 95.0, 120.0, 105.0)));
    small.edit_attrs(|a| a.show_center = Some(true));
    let id = small.id;
    let group = Node::group(d.alloc_id(), vec![wide.into(), small.into()]);
    let m = add_turned_blend_key(&mut d, group);
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let c = cx(&d, &s, &p);
    let (stored, drawn) = (Point::new(115.0, 100.0), m * Point::new(115.0, 100.0));
    assert!(stored.distance(drawn) > 10.0, "{drawn:?}");
    assert_eq!(hit_center(&c, drawn, c.point_tol()).map(|(got, _)| got), Some(id));
    assert_eq!(hit_center(&c, stored, c.point_tol()), None);
}

/// #11385: the Selection tool's rotate zone turns a single live triangle about the point it was
/// drawn about, where its centre point is.
#[test]
fn the_rotate_zone_turns_a_live_triangle_about_its_centre_point() {
    let (d, id) = doc_with_live_triangle();
    let mut s = Selection::default();
    s.add(id);
    let p = paint();
    let c = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    // Just outside the box's top-right corner, (251.96, 140).
    assert_eq!(t.pointer(&c, &ev(PointerKind::Down, 259.0, 133.0)), vec![Action::Begin("Rotate".into())]);
    let drag = t.pointer(&c, &ev(PointerKind::Drag, 300.0, 260.0));
    let Some(Action::Preview(_, v)) = drag.iter().find(|a| matches!(a, Action::Preview(cmd, _) if cmd == "object.transform")) else {
        panic!("a rotate preview: {drag:?}")
    };
    let m: Vec<f64> = v["matrix"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
    let m = Affine::new([m[0], m[1], m[2], m[3], m[4], m[5]]);
    let drawn_about = Point::new(200.0, 200.0);
    assert!((m * drawn_about).distance(drawn_about) < 1e-9, "{m:?}");
    assert!((m * Point::new(200.0, 140.0)).distance(Point::new(200.0, 140.0)) > 1.0, "it turns");
}

/// #11385: a single live triangle gives the rotate tools its drawn-about center only alone: with
/// one of its anchors direct-selected, or with a ruler guide selected beside it, the rotate zone
/// turns about the middle of the selection's box.
#[test]
fn selected_anchors_or_guides_turn_a_live_triangle_about_its_box() {
    let (d, id) = doc_with_live_triangle();
    let mut alone = Selection::default();
    alone.add(id);
    let p = paint();
    let b = OrientedBox::aligned(Rect::new(150.0, 150.0, 250.0, 220.0));
    assert!(single_shape_center(&d, &alone).is_some_and(|c| c.distance(Point::new(200.0, 200.0)) < 1e-9));
    let mut anchors = alone.clone();
    anchors.anchors.entry(id).or_default().insert((0, 0));
    assert_eq!(single_shape_center(&d, &anchors), None, "an anchor selected");
    assert_eq!(rotate_pivot(&cx(&d, &anchors, &p), &b), b.center(), "an anchor selected");
    let mut guides = alone.clone();
    guides.guides.push(id);
    assert_eq!(single_shape_center(&d, &guides), None, "a guide selected");
    assert_eq!(rotate_pivot(&cx(&d, &guides, &p), &b), b.center(), "a guide selected");
}

/// #6437: in Outline view, where an image is drawn as its frame, a click inside it on the edge of
/// a path behind selects that path, with the image selected or not. In Preview the image takes
/// the click.
#[test]
fn outline_view_click_through_an_image_selects_the_path_behind() {
    use vectorcraft_doc::{Appearance, Document, ImageObject, Node, NodeKind};
    let mut d = Document::new(500.0, 500.0);
    let layer = d.layers[0].id;
    let (back, image) = (d.alloc_id(), d.alloc_id());
    let square = craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0));
    d.insert(Some(layer), 0, Node::path(back, square, Appearance::default_art())).unwrap();
    let xf = craft_geom::Affine::translate((150.0, 150.0));
    let im = ImageObject { key: "k".into(), width: 100, height: 100, xf, link: None, placement: Default::default(), pixels: None };
    d.insert(Some(layer), 1, Node::new(image, NodeKind::Image(Box::new(im)))).unwrap();
    let selects = |a: &[Action], id: NodeId| a.iter().any(|a| matches!(a, Action::Exec(c, v) if c == "select.set" && v["ids"] == json!([id.0])));
    let p = paint();
    for picked in [vec![], vec![image]] {
        let mut s = Selection::default();
        s.set(picked.clone());
        let outline = ToolContext { outline: true, ..cx(&d, &s, &p) };
        let a = SelectionTool::default().pointer(&outline, &ev(PointerKind::Down, 200.0, 180.0));
        assert!(selects(&a, back), "outline, {picked:?} selected: {a:?}");
        let a = SelectionTool::default().pointer(&cx(&d, &s, &p), &ev(PointerKind::Down, 200.0, 180.0));
        assert!(!selects(&a, back), "preview, {picked:?} selected: {a:?}");
    }
}

/// A marquee across clipped art where the clipping path's own shape, but not the region a live
/// effect moved it to, lets it show reaches the clip group in Outline view only, which draws the
/// clipping path without its effects.
#[test]
fn outline_view_marquees_measure_a_clip_group_by_its_plain_clipping_path() {
    let (d, g, _) = doc_with_moved_clip_region();
    let s = Selection::default();
    let p = paint();
    let marquee = |outline: bool| {
        let cx = ToolContext { outline, ..cx(&d, &s, &p) };
        let mut t = SelectionTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, 440.0, 410.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 460.0, 430.0));
        t.pointer(&cx, &ev(PointerKind::Up, 460.0, 430.0))
    };
    assert_eq!(marquee(true), vec![Action::Exec("select.set".into(), json!({"ids": [g.0]}))]);
    assert_eq!(marquee(false), vec![Action::Exec("select.set".into(), json!({"ids": []}))]);
}

/// Objects selected inside a group (with Group Selection, say) stay selected when the Selection
/// tool presses on one of them: the press shows the move pointer and a drag moves only them, not
/// the group around them. A press on a member that is not selected still selects the whole group.
#[test]
fn a_press_on_a_selected_member_of_a_group_moves_the_selected_members() {
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Document, Node};
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let (outer, inner, a, b, c) = (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
    let path = |id: NodeId, x: f64| Node::path(id, shapes::rectangle(Rect::new(x, 100.0, x + 50.0, 150.0)), Appearance::default_art());
    d.insert(Some(l), 0, Node::group(outer, vec![])).unwrap();
    d.insert(Some(outer), 0, Node::group(inner, vec![])).unwrap();
    d.insert(Some(inner), 0, path(a, 100.0)).unwrap();
    d.insert(Some(inner), 1, path(b, 200.0)).unwrap();
    d.insert(Some(outer), 1, path(c, 300.0)).unwrap();
    let p = paint();
    let is_select = |out: &[Action]| out.iter().any(|a| matches!(a, Action::Exec(id, _) if id.starts_with("select.")));
    for picked in [vec![a], vec![a, b], vec![inner]] {
        let mut s = Selection::default();
        s.set(picked.iter().copied());
        let c = cx(&d, &s, &p);
        let mut t = SelectionTool::default();
        assert_eq!(t.cursor(&c, Point::new(125.0, 125.0), Mods::default()), Cursor::SelectionMove, "{picked:?}");
        let down = t.pointer(&c, &ev(PointerKind::Down, 125.0, 125.0));
        assert!(!is_select(&down), "{picked:?}: {down:?}");
        let drag = t.pointer(&c, &ev(PointerKind::Drag, 145.0, 125.0));
        assert!(drag.iter().any(|a| matches!(a, Action::Preview(c, _) if c == "object.transform")), "{picked:?}: {drag:?}");
        // Shift: a drag moves the selected members, constrained, and a click takes the member
        // pressed (or the selected group holding it) out of the selection, not the outer group.
        let shift = |kind, x, y| ev(kind, x, y).with_mods(Mods { shift: true, ..Mods::default() });
        let mut t = SelectionTool::default();
        let down = t.pointer(&c, &shift(PointerKind::Down, 125.0, 125.0));
        assert!(!is_select(&down), "Shift, {picked:?}: {down:?}");
        let drag = t.pointer(&c, &shift(PointerKind::Drag, 145.0, 125.0));
        assert!(drag.iter().any(|a| matches!(a, Action::Preview(c, _) if c == "object.transform")), "Shift, {picked:?}: {drag:?}");
        let mut t = SelectionTool::default();
        t.pointer(&c, &shift(PointerKind::Down, 125.0, 125.0));
        let up = t.pointer(&c, &shift(PointerKind::Up, 125.0, 125.0));
        assert_eq!(up, vec![Action::Exec("select.toggle".into(), json!({"id": picked[0].0}))], "Shift-click, {picked:?}");
        // Alt over a selected member measures no Distance Guides to the group holding it.
        let mut t = SelectionTool::default();
        t.pointer(&c, &alt(PointerKind::Move, 125.0, 125.0));
        assert!(distances(&t, &c).0.is_empty(), "Alt over a selected member, {picked:?}");
    }
    // A member that is not selected: the press selects the outermost group.
    let mut s = Selection::default();
    s.set([a]);
    let c = cx(&d, &s, &p);
    let down = SelectionTool::default().pointer(&c, &ev(PointerKind::Down, 325.0, 125.0));
    assert_eq!(down, vec![Action::Exec("select.set".into(), json!({"ids": [outer.0]}))]);
    // A member with only some anchors selected (a Direct Selection marquee) is not selected whole:
    // the press selects the outermost group, as before.
    let mut s = Selection::default();
    s.set([a]);
    s.anchors.insert(a, [(0, 0)].into_iter().collect());
    let c = cx(&d, &s, &p);
    let down = SelectionTool::default().pointer(&c, &ev(PointerKind::Down, 125.0, 125.0));
    assert_eq!(down, vec![Action::Exec("select.set".into(), json!({"ids": [outer.0]}))]);
    // Every anchor of the member picked (as `select.anchors` and `select.key` leave it) selects
    // it whole: the press moves it.
    s.anchors.insert(a, [(0, 0), (0, 1), (0, 2), (0, 3)].into_iter().collect());
    let c = cx(&d, &s, &p);
    let mut t = SelectionTool::default();
    assert_eq!(t.cursor(&c, Point::new(125.0, 125.0), Mods::default()), Cursor::SelectionMove, "every anchor");
    let down = t.pointer(&c, &ev(PointerKind::Down, 125.0, 125.0));
    assert!(!is_select(&down), "every anchor: {down:?}");
}

/// A press near an anchor of a member selected inside a group grabs the member by that anchor,
/// so with Smart Guides or Snap to Point on that anchor is the point that snaps during the move.
#[test]
fn a_press_near_an_anchor_of_a_selected_group_member_grabs_it_by_that_anchor() {
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Document, Node};
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let (outer, inner, a, b) = (d.alloc_id(), d.alloc_id(), d.alloc_id(), d.alloc_id());
    let path = |id: NodeId, x: f64| Node::path(id, shapes::rectangle(Rect::new(x, 100.0, x + 50.0, 150.0)), Appearance::default_art());
    d.insert(Some(l), 0, Node::group(outer, vec![])).unwrap();
    d.insert(Some(outer), 0, Node::group(inner, vec![])).unwrap();
    d.insert(Some(inner), 0, path(a, 100.0)).unwrap();
    d.insert(Some(outer), 1, path(b, 300.0)).unwrap();
    let mut s = Selection::default();
    s.set([a]);
    let p = paint();
    for (smart_guides, snap_to_point) in [(true, true), (true, false), (false, true)] {
        // The bounding box hidden: its corner handle sits on the anchor and would take the press.
        let c = ToolContext { smart_guides, snap_to_point, show_bbox: false, ..cx(&d, &s, &p) };
        let mut t = SelectionTool::default();
        let down = t.pointer(&c, &ev(PointerKind::Down, 103.0, 103.0));
        assert!(down.is_empty(), "smart guides {smart_guides}, snap to point {snap_to_point}: {down:?}");
        assert!(
            matches!(t.state, State::Moving { hold, grip: Grip::Anchor, .. } if hold == Point::new(100.0, 100.0)),
            "smart guides {smart_guides}, snap to point {snap_to_point}: {:?}",
            t.state
        );
        // The grabbed anchor follows the pointer: dragged to (301.5, 101), the anchor at (100, 100)
        // lands on the other member's anchor at (300, 100).
        let a = t.pointer(&c, &ev(PointerKind::Drag, 301.5, 101.0));
        let Some(Action::Preview(_, v)) = a.last() else { panic!("smart guides {smart_guides}, snap to point {snap_to_point}: {a:?}") };
        let moved = (v["matrix"][4].as_f64().unwrap(), v["matrix"][5].as_f64().unwrap());
        assert!((moved.0 - 200.0).abs() < 1e-9 && moved.1.abs() < 1e-9, "smart guides {smart_guides}, snap to point {snap_to_point}: {moved:?}");
    }
}

#[test]
fn a_shear_measurement_appears_only_after_the_threshold_and_clears_on_finish() {
    let (d, id) = doc_with_rect();
    let (mut s, p) = (Selection::default(), paint());
    s.add(id);
    let c = ToolContext { transform_tools_guides: true, ..cx(&d, &s, &p) };
    for (cancel, crosses) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut t = SelectionTool::default();
        t.pointer(&c, &ev(PointerKind::Down, 160.0, 92.0));
        assert!(t.pointer(&c, &ev(PointerKind::Drag, 161.0, 92.0)).is_empty());
        assert!(!t.overlays(&c).iter().any(|o| matches!(o, Overlay::Measure { .. })));
        if crosses {
            t.pointer(&c, &ev(PointerKind::Drag, 180.0, 92.0));
            assert!(t.overlays(&c).iter().any(|o| matches!(o, Overlay::Measure { .. })));
        }
        if cancel {
            t.key(&c, ToolKey::Escape, Mods::default());
        } else {
            t.pointer(&c, &ev(PointerKind::Up, 160.0, 92.0));
        }
        assert!(!t.overlays(&c).iter().any(|o| matches!(o, Overlay::Measure { .. })), "cancel: {cancel}");
    }
}

#[test]
fn a_shear_begins_only_at_the_threshold_and_cancels_only_after_beginning() {
    let (d, id) = doc_with_rect();
    let (mut s, p) = (Selection::default(), paint());
    s.add(id);
    let c = cx(&d, &s, &p);
    for crosses in [false, true] {
        for dropped in [false, true] {
            let mut t = SelectionTool::default();
            assert!(t.pointer(&c, &ev(PointerKind::Down, 160.0, 92.0)).is_empty());
            assert!(t.pointer(&c, &ev(PointerKind::Drag, 161.0, 92.0)).is_empty());
            if crosses {
                let actions = t.pointer(&c, &ev(PointerKind::Drag, 180.0, 92.0));
                assert!(matches!(actions.as_slice(), [Action::Begin(_), Action::Preview(_, _)]));
                let again = t.pointer(&c, &ev(PointerKind::Drag, 181.0, 92.0));
                assert!(matches!(again.as_slice(), [Action::Preview(_, _)]));
            }
            let actions = if dropped { t.drop_press(&c) } else { t.key(&c, ToolKey::Escape, Mods::default()) };
            assert_eq!(actions.iter().any(|a| matches!(a, Action::Cancel)), crosses);
            assert!(matches!(t.state, State::Idle));
            assert!(t.pointer(&c, &ev(PointerKind::Down, 160.0, 92.0)).is_empty());
        }
    }
    let external = ToolContext { interaction_doc: Some(&d), ..c };
    for cancel in [false, true] {
        let mut t = SelectionTool::default();
        assert!(t.pointer(&external, &ev(PointerKind::Down, 160.0, 92.0)).is_empty());
        assert!(t.pointer(&external, &ev(PointerKind::Drag, 180.0, 92.0)).is_empty(), "another interaction owns the preview");
        let actions =
            if cancel { t.key(&external, ToolKey::Escape, Mods::default()) } else { t.pointer(&external, &ev(PointerKind::Up, 180.0, 92.0)) };
        assert!(actions.is_empty(), "another interaction must neither commit nor cancel");
    }
}

/// Effect-free ancestors must not trigger recursive preview measurements on every hover.
#[test]
fn selection_edge_raster_margin_measures_only_effect_bearing_nodes() {
    use vectorcraft_doc::{Appearance, Effect, Node};
    let _held = hold_outside_inputs();
    let mut d = Document::new(200.0, 200.0);
    let layer = d.layers[0].id;
    let art = d.alloc_id();
    let mut tree = Node::path(art, craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Appearance::default_art());
    for _ in 0..32 {
        tree = Node::new(d.alloc_id(), NodeKind::Group { children: vec![std::sync::Arc::new(tree)], clip: false });
    }
    let root = tree.id;
    d.insert(Some(layer), 0, tree).unwrap();
    let (mut s, p) = (Selection::default(), paint());
    s.set([root]);
    let at = Point::new(92.0, 40.0);
    let mut measured = Vec::new();
    assert!(!over_raster_margin_with(&cx(&d, &s, &p), at, |n| {
        measured.push(n.id);
        n.visual_bounds()
    }));
    assert!(measured.is_empty(), "effect-free art was measured: {measured:?}");
    d.node_mut(art).unwrap().appearance.effects.push(Effect {
        id: "stylize.dropShadow".into(),
        params: json!({"x": 40, "y": 0, "blur": 0}),
        visible: true,
    });
    assert!(over_raster_margin_with(&cx(&d, &s, &p), at, |n| {
        measured.push(n.id);
        n.visual_bounds()
    }));
    assert_eq!(measured, [art], "only the shadow-bearing node needs bounds");
    measured.clear();
    let memo = PreviewMemo::default();
    let c = ToolContext { preview_memo: Some(&memo), ..cx(&d, &s, &p) };
    for at in [at, Point::new(93.0, 40.0)] {
        assert!(over_raster_margin_with(&c, at, |n| {
            measured.push(n.id);
            n.visual_bounds()
        }));
    }
    assert_eq!(measured, [art], "moving the pointer reuses the source bounds");
    let revised = ToolContext { revision: (1, 2), ..c };
    assert!(over_raster_margin_with(&revised, at, |n| {
        measured.push(n.id);
        n.visual_bounds()
    }));
    assert_eq!(measured, [art, art], "a document revision invalidates the memo");
}

#[test]
fn selection_edge_raster_margin_keeps_appearance_stacks_separate() {
    use vectorcraft_doc::{Appearance, Effect, Node};

    let mut d = Document::new(200.0, 200.0);
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let mut art = Node::path(id, craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Appearance::default_art());
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 6, "y": 0, "blur": 0}), visible: true };
    let mut fill = art.appearance.items[0].clone();
    fill.effects_mut().push(shadow.clone());
    art.appearance.items = vec![fill.clone(), fill];
    d.insert(Some(layer), 0, art).unwrap();
    let (mut s, p) = (Selection::default(), paint());
    s.set([id]);
    let at = Point::new(90.0, 40.0);
    assert!(!over_raster_margin(&cx(&d, &s, &p), at), "parallel fills do not cast shadows of each other");
    d.node_mut(id).unwrap().appearance.items[0].effects_mut().push(shadow);
    assert!(over_raster_margin(&cx(&d, &s, &p), at), "two shadows within one fill accumulate");
}

#[test]
fn selection_edge_raster_margin_prunes_unpainted_subtrees_and_keeps_visible_siblings() {
    use vectorcraft_doc::{Appearance, Effect, Node};

    for hidden in [true, false] {
        let mut d = Document::new(200.0, 200.0);
        let layer = d.layers[0].id;
        let mut art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Appearance::default_art());
        art.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({"x": 40, "y": 0, "blur": 0}), visible: true });
        let mut sibling = art.clone();
        sibling.id = d.alloc_id();
        let sibling_id = sibling.id;
        let mut unpainted = Node::new(d.alloc_id(), NodeKind::Group { children: vec![std::sync::Arc::new(art)], clip: false });
        if hidden {
            unpainted.visible = false;
        } else {
            unpainted.opacity = 0.0;
        }
        let root = d.alloc_id();
        d.insert(
            Some(layer),
            0,
            Node::new(root, NodeKind::Group { children: vec![std::sync::Arc::new(unpainted), std::sync::Arc::new(sibling)], clip: false }),
        )
        .unwrap();
        let (mut s, p) = (Selection::default(), paint());
        s.set([root]);
        let mut measured = Vec::new();
        assert!(over_raster_margin_with(&cx(&d, &s, &p), Point::new(92.0, 40.0), |n| {
            measured.push(n.id);
            n.visual_bounds()
        }));
        assert_eq!(measured, [sibling_id], "prune the unpainted subtree, then visit the painted sibling");
    }
}

#[test]
fn selection_edge_raster_free_transformed_group_skips_evaluation() {
    use vectorcraft_doc::{Appearance, Effect, Node};
    let _held = hold_outside_inputs();

    let mut d = Document::new(200.0, 200.0);
    let layer = d.layers[0].id;
    let child = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Appearance::default_art());
    let root = d.alloc_id();
    let mut group = Node::new(root, NodeKind::Group { children: vec![std::sync::Arc::new(child)], clip: false });
    group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 2}), visible: true });
    d.insert(Some(layer), 0, group).unwrap();
    let (mut s, p) = (Selection::default(), paint());
    s.set([root]);
    let memo = PreviewMemo::default();
    let c = ToolContext { preview_memo: Some(&memo), ..cx(&d, &s, &p) };
    let mut evaluations = 0;
    let measurements = std::cell::Cell::new(0);
    let measure = |n: &Node| {
        measurements.set(measurements.get() + 1);
        n.visual_bounds()
    };
    for x in [90.0, 91.0, 92.0] {
        assert!(!over_raster_margin_with_evaluator(&c, Point::new(x, 40.0), measure, |n| {
            evaluations += 1;
            vectorcraft_effects::evaluate_container(Some(&d), n)
        }));
    }
    assert_eq!(evaluations, 0, "raster-free transformed art must not be evaluated for the shear strip");
    assert_eq!(memo.measurements(), 0, "raster-free art needs no margin measurements");

    // Once a child has raster art, evaluate the transformed container once per memo key.
    let child_id = d.node(root).unwrap().children().unwrap()[0].id;
    d.node_mut(child_id).unwrap().appearance.effects.push(Effect {
        id: "stylize.dropShadow".into(),
        params: json!({"x": 40, "y": 0, "blur": 0}),
        visible: true,
    });
    let c = ToolContext { preview_memo: Some(&memo), revision: (1, 2), ..cx(&d, &s, &p) };
    for x in [90.0, 91.0, 92.0] {
        assert!(over_raster_margin_with_evaluator(&c, Point::new(x, 40.0), measure, |n| {
            evaluations += 1;
            vectorcraft_effects::evaluate_container(Some(&d), n)
        }));
    }
    assert_eq!(evaluations, 1, "moving the pointer reuses the evaluated container art");
    let measured = measurements.get();
    assert!(measured > 0);
    assert!(over_raster_margin_with_evaluator(&c, Point::new(93.0, 40.0), measure, |n| {
        evaluations += 1;
        vectorcraft_effects::evaluate_container(Some(&d), n)
    }));
    assert_eq!(measurements.get(), measured, "the same memo key needs no further measurements");
    let revised = ToolContext { revision: (1, 3), ..c };
    assert!(over_raster_margin_with_evaluator(&revised, Point::new(93.0, 40.0), measure, |n| {
        evaluations += 1;
        vectorcraft_effects::evaluate_container(Some(&d), n)
    }));
    assert_eq!(evaluations, 2, "a revision invalidates evaluated art");
    assert!(measurements.get() > measured, "a revision remeasures evaluated descendants");
}

#[test]
fn selection_edge_hard_shadow_uses_the_painted_silhouette() {
    use vectorcraft_doc::{Appearance, Effect, Node};
    for placement in ["object", "fill", "group"] {
        let mut d = Document::new(400.0, 400.0);
        let mut id = d.alloc_id();
        let mut n = Node::path(id, craft_geom::shapes::ellipse(Rect::new(100.0, 100.0, 300.0, 300.0)), Appearance::default_art());
        let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 0, "y": -12, "blur": 0}), visible: true };
        if placement == "group" {
            id = d.alloc_id();
            n = Node::group(id, vec![std::sync::Arc::new(n)]);
        }
        if placement == "fill" {
            n.appearance.items[0].effects_mut().push(shadow);
        } else {
            n.appearance.effects.push(shadow);
        }
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let (mut s, paint) = (Selection::default(), paint());
        s.set([id]);
        let c = cx(&d, &s, &paint);
        assert!(!over_raster_margin(&c, Point::new(150.0, 92.0)), "{placement}: blank corner of the shifted circle");
        assert!(over_raster_margin(&c, Point::new(180.0, 92.0)), "{placement}: painted shadow");
        assert!(!over_raster_margin(&c, Point::new(180.0, 70.0)), "{placement}: outside shadow bounds");
        let node = d.node(id).unwrap();
        assert!(raster_coverage(&c, node, Point::ORIGIN, &mut 0, &mut |_| None), "exhaustion keeps a conservative hit");
        let mut hidden = node.clone();
        hidden.visible = false;
        assert!(!raster_coverage(&c, &hidden, Point::new(180.0, 92.0), &mut 100, &mut |_| None));
        hidden.visible = true;
        hidden.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 100}), visible: true });
        assert!(raster_coverage(&c, &hidden, Point::ORIGIN, &mut 100, &mut |_| None), "failed evaluation keeps a conservative hit");
    }
}

/// The shadow of a clipped member shows inside the clipping path only, whether that path lies below
/// or above the art it clips.
#[test]
fn a_clipped_shadow_is_hit_inside_the_clipping_path_wherever_it_lies() {
    use vectorcraft_doc::{Appearance, ClippingPathAt, Effect, Node};
    let mut d = Document::new(400.0, 400.0);
    let mut rect =
        |x0: f64, x1: f64| Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(x0, 100.0, x1, 200.0)), Appearance::default_art());
    let (mut clip, mut art) = (rect(0.0, 300.0), rect(100.0, 200.0));
    clip.appearance = Appearance::default().into();
    art.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({"x": 150, "y": 0, "blur": 0}), visible: true });
    let mut group = Node::group(d.alloc_id(), vec![clip.into(), art.into()]);
    group.set_clips(true);
    let id = d.insert(d.default_layer(), 0, group).unwrap();
    let (s, paint) = (Selection::default(), paint());
    for (at, index) in [(ClippingPathAt::First, 0), (ClippingPathAt::Top, 1)] {
        d.put_clipping_paths(at);
        let c = cx(&d, &s, &paint);
        let node = d.node(id).unwrap();
        assert_eq!(node.clipping_path_index(), Some(index));
        assert!(raster_coverage(&c, node, Point::new(280.0, 150.0), &mut 100, &mut |_| None), "the shadow inside, {at:?}");
        assert!(!raster_coverage(&c, node, Point::new(330.0, 150.0), &mut 100, &mut |_| None), "the shadow outside, {at:?}");
    }
}

/// The margin of a Rasterize image that a Transform effect turns is where the image is drawn, for an
/// object alone and in a group whose Transform effect moves it by 10 pt: the corners of the turned square
/// of an unclipped image on white. Clipping to the circle clears those corners. An image without a
/// background paints only the art, its wide stroke included, which is no margin.
#[test]
fn selection_edge_raster_margin_follows_a_placed_image() {
    use vectorcraft_doc::{Appearance, Effect, Node};
    let effect = |id: &str, params: Value| Effect { id: id.into(), params, visible: true };
    for (background, clipping_mask, grouped) in
        [("white", false, false), ("white", false, true), ("white", true, false), ("transparent", false, false), ("transparent", false, true)]
    {
        let mut d = Document::new(400.0, 400.0);
        let mut id = d.alloc_id();
        let mut n = Node::path(id, craft_geom::shapes::ellipse(Rect::new(100.0, 100.0, 200.0, 200.0)), Appearance::default_art());
        let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": background, "clippingMask": clipping_mask});
        n.appearance.effects = vec![effect("rasterize", raster), effect("distort.transform", json!({"rotate": 45}))];
        if background == "transparent" {
            n.appearance.stroke_mut().unwrap().width = 20.0;
        }
        if grouped {
            id = d.alloc_id();
            n = Node::group(id, vec![std::sync::Arc::new(n)]);
            n.appearance.effects.push(effect("distort.transform", json!({"moveH": 10})));
        }
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let (mut s, paint) = (Selection::default(), paint());
        s.set([id]);
        let c = cx(&d, &s, &paint);
        let center = Point::new(if grouped { 160.0 } else { 150.0 }, 150.0);
        // The unclipped white image reaches 51 pt from the center on each side and 72 pt to each corner. The circle
        // with the wide stroke reaches 60 pt.
        let cases = match background {
            "white" => [((65.0, 0.0), !clipping_mask, "a corner of the image"), ((55.0, 30.0), false, "beside a side of the image")],
            _ => [((58.0, 10.0), false, "the stroke"), ((65.0, 0.0), false, "beside the stroke")],
        };
        for (at, over, what) in cases {
            assert_eq!(over_raster_margin(&c, center + Vec2::from(at)), over, "{background}, clipped {clipping_mask}, grouped {grouped}: {what}");
        }
        if !grouped {
            // In the strip that shears, right of the object's own box.
            let b = OrientedBox::aligned(Rect::new(100.0, 100.0, 200.0, 200.0));
            let shears = |y: f64| shear_edge(&c, &b, Point::new(208.0, y), Mods::default()).is_some();
            assert_eq!(shears(160.0), background == "transparent" || clipping_mask, "{background}, clipped {clipping_mask}: on the image");
            assert!(shears(180.0), "{background}: beside the image");
        }
    }
}

#[test]
fn selection_edge_raster_margin_scales_group_and_layer_image_padding() {
    use vectorcraft_doc::{Appearance, Effect};
    let effect = |id: &str, params: Value| Effect { id: id.into(), params, visible: true };
    for layer in [false, true] {
        let mut d = Document::new(400.0, 400.0);
        let id = d.alloc_id();
        let child = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), Appearance::default_art());
        let mut n = if layer { Node::layer(id, "Image layer", vectorcraft_doc::LayerColor::Preset(0)) } else { Node::group(id, vec![]) };
        n.children_mut().unwrap().push(std::sync::Arc::new(child));
        n.appearance.effects = vec![
            effect("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 16})),
            effect("distort.transform", json!({"scaleH": 200, "scaleV": 200})),
        ];
        let parent = (!layer).then_some(d.layers[0].id);
        d.insert(parent, 0, n).unwrap();
        let (mut s, paint) = (Selection::default(), paint());
        s.set([id]);
        let c = cx(&d, &s, &paint);
        // The scaled art ends at x = 250. The image adds 32 points of padding.
        assert!(over_raster_margin(&c, Point::new(274.0, 150.0)), "layer {layer}: inside the scaled padding");
        assert!(!over_raster_margin(&c, Point::new(290.0, 150.0)), "layer {layer}: outside the image");
    }
}

/// The Drop Shadow of an object falls from the moved image of one fill and from the other fill where it
/// is, and the space between them and between their shadows is no margin.
#[test]
fn selection_edge_raster_margin_keeps_the_parts_around_a_placed_image() {
    use vectorcraft_doc::{Appearance, Effect, Node};
    let effect = |id: &str, params: Value| Effect { id: id.into(), params, visible: true };
    let mut d = Document::new(400.0, 400.0);
    let id = d.alloc_id();
    let mut n = Node::path(id, craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 120.0, 120.0)), Appearance::default_art());
    let fill = n.appearance.items[0].clone();
    let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white"});
    let mut image = fill.clone();
    image.effects_mut().extend([effect("rasterize", raster), effect("distort.transform", json!({"moveH": 60}))]);
    n.appearance.items = vec![fill, image];
    n.appearance.effects = vec![effect("stylize.dropShadow", json!({"x": 0, "y": 50, "blur": 0}))];
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    let (mut s, paint) = (Selection::default(), paint());
    s.set([id]);
    let c = cx(&d, &s, &paint);
    for (at, over, what) in [
        ((170.0, 110.0), false, "the image, in the box of the art"),
        ((170.0, 160.0), true, "the shadow of the image"),
        ((110.0, 160.0), true, "the shadow of the fill"),
        ((140.0, 110.0), false, "between them"),
        ((140.0, 160.0), false, "between the shadows"),
    ] {
        assert_eq!(over_raster_margin(&c, Point::from(at)), over, "{what}");
    }
}

/// The Drop Shadow of a turned image without a background falls from its wide stroke, and with Create
/// Clipping Mask only from what the image keeps inside the path.
#[test]
fn selection_edge_raster_margin_clips_the_shadow_of_a_placed_image() {
    use vectorcraft_doc::{Appearance, Effect, Node};
    let effect = |id: &str, params: Value| Effect { id: id.into(), params, visible: true };
    for clipping_mask in [false, true] {
        let mut d = Document::new(400.0, 400.0);
        let id = d.alloc_id();
        let mut n = Node::path(id, craft_geom::shapes::ellipse(Rect::new(100.0, 100.0, 200.0, 200.0)), Appearance::default_art());
        n.appearance.stroke_mut().unwrap().width = 40.0;
        let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "transparent", "clippingMask": clipping_mask});
        n.appearance.effects = vec![
            effect("rasterize", raster),
            effect("distort.transform", json!({"rotate": 45})),
            effect("stylize.dropShadow", json!({"x": 0, "y": 100, "blur": 0})),
        ];
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let (mut s, paint) = (Selection::default(), paint());
        s.set([id]);
        let c = cx(&d, &s, &paint);
        // The shadow is around (150, 250). The path reaches 50 pt from there, and its stroke 70 pt.
        for (at, over, what) in [
            ((190.0, 250.0), true, "the shadow of the fill"),
            ((210.0, 250.0), !clipping_mask, "the shadow of the stroke, beside the path"),
            ((190.0, 290.0), !clipping_mask, "the shadow of the stroke, in the corner of the path's box"),
            ((205.0, 305.0), false, "outside the shadow"),
        ] {
            assert_eq!(over_raster_margin(&c, Point::from(at)), over, "clipped {clipping_mask}: {what}");
        }
    }
}

/// A hard shadow follows the remaining stroke band when trimming removes an inner lobe.
#[test]
fn hard_shadow_coverage_follows_trimmed_stroke_lobes() {
    use craft_geom::{BezPath, PathData};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, AppearanceItem, Effect, LineCap, StrokeLayer};
    use vectorcraft_effects::stroke::{
        curve_may_have_inner_lobe, trimmed_stroke_hit, trimmed_stroke_hit_segment, trims_inner_lobes, with_trim_inner_lobes,
    };

    vectorcraft_doc::hit::set_trimmed_stroke_hit(trimmed_stroke_hit, trimmed_stroke_hit_segment, trims_inner_lobes, curve_may_have_inner_lobe);
    let center = Point::new(200.0, 150.0);
    let mut path = BezPath::new();
    path.move_to(center + (30.0, 0.0));
    let arc = kurbo::Arc::new(center, (30.0, 30.0), 0.0, 1.5 * std::f64::consts::PI, 0.0);
    arc.to_cubic_beziers(0.01, |a, b, c| path.curve_to(a, b, c));
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 150.0);
    stroke.cap = LineCap::Butt;
    let appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() };
    let mut d = Document::new(800.0, 400.0);
    let mut n = Node::path(d.alloc_id(), PathData::from_bezpath(&path), appearance);
    let offset = Vec2::new(300.0, 0.0);
    n.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({"x": offset.x, "y": offset.y, "blur": 0}), visible: true });
    let (s, paint) = (Selection::default(), paint());
    let c = cx(&d, &s, &paint);
    let covers = |p| raster_coverage(&c, &n, p, &mut 100, &mut |_| None);
    let lobe = center + offset + (14.0, -14.0);
    assert!(with_trim_inner_lobes(false, || covers(lobe)));
    with_trim_inner_lobes(true, || {
        assert!(!covers(lobe));
        assert!(covers(center + offset + (-42.0, 42.0)));
    });
}

#[test]
fn selection_edge_three_d_shadows_keep_conservative_coverage() {
    use vectorcraft_doc::{Appearance, Effect, Node};
    for effect in [vectorcraft_effects::ROTATE, vectorcraft_effects::CLASSIC_ROTATE] {
        for placement in ["object", "fill", "stroke"] {
            for grouped in [false, true] {
                let mut d = Document::new(400.0, 400.0);
                let mut appearance = Appearance::default_art();
                if placement == "stroke" {
                    appearance.items.retain(|i| matches!(i, vectorcraft_doc::AppearanceItem::Stroke(_)));
                    appearance.stroke_mut().unwrap().width = 8.0;
                }
                let mut n = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 300.0)), appearance);
                let project = Effect {
                    id: effect.into(),
                    params: json!({"rotationX": 0, "rotationY": 0, "rotationZ": 45, "shade": false, "surface": "none"}),
                    visible: true,
                };
                if placement == "object" {
                    n.appearance.effects.push(project);
                } else {
                    n.appearance.items[0].effects_mut().push(project);
                }
                let projected = vectorcraft_effects::solid_art_in(Some(&d), &n).expect("projected fixture");
                let bounds = vectorcraft_effects::preview::visual_bounds(&d.symbol_boxes(), &n).unwrap();
                let at = Point::new(bounds.center().x, bounds.y0 - 6.0);
                assert!(at.y + 12.0 < 100.0, "shadow source is outside the original path");
                let (mut s, paint) = (Selection::default(), paint());
                assert!(
                    raster_coverage(&cx(&d, &s, &paint), &projected, at + Vec2::new(0.0, 12.0), &mut 4096, &mut |_| None),
                    "projected art really paints the shadow source"
                );
                let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 0, "y": -12, "blur": 0}), visible: true };
                if grouped {
                    n = Node::group(d.alloc_id(), vec![std::sync::Arc::new(n)]);
                    n.appearance.effects.push(shadow);
                } else if placement == "object" {
                    n.appearance.effects.push(shadow);
                } else {
                    n.appearance.items[0].effects_mut().push(shadow);
                }
                let id = n.id;
                d.insert(Some(d.layers[0].id), 0, n).unwrap();
                s.set([id]);
                let c = cx(&d, &s, &paint);
                assert!(over_raster_margin(&c, at), "{effect}, {placement}, grouped {grouped}: projected shadow");
                assert!(!over_raster_margin(&c, at - Vec2::new(0.0, 30.0)), "outside the shadow broad phase");
                let mut hidden = d.node(id).unwrap().clone();
                hidden.visible = false;
                assert!(!raster_coverage(&c, &hidden, at, &mut 4096, &mut |_| None));
                let mut unprojected = if grouped { d.node(id).unwrap().children().unwrap()[0].as_ref().clone() } else { d.node(id).unwrap().clone() };
                for fx in &mut unprojected.appearance.effects {
                    if vectorcraft_effects::is_three_d(&fx.id) {
                        fx.visible = false;
                    }
                }
                for item in &mut unprojected.appearance.items {
                    for fx in item.effects_mut() {
                        if vectorcraft_effects::is_three_d(&fx.id) {
                            fx.visible = false;
                        }
                    }
                }
                assert!(!raster_coverage(&c, &unprojected, at, &mut 4096, &mut |_| None), "disabled 3D leaves a real hole");
            }
        }
    }
}

#[test]
fn selection_edge_live_shadows_keep_conservative_coverage() {
    use vectorcraft_doc::pattern::{RepeatKind, RepeatSpec};
    use vectorcraft_doc::{Appearance, Effect, Node};
    for kind in ["envelope", "blend", "repeat"] {
        for grouped in [false, true] {
            let mut d = Document::new(400.0, 400.0);
            let source = std::sync::Arc::new(Node::path(
                d.alloc_id(),
                craft_geom::shapes::ellipse(Rect::new(100.0, 100.0, 300.0, 300.0)),
                Appearance::default_art(),
            ));
            let content = vec![source];
            let live = match kind {
                "envelope" => NodeKind::Envelope {
                    content,
                    kind: Box::new(vectorcraft_doc::EnvelopeKind::Warp {
                        style: "arc".into(),
                        bend: 50.0,
                        h: 0.0,
                        v: 0.0,
                        horizontal: true,
                        version: 0,
                    }),
                    fidelity: 50.0,
                    editing: false,
                    options: Default::default(),
                    frame: Box::new(Affine::IDENTITY),
                },
                "blend" => NodeKind::Blend { children: content, spec: Default::default() },
                _ => NodeKind::Repeat(RepeatSpec {
                    source: content,
                    kind: RepeatKind::Radial {
                        instances: 3,
                        radius: 50.0,
                        center: Point::new(200.0, 200.0),
                        reverse_overlap: false,
                        start_angle: 0.0,
                        end_angle: 360.0,
                    },
                }),
            };
            let mut n = Node::new(d.alloc_id(), live);
            if grouped {
                n = Node::group(d.alloc_id(), vec![std::sync::Arc::new(n)]);
            }
            n.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({"x": 0, "y": -12, "blur": 0}), visible: true });
            let id = n.id;
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            let (mut s, paint) = (Selection::default(), paint());
            s.set([id]);
            let c = cx(&d, &s, &paint);
            // This point misses the source circle. Unevaluated live art cannot prove a hole
            // there, including when an ordinary group casts the shadow from that live art.
            assert!(over_raster_margin(&c, Point::new(150.0, 92.0)), "{kind}, grouped {grouped}: uncertain silhouette");
            assert!(!over_raster_margin(&c, Point::new(150.0, 70.0)), "{kind}, grouped {grouped}: outside broad-phase bounds");
            let mut hidden = d.node(id).unwrap().clone();
            hidden.visible = false;
            assert!(!raster_coverage(&c, &hidden, Point::new(150.0, 92.0), &mut 100, &mut |_| None));
        }
    }
}

#[test]
fn selection_edge_brush_shadows_keep_conservative_coverage() {
    use craft_geom::Shape;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, Node};

    for placement in ["object", "stroke", "group"] {
        let mut d = Document::new(400.0, 400.0);
        let mut lib = vectorcraft_brush::library(&d);
        let (name, nib) = lib
            .iter_mut()
            .find_map(|brush| match &mut brush.kind {
                vectorcraft_brush::BrushKind::Calligraphic(nib) => Some((brush.name.clone(), nib)),
                _ => None,
            })
            .unwrap();
        nib.size = 20.0;
        nib.roundness = 100.0;
        nib.variation = [0.0; 3];
        vectorcraft_brush::store(&mut d, &lib);
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
        ap.stroke_mut().unwrap().brush = Some(name);
        let mut n = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 300.0)), ap);
        let source = Point::new(180.0, 110.0);
        let bp = n.stroke_path().unwrap();
        assert!(!n.appearance.stroke().unwrap().hits(&bp, craft_geom::FillRule::NonZero, source, 0.0));
        let art = vectorcraft_brush::expand(&d, &n).unwrap();
        assert!(
            art.children().unwrap().iter().any(|piece| piece.stroke_path().is_some_and(|bp| bp.winding(source) != 0)),
            "brush art reaches past the ordinary stroke"
        );
        let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"x": 0, "y": -30, "blur": 0}), visible: true };
        if placement == "group" {
            n = Node::group(d.alloc_id(), vec![std::sync::Arc::new(n)]);
        }
        if placement == "stroke" {
            n.appearance.stroke_mut().unwrap().effects.push(shadow);
        } else {
            n.appearance.effects.push(shadow);
        }
        let id = n.id;
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let (mut s, paint) = (Selection::default(), paint());
        s.set([id]);
        let c = cx(&d, &s, &paint);
        assert!(over_raster_margin(&c, source - Vec2::new(0.0, 30.0)), "{placement}: brush shadow keeps the margin protected");
        assert!(!over_raster_margin(&c, Point::new(180.0, 50.0)), "{placement}: outside the broad-phase shadow bounds");
    }
}

#[test]
fn selection_edge_brushed_masks_keep_uncertain_coverage() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node, OpacityMask};

    let d = Document::new(400.0, 400.0);
    let (s, paint) = (Selection::default(), paint());
    let c = cx(&d, &s, &paint);
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::WHITE), 2.0);
    ap.stroke_mut().unwrap().brush = Some("unresolved brush".into());
    let mut mask = OpacityMask::new(Node::path(NodeId(50), craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 300.0, 300.0)), ap), true);
    let at = Point::new(180.0, 110.0);
    let known = vectorcraft_brush::find(&d, "3 pt. Round").unwrap().name;
    for name in [known, "unresolved brush".into()] {
        std::sync::Arc::make_mut(&mut mask.art).appearance.stroke_mut().unwrap().brush = Some(name);
        for invert in [false, true] {
            mask.invert = invert;
            assert!(
                crate::xform::eyedropper::sample_mask_value(&c, &mask, at).is_none(),
                "brush coverage is uncertain, including unresolved definitions"
            );
        }
    }
    std::sync::Arc::make_mut(&mut mask.art).appearance.stroke_mut().unwrap().brush = None;
    mask.invert = false;
    assert_eq!(crate::xform::eyedropper::sample_mask_value(&c, &mask, at), Some(0.0), "ordinary strokes still establish holes");
}

#[test]
fn selection_edge_knockout_masks_keep_uncertain_coverage() {
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, Knockout, Node, OpacityMask};

    for layer in [false, true] {
        for nested in [false, true] {
            for isolate in [false, true] {
                for invert in [false, true] {
                    let mut d = Document::new(200.0, 200.0);
                    let mut art =
                        Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Appearance::default_art());
                    art.appearance.effects.push(Effect {
                        id: "stylize.dropShadow".into(),
                        params: json!({"x": 40, "y": 0, "blur": 0}),
                        visible: true,
                    });
                    let white = Node::path(
                        d.alloc_id(),
                        craft_geom::shapes::rectangle(Rect::new(85.0, 20.0, 120.0, 80.0)),
                        Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
                    );
                    let mut half = white.clone();
                    half.id = d.alloc_id();
                    half.opacity = 0.5;
                    let children = vec![Arc::new(white), Arc::new(half)];
                    let mut group = if layer {
                        let mut layer = Node::layer(d.alloc_id(), "Mask", vectorcraft_doc::LayerColor::Preset(0));
                        *layer.children_mut().unwrap() = children;
                        layer
                    } else {
                        Node::group(d.alloc_id(), children)
                    };
                    group.isolate = isolate;
                    let (s, paint) = (Selection::default(), paint());
                    let at = Point::new(92.0, 40.0);
                    for plain in [Knockout::Off, Knockout::Neutral] {
                        group.knockout = plain;
                        let mut mask = OpacityMask::new(group.clone(), true);
                        mask.invert = invert;
                        assert_eq!(
                            crate::xform::eyedropper::sample_mask_value(&cx(&d, &s, &paint), &mask, at).unwrap() > 0.0,
                            !invert,
                            "ordinary overlapping white art establishes coverage or an inverted hole"
                        );
                    }
                    group.knockout = Knockout::On;
                    if nested {
                        group = Node::group(d.alloc_id(), vec![Arc::new(group)]);
                    }
                    let mut mask = OpacityMask::new(group, true);
                    mask.invert = invert;
                    assert!(
                        crate::xform::eyedropper::sample_mask_value(&cx(&d, &s, &paint), &mask, at).is_none(),
                        "knockout coverage remains uncertain: layer {layer}, nested {nested}, isolate {isolate}, invert {invert}"
                    );
                    let mut hidden = mask.clone();
                    Arc::make_mut(&mut hidden.art).visible = false;
                    assert_eq!(
                        crate::xform::eyedropper::sample_mask_value(&cx(&d, &s, &paint), &hidden, at).unwrap() > 0.0,
                        invert,
                        "hidden knockout art retains known coverage"
                    );
                    art.extras_mut().mask = Some(Box::new(mask));
                    let id = art.id;
                    d.insert(Some(d.layers[0].id), 0, art).unwrap();
                    let mut selected = Selection::default();
                    selected.set([id]);
                    let c = cx(&d, &selected, &paint);
                    assert!(over_raster_margin(&c, at), "uncertain mask coverage protects the shadow");
                    assert!(!over_raster_margin(&c, Point::new(130.0, 40.0)), "outside the shadow broad phase");
                }
            }
        }
    }
}

#[test]
fn selection_edge_mask_sampling_composites_alpha_and_keeps_uncertain_coverage() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, Node, OpacityMask};
    let d = Document::new(200.0, 200.0);
    let (s, paint) = (Selection::default(), paint());
    let c = cx(&d, &s, &paint);
    let at = Point::new(40.0, 40.0);
    for clip in [false, true] {
        for invert in [false, true] {
            for color in [Color::BLACK, Color::WHITE] {
                let art = Node::path(
                    NodeId(50),
                    craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)),
                    Appearance::basic(Paint::solid(color), Paint::None, 0.0),
                );
                let mut mask = OpacityMask::new(art, clip);
                mask.invert = invert;
                let sample = |mask: &OpacityMask, at| crate::xform::eyedropper::sample_mask_value(&c, mask, at);
                assert_eq!(sample(&mask, at).unwrap() > 0.0, (color == Color::WHITE) != invert);
                assert_eq!(sample(&mask, Point::ORIGIN).unwrap() > 0.0, clip == invert);
                std::sync::Arc::make_mut(&mut mask.art).opacity = 0.5;
                assert!(sample(&mask, at).is_some());
                if (!clip && color == Color::BLACK) || (clip && invert && color == Color::WHITE) {
                    assert!(sample(&mask, at).unwrap() > 0.0, "partial alpha must not become a hole");
                }
                std::sync::Arc::make_mut(&mut mask.art).visible = false;
                assert_eq!(sample(&mask, at).unwrap() > 0.0, clip == invert);
                std::sync::Arc::make_mut(&mut mask.art).visible = true;
                std::sync::Arc::make_mut(&mut mask.art).appearance.effects.push(Effect {
                    id: "stylize.dropShadow".into(),
                    params: json!({}),
                    visible: true,
                });
                assert!(sample(&mask, at).is_none(), "uncertain effect coverage preserves the broad-phase hit");
            }
        }
    }
    let white = Node::path(
        NodeId(60),
        craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)),
        Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
    );
    let mut black = white.clone();
    black.id = NodeId(61);
    *black.appearance.items[0].paint_mut() = Paint::solid(Color::BLACK);
    for alpha in [1.0, 0.5, 0.0] {
        black.opacity = alpha;
        let mask = OpacityMask::new(Node::group(NodeId(62), vec![std::sync::Arc::new(white.clone()), std::sync::Arc::new(black.clone())]), true);
        let value = crate::xform::eyedropper::sample_mask_value(&c, &mask, at).unwrap();
        assert_eq!(value > 0.0, alpha < 1.0, "black over white must composite before becoming coverage");
    }
}

/// A white square in a template layer of a mask's art lets the masked art show only while the view
/// shows template layers; art beside it counts either way.
#[test]
fn selection_edge_mask_sampling_leaves_out_hidden_template_layers() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, LayerColor, Node, OpacityMask};
    let white = |id, x: f64| {
        let square = craft_geom::shapes::rectangle(Rect::new(x, 20.0, x + 40.0, 60.0));
        std::sync::Arc::new(Node::path(NodeId(id), square, Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0)))
    };
    let mut layer = Node::layer(NodeId(50), "Template", LayerColor::Preset(0));
    if let NodeKind::Layer { template, children, .. } = &mut layer.kind {
        *template = true;
        children.push(white(51, 20.0));
    }
    let mask = OpacityMask::new(Node::group(NodeId(52), vec![std::sync::Arc::new(layer), white(53, 100.0)]), true);
    let d = Document::new(200.0, 200.0);
    let (s, paint) = (Selection::default(), paint());
    let lets_through = |hide_templates: bool, x: f64| {
        let c = ToolContext { hide_templates, ..cx(&d, &s, &paint) };
        crate::xform::eyedropper::sample_mask_value(&c, &mask, Point::new(x, 40.0)).unwrap() > 0.0
    };
    assert!(lets_through(false, 40.0), "the template is shown");
    assert!(!lets_through(true, 40.0), "the template is hidden");
    assert!(lets_through(true, 120.0), "art outside the template");
}

#[test]
fn selection_edge_mask_coverage_qualifies_the_margin() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, Node, OpacityMask};
    for (color, invert, blocked) in
        [(Color::WHITE, false, true), (Color::BLACK, false, false), (Color::WHITE, true, false), (Color::BLACK, true, true)]
    {
        let mut d = Document::new(200.0, 200.0);
        let id = d.alloc_id();
        let mut art = Node::path(id, craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Appearance::default_art());
        art.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({"x": 40, "y": 0, "blur": 0}), visible: true });
        let mask = Node::path(
            d.alloc_id(),
            craft_geom::shapes::rectangle(Rect::new(85.0, 20.0, 120.0, 80.0)),
            Appearance::basic(Paint::solid(color), Paint::None, 0.0),
        );
        let mut mask = OpacityMask::new(mask, true);
        mask.invert = invert;
        art.extras_mut().mask = Some(Box::new(mask));
        d.insert(Some(d.layers[0].id), 0, art).unwrap();
        let (mut s, paint) = (Selection::default(), paint());
        s.set([id]);
        assert_eq!(over_raster_margin(&cx(&d, &s, &paint), Point::new(92.0, 40.0)), blocked, "{color:?}, invert {invert}");
    }
}

/// The normal arrow needs no artwork hit when the selection is empty. Alt still needs the hit
/// to show that it can copy the object, and shows the normal arrow on a miss.
#[test]
fn empty_selection_cursor_checks_art_only_with_alt() {
    use vectorcraft_doc::locked_artboard_measures;

    let (mut d, _) = doc_with_rect();
    d.artboards[0].rect = Rect::new(350.0, 350.0, 450.0, 450.0);
    d.artboards[0].locked = true;
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { snap_to_point: false, ..cx(&d, &s, &p) };
    let t = SelectionTool::default();
    let art = Point::new(150.0, 150.0);
    let empty = Point::new(300.0, 300.0);
    let alt = Mods { alt: true, ..Mods::default() };

    let before = locked_artboard_measures();
    assert_eq!(t.cursor(&c, art, Mods::default()), Cursor::Arrow);
    assert_eq!(t.cursor(&c, empty, Mods::default()), Cursor::Arrow);
    assert_eq!(locked_artboard_measures(), before, "the normal arrow requires no art walk");

    assert_eq!(t.cursor(&c, art, alt), Cursor::SelectionMove);
    assert!(locked_artboard_measures() > before, "Alt measures art against the locked artboard");
    assert_eq!(t.cursor(&c, empty, alt), Cursor::Arrow);
}

/// Our two overlapping paths are isolated inside a blend key that turns them a quarter turn.
#[test]
fn select_behind_reaches_the_drawn_bounds_of_an_isolated_turned_blend_key() {
    use std::sync::Arc;
    let mut d = Document::new(500.0, 500.0);
    let (key, back, front) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let path = craft_geom::shapes::rectangle(Rect::new(70.0, 90.0, 130.0, 110.0));
    let art = vectorcraft_doc::Appearance::default_art();
    let group = Node::group(key, vec![Arc::new(Node::path(back, path.clone(), art.clone())), Arc::new(Node::path(front, path, art))]);
    let transform = add_turned_blend_key(&mut d, group);
    let at = transform * Point::new(122.0, 100.0);
    assert!(!d.node(front).unwrap().geometric_bounds().unwrap().contains(at));
    let (mut selected, paint) = (Selection::default(), paint());
    selected.set([front]);
    let c = ToolContext { isolation: Some(key), select_behind: true, behind_armed: true, ..cx(&d, &selected, &paint) };
    assert_eq!(object_behind(&c, at), Some(back), "the drawn stack contains the back path");
    assert!(selects_behind_at(&c, at), "the bounds admission must reach the drawn key, outside its stored bounds");
}

#[test]
fn preferred_snap_targets_fall_back_to_grid_after_a_fractional_miss() {
    let (mut doc, id) = doc_with_rect();
    doc.grid = vectorcraft_doc::GridPrefs { spacing: 20.0, subdivisions: 1 };
    let mut selection = Selection::default();
    selection.add(id);
    let paint = paint();
    let c = ToolContext { snap_to_grid: true, smart_guides: false, prefer_snap_targets_over_grid: true, ..cx(&doc, &selection, &paint) };
    let start = Point::new(150.0, 150.0);
    let delta = Vec2::new(13.1, 0.0);
    let mut snap = MoveSnap::new(&c);
    let (moved, _) = snap.snap(&c, start, delta, false);
    assert!(moved_by(moved, (20.0, 0.0)), "{moved:?}");
    let (moved, _) = snap.snap_along(&c, start, delta, false);
    assert!(moved_by(moved, (20.0, 0.0)), "{moved:?}");
}

#[test]
fn preferred_snap_targets_keep_exact_shift_alignment_with_guides_hidden() {
    let (mut doc, id) = doc_with_rect();
    doc.grid = vectorcraft_doc::GridPrefs { spacing: 20.0, subdivisions: 1 };
    let other = doc.alloc_id();
    let other_path = craft_geom::shapes::rectangle(Rect::new(113.0, 300.0, 213.0, 400.0));
    doc.insert(Some(doc.layers[0].id), 1, vectorcraft_doc::Node::path(other, other_path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut selection = Selection::default();
    selection.add(id);
    let paint = paint();
    let c = ToolContext {
        snap_to_grid: true,
        smart_guides: true,
        alignment_guides: false,
        prefer_snap_targets_over_grid: true,
        ..cx(&doc, &selection, &paint)
    };
    let (moved, guides) = MoveSnap::new(&c).snap_along(&c, Point::new(150.0, 150.0), Vec2::new(13.0, 0.0), false);
    assert_eq!(moved, Vec2::new(13.0, 0.0));
    assert!(guides.is_empty(), "{guides:?}");
}

/// A Shift-move with an anchor and a ruler guide in reach goes to the ruler guide, with the grid on
/// as with it off.
#[test]
fn preferred_snap_targets_order_an_anchor_and_a_ruler_guide_as_without_the_grid() {
    let (mut doc, id) = doc_with_rect();
    doc.grid = vectorcraft_doc::GridPrefs { spacing: 20.0, subdivisions: 1 };
    doc.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 166.0));
    let other = doc.alloc_id();
    let other_path = craft_geom::shapes::rectangle(Rect::new(163.0, 151.0, 260.0, 300.0));
    doc.insert(Some(doc.layers[0].id), 1, vectorcraft_doc::Node::path(other, other_path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut selection = Selection::default();
    selection.add(id);
    let paint = paint();
    let c = ToolContext { smart_guides: true, snap_to_point: true, prefer_snap_targets_over_grid: true, ..cx(&doc, &selection, &paint) };
    for snap_to_grid in [false, true] {
        let c = ToolContext { snap_to_grid, ..c };
        let (moved, _) = MoveSnap::new(&c).snap_along(&c, Point::new(150.0, 150.0), Vec2::new(13.2, 0.0), false);
        assert!(moved_by(moved, (16.0, 0.0)), "grid {snap_to_grid}: {moved:?}");
    }
}

/// With Smart Guides off, Snap to Point holds a Shift-move whose grabbed point is exactly on a
/// ruler guide there, instead of handing it to the grid.
#[test]
fn preferred_snap_targets_keep_a_shift_move_exactly_on_a_ruler_guide() {
    let (mut doc, id) = doc_with_rect();
    doc.grid = vectorcraft_doc::GridPrefs { spacing: 20.0, subdivisions: 1 };
    doc.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 163.0));
    let mut selection = Selection::default();
    selection.add(id);
    let paint = paint();
    let c = ToolContext {
        snap_to_grid: true,
        smart_guides: false,
        snap_to_point: true,
        prefer_snap_targets_over_grid: true,
        ..cx(&doc, &selection, &paint)
    };
    let start = Point::new(150.0, 150.0);
    let (moved, _) = MoveSnap::new(&c).snap_along(&c, start, Vec2::new(13.0, 0.0), false);
    assert!(moved_by(moved, (13.0, 0.0)), "exactly on the guide: {moved:?}");
    let (moved, _) = MoveSnap::new(&c).snap_along(&c, start, Vec2::new(13.1, 0.0), false);
    assert!(moved_by(moved, (13.0, 0.0)), "near the guide: {moved:?}");
}

/// A connector's label belongs to its connector as a member to its group: a press or a marquee on the label selects
/// the connector, a double-click selects the label, and the selected label is an object like any other.
#[test]
fn a_connectors_label_is_reached_through_its_connector() {
    use vectorcraft_doc::connector::{Connector, Label, Route};
    use vectorcraft_doc::{Appearance, Node, NodeKind, TextObject};
    let (mut d, _) = doc_with_rect();
    let layer = d.layers[0].id;
    let mut wire = Node::path(d.alloc_id(), craft_geom::shapes::line(Point::new(300.0, 300.0), Point::new(500.0, 300.0)), Appearance::default_art());
    wire.extras_mut().connector = Some(Connector { route: Route::Straight, start: None, end: None, keep_copied_route: false, radius: None });
    let wire = d.insert(Some(layer), usize::MAX, wire).unwrap();
    let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(400.0, 500.0), "yes", Default::default()))));
    text.extras_mut().connector_label = Some(Label { connector: wire, at: 0.5, offset: Vec2::ZERO, placed: Point::ZERO });
    let text = d.insert(Some(layer), usize::MAX, text).unwrap();
    let at = d.node(text).unwrap().geometric_bounds().unwrap().center();
    let (none, p) = (Selection::default(), paint());
    let mut entered = Selection::default();
    entered.add(text);
    let set = |id: NodeId| Action::Exec("select.set".into(), json!({"ids": [id.0]}));
    let enter = vec![Action::Exec("connector.label".into(), json!({"id": wire.0}))];
    let around = (Point::new(at.x - 60.0, at.y - 60.0), Point::new(at.x + 60.0, at.y + 60.0));
    let c = cx(&d, &none, &p);
    assert_eq!(SelectionTool::default().pointer(&c, &ev(PointerKind::Down, at.x, at.y)), vec![set(wire)]);
    assert_eq!(SelectionTool::default().pointer(&c, &ev(PointerKind::DoubleClick, at.x, at.y)), enter);
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Down, around.0.x, around.0.y));
    t.pointer(&c, &ev(PointerKind::Drag, around.1.x, around.1.y));
    assert_eq!(t.pointer(&c, &ev(PointerKind::Up, around.1.x, around.1.y)), vec![set(wire)]);
    // Selected, the label is pressed and edited itself.
    let c = cx(&d, &entered, &p);
    assert_eq!(SelectionTool::default().pointer(&c, &ev(PointerKind::Down, at.x, at.y)), vec![]);
    assert_eq!(SelectionTool::default().pointer(&c, &ev(PointerKind::DoubleClick, at.x, at.y)), vec![Action::SwitchTool("type".into())]);
}
