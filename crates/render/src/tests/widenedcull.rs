//! A stroke thinner than half an output pixel is drawn half a pixel wide, and its miters then reach
//! past the object's bounds: into a view that the object lies outside of, and out of the area an
//! edit of it is measured to change.

use super::changed::{move_anchor, moved_by};
use super::fontchange::fonts_steady;
use super::widelayer::with_bounds_kept;
use crate::changed::SymbolReach;
use crate::*;
use craft_geom::{Anchor, PathData, Point, SubPath, Vec2, shapes};
use vectorcraft_brush::{ArtBrush, Brush, BrushKind};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
use vectorcraft_doc::{Appearance, AppearanceItem, FillLayer, LineJoin, StrokeAlign, Symbol, SymbolNineSlice, WidthProfile};

const PAGE: u32 = 100;

/// The side of a tile, in output pixels.
const TILE: u32 = 10;

/// The largest reach of a widened stroke, in output pixels.
const LONGEST: f64 = 1e9;

fn black_stroke(width: f64, miter_limit: f64) -> Appearance {
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width);
    let stroke = look.stroke_mut().unwrap();
    (stroke.join, stroke.miter_limit) = (LineJoin::Miter, miter_limit);
    look
}

/// An open path whose corner at (55, 50.5) points left. Its stroke is 0.01 pt wide. Drawn half a
/// pixel wide at 100%, its miter ends 12.5 pixels left of the corner.
fn corner(d: &mut Document, miter_limit: f64) -> Node {
    let anchors = [(95.0, 49.7), (55.0, 50.5), (95.0, 51.3)].map(|(x, y)| Anchor::corner(Point::new(x, y)));
    Node::path(d.alloc_id(), PathData::single(SubPath::new(anchors.to_vec(), false)), black_stroke(0.01, miter_limit))
}

fn page(top: impl FnOnce(&mut Document) -> Node) -> Document {
    let mut d = Document::new(f64::from(PAGE), f64::from(PAGE));
    let top = top(&mut d);
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, top).unwrap();
    d
}

fn instance_of(d: &mut Document, name: &str, art: Node, xf: Affine) -> Node {
    d.symbols.push(Symbol { dynamic: true, name: name.into(), art: Arc::new(art) });
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf })
}

fn on_white() -> RenderOptions {
    RenderOptions { background: Some([255; 4]), ..Default::default() }
}

/// Checks each tile of the page in `view` drawn by `r` against `whole`, the page drawn at once. A
/// tile has an origin of its own, and each paint over an edge pixel can round it one level apart, so
/// up to 8 levels are let by. A miter that is missing is at least 25 levels apart: the tests that use
/// this check that the whole page has it at less than 230 of 255.
fn assert_tiles_match(r: &mut Renderer, d: &Document, view: Affine, opts: &RenderOptions, whole: &Rendered, what: &str) {
    for (x0, y0) in (0..PAGE / TILE).flat_map(|y| (0..PAGE / TILE).map(move |x| (x * TILE, y * TILE))) {
        let tile = r.render(d, TILE, TILE, Affine::translate((-f64::from(x0), -f64::from(y0))) * view, opts);
        for (x, y) in (0..TILE).flat_map(|y| (0..TILE).map(move |x| (x, y))) {
            let (got, want) = (tile.pixel(x, y), whole.pixel(x0 + x, y0 + y));
            let apart = got.iter().zip(want).map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0);
            assert!(apart <= 8, "{what}: pixel ({}, {}) is {got:?} in its tile, {want:?} in the whole page", x0 + x, y0 + y);
        }
    }
}

type Make = fn(&mut Document) -> Node;

/// Objects that draw the corner's miter outside their bounds.
const HOLDERS: [(&str, Make); 7] = [
    ("path", |d| corner(d, 100.0)),
    ("path with a short reach", |d| corner(d, 60.0)),
    ("closed subpath aligned inside, before an open one", |d| {
        // The path ends open, so all of its subpaths are stroked centered.
        let mut n = corner(d, 100.0);
        n.appearance.stroke_mut().unwrap().align = StrokeAlign::Inside;
        if let NodeKind::Path { path, .. } = &mut n.kind {
            path.subpaths[0].closed = true;
            let open = [(80.0, 56.0), (90.0, 56.0)].map(|(x, y)| Anchor::corner(Point::new(x, y)));
            path.subpaths.push(SubPath::new(open.to_vec(), false));
        }
        n
    }),
    ("group", |d| {
        let n = corner(d, 100.0);
        Node::group(d.alloc_id(), vec![Arc::new(n)])
    }),
    ("symbol instance", |d| {
        let art = corner(d, 100.0);
        instance_of(d, "Corner", art, Affine::IDENTITY)
    }),
    ("clip group", |d| {
        // The clipping path draws its own stroke, which it does not clip.
        let (clip, clipped) = (corner(d, 100.0), corner(d, 100.0));
        Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(clipped)], clip: true })
    }),
    ("repeat", |d| {
        let source = corner(d, 100.0);
        let mut spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(source)], 0.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
            (*rows, *cols) = (1, 1);
        }
        Node::new(d.alloc_id(), NodeKind::Repeat(spec))
    }),
];

/// The page drawn tile by tile is the page drawn at once, though the corner lies outside the tiles
/// its miter reaches into: from each holder, in rotated views, and at zooms one after another.
#[test]
fn a_miter_from_an_object_outside_the_view_is_drawn() {
    let opts = on_white();
    let middle = Affine::translate((50.0, 50.0));
    let around = |xf: Affine| middle * xf * middle.inverse();
    let views = [
        ("100%", Affine::IDENTITY),
        ("50%", around(Affine::scale(0.5))),
        ("rotated by 30 degrees", around(Affine::rotate(30_f64.to_radians()))),
        ("flipped", around(Affine::FLIP_X)),
        ("200%", around(Affine::scale(2.0))),
        ("100% again", Affine::IDENTITY),
    ];
    for (what, make) in HOLDERS {
        let d = page(make);
        let mut kept = Renderer::new();
        for (at, view) in views {
            let whole = Renderer::new().render(&d, PAGE, PAGE, view, &opts);
            if view == Affine::IDENTITY {
                assert!(whole.pixel(48, 50)[0] < 230, "{what}: the miter reaches pixel (48, 50): {:?}", whole.pixel(48, 50));
            }
            assert_tiles_match(&mut kept, &d, view, &opts, &whole, &format!("{what} at {at}"));
        }
    }
}

