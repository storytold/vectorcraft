//! Slice layout: object slices follow their objects, clipping, numbering and auto slices.

use std::sync::Arc;

use craft_geom::{Point, Rect, shapes};
use proptest::prelude::*;

use crate::marks::TrimMarks;
use crate::slices::auto_slices;
use crate::{Appearance, Document, Node, NodeKind, Slice, SliceOptions, SliceSource};

fn rect(d: &mut Document, r: Rect) -> crate::NodeId {
    let l = d.layers[0].id;
    let id = d.alloc_id();
    d.insert(Some(l), usize::MAX, Node::path(id, shapes::rectangle(r), Appearance::basic(crate::color::Paint::None, crate::color::Paint::None, 0.0)))
        .unwrap();
    id
}

fn user(d: &mut Document, r: Rect) -> crate::NodeId {
    let id = d.alloc_id();
    d.slices.push(Slice { id, rect: r, options: SliceOptions::default() });
    id
}

#[test]
fn a_slice_group_requires_trim_marks() {
    let mut d = Document::new(100.0, 100.0);
    let bounds = Rect::new(20.0, 20.0, 80.0, 80.0);
    let id = rect(&mut d, bounds);
    let mut object = d.remove(id).unwrap();
    Arc::make_mut(&mut object).extras_mut().slice = Some(Box::default());
    let marks = TrimMarks::default().group(bounds, &mut || d.alloc_id());

    let mut clipping = marks.clone();
    let NodeKind::Group { clip, .. } = &mut clipping.kind else { panic!("trim marks form a group") };
    *clip = true;
    let filled_path = Node::path(d.alloc_id(), shapes::rectangle(bounds), Appearance::default_art());
    let mut filled = Node::group(d.alloc_id(), vec![Arc::new(filled_path)]);
    filled.name = Some(TrimMarks::GROUP_NAME.into());
    let mut empty = Node::group(d.alloc_id(), vec![]);
    empty.name = Some(TrimMarks::GROUP_NAME.into());

    for (marks, expected) in [(marks, Some(id)), (clipping, None), (filled, None), (empty, None)] {
        let group = Node::group(d.alloc_id(), vec![object.clone(), Arc::new(marks)]);
        assert_eq!(group.sliced().map(|node| node.id), expected);
    }
}

/// How many of `rects` hold point `p` (strictly inside).
fn holders(rects: &[Rect], p: Point) -> usize {
    rects.iter().filter(|r| r.x0 < p.x && p.x < r.x1 && r.y0 < p.y && p.y < r.y1).count()
}

