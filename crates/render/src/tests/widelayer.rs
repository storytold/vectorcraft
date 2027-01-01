//! A wide layer keeps its members' cull bounds between frames, so a frame that draws a small part
//! of it, such as the part an edit changed, does not look at every member.

use super::*;
use crate::renderer::with_wide_layer_budget;
use crate::tests_fontchange::fonts_steady;
use vectorcraft_doc::NodeId;

const RED: [u8; 4] = [255, 0, 0, 255];

/// A 400 × 400 document whose one layer holds `count` black squares, 8 × 8 pt, one every 10 pt in
/// rows of 40, and the ids of the squares in drawing order.
fn wide_layer(count: i32) -> (Document, Vec<NodeId>) {
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    let squares: Vec<_> = (0..count)
        .map(|i| {
            let (x, y) = (f64::from(i % 40) * 10.0, f64::from(i / 40) * 10.0);
            Arc::new(rect_node(&mut d, Rect::new(x, y, x + 8.0, y + 8.0), Paint::solid(Color::BLACK), Paint::None, 0.0))
        })
        .collect();
    let ids = squares.iter().map(|s| s.id).collect();
    d.children_mut(Some(layer)).unwrap().extend(squares);
    (d, ids)
}

fn red() -> Paint {
    Paint::solid(Color::rgb(1.0, 0.0, 0.0))
}

/// The 40 × 40 pixels at `(x, y)` of `d` at 100%, drawn by `r` after `old` as the canvas draws
/// the part an edit changed, checked against a renderer that has drawn nothing before.
fn part(r: &mut Renderer, old: &Document, d: &Document, (x, y): (f64, f64)) -> Rendered {
    let opts = RenderOptions::default();
    r.changed(old, d, &opts);
    let view = Affine::translate((-x, -y));
    let drawn = r.render(d, 40, 40, view, &opts);
    let mut fresh = Renderer::new();
    let expected = fresh.render(d, 40, 40, view, &opts);
    assert!(drawn.pixels == expected.pixels, "the part at ({x}, {y}) draws as a fresh renderer draws it");
    assert_eq!((r.stats.drawn, r.stats.culled), (fresh.stats.drawn, fresh.stats.culled));
    drawn
}

/// What `step` returns from a run in which nothing changed that makes a renderer let go of the
/// bounds it keeps: placed files read, fonts and plug-ins. Other tests can change those while
/// `step` runs, so it runs up to 100 times.
pub(super) fn with_bounds_kept<T>(mut step: impl FnMut() -> T) -> T {
    let revisions = || (vectorcraft_doc::placed_document::reads_revision(), vectorcraft_text::layout_inputs(), crate::effects::plugin_revision());
    for _ in 0..100 {
        let before = revisions();
        let out = step();
        if revisions() == before {
            return out;
        }
    }
    panic!("kept bounds were let go during each of 100 runs");
}