/// The corner with a second segment that curves from it, toward (62, `toward`), back over the first.
fn curved_corner(d: &mut Document, miter_limit: f64, toward: f64) -> Node {
    let mut n = corner(d, miter_limit);
    if let NodeKind::Path { path, .. } = &mut n.kind {
        path.subpaths[0].anchors[1].h_out = Point::new(62.0, toward);
        path.subpaths[0].anchors[2] = Anchor { h_in: Point::new(68.0, 49.0), ..Anchor::corner(Point::new(72.0, 38.0)) };
    }
    n
}

/// An edit of a curved path whose stroke is thinner than a pixel, but not drawn wider, redraws the
/// miter at its corner: when the path or its group is deleted, and when its curve becomes a line. At
/// 0.75 pt that miter ends at x 39.6. In the blunter corner, with a miter limit that keeps its reach
/// under 16 pixels, it ends at x 46.8.
#[test]
fn an_edit_of_a_thin_curve_redraws_the_miter_at_its_corner() {
    for (limit, toward, grouped) in [(150.0, 50.7, false), (150.0, 50.7, true), (42.0, 51.0, false), (42.0, 51.0, true)] {
        let old = page(|d| {
            let mut n = curved_corner(d, limit, toward);
            n.appearance.stroke_mut().unwrap().width = 0.75;
            if grouped { Node::group(d.alloc_id(), vec![Arc::new(n)]) } else { n }
        });
        let top = &old.layers[0].children().unwrap()[0];
        let path_id = top.children().map_or(top.id, |c| c[0].id);
        let mut deleted = old.clone();
        deleted.remove(top.id).unwrap();
        let mut straight = old.clone();
        if let NodeKind::Path { path, .. } = &mut straight.node_mut(path_id).unwrap().kind {
            for a in &mut path.subpaths[0].anchors {
                (a.h_in, a.h_out) = (a.p, a.p);
            }
        }
        for (what, new) in [("deleted", &deleted), ("made straight", &straight)] {
            assert_covers_the_change(&old, new, Affine::IDENTITY, &on_white(), &format!("{what}, miter limit {limit}, in a group: {grouped}"));
        }
    }
}

/// A thin stroke's curves are drawn as lines, which can meet at a sharper corner than the curves do.
/// The stroke has the miter of the curves there. Its box holds that miter, and a tile that only the
/// miter reaches into draws it.
#[test]
fn a_thin_curves_miter_is_the_one_its_box_holds() {
    let opts = on_white();
    let d = page(|d| curved_corner(d, 150.0, 50.7));
    let n = &d.layers[0].children().unwrap()[0];
    let drawn = vectorcraft_doc::StrokeLayer { width: 0.5, ..n.appearance.stroke().unwrap().clone() };
    let curves = n.stroke_path().unwrap();
    let outline = crate::stroke::outline(&curves, &drawn, 0.5, 0.25).bounding_box();
    // The miter of the curves ends at x 44.7. One at the angle of the lines would end at x 31.6.
    let of_curves = drawn.bounds_on(&curves, n.geometric_bounds().unwrap());
    assert!(of_curves.x0 > 44.0 && outline.x0 > 44.0 && outline.x0 < 46.0, "{of_curves:?}, drawn {outline:?}");
    let measured = crate::changed::widened_box(n, 1.0).unwrap();
    assert!(measured.contains_rect(outline), "{measured:?} holds {outline:?}");

    let whole = Renderer::new().render(&d, PAGE, PAGE, Affine::IDENTITY, &opts);
    assert!(whole.pixel(49, 50)[0] < 230, "the miter reaches pixel (49, 50): {:?}", whole.pixel(49, 50));
    assert_eq!(whole.pixel(39, 50), [255; 4], "past the miter");
    assert_tiles_match(&mut Renderer::new(), &d, Affine::IDENTITY, &opts, &whole, "a thin curve's corner");
}

/// `count` black squares, 8 pt wide and 10 pt apart, below the corner in the one layer.
fn with_squares(count: u32) -> Document {
    let mut d = page(|d| corner(d, 100.0));
    let layer = d.layers[0].id;
    let squares: Vec<_> = (0..count)
        .map(|i| {
            let at = Vec2::new(f64::from(i % 10) * 10.0, 70.0 + f64::from(i / 10) * 10.0);
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 8.0, 8.0) + at), look))
        })
        .collect();
    d.children_mut(Some(layer)).unwrap().extend(squares);
    d
}

/// Layers that keep the boxes of their members between frames draw the miter too, and count the
/// objects drawn and culled as a renderer without those boxes does.
#[test]
fn a_layer_that_keeps_its_members_boxes_draws_a_miter_from_a_member_outside_the_view() {
    let _fonts = fonts_steady();
    let opts = on_white();
    for count in [1_600, 2_100] {
        let d = with_squares(count);
        let whole = Renderer::new().render(&d, PAGE, PAGE, Affine::IDENTITY, &opts);
        let mut kept = Renderer::new();
        kept.render(&d, PAGE, PAGE, Affine::IDENTITY, &opts);
        assert_eq!(kept.flat_layer_bounds.as_ref().is_some_and(|b| b.children.is_some()), count == 2_100, "{count} squares");
        assert_tiles_match(&mut kept, &d, Affine::IDENTITY, &opts, &whole, &format!("{count} squares"));
        let view = Affine::translate((-40.0, -50.0));
        kept.render(&d, TILE, TILE, view, &opts);
        let mut fresh = Renderer::new();
        fresh.render(&d, TILE, TILE, view, &opts);
        assert_eq!((kept.stats.drawn, kept.stats.culled), (fresh.stats.drawn, fresh.stats.culled), "{count} squares");
        assert_eq!(kept.stats.culled, count as usize, "only the corner is drawn");
    }
}