#[test]
fn an_object_slice_follows_its_object_and_numbers_run_by_rows() {
    let mut d = Document::new(300.0, 200.0);
    let a = rect(&mut d, Rect::new(100.0, 50.0, 200.0, 150.0));
    // With Clip to Artboard on, the art is not measured.
    let layout = |d: &Document| d.slice_layout(|_| panic!("the artboard sets the region"));
    assert!(layout(&d).is_empty(), "no slices, no auto slices");
    d.node_mut(a).unwrap().extras_mut().slice = Some(Box::default());
    let lay = layout(&d);
    let own = lay.iter().find(|s| s.id == Some(a)).unwrap();
    assert_eq!((own.source, own.rect), (SliceSource::Object, Rect::new(100.0, 50.0, 200.0, 150.0)));
    // Three rows: the band above, the object's row (left, object, right) and the band below.
    assert_eq!(lay.len(), 5);
    assert_eq!(lay.iter().map(|s| s.number).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
    assert_eq!(own.number, 3);
    assert_eq!(d.slice_name(own), "Untitled-1_03");
    // Moving the object moves its slice.
    d.node_mut(a).unwrap().transform(craft_geom::Affine::translate((-50.0, 0.0)), crate::Scaling::default());
    assert_eq!(layout(&d).iter().find(|s| s.id == Some(a)).unwrap().rect, Rect::new(50.0, 50.0, 150.0, 150.0));
    // Hidden objects have no slice.
    d.node_mut(a).unwrap().visible = false;
    assert!(layout(&d).is_empty());
}

/// Insert an empty layer in `parent` (`None`: the top level).
fn layer(d: &mut Document, parent: Option<crate::NodeId>) -> crate::NodeId {
    let id = d.alloc_id();
    d.insert(parent, usize::MAX, Node::layer(id, "L", crate::LayerColor::Preset(0))).unwrap()
}

fn rect_in(d: &mut Document, parent: crate::NodeId, r: Rect) -> crate::NodeId {
    let id = d.alloc_id();
    let paint = Appearance::basic(crate::color::Paint::None, crate::color::Paint::None, 0.0);
    d.insert(Some(parent), usize::MAX, Node::path(id, shapes::rectangle(r), paint)).unwrap()
}

fn set_template(d: &mut Document, id: crate::NodeId, on: bool) {
    let crate::NodeKind::Layer { template, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("not a layer") };
    *template = on;
}

#[test]
fn a_layer_slice_covers_the_art_the_layer_and_its_sublayers_show() {
    let mut d = Document::new(300.0, 200.0);
    let l = layer(&mut d, None);
    let sub = layer(&mut d, Some(l));
    let nested = layer(&mut d, Some(sub));
    let a = rect_in(&mut d, l, Rect::new(100.0, 50.0, 120.0, 70.0));
    let b = rect_in(&mut d, sub, Rect::new(150.0, 50.0, 170.0, 90.0));
    let c = rect_in(&mut d, nested, Rect::new(200.0, 100.0, 210.0, 110.0));
    d.node_mut(l).unwrap().extras_mut().slice = Some(Box::default());
    let own = |d: &Document| {
        let laid_out = d.slice_layout(Document::art_bounds).into_iter().find(|s| s.id == Some(l)).map(|s| s.rect);
        assert_eq!(laid_out, d.slice_bounds(l), "the layout and the bounds agree");
        laid_out
    };
    assert_eq!(own(&d), Some(Rect::new(100.0, 50.0, 210.0, 110.0)));
    // It follows its art.
    d.node_mut(a).unwrap().transform(craft_geom::Affine::translate((-50.0, 0.0)), crate::Scaling::default());
    assert_eq!(own(&d), Some(Rect::new(50.0, 50.0, 210.0, 110.0)));
    // Hidden objects, template sublayers and guides, at any depth in sublayers, add nothing.
    d.node_mut(a).unwrap().visible = false;
    assert_eq!(own(&d), Some(Rect::new(150.0, 50.0, 210.0, 110.0)));
    set_template(&mut d, nested, true);
    assert_eq!(own(&d), Some(Rect::new(150.0, 50.0, 170.0, 90.0)));
    set_template(&mut d, nested, false);
    let crate::NodeKind::Path { guide, .. } = &mut d.node_mut(c).unwrap().kind else { panic!("not a path") };
    *guide = true;
    assert_eq!(own(&d), Some(Rect::new(150.0, 50.0, 170.0, 90.0)));
    // A layer that shows no art has no slice area.
    d.node_mut(b).unwrap().visible = false;
    assert_eq!(own(&d), None);
    assert!(d.slice_layout(Document::art_bounds).is_empty());
    assert!(d.is_slice(l), "the layer keeps its slice options");
}

/// Hidden objects and guides in a group or an Intertwine group in the layer add nothing to its slice
/// either.
#[test]
fn a_layer_slice_leaves_out_hidden_objects_and_guides_in_groups() {
    for intertwined in [false, true] {
        let mut d = Document::new(300.0, 200.0);
        let l = layer(&mut d, None);
        let group = d.alloc_id();
        let kind =
            if intertwined { crate::NodeKind::Intertwine { children: vec![] } } else { crate::NodeKind::Group { children: vec![], clip: false } };
        d.insert(Some(l), usize::MAX, Node::new(group, kind)).unwrap();
        let a = rect_in(&mut d, group, Rect::new(10.0, 10.0, 60.0, 60.0));
        let hidden = rect_in(&mut d, group, Rect::new(200.0, 10.0, 220.0, 60.0));
        let guide = rect_in(&mut d, group, Rect::new(10.0, 150.0, 60.0, 160.0));
        d.node_mut(hidden).unwrap().visible = false;
        let crate::NodeKind::Path { guide: on, .. } = &mut d.node_mut(guide).unwrap().kind else { panic!("not a path") };
        *on = true;
        d.node_mut(l).unwrap().extras_mut().slice = Some(Box::default());
        assert_eq!(d.slice_bounds(l), Some(Rect::new(10.0, 10.0, 60.0, 60.0)), "intertwined: {intertwined}");
        d.node_mut(a).unwrap().visible = false;
        assert_eq!((d.slice_bounds(l), d.object_slices()), (None, vec![]), "intertwined: {intertwined}");
    }
}

/// The slice of a symbol instance, and of the layer it is in, covers the symbol's art.
#[test]
fn an_object_slice_measures_a_symbol_instance_by_its_art() {
    let mut d = Document::new(300.0, 200.0);
    let l = layer(&mut d, None);
    let paint = Appearance::basic(crate::color::Paint::None, crate::color::Paint::None, 0.0);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), paint);
    d.symbols.push(crate::Symbol { dynamic: false, name: "Box".into(), art: std::sync::Arc::new(art) });
    let id = d.alloc_id();
    let xf = craft_geom::Affine::translate((20.0, 30.0));
    d.insert(Some(l), usize::MAX, Node::new(id, crate::NodeKind::SymbolInstance { symbol: "Box".into(), xf })).unwrap();
    for n in [id, l] {
        d.node_mut(n).unwrap().extras_mut().slice = Some(Box::default());
    }
    let shown = Rect::new(20.0, 30.0, 120.0, 80.0);
    assert_eq!(d.object_slices(), [(l, shown), (id, shown)]);
    assert_eq!((d.slice_bounds(id), d.slice_bounds(l)), (Some(shown), Some(shown)));
}