#[test]
fn an_edit_in_a_wide_layer_looks_only_at_the_members_in_the_part_it_draws() {
    let _fonts = fonts_steady();
    // 1,600 squares, and 2,100, which a frame of the whole page also culls by their boxes when
    // all are plain paths.
    for count in [1_600, 2_100] {
        let (d, ids) = wide_layer(count);
        let looked_up = with_bounds_kept(|| {
            let mut r = Renderer::new();
            r.render(&d, 400, 400, Affine::IDENTITY, &RenderOptions::default());
            // The first squares turn red, one per edit. Their 40 × 40 pt part holds 25 squares,
            // counting those that reach into the two-pixel margin. Looking at every member looks
            // up two bounds per member: one to measure the layer and one to cull the member.
            let mut looked_up = vec![];
            let mut before = d.clone();
            let mut undone = d.clone();
            for &id in &ids[..4] {
                let mut next = before.clone();
                next.node_mut(id).unwrap().appearance = Appearance::basic(red(), Paint::None, 0.0).into();
                assert_eq!(part(&mut r, &before, &next, (0.0, 0.0)).pixel(4, 4), RED);
                looked_up.push(r.stats.bounds_looked_up);
                undone = std::mem::replace(&mut before, next);
            }
            // Undo brings back the layer drawn a frame before, whose bounds the renderer still
            // keeps, and redo the layer after it.
            for (from, to) in [(&before, &undone), (&undone, &before)] {
                part(&mut r, from, to, (0.0, 0.0));
                looked_up.push(r.stats.bounds_looked_up);
            }
            // One edit that changes the first member and the last keeps the boxes of those between.
            let mut both = before.clone();
            for &id in [&ids[0], &ids[ids.len() - 1]] {
                both.node_mut(id).unwrap().appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).into();
            }
            part(&mut r, &before, &both, (0.0, 0.0));
            looked_up.push(r.stats.bounds_looked_up);
            let before = both;
            // Members culled for several frames draw when a part reaches them.
            assert_eq!(part(&mut r, &before, &before, (360.0, 360.0)).pixel(4, 4), [0, 0, 0, 255]);
            // So do they after frames in which the whole layer was out of view, and the boxes
            // are still used.
            for _ in 0..5 {
                r.render(&before, 40, 40, Affine::translate((-5_000.0, -5_000.0)), &RenderOptions::default());
            }
            assert_eq!(part(&mut r, &before, &before, (0.0, 0.0)).pixel(14, 4), RED);
            looked_up.push(r.stats.bounds_looked_up);
            looked_up
        });
        // At most two per member in the part: one to cull it and one as its path is made again
        // when its kept bounds have been let go.
        assert_eq!(looked_up.len(), 8);
        assert!(looked_up.iter().all(|&n| n <= 60), "{count} squares: cull bounds looked up per frame: {looked_up:?}");
    }
}

/// An edit of many members is measured only until the area it changed counts as the whole view, and an edit whose area
/// does not count as that gives its whole area, from the first member that changed to the last.
#[test]
fn an_edit_of_many_members_is_measured_until_it_covers_the_view() {
    let (old, ids) = wide_layer(1_600);
    let opts = RenderOptions::default();
    let changed = |new: &Document, whole: &dyn Fn(Rect) -> bool| {
        let mut r = Renderer::new();
        (r.changed_until(&old, new, &opts, 1.0, whole), r.stats.bounds_looked_up)
    };
    let half_the_page = |area: Rect| area.area() > 80_000.0;
    let mut restacked = old.clone();
    restacked.children_mut(Some(old.layers[0].id)).unwrap().reverse();
    for (what, new) in [("moved", super::changed::moved_by(&old, &ids, (1.0, 0.0))), ("restacked", restacked)] {
        let (change, looked_up) = changed(&new, &half_the_page);
        assert_eq!(change, Changed::Everything, "{what}");
        assert!(looked_up < ids.len() / 10, "{what}: {looked_up} boxes looked up for {} members", ids.len());
        assert_eq!(changed(&new, &|_| true), (Changed::Everything, 1), "{what}: the first box counts as the whole view");
    }
    // The last two rows, which are the members 1,520 to 1,599.
    let (change, looked_up) = changed(&super::changed::moved_by(&old, &ids[1_520..], (1.0, 0.0)), &half_the_page);
    let Changed::Area(area) = change else { panic!("the last rows changed: {change:?}") };
    let near = Rect::new(0.0, 380.0, 399.0, 398.0);
    assert!(area.inflate(1e-9, 1e-9).contains_rect(near) && near.inflate(1e-3, 1e-3).contains_rect(area), "{area:?}");
    assert_eq!(looked_up, 80, "one box for each member that moved");
    let corners = super::changed::moved_by(&old, &[ids[0], ids[1_599]], (1.0, 0.0));
    assert_eq!(changed(&corners, &half_the_page).0, Changed::Everything, "two corners of the page");
}