/// Outline view draws paths as thin lines without their strokes: nothing is measured there, and the
/// corner is culled from the tile left of it.
#[test]
fn outline_view_measures_no_stroke_reach() {
    let outline = RenderOptions { outline: true, ..on_white() };
    let left_of_the_corner = Affine::translate((-40.0, -50.0));
    for (what, make) in HOLDERS {
        let d = page(make);
        let mut r = Renderer::new();
        r.render(&d, TILE, TILE, left_of_the_corner, &outline);
        assert_eq!((r.stats.drawn, r.reaches_measured), (0, 0), "{what} in Outline view");
        // The bounds kept in Outline view do not stand for those of the painted view.
        let tile = r.render(&d, TILE, TILE, left_of_the_corner, &on_white());
        assert!(tile.pixel(8, 0)[0] < 230, "{what}: the miter reaches pixel (8, 0): {:?}", tile.pixel(8, 0));
    }
}

/// The area of an edit in Outline view is that of the objects' bounds, whatever the zoom.
#[test]
fn outline_view_leaves_no_room_for_miters_round_an_edit() {
    let old = page(|d| {
        let mut n = corner(d, 100.0);
        if let NodeKind::Path { path, .. } = &mut n.kind {
            path.subpaths[0].anchors.extend((1..=1_500).map(|i| Anchor::corner(Point::new(95.0, 51.3 + f64::from(i) * 0.03))));
        }
        n
    });
    let id = old.layers[0].children().unwrap()[0].id;
    let edits = [("the path", moved_by(&old, &[id], (0.0, 12.0))), ("an anchor", move_anchor(&old, id, 0, Vec2::new(0.0, -1.0)))];
    for (what, new) in &edits {
        for overprint_preview in [false, true] {
            let outline = RenderOptions { outline: true, overprint_preview, ..on_white() };
            let bounds = Renderer::new().changed(&old, new, &outline);
            assert!(matches!(bounds, Changed::Area(_)), "{what} moved: {bounds:?}");
            assert_eq!(Renderer::new().changed_at(&old, new, &outline, 1.0), bounds, "{what} moved, Overprint Preview {overprint_preview}");
        }
    }
}

/// 100 squares, 8 pt wide and 20 pt apart, stroked `width` wide with miter limit `limit`.
fn grid(width: f64, limit: f64) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let layer = d.layers[0].id;
    for i in 0..100 {
        let at = Vec2::new(f64::from(i % 10) * 20.0, f64::from(i / 10) * 20.0);
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 8.0, 8.0) + at), black_stroke(width, limit));
        d.insert(Some(layer), usize::MAX, square).unwrap();
    }
    d
}

/// The reach of a stroke is measured once, whatever the views that follow, and a miter limit far
/// above what the corners use draws no more objects.
#[test]
fn culling_measures_a_stroke_once_and_a_large_miter_limit_draws_no_more_objects() {
    let _fonts = fonts_steady();
    let opts = RenderOptions::default();
    let views = [Affine::translate((-14.0, -14.0)), Affine::translate((-114.0, -94.0))];
    // Each view holds four of the squares, and the others lie six points or more outside it. Each
    // square is measured for any zoom, and those whose miter limit lets them reach a view for the
    // zoom of the view too.
    for (width, limit, measured) in [(1.0, 4.0, 100), (0.01, 4.0, 100), (0.01, 500.0, 200), (0.01, 1e9, 200)] {
        let d = grid(width, limit);
        let (culled, reaches) = with_bounds_kept(|| {
            let mut r = Renderer::new();
            let (mut culled, mut reaches) = (vec![], vec![]);
            for view in [views, views].concat() {
                r.render(&d, 40, 40, view, &opts);
                culled.push(r.stats.culled);
                reaches.push(r.reaches_measured);
            }
            (culled, reaches)
        });
        assert_eq!(culled, [96; 4], "a {width} pt stroke with miter limit {limit}");
        assert_eq!(reaches[1..], [measured; 3], "a {width} pt stroke with miter limit {limit}");
    }
}

/// An object smaller than a quarter pixel is drawn when a miter of its widened stroke reaches many
/// pixels past it: here the corner's 12.5 pixels, at a zoom that draws the corner 0.2 pixels wide.
#[test]
fn a_long_miter_of_an_object_smaller_than_a_quarter_pixel_is_drawn() {
    let opts = on_white();
    let tip = Affine::translate((55.0, 50.5));
    let view = tip * Affine::scale(0.005) * tip.inverse();
    for (what, make) in HOLDERS {
        let d = page(make);
        let whole = Renderer::new().render(&d, PAGE, PAGE, view, &opts);
        assert!(whole.pixel(48, 50)[0] < 230, "{what}: the miter reaches pixel (48, 50): {:?}", whole.pixel(48, 50));
        assert_tiles_match(&mut Renderer::new(), &d, view, &opts, &whole, what);
    }
}

/// Paths smaller than a quarter pixel whose miters stay near them are still left out, whatever
/// their miter limit, also with a width profile. The reach of each is measured once for all zooms.
#[test]
fn paths_smaller_than_a_quarter_pixel_with_short_miters_are_not_drawn() {
    let _fonts = fonts_steady();
    let opts = RenderOptions::default();
    let looks = [(1.0, 10.0), (0.01, 10.0), (0.01, 25.0), (0.01, 60.0), (0.01, 500.0), (0.01, 1e9)];
    for ((width, limit), profiled) in looks.into_iter().flat_map(|look| [(look, false), (look, true)]) {
        let mut d = grid(width, limit);
        let layer = d.layers[0].id;
        for square in d.children_mut(Some(layer)).unwrap().iter_mut().filter(|_| profiled) {
            let one_sided = WidthProfile { points: vec![(0.0, 1.0, 0.0), (1.0, 1.0, 0.0)] };
            Arc::make_mut(square).appearance.stroke_mut().unwrap().profile = Some(one_sided);
        }
        let (culled, reaches) = with_bounds_kept(|| {
            let mut r = Renderer::new();
            let culled = [0.005, 0.004, 0.003].map(|zoom| {
                r.render(&d, TILE, TILE, Affine::scale(zoom), &opts);
                r.stats.culled
            });
            (culled, r.reaches_measured)
        });
        assert_eq!((culled, reaches), ([100; 3], 100), "a {width} pt stroke with miter limit {limit}, with a width profile: {profiled}");
    }
}