#[test]
fn a_hidden_or_template_layer_has_no_slice_area() {
    let mut d = Document::new(300.0, 200.0);
    let l = layer(&mut d, None);
    let sub = layer(&mut d, Some(l));
    rect_in(&mut d, sub, Rect::new(100.0, 50.0, 120.0, 70.0));
    d.node_mut(sub).unwrap().extras_mut().slice = Some(Box::default());
    let shown = Rect::new(100.0, 50.0, 120.0, 70.0);
    assert_eq!(d.slice_bounds(sub), Some(shown));
    // The layer itself, then the layer it is in.
    for id in [sub, l] {
        d.node_mut(id).unwrap().visible = false;
        assert_eq!((d.slice_bounds(sub), d.object_slices()), (None, vec![]));
        d.node_mut(id).unwrap().visible = true;
        set_template(&mut d, id, true);
        assert_eq!((d.slice_bounds(sub), d.object_slices()), (None, vec![]));
        set_template(&mut d, id, false);
        assert_eq!((d.slice_bounds(sub), d.object_slices()), (Some(shown), vec![(sub, shown)]));
    }
}

#[test]
fn clip_to_artboard_clips_slices_and_off_covers_the_art() {
    let mut d = Document::new(100.0, 100.0);
    let s = user(&mut d, Rect::new(50.0, 50.0, 150.0, 150.0));
    let layout = |d: &Document| d.slice_layout(Document::art_bounds);
    let own = |d: &Document| layout(d).into_iter().find(|a| a.id == Some(s)).unwrap().rect;
    assert_eq!(own(&d), Rect::new(50.0, 50.0, 100.0, 100.0));
    let lay = layout(&d);
    let autos: Vec<Rect> = lay.iter().filter(|a| a.source == SliceSource::Auto).map(|a| a.rect).collect();
    assert_eq!(autos.iter().map(|r| r.area()).sum::<f64>(), 100.0 * 100.0 - 50.0 * 50.0);
    d.slices_clip_to_artboard = false;
    assert_eq!(own(&d), Rect::new(50.0, 50.0, 150.0, 150.0));
    // The region is now the slice itself (no art): nothing left for auto slices.
    assert_eq!(layout(&d).len(), 1);
    rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0));
    let total: f64 = layout(&d).iter().map(|a| a.rect.area()).sum();
    assert_eq!(total, 150.0 * 150.0);
    // The region is as large as the art the caller measures. The slice stays where it is.
    let wide = d.slice_layout(|_| Some(Rect::new(-50.0, 0.0, 20.0, 20.0)));
    assert_eq!(wide.iter().map(|a| a.rect.area()).sum::<f64>(), 200.0 * 150.0);
    assert_eq!(wide.iter().find(|a| a.id == Some(s)).unwrap().rect, own(&d));
}