#[test]
fn a_plain_patch_of_a_wide_layer_looks_only_at_the_members_in_it() {
    let _fonts = fonts_steady();
    let (d, ids) = wide_layer(1_600);
    let opts = RenderOptions::default();
    let looked_up = with_bounds_kept(|| {
        let mut r = Renderer::new();
        r.render(&d, 400, 400, Affine::IDENTITY, &opts);
        let mut looked_up = vec![];
        let mut before = d.clone();
        for &id in &ids[..4] {
            let mut next = before.clone();
            next.node_mut(id).unwrap().appearance = Appearance::basic(red(), Paint::None, 0.0).into();
            r.changed(&before, &next, &opts);
            let drawn = r.render_plain_patch(&next, 40, 40, Affine::IDENTITY, &opts).unwrap();
            let expected = Renderer::new().render_plain_patch(&next, 40, 40, Affine::IDENTITY, &opts).unwrap();
            assert!(drawn.pixels == expected.pixels, "the patch draws as a fresh renderer draws it");
            assert_eq!(drawn.pixel(4, 4), RED);
            looked_up.push(r.stats.bounds_looked_up);
            before = next;
        }
        looked_up
    });
    assert_eq!(looked_up.len(), 4);
    assert!(looked_up.iter().all(|&n| n <= 60), "cull bounds looked up per patch: {looked_up:?}");
}