/// Type smaller than a quarter pixel with a character stroke at the default miter limit is left out,
/// also when it is rotated or stretched, which adds to the reach counted for its strokes.
#[test]
fn type_smaller_than_a_quarter_pixel_is_not_drawn_at_the_default_miter_limit() {
    let _fonts = fonts_steady();
    let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 0.01, ..Default::default() };
    assert_eq!((style.stroke_join, style.stroke_miter_limit), (LineJoin::Miter, 10.0));
    for xf in [Affine::IDENTITY, Affine::rotate(3_f64.to_radians()), Affine::scale_non_uniform(1.5, 1.0)] {
        let mut typed = TextObject::point(Point::new(50.0, 50.0), "A", style.clone());
        typed.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &typed).ink_bounds().unwrap());
        typed.xf = xf;
        let d = page(|d| Node::new(d.alloc_id(), NodeKind::Text(Box::new(typed))));
        let mut r = Renderer::new();
        r.render(&d, TILE, TILE, Affine::scale(0.005), &on_white());
        assert_eq!(r.stats.culled, 1, "placed by {xf:?}");
    }
}

/// A page with a group in a group of two of the squares of [`grid`], at (0, 0) and (20, 0).
fn grouped_squares(limit: f64) -> Document {
    page(|d| {
        let squares = [0.0, 20.0].map(|x| {
            let square = shapes::rectangle(Rect::new(x, 0.0, x + 8.0, 8.0));
            Arc::new(Node::path(d.alloc_id(), square, black_stroke(0.01, limit)))
        });
        let inner = Node::group(d.alloc_id(), squares.to_vec());
        Node::group(d.alloc_id(), vec![Arc::new(inner)])
    })
}

/// A miter limit far above what the corners of its members use does not keep a layer, or a group in
/// it, from being culled as one object.
#[test]
fn a_large_miter_limit_in_a_group_does_not_keep_it_in_view() {
    let _fonts = fonts_steady();
    for limit in [4.0, 500.0, 1e9] {
        let mut r = Renderer::new();
        r.render(&grouped_squares(limit), TILE, TILE, Affine::translate((-60.0, -60.0)), &on_white());
        assert_eq!((r.stats.drawn, r.stats.culled), (0, 1), "miter limit {limit}");
    }
}

/// Deleting a group, or changing its opacity, redraws the group's box, and no more for a miter limit
/// that its corners do not use: in the plain view and in the previews that are measured without the
/// renderer.
#[test]
fn an_edit_of_a_group_with_a_large_miter_limit_redraws_the_group() {
    let separations = proof::ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() };
    let views = [
        ("plain", on_white()),
        ("Overprint Preview", RenderOptions { overprint_preview: true, ..on_white() }),
        ("Separations Preview", RenderOptions { proof: Some(separations), ..on_white() }),
    ];
    for limit in [500.0, 1e9] {
        let old = grouped_squares(limit);
        let id = old.layers[0].children().unwrap()[0].id;
        let (mut deleted, mut faded) = (old.clone(), old.clone());
        deleted.remove(id).unwrap();
        faded.node_mut(id).unwrap().opacity = 0.5;
        for (edit, new) in [("deleted", &deleted), ("faded", &faded)] {
            for (view, opts) in &views {
                let changed = Renderer::new().changed_at(&old, new, opts, 1.0);
                let Changed::Area(area) = changed else { panic!("{edit}, {view}: {changed:?}") };
                // The two squares are 28 pt by 8 pt together.
                assert!(area.width() <= 38.0 && area.height() <= 18.0, "{edit}, {view}, miter limit {limit}: {area:?}");
                assert!(area.contains(Point::new(0.0, 0.0)) && area.contains(Point::new(28.0, 8.0)), "{edit}, {view}: {area:?}");
            }
        }
    }
}

/// The pixels that differ between `old` and `new` drawn whole in `view` lie in the area the
/// renderer that drew `old` says changed.
fn assert_covers_the_change(old: &Document, new: &Document, view: Affine, opts: &RenderOptions, what: &str) {
    let mut r = Renderer::new();
    let before = r.render(old, PAGE, PAGE, view, opts);
    let px = 1.0 / view.determinant().abs().sqrt();
    let changed = r.changed_at(old, new, opts, px);
    let after = Renderer::new().render(new, PAGE, PAGE, view, opts);
    let Changed::Area(area) = changed else { panic!("{what}: {changed:?}") };
    let [x0, y0, x1, y1] = view_pixels(area, view, PAGE, PAGE).unwrap_or_else(|| panic!("{what}: {area:?} is out of the view"));
    let mut differ = 0;
    for (x, y) in (0..PAGE).flat_map(|y| (0..PAGE).map(move |x| (x, y))) {
        if before.pixel(x, y) != after.pixel(x, y) {
            differ += 1;
            assert!((x0..x1).contains(&x) && (y0..y1).contains(&y), "{what}: pixel ({x}, {y}) changed outside {:?}", [x0, y0, x1, y1]);
        }
    }
    assert!(differ > 0, "{what}: the edit changes the page");
}