#[test]
fn slices_survive_a_native_round_trip_and_old_files_load() {
    let mut d = Document::new(100.0, 100.0);
    let a = rect(&mut d, Rect::new(10.0, 10.0, 20.0, 20.0));
    d.node_mut(a).unwrap().extras_mut().slice =
        Some(Box::new(SliceOptions { kind: crate::SliceKind::NoImage, text: "<b>hi</b>".into(), ..Default::default() }));
    let s = user(&mut d, Rect::new(30.0, 30.0, 60.0, 60.0));
    d.slice_mut(s).unwrap().options.url = "https://example.com".into();
    d.slices_clip_to_artboard = false;
    let json = serde_json::to_string(&d).unwrap();
    let back: Document = serde_json::from_str(&json).unwrap();
    assert_eq!(back.slices, d.slices);
    assert_eq!(back.node(a).unwrap().extras().slice, d.node(a).unwrap().extras().slice);
    assert!(!back.slices_clip_to_artboard);
    // A document without slices writes none of the new keys (older readers see what they knew).
    let plain = serde_json::to_string(&Document::new(10.0, 10.0)).unwrap();
    assert!(!plain.contains("slice"), "{plain}");
    let old: Document = serde_json::from_str(&plain).unwrap();
    assert!(old.slices.is_empty() && old.slices_clip_to_artboard);
}

#[test]
fn auto_slices_fill_around_a_slice_in_rows() {
    let autos = auto_slices(Rect::new(0.0, 0.0, 90.0, 90.0), &[Rect::new(30.0, 30.0, 60.0, 60.0)]);
    let mut got: Vec<(f64, f64, f64, f64)> = autos.iter().map(|r| (r.x0, r.y0, r.x1, r.y1)).collect();
    got.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
    assert_eq!(got, [(0.0, 0.0, 90.0, 30.0), (0.0, 30.0, 30.0, 60.0), (60.0, 30.0, 90.0, 60.0), (0.0, 60.0, 90.0, 90.0)]);
    // Spans that continue down one column merge.
    let autos = auto_slices(Rect::new(0.0, 0.0, 90.0, 90.0), &[Rect::new(30.0, 0.0, 60.0, 40.0), Rect::new(30.0, 40.0, 60.0, 90.0)]);
    assert_eq!(autos.len(), 2, "{autos:?}");
}

fn arb_rect() -> impl Strategy<Value = Rect> {
    (-20.0..120.0f64, -20.0..120.0f64, 1.0..80.0f64, 1.0..80.0f64).prop_map(|(x, y, w, h)| Rect::new(x, y, x + w, y + h))
}

proptest! {
    /// Auto slices never overlap each other or the slices, and with the slices they cover the
    /// whole region.
    #[test]
    fn auto_slices_cover_without_overlap(cut in prop::collection::vec(arb_rect(), 0..8)) {
        let region = Rect::new(0.0, 0.0, 100.0, 100.0);
        let autos = auto_slices(region, &cut);
        for r in &autos {
            prop_assert!(r.x0 >= region.x0 && r.y0 >= region.y0 && r.x1 <= region.x1 && r.y1 <= region.y1, "{r:?} leaves the region");
        }
        // Sample off every edge (edges are at integers plus random fractions; the samples sit at
        // odd 1/8ths, which a random float edge practically never hits).
        for i in 0..50 {
            for j in 0..50 {
                let p = Point::new(i as f64 * 2.0 + 0.125 * 7.0, j as f64 * 2.0 + 0.125 * 3.0);
                let in_cut = holders(&cut, p) > 0;
                let in_auto = holders(&autos, p);
                prop_assert!(in_auto <= 1, "{p:?} in {in_auto} auto slices");
                prop_assert!(in_cut != (in_auto == 1), "{p:?}: in a slice {in_cut}, in an auto slice {in_auto}");
            }
        }
    }
}