#[test]
fn a_wide_layer_draws_a_member_moved_into_the_part_and_an_instance_whose_art_moved_into_it() {
    let _fonts = fonts_steady();
    let (mut d, ids) = wide_layer(1_600);
    // Symbol "Far" draws a red square far right of the page; its instance is the last member.
    let art = rect_node(&mut d, Rect::new(1_000.0, 0.0, 1_008.0, 8.0), red(), Paint::None, 0.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Far".into(), art: Arc::new(art) });
    let (instance, layer) = (d.alloc_id(), d.layers[0].id);
    d.insert(Some(layer), 1_600, Node::new(instance, NodeKind::SymbolInstance { symbol: "Far".into(), xf: Affine::IDENTITY })).unwrap();
    let mut r = Renderer::new();
    r.render(&d, 400, 400, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(part(&mut r, &d, &d, (0.0, 0.0)).pixel(15, 15), [0, 0, 0, 255]);

    // A red square out of view moves onto the black one at (10, 10), and draws over it.
    let mut moved = d.clone();
    let mut square = rect_node(&mut moved, Rect::new(12.0, 12.0, 20.0, 20.0), red(), Paint::None, 0.0);
    square.id = ids[799];
    *moved.node_mut(ids[799]).unwrap() = square;
    assert_eq!(part(&mut r, &d, &moved, (0.0, 0.0)).pixel(15, 15), RED);

    // The symbol's art moves into the part. The layer and the instance stay the same nodes, and
    // the instance's art draws over the square at (20, 20).
    let mut near = moved.clone();
    let art = rect_node(&mut near, Rect::new(22.0, 22.0, 30.0, 30.0), red(), Paint::None, 0.0);
    near.symbols[0].art = Arc::new(art);
    assert!(Arc::ptr_eq(&near.layers[0], &moved.layers[0]));
    assert_eq!(part(&mut r, &moved, &near, (0.0, 0.0)).pixel(25, 25), RED);
}

#[test]
fn a_renderer_keeps_the_member_boxes_of_two_documents_drawn_in_turn() {
    let _fonts = fonts_steady();
    // Two documents made the same way: their layers have the same id.
    let (first, _) = wide_layer(1_600);
    let (mut second, ids) = wide_layer(1_600);
    second.node_mut(ids[0]).unwrap().appearance = Appearance::basic(red(), Paint::None, 0.0).into();
    assert_eq!(first.layers[0].id, second.layers[0].id);
    let looked_up = with_bounds_kept(|| {
        let mut r = Renderer::new();
        let mut looked_up = vec![];
        for turn in 0..6 {
            let (d, color) = if turn % 2 == 0 { (&first, [0, 0, 0, 255]) } else { (&second, RED) };
            assert_eq!(r.render(d, 40, 40, Affine::IDENTITY, &RenderOptions::default()).pixel(4, 4), color);
            looked_up.push(r.stats.bounds_looked_up);
        }
        looked_up
    });
    // Each document's first frame measures its members; later frames look at the 25 in view.
    assert_eq!(looked_up.len(), 6);
    assert!(looked_up[2..].iter().all(|&n| n <= 30), "cull bounds looked up per frame: {looked_up:?}");
}

/// Add to `d`'s first layer, above its other art, a 1 × 1 pt square at the origin with a
/// Rasterize effect on white at the document's raster effects resolution: at 1 ppi its image is
/// one white pixel 72 pt wide.
fn add_rasterized(d: &mut Document) {
    let mut square = rect_node(d, Rect::new(0.0, 0.0, 1.0, 1.0), red(), Paint::None, 0.0);
    square.appearance.effects.push(vectorcraft_doc::Effect {
        id: "rasterize".into(),
        params: serde_json::json!({"background": "white"}),
        visible: true,
    });
    let layer = d.layers[0].id;
    d.children_mut(Some(layer)).unwrap().push(Arc::new(square));
}

#[test]
fn a_wide_layer_draws_a_rasterized_member_that_a_new_document_resolution_brings_into_the_part() {
    let _fonts = fonts_steady();
    let (mut d, _) = wide_layer(1_600);
    d.raster_effects_ppi = 72.0;
    add_rasterized(&mut d);
    let mut r = Renderer::new();
    assert_eq!(part(&mut r, &d, &d, (20.0, 20.0)).pixel(4, 4), [0, 0, 0, 255]);
    // The whole layer is out of view until the members' own bounds have been let go.
    for _ in 0..5 {
        r.render(&d, 40, 40, Affine::translate((-5_000.0, -5_000.0)), &RenderOptions::default());
    }
    let mut coarse = d.clone();
    coarse.raster_effects_ppi = 1.0;
    assert!(Arc::ptr_eq(&coarse.layers[0], &d.layers[0]));
    assert_eq!(part(&mut r, &d, &coarse, (20.0, 20.0)).pixel(4, 4), [255; 4]);
}

#[test]
fn a_new_document_resolution_brings_a_rasterized_object_of_a_small_layer_into_the_part() {
    let _fonts = fonts_steady();
    let (mut d, _) = wide_layer(100);
    d.raster_effects_ppi = 72.0;
    add_rasterized(&mut d);
    let mut r = Renderer::new();
    assert_eq!(part(&mut r, &d, &d, (20.0, 10.0)).pixel(4, 4), [0, 0, 0, 255]);
    let mut coarse = d.clone();
    coarse.raster_effects_ppi = 1.0;
    assert_eq!(part(&mut r, &d, &coarse, (20.0, 10.0)).pixel(4, 4), [255; 4]);
}

#[test]
fn a_renderer_keeps_at_most_131_072_member_boxes_of_one_layer_drawn_in_several_modes() {
    let _fonts = fonts_steady();
    let (mut d, _) = wide_layer(65_536);
    // A document with one layer of plain paths is culled by other boxes (`flat_layer_boxes`).
    d.add_layer(None);
    let kept = with_bounds_kept(|| {
        let mut r = Renderer::new();
        let mut kept = vec![];
        let mut opts = RenderOptions::default();
        for (dim_templates, outline_images) in [(true, false), (false, false), (true, true), (false, true)] {
            d.setup.outline_images = outline_images;
            opts.dim_templates = dim_templates;
            r.render(&d, 40, 40, Affine::IDENTITY, &opts);
            kept.push(box_count(&r));
        }
        // The last mode's boxes stay: its next frame looks at the 25 members in view.
        r.render(&d, 40, 40, Affine::IDENTITY, &opts);
        assert!(r.stats.bounds_looked_up <= 30, "cull bounds looked up: {}", r.stats.bounds_looked_up);
        // The second mode's boxes were let go while the layer's bounds in it were kept. Its next
        // frame keeps them again in place of those drawn longest ago, and the one after uses them.
        (d.setup.outline_images, opts.dim_templates) = (false, false);
        r.render(&d, 40, 40, Affine::IDENTITY, &opts);
        kept.push(box_count(&r));
        r.render(&d, 40, 40, Affine::IDENTITY, &opts);
        assert!(r.stats.bounds_looked_up <= 30, "cull bounds looked up in a mode drawn again: {}", r.stats.bounds_looked_up);
        kept
    });
    assert_eq!(kept, [65_536, 131_072, 131_072, 131_072, 131_072]);
}

/// How many member boxes `r` keeps for all wide layers.
fn box_count(r: &Renderer) -> usize {
    r.wide_layers.values().flatten().map(|e| e.boxes.len()).sum()
}

/// A document with a layer of 1,100 black squares, as [`wide_layer`] places them, for each of `at`,
/// moved right by that many points, and the ids of the squares of each layer.
fn wide_layers(at: &[f64]) -> (Document, Vec<Vec<NodeId>>) {
    let mut d = Document::new(400.0, 400.0);
    let mut ids = vec![];
    for (i, &dx) in at.iter().enumerate() {
        let layer = if i == 0 { d.layers[0].id } else { d.add_layer(None) };
        let squares: Vec<_> = (0..1_100).map(|n| Arc::new(square(&mut d, n, dx, Paint::solid(Color::BLACK)))).collect();
        ids.push(squares.iter().map(|s| s.id).collect());
        d.children_mut(Some(layer)).unwrap().extend(squares);
    }
    (d, ids)
}

/// Square `n` of a layer of [`wide_layers`] moved right by `dx`, filled with `paint`.
fn square(d: &mut Document, n: u32, dx: f64, paint: Paint) -> Node {
    let (x, y) = (f64::from(n % 40) * 10.0 + dx, f64::from(n / 40) * 10.0);
    rect_node(d, Rect::new(x, y, x + 8.0, y + 8.0), paint, Paint::None, 0.0)
}

#[test]
fn a_wide_layer_panned_to_takes_the_place_of_the_member_boxes_drawn_longest_ago() {
    let _fonts = fonts_steady();
    let at = [0.0, 1_000.0, 2_000.0];
    let (d, _) = wide_layers(&at);
    let looked_up = with_bounds_kept(|| {
        // Room for the boxes of two of the three layers.
        with_wide_layer_budget(2_200, || {
            let mut r = Renderer::new();
            let mut looked_up = vec![];
            for dx in at.into_iter().cycle().take(6) {
                let view = Affine::translate((-dx, 0.0));
                r.render(&d, 40, 40, view, &RenderOptions::default());
                let drawn = r.render(&d, 40, 40, view, &RenderOptions::default());
                assert_eq!(drawn.pixel(4, 4), [0, 0, 0, 255]);
                looked_up.push(r.stats.bounds_looked_up);
                assert_eq!(box_count(&r), 2_200);
            }
            looked_up
        })
    });
    // The second frame in each place looks at the three layers and the 25 members in view.
    assert_eq!(looked_up.len(), 6);
    assert!(looked_up.iter().all(|&n| n <= 30), "cull bounds looked up in the second frame at each layer: {looked_up:?}");
}

#[test]
fn two_versions_of_a_wide_layer_drawn_in_turn_keep_the_boxes_of_the_members_they_do_not_share() {
    let _fonts = fonts_steady();
    let (d, ids) = wide_layer(1_600);
    // Every other member turns red, as undo and redo of one edit draw in turn.
    let mut edited = d.clone();
    for &id in ids.iter().step_by(2) {
        edited.node_mut(id).unwrap().appearance = Appearance::basic(red(), Paint::None, 0.0).into();
    }
    let looked_up = with_bounds_kept(|| {
        let mut r = Renderer::new();
        let mut looked_up = vec![];
        for turn in 0..6 {
            let (d, color) = if turn % 2 == 0 { (&d, [0, 0, 0, 255]) } else { (&edited, RED) };
            assert_eq!(r.render(d, 40, 40, Affine::IDENTITY, &RenderOptions::default()).pixel(4, 4), color);
            looked_up.push(r.stats.bounds_looked_up);
        }
        looked_up
    });
    assert_eq!(looked_up.len(), 6);
    assert!(looked_up[2..].iter().all(|&n| n <= 30), "cull bounds looked up per frame: {looked_up:?}");
}

#[test]
fn an_edit_of_one_wide_layer_keeps_the_boxes_of_the_other_layer_in_view() {
    let _fonts = fonts_steady();
    let (d, ids) = wide_layers(&[0.0, 0.0]);
    let opts = RenderOptions::default();
    // With and without measuring the edit before its frame, as the canvas does on its own thread.
    for measured in [false, true] {
        let looked_up = with_bounds_kept(|| {
            // No room for a second version of either layer.
            with_wide_layer_budget(2_200, || {
                let mut r = Renderer::new();
                r.render(&d, 40, 40, Affine::IDENTITY, &opts);
                let mut before = d.clone();
                let mut looked_up = vec![];
                for turn in 0..8 {
                    let mut next = before.clone();
                    next.node_mut(ids[turn % 2][turn]).unwrap().appearance = Appearance::basic(red(), Paint::None, 0.0).into();
                    if measured {
                        r.changed(&before, &next, &opts);
                    }
                    r.render(&next, 40, 40, Affine::IDENTITY, &opts);
                    looked_up.push(r.stats.bounds_looked_up);
                    assert_eq!(box_count(&r), 2_200);
                    before = next;
                }
                looked_up
            })
        });
        assert_eq!(looked_up.len(), 8);
        // The two layers, the 25 members of each in view and the member the edit replaced.
        assert!(looked_up.iter().all(|&n| n <= 60), "cull bounds looked up per edit (measured: {measured}): {looked_up:?}");
    }
}

#[test]
fn edits_measured_without_drawing_them_keep_at_most_two_versions_of_a_wide_layer() {
    let _fonts = fonts_steady();
    let (mut d, ids) = wide_layer(1_600);
    let mut r = Renderer::new();
    for &id in &ids[..5] {
        d.node_mut(id).unwrap().appearance = Appearance::basic(red(), Paint::None, 0.0).into();
        r.bounds_of(&d.symbol_boxes(), &d.layers[0].clone());
        let most = r.wide_layers.values().map(Vec::len).max();
        assert!(matches!(most, Some(1..=2)), "versions kept: {most:?}");
    }
    assert_eq!(part(&mut r, &d, &d, (0.0, 0.0)).pixel(4, 4), RED);
}

#[test]
fn wide_layers_in_view_past_the_budget_do_not_take_the_place_of_each_other() {
    let _fonts = fonts_steady();
    let (d, _) = wide_layers(&[0.0; 3]);
    let looked_up = with_bounds_kept(|| {
        with_wide_layer_budget(2_200, || {
            let mut r = Renderer::new();
            (0..6)
                .map(|_| {
                    r.render(&d, 40, 40, Affine::IDENTITY, &RenderOptions::default());
                    assert_eq!(box_count(&r), 2_200);
                    r.stats.bounds_looked_up
                })
                .collect::<Vec<_>>()
        })
    });
    assert_eq!(looked_up.len(), 6);
    // Two layers are culled by their boxes; every member of the third is looked at.
    assert!(looked_up[2..].iter().all(|&n| n <= 1_200), "cull bounds looked up per frame: {looked_up:?}");
}

#[test]
fn documents_of_different_resolutions_drawn_in_turn_keep_their_member_boxes() {
    let _fonts = fonts_steady();
    let (mut first, _) = wide_layer(1_600);
    let (mut second, _) = wide_layer(1_600);
    (first.raster_effects_ppi, second.raster_effects_ppi) = (72.0, 1.0);
    add_rasterized(&mut first);
    add_rasterized(&mut second);
    let looked_up = with_bounds_kept(|| {
        let mut r = Renderer::new();
        let mut looked_up = vec![];
        for turn in 0..6 {
            let (d, color) = if turn % 2 == 0 { (&first, [0, 0, 0, 255]) } else { (&second, [255; 4]) };
            let view = Affine::translate((-20.0, -20.0));
            assert_eq!(r.render(d, 40, 40, view, &RenderOptions::default()).pixel(4, 4), color);
            looked_up.push(r.stats.bounds_looked_up);
        }
        looked_up
    });
    assert_eq!(looked_up.len(), 6);
    assert!(looked_up[2..].iter().all(|&n| n <= 40), "cull bounds looked up per frame: {looked_up:?}");
}

#[test]
fn two_resolutions_of_one_wide_layer_drawn_in_turn_keep_the_member_boxes_of_each() {
    let _fonts = fonts_steady();
    let (mut fine, ids) = wide_layer(1_600);
    fine.raster_effects_ppi = 72.0;
    add_rasterized(&mut fine);
    let mut coarse = fine.clone();
    coarse.raster_effects_ppi = 1.0;
    assert!(Arc::ptr_eq(&fine.layers[0], &coarse.layers[0]));
    let mut edited = fine.clone();
    edited.node_mut(ids[0]).unwrap().appearance = Appearance::basic(red(), Paint::None, 0.0).into();
    let (black, white) = ([0, 0, 0, 255], [255; 4]);
    let looked_up = with_bounds_kept(|| {
        let mut r = Renderer::new();
        // The edit takes the place of the version it was measured from, not of the same layer at
        // the other resolution.
        [(&fine, black), (&coarse, white), (&fine, black), (&coarse, white), (&fine, black), (&edited, black), (&coarse, white)].map(|(d, color)| {
            let view = Affine::translate((-20.0, -20.0));
            assert_eq!(r.render(d, 40, 40, view, &RenderOptions::default()).pixel(4, 4), color);
            r.stats.bounds_looked_up
        })
    });
    assert_eq!(looked_up.len(), 7);
    // The two documents share the 25 members in view too, whose own bounds are measured again at
    // each new resolution.
    assert!(looked_up[2..].iter().all(|&n| n <= 100), "cull bounds looked up per frame: {looked_up:?}");
}

/// A frame culled by kept member boxes draws what a renderer that keeps no boxes draws, after any
/// run of edits, undo, redo, new raster effects resolutions, switches between two documents, pans
/// and layer modes, with room for the boxes of two of each document's three wide layers.
#[test]
fn frames_culled_by_kept_member_boxes_draw_as_frames_without_them() {
    let _fonts = fonts_steady();
    let at = [0.0, 1_000.0, 2_000.0];
    for seed in 1..=4_u64 {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut pick = |n: u32| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as u32 % n
        };
        // Each document's versions and the one shown. Both documents number their objects alike.
        let mut docs = [72.0, 1.0].map(|ppi| {
            let (mut d, _) = wide_layers(&at);
            d.raster_effects_ppi = ppi;
            add_rasterized(&mut d);
            (vec![d], 0_usize)
        });
        let (mut shown, mut place, mut opts) = (0, 0, RenderOptions::default());
        let mut r = Renderer::new();
        for step in 0..120 {
            let (versions, now) = &mut docs[shown];
            let before = versions[*now].clone();
            match pick(10) {
                0..=3 => {
                    let mut next = before.clone();
                    let layer = pick(3) as usize;
                    let id = next.layers[layer].id;
                    for _ in 0..=pick(3) {
                        // A red square where another layer may be in view, in place of a member,
                        // before one, or after one is deleted.
                        let dx = at[pick(3) as usize];
                        let member = square(&mut next, pick(320), dx, red());
                        let children = next.children_mut(Some(id)).unwrap();
                        let i = pick(children.len() as u32) as usize;
                        match pick(3) {
                            0 => children[i] = Arc::new(member),
                            1 => children.insert(i, Arc::new(member)),
                            _ => drop(children.remove(i)),
                        }
                    }
                    versions.truncate(*now + 1);
                    versions.push(next);
                    *now += 1;
                }
                4 => {
                    let mut next = before.clone();
                    next.raster_effects_ppi = [1.0, 72.0][pick(2) as usize];
                    versions.truncate(*now + 1);
                    versions.push(next);
                    *now += 1;
                }
                5 => *now = now.saturating_sub(1),
                6 => *now = (*now + 1).min(versions.len() - 1),
                7 => place = pick(3) as usize,
                8 => opts.dim_templates ^= true,
                _ => shown = 1 - shown,
            }
            let (versions, now) = &docs[shown];
            let d = &versions[*now];
            // At the first layer, the rasterized square reaches into view at 1 ppi only.
            let view = Affine::translate((-at[place] - 20.0, -20.0));
            let drawn = with_wide_layer_budget(2_300, || {
                // An edit measured before its frame, from the version shown or the one before it.
                let measured_from = [Some(&before), versions.get(now.saturating_sub(1)), None][pick(3) as usize];
                if let Some(from) = measured_from {
                    r.changed(from, d, &opts);
                }
                r.render(d, 60, 60, view, &opts)
            });
            assert!(box_count(&r) <= 2_300, "seed {seed}, step {step}");
            let expected = with_wide_layer_budget(0, || Renderer::new().render(d, 60, 60, view, &opts));
            assert!(drawn.pixels == expected.pixels, "seed {seed}, step {step}: the frame differs from one drawn without kept boxes");
        }
    }
}