/// Moving an object redraws the miter it drew before and draws after, also when the objects are
/// measured without the renderer (Overprint Preview).
#[test]
fn moving_an_object_redraws_its_whole_miter() {
    let overprint = RenderOptions { overprint_preview: true, ..on_white() };
    let half = Affine::translate((25.0, 25.0)) * Affine::scale(0.5);
    for (what, make) in HOLDERS {
        let old = page(make);
        let id = old.layers[0].children().unwrap()[0].id;
        let new = moved_by(&old, &[id], (0.0, 12.0));
        for view in [Affine::IDENTITY, half] {
            assert_covers_the_change(&old, &new, view, &on_white(), what);
            assert_covers_the_change(&old, &new, view, &overprint, &format!("{what} in Overprint Preview"));
        }
    }
}

/// Two curves that meet at (55, 50.5) and bend toward each other, each leaving that point `rise` up or
/// down for every 20 points to the right, stroked `width` pt wide with a miter limit of 500.
fn corner_of_two_curves(d: &mut Document, rise: f64, width: f64) -> Node {
    let (corner, end) = (Point::new(55.0, 50.5), Vec2::new(40.0, 8.0 - 2.0 * rise));
    let anchors = vec![
        Anchor::corner(corner + end),
        Anchor::with_handles(corner, corner + Vec2::new(20.0, -rise), corner + Vec2::new(20.0, rise)),
        Anchor::corner(corner + Vec2::new(end.x, -end.y)),
    ];
    Node::path(d.alloc_id(), PathData::single(SubPath::new(anchors, false)), black_stroke(width, 500.0))
}

/// At a corner of curves a thin stroke draws no more than its measured box holds. The lines its
/// curves are drawn with meet there at another angle than the curves, and a 0.5 pt stroke would have a
/// miter 20 pixels long where the curves touch and 33 where theirs is 12.5. A view that shows only the
/// page left of the corner draws what the whole page has there, and moving the object leaves nothing
/// behind. At 400% the 0.5 pt stroke is wider than a pixel.
#[test]
fn the_miter_at_a_corner_of_thin_curves_is_drawn_no_longer_than_its_box() {
    let opts = on_white();
    let at_corner = Affine::translate((55.0, 50.5));
    let views = [Affine::IDENTITY, at_corner * Affine::scale(4.0) * at_corner.inverse()];
    for (what, rise, miter) in [("curves that touch", 0.0, false), ("curves that cross", 0.4, true)] {
        for width in [0.01, 0.5] {
            let what = format!("{what}, {width} pt wide");
            let old = page(|d| corner_of_two_curves(d, rise, width));
            let whole = Renderer::new().render(&old, PAGE, PAGE, Affine::IDENTITY, &opts);
            assert_eq!(whole.pixel(48, 50)[0] < 230, miter, "{what}: a miter reaches pixel (48, 50): {:?}", whole.pixel(48, 50));
            assert_eq!(whole.pixel(38, 50), [255; 4], "{what}: past the miter");
            assert!(whole.pixel(70, 50)[0] < 255 || whole.pixel(70, 51)[0] < 255, "{what}: the curves are drawn");
            let mut kept = Renderer::new();
            for view in views {
                let whole = Renderer::new().render(&old, PAGE, PAGE, view, &opts);
                assert_tiles_match(&mut kept, &old, view, &opts, &whole, &what);
            }
            let id = old.layers[0].children().unwrap()[0].id;
            let new = moved_by(&old, &[id], (0.0, 12.0));
            assert_covers_the_change(&old, &new, Affine::IDENTITY, &opts, &what);
        }
    }
}

/// A closed loop of one curve whose corner at (55, 50.5) points left, `length` pt from it to its
/// handles: two anchors at one point, with a segment without length between them. Drawn half a pixel
/// wide at 100%, its 0.01 pt stroke has a miter that ends 12.5 pixels left of the corner.
fn one_curve_loop(d: &mut Document, length: f64) -> Node {
    let (corner, rise) = (Point::new(55.0, 50.5), length / 50.0);
    let anchors = vec![
        Anchor::with_handles(corner, corner, corner + Vec2::new(length, -rise)),
        Anchor::with_handles(corner, corner + Vec2::new(length, rise), corner),
    ];
    Node::path(d.alloc_id(), PathData::single(SubPath::new(anchors, true)), black_stroke(0.01, 100.0))
}

/// The miter where a closed loop of one curve meets itself is drawn in a view that shows only the
/// page left of the loop, and moving the loop or one of its anchors redraws it. The loops are 0.5 pt
/// high, less than a pixel, and 1.2 pt high.
#[test]
fn the_miter_of_a_closed_path_of_one_curve_is_drawn_and_redrawn() {
    let opts = on_white();
    let at_corner = Affine::translate((55.0, 50.5));
    for length in [40.0, 100.0] {
        let what = format!("handles {length} pt long");
        let old = page(|d| one_curve_loop(d, length));
        for view in [Affine::IDENTITY, at_corner * Affine::scale(4.0) * at_corner.inverse()] {
            let whole = Renderer::new().render(&old, PAGE, PAGE, view, &opts);
            assert!(whole.pixel(48, 50)[0] < 230, "{what}: the miter reaches pixel (48, 50): {:?}", whole.pixel(48, 50));
            assert_tiles_match(&mut Renderer::new(), &old, view, &opts, &whole, &what);
        }
        let id = old.layers[0].children().unwrap()[0].id;
        assert_covers_the_change(&old, &moved_by(&old, &[id], (0.0, 12.0)), Affine::IDENTITY, &opts, &what);
        for anchor in [0, 1] {
            let new = move_anchor(&old, id, anchor, Vec2::new(0.0, -1.0));
            assert_covers_the_change(&old, &new, Affine::IDENTITY, &opts, &format!("{what}, anchor {anchor} moved"));
        }
    }
}

/// Moving the anchor of a corner redraws its miter, on a path of three anchors and on one with
/// enough of them to be measured only round the anchors that moved.
#[test]
fn moving_an_anchor_redraws_the_miter_at_it() {
    for limit in [60.0, 100.0] {
        for more in [0, 1_500] {
            let old = page(|d| {
                let mut n = corner(d, limit);
                if let NodeKind::Path { path, .. } = &mut n.kind {
                    let down = (1..=more).map(|i| Anchor::corner(Point::new(95.0, 51.3 + f64::from(i) * 0.03)));
                    path.subpaths[0].anchors.extend(down);
                }
                n
            });
            let id = old.layers[0].children().unwrap()[0].id;
            let new = move_anchor(&old, id, 0, Vec2::new(0.0, -1.0));
            assert_covers_the_change(&old, &new, Affine::IDENTITY, &on_white(), &format!("miter limit {limit}, {more} more anchors"));
        }
    }
}

/// A miter limit that no corner uses does not make an edit redraw the page, and at the corner of a
/// path that folds back on itself, or in art placed by an extreme matrix, the reach stays finite.
#[test]
fn an_extreme_miter_limit_or_matrix_gives_a_bounded_area() {
    for limit in [500.0, 1e9, 1e300, f64::MAX, f64::INFINITY] {
        let old = grid(0.01, limit);
        let id = old.layers[0].children().unwrap()[33].id;
        let new = moved_by(&old, &[id], (3.0, 3.0));
        let Changed::Area(area) = Renderer::new().changed_at(&old, &new, &on_white(), 1.0) else { panic!("the square moved") };
        assert!(area.width() <= 18.0 && area.height() <= 18.0, "miter limit {limit}: {area:?}");
        if limit == 500.0 {
            assert_covers_the_change(&old, &new, Affine::IDENTITY, &on_white(), "a square");
        }

        let folded = page(|d| {
            let anchors = [(60.0, 50.0), (50.0, 50.0), (60.0, 50.000_001)].map(|(x, y)| Anchor::corner(Point::new(x, y)));
            Node::path(d.alloc_id(), PathData::single(SubPath::new(anchors.to_vec(), false)), black_stroke(0.01, limit))
        });
        let id = folded.layers[0].children().unwrap()[0].id;
        let moved = moved_by(&folded, &[id], (0.0, 5.0));
        let Changed::Area(area) = Renderer::new().changed_at(&folded, &moved, &on_white(), 1.0) else { panic!("the path moved") };
        assert!(area.is_finite() && area.width() <= 4.0 * LONGEST, "miter limit {limit}: {area:?}");
    }
    let mut d = Document::new(100.0, 100.0);
    let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 0.01, stroke_miter_limit: 1e300, ..Default::default() };
    let art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "A", style))));
    let placed = instance_of(&mut d, "Type", art, Affine::scale_non_uniform(1e300, 1e-300));
    let symbols = d.symbol_boxes();
    for px in [None, Some(1.0), Some(1e6)] {
        let (reach, _) = SymbolReach::widened(px).past_bounds(&symbols, &placed);
        let longest = LONGEST * px.unwrap_or(1.0);
        assert!(reach > 0.0 && reach <= longest, "at {px:?} the reach is {reach}");
    }
}

/// The reach that culling keeps for any zoom is no less than the reach at each zoom.
#[test]
fn the_reach_at_any_zoom_bounds_the_reach_at_each() {
    let _fonts = fonts_steady();
    let mut d = Document::new(100.0, 100.0);
    let style = CharStyle {
        stroke: Paint::solid(Color::BLACK),
        stroke_width: 0.4,
        stroke_join: LineJoin::Miter,
        stroke_miter_limit: 100.0,
        ..Default::default()
    };
    let mut typed = TextObject::point(Point::new(50.0, 50.0), "A", style);
    typed.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &typed).ink_bounds().unwrap());
    typed.xf = Affine::scale_non_uniform(3.0, 0.5);
    let typed = Node::new(d.alloc_id(), NodeKind::Text(Box::new(typed)));
    let path = corner(&mut d, 100.0);
    let mut unpainted = corner(&mut d, 100.0);
    unpainted.appearance.stroke_mut().unwrap().paint = Paint::None;

    let mut scaled = instance_of(&mut d, "Scaled", path.clone(), Affine::scale(0.5));
    scaled.scale_art_strokes(0.5);
    let mut overridden = instance_of(&mut d, "Overridden", unpainted, Affine::IDENTITY);
    overridden.extras_mut().symbol_overrides =
        vec![vectorcraft_doc::SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
    // The override adds a stroke to art that has only a fill.
    let mut filled = path.clone();
    filled.appearance = Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)))], ..Default::default() }.into();
    let mut added = instance_of(&mut d, "Filled", filled, Affine::IDENTITY);
    added.extras_mut().symbol_overrides.clone_from(&overridden.extras().symbol_overrides);
    let frame = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    let art = Node::group(d.alloc_id(), vec![Arc::new(frame), Arc::new(typed.clone())]);
    let sliced = instance_of(&mut d, "Sliced", art, Affine::scale_non_uniform(4.0, 1.0));
    d.set_symbol_nine_slice("Sliced", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let mut inline = TextObject::point(Point::new(50.0, 50.0), "", CharStyle::default());
    inline.runs[0] = TextRun::inline(InlineArt::new("Scaled"), CharStyle::default());
    let inline = Node::new(d.alloc_id(), NodeKind::Text(Box::new(inline)));

    let symbols = d.symbol_boxes();
    let objects = [
        ("path", path),
        ("type", typed),
        ("scaled strokes", scaled),
        ("override", overridden),
        ("override that adds a stroke", added),
        ("9-slice scaling", sliced),
        ("inline graphic", inline),
    ];
    let mut shared = SymbolReach::widened(None);
    for (what, n) in &objects {
        let (most, _) = SymbolReach::widened(None).past_bounds(&symbols, n);
        assert_eq!(shared.past_bounds(&symbols, n).0, most, "{what}: art measured for another object gives the same reach");
        let mut widened = 0;
        for px in [0.05, 0.5, 1.0, 3.0, 40.0] {
            let (reach, _) = SymbolReach::widened(Some(px)).past_bounds(&symbols, n);
            assert!(reach <= most * px * (1.0 + 1e-9), "{what} at {px} points per pixel: {reach}, over {most} pixels");
            widened += u32::from(reach > 0.0);
        }
        assert!(widened > 0, "{what}: some zoom draws the stroke wider");
    }
}

/// Inline graphics are drawn four deep. Art measured where it was too deep is measured again for
/// type that shows it less deep.
#[test]
fn art_too_deep_in_inline_graphics_is_measured_again_less_deep() {
    let mut d = Document::new(100.0, 100.0);
    let showing = |d: &mut Document, name: &str| {
        let mut t = TextObject::point(Point::new(50.0, 50.0), "", CharStyle::default());
        t.runs[0] = TextRun::inline(InlineArt::new(name), CharStyle::default());
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
    };
    let mut art = corner(&mut d, 100.0);
    for name in ["Fifth", "Fourth", "Third", "Second", "First"] {
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        art = showing(&mut d, name);
    }
    let (deep, less_deep) = (art, showing(&mut d, "Second"));
    let symbols = d.symbol_boxes();
    for px in [None, Some(1.0)] {
        let mut shared = SymbolReach::widened(px);
        assert_eq!(shared.past_bounds(&symbols, &deep).0, 0.0, "the corner is five graphics deep");
        // A quarter of a pixel times the miter limit, and two pixels more.
        assert_eq!(shared.past_bounds(&symbols, &less_deep).0, 27.0, "the corner is four graphics deep");
    }
}

/// A renderer that measured objects measures them again when the symbol or the brush they draw gets
/// a stroke whose miter reaches into the view. The objects stay the same.
#[test]
fn an_object_out_of_view_follows_its_symbol_and_brush() {
    let _fonts = fonts_steady();
    let opts = on_white();
    let tile = Affine::translate((-40.0, -50.0));
    let old = page(|d| {
        let mut art = corner(d, 100.0);
        art.appearance.stroke_mut().unwrap().join = LineJoin::Bevel;
        instance_of(d, "Corner", art, Affine::IDENTITY)
    });
    let mut new = old.clone();
    let mut art = Node::clone(&new.symbols[0].art);
    art.appearance.stroke_mut().unwrap().join = LineJoin::Miter;
    new.symbols[0].art = Arc::new(art);
    let mut r = Renderer::new();
    r.render(&old, TILE, TILE, tile, &opts);
    let drawn = r.render(&new, TILE, TILE, tile, &opts);
    assert!(drawn.pixel(8, 0)[0] < 230, "the new miter reaches pixel (8, 0): {:?}", drawn.pixel(8, 0));

    let mut hairlines = vec![];
    let mut d = page(|d| {
        let mut n = corner(d, 4.0);
        n.appearance.stroke_mut().unwrap().brush = Some("Hairline".into());
        n
    });
    let mut r = Renderer::new();
    for limit in [4.0, 400.0] {
        let art = corner(&mut d, limit);
        vectorcraft_brush::store(&mut d, &[Brush { name: "Hairline".into(), kind: BrushKind::Art(ArtBrush { art, ..Default::default() }) }]);
        // The view is far from the path, past the room for the point a brush can draw at so sharp a
        // corner, and measures it to cull it.
        r.render(&d, TILE, TILE, Affine::translate((-40.0, 2000.0)), &opts);
        let kept: Vec<f64> = r.geom.values().filter(|e| matches!(e.node.kind, NodeKind::Path { .. })).filter_map(|e| e.hairlines).collect();
        assert_eq!(kept.len(), 1, "the path's reach is kept with its bounds");
        hairlines.extend(kept);
    }
    // A quarter of a pixel times the miter limit, and two pixels more.
    assert_eq!(hairlines, [3.0, 102.0]);
}

/// The reach at any zoom that `r` keeps for the one object of `d` that `is` picks, after a frame
/// whose view is far from everything.
fn kept_reach(r: &mut Renderer, d: &Document, is: fn(&NodeKind) -> bool) -> f64 {
    r.render(d, TILE, TILE, Affine::translate((-40.0, 200.0)), &on_white());
    let kept: Vec<f64> = r.geom.values().filter(|e| is(&e.node.kind)).filter_map(|e| e.hairlines).collect();
    assert_eq!(kept.len(), 1, "the object's reach is kept with its bounds: {kept:?}");
    kept[0]
}

/// Type is measured again when the symbol that one of its inline graphics draws changes.
#[test]
fn type_out_of_view_follows_the_symbol_of_its_inline_graphic() {
    let _fonts = fonts_steady();
    let mut d = page(|d| {
        let mut art = corner(d, 100.0);
        art.appearance.stroke_mut().unwrap().join = LineJoin::Bevel;
        d.symbols.push(Symbol { dynamic: false, name: "Corner".into(), art: Arc::new(art) });
        let mut t = TextObject::point(Point::new(50.0, 50.0), "A", CharStyle::default());
        t.runs.push(TextRun::inline(InlineArt::new("Corner"), CharStyle::default()));
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
    });
    let mut r = Renderer::new();
    let is_type = |k: &NodeKind| matches!(k, NodeKind::Text(_));
    let beveled = kept_reach(&mut r, &d, is_type);
    assert!(beveled < 3.0, "a bevel reaches less than a pixel, and two pixels more: {beveled}");
    let mut art = Node::clone(&d.symbols[0].art);
    art.appearance.stroke_mut().unwrap().join = LineJoin::Miter;
    d.symbols[0].art = Arc::new(art);
    // A quarter of a pixel times the miter limit, and two pixels more.
    assert_eq!(kept_reach(&mut r, &d, is_type), 27.0);
}

/// A symbol instance is measured again when its symbol's 9-slice guides or natural size change, which
/// scale the character strokes in it.
#[test]
fn an_instance_out_of_view_follows_the_guides_and_natural_size_of_its_symbol() {
    let _fonts = fonts_steady();
    let mut d = page(|d| {
        let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 0.4, stroke_join: LineJoin::Miter, ..Default::default() };
        let mut typed = TextObject::point(Point::new(50.0, 50.0), "A", style);
        typed.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &typed).ink_bounds().unwrap());
        let typed = Node::new(d.alloc_id(), NodeKind::Text(Box::new(typed)));
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let frame = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), look);
        let art = Node::group(d.alloc_id(), vec![Arc::new(frame), Arc::new(typed)]);
        instance_of(d, "Sliced", art, Affine::scale_non_uniform(4.0, 1.0))
    });
    let mut kept = Renderer::new();
    let mut last = None;
    for step in ["no guides", "guides", "other guides", "natural size"] {
        match step {
            "guides" => d.set_symbol_nine_slice("Sliced", Some(SymbolNineSlice::default())),
            "other guides" => d.set_symbol_nine_slice("Sliced", SymbolNineSlice::new(0.4, 0.4, 0.4, 0.4)),
            "natural size" => _ = d.unknown.insert(vectorcraft_doc::SYMBOL_SIZES.into(), serde_json::json!({ "Sliced": [40.0, 20.0] })),
            _ => {}
        }
        let is_instance = |k: &NodeKind| matches!(k, NodeKind::SymbolInstance { .. });
        let reach = kept_reach(&mut kept, &d, is_instance);
        assert_eq!(reach, kept_reach(&mut Renderer::new(), &d, is_instance), "{step}: as a renderer that kept nothing measures it");
        assert_ne!(Some(reach), last, "{step}: the reach changes");
        last = Some(reach);
    }
}

/// The corner with a brushed stroke, far below the page. Its brush is in `d`.
fn far_brushed_corner(d: &mut Document) -> Node {
    let art = corner(d, 100.0);
    vectorcraft_brush::store(d, &[Brush { name: "Hairline".into(), kind: BrushKind::Art(ArtBrush { art, ..Default::default() }) }]);
    let mut n = corner(d, 100.0);
    n.appearance.stroke_mut().unwrap().brush = Some("Hairline".into());
    n.transform(Affine::translate((0.0, 1_000.0)), false);
    n
}

/// The first bytes of a placed file that reads as [`far_brushed_file`].
pub(super) const FAR_BRUSH: &[u8] = b"far-brush";

/// A placed file with a 40×20 artboard: a blue rectangle that fills it, and [`far_brushed_corner`]
/// far below it.
pub(super) fn far_brushed_file() -> (Document, Node, Rect) {
    let mut d = Document::new(40.0, 20.0);
    d.layers.clear();
    let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
    let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    let filled = Node::path(d.alloc_id(), shapes::rectangle(frame), blue);
    let far = far_brushed_corner(&mut d);
    let art = Node::group(d.alloc_id(), vec![Arc::new(filled), Arc::new(far)]);
    (d, art, frame)
}

/// The brush library that what a renderer measured depends on is that of the document it draws. That
/// of a placed file, which the next frame's document does not have, is left out.
#[test]
fn a_placed_files_brushes_are_not_the_documents_brush_library() {
    let _fonts = fonts_steady();
    let measured = |d: &Document| {
        let mut r = Renderer::new();
        r.render(d, PAGE, PAGE, Affine::IDENTITY, &on_white());
        let reached = r.geom.values().filter(|e| matches!(e.node.kind, NodeKind::Path { .. })).filter_map(|e| e.hairlines).fold(0.0, f64::max);
        assert_eq!(reached, 27.0, "the brushed path is measured to cull it");
        r.brush_library.is_some()
    };
    assert!(measured(&page(far_brushed_corner)), "the document's own brush");
    assert!(!measured(&super::placed_document::doc_with("widened-far-brush", FAR_BRUSH)), "a placed file's brush");
}

/// The outer half of a stroke that an override gives a square without one is drawn in a view that
/// holds none of the square, from the instance and from a symbol that holds the instance.
#[test]
fn a_stroke_added_to_a_symbol_instance_is_drawn_outside_its_art() {
    let stroked = |d: &mut Document| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 40.0);
        let square = Node::path(d.alloc_id(), shapes::rectangle(craft_geom::Rect::new(50.0, 50.0, 60.0, 60.0)), look);
        let mut n = instance_of(d, "Square", square, Affine::IDENTITY);
        n.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() });
        n
    };
    let nested = page(|d| {
        let n = stroked(d);
        instance_of(d, "Holder", n, Affine::IDENTITY)
    });
    for (what, d) in [("instance", page(stroked)), ("nested instance", nested)] {
        // The stroke reaches from x 30 to the square's side at 50, and this tile from 32 to 42.
        let tile = Renderer::new().render(&d, TILE, TILE, Affine::translate((-32.0, -50.0)), &on_white());
        assert!(tile.pixel(5, 5)[0] < 30, "{what}: {:?}", tile.pixel(5, 5));
    }
}

/// The Split view of an Image Trace object draws the miter of a traced shape on the side that shows
/// the shapes, also where it is past the shape's bounds and the image.
#[test]
fn the_split_view_of_an_image_trace_object_keeps_a_miter_past_the_shapes() {
    let split = page(|d| {
        let image = vectorcraft_doc::ImageObject {
            key: "missing".into(),
            width: 8,
            height: 4,
            xf: Affine::translate((60.0, 48.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut source = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
        source.visible = false;
        let shape = corner(d, 100.0);
        let mut g = Node::group(d.alloc_id(), vec![Arc::new(source), Arc::new(shape)]);
        g.extras_mut().trace = Some(Box::new(serde_json::json!({ "view": "split", "split": 0.5 })));
        g
    });
    let opts = RenderOptions { trace_views: true, ..on_white() };
    let drawn = Renderer::new().render(&split, PAGE, PAGE, Affine::IDENTITY, &opts);
    assert!(drawn.pixel(48, 50)[0] < 230, "the miter reaches pixel (48, 50): {:?}", drawn.pixel(48, 50));
}
