//! Clip groups clip by any clipping path (M3.26): compound holes, even-odd fills, the union of a
//! group's members, text outlines; with nothing to clip by the clipped art is hidden.

use super::add_past_its_budget;
use crate::*;
use craft_geom::{PathData, Point, SubPath, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle};

const BLACK: [u8; 4] = [0, 0, 0, 255];
const CLEAR: [u8; 4] = [0, 0, 0, 0];

fn path(d: &mut Document, p: PathData, rule: FillRule) -> Arc<Node> {
    let mut n = Node::path(d.alloc_id(), p, Appearance::basic(Paint::None, Paint::None, 0.0));
    if let NodeKind::Path { rule: r, .. } = &mut n.kind {
        *r = rule;
    }
    Arc::new(n)
}

fn rect(r: Rect) -> PathData {
    shapes::rectangle(r)
}

/// The frame that [`clip_of_hidden_art`] clips to.
const EMPTY_FRAME: Rect = Rect::new(60.0, 60.0, 90.0, 90.0);

fn black_square(d: &mut Document, r: Rect) -> Node {
    Node::path(d.alloc_id(), rect(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
}

/// A hidden square in a clip group with an unpainted frame.
fn clip_of_hidden_art(d: &mut Document) -> Node {
    let mut art = black_square(d, EMPTY_FRAME);
    art.visible = false;
    let children = vec![path(d, rect(EMPTY_FRAME), FillRule::NonZero), Arc::new(art)];
    Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })
}

fn with_effect(mut n: Node, id: &str, params: serde_json::Value) -> Node {
    n.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
    n
}

/// A red image of `side` x `side` pixels, 60 pt wide and high with its top left corner at (60, 20),
/// in a clip group for each of `clips`, the innermost first, all of it placed by `place`.
fn clipped_image(side: u32, clips: &[Rect], place: Affine) -> Document {
    image_in_clips(side, clips.iter().map(|&clip| (rect(clip), FillRule::NonZero)), place)
}

/// [`clipped_image`] with clips of any shape.
fn image_in_clips(side: u32, clips: impl IntoIterator<Item = (PathData, FillRule)>, place: Affine) -> Document {
    let mut d = Document::new(180.0, 120.0);
    let png = super::encoded(image::RgbImage::from_pixel(side, side, image::Rgb([255, 0, 0])).into(), image::ImageFormat::Png);
    d.images.insert("red".into(), vectorcraft_doc::ImageBlob::new("image/png", png));
    let im = vectorcraft_doc::ImageObject {
        key: "red".into(),
        width: side,
        height: side,
        xf: Affine::translate((60.0, 20.0)) * Affine::scale(60.0 / f64::from(side)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut art = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    for (clip, rule) in clips {
        let children = vec![path(&mut d, clip, rule), Arc::new(art)];
        art = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
    }
    art.transform(place, false);
    d.insert(Some(d.layers[0].id), 0, art).unwrap();
    d
}

fn over_white(d: &Document, anti_alias: AntiAlias) -> Rendered {
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), anti_alias, ..Default::default() };
    Renderer::new().render(d, 180, 120, Affine::IDENTITY, &opts)
}

/// Upright, turned and slanted about the center of the image of [`clipped_image`].
fn placements() -> [(&'static str, Affine); 3] {
    let about = |a: Affine| Affine::translate((90.0, 50.0)) * a * Affine::translate((-90.0, -50.0));
    [("upright", Affine::IDENTITY), ("turned", about(craft_geom::rotate_deg(30.0))), ("slanted", about(Affine::new([1.0, 0.0, 0.3, 1.0, 0.0, 0.0])))]
}

/// An image of few pixels, each many points wide, ends at its own edge where its clip reaches past
/// it, alone in the clip group and in a clip group inside another.
#[test]
fn an_image_ends_at_its_edge_in_a_clip_that_reaches_past_it() {
    const RED: [u8; 4] = [255, 0, 0, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    // Past the image's left, top and bottom edges, and inside its right edge.
    let clip = Rect::new(50.0, 10.0, 96.0, 90.0);
    let around = Rect::new(45.0, 5.0, 130.0, 95.0);
    let points = [
        ((55.0, 50.0), WHITE, "left of the image"),
        ((78.0, 15.0), WHITE, "above the image"),
        ((78.0, 85.0), WHITE, "below the image"),
        ((101.0, 50.0), WHITE, "right of the clip"),
        ((65.0, 50.0), RED, "inside the left edge"),
        ((91.0, 50.0), RED, "inside the clip's right edge"),
        ((78.0, 25.0), RED, "inside the top edge"),
        ((78.0, 75.0), RED, "inside the bottom edge"),
    ];
    for side in [1, 4] {
        for (placed, place) in placements() {
            for clips in [&[clip][..], &[clip, around][..]] {
                let d = clipped_image(side, clips, place);
                for anti_alias in [AntiAlias::Art, AntiAlias::None] {
                    let img = over_white(&d, anti_alias);
                    for ((x, y), color, at) in points {
                        let p = place * Point::new(x, y);
                        let case = format!("{side} px, {placed}, {} clips, {anti_alias:?}: {at}", clips.len());
                        assert_eq!(img.pixel(p.x as u32, p.y as u32), color, "{case}");
                    }
                }
            }
        }
    }
}

/// An image of few pixels ends at its own edge and at the curve of its clip, when the clip is an ellipse that
/// reaches past the image on three sides.
#[test]
fn an_image_ends_at_its_edge_in_a_round_clip_that_reaches_past_it() {
    const RED: [u8; 4] = [255, 0, 0, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    let points = [
        ((50.0, 50.0), WHITE, "left of the image"),
        ((72.0, 15.0), WHITE, "above the image"),
        ((72.0, 85.0), WHITE, "below the image"),
        ((107.0, 50.0), WHITE, "right of the ellipse"),
        ((65.0, 50.0), RED, "inside the left edge"),
        ((95.0, 50.0), RED, "inside the ellipse's right side"),
        ((72.0, 25.0), RED, "inside the top edge"),
        ((72.0, 75.0), RED, "inside the bottom edge"),
    ];
    for side in [1, 4] {
        for (placed, place) in placements() {
            let d = image_in_clips(side, [(shapes::ellipse(Rect::new(38.0, 10.0, 102.0, 90.0)), FillRule::NonZero)], place);
            for anti_alias in [AntiAlias::Art, AntiAlias::None] {
                let img = over_white(&d, anti_alias);
                for ((x, y), color, at) in points {
                    let p = place * Point::new(x, y);
                    assert_eq!(img.pixel(p.x as u32, p.y as u32), color, "{side} px, {placed}, {anti_alias:?}: {at}");
                }
            }
        }
    }
}

/// A clip that ends at the image's edge, or a little or far past it, leaves the image as it is
/// without a clip: its edge gets no lighter.
#[test]
fn an_image_in_a_clip_that_holds_it_keeps_its_edge() {
    for side in [1, 4] {
        for (placed, place) in placements() {
            // The edges lie between the pixels of the output.
            let place = Affine::translate((0.3, 0.4)) * place;
            let free = over_white(&clipped_image(side, &[], place), AntiAlias::Art);
            assert_eq!(free.pixel(90, 50), [255, 0, 0, 255], "{side} px, {placed}: the image is drawn");
            // How far the clip goes past the left and top edges, and past the right and bottom ones.
            for (before, after) in [(0.0, 0.0), (2.0, 2.0), (12.0, 12.0), (0.0, 12.0), (12.0, 0.0)] {
                let clip = Rect::new(60.0 - before, 20.0 - before, 120.0 + after, 80.0 + after);
                let clipped = over_white(&clipped_image(side, &[clip], place), AntiAlias::Art);
                let most = free.pixels.iter().zip(&clipped.pixels).map(|(a, b)| a.abs_diff(*b)).max();
                assert!(most.is_some_and(|d| d <= 8), "{side} px, {placed}, {before} and {after} pt past the edges: {most:?}");
            }
        }
    }
}

/// The subpaths of `rects` in one path.
fn rects(rects: &[Rect]) -> PathData {
    PathData::new(rects.iter().flat_map(|&r| rect(r).subpaths).collect())
}

/// An image whose clip reaches past it, in another clip that ends at the image's edge, keeps its edge as
/// it is without a clip: the two clips don't smooth it twice. The other clip can end there on some
/// sides only.
#[test]
fn an_image_keeps_its_edge_where_the_clip_around_its_own_clip_ends() {
    // GUARDS: the pieces of a warped image in a file have such clips, and its outer edge got lighter.
    let frame = Rect::new(60.0, 20.0, 120.0, 80.0);
    let far = Rect::new(45.0, 5.0, 130.0, 95.0);
    let arounds = [
        ("ends at the image", rect(frame), FillRule::NonZero),
        ("goes on to the right", rect(Rect { x1: 130.0, ..frame }), FillRule::NonZero),
        ("has a hole left of the image", rects(&[far, Rect { x1: 60.0, ..far }]), FillRule::EvenOdd),
    ];
    for side in [1, 4] {
        for (placed, place) in placements() {
            // The edges lie between the pixels of the output.
            let place = Affine::translate((0.3, 0.4)) * place;
            let free = over_white(&clipped_image(side, &[], place), AntiAlias::Art);
            assert_eq!(free.pixel(90, 50), [255, 0, 0, 255], "{side} px, {placed}: the image is drawn");
            for (what, around, rule) in &arounds {
                let clips = [(rect(frame.inflate(2.0, 2.0)), FillRule::NonZero), (around.clone(), *rule)];
                let mut d = image_in_clips(side, clips, place);
                // A file's pieces of a warped image are in a knockout group, or in one that isn't.
                for knockout in [vectorcraft_doc::Knockout::Off, vectorcraft_doc::Knockout::On] {
                    let outer = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().first_mut().unwrap();
                    Arc::make_mut(outer).knockout = knockout;
                    let clipped = over_white(&d, AntiAlias::Art);
                    let most = free.pixels.iter().zip(&clipped.pixels).map(|(a, b)| a.abs_diff(*b)).max();
                    assert!(most.is_some_and(|d| d <= 8), "{side} px, {placed}, a clip around that {what}, {knockout:?}: {most:?}");
                }
            }
        }
    }
}

/// An image whose clip reaches past it ends at its edge where the clip around that one shows a part of
/// what lies past the edge, and keeps to the edge under a blur that the clip around cuts.
#[test]
fn an_image_is_cut_to_its_edge_where_the_clip_around_its_own_clip_goes_on() {
    let frame = Rect::new(60.0, 20.0, 120.0, 80.0);
    let wide = frame.inflate(10.0, 10.0);
    // The lower half of the image's left side is open, or a narrow part inside it or at its corner.
    for (y0, y1) in [(50.0, 80.0), (40.0, 44.0), (20.0, 24.0)] {
        let open = rects(&[frame, Rect::new(45.0, y0, 60.0, y1)]);
        let img = over_white(&image_in_clips(1, [(rect(wide), FillRule::NonZero), (open, FillRule::NonZero)], Affine::IDENTITY), AntiAlias::Art);
        let y = (y0 + 2.0) as u32;
        assert_eq!(img.pixel(55, y), [255, 255, 255, 255], "left of the image, open from {y0} to {y1}");
        assert_eq!(img.pixel(65, y), [255, 0, 0, 255], "in the image, open from {y0} to {y1}");
    }

    // A part of the clip around apart from the image, and one beside it that the image's own clip leans into
    // farther out than where it crosses the image's side.
    let mut leaning = craft_geom::BezPath::new();
    leaning.move_to((50.0, -60.0));
    for p in [(62.0, 60.0), (62.0, 50.0), (80.0, 50.0), (80.0, 70.0), (62.0, 70.0), (62.0, 64.0), (50.0, -56.0)] {
        leaning.line_to(p);
    }
    leaning.close_path();
    let leaning = PathData::from_bezpath(&leaning);
    for (own, part, rule, (x, y)) in [
        (rect(wide), rect(Rect::new(51.0, 40.0, 57.0, 60.0)), FillRule::NonZero, (54, 50)),
        (rect(wide), rect(Rect::new(51.0, 40.0, 57.0, 60.0)), FillRule::EvenOdd, (54, 50)),
        (rect(wide), rect(Rect::new(51.0, 11.0, 57.0, 17.0)), FillRule::NonZero, (54, 14)),
        (rect(wide), rect(Rect::new(80.0, 82.0, 100.0, 88.0)), FillRule::NonZero, (90, 85)),
        (leaning, rect(Rect::new(45.0, -70.0, 60.0, 40.0)), FillRule::NonZero, (59, 36)),
    ] {
        let mut around = rect(frame);
        around.subpaths.extend(part.subpaths);
        let img = over_white(&image_in_clips(1, [(own, FillRule::NonZero), (around, rule)], Affine::IDENTITY), AntiAlias::Art);
        assert_eq!(img.pixel(x, y), [255, 255, 255, 255], "past the image at {x}, {y}, {rule:?}");
        assert_eq!(img.pixel(70, 55), [255, 0, 0, 255], "in the image, with the part at {x}, {y}, {rule:?}");
    }

    let blurred = |own: Rect| {
        let mut d = clipped_image(1, &[own], Affine::IDENTITY);
        let group = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().remove(0);
        let group = with_effect(Node::clone(&group), "blur.gaussian", serde_json::json!({"radius": 6}));
        let children = vec![path(&mut d, rect(frame), FillRule::NonZero), Arc::new(group)];
        let art = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
        d.insert(Some(d.layers[0].id), 0, art).unwrap();
        over_white(&d, AntiAlias::Art)
    };
    let (exact, reaches_past) = (blurred(frame), blurred(wide));
    assert!(exact.pixel(61, 50)[1] > 60, "the blur fades the image's edge: {:?}", exact.pixel(61, 50));
    let most = exact.pixels.iter().zip(&reaches_past.pixels).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(most.is_some_and(|d| d <= 8), "{most:?}");
}

/// A clip whose path goes on after a closed part, without a new start, keeps both parts when it is cut
/// to the image's edge.
#[test]
fn a_clip_that_goes_on_after_a_closed_part_is_cut_part_by_part() {
    let im = vectorcraft_doc::ImageObject {
        key: "red".into(),
        width: 1,
        height: 1,
        xf: Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let n = Node::new(vectorcraft_doc::NodeId(1), NodeKind::Image(Box::new(im.clone())));
    let mut clip = craft_geom::BezPath::new();
    clip.move_to((0.2, 0.2));
    clip.line_to((0.8, 0.2));
    clip.line_to((0.8, 0.8));
    clip.close_path();
    // The second triangle starts at (0.2, 0.2) and goes past the bottom of the image.
    clip.line_to((0.2, 1.5));
    clip.line_to((0.6, 1.5));
    clip.close_path();
    let region = (clip, FillRule::NonZero);
    let area = crate::blobs::image_clip_area(&n, &im, &region, None, Affine::IDENTITY).expect("the image is painted into the clip");
    for ((x, y), inside, at) in [
        ((0.7, 0.3), true, "in the first triangle"),
        ((0.25, 0.7), true, "in the second triangle"),
        ((0.5, 0.7), false, "between the two"),
        ((0.25, 1.2), false, "in the second triangle, below the image"),
    ] {
        assert_eq!(craft_geom::Shape::contains(&area.0, Point::new(x, y)), inside, "{at}");
    }
}

/// A clip group or clipping layer that draws nothing adds no space to an export, at any depth and beside
/// art in a group with a shadow. An artboard over its frame alone has no art to fit.
#[test]
fn export_bounds_leave_out_clips_that_draw_nothing() {
    let shown = Rect::new(10.0, 10.0, 30.0, 30.0);
    let doc = |add: &dyn Fn(&mut Document) -> Vec<Node>| {
        let mut d = Document::new(100.0, 100.0);
        let nodes = add(&mut d);
        let layer = d.layers[0].id;
        for n in nodes {
            d.insert(Some(layer), 0, n).unwrap();
        }
        d
    };
    let grouped = |d: &mut Document, extra: Vec<Node>| {
        let children = std::iter::once(black_square(d, shown)).chain(extra).map(Arc::new).collect();
        Node::group(d.alloc_id(), children)
    };
    let shadowed = |n: Node| with_effect(n, "stylize.dropShadow", serde_json::json!({"x": 5, "y": 5, "blur": 0}));
    let adjusted = |n: Node| with_effect(n, "adjust.levels", serde_json::json!({}));
    let square = doc(&|d| vec![black_square(d, shown)]);
    let shadow = doc(&|d| vec![shadowed(grouped(d, vec![]))]);
    let levels = doc(&|d| vec![adjusted(grouped(d, vec![]))]);
    let mut layered = doc(&|d| vec![black_square(d, shown)]);
    let id = layered.add_layer(None);
    let mut group = clip_of_hidden_art(&mut layered);
    let layer = Arc::make_mut(layered.layers.iter_mut().find(|l| l.id == id).unwrap());
    layer.children_mut().unwrap().append(group.children_mut().unwrap());
    layer.set_clips(true);
    let mut guided = layered.clone();
    let mut template = Node::layer(guided.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(2));
    let art = black_square(&mut guided, EMPTY_FRAME);
    if let NodeKind::Layer { children, template, .. } = &mut template.kind {
        children.push(Arc::new(art));
        *template = true;
    }
    Arc::make_mut(guided.layers.iter_mut().find(|l| l.id == id).unwrap()).children_mut().unwrap().push(Arc::new(template));
    // An instance of a symbol whose art is `art`.
    let instance = |d: &mut Document, art: Node| {
        d.symbols.push(vectorcraft_doc::Symbol { name: "Empty".into(), dynamic: false, art: Arc::new(art) });
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Empty".into(), xf: Affine::IDENTITY })
    };
    let cases = [
        ("a clipping layer with a template sublayer", &square, guided),
        (
            "an instance of a clip group",
            &square,
            doc(&|d| {
                let art = clip_of_hidden_art(d);
                vec![black_square(d, shown), instance(d, art)]
            }),
        ),
        (
            "an instance of a group with a clip group in a group with a shadow",
            &shadow,
            doc(&|d| {
                let clip = clip_of_hidden_art(d);
                let art = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
                let empty = instance(d, art);
                vec![shadowed(grouped(d, vec![empty]))]
            }),
        ),
        ("a clip group", &square, doc(&|d| vec![black_square(d, shown), clip_of_hidden_art(d)])),
        ("a clipping layer", &square, layered),
        (
            "a clip group in groups",
            &square,
            doc(&|d| {
                let inner = Node::group(d.alloc_id(), vec![Arc::new(clip_of_hidden_art(d))]);
                vec![black_square(d, shown), Node::group(d.alloc_id(), vec![Arc::new(inner)])]
            }),
        ),
        (
            "a clip group in a clip group",
            &square,
            doc(&|d| {
                let children = vec![path(d, rect(EMPTY_FRAME), FillRule::NonZero), Arc::new(clip_of_hidden_art(d))];
                vec![black_square(d, shown), Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })]
            }),
        ),
        (
            "a clip group in a group with a shadow",
            &shadow,
            doc(&|d| {
                let inner = Node::group(d.alloc_id(), vec![Arc::new(clip_of_hidden_art(d))]);
                vec![shadowed(grouped(d, vec![inner]))]
            }),
        ),
        (
            "a clip group in a group with a color adjustment",
            &levels,
            doc(&|d| {
                let empty = clip_of_hidden_art(d);
                vec![adjusted(grouped(d, vec![empty]))]
            }),
        ),
    ];
    for (what, plain, d) in cases {
        let bounds = crate::encode::art_bounds(&d);
        assert!(bounds.is_some_and(|b| b.inflate(1e-6, 1e-6).contains_rect(shown)), "{what}: the shown square counts: {bounds:?}");
        assert_eq!(bounds, crate::encode::art_bounds(plain), "{what}");
        for on in [crate::encode::art_bounds_on(&d, EMPTY_FRAME), Renderer::new().art_bounds_on(&d, EMPTY_FRAME)] {
            assert_eq!(on, None, "{what}: an artboard over the frame");
        }
    }
}

/// The frame of a clip around hidden art counts when something draws along or around it. The frame of a
/// placed file keeps the clips that draw nothing, so that the file keeps its scale.
#[test]
fn export_bounds_keep_clips_that_draw_without_shown_art() {
    let none = || serde_json::json!({});
    let mut d = Document::new(100.0, 100.0);
    let empty = clip_of_hidden_art(&mut d);

    let mut stroked = empty.clone();
    let frame = Arc::make_mut(&mut stroked.children_mut().unwrap()[0]);
    *frame.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);

    // The marks around the small square lie in the frame.
    let mut hidden = black_square(&mut d, Rect::new(73.0, 73.0, 77.0, 77.0));
    hidden.visible = false;
    let member = with_effect(Node::group(d.alloc_id(), vec![Arc::new(hidden)]), "cropMarks", none());
    let children = vec![path(&mut d, rect(EMPTY_FRAME), FillRule::NonZero), Arc::new(member)];
    let marked_member = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
    let mut unmarked_member = marked_member.clone();
    Arc::make_mut(&mut unmarked_member.children_mut().unwrap()[1]).appearance.effects[0].visible = false;
    let mut adjusted_member = marked_member.clone();
    Arc::make_mut(&mut adjusted_member.children_mut().unwrap()[1]).appearance.effects[0].id = "adjust.levels".into();

    let children = vec![path(&mut d, rect(EMPTY_FRAME), FillRule::NonZero), path(&mut d, rect(EMPTY_FRAME), FillRule::NonZero)];
    let unpainted_member = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });

    let around = |d: &mut Document| {
        let inner = Node::group(d.alloc_id(), vec![Arc::new(empty.clone())]);
        Node::group(d.alloc_id(), vec![Arc::new(inner)])
    };
    let plain = around(&mut d);
    let mut filled = around(&mut d);
    *filled.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let white = with_effect(around(&mut d), "rasterize", serde_json::json!({"background": "white"}));
    let transparent = with_effect(around(&mut d), "rasterize", serde_json::json!({"background": "transparent"}));
    let glowing = with_effect(around(&mut d), "stylize.innerGlow", serde_json::json!({"source": "center"}));

    // Instances of a symbol that is the empty clip, and of one whose art is a hidden clip with art.
    let mut shown_clip = empty.clone();
    Arc::make_mut(&mut shown_clip.children_mut().unwrap()[1]).visible = true;
    shown_clip.visible = false;
    let mut instance_of = |name: &str, art: Node| {
        d.symbols.push(vectorcraft_doc::Symbol { name: name.into(), dynamic: false, art: Arc::new(art) });
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
    };
    let empty_instance = instance_of("Empty", empty.clone());
    let adjusted_instance = with_effect(empty_instance.clone(), "adjust.levels", none());
    let mut hidden_empty = empty.clone();
    hidden_empty.visible = false;
    let hidden_empty = instance_of("Hidden empty", hidden_empty);
    let hidden_root = instance_of("Hidden root", shown_clip);
    let mut painted_instance = empty_instance.clone();
    let fill = Some(Paint::solid(Color::BLACK));
    painted_instance.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { path: vec![0], fill, ..Default::default() }];

    let symbols = d.symbol_boxes();
    for (what, n) in [
        ("an instance that fills the frame", painted_instance),
        ("a shadow on an instance", with_effect(empty_instance.clone(), "stylize.dropShadow", none())),
        ("an instance of art whose root is hidden", hidden_root),
        ("a stroke on the frame", stroked),
        ("Crop Marks around the clip", with_effect(empty.clone(), "cropMarks", none())),
        ("a shadow on the clip", with_effect(empty.clone(), "stylize.dropShadow", none())),
        ("Crop Marks around a member with hidden art", marked_member),
        ("a shown member without paint", unpainted_member),
        ("a fill of a group around the clip", filled),
        ("a white background of a group around the clip", white),
        ("an inner glow of a group around the clip", glowing),
    ] {
        let bounds = crate::encode::drawn_bounds(&symbols, &n);
        assert!(bounds.is_some_and(|b| b.inflate(1e-6, 1e-6).contains_rect(EMPTY_FRAME)), "{what}: {bounds:?}");
    }
    for (what, n) in [
        ("hidden Crop Marks", unmarked_member),
        ("a color adjustment of a member with hidden art", adjusted_member),
        ("a transparent background of a group around the clip", transparent),
        ("a color adjustment of an instance", adjusted_instance),
        ("an instance of a clip that is hidden itself", hidden_empty),
    ] {
        assert_eq!(crate::encode::drawn_bounds(&symbols, &n), None, "{what}");
    }
    for n in [&empty, &plain, &empty_instance] {
        assert_eq!(crate::encode::drawn_bounds(&symbols, n), None);
        let bounds = crate::encode::drawn_layout_bounds(&symbols, n);
        assert!(bounds.is_some_and(|b| b.inflate(1e-6, 1e-6).contains_rect(EMPTY_FRAME)), "the frame of a placed file: {bounds:?}");
    }
}

/// An artboard fits the frame of an empty clip in a layer that paints a white background around its members
/// or fills their shapes, and finds no art in a layer without either.
#[test]
fn artboard_bounds_keep_empty_clips_in_a_layer_that_draws_by_them() {
    let layer_with = |edit: &dyn Fn(&mut Node)| {
        let mut d = Document::new(100.0, 100.0);
        let empty = clip_of_hidden_art(&mut d);
        let inner = Node::group(d.alloc_id(), vec![Arc::new(empty)]);
        d.insert(Some(d.layers[0].id), 0, inner).unwrap();
        edit(Arc::make_mut(&mut d.layers[0]));
        d
    };
    let white = |n: &mut Node| {
        let params = serde_json::json!({"background": "white"});
        n.appearance.effects.push(vectorcraft_doc::Effect { id: "rasterize".into(), params, visible: true });
    };
    let filled = |n: &mut Node| *n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    for (what, d, counts) in
        [("a white background", layer_with(&white), true), ("a fill", layer_with(&filled), true), ("no appearance", layer_with(&|_| {}), false)]
    {
        for on in [crate::encode::art_bounds_on(&d, EMPTY_FRAME), Renderer::new().art_bounds_on(&d, EMPTY_FRAME)] {
            let holds = on.is_some_and(|b| b.inflate(1e-6, 1e-6).contains_rect(EMPTY_FRAME));
            assert_eq!((on.is_some(), holds), (counts, counts), "{what}: {on:?}");
        }
    }
}

/// `clip` clipping a black square over the whole 100×100 canvas, rendered transparent.
fn clipped(mut d: Document, clip: Arc<Node>) -> Rendered {
    let art = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let g = Node::new(d.alloc_id(), NodeKind::Group { children: vec![clip, Arc::new(art)], clip: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, g).unwrap();
    Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default())
}

/// A marked clipping path above the art it clips draws as one below that art: its fill behind the
/// art, its stroke over it, and the art inside its region only.
#[test]
fn a_clipping_path_above_its_art_draws_where_it_did_below() {
    let mut d = Document::new(100.0, 100.0);
    let paint = |r: f32, g: f32, b: f32| Paint::solid(Color::rgb(r, g, b));
    let clip = Node::path(d.alloc_id(), rect(Rect::new(20.0, 20.0, 80.0, 80.0)), Appearance::basic(paint(1.0, 0.0, 0.0), paint(0.0, 0.0, 1.0), 8.0));
    let art = Node::path(d.alloc_id(), rect(Rect::new(50.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let g = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
    d.insert(d.default_layer(), 0, g).unwrap();
    d.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    assert_eq!(d.layers[0].children().unwrap()[0].clipping_path_index(), Some(1));
    let r = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(r.pixel(35, 50), [255, 0, 0, 255], "the clipping path's fill");
    assert_eq!(r.pixel(65, 50), BLACK, "the art over the fill");
    assert_eq!(r.pixel(80, 50), [0, 0, 255, 255], "the stroke over the art");
    assert_eq!(r.pixel(92, 50), CLEAR, "the art outside the region");
}

#[test]
fn compound_clip_keeps_its_hole() {
    let mut d = Document::new(100.0, 100.0);
    let (outer, inner) = (rect(Rect::new(10.0, 10.0, 90.0, 90.0)), rect(Rect::new(35.0, 35.0, 65.0, 65.0)));
    let children = vec![path(&mut d, outer, FillRule::NonZero), path(&mut d, inner, FillRule::NonZero)];
    let donut = Arc::new(Node::new(d.alloc_id(), NodeKind::Compound { children, rule: FillRule::EvenOdd }));
    let r = clipped(d, donut);
    assert_eq!(r.pixel(20, 50), BLACK, "the ring");
    assert_eq!(r.pixel(50, 50), CLEAR, "the hole stays transparent");
    assert_eq!(r.pixel(5, 5), CLEAR);
}

#[test]
fn even_odd_star_clips_with_an_empty_centre() {
    let mut d = Document::new(100.0, 100.0);
    // A pentagram drawn in one stroke: its centre pentagon is outside under even-odd.
    let pts: Vec<Point> = (0..5)
        .map(|k| {
            let a = (k * 2 % 5) as f64 * std::f64::consts::TAU / 5.0 - std::f64::consts::FRAC_PI_2;
            Point::new(50.0 + 48.0 * a.cos(), 52.0 + 48.0 * a.sin())
        })
        .collect();
    let star = path(&mut d, PathData::single(SubPath::polyline(&pts, true)), FillRule::EvenOdd);
    let r = clipped(d, star);
    assert_eq!(r.pixel(50, 52), CLEAR, "the centre is empty");
    assert_eq!(r.pixel(50, 12), BLACK, "a point");
}

/// A clipping path's 8 pt stroke that Scale Strokes & Effects draws at 16 pt reaches 8 pt outside
/// the path in the live document and in the document an export writes.
#[test]
fn a_clipping_paths_stroke_scales_with_its_transform_as_an_export_draws_it() {
    let square = || rect(Rect::new(30.0, 30.0, 70.0, 70.0));
    for (compound, own) in [(false, true), (false, false), (true, true), (true, false)] {
        let mut d = Document::new(100.0, 100.0);
        let mut clip = Arc::unwrap_or_clone(path(&mut d, square(), FillRule::NonZero));
        if compound {
            clip = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(clip)], rule: FillRule::NonZero });
        } else {
            clip.set_clipping_path(true);
        }
        clip.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 8.0).into();
        let scale = vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"scaleH": 200, "scaleV": 200, "objects": false, "strokes": true}),
            visible: true,
        };
        if own {
            clip.appearance.effects.push(scale);
        } else {
            clip.appearance.stroke_mut().unwrap().effects.push(scale);
        }
        let art = path(&mut d, square(), FillRule::NonZero);
        let g = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), art], clip: true });
        let l = d.layers[0].id;
        d.insert(Some(l), 0, g).unwrap();
        for (what, d) in [("canvas", &d), ("export", &vectorcraft_effects::bake_document(&d).unwrap())] {
            let r = Renderer::new().render(d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
            assert_eq!(r.pixel(24, 50), BLACK, "{what}, compound {compound}, own {own}: 6 pt outside the path");
            assert_eq!(r.pixel(19, 50), CLEAR, "{what}, compound {compound}, own {own}: past the scaled stroke");
        }
        // A view that shows only the part of the stroke past its own 8 pt still draws it.
        let r = Renderer::new().render(&d, 3, 10, Affine::translate((-22.0, -45.0)), &RenderOptions::default());
        assert_eq!(r.pixel(1, 5), BLACK, "compound {compound}, own {own}: a view of the scaled stroke's edge");
    }
}

#[test]
fn group_clip_is_the_union_of_its_members() {
    let mut d = Document::new(100.0, 100.0);
    // Opposite windings: a plain concatenation would cancel out where they overlap.
    let mut b = rect(Rect::new(40.0, 0.0, 100.0, 50.0));
    b.reverse();
    let members = vec![path(&mut d, rect(Rect::new(0.0, 0.0, 60.0, 50.0)), FillRule::NonZero), path(&mut d, b, FillRule::NonZero)];
    let g = Arc::new(Node::group(d.alloc_id(), members));
    let r = clipped(d, g);
    for x in [20, 50, 80] {
        assert_eq!(r.pixel(x, 25), BLACK, "x = {x}");
    }
    assert_eq!(r.pixel(50, 75), CLEAR);
}

#[test]
fn text_clips_by_its_glyph_outlines() {
    let mut d = Document::new(100.0, 100.0);
    let t = vectorcraft_doc::TextObject::point(Point::new(5.0, 80.0), "O", CharStyle { size: 90.0, ..CharStyle::default() });
    let text = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))));
    let b = text.geometric_bounds().unwrap();
    let r = clipped(d, text);
    let cy = ((b.y0 + b.y1) / 2.0) as u32;
    // Across the middle of the "O": clear, ring, the counter (clear), ring, clear.
    let row: Vec<bool> = (0..100).map(|x| r.pixel(x, cy)[3] > 128).collect();
    let runs = row.windows(2).filter(|w| w[0] != w[1]).count();
    assert_eq!(runs, 4, "two ring crossings with the counter between: {row:?}");
}

#[test]
fn a_clip_groups_own_fill_stays_under_the_strokes_of_its_clipping_type_in_perspective() {
    // A symbol of a clip group with a yellow fill of its own, clipped by type with a blue stroke,
    // alone or in a group that paints as the type does: drawn flat and through a projection that
    // moves nothing, the stroke covers the fill on both sides of the glyph edges.
    let (blue, yellow) = (Color::rgb(0.0, 0.0, 1.0), Color::rgb(1.0, 1.0, 0.0));
    for grouped in [false, true] {
        let drawn = [false, true].map(|perspective| {
            let mut d = Document::new(100.0, 100.0);
            let style = CharStyle { size: 90.0, fill: Paint::None, stroke: Paint::solid(blue), stroke_width: 6.0, ..CharStyle::default() };
            let t = vectorcraft_doc::TextObject::point(Point::new(5.0, 80.0), "O", style);
            let mut clip = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
            if grouped {
                clip = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
                clip.extras_mut().clip_pieces = true;
            }
            let block = path(&mut d, rect(Rect::new(0.0, 0.0, 100.0, 100.0)), FillRule::NonZero);
            let mut art = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), block], clip: true });
            art.appearance = Appearance::basic(Paint::solid(yellow), Paint::None, 0.0).into();
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Clip".into(), art: Arc::new(art) });
            let mut placed = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Clip".into(), xf: Affine::IDENTITY });
            if perspective {
                let mut plane = vectorcraft_doc::PerspectiveAttachment::new("right", 0.0);
                plane.projection = Some(craft_geom::Homography::from_affine(Affine::IDENTITY).to_array());
                placed.extras_mut().perspective = Some(Box::new(plane));
            }
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, placed).unwrap();
            Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default())
        });
        let [flat, projected] = &drawn;
        let (mut strokes, mut fills) = (0, 0);
        for (x, y) in (0..100).flat_map(|y| (0..100).map(move |x| (x, y))) {
            let (want, got) = (flat.pixel(x, y), projected.pixel(x, y));
            if want == [0, 0, 255, 255] {
                strokes += 1;
                assert!(got[0] < 40 && got[2] > 215, "the stroke at {x},{y} is {got:?}, grouped {grouped}");
            } else if want == [255, 255, 0, 255] {
                fills += 1;
                assert!(got[0] > 215 && got[2] < 40, "the fill at {x},{y} is {got:?}, grouped {grouped}");
            }
        }
        assert!(strokes > 0 && fills > 0, "{strokes} stroke and {fills} fill pixels, grouped {grouped}");
    }
}

#[test]
fn nothing_to_clip_by_hides_the_art() {
    let mut d = Document::new(100.0, 100.0);
    let empty = Arc::new(Node::group(d.alloc_id(), vec![]));
    let r = clipped(d, empty);
    assert_eq!(r.pixel(50, 50), CLEAR);
}

/// Pieces of a clipping path that have no region in common hide the art they clip. The canvas still
/// draws the Crop Marks of their group, around both pieces, without the pieces' strokes.
#[test]
fn crop_marks_of_clipping_pieces_without_a_region_are_drawn() {
    use vectorcraft_doc::marks::CROP_MARKS;
    for marked in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let square = |d: &mut Document, x: f64, stroke: Paint| {
            Arc::new(Node::path(d.alloc_id(), rect(Rect::new(x, 40.0, x + 20.0, 60.0)), Appearance::basic(Paint::None, stroke, 4.0)))
        };
        let pieces = vec![square(&mut d, 30.0, Paint::solid(Color::rgb(0.0, 1.0, 0.0))), square(&mut d, 55.0, Paint::None)];
        let mut clip = Node::group(d.alloc_id(), pieces);
        clip.extras_mut().clip_pieces = true;
        clip.extras_mut().clip_intersect = true;
        clip.appearance.effects.push(vectorcraft_doc::Effect { id: CROP_MARKS.into(), params: serde_json::json!({}), visible: marked });
        clip.set_clipping_path(true);
        let image = clipped(d, Arc::new(clip));
        let drawn = |keep: &dyn Fn(u32, u32) -> bool| {
            (0..100_u32).flat_map(|y| (0..100_u32).map(move |x| (x, y))).filter(|&(x, y)| keep(x, y) && image.pixel(x, y)[3] > 0).count()
        };
        let inside = |x: u32, y: u32| (28..75).contains(&x) && (38..62).contains(&y);
        assert_eq!(drawn(&inside), 0, "marked: {marked}: neither the art nor a stroke is drawn");
        assert_eq!(drawn(&|x, y| !inside(x, y)) > 0, marked, "marked: {marked}: the marks around the pieces");
    }
}

/// Crop Marks on the frame of area type draw around it though nothing paints the frame, behind type
/// that clips and behind type that does not, on the canvas and in the art an export writes. Geometry
/// effects on the type or its group move the marks with the frame, and the art bounds hold them.
/// The same frame with the effect hidden draws nothing.
#[test]
fn crop_marks_of_an_unpainted_type_frame_are_drawn_and_measured() {
    use vectorcraft_doc::marks::{CROP_MARKS, MarkStyle, TrimMarks};

    let frame = Rect::new(60.0, 60.0, 140.0, 140.0);
    let reach = TrimMarks::of(MarkStyle::Roman).reach();
    let effect = |id: &str, params, visible| vectorcraft_doc::Effect { id: id.into(), params, visible };
    for case in 0..10_u8 {
        // In the last two cases a Transform effect moves a group of the type, alone or with an Offset
        // Path of its own beside plain type.
        let (grouped, beside) = (case >= 8, case == 9);
        let (clips, marked, offset) = (case & 1 != 0 && !grouped, case & 2 != 0 || grouped, case & 4 != 0 || beside);
        let what = format!("clips: {clips}, marks: {marked}, offset: {offset}, group transform: {grouped}");
        let mut d = Document::new(200.0, 200.0);
        let style = CharStyle { fill: Paint::None, ..CharStyle::default() };
        let plain = vectorcraft_doc::TextObject::point(Point::new(90.0, 110.0), "H", style.clone());
        let mut t = vectorcraft_doc::TextObject::point(Point::new(0.0, 0.0), "H", style);
        t.kind = vectorcraft_doc::TextKind::Area { frame: rect(frame) };
        let mut look = Appearance::basic(Paint::None, Paint::None, 0.0);
        look.effects.push(effect(CROP_MARKS, serde_json::json!({}), marked));
        t.type_path_paint = Some(Box::new(look));
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        if offset {
            n.appearance.effects.push(effect("path.offsetPath", serde_json::json!({"offset": 0.1}), true));
        }
        if clips {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let art = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 200.0, 200.0)), look);
            n = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(n), Arc::new(art)], clip: true });
        } else if grouped {
            let mut members = vec![Arc::new(n)];
            if beside {
                members.push(Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(plain)))));
            }
            n = Node::group(d.alloc_id(), members);
            n.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 5}), true));
        }
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();

        let baked = vectorcraft_effects::bake_document(&d);
        assert!(baked.is_some() || !marked, "{what}: an export makes the marks art");
        for (output, d) in [("canvas", &d), ("export", baked.as_ref().unwrap_or(&d))] {
            let image = Renderer::new().render(d, 200, 200, Affine::IDENTITY, &RenderOptions::default());
            let inside = 58..142_u32;
            let outside = (0..200_u32).flat_map(|y| (0..200_u32).map(move |x| (x, y))).filter(|(x, y)| !inside.contains(x) || !inside.contains(y));
            let drawn = outside.filter(|&(x, y)| image.pixel(x, y)[3] > 0).count();
            assert_eq!(drawn > 0, marked, "{what}, {output}: {drawn} pixels drawn around the frame");
        }

        let page = Rect::new(0.0, 0.0, 200.0, 200.0);
        for bounds in [crate::encode::art_bounds_on(&d, page), Renderer::new().art_bounds_on(&d, page)] {
            if marked {
                let (b, want) = (bounds.expect("the marks have bounds"), frame.inflate(reach, reach));
                let want = if grouped { want + craft_geom::Vec2::new(5.0, 0.0) } else { want };
                let past = [(b.x0, want.x0), (b.y0, want.y0), (b.x1, want.x1), (b.y1, want.y1)].map(|(a, b)| (a - b).abs());
                assert!(past.into_iter().fold(0.0, f64::max) < 2.0, "{what}: {b:?}, want {want:?}");
            } else {
                assert!(bounds.is_none_or(|b| frame.inflate(1.0, 1.0).contains_rect(b)), "{what}: {bounds:?}");
            }
        }
    }
}

#[test]
fn the_clipping_paths_geometry_effects_shape_the_clip() {
    // A Transform effect moving the left half 50 pt right: the right half shows instead.
    let mut d = Document::new(100.0, 100.0);
    let mut clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    clip.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 50}), visible: true });
    let r = clipped(d, Arc::new(clip));
    assert_eq!(r.pixel(25, 50), CLEAR, "the clipping path's own place");
    assert_eq!(r.pixel(75, 50), BLACK, "where its effect moves it");
}

/// The canvas and the document an export writes, for a clip group whose clipping path has `look`
/// and a Transform effect that adds one copy of `square` `across` pt to the right.
fn copied_clip(square: Rect, across: f64, look: &Appearance, compound: bool, marked: bool) -> [(&'static str, Rendered); 2] {
    let mut d = Document::new(100.0, 100.0);
    let mut clip = Arc::unwrap_or_clone(path(&mut d, rect(square), FillRule::NonZero));
    if compound {
        clip = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(clip)], rule: FillRule::NonZero });
    }
    clip.set_clipping_path(marked);
    clip.appearance = look.clone().into();
    let params = serde_json::json!({"moveH": across, "copies": 1});
    clip.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let art = path(&mut d, rect(square), FillRule::NonZero);
    let g = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), art], clip: true });
    canvas_and_export(d, g)
}

/// `n` in `d` as the canvas draws it and as the document that an export writes draws.
fn canvas_and_export(mut d: Document, n: Node) -> [(&'static str, Rendered); 2] {
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let baked = vectorcraft_effects::bake_document(&d).unwrap();
    [("canvas", &d), ("export", &baked)].map(|(what, d)| (what, Renderer::new().render(d, 100, 100, Affine::IDENTITY, &RenderOptions::default())))
}

#[test]
fn a_clipping_paths_copies_each_fit_its_gradient_on_the_canvas_and_in_an_export() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    let ramp = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let look = Appearance::basic(ramp, Paint::None, 0.0);
    for (compound, marked) in [(true, false), (true, true), (false, false)] {
        for (what, r) in copied_clip(Rect::new(10.0, 30.0, 30.0, 50.0), 40.0, &look, compound, marked) {
            // The path is at x 10 to 30 and its copy at x 50 to 70.
            for left in [10, 50] {
                let ([r0, _, b0, a0], [r1, _, b1, a1]) = (r.pixel(left + 2, 40), r.pixel(left + 17, 40));
                let at = format!("{what}, compound {compound}, marked {marked}, square at {left}");
                assert_eq!([a0, a1], [255, 255], "{at}: painted");
                assert!(r0 > b0, "{at}: red on the left, got red {r0} blue {b0}");
                assert!(b1 > r1, "{at}: blue on the right, got red {r1} blue {b1}");
            }
            assert_eq!(r.pixel(40, 40), CLEAR, "{what}: between the copies");
        }
    }
}

/// An Outline Stroke effect without a width, on a clipping path or on its fill, outlines the path's
/// 16 pt stroke: the red fill covers that outline, 8 pt to either side of the square's edge.
#[test]
fn the_fill_of_a_clipping_path_covers_the_region_that_outline_stroke_gives() {
    let effect = vectorcraft_doc::Effect { id: "path.outlineStroke".into(), params: serde_json::json!({}), visible: true };
    let square = Rect::new(30.0, 30.0, 70.0, 70.0);
    for (compound, on_fill) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut d = Document::new(100.0, 100.0);
        let mut clip = Arc::unwrap_or_clone(path(&mut d, rect(square), FillRule::NonZero));
        if compound {
            clip = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(clip)], rule: FillRule::NonZero });
        }
        // The stroke is see-through, so it does not cover the fill.
        let mut look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::BLACK), 16.0);
        look.stroke_mut().unwrap().opacity = 0.0;
        if on_fill {
            look.items[0].effects_mut().push(effect.clone());
        } else {
            look.effects.push(effect.clone());
        }
        clip.appearance = look.into();
        let art = path(&mut d, rect(square), FillRule::NonZero);
        let g = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), art], clip: true });
        for (what, r) in canvas_and_export(d, g) {
            for x in [24, 30, 36] {
                assert_eq!(r.pixel(x, 50), [255, 0, 0, 255], "{what}, compound {compound}, on the fill {on_fill}, at {x}");
            }
            assert_eq!(r.pixel(18, 50), CLEAR, "{what}, compound {compound}, on the fill {on_fill}: past the outline");
        }
    }
}

#[test]
fn a_clipping_paths_overlapping_copies_both_paint_a_see_through_stroke() {
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 8.0);
    look.stroke_mut().unwrap().opacity = 0.5;
    for marked in [false, true] {
        for (what, r) in copied_clip(Rect::new(30.0, 30.0, 50.0, 70.0), 20.0, &look, true, marked) {
            // The path's right side and its copy's left side both run along x 50.
            let (once, twice) = (r.pixel(30, 50)[3], r.pixel(50, 50)[3]);
            assert!(once.abs_diff(128) <= 2, "{what}, marked {marked}: one stroke at half opacity, got {once}");
            assert!(twice.abs_diff(191) <= 2, "{what}, marked {marked}: two strokes at half opacity, got {twice}");
        }
    }
}

/// A knockout group of one clip group, whose clipping path has a half-opaque stroke that a Transform
/// effect copies 20 pt to the right. All of it is white, so that as an opacity mask it shows as much
/// of an object as it paints.
fn copied_stroke_in_a_knockout_group(d: &mut Document) -> Node {
    let square = Rect::new(30.0, 30.0, 50.0, 70.0);
    let member = path(d, rect(square), FillRule::NonZero);
    let mut clip = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![member], rule: FillRule::NonZero });
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::WHITE), 8.0);
    look.stroke_mut().unwrap().opacity = 0.5;
    clip.appearance = look.into();
    let params = serde_json::json!({"moveH": 20, "copies": 1});
    clip.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let art = Node::path(d.alloc_id(), rect(square), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
    let g = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
    let mut knockout = Node::group(d.alloc_id(), vec![Arc::new(g)]);
    knockout.knockout = vectorcraft_doc::Knockout::On;
    knockout
}

/// Asserts that the stroke of [`copied_stroke_in_a_knockout_group`] paints over the clipped art: its
/// left side covers x 26 to 34, and the art starts at x 30.
fn assert_stroke_over_the_art(what: &str, r: &Rendered) {
    assert!(r.pixel(32, 50)[3] >= 253, "{what}: the clipped art under the stroke");
    assert!(r.pixel(28, 50)[3].abs_diff(128) <= 2, "{what}: the stroke outside the art");
}

/// In a knockout group a clip group is one element, so the copies of its clipping path's see-through
/// stroke paint over the clipped art instead of erasing it.
#[test]
fn a_clipping_paths_copied_stroke_keeps_the_clipped_art_in_a_knockout_group() {
    let mut d = Document::new(100.0, 100.0);
    let knockout = copied_stroke_in_a_knockout_group(&mut d);
    for (what, r) in canvas_and_export(d, knockout) {
        assert_stroke_over_the_art(what, &r);
    }
}

/// The same in the art of a symbol, which an export places as art of its own.
#[test]
fn a_clipping_paths_copied_stroke_keeps_the_clipped_art_in_a_knockout_group_of_a_symbol() {
    let mut d = Document::new(100.0, 100.0);
    let art = Arc::new(copied_stroke_in_a_knockout_group(&mut d));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Copies".into(), art });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Copies".into(), xf: Affine::IDENTITY });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, instance).unwrap();
    let baked = vectorcraft_effects::bake_document_placing_symbols(&d, true, Default::default()).unwrap();
    let mut instances = 0;
    baked.layers[0].walk(&mut |n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
    assert_eq!(instances, 0, "the export places the art of the symbol");
    for (what, d) in [("canvas", &d), ("export", &baked)] {
        assert_stroke_over_the_art(what, &Renderer::new().render(d, 100, 100, Affine::IDENTITY, &RenderOptions::default()));
    }
}

/// The same in the tile of a pattern and in the art of an opacity mask, each on a square that covers
/// the canvas.
#[test]
fn a_clipping_paths_copied_stroke_keeps_the_clipped_art_in_a_knockout_group_of_a_pattern_and_a_mask() {
    let whole = Rect::new(0.0, 0.0, 100.0, 100.0);
    for used_as in ["pattern", "mask"] {
        let mut d = Document::new(100.0, 100.0);
        let art = copied_stroke_in_a_knockout_group(&mut d);
        let mut square = Node::path(d.alloc_id(), rect(whole), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        if used_as == "pattern" {
            let pattern = vectorcraft_doc::pattern::PatternDef::new("Copies", vec![Arc::new(art)]);
            d.patterns.push(vectorcraft_doc::pattern::PatternDef { tile: whole, ..pattern });
            square.appearance.set_fill(Paint::Pattern { pattern: "Copies".into(), xf: Affine::IDENTITY });
        } else {
            square.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        }
        let l = d.layers[0].id;
        d.insert(Some(l), 0, square).unwrap();
        let layers = vectorcraft_effects::WrittenLayers { masks: true, tiles: true, ..Default::default() };
        let baked = vectorcraft_effects::bake_document_placing_symbols(&d, true, layers).unwrap();
        // The clipping path's copies are separate art only in the baked tile or mask.
        let is_baked = if used_as == "pattern" { baked.patterns != d.patterns } else { baked.layers != d.layers };
        assert!(is_baked, "{used_as}: the export bakes the art");
        for (what, d) in [("canvas", &d), ("export", &baked)] {
            let r = Renderer::new().render(d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
            assert_stroke_over_the_art(&format!("{used_as}, {what}"), &r);
        }
    }
}

#[test]
fn a_view_of_only_the_moved_clip_draws_the_clipped_art() {
    // The clipping path covers x 0 to 50 and its Transform effect moves it to x 50 to 100; the
    // view shows x 60 to 100, past the clipping path's own shape.
    let mut d = Document::new(100.0, 100.0);
    let mut clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    clip.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 50}), visible: true });
    let art = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let members = vec![Arc::new(clip), Arc::new(art)];
    let g = Node::new(d.alloc_id(), NodeKind::Group { children: members.clone(), clip: true });
    // The same in a sublayer that clips by its first object.
    let mut sublayer = (*d.layers[0]).clone();
    sublayer.id = d.alloc_id();
    if let NodeKind::Layer { children, clip, .. } = &mut sublayer.kind {
        (*children, *clip) = (members, true);
    }
    for clipping in [g, sublayer] {
        let mut d = d.clone();
        let l = d.layers[0].id;
        d.insert(Some(l), 0, clipping).unwrap();
        let r = Renderer::new().render(&d, 40, 100, Affine::translate((-60.0, 0.0)), &RenderOptions::default());
        assert_eq!(r.pixel(20, 50), BLACK, "x 80, inside the moved clip");
    }
}

#[test]
fn a_view_of_only_the_moved_clip_draws_a_clip_group_with_its_own_appearance() {
    // As above, with the Transform effect on the clipping path itself or on its fill, and the clip
    // group with an effect of its own: a Drop Shadow, or a Transform that moves nothing.
    let moved = || vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 50}), visible: true };
    let shadow = vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 0, "y": 6, "blur": 0, "opacity": 100}),
        visible: true,
    };
    let still = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveV": 0}), visible: true };
    for on_fill in [false, true] {
        for own in [shadow.clone(), still.clone()] {
            let mut d = Document::new(100.0, 100.0);
            let mut clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
            match clip.appearance.items.iter_mut().find_map(|i| match i {
                vectorcraft_doc::AppearanceItem::Fill(f) if on_fill => Some(f),
                _ => None,
            }) {
                Some(f) => f.effects.push(moved()),
                None => clip.appearance.effects.push(moved()),
            }
            let art =
                Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let mut g = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
            g.appearance.effects.push(own.clone());
            let l = d.layers[0].id;
            d.insert(Some(l), 0, g).unwrap();
            let what = format!("effect on the fill: {on_fill}, group effect {}", own.id);
            let whole = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
            assert_eq!(whole.pixel(80, 50), BLACK, "the whole canvas ({what})");
            let r = Renderer::new().render(&d, 40, 100, Affine::translate((-60.0, 0.0)), &RenderOptions::default());
            assert_eq!(r.pixel(20, 50), BLACK, "x 80, inside the moved clip ({what})");
        }
    }
}

#[test]
fn a_pathfinder_outline_reaches_past_a_fill_only_rectangle_on_every_side() {
    let mut d = Document::new(100.0, 100.0);
    let rectangle =
        Node::path(d.alloc_id(), rect(Rect::new(20.0, 20.0, 80.0, 80.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let geometry = rectangle.geometric_bounds().unwrap();
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(rectangle)]);
    group.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.outline".into(), params: serde_json::json!({}), visible: true });
    let painted = crate::painted_bounds(&d, &group);
    assert!(
        painted.is_some_and(|b| b.x0 < geometry.x0 && b.y0 < geometry.y0 && b.x1 > geometry.x1 && b.y1 > geometry.y1),
        "Outline's stroke is centered on the filled rectangle's edge and reaches past its geometric bounds on every side: {painted:?}, {geometry:?}"
    );
}

#[test]
fn a_view_of_only_the_art_a_clip_hides_draws_a_pathfinder_result_made_from_it() {
    // A group whose Add effect unites a clip group: the clipping path covers x 0 to 50 and the art
    // it clips x 0 to 100. Add takes every member, the hidden art included, so the result covers
    // x 0 to 100. The view shows x 60 to 100, only the art the clip hides.
    let shadow = vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 0, "y": 6, "blur": 0, "opacity": 100}),
        visible: true,
    };
    for outer in [None, Some(shadow)] {
        let mut d = Document::new(100.0, 100.0);
        let clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        let art = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
        let mut united = Node::group(d.alloc_id(), vec![Arc::new(clipped)]);
        united.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
        // The same inside a group with a Drop Shadow, which is measured by its evaluated members.
        let top = match &outer {
            Some(e) => {
                let mut g = Node::group(d.alloc_id(), vec![Arc::new(united)]);
                g.appearance.effects.push(e.clone());
                g
            }
            None => united,
        };
        let l = d.layers[0].id;
        d.insert(Some(l), 0, top).unwrap();
        let what = if outer.is_some() { "in a group with a Drop Shadow" } else { "on its own" };
        let whole = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
        assert_eq!(whole.pixel(80, 50), BLACK, "the whole canvas draws the result over the hidden art ({what})");
        let r = Renderer::new().render(&d, 40, 100, Affine::translate((-60.0, 0.0)), &RenderOptions::default());
        assert_eq!(r.pixel(20, 50), BLACK, "x 80, where only the result over the hidden art shows ({what})");
        let top = d.layers[0].children().unwrap()[0].clone();
        let symbols = d.symbol_boxes();
        let reaches = |b: Option<Rect>| b.is_some_and(|b| b.x1 >= 100.0);
        assert!(reaches(painted_bounds(&d, &top)), "the painted bounds take in the result ({what}): {:?}", painted_bounds(&d, &top));
        assert!(reaches(effect_bounds(&symbols, &top)), "the effect bounds take in the result ({what}): {:?}", effect_bounds(&symbols, &top));
        let layer = d.layers[0].clone();
        assert!(reaches(Renderer::new().effect_bounds(&symbols, &layer)), "a renderer's effect bounds take in the result ({what})");
    }
}

/// A group whose Trim effect takes a clip group: the clipping path covers x 0 to 50 and the art it
/// clips x 0 to 100. Trim takes what the clip shows, so the canvas, the bounds and an export's bounds
/// leave out the hidden art.
#[test]
fn a_trim_result_and_its_bounds_leave_out_the_art_a_nested_clip_hides() {
    let mut d = Document::new(100.0, 100.0);
    let mut trimmed = add_over_clip(&mut d, 100.0);
    trimmed.appearance.effects[0].id = "pathfinder.trim".into();
    let l = d.layers[0].id;
    d.insert(Some(l), 0, trimmed).unwrap();
    let whole = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!((whole.pixel(25, 50), whole.pixel(80, 50)), (BLACK, CLEAR));
    let top = d.layers[0].children().unwrap()[0].clone();
    let symbols = d.symbol_boxes();
    for (what, bounds) in [
        ("effect bounds", effect_bounds(&symbols, &top)),
        ("drawn bounds", crate::bounds::drawn_bounds(&d, &top)),
        ("export bounds", crate::encode::drawn_bounds(&symbols, &top)),
        ("export art bounds", crate::encode::art_bounds(&d)),
    ] {
        assert!(bounds.is_some_and(|b| b.x0 < 1.0 && b.x1 > 49.0 && b.x1 < 60.0), "{what}: {bounds:?}");
    }
}

/// A group whose Add effect unites a clip group: the clipping path covers x 0 to 50 and the black
/// art it clips x 0 to `width`, so the result covers x 0 to `width`.
fn add_over_clip(d: &mut Document, width: f64) -> Node {
    let clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    let art = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, width, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
    let mut united = Node::group(d.alloc_id(), vec![Arc::new(clipped)]);
    united.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    united
}

/// A group whose Add effect takes `far` whole out of a clip group that shows x 0 to 50 of it, so only the
/// result reaches `far`.
fn added_past_a_clip(d: &mut Document, far: Arc<Node>) -> Arc<Node> {
    let clip = path(d, rect(Rect::new(0.0, 0.0, 50.0, 100.0)), FillRule::NonZero);
    let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![clip, far], clip: true });
    let mut added = Node::group(d.alloc_id(), vec![Arc::new(clipped)]);
    added.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    Arc::new(added)
}

#[test]
fn a_flat_layer_uses_painted_pathfinder_bounds_after_becoming_mixed() {
    let mut doc = Document::new(420.0, 100.0);
    let layer = doc.layers[0].id;
    let paths: Vec<_> = (0..2_050)
        .map(|i| {
            let x = if i == 0 { 10.0 } else { 310.0 + f64::from(i % 16) * 4.0 };
            let path = rect(Rect::new(x, 20.0, x + 5.0, 25.0));
            let appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Arc::new(Node::path(doc.alloc_id(), path, appearance))
        })
        .collect();
    doc.children_mut(Some(layer)).unwrap().extend(paths);
    let options = RenderOptions::default();
    let mut renderer = Renderer::new();
    renderer.render(&doc, 40, 100, Affine::IDENTITY, &options);
    assert!(renderer.flat_layer_bounds.as_ref().is_some_and(|entry| entry.children.is_some()));

    let result = add_over_clip(&mut doc, 100.0);
    doc.insert(Some(layer), 0, result).unwrap();
    let pan = Affine::translate((-60.0, 0.0));
    let updated = renderer.render(&doc, 40, 100, pan, &options);
    let fresh = Renderer::new().render(&doc, 40, 100, pan, &options);
    assert_eq!(updated.pixel(20, 50), BLACK, "only the result beyond the clip is in view");
    assert!(updated.pixels == fresh.pixels);
    assert!(renderer.flat_layer_bounds.as_ref().is_some_and(|entry| entry.children.is_none()));
}

#[test]
fn rasterize_and_export_bounds_take_in_a_pathfinder_result_past_a_clip() {
    let reaches = |b: Option<Rect>| b.is_some_and(|b| b.x1 >= 100.0);
    let mut d = Document::new(100.0, 100.0);
    let united = add_over_clip(&mut d, 100.0);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, united).unwrap();
    let top = d.layers[0].children().unwrap()[0].clone();
    let symbols = d.symbol_boxes();
    let drawn = crate::bounds::drawn_bounds(&d, &top);
    assert!(reaches(drawn), "Rasterize's bounds take in the result over the hidden art: {drawn:?}");
    let exported = crate::encode::drawn_bounds(&symbols, &top);
    assert!(reaches(exported), "an export's bounds of the group take in the result: {exported:?}");
    let art = crate::encode::art_bounds(&d);
    assert!(reaches(art), "an export's art bounds take in the result: {art:?}");

    // The same Add effect on a layer that holds the clip group.
    let mut d = Document::new(100.0, 100.0);
    let NodeKind::Group { children, .. } = add_over_clip(&mut d, 100.0).kind else { panic!("a group") };
    let l = d.layers[0].id;
    d.insert(Some(l), 0, Arc::unwrap_or_clone(children[0].clone())).unwrap();
    Arc::make_mut(&mut d.layers[0]).appearance.effects.push(vectorcraft_doc::Effect {
        id: "pathfinder.add".into(),
        params: serde_json::json!({}),
        visible: true,
    });
    let whole = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(whole.pixel(80, 50), BLACK, "the layer's result draws over the hidden art");
    let art = crate::encode::art_bounds(&d);
    assert!(reaches(art), "an export's art bounds take in the layer's result: {art:?}");
    let on = Renderer::new().art_bounds_on(&d, Rect::new(0.0, 0.0, 100.0, 100.0));
    assert!(reaches(on), "the art bounds on an artboard take in the layer's result: {on:?}");
}

#[test]
fn rasterize_and_export_bounds_take_in_a_pathfinder_result_past_a_symbols_clip() {
    let mut d = Document::new(100.0, 100.0);
    let art = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let right = art.geometric_bounds().unwrap().x1;
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Wide".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Wide".into(), xf: Affine::IDENTITY });
    let clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(instance)], clip: true });
    let mut united = Node::group(d.alloc_id(), vec![Arc::new(clipped)]);
    united.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, united).unwrap();
    let whole = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(whole.pixel(80, 50), BLACK, "the result draws the symbol art past the clip");
    let top = &d.layers[0].children().unwrap()[0];
    let symbols = d.symbol_boxes();
    let reaches = |b: Option<Rect>| b.is_some_and(|b| b.x1 >= right);
    let drawn = crate::bounds::drawn_bounds(&d, top);
    assert!(reaches(drawn), "Rasterize's bounds reach the symbol art's right edge: {drawn:?}");
    let exported = crate::encode::drawn_bounds(&symbols, top);
    assert!(reaches(exported), "export bounds reach the symbol art's right edge: {exported:?}");
    let effects = effect_bounds(&symbols, top);
    assert!(reaches(effects), "effect bounds reach the symbol art's right edge: {effects:?}");

    for invalidate in [false, true] {
        let mut renderer = Renderer::new();
        let revisions = || (vectorcraft_doc::placed_document::reads_revision(), vectorcraft_text::layout_inputs(), crate::effects::plugin_revision());
        let before = revisions();
        let first = renderer.art_bounds_on(&d, Rect::new(60.0, 0.0, 90.0, 100.0));
        assert!(reaches(first), "artboard bounds reach the symbol art's right edge: {first:?}");
        let evaluated = renderer.live.evaluated;
        assert!(evaluated > 0, "the first artboard evaluates the Pathfinder group");
        if invalidate {
            let file = vectorcraft_doc::PlacedDocument {
                link: Default::default(),
                key: "bounds-reuse-revision".into(),
                bounding: false,
                page_box: Default::default(),
                width: 1.0,
                height: 1.0,
                xf: Affine::IDENTITY,
                placement: Default::default(),
            };
            let doc = Document::new(1.0, 1.0);
            let art = Node::group(vectorcraft_doc::NodeId(0), vec![]);
            vectorcraft_doc::placed_document::prime(&file, Arc::new(vec![]), (doc, art, Rect::new(0.0, 0.0, 1.0, 1.0)));
        }
        let second = renderer.art_bounds_on(&d, Rect::new(70.0, 0.0, 100.0, 100.0));
        assert!(reaches(second), "another artboard measures the same result: {second:?}");
        if before == revisions() {
            assert_eq!(renderer.live.evaluated, evaluated, "another artboard reuses the Pathfinder result");
        }
        if invalidate {
            assert!(renderer.live.evaluated > evaluated, "a changed placed-read revision reevaluates the symbol-dependent result");
        }
    }
}

#[test]
fn export_bounds_of_a_pathfinder_group_leave_out_hidden_members() {
    let mut d = Document::new(100.0, 100.0);
    let mut united = add_over_clip(&mut d, 100.0);
    let visible = united.children().unwrap()[0].children().unwrap()[1].clone();
    let mut hidden =
        Node::path(d.alloc_id(), rect(Rect::new(500.0, 0.0, 600.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    hidden.visible = false;
    let NodeKind::Group { children, .. } = &mut united.kind else { panic!("a group") };
    *children = vec![visible, Arc::new(hidden)];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, united).unwrap();
    let top = &d.layers[0].children().unwrap()[0];
    let exported = crate::encode::drawn_bounds(&d.symbol_boxes(), top);
    assert!(exported.is_some_and(|b| b.x1 <= 100.0), "the group's export bounds leave out the distant hidden rectangle: {exported:?}");
    let art = crate::encode::art_bounds(&d);
    assert!(art.is_some_and(|b| b.x1 <= 100.0), "the document's export bounds leave out the distant hidden rectangle: {art:?}");
}

#[test]
fn artboard_bounds_test_a_pathfinder_layers_members_and_result_pieces_separately() {
    let mut d = Document::new(600.0, 100.0);
    let l = d.layers[0].id;
    for (i, x) in [0.0, 500.0].into_iter().enumerate() {
        let r = Node::path(d.alloc_id(), rect(Rect::new(x, 0.0, x + 50.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(l), i, r).unwrap();
    }
    // Divide leaves the two rectangles as two pieces.
    Arc::make_mut(&mut d.layers[0]).appearance.effects.push(vectorcraft_doc::Effect {
        id: "pathfinder.divide".into(),
        params: serde_json::json!({}),
        visible: true,
    });
    let mut renderer = Renderer::new();
    let gap = renderer.art_bounds_on(&d, Rect::new(200.0, 0.0, 300.0, 100.0));
    assert!(gap.is_none(), "an artboard in the gap between the layer's members has no art bounds: {gap:?}");
    let first = renderer.art_bounds_on(&d, Rect::new(0.0, 0.0, 50.0, 100.0));
    assert!(first.is_some_and(|b| b.x1 <= 100.0), "an artboard over the first rectangle leaves out the distant second rectangle: {first:?}");
}

#[test]
fn artboard_bounds_test_a_transformed_pathfinder_layers_members_and_result_pieces_separately() {
    let mut d = Document::new(600.0, 100.0);
    let l = d.layers[0].id;
    for (i, (x0, x1)) in [(0.0, 50.0), (500.0, 600.0)].into_iter().enumerate() {
        let r = Node::path(d.alloc_id(), rect(Rect::new(x0, 0.0, x1, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(l), i, r).unwrap();
    }
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 30}),
        visible: true,
    });
    let mut renderer = Renderer::new();
    let gap = renderer.art_bounds_on(&d, Rect::new(200.0, 0.0, 300.0, 100.0));
    assert!(gap.is_none(), "an artboard in the gap between the layer's pieces has no art bounds: {gap:?}");
    let first = renderer.art_bounds_on(&d, Rect::new(0.0, 0.0, 50.0, 100.0));
    assert!(first.is_some_and(|b| b.x1 <= 100.0), "an artboard over the first rectangle leaves out the distant second rectangle: {first:?}");
    let below = renderer.art_bounds_on(&d, Rect::new(0.0, 110.0, 50.0, 200.0));
    assert!(
        below.is_some_and(|b| b.x1 <= 100.0 && (b.y1 - 130.0).abs() < 1e-6),
        "an artboard over only the moved part of the first piece takes in that piece where the layer draws it: {below:?}"
    );
}

#[test]
fn artboard_bounds_test_a_copied_pathfinder_layers_members_and_result_pieces_separately() {
    let mut d = Document::new(600.0, 300.0);
    let l = d.layers[0].id;
    for (i, (x0, x1)) in [(0.0, 50.0), (500.0, 600.0)].into_iter().enumerate() {
        let r = Node::path(d.alloc_id(), rect(Rect::new(x0, 0.0, x1, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(l), i, r).unwrap();
    }
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 200, "copies": 1}),
        visible: true,
    });
    let gap_rect = Rect::new(200.0, 0.0, 300.0, 300.0);
    let copy_rect = Rect::new(0.0, 200.0, 50.0, 300.0);
    let gap = crate::encode::art_bounds_on(&d, gap_rect);
    assert!(gap.is_none(), "an artboard between the original and copied pieces has no art bounds: {gap:?}");
    let first_copy = crate::encode::art_bounds_on(&d, copy_rect);
    assert!(
        first_copy.is_some_and(|b| b.x1 <= 100.0 && b.y0 >= 200.0),
        "an artboard over the first rectangle's copy takes in only that copy: {first_copy:?}"
    );
    let mut renderer = Renderer::new();
    let gap = renderer.art_bounds_on(&d, gap_rect);
    assert!(gap.is_none(), "the renderer finds no art bounds between the original and copied pieces: {gap:?}");
    let first_copy = renderer.art_bounds_on(&d, copy_rect);
    assert!(first_copy.is_some_and(|b| b.x1 <= 100.0 && b.y0 >= 200.0), "the renderer takes in only the first rectangle's copy: {first_copy:?}");
}

/// The copies of a Pathfinder layer that each carry its shadow are tested piece by piece, as copies
/// without a shadow are.
#[test]
fn artboard_bounds_test_the_pieces_of_copies_that_carry_a_layers_shadow_separately() {
    let mut d = Document::new(600.0, 300.0);
    let l = d.layers[0].id;
    for (i, (x0, x1)) in [(0.0, 50.0), (500.0, 600.0)].into_iter().enumerate() {
        let r = Node::path(d.alloc_id(), rect(Rect::new(x0, 0.0, x1, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(l), i, r).unwrap();
    }
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    Arc::make_mut(&mut d.layers[0]).appearance.effects.extend([
        effect("pathfinder.divide", serde_json::json!({})),
        effect("stylize.dropShadow", serde_json::json!({"x": 20, "y": 0, "blur": 0})),
        effect("distort.transform", serde_json::json!({"moveV": 200, "copies": 1})),
    ]);
    let mut renderer = Renderer::new();
    let gap_rect = Rect::new(200.0, 0.0, 300.0, 300.0);
    let copy_rect = Rect::new(0.0, 200.0, 50.0, 300.0);
    for on in [crate::encode::art_bounds_on(&d, gap_rect), renderer.art_bounds_on(&d, gap_rect)] {
        assert!(on.is_none(), "an artboard between the original and copied pieces has no art bounds: {on:?}");
    }
    for on in [crate::encode::art_bounds_on(&d, copy_rect), renderer.art_bounds_on(&d, copy_rect)] {
        assert!(on.is_some_and(|b| b.x1 <= 100.0 && b.y0 >= 199.9), "only the first rectangle's copy: {on:?}");
    }
}

/// The shadow that each copy of a member's own Transform effect carries is measured, as a member's
/// shadow is, when the copies of its layer carry the layer's shadow too: a rectangle 0..50 across
/// has its shadow 40 pt to its right, up to 90.
#[test]
fn artboard_bounds_take_in_a_members_copied_shadow_when_its_layers_copies_carry_one() {
    let mut d = Document::new(600.0, 600.0);
    let l = d.layers[0].id;
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let mut r = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    r.appearance.effects.extend([
        effect("stylize.dropShadow", serde_json::json!({"x": 40, "y": 0, "blur": 0})),
        effect("distort.transform", serde_json::json!({"moveV": 120, "copies": 1})),
    ]);
    d.insert(Some(l), 0, r).unwrap();
    // Trap keeps the path.
    Arc::make_mut(&mut d.layers[0]).appearance.effects.extend([
        effect("pathfinder.trap", serde_json::json!({})),
        effect("stylize.dropShadow", serde_json::json!({"x": 5, "y": 0, "blur": 0})),
        effect("distort.transform", serde_json::json!({"moveV": 300, "copies": 1})),
    ]);
    let board = Rect::new(0.0, 0.0, 200.0, 600.0);
    for on in [crate::encode::art_bounds_on(&d, board), Renderer::new().art_bounds_on(&d, board)] {
        assert!(on.is_some_and(|b| b.x1 >= 88.0), "the member's shadow is measured: {on:?}");
    }
}

/// The copies of a sublayer that each carry its shadow are measured with that shadow: the artwork
/// bounds of a rectangle 0..50 across reach 70, where its shadow 20 pt to the right ends.
#[test]
fn artboard_bounds_take_in_the_shadow_that_each_copy_of_a_pathfinder_sublayer_carries() {
    let mut d = Document::new(600.0, 320.0);
    let l = d.layers[0].id;
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let mut sublayer = Node::layer(d.alloc_id(), "Sublayer", vectorcraft_doc::LayerColor::Preset(1));
    let sub = sublayer.id;
    sublayer.appearance.effects.extend([
        effect("pathfinder.divide", serde_json::json!({})),
        effect("stylize.dropShadow", serde_json::json!({"x": 20, "y": 0, "blur": 0})),
        effect("distort.transform", serde_json::json!({"moveV": 200, "copies": 1})),
    ]);
    d.insert(Some(l), 0, sublayer).unwrap();
    let r = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    d.insert(Some(sub), 0, r).unwrap();
    // Trap keeps the sublayer, and the outer Transform moves its evaluated copies.
    Arc::make_mut(&mut d.layers[0])
        .appearance
        .effects
        .extend([effect("pathfinder.trap", serde_json::json!({})), effect("distort.transform", serde_json::json!({"moveV": 10}))]);
    let mut renderer = Renderer::new();
    // Over the original, then over the copy only.
    for board in [Rect::new(0.0, 0.0, 200.0, 150.0), Rect::new(0.0, 205.0, 200.0, 320.0)] {
        for on in [crate::encode::art_bounds_on(&d, board), renderer.art_bounds_on(&d, board)] {
            let on = on.expect("the board holds a copy");
            assert!((on.x1 - 70.0).abs() < 1.5, "the shadow's right edge over {board:?}: {on:?}");
        }
    }
}

#[test]
fn artboard_bounds_test_a_copied_pathfinder_sublayers_members_and_result_pieces_separately() {
    let mut d = Document::new(600.0, 320.0);
    let l = d.layers[0].id;
    let mut sublayer = Node::layer(d.alloc_id(), "Sublayer", vectorcraft_doc::LayerColor::Preset(1));
    let sub = sublayer.id;
    sublayer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
    sublayer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 200, "copies": 1}),
        visible: true,
    });
    d.insert(Some(l), 0, sublayer).unwrap();
    for (i, (x0, x1)) in [(0.0, 50.0), (500.0, 600.0)].into_iter().enumerate() {
        let r = Node::path(d.alloc_id(), rect(Rect::new(x0, 0.0, x1, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(sub), i, r).unwrap();
    }
    let layer = Arc::make_mut(&mut d.layers[0]);
    // Trap keeps the sublayer, and the outer Transform moves its evaluated placement groups.
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 10}),
        visible: true,
    });
    let gap_rect = Rect::new(200.0, 0.0, 300.0, 320.0);
    let copy_rect = Rect::new(0.0, 210.0, 50.0, 310.0);
    let only_first_copy = |b: Rect| b.x0 >= copy_rect.x0 && b.x1 <= copy_rect.x1 && b.y0 >= copy_rect.y0 && b.y1 <= copy_rect.y1;
    let gap = crate::encode::art_bounds_on(&d, gap_rect);
    assert!(gap.is_none(), "an artboard between the sublayer's original and copied pieces has no art bounds: {gap:?}");
    let first_copy = crate::encode::art_bounds_on(&d, copy_rect);
    assert!(first_copy.is_some_and(only_first_copy), "an artboard over the first rectangle's copy takes in only that copy: {first_copy:?}");
    let mut renderer = Renderer::new();
    let gap = renderer.art_bounds_on(&d, gap_rect);
    assert!(gap.is_none(), "the renderer finds no art bounds between the sublayer's original and copied pieces: {gap:?}");
    let first_copy = renderer.art_bounds_on(&d, copy_rect);
    assert!(first_copy.is_some_and(only_first_copy), "the renderer takes in only the first rectangle's copy: {first_copy:?}");
}

#[test]
fn artboard_bounds_leave_out_unpainted_divide_pieces_in_a_moved_evaluated_sublayer() {
    let mut d = Document::new(400.0, 300.0);
    let NodeKind::Group { children, .. } = add_over_clip(&mut d, 50.0).kind else { panic!("a group") };
    // Beside the clip group, which would hide it.
    let unpainted = path(&mut d, rect(Rect::new(300.0, 0.0, 350.0, 100.0)), FillRule::NonZero);
    let mut sublayer = Node::layer(d.alloc_id(), "Sublayer", vectorcraft_doc::LayerColor::Preset(1));
    let sub = sublayer.id;
    *sublayer.children_mut().unwrap() = vec![children[0].clone(), unpainted];
    sublayer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, sublayer).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    // Trap retains the sublayer, and Transform moves its evaluated Divide pieces.
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 200}),
        visible: true,
    });
    let art = crate::effects::evaluate_container(Some(&d), &d.layers[0]).unwrap();
    let evaluated = art.children().unwrap().iter().find(|c| c.id == sub).unwrap();
    assert!(matches!(evaluated.kind, NodeKind::Layer { template: false, clip: false, .. }) && evaluated.visible);
    assert!(!crate::effects::has_pathfinder(evaluated), "the retained sublayer's Divide is already evaluated");
    let empty_rect = Rect::new(280.0, 200.0, 380.0, 300.0);
    let inside_board = |b: Rect| b.x0 >= empty_rect.x0 && b.x1 <= empty_rect.x1 && b.y0 >= empty_rect.y0 && b.y1 <= empty_rect.y1;
    assert!(
        evaluated.children().unwrap().iter().any(|c| !crate::bounds::result_piece_paints(c) && c.geometric_bounds().is_some_and(inside_board)),
        "the evaluated sublayer retains an unpainted piece inside the moved artboard"
    );
    let on = crate::encode::art_bounds_on(&d, empty_rect);
    assert!(on.is_none(), "an artboard over only the sublayer's moved unpainted Divide piece has no art bounds: {on:?}");
    let on = Renderer::new().art_bounds_on(&d, empty_rect);
    assert!(on.is_none(), "the renderer leaves out the sublayer's moved unpainted Divide piece: {on:?}");
}

#[test]
fn artboard_bounds_leave_out_unpainted_divide_pieces_in_a_moved_evaluated_group() {
    let mut d = Document::new(400.0, 300.0);
    let NodeKind::Group { children, .. } = add_over_clip(&mut d, 50.0).kind else { panic!("a group") };
    // Beside the clip group, which would hide it.
    let unpainted = path(&mut d, rect(Rect::new(300.0, 0.0, 350.0, 100.0)), FillRule::NonZero);
    let mut group = Node::group(d.alloc_id(), vec![children[0].clone(), unpainted]);
    let g = group.id;
    group.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    // Trap retains the group, and Transform moves its evaluated Divide pieces.
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 200}),
        visible: true,
    });
    let art = crate::effects::evaluate_container(Some(&d), &d.layers[0]).unwrap();
    let evaluated = art.children().unwrap().iter().find(|c| c.id == g).unwrap();
    assert!(matches!(evaluated.kind, NodeKind::Group { clip: false, .. }) && evaluated.visible);
    assert_ne!(evaluated.id, art.id, "the retained group is an authored object");
    assert!(!crate::effects::has_pathfinder(evaluated), "the retained group's Divide is already evaluated");
    assert!(!crate::fx::has_object_fx(evaluated), "the retained group has no remaining object effects");
    let empty_rect = Rect::new(280.0, 200.0, 380.0, 300.0);
    let inside_board = |b: Rect| b.x0 >= empty_rect.x0 && b.x1 <= empty_rect.x1 && b.y0 >= empty_rect.y0 && b.y1 <= empty_rect.y1;
    assert!(
        evaluated.children().unwrap().iter().any(|c| !crate::bounds::result_piece_paints(c) && c.geometric_bounds().is_some_and(inside_board)),
        "the evaluated group retains an unpainted piece inside the moved artboard"
    );
    let on = crate::encode::art_bounds_on(&d, empty_rect);
    assert!(on.is_none(), "an artboard over only the group's moved unpainted Divide piece has no art bounds: {on:?}");
    let mut renderer = Renderer::new();
    let on = renderer.art_bounds_on(&d, empty_rect);
    assert!(on.is_none(), "the renderer leaves out the group's moved unpainted Divide piece: {on:?}");
    let painted_rect = Rect::new(0.0, 200.0, 50.0, 300.0);
    let excludes_unpainted = |b: Rect| b.x1 < empty_rect.x0 && b.y0 >= painted_rect.y0 - 1e-6 && b.y1 > painted_rect.y0;
    let on = crate::encode::art_bounds_on(&d, painted_rect);
    assert!(on.is_some_and(excludes_unpainted), "the painted group's bounds leave out its distant unpainted piece: {on:?}");
    let on = renderer.art_bounds_on(&d, painted_rect);
    assert!(on.is_some_and(excludes_unpainted), "the renderer keeps only the painted group's bounds: {on:?}");
}

#[test]
fn artboard_bounds_include_a_moved_retained_sublayers_own_fill() {
    let mut d = Document::new(400.0, 300.0);
    let mut sublayer = Node::layer(d.alloc_id(), "Sublayer", vectorcraft_doc::LayerColor::Preset(1));
    sublayer.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK))));
    let unpainted = path(&mut d, rect(Rect::new(20.0, 0.0, 70.0, 100.0)), FillRule::NonZero);
    sublayer.children_mut().unwrap().push(unpainted);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, sublayer).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 200}),
        visible: true,
    });
    let board = Rect::new(20.0, 200.0, 70.0, 300.0);
    let covers_moved_path = |b: Rect| b.x0 <= board.x0 && b.x1 >= board.x1 && b.y0 <= board.y0 && b.y1 >= board.y1;
    let on = crate::encode::art_bounds_on(&d, board);
    assert!(on.is_some_and(covers_moved_path), "the sublayer's own fill gives the moved path art bounds: {on:?}");
    let on = Renderer::new().art_bounds_on(&d, board);
    assert!(on.is_some_and(covers_moved_path), "the renderer includes the moved path painted by the sublayer's own fill: {on:?}");
}

#[test]
fn artboard_bounds_include_a_moved_retained_sublayers_own_stroke() {
    let mut d = Document::new(400.0, 400.0);
    let mut sublayer = Node::layer(d.alloc_id(), "Sublayer", vectorcraft_doc::LayerColor::Preset(1));
    *sublayer.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 40.0);
    let unpainted = path(&mut d, rect(Rect::new(20.0, 0.0, 70.0, 100.0)), FillRule::NonZero);
    sublayer.children_mut().unwrap().push(unpainted);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, sublayer).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 200}),
        visible: true,
    });
    let mut renderer = Renderer::new();
    for (board, painted) in
        [(Rect::new(75.0, 220.0, 85.0, 280.0), true), (Rect::new(95.0, 220.0, 105.0, 280.0), false), (Rect::new(75.0, 20.0, 85.0, 80.0), false)]
    {
        let image = renderer.render(&d, 400, 400, Affine::IDENTITY, &RenderOptions::default());
        assert_eq!(image.pixel(board.center().x as u32, board.center().y as u32)[3] > 0, painted);
        let on = crate::encode::art_bounds_on(&d, board);
        assert_eq!(on.is_some(), painted, "the moved sublayer's own stroke determines overlap: {board:?}: {on:?}");
        assert_eq!(renderer.art_bounds_on(&d, board), on, "repeated measurements keep the stroke bounds");
    }
}

#[test]
fn artboard_bounds_leave_a_transformed_pathfinder_layers_gap_empty_with_a_color_adjustment() {
    let mut d = Document::new(600.0, 100.0);
    let l = d.layers[0].id;
    for (i, (x0, x1)) in [(0.0, 50.0), (500.0, 600.0)].into_iter().enumerate() {
        let r = Node::path(d.alloc_id(), rect(Rect::new(x0, 0.0, x1, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(l), i, r).unwrap();
    }
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 30}),
        visible: true,
    });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "adjust.brightnessContrast".into(),
        params: serde_json::json!({"brightness": 50, "contrast": 0}),
        visible: true,
    });
    let board = Rect::new(200.0, 0.0, 300.0, 100.0);
    let gap = crate::encode::art_bounds_on(&d, board);
    assert!(gap.is_none(), "the color adjustment leaves the gap between the layer's pieces empty: {gap:?}");
    let gap = Renderer::new().art_bounds_on(&d, board);
    assert!(gap.is_none(), "the renderer also leaves the gap between the layer's pieces empty: {gap:?}");
}

#[test]
fn artboard_bounds_reuse_a_transformed_pathfinder_layers_pieces() {
    let mut d = Document::new(600.0, 100.0);
    let l = d.layers[0].id;
    for (i, (x0, x1)) in [(0.0, 50.0), (500.0, 600.0)].into_iter().enumerate() {
        let r = Node::path(d.alloc_id(), rect(Rect::new(x0, 0.0, x1, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(l), i, r).unwrap();
    }
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 30}),
        visible: true,
    });
    let first_board = Rect::new(0.0, 110.0, 50.0, 200.0);
    let second_board = Rect::new(500.0, 110.0, 600.0, 200.0);
    let mut renderer = Renderer::new();
    let revisions = || (vectorcraft_doc::placed_document::reads_revision(), vectorcraft_text::layout_inputs(), crate::effects::plugin_revision());
    let before = revisions();
    let first = renderer.art_bounds_on(&d, first_board);
    assert_eq!(first, crate::encode::art_bounds_on(&d, first_board));
    assert!(first.is_some_and(|b| b.x1 <= 100.0), "the first artboard measures only the nearby piece: {first:?}");
    let key = Arc::as_ptr(&d.layers[0]) as usize;
    assert_eq!(renderer.pass_pieces.len(), 1, "the first artboard keeps the layer's painted object bounds");
    let (held, pieces, _) = renderer.pass_pieces.get(&key).unwrap();
    assert!(Arc::ptr_eq(held, &d.layers[0]), "the cache keeps the layer held in the document");
    let pieces = pieces.clone();
    let second = renderer.art_bounds_on(&d, second_board);
    let after = revisions();
    assert_eq!(second, crate::encode::art_bounds_on(&d, second_board));
    assert!(second.is_some_and(|b| b.x0 >= 500.0), "the second artboard measures only its nearby piece: {second:?}");
    if before == after {
        assert_eq!(renderer.pass_pieces.len(), 1, "both artboards share one entry for the layer");
        assert!(Arc::ptr_eq(&pieces, &renderer.pass_pieces.get(&key).unwrap().1), "the second artboard reuses the kept bounds");
    }
    renderer.let_go_of_measured();
    assert!(renderer.pass_pieces.is_empty(), "the painted object bounds are released with the measurement pass");
}

#[test]
fn artboard_bounds_measure_a_pathfinder_layers_result_after_its_transform() {
    let mut d = Document::new(100.0, 100.0);
    let NodeKind::Group { children, .. } = add_over_clip(&mut d, 100.0).kind else { panic!("a group") };
    let l = d.layers[0].id;
    d.insert(Some(l), 0, Arc::unwrap_or_clone(children[0].clone())).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 300}),
        visible: true,
    });
    let mut renderer = Renderer::new();
    let unmoved = renderer.art_bounds_on(&d, Rect::new(60.0, 0.0, 100.0, 100.0));
    assert!(unmoved.is_none(), "an artboard over the unmoved Pathfinder piece has no art bounds after the layer moves down: {unmoved:?}");
    let moved = renderer.art_bounds_on(&d, Rect::new(0.0, 300.0, 100.0, 400.0));
    assert!(moved.is_some_and(|b| b.y0 >= 300.0 - 1e-6), "an artboard where the layer draws its result takes in that result: {moved:?}");
}

#[test]
fn export_and_artboard_bounds_leave_out_unpainted_divide_pieces_past_a_clip() {
    let mut d = Document::new(400.0, 100.0);
    let NodeKind::Group { children, .. } = add_over_clip(&mut d, 50.0).kind else { panic!("a group") };
    let mut clipped = Arc::unwrap_or_clone(children[0].clone());
    let unpainted = path(&mut d, rect(Rect::new(300.0, 0.0, 350.0, 100.0)), FillRule::NonZero);
    clipped.children_mut().unwrap().push(unpainted);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, clipped).unwrap();
    Arc::make_mut(&mut d.layers[0]).appearance.effects.push(vectorcraft_doc::Effect {
        id: "pathfinder.divide".into(),
        params: serde_json::json!({}),
        visible: true,
    });
    let on = Renderer::new().art_bounds_on(&d, Rect::new(280.0, 0.0, 380.0, 100.0));
    assert!(on.is_none(), "an artboard over only an unpainted Divide piece has no art bounds: {on:?}");
    let art = crate::encode::art_bounds(&d);
    assert!(art.is_some_and(|b| b.x1 <= 100.0), "export bounds leave out the distant unpainted Divide piece: {art:?}");
    let drawn = crate::bounds::drawn_bounds(&d, &d.layers[0]);
    assert!(drawn.is_some_and(|b| b.x1 <= 100.0), "Rasterize's bounds leave out the distant unpainted Divide piece: {drawn:?}");
}

#[test]
fn effect_bounds_leave_out_unpainted_divide_pieces_past_a_clip() {
    for group in [true, false] {
        let mut d = Document::new(400.0, 100.0);
        let NodeKind::Group { children, .. } = add_over_clip(&mut d, 50.0).kind else { panic!("a group") };
        let clipped = children[0].clone();
        let far = path(&mut d, rect(Rect::new(300.0, 0.0, 350.0, 100.0)), FillRule::NonZero);
        let unpainted = added_past_a_clip(&mut d, far);
        let l = d.layers[0].id;
        let id = if group {
            let container = Node::group(d.alloc_id(), vec![unpainted, clipped]);
            let id = container.id;
            d.insert(Some(l), 0, container).unwrap();
            id
        } else {
            d.insert(Some(l), 0, Arc::unwrap_or_clone(clipped)).unwrap();
            d.insert(Some(l), 0, Arc::unwrap_or_clone(unpainted)).unwrap();
            l
        };
        d.node_mut(id).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
            id: "pathfinder.divide".into(),
            params: serde_json::json!({}),
            visible: true,
        });
        let top = if group { d.layers[0].children().unwrap()[0].clone() } else { d.layers[0].clone() };
        let items = crate::bounds::container_result_members(&d, &top).unwrap();
        assert!(
            crate::bounds::container_result_pieces(&top, &items)
                .any(|c| !crate::bounds::result_piece_paints(c) && c.geometric_bounds().is_some_and(|b| b.x0 >= 300.0)),
            "Divide keeps the distant unpainted piece"
        );
        let symbols = d.symbol_boxes();
        let effects = crate::effect_bounds(&symbols, &top);
        assert!(effects.is_some_and(|b| b.x1 <= 100.0), "effect bounds leave out the distant unpainted Divide piece: {effects:?}");
        let kept = Renderer::new().effect_bounds(&symbols, &top);
        assert!(kept.is_some_and(|b| b.x1 <= 100.0), "a renderer's effect bounds leave out the distant unpainted Divide piece: {kept:?}");
    }
}

#[test]
fn export_bounds_through_a_shadow_leave_out_unpainted_divide_pieces() {
    for group in [true, false] {
        for (painted, wrapped, moved, copies) in [
            (false, false, false, 0),
            (true, false, false, 0),
            (false, true, false, 0),
            (true, true, false, 0),
            (false, false, true, 0),
            (true, false, true, 0),
            (false, true, true, 0),
            (true, true, true, 0),
            (false, false, true, 1),
            (true, false, true, 1),
            (false, true, true, 1),
            (true, true, true, 1),
        ] {
            let mut d = Document::new(400.0, 200.0);
            let NodeKind::Group { children, .. } = add_over_clip(&mut d, 50.0).kind else { panic!("a group") };
            let far = Node::path(
                d.alloc_id(),
                rect(Rect::new(300.0, 0.0, 350.0, 100.0)),
                Appearance::basic(if painted { Paint::solid(Color::BLACK) } else { Paint::None }, Paint::None, 0.0),
            );
            let members = vec![added_past_a_clip(&mut d, Arc::new(far)), children[0].clone()];
            let mut divided = if group {
                Node::group(d.alloc_id(), members)
            } else {
                let mut layer = Node::layer(d.alloc_id(), "Clipped", vectorcraft_doc::LayerColor::Preset(1));
                *layer.children_mut().unwrap() = members;
                layer
            };
            divided.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
            let mut outer = if wrapped { Node::group(d.alloc_id(), vec![Arc::new(divided)]) } else { divided };
            outer.appearance.effects.push(vectorcraft_doc::Effect {
                id: "stylize.dropShadow".into(),
                params: serde_json::json!({"x": 0, "y": 6, "blur": 0, "opacity": 100}),
                visible: true,
            });
            if moved {
                outer.appearance.effects.push(vectorcraft_doc::Effect {
                    id: "distort.transform".into(),
                    params: serde_json::json!({"moveV": 20, "copies": copies}),
                    visible: true,
                });
            }
            let l = d.layers[0].id;
            d.insert(Some(l), 0, outer).unwrap();
            let top = &d.layers[0].children().unwrap()[0];
            let symbols = d.symbol_boxes();
            let effects = crate::effect_bounds(&symbols, top).unwrap();
            assert_eq!(
                effects.x1 >= 350.0,
                painted,
                "the shadow measures only painted Divide pieces: wrapped {wrapped}, moved {moved}, copies {copies}: {effects:?}"
            );
            let mut renderer = Renderer::new();
            let _ = renderer.render(&d, 400, 200, Affine::IDENTITY, &RenderOptions::default());
            assert_eq!(renderer.effect_bounds(&symbols, top), Some(effects), "cached viewport bounds do not replace effect bounds");
            let rasterized = crate::drawn_bounds(&d, top).unwrap();
            assert_eq!(rasterized.x1 >= 350.0, painted, "Rasterize excludes blank evaluated geometry: {rasterized:?}");
            let exported = crate::encode::art_bounds(&d).unwrap();
            assert_eq!(exported.x1 >= 350.0, painted, "export excludes blank result geometry: {exported:?}");
            assert!(crate::painted_bounds(&d, top).is_some_and(|b| b.x1 >= 350.0), "viewport bounds retain unpainted result geometry");
        }
    }
}

#[test]
fn output_bounds_exclude_hidden_retained_result_members() {
    retained_result_output_bounds(true, false);
}

#[test]
fn output_bounds_exclude_retained_result_path_guides() {
    retained_result_output_bounds(false, false);
}

#[test]
fn output_bounds_exclude_retained_result_template_layers() {
    retained_result_output_bounds(false, true);
}

fn retained_result_output_bounds(hidden: bool, template: bool) {
    // A clipping layer clips the members Trap keeps, and draws those kept past the budget of Add without its clip.
    for (undrawn, clipping, trap) in
        [(false, false, true), (true, false, true), (false, true, true), (true, true, true), (false, true, false), (true, true, false)]
    {
        let mut d = Document::new(400.0, 150.0);
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let near = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), black.clone());
        let mut far = Node::path(d.alloc_id(), rect(Rect::new(300.0, 0.0, 350.0, 100.0)), black);
        if template {
            let mut layer = Node::layer(d.alloc_id(), "Retained", vectorcraft_doc::LayerColor::Preset(1));
            layer.children_mut().unwrap().push(Arc::new(far));
            if let NodeKind::Layer { template, .. } = &mut layer.kind {
                *template = undrawn;
            }
            far = layer;
        } else {
            far.visible = !(hidden && undrawn);
            if let NodeKind::Path { guide, .. } = &mut far.kind {
                *guide = !hidden && undrawn;
            }
        }
        let mut outer = if clipping {
            let mask = path(&mut d, rect(Rect::new(0.0, 0.0, 50.0, 100.0)), FillRule::NonZero);
            let mut layer = Node::layer(d.alloc_id(), "Clipped", vectorcraft_doc::LayerColor::Preset(1));
            *layer.children_mut().unwrap() = vec![mask, Arc::new(near), Arc::new(far)];
            layer.set_clips(true);
            layer
        } else {
            Node::group(d.alloc_id(), vec![Arc::new(near), Arc::new(far)])
        };
        if trap {
            outer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
        } else {
            add_past_its_budget(&mut outer);
        }
        if clipping {
            outer = Node::group(d.alloc_id(), vec![Arc::new(outer)]);
        }
        outer.appearance.effects.push(vectorcraft_doc::Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({"x": 0, "y": 6, "blur": 0, "opacity": 100}),
            visible: true,
        });
        let l = d.layers[0].id;
        d.insert(Some(l), 0, outer).unwrap();
        let top = &d.layers[0].children().unwrap()[0];
        let symbols = d.symbol_boxes();
        let mut renderer = Renderer::new();
        let image = renderer.render(&d, 400, 150, Affine::IDENTITY, &RenderOptions { skip_templates: true, ..Default::default() });
        let far_paints = !undrawn && !(clipping && trap);
        assert_eq!(image.pixel(25, 50), BLACK, "the near member still paints");
        assert_eq!(image.pixel(325, 50)[3] > 0, far_paints, "only the visible printing member paints in output");
        for bounds in
            [crate::effect_bounds(&symbols, top), renderer.effect_bounds(&symbols, top), crate::drawn_bounds(&d, top), crate::encode::art_bounds(&d)]
        {
            assert_eq!(bounds.is_some_and(|b| b.x1 >= 350.0), far_paints, "only a painted result extends output bounds: {bounds:?}");
            assert!(bounds.is_some_and(|b| b.x0 <= 0.0 && b.x1 >= 50.0), "the near member keeps its output bounds");
        }
    }
}

#[test]
fn output_bounds_preserve_the_geometry_a_retained_operations_own_fill_paints() {
    for layer in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let area = Rect::new(40.0, 40.0, 80.0, 80.0);
        let source = path(&mut d, rect(area), FillRule::NonZero);
        let mut retained =
            if layer { Node::layer(d.alloc_id(), "Retained", vectorcraft_doc::LayerColor::Preset(1)) } else { Node::group(d.alloc_id(), vec![]) };
        retained.children_mut().unwrap().push(source);
        *retained.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        retained.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
        let mut outer = Node::group(d.alloc_id(), vec![Arc::new(retained)]);
        outer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
        outer.appearance.effects.push(vectorcraft_doc::Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({"x": 0, "y": 6, "blur": 0, "opacity": 100}),
            visible: true,
        });
        let l = d.layers[0].id;
        d.insert(Some(l), 0, outer).unwrap();
        let top = &d.layers[0].children().unwrap()[0];
        let symbols = d.symbol_boxes();
        let mut renderer = Renderer::new();
        let image = renderer.render(&d, 200, 200, Affine::IDENTITY, &RenderOptions::default());
        assert_eq!(image.pixel(60, 60), BLACK, "the retained operation's own fill paints its source geometry");
        for bounds in
            [crate::effect_bounds(&symbols, top), renderer.effect_bounds(&symbols, top), crate::drawn_bounds(&d, top), crate::encode::art_bounds(&d)]
        {
            assert!(bounds.is_some_and(|b| b.union(area) == b), "measurement preserves the geometry the retained fill needs: {bounds:?}");
        }
    }
}

#[test]
fn rasterize_white_background_keeps_unpainted_source_geometry() {
    for layer in [false, true] {
        for (compound, nested, evaluated) in
            [(false, false, false), (true, false, false), (false, true, false), (true, true, false), (false, true, true), (true, true, true)]
        {
            let mut d = Document::new(200.0, 100.0);
            let mut near =
                Node::path(d.alloc_id(), rect(Rect::new(10.0, 10.0, 40.0, 60.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            if nested {
                near = Node::group(d.alloc_id(), vec![Arc::new(near)]);
                near.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
            }
            let far = path(&mut d, rect(Rect::new(140.0, 10.0, 170.0, 60.0)), FillRule::NonZero);
            let far =
                if compound { Arc::new(Node::new(d.alloc_id(), NodeKind::Compound { children: vec![far], rule: FillRule::NonZero })) } else { far };
            let mut container =
                if layer { Node::layer(d.alloc_id(), "Source", vectorcraft_doc::LayerColor::Preset(1)) } else { Node::group(d.alloc_id(), vec![]) };
            *container.children_mut().unwrap() = vec![Arc::new(near), far];
            if evaluated {
                container.appearance.effects.push(vectorcraft_doc::Effect {
                    id: "distort.transform".into(),
                    params: serde_json::json!({"moveV": 5}),
                    visible: true,
                });
            }
            let source = crate::drawn_bounds(&d, &container).unwrap();
            assert!(source.x1 >= 170.0, "source bounds include the unrelated unpainted member: {source:?}");
            let effects = crate::effect_bounds(&d.symbol_boxes(), &container);
            assert!(effects.is_some_and(|b| b.x1 >= 170.0), "effect bounds include unrelated source geometry: {effects:?}");
            assert_eq!(
                Renderer::new().effect_bounds(&d.symbol_boxes(), &Arc::new(container.clone())),
                effects,
                "cached and standalone measurements agree"
            );
            container.appearance.effects.push(vectorcraft_doc::Effect {
                id: "rasterize".into(),
                params: serde_json::json!({"background": "white"}),
                visible: true,
            });
            let l = d.layers[0].id;
            d.insert(Some(l), 0, container).unwrap();
            let top = &d.layers[0].children().unwrap()[0];
            assert_eq!(crate::drawn_bounds(&d, top), Some(source), "Rasterize keeps the source rectangle, including blank geometry");
            let image =
                Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() });
            assert_eq!(image.pixel(20, 30), BLACK, "Rasterize keeps the painted member");
            assert_eq!(image.pixel(150, 30), [255; 4], "Rasterize paints white over the distant unpainted member's region");
            assert_eq!(image.pixel(185, 30), CLEAR, "Rasterize leaves pixels beyond the source rectangle clear");
        }
    }
}

#[test]
fn nested_rasterize_result_keeps_the_geometry_its_white_image_needs() {
    for layer in [false, true] {
        for operation in ["pathfinder.trap", "pathfinder.divide"] {
            for (copies, rasterized) in [(0, true), (1, true), (0, false), (1, false)] {
                let mut d = Document::new(240.0, 140.0);
                let near = Node::path(
                    d.alloc_id(),
                    rect(Rect::new(10.0, 10.0, 40.0, 60.0)),
                    Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
                );
                let far = path(&mut d, rect(Rect::new(140.0, 10.0, 170.0, 60.0)), FillRule::NonZero);
                let mut inner = if layer {
                    Node::layer(d.alloc_id(), "Rasterized result", vectorcraft_doc::LayerColor::Preset(1))
                } else {
                    Node::group(d.alloc_id(), vec![])
                };
                *inner.children_mut().unwrap() = vec![Arc::new(near), far];
                inner.appearance.effects.push(vectorcraft_doc::Effect { id: operation.into(), params: serde_json::json!({}), visible: true });
                inner.appearance.effects.push(vectorcraft_doc::Effect {
                    id: "rasterize".into(),
                    params: serde_json::json!({"background": "white"}),
                    visible: rasterized,
                });
                let mut outer = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
                outer.appearance.effects.push(vectorcraft_doc::Effect {
                    id: "distort.transform".into(),
                    params: serde_json::json!({"moveV": 20, "copies": copies}),
                    visible: true,
                });
                let l = d.layers[0].id;
                d.insert(Some(l), 0, outer).unwrap();
                let top = &d.layers[0].children().unwrap()[0];
                let mut renderer = Renderer::new();
                let image =
                    renderer.render(&d, 240, 140, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() });
                // Below the original image: with copies, only the moved placement can paint here.
                assert_eq!(image.pixel(20, 70), BLACK, "the moved image keeps its painted member");
                assert_eq!(
                    image.pixel(150, 70),
                    if rasterized { [255; 4] } else { CLEAR },
                    "only the visible Rasterize paints the blank region white"
                );
                assert_eq!(image.pixel(190, 70), CLEAR, "pixels beyond the nested image stay clear");
                for bounds in [
                    crate::drawn_bounds(&d, top),
                    crate::effect_bounds(&d.symbol_boxes(), top),
                    Renderer::new().effect_bounds(&d.symbol_boxes(), top),
                    renderer.effect_bounds(&d.symbol_boxes(), top),
                    crate::encode::art_bounds(&d),
                    Renderer::new().art_bounds_on(&d, Rect::new(145.0, 65.0, 160.0, 75.0)),
                ] {
                    assert_eq!(
                        bounds.is_some_and(|b| b.contains((150.0, 70.0))),
                        rasterized,
                        "only the visible Rasterize needs blank geometry: layer {layer}, {operation}, copies {copies}: {bounds:?}",
                    );
                }
            }
        }
    }
}

#[test]
fn shadow_source_geometry_keeps_cached_and_standalone_bounds_aligned() {
    for layer in [false, true] {
        for (wrapped, nested) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut d = Document::new(200.0, 100.0);
            let mut near =
                Node::path(d.alloc_id(), rect(Rect::new(10.0, 10.0, 40.0, 60.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            if nested {
                near = Node::group(d.alloc_id(), vec![Arc::new(near)]);
                near.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
            }
            let far = path(&mut d, rect(Rect::new(140.0, 10.0, 170.0, 60.0)), FillRule::NonZero);
            let mut container =
                if layer { Node::layer(d.alloc_id(), "Source", vectorcraft_doc::LayerColor::Preset(1)) } else { Node::group(d.alloc_id(), vec![]) };
            *container.children_mut().unwrap() = vec![Arc::new(near), far];
            container.appearance.effects.push(vectorcraft_doc::Effect {
                id: "stylize.dropShadow".into(),
                params: serde_json::json!({"x": 0, "y": 6, "blur": 0, "opacity": 100}),
                visible: true,
            });
            let top = if wrapped { Node::group(d.alloc_id(), vec![Arc::new(container)]) } else { container };
            let l = d.layers[0].id;
            d.insert(Some(l), 0, top).unwrap();
            let top = &d.layers[0].children().unwrap()[0];
            let symbols = d.symbol_boxes();
            let expected = crate::painted_bounds(&d, top);
            assert!(expected.is_some_and(|b| b.x1 >= 170.0), "ordinary viewport bounds retain source geometry");
            let mut renderer = Renderer::new();
            assert_eq!(renderer.effect_bounds(&symbols, top), expected, "fresh cached measurement keeps source geometry");
            assert_eq!(crate::effect_bounds(&symbols, top), expected, "standalone measurement preserves unrelated source geometry");
            let image = renderer.render(&d, 200, 100, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() });
            assert_eq!(renderer.effect_bounds(&symbols, top), expected, "drawing does not change the measurement");
            assert_eq!(image.pixel(150, 30), CLEAR, "the unpainted member itself stays clear");
        }
    }
}

#[test]
fn output_bounds_keep_zero_width_strokes_with_item_effects() {
    for compound in [false, true] {
        for retained in [false, true] {
            let mut d = Document::new(200.0, 200.0);
            let child = path(&mut d, rect(Rect::new(0.0, 0.0, 80.0, 80.0)), FillRule::NonZero);
            let mut art = if compound {
                Node::new(d.alloc_id(), NodeKind::Compound { children: vec![child], rule: FillRule::NonZero })
            } else {
                Arc::unwrap_or_clone(child)
            };
            // Room around the empty stroke silhouette makes its white Rasterize image visible.
            *art.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
            art.appearance.stroke_mut().unwrap().effects.push(vectorcraft_doc::Effect {
                id: "rasterize".into(),
                params: serde_json::json!({"background": "white", "addAround": 60}),
                visible: true,
            });
            let l = d.layers[0].id;
            if retained {
                // Past its budget Add keeps the member unchanged, even outside the layer's clipping region.
                let clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
                d.insert(Some(l), 0, clip).unwrap();
                d.insert(Some(l), 1, art).unwrap();
                let layer = Arc::make_mut(&mut d.layers[0]);
                layer.set_clips(true);
                add_past_its_budget(layer);
            } else {
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(art)]);
                group.appearance.effects.push(vectorcraft_doc::Effect {
                    id: "stylize.dropShadow".into(),
                    params: serde_json::json!({"x": 0, "y": 6, "blur": 0, "opacity": 100}),
                    visible: true,
                });
                d.insert(Some(l), 0, group).unwrap();
            }
            let top = &d.layers[0];
            let symbols = d.symbol_boxes();
            let mut renderer = Renderer::new();
            let image = renderer.render(&d, 200, 200, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() });
            assert!(
                drawn_pixels(&image, 20..100, 20..100) > 0,
                "the zero-width stroke's item effect paints: compound {compound}, retained {retained}"
            );
            // This view contains only the item's white image, to the left of its source path.
            let narrow = Renderer::new().render(
                &d,
                30,
                40,
                Affine::translate((50.0, -20.0)),
                &RenderOptions { background: None, artboards: false, ..Default::default() },
            );
            assert!(drawn_pixels(&narrow, 0..30, 0..40) > 0, "culling includes the item effect beyond a zero-width source stroke");
            let columns = drawn_columns(&image).unwrap();
            for bounds in [
                crate::effect_bounds(&symbols, top),
                renderer.effect_bounds(&symbols, top),
                crate::drawn_bounds(&d, top),
                crate::encode::art_bounds(&d),
                crate::encode::art_bounds_on(&d, Rect::new(20.0, 20.0, 100.0, 100.0)),
                renderer.art_bounds_on(&d, Rect::new(20.0, 20.0, 100.0, 100.0)),
            ] {
                assert!(bounds.is_some_and(|b| b.x0 <= -50.0 && b.x1 >= -20.0), "output bounds reach the image left of the source path: {bounds:?}");
                assert!(bounds.is_some_and(|b| b.x0 <= columns.0 && b.x1 >= columns.1), "output bounds cover the visible image columns");
                assert!(
                    bounds.is_some_and(|b| b.x1 >= 80.0 && b.y1 >= 80.0),
                    "output bounds include the item's painted image: compound {compound}, retained {retained}: {bounds:?}"
                );
            }
        }
    }
}

#[test]
fn output_filter_skips_item_effects_that_cannot_run() {
    for compound in [false, true] {
        for effect in ["rasterize", "distort.transform"] {
            for (visible_item, painted, visible_effect) in [(true, true, true), (false, true, true), (true, false, true), (true, true, false)] {
                let mut d = Document::new(100.0, 100.0);
                let child = path(&mut d, rect(Rect::new(0.0, 0.0, 80.0, 80.0)), FillRule::NonZero);
                let mut art = if compound {
                    Node::new(d.alloc_id(), NodeKind::Compound { children: vec![child], rule: FillRule::NonZero })
                } else {
                    Arc::unwrap_or_clone(child)
                };
                // Room around the empty stroke silhouette makes its white Rasterize image visible.
                *art.appearance = Appearance::basic(Paint::None, if painted { Paint::solid(Color::BLACK) } else { Paint::None }, 0.0);
                let stroke = art.appearance.stroke_mut().unwrap();
                stroke.visible = visible_item;
                stroke.effects.push(vectorcraft_doc::Effect {
                    id: effect.into(),
                    params: serde_json::json!({"background": "white", "addAround": 60}),
                    visible: visible_effect,
                });
                let expected = visible_item && painted && visible_effect && effect == "rasterize";
                assert_eq!(crate::bounds::result_piece_paints(&art), expected, "only runnable item effects preserve a zero-width stroke");
                let l = d.layers[0].id;
                d.insert(Some(l), 0, art).unwrap();
                let image = Renderer::new().render(
                    &d,
                    100,
                    100,
                    Affine::IDENTITY,
                    &RenderOptions { background: None, artboards: false, ..Default::default() },
                );
                assert_eq!(drawn_pixels(&image, 10..90, 10..90) > 0, expected, "the output filter follows item effect visibility and paint");
            }
        }
    }
}

#[test]
fn empty_pathfinder_containers_with_a_shadow_have_no_output_bounds() {
    let mut d = Document::new(100.0, 100.0);
    let mut empty = Node::group(d.alloc_id(), vec![]);
    empty.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
    empty.appearance.effects.push(vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 0, "y": 6, "blur": 0, "opacity": 100}),
        visible: true,
    });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, empty).unwrap();
    let top = &d.layers[0].children().unwrap()[0];
    let symbols = d.symbol_boxes();
    assert!(crate::effect_bounds(&symbols, top).is_none(), "an empty evaluated result has no effect bounds");
    assert!(Renderer::new().effect_bounds(&symbols, top).is_none(), "an empty result has no cached effect bounds");
    assert!(crate::encode::art_bounds(&d).is_none(), "an empty result has no export bounds");
    assert!(crate::drawn_bounds(&d, top).is_none(), "an empty result has no Rasterize bounds");
}

#[test]
fn clipping_pathfinder_fit_tests_disjoint_mask_contours() {
    for (compound, evaluated) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut d = Document::new(400.0, 100.0);
        let mut data = rect(Rect::new(0.0, 0.0, 50.0, 100.0));
        data.subpaths.extend(rect(Rect::new(300.0, 0.0, 350.0, 100.0)).subpaths);
        let mask = path(&mut d, data, FillRule::NonZero);
        let mask = if compound {
            Node::new(d.alloc_id(), NodeKind::Compound { children: vec![mask], rule: FillRule::NonZero })
        } else {
            Arc::unwrap_or_clone(mask)
        };
        let l = d.layers[0].id;
        let mut mask = mask;
        if evaluated {
            mask.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({}), visible: true });
        }
        d.insert(Some(l), 0, mask).unwrap();
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.set_clips(true);
        layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.intersect".into(), params: serde_json::json!({}), visible: true });
        for (x, present) in [(10.0, true), (150.0, false), (310.0, true), (370.0, false)] {
            let board = Rect::new(x, 10.0, x + 20.0, 90.0);
            let bounds = crate::encode::art_bounds_on(&d, board);
            assert_eq!(bounds.is_some(), present, "only actual mask contours give Fit bounds: {bounds:?}");
            assert_eq!(Renderer::new().art_bounds_on(&d, board), bounds);
        }
    }
}

#[test]
fn geometry_only_effects_of_retained_members_do_not_paint() {
    for compound in [false, true] {
        for painted in [false, true] {
            let mut d = Document::new(700.0, 100.0);
            let clip = path(&mut d, rect(Rect::new(0.0, 0.0, 50.0, 100.0)), FillRule::NonZero);
            let member = path(&mut d, rect(Rect::new(500.0, 0.0, 600.0, 100.0)), FillRule::NonZero);
            let mut far = if compound {
                Node::new(d.alloc_id(), NodeKind::Compound { children: vec![member], rule: FillRule::NonZero })
            } else {
                Arc::unwrap_or_clone(member)
            };
            if painted {
                *far.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            }
            far.appearance.effects.push(vectorcraft_doc::Effect {
                id: "distort.transform".into(),
                params: serde_json::json!({"moveH": 20}),
                visible: true,
            });
            let l = d.layers[0].id;
            d.insert(Some(l), 0, Arc::unwrap_or_clone(clip)).unwrap();
            d.insert(Some(l), 1, far).unwrap();
            let layer = Arc::make_mut(&mut d.layers[0]);
            layer.set_clips(true);
            add_past_its_budget(layer);
            let layer = &d.layers[0];
            let symbols = d.symbol_boxes();
            for bounds in [
                crate::effect_bounds(&symbols, layer),
                Renderer::new().effect_bounds(&symbols, layer),
                crate::drawn_bounds(&d, layer),
                crate::encode::art_bounds(&d),
            ] {
                assert_eq!(bounds.is_some_and(|b| b.x1 >= 600.0), painted, "geometry alone adds no output: {bounds:?}");
            }
            let board = Rect::new(530.0, 10.0, 590.0, 90.0);
            assert_eq!(crate::encode::art_bounds_on(&d, board).is_some(), painted);
            assert_eq!(Renderer::new().art_bounds_on(&d, board).is_some(), painted);
            assert!(crate::painted_bounds(&d, layer).is_some_and(|b| b.x1 >= 600.0), "viewport keeps geometry");
        }
    }
}

#[test]
fn same_container_rasterize_keeps_blank_trap_members() {
    for layer in [false, true] {
        for rasterized in [false, true] {
            let mut d = Document::new(200.0, 100.0);
            let near =
                Node::path(d.alloc_id(), rect(Rect::new(10.0, 10.0, 40.0, 60.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let far = path(&mut d, rect(Rect::new(140.0, 10.0, 170.0, 60.0)), FillRule::NonZero);
            let mut top =
                if layer { Node::layer(d.alloc_id(), "Source", vectorcraft_doc::LayerColor::Preset(1)) } else { Node::group(d.alloc_id(), vec![]) };
            *top.children_mut().unwrap() = vec![Arc::new(near), far];
            top.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
            top.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({}), visible: true });
            top.appearance.effects.push(vectorcraft_doc::Effect {
                id: "rasterize".into(),
                params: serde_json::json!({"background": "white"}),
                visible: rasterized,
            });
            let l = d.layers[0].id;
            d.insert(Some(l), 0, top).unwrap();
            let top = &d.layers[0].children().unwrap()[0];
            for bounds in [
                crate::drawn_bounds(&d, top),
                crate::effect_bounds(&d.symbol_boxes(), top),
                Renderer::new().effect_bounds(&d.symbol_boxes(), top),
                crate::encode::art_bounds(&d),
            ] {
                assert_eq!(bounds.is_some_and(|b| b.x1 >= 170.0), rasterized, "only Rasterize preserves blank source bounds: {bounds:?}");
            }
            let image =
                Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() });
            assert_eq!(image.pixel(150, 30), if rasterized { [255; 4] } else { CLEAR }, "white source image covers the blank member");
            assert_eq!(image.pixel(20, 30), BLACK);
            assert_eq!(image.pixel(185, 30), CLEAR);
        }
    }
}

#[test]
fn external_output_bounds_handle_missing_and_cyclic_symbols() {
    for cycle in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Missing".into(), xf: Affine::IDENTITY });
        if cycle {
            let mut art = Node::group(d.alloc_id(), vec![Arc::new(instance.clone())]);
            art.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Missing".into(), art: Arc::new(art) });
        }
        let l = d.layers[0].id;
        d.insert(Some(l), 0, instance).unwrap();
        let top = &d.layers[0].children().unwrap()[0];
        let symbols = d.symbol_boxes();
        let expected = crate::effect_bounds(&symbols, top);
        assert!(expected.is_some_and(|b| b.area().is_finite()), "unavailable art keeps finite fallback bounds");
        assert_eq!(Renderer::new().effect_bounds(&symbols, top), expected, "unavailable art has the same fallback in both entry points");
        for budget in [0, 1] {
            let bounds = crate::fx::effect_cull_bounds_with_budget(&symbols, top, budget).unwrap();
            assert!(bounds.area().is_finite(), "unavailable source art keeps finite bounds when work runs out");
            assert!(bounds.union(expected.unwrap()) == bounds, "fallback contains the unavailable source's original frame");
        }
    }
}

#[test]
fn external_pathfinder_art_keeps_cached_effect_bounds_painted_only() {
    for (painted, rasterized, transformed) in
        [(false, false, false), (true, false, false), (false, true, false), (true, true, false), (false, false, true), (true, false, true)]
    {
        let mut d = Document::new(400.0, 150.0);
        let near = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let far = Node::path(
            d.alloc_id(),
            rect(Rect::new(300.0, 0.0, 350.0, 100.0)),
            Appearance::basic(if painted { Paint::solid(Color::BLACK) } else { Paint::None }, Paint::None, 0.0),
        );
        let mut art = Node::group(d.alloc_id(), vec![Arc::new(near), Arc::new(far)]);
        art.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
        art.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveV": 5}),
            visible: true,
        });
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Result".into(), art: Arc::new(art) });
        let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Result".into(), xf: Affine::IDENTITY });
        if transformed {
            instance.appearance.effects.push(vectorcraft_doc::Effect {
                id: "distort.transform".into(),
                params: serde_json::json!({"moveV": 5, "copies": 1}),
                visible: true,
            });
        }
        let instance = if rasterized {
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(instance)]);
            group.appearance.effects.push(vectorcraft_doc::Effect {
                id: "rasterize".into(),
                params: serde_json::json!({"background": "white"}),
                visible: true,
            });
            group
        } else {
            instance
        };
        let l = d.layers[0].id;
        d.insert(Some(l), 0, instance).unwrap();
        let top = &d.layers[0].children().unwrap()[0];
        let symbols = d.symbol_boxes();
        let mut renderer = Renderer::new();
        assert!(renderer.bounds_of(&symbols, top).is_some_and(|b| b.x1 >= 350.0), "viewport keeps blank external pieces");
        let expected = crate::effect_bounds(&symbols, top);
        assert_eq!(expected.is_some_and(|b| b.x1 >= 350.0), painted || rasterized, "standalone output omits blank pieces: {expected:?}");
        assert_eq!(renderer.effect_bounds(&symbols, top), expected, "cached output also omits blank external pieces");
        assert_eq!(renderer.effect_bounds(&symbols, top), expected, "repeated output stays painted only");
        let image =
            Renderer::new().render(&d, 400, 150, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() });
        assert_eq!(
            image.pixel(325, 50),
            if painted {
                BLACK
            } else if rasterized {
                [255; 4]
            } else {
                CLEAR
            },
            "a white image keeps its external source rectangle"
        );
    }
}

#[test]
fn clipping_layer_bounds_exclude_retained_unpainted_paths_and_compounds() {
    for compound in [false, true] {
        for painted in [false, true] {
            let mut d = Document::new(600.0, 100.0);
            let clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
            let path = path(&mut d, rect(Rect::new(500.0, 0.0, 600.0, 100.0)), FillRule::NonZero);
            let mut far = if compound {
                Node::new(d.alloc_id(), NodeKind::Compound { children: vec![path], rule: FillRule::NonZero })
            } else {
                Arc::unwrap_or_clone(path)
            };
            *far.appearance = Appearance::basic(if painted { Paint::solid(Color::BLACK) } else { Paint::None }, Paint::None, 0.0);
            let l = d.layers[0].id;
            d.insert(Some(l), 0, clip).unwrap();
            d.insert(Some(l), 1, far).unwrap();
            let layer = Arc::make_mut(&mut d.layers[0]);
            layer.set_clips(true);
            add_past_its_budget(layer);
            let layer = &d.layers[0];
            let symbols = d.symbol_boxes();
            let board = Rect::new(510.0, 10.0, 590.0, 90.0);
            let on = crate::encode::art_bounds_on(&d, board);
            assert_eq!(on.is_some(), painted, "only a painted retained member gives Fit bounds: {on:?}");
            assert_eq!(Renderer::new().art_bounds_on(&d, board), on);
            for bounds in [
                crate::encode::art_bounds(&d),
                crate::effect_bounds(&symbols, layer),
                Renderer::new().effect_bounds(&symbols, layer),
                crate::drawn_bounds(&d, layer),
            ] {
                assert_eq!(bounds.is_some_and(|b| b.x1 >= 600.0), painted, "only a painted retained member extends output bounds: {bounds:?}");
                assert!(bounds.is_some_and(|b| b.x0 <= 0.0 && b.x1 >= 50.0), "the clip region remains measured");
            }
            assert!(crate::painted_bounds(&d, layer).is_some_and(|b| b.x1 >= 600.0), "viewport culling retains the unpainted member");
        }
    }
}

#[test]
fn export_bounds_of_a_trap_layer_leave_out_hidden_art_in_a_sublayer_with_a_ruler_guide() {
    let mut d = Document::new(600.0, 100.0);
    let visible = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut hidden =
        Node::path(d.alloc_id(), rect(Rect::new(500.0, 0.0, 600.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    hidden.visible = false;
    let guide = Node::new(d.alloc_id(), NodeKind::RulerGuide { vertical: true, pos: 20.0, angle: 0.0, artboard: None });
    let mut sublayer = (*d.layers[0]).clone();
    sublayer.id = d.alloc_id();
    *sublayer.children_mut().unwrap() = vec![Arc::new(hidden), Arc::new(guide)];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, visible).unwrap();
    d.insert(Some(l), 1, sublayer).unwrap();
    // Trap retains the members and has no overlapping painted shapes to make trap art from.
    Arc::make_mut(&mut d.layers[0]).appearance.effects.push(vectorcraft_doc::Effect {
        id: "pathfinder.trap".into(),
        params: serde_json::json!({}),
        visible: true,
    });
    let art = crate::encode::art_bounds(&d);
    assert!(art.is_some_and(|b| b.x1 <= 100.0), "export bounds leave out hidden art in the retained sublayer with a ruler guide: {art:?}");
}

#[test]
fn artboard_bounds_of_a_trap_layer_with_a_shadow_leave_out_hidden_art_in_a_sublayer_with_a_ruler_guide() {
    let mut d = Document::new(600.0, 100.0);
    let visible = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut hidden =
        Node::path(d.alloc_id(), rect(Rect::new(500.0, 0.0, 600.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    hidden.visible = false;
    let guide = Node::new(d.alloc_id(), NodeKind::RulerGuide { vertical: true, pos: 20.0, angle: 0.0, artboard: None });
    let mut sublayer = (*d.layers[0]).clone();
    sublayer.id = d.alloc_id();
    *sublayer.children_mut().unwrap() = vec![Arc::new(hidden), Arc::new(guide)];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, visible).unwrap();
    d.insert(Some(l), 1, sublayer).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 0, "y": 6, "blur": 0, "opacity": 100}),
        visible: true,
    });
    assert!(crate::effects::has_container_appearance(layer), "the visible shadow gives the layer an appearance of its own");
    let on = Renderer::new().art_bounds_on(&d, Rect::new(480.0, 0.0, 620.0, 100.0));
    assert!(on.is_none(), "an artboard over only the retained sublayer's hidden art has no art bounds: {on:?}");
}

#[test]
fn a_symbol_instance_with_a_transform_on_its_fill_is_measured_by_the_pathfinder_result_in_its_art() {
    // The result covers x 0 to 400, well past the room left around the clipped art.
    let mut d = Document::new(400.0, 100.0);
    let united = add_over_clip(&mut d, 400.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "United".into(), art: Arc::new(united) });
    let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "United".into(), xf: Affine::IDENTITY });
    instance.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    // The fill's Transform effect moves each filled shape of the art 1 pt down.
    instance.appearance.fill_mut().unwrap().effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 1}),
        visible: true,
    });
    let painted = painted_bounds(&d, &instance);
    assert!(painted.is_some_and(|b| b.x1 >= 400.0), "the instance's painted bounds take in the result out to x 400: {painted:?}");
    let drawn = crate::bounds::drawn_bounds(&d, &instance);
    assert!(drawn.is_some_and(|b| b.x1 >= 400.0), "Rasterize's bounds of the instance take in the result out to x 400: {drawn:?}");
}

/// A 600×100 document whose layer clips: the clipping path covers x 0 to 50, and black rectangles
/// cover x 0 to 100 and x 500 to 600. The layer carries Pathfinder effect `id`.
fn clipping_layer_with(id: &str) -> Document {
    let mut d = Document::new(600.0, 100.0);
    let l = d.layers[0].id;
    let clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    d.insert(Some(l), 0, clip).unwrap();
    for (i, x) in [(0.0, 100.0), (500.0, 600.0)].into_iter().enumerate() {
        let r = Node::path(d.alloc_id(), rect(Rect::new(x.0, 0.0, x.1, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(l), i + 1, r).unwrap();
    }
    let layer = Arc::make_mut(&mut d.layers[0]);
    if let NodeKind::Layer { clip, .. } = &mut layer.kind {
        *clip = true;
    }
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params: serde_json::json!({}), visible: true });
    d
}

/// The columns of `r` with a pixel that is not transparent: the first and the one past the last.
fn drawn_columns(r: &Rendered) -> Option<(f64, f64)> {
    let drawn = |x: u32| (0..r.height).any(|y| r.pixel(x, y)[3] > 0);
    let first = (0..r.width).find(|&x| drawn(x))?;
    let last = (0..r.width).rev().find(|&x| drawn(x))?;
    Some((f64::from(first), f64::from(last + 1)))
}

/// How many pixels of `r` in columns `xs` and rows `ys` are not transparent.
fn drawn_pixels(r: &Rendered, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>) -> usize {
    xs.flat_map(|x| ys.clone().map(move |y| (x, y))).filter(|&(x, y)| r.pixel(x, y)[3] > 0).count()
}

#[test]
fn a_clipping_layers_pathfinder_result_is_measured_by_the_clip_and_the_art_it_draws() {
    for (id, ..) in crate::effects::PATHFINDER_EFFECTS {
        let d = clipping_layer_with(id);
        assert!(d.layers[0].clips() && crate::effects::has_pathfinder(&d.layers[0]), "{id}: the layer clips and has the effect");
        let whole = Renderer::new().render(&d, 600, 100, Affine::IDENTITY, &RenderOptions::default());
        let drawn = drawn_columns(&whole);
        // The bounds take in every column the result draws, and reach no further than those columns
        // and the clipping path at x 0 to 50, give or take the column a stroke edge covers in part.
        let fits = |b: Option<Rect>| match (b, drawn) {
            (Some(b), Some((x0, x1))) => b.x0 <= x0 + 1.0 && b.x1 >= x1 - 1.0 && b.x0 >= -1.0 && b.x1 <= x1.max(50.0) + 1.0,
            (Some(b), None) => b.x0 >= -1.0 && b.x1 <= 51.0,
            (None, drawn) => drawn.is_none(),
        };
        let layer = d.layers[0].clone();
        let symbols = d.symbol_boxes();
        let effects = effect_bounds(&symbols, &layer);
        assert!(fits(effects), "{id}: the effect bounds fit the columns drawn, {drawn:?}: {effects:?}");
        let kept = Renderer::new().effect_bounds(&symbols, &layer);
        assert!(fits(kept), "{id}: a renderer's effect bounds fit the columns drawn, {drawn:?}: {kept:?}");
        let painted = painted_bounds(&d, &layer);
        assert!(fits(painted), "{id}: the painted bounds fit the columns drawn, {drawn:?}: {painted:?}");
        let rasterized = crate::bounds::drawn_bounds(&d, &layer);
        assert!(fits(rasterized), "{id}: Rasterize's bounds fit the columns drawn, {drawn:?}: {rasterized:?}");
        let art = crate::encode::art_bounds(&d);
        assert!(fits(art), "{id}: an export's art bounds fit the columns drawn, {drawn:?}: {art:?}");
        // An artboard at x 450 to 650 takes in the layer only when the result draws there.
        let far = drawn.is_some_and(|(_, x1)| x1 > 450.0);
        let on = Renderer::new().art_bounds_on(&d, Rect::new(450.0, 0.0, 650.0, 100.0));
        assert_eq!(on.is_some(), far, "{id}: an artboard at x 450 to 650 has art bounds only when the result draws there: {on:?}, {drawn:?}");
    }
}

/// Subtract and Minus Back that apply after the paint leave the members of a clipping layer as they are,
/// so the layer still clips them. Without `afterPaint` the result draws past the clipping path.
#[test]
fn a_clipping_layer_still_clips_under_a_pathfinder_effect_that_leaves_its_members() {
    for id in ["pathfinder.subtract", "pathfinder.minusBack"] {
        let mut d = clipping_layer_with(id);
        Arc::make_mut(&mut d.layers[0]).appearance.effects[0].params = serde_json::json!({"afterPaint": true});
        let image = Renderer::new().render(&d, 600, 100, Affine::IDENTITY, &RenderOptions::default());
        assert_eq!(drawn_columns(&image), Some((0.0, 50.0)), "{id}: only the part inside the clipping path draws");
        let far = Renderer::new().art_bounds_on(&d, Rect::new(450.0, 0.0, 650.0, 100.0));
        assert_eq!(far, None, "{id}: the clipped rectangle has no art bounds");
    }
    let image = Renderer::new().render(&clipping_layer_with("pathfinder.divide"), 600, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(drawn_columns(&image).map(|(_, end)| end), Some(600.0), "Divide replaces the members, which then draw unclipped");
}

#[test]
fn artboard_bounds_test_a_pathfinder_layers_clip_and_result_contours_separately() {
    for (id, ..) in crate::effects::PATHFINDER_EFFECTS {
        for (clips, moved) in [(true, false), (true, true), (false, false), (false, true)] {
            let mut d = clipping_layer_with(id);
            let layer = Arc::make_mut(&mut d.layers[0]);
            layer.set_clips(clips);
            if moved {
                let transform = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveV": 200}), visible: true };
                layer.appearance.effects.push(transform);
            }
            let whole = Renderer::new().render(&d, 600, 400, Affine::IDENTITY, &RenderOptions::default());
            let mut renderer = Renderer::new();
            // 50-point artboards along the rows where the layer is drawn unmoved and moved.
            for y in [0_u32, 200] {
                for x in (0_u32..600).step_by(50) {
                    let drawn = (x..x + 50).any(|c| (y..y + 100).any(|r| whole.pixel(c, r)[3] > 0));
                    let board = Rect::new(f64::from(x), f64::from(y), f64::from(x + 50), f64::from(y + 100));
                    let on = crate::encode::art_bounds_on(&d, board);
                    let kept = renderer.art_bounds_on(&d, board);
                    let case = format!("{id}, clips {clips}, moved {moved}, artboard {board:?}");
                    assert_eq!(on, kept, "{case}: a renderer measures the artboard as the free function does");
                    if drawn {
                        assert!(on.is_some(), "{case}: an artboard where the layer draws has art bounds");
                    } else if clips && x == 0 && y == 0 && !moved {
                        assert!(on.is_some(), "{case}: an artboard over the clipping path, where the layer draws it, has art bounds");
                    } else if clips && moved && x == 0 && y == 200 {
                        assert!(on.is_none(), "{case}: an empty evaluated result has no clip art bounds: {on:?}");
                    } else if (150..400).contains(&x) {
                        // The gap between the rectangles, clear of the half-point Outline strokes at
                        // their edges.
                        assert!(on.is_none(), "{case}: an artboard in the gap the layer leaves has no art bounds: {on:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn artboard_bounds_test_a_transformed_trap_layer_keeps_its_clip() {
    let mut d = clipping_layer_with("pathfinder.trap");
    Arc::make_mut(&mut d.layers[0]).appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 200}),
        visible: true,
    });
    let art = crate::effects::evaluate_container(Some(&d), &d.layers[0]).unwrap();
    assert!(art.clips(), "the evaluated Trap layer still clips its transformed members");
    let image = Renderer::new().render(&d, 600, 400, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(image.pixel(25, 250), BLACK, "the transformed clip shows the near rectangle");
    assert_eq!(image.pixel(550, 250), CLEAR, "the transformed clip hides the distant rectangle");
    let clip = art.children().unwrap()[0].geometric_bounds().unwrap();
    let symbols = d.symbol_boxes();
    for bounds in
        [crate::effect_bounds(&symbols, &d.layers[0]), Renderer::new().effect_bounds(&symbols, &d.layers[0]), crate::drawn_bounds(&d, &d.layers[0])]
    {
        assert!(
            bounds.is_some_and(|b| b.x0 >= clip.x0 - 1e-6 && b.x1 <= clip.x1 + 1e-6 && b.y0 >= clip.y0 - 1e-6 && b.y1 <= clip.y1 + 1e-6),
            "output bounds respect the unpainted clipping geometry after evaluation: {bounds:?}, clip {clip:?}"
        );
        assert!(bounds.is_some_and(|b| b.union(clip) == b), "output bounds retain the whole clip region: {bounds:?}");
    }
    let mut renderer = Renderer::new();
    for (board, has_art) in [(Rect::new(0.0, 200.0, 50.0, 300.0), true), (Rect::new(500.0, 200.0, 600.0, 300.0), false)] {
        let on = crate::encode::art_bounds_on(&d, board);
        assert_eq!(on, renderer.art_bounds_on(&d, board), "both entry points respect the evaluated clip");
        assert_eq!(on.is_some(), has_art, "only the artboard over the transformed clip has art bounds: {on:?}");
    }
}

#[test]
fn artboard_bounds_test_copied_clip_regions_leave_the_gap_empty() {
    for (shadow, gradient) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut d = clipping_layer_with("pathfinder.trap");
        if gradient {
            let layer = Arc::make_mut(&mut d.layers[0]);
            Arc::make_mut(&mut layer.children_mut().unwrap()[0]).appearance =
                Appearance::basic(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default()))), Paint::None, 0.0).into();
        }
        if shadow {
            let layer = Arc::make_mut(&mut d.layers[0]);
            Arc::make_mut(&mut layer.children_mut().unwrap()[1]).appearance.effects.push(vectorcraft_doc::Effect {
                id: "stylize.dropShadow".into(),
                params: serde_json::json!({"x": 0, "y": 5, "blur": 0, "opacity": 100, "mode": "normal"}),
                visible: true,
            });
        }
        Arc::make_mut(&mut d.layers[0]).appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveH": 300, "copies": 1}),
            visible: true,
        });
        // Trap retains the original clip, so each placement shows the near rectangle.
        let image = Renderer::new().render(&d, 600, 100, Affine::IDENTITY, &RenderOptions::default());
        assert!(image.pixel(25, 50)[3] > 0, "the original clip placement draws art: shadow {shadow}, gradient {gradient}");
        assert!(image.pixel(325, 50)[3] > 0, "the copied clip placement draws art: shadow {shadow}, gradient {gradient}");
        assert!(
            (150..200).all(|x| (0..100).all(|y| image.pixel(x, y)[3] == 0)),
            "the gap between clip placements stays empty: shadow {shadow}, gradient {gradient}"
        );
        let mut renderer = Renderer::new();
        for (board, has_art) in
            [(Rect::new(0.0, 0.0, 50.0, 100.0), true), (Rect::new(150.0, 0.0, 200.0, 100.0), false), (Rect::new(300.0, 0.0, 350.0, 100.0), true)]
        {
            let on = crate::encode::art_bounds_on(&d, board);
            assert_eq!(on, renderer.art_bounds_on(&d, board), "both entry points measure each clip placement separately");
            assert_eq!(
                on.is_some(),
                has_art,
                "only artboards over clip placements have art bounds: shadow {shadow}, gradient {gradient}, {board:?}: {on:?}"
            );
        }
        Arc::make_mut(&mut d.layers[0]).appearance.effects[0].id = "pathfinder.intersect".into();
        let image = Renderer::new().render(&d, 600, 100, Affine::IDENTITY, &RenderOptions::default());
        assert!(drawn_columns(&image).is_none(), "Intersect leaves both placements empty: shadow {shadow}, gradient {gradient}");
        let mut renderer = Renderer::new();
        for board in [Rect::new(0.0, 0.0, 50.0, 100.0), Rect::new(300.0, 0.0, 350.0, 100.0)] {
            let on = crate::encode::art_bounds_on(&d, board);
            assert_eq!(on, renderer.art_bounds_on(&d, board), "both entry points omit empty clip placements");
            assert!(on.is_none(), "empty evaluated copies have no clip art bounds: shadow {shadow}, gradient {gradient}, {board:?}: {on:?}");
        }
    }
}

#[test]
fn artboard_bounds_copied_add_replacement_clip_leaves_the_gap_empty() {
    let mut d = clipping_layer_with("pathfinder.add");
    let layer = Arc::make_mut(&mut d.layers[0]);
    let children = layer.children_mut().unwrap();
    children.truncate(2);
    let mask_id = children[0].id;
    let top_id = children[1].id;
    Arc::make_mut(&mut children[1]).appearance =
        Appearance::basic(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default()))), Paint::None, 0.0).into();
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 300, "copies": 1}),
        visible: true,
    });
    let art = crate::effects::evaluate_container(Some(&d), &d.layers[0]).unwrap();
    assert!(!art.clips(), "the evaluated Add layer does not clip its result");
    let result = &art.children().unwrap()[0];
    assert_ne!(result.id, mask_id, "Add replaces the authored mask with a result carrying another ID");
    assert_eq!(result.id, top_id, "the result takes the top operand's ID");
    assert!(matches!(result.kind, NodeKind::Group { clip: false, .. }), "the result's copies form a placement group");
    assert!(!crate::effects::needs_bake(result), "the evaluated result needs no further baking");
    let mut renderer = Renderer::new();
    let image = renderer.render(&d, 600, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(drawn_pixels(&image, 150..200, 0..100), 0, "the placements of the result leave the gap clear");
    for board in [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(150.0, 0.0, 200.0, 100.0), Rect::new(300.0, 0.0, 400.0, 100.0)] {
        let on = crate::encode::art_bounds_on(&d, board);
        let cached = renderer.art_bounds_on(&d, board);
        assert_eq!(on, cached, "both entry points measure the placements of the result alike: {board:?}");
        assert_eq!(on.is_some(), board.x0 != 150.0, "only artboards over a placement of the result have art bounds: {board:?}: {on:?}");
    }
}

#[test]
fn artboard_bounds_copied_add_replacement_group_clip_leaves_the_gap_empty() {
    let mut d = clipping_layer_with("pathfinder.add");
    let group_id = d.alloc_id();
    let layer = Arc::make_mut(&mut d.layers[0]);
    let children = layer.children_mut().unwrap();
    children.truncate(2);
    children[0] = Arc::new(Node::group(group_id, vec![children[0].clone()]));
    let top_id = children[1].id;
    Arc::make_mut(&mut children[1]).appearance =
        Appearance::basic(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default()))), Paint::None, 0.0).into();
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 300, "copies": 1}),
        visible: true,
    });
    let art = crate::effects::evaluate_container(Some(&d), &d.layers[0]).unwrap();
    assert!(!art.clips(), "the evaluated Add layer does not clip its result");
    let result = &art.children().unwrap()[0];
    assert_ne!(result.id, group_id, "Add replaces the authored group mask");
    assert_eq!(result.id, top_id, "the result takes the top operand's ID");
    assert!(matches!(result.kind, NodeKind::Group { clip: false, .. }), "the result's copies form a placement group");
    assert!(!crate::effects::needs_bake(result), "the evaluated result needs no further baking");
    let mut renderer = Renderer::new();
    let image = renderer.render(&d, 600, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(drawn_pixels(&image, 150..200, 0..100), 0, "the placements of the result leave the gap clear");
    for board in [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(150.0, 0.0, 200.0, 100.0), Rect::new(300.0, 0.0, 400.0, 100.0)] {
        let on = crate::encode::art_bounds_on(&d, board);
        let cached = renderer.art_bounds_on(&d, board);
        assert_eq!(on, cached, "both entry points measure the placements of the result alike: {board:?}");
        assert_eq!(on.is_some(), board.x0 != 150.0, "only artboards over a placement of the result have art bounds: {board:?}: {on:?}");
    }
}

/// The columns, each in the middle of a stretch between the edges of the shapes, where
/// [`clipping_layer_with`] draws each Pathfinder effect's result: the unpainted clipping path at x 0
/// to 50 is one of the shapes the operation combines, and does not clip what it leaves.
const RESULT_COLUMNS: &[(&str, &[u32])] = &[
    ("pathfinder.add", &[25, 75, 550]),
    ("pathfinder.exclude", &[75, 550]),
    ("pathfinder.minusBack", &[550]),
    ("pathfinder.divide", &[25, 75, 550]),
    ("pathfinder.trim", &[25, 75, 550]),
    ("pathfinder.merge", &[25, 75, 550]),
    ("pathfinder.hardMix", &[75, 550]),
    ("pathfinder.softMix", &[75, 550]),
    // The outlines at the outer edges of the far rectangle.
    ("pathfinder.outline", &[500, 599]),
];

/// [`clipping_layer_with`] `id` in four documents: with that effect alone, with a Transform effect that
/// moves the result 2 pt down, with a Drop Shadow 2 pt below it, and in a layer with that Transform
/// effect. Each draws the row at y 50 alike.
fn clipping_layers_beside_other_effects(id: &str) -> [(&'static str, Document); 4] {
    let down = || vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveV": 2}), visible: true };
    let shadow = vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 0, "y": 2, "blur": 0, "opacity": 100, "mode": "normal"}),
        visible: true,
    };
    let with = |effect| {
        let mut d = clipping_layer_with(id);
        Arc::make_mut(&mut d.layers[0]).appearance.effects.push(effect);
        d
    };
    let mut nested = clipping_layer_with(id);
    let mut around = Node::layer(nested.alloc_id(), "Around", vectorcraft_doc::LayerColor::Preset(1));
    around.appearance.effects.push(down());
    around.children_mut().unwrap().push(nested.layers[0].clone());
    nested.layers[0] = Arc::new(around);
    [("alone", clipping_layer_with(id)), ("with Transform", with(down())), ("with Drop Shadow", with(shadow)), ("in a moved layer", nested)]
}

/// Every piece that a Pathfinder effect makes of a clipping layer draws, whatever other effects the
/// layer or the layer around it has, on the canvas and in the document that an export writes.
#[test]
fn a_clipping_layer_draws_every_pathfinder_piece_with_and_without_other_effects() {
    for &(id, columns) in RESULT_COLUMNS {
        for (case, d) in clipping_layers_beside_other_effects(id) {
            let baked = vectorcraft_effects::bake_document(&d).unwrap();
            for (what, d) in [("canvas", &d), ("export", &baked)] {
                let r = Renderer::new().render(d, 600, 110, Affine::IDENTITY, &RenderOptions::default());
                for &x in columns {
                    assert!(r.pixel(x, 50)[3] > 0, "{id} {case}, {what}: the result draws at x {x}");
                }
                assert_eq!(drawn_pixels(&r, 110..490, 0..110), 0, "{id} {case}, {what}: nothing draws between the rectangles");
            }
        }
    }
}

/// The bounds of a clipping layer with a Pathfinder effect and other effects reach the ends of the
/// result, where its first piece ends before them.
#[test]
fn a_clipping_layers_bounds_hold_every_pathfinder_piece_with_and_without_other_effects() {
    for id in ["pathfinder.divide", "pathfinder.trim", "pathfinder.merge"] {
        for (case, d) in clipping_layers_beside_other_effects(id) {
            let (symbols, layer) = (d.symbol_boxes(), &d.layers[0]);
            let bounds = [
                ("effect bounds", effect_bounds(&symbols, layer)),
                ("a renderer's effect bounds", Renderer::new().effect_bounds(&symbols, layer)),
                ("Rasterize's bounds", crate::bounds::drawn_bounds(&d, layer)),
                ("an export's art bounds", crate::encode::art_bounds(&d)),
            ];
            for (what, b) in bounds {
                assert!(b.is_some_and(|b| b.x0 <= 0.5 && b.x1 >= 599.5), "{id} {case}: {what} hold both rectangles: {b:?}");
            }
            let far = Rect::new(450.0, 0.0, 650.0, 100.0);
            assert!(crate::encode::art_bounds_on(&d, far).is_some(), "{id} {case}: an artboard over the far rectangle has art bounds");
        }
    }
}

/// Trap keeps the members of a clipping layer, and the layer goes on clipping them on the canvas and in
/// the document that an export writes, with and without other effects.
#[test]
fn a_clipping_layer_clips_the_members_a_trap_effect_keeps() {
    for (case, d) in clipping_layers_beside_other_effects("pathfinder.trap") {
        let baked = vectorcraft_effects::bake_document(&d).unwrap();
        for (what, d) in [("canvas", &d), ("export", &baked)] {
            let r = Renderer::new().render(d, 600, 110, Affine::IDENTITY, &RenderOptions::default());
            assert_eq!(r.pixel(25, 50), BLACK, "{case}, {what}: the near rectangle in the clip");
            assert_eq!(r.pixel(75, 50), CLEAR, "{case}, {what}: the near rectangle past the clip");
            assert_eq!(r.pixel(550, 50), CLEAR, "{case}, {what}: the far rectangle");
        }
    }
}

/// The trap between two members ends at the clip, as the members do.
#[test]
fn a_clipping_layer_clips_the_traps_between_its_members() {
    let mut d = Document::new(100.0, 100.0);
    let clip = path(&mut d, rect(Rect::new(0.0, 0.0, 50.0, 100.0)), FillRule::NonZero);
    let mut children = vec![clip];
    for (y, color) in [(0.0, Color::cmyk(0.0, 0.0, 1.0, 0.0)), (50.0, Color::cmyk(1.0, 0.6, 0.0, 0.0))] {
        let look = Appearance::basic(Paint::solid(color), Paint::None, 0.0);
        children.push(Arc::new(Node::path(d.alloc_id(), rect(Rect::new(0.0, y, 100.0, y + 50.0)), look)));
    }
    let layer = Arc::make_mut(&mut d.layers[0]);
    *layer.children_mut().unwrap() = children;
    layer.set_clips(true);
    let params = serde_json::json!({"thickness": 6.0, "tintReduction": 100});
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params, visible: true });
    let baked = vectorcraft_effects::bake_document(&d).unwrap();
    for (what, d) in [("canvas", &d), ("export", &baked)] {
        let r = Renderer::new().render(d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
        assert_eq!(r.pixel(25, 53)[3], 255, "{what}: the trap in the clip");
        assert_ne!(r.pixel(25, 53), r.pixel(25, 90), "{what}: the trap colors the darker rectangle along their edge");
        assert_eq!(drawn_pixels(&r, 51..100, 0..100), 0, "{what}: nothing draws past the clip");
    }
}

/// The Transform effect of a clipping path moves the clip from x 0 to 50 onto x 60 to 110. The canvas
/// draws the art there, and the bounds hold it, in a plain clipping layer and in one with Trap.
#[test]
fn drawn_bounds_hold_the_art_in_a_moved_clip() {
    for trap in [false, true] {
        let mut d = clipping_layer_with("pathfinder.trap");
        let layer = Arc::make_mut(&mut d.layers[0]);
        if !trap {
            layer.appearance.effects.clear();
        }
        let children = layer.children_mut().unwrap();
        Arc::make_mut(&mut children[0]).appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveH": 60}),
            visible: true,
        });
        let r = Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &RenderOptions::default());
        assert_eq!((r.pixel(25, 50), r.pixel(80, 50)), (CLEAR, BLACK), "trap {trap}: the art shows in the moved clip");
        let (symbols, layer) = (d.symbol_boxes(), &d.layers[0]);
        for (what, b) in [
            ("effect bounds", effect_bounds(&symbols, layer)),
            ("Rasterize's bounds", crate::bounds::drawn_bounds(&d, layer)),
            ("an export's art bounds", crate::encode::art_bounds(&d)),
        ] {
            assert!(b.is_some_and(|b| b.x1 >= 100.0 && b.x1 < 120.0), "trap {trap}: {what} hold the art in the moved clip: {b:?}");
        }
    }
}

/// A clipping layer with Trap as its only effect is measured by what its clip shows.
#[test]
fn a_clipping_trap_layers_bounds_end_at_its_clip() {
    let d = clipping_layer_with("pathfinder.trap");
    let (symbols, layer) = (d.symbol_boxes(), &d.layers[0]);
    let bounds = [
        ("effect bounds", effect_bounds(&symbols, layer)),
        ("a renderer's effect bounds", Renderer::new().effect_bounds(&symbols, layer)),
        ("Rasterize's bounds", crate::bounds::drawn_bounds(&d, layer)),
        ("an export's art bounds", crate::encode::art_bounds(&d)),
        ("viewport bounds", crate::bounds::painted_bounds(&d, layer)),
        ("culling bounds", crate::fx::cull_bounds(&symbols, layer)),
    ];
    for (what, b) in bounds {
        assert!(b.is_some_and(|b| b.x0 <= 0.5 && b.x1 >= 49.5 && b.x1 < 60.0), "{what} end at the clip: {b:?}");
    }
    for (board, present) in [(Rect::new(10.0, 10.0, 40.0, 90.0), true), (Rect::new(510.0, 10.0, 590.0, 90.0), false)] {
        assert_eq!(crate::encode::art_bounds_on(&d, board).is_some(), present, "{board:?}");
        assert_eq!(Renderer::new().art_bounds_on(&d, board).is_some(), present, "{board:?}, with kept bounds");
    }
}

/// Each Pathfinder piece is tested with its shadow, 150 pt to the right, and the gaps stay empty.
#[test]
fn artboard_bounds_test_each_pathfinder_piece_with_its_layers_shadow() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let shadow = || effect("stylize.dropShadow", serde_json::json!({"x": 150, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"}));
    let down = |copies: u32| effect("distort.transform", serde_json::json!({"moveV": 200, "copies": copies}));
    let cases = [
        ("a shadow", true, 0_u32, vec![shadow()]),
        ("a shadow around moved pieces", true, 200, vec![down(0), shadow()]),
        ("a shadow around moved pieces, no clip", false, 200, vec![down(0), shadow()]),
        ("copies that each carry the shadow", true, 200, vec![shadow(), down(1)]),
        ("copies that each carry the shadow, no clip", false, 200, vec![shadow(), down(1)]),
    ];
    for (case, clips, row, effects) in cases {
        let mut d = clipping_layer_with("pathfinder.divide");
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.set_clips(clips);
        layer.appearance.effects.extend(effects);
        let image = Renderer::new().render(&d, 600, 300, Affine::IDENTITY, &RenderOptions::default());
        for x in [25, 75, 175, 225, 550] {
            assert!(image.pixel(x, row + 50)[3] > 0, "{case}: a piece or its shadow draws at x {x}");
        }
        assert_eq!(drawn_pixels(&image, 250..500, 0..300), 0, "{case}: nothing draws between the pieces");
        let mut renderer = Renderer::new();
        for x in (0_u32..600).step_by(50) {
            let board = Rect::new(f64::from(x + 1), f64::from(row), f64::from(x + 49), f64::from(row + 100));
            let on = crate::encode::art_bounds_on(&d, board);
            assert_eq!(on, renderer.art_bounds_on(&d, board), "{case}: both entry points measure {board:?} alike");
            let paints = x < 100 || (150..250).contains(&x) || x >= 500;
            assert_eq!(on.is_some(), paints, "{case}: only artboards over a piece or its shadow have art: {board:?}: {on:?}");
            if paints && x < 250 {
                assert!(on.is_some_and(|b| b.x0 > -1.0 && b.x1 < 251.0), "{case}: {board:?} fits the near pieces and their shadows: {on:?}");
                assert!(on.is_some_and(|b| b.x0 < 101.0 && b.x1 > 149.0), "{case}: {board:?} includes both the piece and shadow: {on:?}");
            }
        }
    }
}

/// The copies of a Trap layer clip as the layer does, and each carries its shadow: each contour of the
/// clipping path, at x 0 to 50 and 500 to 550, is tested with its shadow 100 pt to the right.
#[test]
fn artboard_bounds_test_each_clip_contour_of_copies_that_carry_a_shadow() {
    let mut d = clipping_layer_with("pathfinder.trap");
    let layer = Arc::make_mut(&mut d.layers[0]);
    let NodeKind::Path { path, .. } = &mut Arc::make_mut(&mut layer.children_mut().unwrap()[0]).kind else { panic!("a clipping path") };
    path.subpaths.extend(rect(Rect::new(500.0, 0.0, 550.0, 100.0)).subpaths);
    layer.appearance.effects.extend([
        vectorcraft_doc::Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({"x": 100, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"}),
            visible: true,
        },
        vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveV": 200, "copies": 1}), visible: true },
    ]);
    let image = Renderer::new().render(&d, 600, 300, Affine::IDENTITY, &RenderOptions::default());
    for x in [25, 125, 525] {
        assert!(image.pixel(x, 250)[3] > 0, "the copy or its shadow draws at x {x}");
    }
    assert_eq!(drawn_pixels(&image, 150..500, 200..300), 0, "nothing draws between the contours");
    let mut renderer = Renderer::new();
    for (x, present) in [(0.0, true), (50.0, false), (100.0, true), (300.0, false), (400.0, false), (500.0, true)] {
        let board = Rect::new(x, 200.0, x + 50.0, 300.0);
        let on = crate::encode::art_bounds_on(&d, board);
        assert_eq!(on.is_some(), present, "only artboards near a contour and its shadow have art: {board:?}: {on:?}");
        assert_eq!(on, renderer.art_bounds_on(&d, board), "both entry points measure {board:?} alike");
    }
}

/// An artboard over only a feathered piece's shadow fits the piece and its shadow.
#[test]
fn artboard_bounds_fit_a_feathered_piece_from_its_shadow() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let mut d = clipping_layer_with("pathfinder.divide");
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.set_clips(false);
    layer.appearance.effects.extend([
        effect("distort.transform", serde_json::json!({"moveV": 200})),
        effect("stylize.feather", serde_json::json!({"radius": 5})),
        effect("stylize.dropShadow", serde_json::json!({"x": 150, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"})),
    ]);

    let board = Rect::new(175.0, 225.0, 225.0, 275.0);
    let mut renderer = Renderer::new();
    let image = renderer.render(&d, 600, 300, Affine::IDENTITY, &RenderOptions::default());
    assert!(drawn_pixels(&image, 175..225, 225..275) > 0, "the shadow paints on the board");
    let on = crate::encode::art_bounds_on(&d, board);
    assert!(on.is_some_and(|b| b.x0 < 1.0 && b.x1 > 249.0 && b.x1 < 251.0), "the bounds include the first rectangle and its shadow: {on:?}");
    assert_eq!(renderer.art_bounds_on(&d, board), on, "the renderer measures the same piece");
    assert_eq!(renderer.art_bounds_on(&d, board), on, "cached bounds keep the piece whole");
}

/// A shadow at 0% opacity adds nothing to the bounds of a piece, and a blur listed after a shadow
/// spreads the shadow, which ends at x 250 without it, as far as it spreads the piece.
#[test]
fn artboard_bounds_end_where_a_layers_shadow_paints() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let on_boards = |opacity: u32, blur: u32| {
        let mut d = clipping_layer_with("pathfinder.divide");
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.set_clips(false);
        layer.appearance.effects.extend([
            effect("distort.transform", serde_json::json!({"moveV": 200})),
            effect("stylize.dropShadow", serde_json::json!({"x": 150, "y": 0, "blur": 0, "opacity": opacity, "mode": "normal"})),
            effect("blur.gaussian", serde_json::json!({"radius": blur})),
        ]);
        let mut renderer = Renderer::new();
        [0.0, 200.0].map(|x| renderer.art_bounds_on(&d, Rect::new(x, 200.0, x + 50.0, 300.0)))
    };
    let [near, shadow] = on_boards(0, 0);
    assert!(near.is_some_and(|b| b.x1 < 101.0), "the clear shadow adds nothing to the near pieces: {near:?}");
    assert!(shadow.is_none(), "an artboard where only a clear shadow falls has no art: {shadow:?}");
    let [near, shadow] = on_boards(100, 20);
    assert!(near.is_some_and(|b| b.x0 < -29.0), "the blur spreads the pieces: {near:?}");
    assert!(shadow.is_some_and(|b| b.x1 > 279.0 && b.x1 < 281.0), "the blur spreads the shadow 30 pt too: {shadow:?}");
}

/// Feather fades what the blur listed before it paints past a piece, and Rasterize with Create Clipping
/// Mask clips the shadow listed before it. The effects listed after them still reach past the piece.
#[test]
fn artboard_bounds_follow_clips_in_a_layers_raster_effect_stack() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let blur = effect("blur.gaussian", serde_json::json!({"radius": 20}));
    let feather = effect("stylize.feather", serde_json::json!({"radius": 5}));
    let shadow = effect("stylize.dropShadow", serde_json::json!({"x": 150, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"}));
    let mask = effect("rasterize", serde_json::json!({"background": "transparent", "clippingMask": true}));
    for (case, stack, xs, reaches) in [
        ("blur then Feather", [blur.clone(), feather.clone()], 104..124, true),
        ("Feather then blur", [feather, blur], 104..124, true),
        ("shadow then Rasterize", [shadow.clone(), mask.clone()], 200..250, false),
        ("Rasterize then shadow", [mask, shadow], 200..250, true),
    ] {
        let mut d = clipping_layer_with("pathfinder.divide");
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.set_clips(false);
        layer.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveV": 200})));
        layer.appearance.effects.extend(stack);

        let mut renderer = Renderer::new();
        let image = renderer.render(&d, 600, 300, Affine::IDENTITY, &RenderOptions::default());
        assert!(image.pixel(75, 250)[3] > 0, "{case}: the moved piece paints");
        let board = Rect::new(f64::from(xs.start), 200.0, f64::from(xs.end), 300.0);
        assert_eq!(drawn_pixels(&image, xs, 200..300) > 0, reaches, "{case}: pixels on the board");
        let bounds = renderer.art_bounds_on(&d, board);
        assert_eq!(bounds.is_some(), reaches, "{case}: art bounds on the board: {bounds:?}");
    }
}

/// A masked Rasterize clips the outer half of the stroke before the layer's shadow is drawn.
#[test]
fn artboard_bounds_exclude_the_shadow_of_a_stroke_cut_by_rasterize() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let mut d = clipping_layer_with("pathfinder.divide");
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.set_clips(false);
    let piece = Arc::make_mut(&mut layer.children_mut().unwrap()[2]);
    *piece.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 40.0);
    layer.appearance.effects.extend([
        effect("distort.transform", serde_json::json!({"moveV": 200})),
        effect("rasterize", serde_json::json!({"background": "transparent", "clippingMask": true})),
        effect("stylize.dropShadow", serde_json::json!({"x": 150, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"})),
    ]);

    let mut renderer = Renderer::new();
    let image = renderer.render(&d, 800, 300, Affine::IDENTITY, &RenderOptions::default());
    assert!(image.pixel(745, 250)[3] > 0, "the clipped piece still casts a shadow");
    assert_eq!(drawn_pixels(&image, 755..765, 225..275), 0, "the cut stroke casts no shadow on the board");
    let board = Rect::new(755.0, 225.0, 765.0, 275.0);
    let bounds = renderer.art_bounds_on(&d, board);
    assert!(bounds.is_none(), "the artboard has no art: {bounds:?}");
}

/// The half of a stroke in the gap, cut off by Create Clipping Mask, casts no shadow.
#[test]
fn artboard_bounds_exclude_the_shadow_of_a_stroke_cut_on_the_gap_side() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let mut d = clipping_layer_with("pathfinder.divide");
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.set_clips(false);
    let piece = Arc::make_mut(&mut layer.children_mut().unwrap()[2]);
    *piece.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 40.0);
    layer.appearance.effects.extend([
        effect("distort.transform", serde_json::json!({"moveV": 200})),
        effect("rasterize", serde_json::json!({"background": "transparent", "clippingMask": true})),
        effect("stylize.dropShadow", serde_json::json!({"x": -150, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"})),
    ]);

    let mut renderer = Renderer::new();
    let image = renderer.render(&d, 600, 300, Affine::IDENTITY, &RenderOptions::default());
    for (x, paints) in [(335_u32, false), (355, true)] {
        let board = Rect::new(f64::from(x), 225.0, f64::from(x + 10), 275.0);
        assert_eq!(drawn_pixels(&image, x..x + 10, 225..275) > 0, paints, "shadow pixels on the board at x {x}");
        let bounds = renderer.art_bounds_on(&d, board);
        assert_eq!(bounds.is_some(), paints, "shadow bounds on the board at x {x}: {bounds:?}");
    }
}

/// Masked Rasterize keeps shadow paint on the far contour and leaves the contour in the gap empty.
#[test]
fn artboard_bounds_keep_a_shadow_inside_an_unpainted_contour_after_rasterize() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let mut d = clipping_layer_with("pathfinder.divide");
    let gap = Node::path(d.alloc_id(), rect(Rect::new(300.0, 0.0, 350.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    d.insert(Some(d.layers[0].id), 3, gap).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.set_clips(false);
    let piece = Arc::make_mut(&mut layer.children_mut().unwrap()[2]);
    *piece.appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
    layer.appearance.effects.extend([
        effect("distort.transform", serde_json::json!({"moveV": 200})),
        effect("stylize.dropShadow", serde_json::json!({"x": 500, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"})),
        effect("rasterize", serde_json::json!({"background": "transparent", "clippingMask": true})),
    ]);

    let mut renderer = Renderer::new();
    let image = renderer.render(&d, 600, 300, Affine::IDENTITY, &RenderOptions::default());
    for (x, paints) in [(525_u32, true), (310, false)] {
        let board = Rect::new(f64::from(x), 225.0, f64::from(x + 10), 275.0);
        assert_eq!(drawn_pixels(&image, x..x + 10, 225..275) > 0, paints, "masked shadow pixels at x {x}");
        let bounds = renderer.art_bounds_on(&d, board);
        assert_eq!(bounds.is_some(), paints, "masked shadow bounds on the board at x {x}: {bounds:?}");
        assert_eq!(crate::encode::art_bounds_on(&d, board), bounds, "both entry points measure the masked shadow at x {x}");
    }
}

/// A Feather with radius 0 and no other effect on the pixels leaves the stroke outside the outline.
#[test]
fn artboard_bounds_keep_a_stroke_past_a_layers_zero_radius_feather() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let mut d = clipping_layer_with("pathfinder.divide");
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.set_clips(false);
    let piece = Arc::make_mut(&mut layer.children_mut().unwrap()[2]);
    *piece.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 40.0);
    layer
        .appearance
        .effects
        .extend([effect("distort.transform", serde_json::json!({"moveV": 200})), effect("stylize.feather", serde_json::json!({"radius": 0}))]);

    let mut renderer = Renderer::new();
    let image = renderer.render(&d, 640, 300, Affine::IDENTITY, &RenderOptions::default());
    assert!(drawn_pixels(&image, 605..615, 225..275) > 0, "the stroke paints past the layer outline");
    let bounds = renderer.art_bounds_on(&d, Rect::new(605.0, 225.0, 615.0, 275.0));
    assert!(bounds.is_some(), "the artboard has stroke bounds: {bounds:?}");
}

/// Smart Blur keeps a piece's edge in Normal and in Edge Only mode, and Gaussian Blur paints past it.
#[test]
fn artboard_bounds_follow_smart_blur_coverage() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let smart = |mode: &str| effect("blur.smart", serde_json::json!({"radius": 5, "threshold": 100, "blurMode": mode}));
    let gaussian = effect("blur.gaussian", serde_json::json!({"radius": 5}));
    for (mode, blur, paints) in [("edgeOnly", smart("edgeOnly"), false), ("normal", smart("normal"), false), ("gaussian", gaussian, true)] {
        let mut d = clipping_layer_with("pathfinder.divide");
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.set_clips(false);
        let piece = Arc::make_mut(&mut layer.children_mut().unwrap()[2]);
        piece.appearance.fill_mut().unwrap().opacity = 0.25;
        layer.appearance.effects.extend([effect("distort.transform", serde_json::json!({"moveV": 200})), blur]);

        let mut renderer = Renderer::new();
        let image = renderer.render(&d, 640, 300, Affine::IDENTITY, &RenderOptions::default());
        assert!(drawn_pixels(&image, 585..595, 225..275) > 0, "{mode}: the piece paints");
        assert_eq!(drawn_pixels(&image, 601..603, 225..275) > 0, paints, "{mode}: pixels just past the piece");
        let bounds = renderer.art_bounds_on(&d, Rect::new(601.0, 225.0, 603.0, 275.0));
        assert_eq!(bounds.is_some(), paints, "{mode}: bounds just past the piece: {bounds:?}");
    }
}

/// Feather and Create Clipping Mask cut the evaluated art of a layer to all that it paints, so a symbol
/// instance beside a path counts on the artboard where it shows, and only there.
#[test]
fn artboard_bounds_keep_a_symbol_instance_under_a_layers_feather_and_clipped_image() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    for fx in [
        effect("stylize.feather", serde_json::json!({"radius": 10})),
        effect("rasterize", serde_json::json!({"background": "transparent", "clippingMask": true, "addAround": 20})),
    ] {
        let id = fx.id.clone();
        // The members are the clipping path, a path at x 0 to 100 and one at x 500 to 600.
        let mut d = clipping_layer_with("pathfinder.trap");
        let xf = Affine::translate((500.0, 0.0));
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf });
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.set_clips(false);
        let members = layer.children_mut().unwrap();
        members[2] = Arc::new(instance);
        let square = members[1].clone();
        layer.appearance.effects.extend([effect("distort.transform", serde_json::json!({"moveV": 200})), fx]);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Square".into(), art: square });

        let mut renderer = Renderer::new();
        let image = renderer.render(&d, 640, 400, Affine::IDENTITY, &RenderOptions::default());
        for (x, paints) in [(545_u32, true), (605, false)] {
            assert_eq!(drawn_pixels(&image, x..x + 10, 245..255) > 0, paints, "{id}: pixels at x {x}");
            let board = Rect::new(f64::from(x), 245.0, f64::from(x + 10), 255.0);
            let bounds = renderer.art_bounds_on(&d, board);
            assert_eq!(bounds.is_some(), paints, "{id}: bounds on the board at x {x}: {bounds:?}");
            assert_eq!(crate::encode::art_bounds_on(&d, board), bounds, "{id}: both entry points measure the instance at x {x}");
        }
    }
}

/// The Feather of a layer that holds only a symbol instance stays within the instance's art, though a
/// clipping path made of that layer has no region.
#[test]
fn feather_stays_within_a_symbol_instance() {
    let mut d = Document::new(100.0, 100.0);
    let piece = Rect::new(20.0, 20.0, 80.0, 80.0);
    let art = Node::path(d.alloc_id(), rect(piece), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
    d.insert(Some(d.layers[0].id), 0, instance).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.feather".into(), params: serde_json::json!({"radius": 10}), visible: true });
    assert!(crate::effects::clip_outline(layer).is_none());

    let reach = crate::fx::reach_on_sides(&d.symbol_boxes(), &d.layers[0]);
    assert_eq!(reach.of(&[piece], &crate::fx::SideBudget::default()), vec![piece]);
}

/// A white Rasterize image and Crop Marks make a layer's Pathfinder result count as one box,
/// including after a Transform on a non-clipping layer. The white image paints the gap between the pieces.
#[test]
fn artboard_bounds_measure_effects_around_a_layers_whole_result_as_one_box() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    for (clips, y) in [(true, 0), (false, 200)] {
        for (id, params, fills) in [("rasterize", serde_json::json!({"background": "white"}), true), ("cropMarks", serde_json::json!({}), false)] {
            let mut d = clipping_layer_with("pathfinder.divide");
            let layer = Arc::make_mut(&mut d.layers[0]);
            layer.set_clips(clips);
            layer.appearance.effects.push(if clips {
                effect("stylize.dropShadow", serde_json::json!({"x": 0, "y": 5, "blur": 0, "opacity": 100, "mode": "normal"}))
            } else {
                effect("distort.transform", serde_json::json!({"moveH": 0, "moveV": 200}))
            });
            layer.appearance.effects.push(effect(id, params));
            let image = Renderer::new().render(&d, 600, y + 100, Affine::IDENTITY, &RenderOptions::default());
            assert!(image.pixel(75, y + 50)[3] > 0, "{id}, clips={clips}: the piece paints");
            assert_eq!(image.pixel(325, y + 50)[3] > 0, fills, "{id}, clips={clips}: whether the gap between the pieces is painted");
            let board = Rect::new(300.0, f64::from(y), 350.0, f64::from(y + 100));
            let on = crate::encode::art_bounds_on(&d, board);
            assert!(on.is_some_and(|b| b.x0 < 1.0 && b.x1 > 599.0), "{id}, clips={clips}: the gap is inside the layer's one box: {on:?}");
            assert_eq!(on, Renderer::new().art_bounds_on(&d, board), "{id}, clips={clips}: both entry points measure the box alike");
        }
    }
}

/// An SVG filter effect makes a layer's Pathfinder result count as one box only when it has a filter
/// to draw: this one floods the gap between the pieces, and one without `xml` leaves the gap empty.
#[test]
fn artboard_bounds_measure_a_layer_as_one_box_only_for_an_svg_filter_that_draws() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let flood = r##"<filter id="Flood" x="0" y="0" width="1" height="1"><feFlood flood-color="#00ff00"/></filter>"##;
    for (clips, y) in [(true, 0), (false, 200)] {
        for (xml, draws) in [(flood, true), ("", false)] {
            let mut d = clipping_layer_with("pathfinder.divide");
            let layer = Arc::make_mut(&mut d.layers[0]);
            layer.set_clips(clips);
            if !clips {
                layer.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveV": 200})));
            }
            layer.appearance.effects.push(effect("svg.filter", serde_json::json!({ "xml": xml })));
            let mut renderer = Renderer::new();
            let image = renderer.render(&d, 600, y + 100, Affine::IDENTITY, &RenderOptions::default());
            assert!(image.pixel(75, y + 50)[3] > 0, "clips={clips}, draws={draws}: the piece paints");
            assert_eq!(image.pixel(325, y + 50)[3] > 0, draws, "clips={clips}, draws={draws}: whether the filter paints the gap");
            let [piece, gap] = [50.0, 300.0].map(|x| renderer.art_bounds_on(&d, Rect::new(x, f64::from(y), x + 50.0, f64::from(y + 100))));
            assert!(piece.is_some(), "clips={clips}, draws={draws}: the piece is on its artboard");
            assert_eq!(gap.is_some(), draws, "clips={clips}, draws={draws}: art bounds in the gap: {gap:?}");
        }
    }
}

/// Crystallize paints each piece of a layer that does not clip to its edge, also in each copy that
/// carries it, and leaves the area beside the pieces empty.
#[test]
fn artboard_bounds_hold_the_crystals_of_each_pathfinder_piece() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let crystals = effect("pixelate.crystallize", serde_json::json!({"cellSize": 20}));
    let moved = |copies: u32| effect("distort.transform", serde_json::json!({"moveV": 200, "copies": copies}));
    for (case, effects) in [("around moved pieces", [moved(0), crystals.clone()]), ("on each copy", [crystals.clone(), moved(1)])] {
        let mut d = clipping_layer_with("pathfinder.divide");
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.set_clips(false);
        layer.appearance.effects.extend(effects);
        let mut renderer = Renderer::new();
        let image = renderer.render(&d, 600, 300, Affine::IDENTITY, &RenderOptions::default());
        for (x, paints) in [(75_u32, true), (101, false), (300, false)] {
            assert_eq!(drawn_pixels(&image, x..x + 24, 200..300) > 0, paints, "{case}: whether crystals paint from x {x}");
            let on = renderer.art_bounds_on(&d, Rect::new(f64::from(x), 200.0, f64::from(x + 24), 300.0));
            assert_eq!(on.is_some(), paints, "{case}: art bounds from x {x}: {on:?}");
        }
    }
}

/// Each copy that a Transform makes of a layer carries the effects listed before it: an Outer Glow
/// paints past each piece of the copy, and so does a blur, which a Feather after it leaves there. A
/// Feather alone stays within the piece.
#[test]
fn artboard_bounds_follow_the_glow_and_feather_that_each_copy_carries() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let glow = effect("stylize.outerGlow", serde_json::json!({"mode": "normal", "opacity": 100, "blur": 20}));
    let blur = effect("blur.gaussian", serde_json::json!({"radius": 20}));
    let feather = effect("stylize.feather", serde_json::json!({"radius": 5}));
    let cases = [("Outer Glow", vec![glow], true), ("blur then Feather", vec![blur, feather.clone()], true), ("Feather", vec![feather], false)];
    for (case, carried, reaches) in cases {
        let mut d = clipping_layer_with("pathfinder.divide");
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.set_clips(false);
        layer.appearance.effects.extend(carried);
        layer.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveV": 200, "copies": 1})));
        let mut renderer = Renderer::new();
        let image = renderer.render(&d, 600, 300, Affine::IDENTITY, &RenderOptions::default());
        for (x, paints) in [(75_u32, true), (104, reaches), (300, false)] {
            assert_eq!(drawn_pixels(&image, x..x + 20, 200..300) > 0, paints, "{case}: whether the copy paints from x {x}");
            let on = renderer.art_bounds_on(&d, Rect::new(f64::from(x), 200.0, f64::from(x + 20), 300.0));
            assert_eq!(on.is_some(), paints, "{case}: art bounds from x {x}: {on:?}");
        }
    }
}

/// Radial Blur smears the pieces of a layer towards and away from the center of the whole art, so the
/// layer counts as one box.
#[test]
fn artboard_bounds_measure_a_radial_blur_of_a_layers_pieces_as_one_box() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let mut d = clipping_layer_with("pathfinder.divide");
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.set_clips(false);
    layer.appearance.effects.extend([
        effect("distort.transform", serde_json::json!({"moveV": 200})),
        effect("blur.radial", serde_json::json!({"amount": 100, "method": "zoom"})),
    ]);
    let mut renderer = Renderer::new();
    let image = renderer.render(&d, 600, 300, Affine::IDENTITY, &RenderOptions::default());
    assert!(drawn_pixels(&image, 110..150, 200..300) > 0, "the blur paints past the piece");
    let on = renderer.art_bounds_on(&d, Rect::new(110.0, 200.0, 150.0, 300.0));
    assert!(on.is_some_and(|b| b.x0 < 1.0 && b.x1 > 599.0), "the layer is one box: {on:?}");
}

/// An original and its copy each carry Radial Blur around their own pieces.
#[test]
fn artboard_bounds_measure_radial_blur_around_each_layer_copy() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let mut d = clipping_layer_with("pathfinder.divide");
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.set_clips(false);
    layer.appearance.effects.extend([
        effect("blur.radial", serde_json::json!({"amount": 100, "method": "zoom"})),
        effect("distort.transform", serde_json::json!({"moveV": 1000, "copies": 1})),
    ]);
    let mut renderer = Renderer::new();
    let image = renderer.render(&d, 600, 1100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(drawn_pixels(&image, 0..600, 450..550), 0, "nothing paints between the original and the copy");
    let gap = Rect::new(0.0, 450.0, 600.0, 550.0);
    assert!(renderer.art_bounds_on(&d, gap).is_none(), "the gap has no art");
    for y in [0, 1000] {
        assert!(drawn_pixels(&image, 110..150, y..y + 100) > 0, "the blur paints past the piece at y {y}");
        let beside = Rect::new(110.0, f64::from(y), 150.0, f64::from(y + 100));
        let on = renderer.art_bounds_on(&d, beside);
        assert!(on.is_some_and(|b| b.x0 < 1.0 && b.x1 > 599.0), "the blur at y {y} counts as one box: {on:?}");
    }
}

/// The image of a transparent Rasterize paints whole pixels: at 4 pixels per inch, 18 pt wide from
/// x 0, the one that the piece's edge at x 100 lies in ends at x 108, and the last one at x 612.
#[test]
fn artboard_bounds_hold_the_whole_pixels_of_a_transparent_rasterize() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let mut d = clipping_layer_with("pathfinder.divide");
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.set_clips(false);
    layer.appearance.effects.extend([
        effect("distort.transform", serde_json::json!({"moveV": 200})),
        effect("rasterize", serde_json::json!({"background": "transparent", "useDocumentResolution": false, "resolution": 4})),
    ]);
    let mut renderer = Renderer::new();
    let image = renderer.render(&d, 640, 300, Affine::IDENTITY, &RenderOptions::default());
    for (x, paints) in [(102_u32, true), (109, false), (300, false), (606, true), (613, false)] {
        assert_eq!(drawn_pixels(&image, x..x + 5, 200..300) > 0, paints, "whether the image paints from x {x}");
        let on = renderer.art_bounds_on(&d, Rect::new(f64::from(x), 200.0, f64::from(x + 5), 300.0));
        assert_eq!(on.is_some(), paints, "art bounds from x {x}: {on:?}");
    }
}

/// With anti-aliasing off, the image pixel from x 594 to 612 is empty: the piece ends at x 600, before
/// that pixel's center at x 603.
#[test]
fn artboard_bounds_hold_only_center_covered_pixels_of_a_hard_edged_rasterize() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let mut d = clipping_layer_with("pathfinder.divide");
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.set_clips(false);
    layer.appearance.effects.extend([
        effect("distort.transform", serde_json::json!({"moveV": 200})),
        effect("rasterize", serde_json::json!({"background": "transparent", "useDocumentResolution": false, "resolution": 4, "antiAlias": "none"})),
    ]);

    let mut renderer = Renderer::new();
    let image = renderer.render(&d, 640, 300, Affine::IDENTITY, &RenderOptions::default());
    for (x, paints) in [(588_u32, true), (597, false)] {
        let board = Rect::new(f64::from(x), 225.0, f64::from(x + 2), 275.0);
        assert_eq!(drawn_pixels(&image, x..x + 2, 225..275) > 0, paints, "hard-edged pixels at x {x}");
        let bounds = renderer.art_bounds_on(&d, board);
        assert_eq!(bounds.is_some(), paints, "hard-edged bounds on the board at x {x}: {bounds:?}");
    }
}

/// Create Clipping Mask clips the white image to the outline of each member, and Inner Glow fills
/// that outline, so the unpainted rectangle at x 0 to 100 has paint, and the gap is empty.
#[test]
fn artboard_bounds_hold_a_white_image_and_an_inner_glow_in_an_unpainted_member() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    for fill in [
        effect("rasterize", serde_json::json!({"background": "white", "clippingMask": true, "addAround": 600})),
        effect("stylize.innerGlow", serde_json::json!({"mode": "normal", "opacity": 100, "blur": 10, "source": "center"})),
    ] {
        let id = fill.id.clone();
        let mut d = clipping_layer_with("pathfinder.divide");
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.set_clips(false);
        let piece = Arc::make_mut(&mut layer.children_mut().unwrap()[1]);
        *piece.appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
        layer.appearance.effects.extend([effect("distort.transform", serde_json::json!({"moveV": 200})), fill]);
        let mut renderer = Renderer::new();
        let image = renderer.render(&d, 600, 300, Affine::IDENTITY, &RenderOptions::default());
        for (x, paints) in [(20_u32, true), (300, false), (550, true)] {
            assert_eq!(drawn_pixels(&image, x..x + 10, 225..275) > 0, paints, "{id}: whether it paints from x {x}");
            let on = renderer.art_bounds_on(&d, Rect::new(f64::from(x), 225.0, f64::from(x + 10), 275.0));
            assert_eq!(on.is_some(), paints, "{id}: art bounds from x {x}: {on:?}");
        }
    }
}

/// Only the last 16 Rasterize effects of a layer are drawn, so the white image of an earlier one does
/// not make the layer one box.
#[test]
fn artboard_bounds_leave_out_a_white_rasterize_past_the_drawn_ones() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    for (later, white_draws) in [(15, true), (16, false)] {
        let mut d = clipping_layer_with("pathfinder.divide");
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.set_clips(false);
        layer.appearance.effects.extend([
            effect("distort.transform", serde_json::json!({"moveV": 200})),
            effect("rasterize", serde_json::json!({"background": "white"})),
        ]);
        let clear = effect("rasterize", serde_json::json!({"background": "transparent"}));
        layer.appearance.effects.extend(std::iter::repeat_n(clear, later));
        let on = crate::encode::art_bounds_on(&d, Rect::new(300.0, 200.0, 350.0, 300.0));
        assert_eq!(on.is_some(), white_draws, "{later} later Rasterize effects: art bounds in the gap: {on:?}");
    }
}

/// A clip group's own Pathfinder effect does not run, so the group goes on clipping what it holds with
/// another effect beside it too.
#[test]
fn a_clip_group_with_a_pathfinder_effect_still_clips_with_another_effect() {
    for (case, mut d) in clipping_layers_beside_other_effects("pathfinder.divide").into_iter().take(3) {
        let id = d.alloc_id();
        let layer = Arc::make_mut(&mut d.layers[0]);
        let mut g = Node::new(id, NodeKind::Group { children: std::mem::take(layer.children_mut().unwrap()), clip: true });
        g.appearance = layer.appearance.clone();
        layer.appearance.effects.clear();
        layer.set_clips(false);
        layer.children_mut().unwrap().push(Arc::new(g));
        let r = Renderer::new().render(&d, 600, 110, Affine::IDENTITY, &RenderOptions::default());
        assert_eq!(r.pixel(25, 50), BLACK, "{case}: inside the clipping path");
        assert_eq!(drawn_pixels(&r, 55..600, 0..110), 0, "{case}: outside the clipping path");
    }
}

#[test]
fn artboard_bounds_transformed_clipping_trap_excludes_the_masks_fill_shadow() {
    let mut d = clipping_layer_with("pathfinder.trap");
    let layer = Arc::make_mut(&mut d.layers[0]);
    let mask = Arc::make_mut(&mut layer.children_mut().unwrap()[0]);
    mask.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 10.0).into();
    mask.appearance.fill_mut().unwrap().effects.push(vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 300, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"}),
        visible: true,
    });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 200}),
        visible: true,
    });
    let mut renderer = Renderer::new();
    let image = renderer.render(&d, 600, 400, Affine::IDENTITY, &RenderOptions::default());
    assert!((0..50).any(|x| (200..300).any(|y| image.pixel(x, y)[3] > 0)), "the transformed clipping layer draws on the moved rows");
    assert!((300..350).all(|x| (200..300).all(|y| image.pixel(x, y)[3] == 0)), "the mask clips away its fill's distant shadow on the moved rows");
    let board = Rect::new(300.0, 200.0, 350.0, 300.0);
    let on = crate::encode::art_bounds_on(&d, board);
    let cached = renderer.art_bounds_on(&d, board);
    assert!(on.is_none(), "the free entry point excludes the mask's clipped fill shadow: {on:?}");
    assert!(cached.is_none(), "the Renderer entry point excludes the mask's clipped fill shadow: {cached:?}");
    assert_eq!(on, cached, "both entry points exclude the mask's clipped fill shadow");
}

#[test]
fn artboard_bounds_transformed_clipping_trap_keeps_the_mask_strokes_shadow() {
    transformed_clipping_trap_keeps_the_mask_strokes_shadow(true);
}

#[test]
fn artboard_bounds_transformed_clipping_trap_keeps_the_unbaked_mask_strokes_shadow() {
    transformed_clipping_trap_keeps_the_mask_strokes_shadow(false);
}

fn transformed_clipping_trap_keeps_the_mask_strokes_shadow(color_adjustment: bool) {
    let mut d = clipping_layer_with("pathfinder.trap");
    let layer = Arc::make_mut(&mut d.layers[0]);
    let mask = Arc::make_mut(&mut layer.children_mut().unwrap()[0]);
    mask.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0).into();
    if color_adjustment {
        // The color adjustment keeps the clipping object on the baking path after its layer moves it.
        mask.appearance.effects.push(vectorcraft_doc::Effect {
            id: "adjust.brightnessContrast".into(),
            params: serde_json::json!({}),
            visible: true,
        });
    }
    mask.appearance.stroke_mut().unwrap().effects.push(vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 100, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"}),
        visible: true,
    });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 200}),
        visible: true,
    });
    let art = crate::effects::evaluate_container(Some(&d), &d.layers[0]).unwrap();
    let clip = &art.children().unwrap()[0];
    assert!(art.clips(), "the transformed Trap layer keeps its clip");
    assert!(matches!(clip.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }), "the transformed mask keeps its path geometry");
    assert_eq!(crate::effects::needs_bake(clip), color_adjustment, "only the color adjustment makes the evaluated clip need baking");
    assert!(clip.clip_paint().stroke.is_some(), "the clipping object paints a stroke outside the clip");
    let mut renderer = Renderer::new();
    let image = renderer.render(&d, 600, 400, Affine::IDENTITY, &RenderOptions::default());
    let mut without_shadow = d.clone();
    let layer = Arc::make_mut(&mut without_shadow.layers[0]);
    Arc::make_mut(&mut layer.children_mut().unwrap()[0]).appearance.stroke_mut().unwrap().effects.clear();
    let plain = renderer.render(&without_shadow, 600, 400, Affine::IDENTITY, &RenderOptions::default());
    // Past x 60 the clip and its 10-point stroke draw nothing, so a pixel there that only the shadow draws is outside both.
    let shadow_pixel = (61..600).find_map(|x| (0..400).find(|&y| image.pixel(x, y)[3] > 0 && plain.pixel(x, y)[3] == 0).map(|y| (x, y)));
    let (x, y) = shadow_pixel.expect("the clipping stroke's shadow draws outside the clip and its stroke");
    let board = Rect::new(f64::from(x), f64::from(y), f64::from(x) + 1.0, f64::from(y) + 1.0);
    let on = crate::encode::art_bounds_on(&d, board);
    let cached = renderer.art_bounds_on(&d, board);
    assert!(on.is_some(), "the free entry point includes an artboard reached only by the clipping stroke's shadow: {on:?}");
    assert!(cached.is_some(), "the Renderer entry point includes an artboard reached only by the clipping stroke's shadow: {cached:?}");
    assert_eq!(on, cached, "both entry points include the clipping stroke's own shadow");
}

#[test]
fn artboard_bounds_copied_gradient_clip_does_not_paint_member_strokes() {
    let mut d = clipping_layer_with("pathfinder.trap");
    let layer = Arc::make_mut(&mut d.layers[0]);
    Arc::make_mut(&mut layer.children_mut().unwrap()[0]).appearance =
        Appearance::basic(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default()))), Paint::solid(Color::BLACK), 40.0)
            .into();
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 300, "copies": 1}),
        visible: true,
    });
    let image = Renderer::new().render(&d, 600, 100, Affine::IDENTITY, &RenderOptions::default());
    assert!(image.pixel(25, 50)[3] > 0 && image.pixel(325, 50)[3] > 0, "both gradient clip placements draw inside their geometry");
    for x in [55_u32, 355] {
        assert_eq!(drawn_pixels(&image, x..x + 10, 20..80), 0, "the copied gradient clip leaves its member stroke reach clear");
    }
    let art = crate::effects::evaluate_container(Some(&d), &d.layers[0]).unwrap();
    let clip = &art.children().unwrap()[0];
    assert!(matches!(clip.kind, NodeKind::Group { clip: false, .. }), "the gradient clip copies form a geometry group");
    assert!(clip.clip_paint().stroke.is_none(), "the evaluated clip group paints no member strokes");
    let mut renderer = Renderer::new();
    for x in [55.0, 355.0] {
        let board = Rect::new(x, 20.0, x + 10.0, 80.0);
        let on = crate::encode::art_bounds_on(&d, board);
        assert_eq!(on, renderer.art_bounds_on(&d, board), "both entry points measure the copied clip's geometry");
        assert!(on.is_none(), "unpainted copied clip strokes give no art bounds: {board:?}: {on:?}");
    }
    for x in [0.0, 300.0] {
        let board = Rect::new(x, 20.0, x + 50.0, 80.0);
        let on = crate::encode::art_bounds_on(&d, board);
        assert_eq!(on, renderer.art_bounds_on(&d, board), "both entry points retain the copied clipping geometry");
        assert!(on.is_some_and(|b| b.x0 >= x && b.x1 <= x + 50.0), "each copied clipping region keeps its own geometry bounds: {on:?}");
    }
}

#[test]
fn artboard_bounds_clipping_add_uses_the_results_transform_reference_box() {
    let mut d = clipping_layer_with("pathfinder.add");
    Arc::make_mut(&mut d.layers[0]).appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"scaleH": 50, "scaleV": 50}),
        visible: true,
    });
    let board = Rect::new(15.0, 30.0, 35.0, 70.0);
    let image = Renderer::new().render(&d, 600, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(drawn_pixels(&image, 15..35, 30..70), 0, "scaling the Add result leaves the original clip's center clear");
    assert!(drawn_columns(&image).is_some(), "the scaled Add result draws elsewhere");
    let on = crate::encode::art_bounds_on(&d, board);
    assert_eq!(on, Renderer::new().art_bounds_on(&d, board), "both entry points use the evaluated reference box");
    assert!(on.is_none(), "the clip is not measured with a different Transform reference box: {on:?}");
}

#[test]
fn artboard_bounds_empty_clipping_intersect_keeps_crop_marks() {
    let marks = || vectorcraft_doc::Effect { id: "cropMarks".into(), params: serde_json::json!({}), visible: true };
    // Marks after the effects go around what those leave, which is nothing here.
    let mut d = clipping_layer_with("pathfinder.intersect");
    let down = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveV": 200}), visible: true };
    Arc::make_mut(&mut d.layers[0]).appearance.effects.extend([down, marks()]);
    let image = Renderer::new().render(&d, 700, 400, Affine::translate((50.0, 50.0)), &RenderOptions::default());
    assert_eq!(drawn_pixels(&image, 0..700, 0..400), 0, "no marks around an empty result");
    let page = Rect::new(-50.0, -50.0, 650.0, 350.0);
    let on = crate::encode::art_bounds_on(&d, page);
    assert_eq!((on, Renderer::new().art_bounds_on(&d, page)), (None, None), "both entry points find nothing drawn");

    // Marks before Intersect go around the members, and still draw.
    let mut d = clipping_layer_with("pathfinder.intersect");
    Arc::make_mut(&mut d.layers[0]).appearance.effects.insert(0, marks());
    let art = crate::effects::evaluate_container(Some(&d), &d.layers[0]).unwrap();
    assert!(art.children().unwrap().is_empty(), "Intersect leaves no evaluated members");
    let image = Renderer::new().render(&d, 700, 400, Affine::translate((50.0, 50.0)), &RenderOptions::default());
    let mark = (20..42).find_map(|x| (48..52).find(|&y| image.pixel(x, y)[3] > 0).map(|y| (x, y)));
    let (x, y) = mark.expect("Crop Marks draws to the left of the original clip");
    let board = Rect::new(f64::from(x) - 50.0, f64::from(y) - 50.0, f64::from(x) - 49.0, f64::from(y) - 49.0);
    let on = crate::encode::art_bounds_on(&d, board);
    assert_eq!(on, Renderer::new().art_bounds_on(&d, board), "both entry points include marks around an empty result");
    assert!(on.is_some(), "an artboard over only Crop Marks has art bounds even when Intersect is empty");
}

#[test]
fn artboard_bounds_copied_gradient_add_contours_leave_the_gap_empty() {
    for retained in [false, true] {
        let mut d = Document::new(600.0, 400.0);
        let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default())));
        let mut children = Vec::new();
        for r in [Rect::new(0.0, 0.0, 50.0, 100.0), Rect::new(500.0, 0.0, 600.0, 100.0)] {
            children.push(Arc::new(Node::path(d.alloc_id(), rect(r), Appearance::basic(gradient.clone(), Paint::None, 0.0))));
        }
        let layer = Arc::make_mut(&mut d.layers[0]);
        *layer.children_mut().unwrap() = children;
        layer.appearance.effects.extend([
            vectorcraft_doc::Effect {
                id: if retained { "pathfinder.trap" } else { "pathfinder.add" }.into(),
                params: serde_json::json!({}),
                visible: true,
            },
            vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveV": 200, "copies": 1}), visible: true },
        ]);
        let image = Renderer::new().render(&d, 600, 400, Affine::IDENTITY, &RenderOptions::default());
        assert!(image.pixel(25, 250)[3] > 0 && image.pixel(550, 250)[3] > 0, "both copied contours draw: retained {retained}");
        assert_eq!(drawn_pixels(&image, 200..300, 200..300), 0, "the copied contours leave a clear gap");
        let mut renderer = Renderer::new();
        for (board, has_art) in [(Rect::new(200.0, 200.0, 300.0, 300.0), false), (Rect::new(0.0, 200.0, 50.0, 300.0), true)] {
            let on = crate::encode::art_bounds_on(&d, board);
            assert_eq!(on, renderer.art_bounds_on(&d, board), "both entry points test copied gradient contours separately");
            assert_eq!(on.is_some(), has_art, "only drawn copied gradient contours have art bounds: retained {retained}, {board:?}: {on:?}");
            if has_art {
                assert!(on.is_some_and(|b| b.x1 <= 50.0 && b.y0 >= 200.0), "one copied contour excludes the other contours and placements: {on:?}");
            }
        }
    }
}

#[test]
fn artboard_bounds_retained_compound_stays_whole_after_transform() {
    for (copies, gradient) in [(0, false), (1, false), (1, true)] {
        let mut d = Document::new(800.0, 400.0);
        let children = [Rect::new(0.0, 0.0, 50.0, 100.0), Rect::new(200.0, 0.0, 250.0, 100.0)]
            .into_iter()
            .map(|r| path(&mut d, rect(r), FillRule::NonZero))
            .collect();
        let mut compound = Node::new(d.alloc_id(), NodeKind::Compound { children, rule: FillRule::NonZero });
        let fill =
            if gradient { Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default()))) } else { Paint::solid(Color::BLACK) };
        compound.appearance = Appearance::basic(fill, Paint::None, 0.0).into();
        d.insert(Some(d.layers[0].id), 0, compound).unwrap();
        Arc::make_mut(&mut d.layers[0]).appearance.effects.extend([
            vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true },
            vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveV": 200, "copies": copies}), visible: true },
        ]);
        let board = Rect::new(0.0, 200.0, 50.0, 300.0);
        let on = crate::encode::art_bounds_on(&d, board);
        assert_eq!(on, Renderer::new().art_bounds_on(&d, board), "both entry points keep retained objects whole");
        assert!(on.is_some_and(|b| b.x1 >= 250.0), "a retained compound includes its other contour: {on:?}");
        if gradient {
            assert!(on.is_some_and(|b| b.y0 >= 200.0 && b.y1 <= 300.0), "a retained compound excludes its other placements: {on:?}");
        }
    }
}

#[test]
fn artboard_bounds_transformed_trap_keeps_a_retained_paths_own_shadow() {
    let mut d = Document::new(400.0, 400.0);
    let mut retained =
        Node::path(d.alloc_id(), rect(Rect::new(20.0, 20.0, 60.0, 60.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    retained.appearance.effects.extend([
        vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 20}), visible: true },
        vectorcraft_doc::Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({"x": 100, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"}),
            visible: true,
        },
    ]);
    let layer_id = d.layers[0].id;
    d.insert(Some(layer_id), 0, retained).unwrap();
    Arc::make_mut(&mut d.layers[0]).appearance.effects.extend([
        vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true },
        vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveV": 200}), visible: true },
    ]);
    let mut renderer = Renderer::new();
    let image = renderer.render(&d, 400, 400, Affine::IDENTITY, &RenderOptions::default());
    let mut without_shadow = d.clone();
    let layer = Arc::make_mut(&mut without_shadow.layers[0]);
    Arc::make_mut(&mut layer.children_mut().unwrap()[0]).appearance.effects.retain(|e| e.id != "stylize.dropShadow");
    let plain = renderer.render(&without_shadow, 400, 400, Affine::IDENTITY, &RenderOptions::default());
    let plain_bounds = crate::encode::art_bounds(&without_shadow).expect("the retained path draws without its shadow");
    let shadow_pixel = (0..400)
        .find_map(|x| (0..400).find(|&y| f64::from(x) > plain_bounds.x1 && image.pixel(x, y)[3] > 0 && plain.pixel(x, y)[3] == 0).map(|y| (x, y)));
    let (x, y) = shadow_pixel.expect("the retained path's shadow draws beyond its transformed geometry");
    let board = Rect::new(f64::from(x), f64::from(y), f64::from(x) + 1.0, f64::from(y) + 1.0);
    let on = crate::encode::art_bounds_on(&d, board);
    let cached = renderer.art_bounds_on(&d, board);
    assert!(on.is_some(), "the free entry point includes an artboard reached only by the retained path's shadow: {on:?}");
    assert!(cached.is_some(), "the Renderer entry point includes an artboard reached only by the retained path's shadow: {cached:?}");
    assert_eq!(on, cached, "both entry points keep the retained path's own shadow");
}

#[test]
fn artboard_bounds_transformed_trap_keeps_a_retained_paths_appearance_rows_together() {
    let mut d = Document::new(400.0, 400.0);
    let mut retained = Node::path(
        d.alloc_id(),
        rect(Rect::new(20.0, 20.0, 60.0, 60.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 10.0),
    );
    retained.appearance.stroke_mut().unwrap().effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 300}),
        visible: true,
    });
    let layer_id = d.layers[0].id;
    d.insert(Some(layer_id), 0, retained).unwrap();
    Arc::make_mut(&mut d.layers[0]).appearance.effects.extend([
        vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true },
        vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveV": 200}), visible: true },
    ]);
    let mut renderer = Renderer::new();
    let image = renderer.render(&d, 400, 400, Affine::IDENTITY, &RenderOptions::default());
    assert!(image.pixel(40, 240)[3] > 0, "the retained path's fill draws on the moved rows");
    assert!(image.pixel(318, 240)[3] > 0, "the retained path's translated stroke draws on the moved rows");
    assert_eq!(image.pixel(40, 40), CLEAR, "the layer moves the fill away from its original rows");
    assert_eq!(image.pixel(318, 40), CLEAR, "the layer moves the translated stroke away from its original rows");
    let board = Rect::new(30.0, 230.0, 50.0, 250.0);
    let on = crate::encode::art_bounds_on(&d, board);
    let cached = renderer.art_bounds_on(&d, board);
    assert!(on.is_some_and(|b| b.x1 >= 360.0), "the free entry point includes the moved stroke when only the fill overlaps the artboard: {on:?}");
    assert!(
        cached.is_some_and(|b| b.x1 >= 360.0),
        "the Renderer entry point includes the moved stroke when only the fill overlaps the artboard: {cached:?}"
    );
    assert_eq!(on, cached, "both entry points keep the retained path's appearance rows together");
}

#[test]
fn artboard_bounds_transformed_clipping_trap_keeps_outer_shadow() {
    let mut d = clipping_layer_with("pathfinder.trap");
    Arc::make_mut(&mut d.layers[0]).appearance.effects.extend([
        vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveV": 200}), visible: true },
        vectorcraft_doc::Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({"x": 100, "y": 0, "blur": 0, "opacity": 100, "mode": "normal"}),
            visible: true,
        },
    ]);
    let image = Renderer::new().render(&d, 600, 400, Affine::IDENTITY, &RenderOptions::default());
    assert!(image.pixel(125, 250)[3] > 0, "the outer shadow draws beyond the transformed clip");
    let board = Rect::new(110.0, 220.0, 140.0, 280.0);
    let on = crate::encode::art_bounds_on(&d, board);
    assert_eq!(on, Renderer::new().art_bounds_on(&d, board), "both entry points include the outer shadow");
    assert!(on.is_some(), "an artboard reached only by the outer shadow has art bounds");
}

#[test]
fn artboard_bounds_group_clip_does_not_paint_member_strokes() {
    let mut d = clipping_layer_with("pathfinder.trap");
    let mask = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 40.0));
    let group = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(mask)]));
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.children_mut().unwrap()[0] = group;
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 200}),
        visible: true,
    });
    let board = Rect::new(55.0, 220.0, 65.0, 280.0);
    let image = Renderer::new().render(&d, 600, 400, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(drawn_pixels(&image, 55..65, 220..280), 0, "the group's mask strokes do not paint outside its geometry");
    let on = crate::encode::art_bounds_on(&d, board);
    assert_eq!(on, Renderer::new().art_bounds_on(&d, board), "both entry points use the group's clipping geometry");
    assert!(on.is_none(), "unpainted group mask strokes give no art bounds: {on:?}");
}

#[test]
fn a_clipping_trap_layers_export_bounds_leave_out_hidden_art_in_a_retained_group() {
    let mut d = Document::new(600.0, 100.0);
    let clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    let visible = Node::path(d.alloc_id(), rect(Rect::new(10.0, 0.0, 40.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut hidden =
        Node::path(d.alloc_id(), rect(Rect::new(500.0, 0.0, 600.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    hidden.visible = false;
    let group = Node::group(d.alloc_id(), vec![Arc::new(visible), Arc::new(hidden)]);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, clip).unwrap();
    d.insert(Some(l), 1, group).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.set_clips(true);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });

    let art = crate::encode::art_bounds(&d);
    assert!(art.is_some_and(|b| b.x1 <= 50.0), "export bounds leave out the retained group's distant hidden rectangle: {art:?}");
    let on = Renderer::new().art_bounds_on(&d, Rect::new(450.0, 0.0, 650.0, 100.0));
    assert!(on.is_none(), "an artboard over only the retained group's hidden rectangle has no art bounds: {on:?}");
}

#[test]
fn a_clipping_trap_layers_export_bounds_leave_out_a_retained_shaper_groups_source_art() {
    for (clips, move_y) in [(true, 0.0), (false, 200.0), (true, 200.0)] {
        for face_right in [40.0_f64, 140.0] {
            let mut d = Document::new(600.0, 100.0);
            let clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
            let source = Node::path(d.alloc_id(), rect(Rect::new(500.0, 10.0, 600.0, 90.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
            let mut sources = Node::group(d.alloc_id(), vec![Arc::new(source)]);
            sources.name = Some(vectorcraft_doc::shaper::SOURCES.into());
            let face = Node::path(
                d.alloc_id(),
                rect(Rect::new(10.0, 10.0, face_right, 90.0)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            );
            let mut shaper = Node::group(d.alloc_id(), vec![Arc::new(sources), Arc::new(face)]);
            shaper.extras_mut().shaper = Some(Box::default());
            let l = d.layers[0].id;
            d.insert(Some(l), 0, clip).unwrap();
            d.insert(Some(l), 1, shaper).unwrap();
            let layer = Arc::make_mut(&mut d.layers[0]);
            layer.set_clips(clips);
            layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });

            if move_y != 0.0 {
                layer.appearance.effects.push(vectorcraft_doc::Effect {
                    id: "distort.transform".into(),
                    params: serde_json::json!({"moveV": move_y}),
                    visible: true,
                });
            }

            // A clipping Trap layer keeps its clip; other Trap results keep the whole face.
            let painted_right = if clips { face_right.min(50.0) } else { face_right };
            let symbols = d.symbol_boxes();
            let fits = |b: Option<Rect>| b.is_some_and(|b| b.x0 >= 0.0 && b.x0 <= 10.0 && b.x1 >= painted_right && b.x1 <= painted_right.max(50.0));
            let art = crate::encode::art_bounds(&d);
            assert!(fits(art), "export bounds include the face and leave out the Shaper source art: {art:?}");
            let kept = Renderer::new().effect_bounds(&symbols, &d.layers[0]);
            assert!(fits(kept), "a renderer's effect bounds leave out the Shaper source art: {kept:?}");
            let on = Renderer::new().art_bounds_on(&d, Rect::new(0.0, move_y, 600.0, 100.0 + move_y));
            assert!(fits(on), "Fit to Artwork Bounds leaves out the Shaper source art: {on:?}");
            let face_board = Rect::new(60.0, 10.0 + move_y, 130.0, 90.0 + move_y);
            let on_face = crate::encode::art_bounds_on(&d, face_board);
            assert_eq!(on_face, Renderer::new().art_bounds_on(&d, face_board), "both Fit entry points measure the first face");
            assert_eq!(on_face.is_some(), painted_right > 50.0, "only a visible face past the clip gives this board art: {on_face:?}");
            let source_board = Rect::new(510.0, 10.0 + move_y, 590.0, 90.0 + move_y);
            assert!(crate::encode::art_bounds_on(&d, source_board).is_none(), "the source alone gives no export bounds");
            assert!(Renderer::new().art_bounds_on(&d, source_board).is_none(), "the source alone gives no cached Fit bounds");
            let mut outer = Node::group(d.alloc_id(), vec![d.layers[0].clone()]);
            outer.appearance.effects.push(vectorcraft_doc::Effect {
                id: "stylize.dropShadow".into(),
                params: serde_json::json!({"x": 0, "y": 0, "blur": 0}),
                visible: true,
            });
            let outer = Arc::new(outer);
            let symbols = d.symbol_boxes();
            for bounds in [
                crate::effect_bounds(&symbols, &outer),
                Renderer::new().effect_bounds(&symbols, &outer),
                crate::drawn_bounds(&d, &outer),
                crate::encode::drawn_bounds(&symbols, &outer),
            ] {
                assert!(fits(bounds), "a shadow ancestor also leaves out the transparent Shaper source art: {bounds:?}");
            }
        }
    }
}

#[test]
fn a_view_of_only_the_art_a_clipping_layer_hides_draws_the_pathfinder_result_made_from_it() {
    // Add unites the clipping path and both rectangles; Minus Back keeps the front rectangle at
    // x 500 to 600 less the shapes behind it. Neither result is clipped by the layer's clip.
    for (id, x) in [("pathfinder.add", 60.0), ("pathfinder.add", 520.0), ("pathfinder.minusBack", 520.0)] {
        let d = clipping_layer_with(id);
        let r = Renderer::new().render(&d, 40, 100, Affine::translate((-x, 0.0)), &RenderOptions::default());
        assert_eq!(r.pixel(20, 50), BLACK, "{id}: a fresh renderer draws the result at x {}, past the clip", x + 20.0);
    }
}

#[test]
fn a_narrow_outline_view_draws_an_unpainted_pathfinder_result_past_a_layers_clip() {
    let mut d = clipping_layer_with("pathfinder.divide");
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects[0].params = serde_json::json!({"removeUnpainted": false});
    let NodeKind::Layer { children, .. } = &mut layer.kind else { panic!("a layer") };
    Arc::make_mut(&mut children[2]).appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    let layer = d.layers[0].clone();
    let symbols = d.symbol_boxes();
    let reaches = |b: Option<Rect>| b.is_some_and(|b| b.x1 >= 600.0);
    assert!(reaches(crate::fx::cull_bounds(&symbols, &layer)), "viewport bounds include the unpainted result");
    assert!(!reaches(crate::bounds::drawn_bounds(&d, &layer)), "Rasterize leaves out the unpainted result");
    assert!(!reaches(crate::encode::drawn_bounds(&symbols, &layer)), "export bounds leave out the unpainted result");
    assert!(!reaches(Renderer::new().art_bounds_on(&d, Rect::new(0.0, 0.0, 600.0, 100.0))), "artboard bounds leave out the unpainted result");

    // The view crosses the far rectangle's left edge and excludes the clip and painted result.
    // Outline view draws the layer's members without its Pathfinder effect.
    let opts = RenderOptions { outline: true, background: None, ..Default::default() };
    let r = Renderer::new().render(&d, 20, 20, Affine::translate((-490.0, -40.0)), &opts);
    assert!((8..=11).any(|x| r.pixel(x, 10)[3] > 0), "the far rectangle's outline draws at x 500");
    assert_eq!(r.pixel(3, 10), CLEAR, "the outline leaves the surrounding view transparent");
}

/// Outline view draws the members of a clipping layer whole, past its clip, so a view that holds
/// only a member's part past the clip draws it.
#[test]
fn a_narrow_outline_view_draws_a_clipping_layers_member_past_the_clip() {
    let mut d = clipping_layer_with("pathfinder.divide");
    Arc::make_mut(&mut d.layers[0]).appearance.effects.clear();
    let opts = RenderOptions { outline: true, background: None, ..Default::default() };
    let r = Renderer::new().render(&d, 20, 20, Affine::translate((-490.0, -40.0)), &opts);
    assert!((8..=11).any(|x| r.pixel(x, 10)[3] > 0), "the far rectangle's outline draws at x 500");
    assert_eq!(r.pixel(3, 10), CLEAR, "the outline leaves the surrounding view transparent");
}

/// The clipping layer above, with its Pathfinder effect, as a sublayer whose Preview is off in a
/// group with a Drop Shadow effect, in a layer drawn in Preview: the group's cull bounds take in
/// the sublayer's members past the clip, which it draws in outline without the effect.
#[test]
fn a_group_with_a_drop_shadow_measures_an_outlined_clipping_sublayers_members_past_the_clip() {
    let mut d = clipping_layer_with("pathfinder.divide");
    let layer = Arc::make_mut(&mut d.layers[0]);
    let mut sub = layer.clone();
    layer.appearance.effects.clear();
    if let NodeKind::Layer { children, clip, .. } = &mut layer.kind {
        children.clear();
        *clip = false;
    }
    if let NodeKind::Layer { preview, .. } = &mut sub.kind {
        *preview = false;
    }
    sub.id = d.alloc_id();
    let shadow = serde_json::json!({"x": 0, "y": 0, "blur": 0, "opacity": 0});
    let mut g = Node::group(d.alloc_id(), vec![Arc::new(sub)]);
    g.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: shadow, visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, g).unwrap();
    let opts = RenderOptions { background: None, ..Default::default() };
    let r = Renderer::new().render(&d, 20, 20, Affine::translate((-490.0, -40.0)), &opts);
    assert!((8..=11).any(|x| r.pixel(x, 10)[3] > 0), "the far rectangle's outline draws at x 500");
    assert_eq!(r.pixel(3, 10), CLEAR, "the outline leaves the surrounding view transparent");
}

/// A template sublayer in a clipping layer drawn in Outline view is drawn in Preview, with its
/// effects: a rectangle at x 0 to 100 that a Transform effect moves 500 points right is drawn at
/// x 500, in a view that holds only that part of the document.
#[test]
fn an_outlined_clipping_layer_measures_a_template_sublayer_with_its_effects() {
    let mut d = Document::new(600.0, 100.0);
    let l = d.layers[0].id;
    let clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    d.insert(Some(l), 0, clip).unwrap();
    let mut r = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    r.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 500}), visible: true });
    let mut sub = Node::layer(d.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(1));
    if let NodeKind::Layer { children, template, .. } = &mut sub.kind {
        children.push(Arc::new(r));
        *template = true;
    }
    d.insert(Some(l), 1, sub).unwrap();
    if let NodeKind::Layer { clip, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind {
        *clip = true;
    }
    let opts = RenderOptions { outline: true, background: None, ..Default::default() };
    let r = Renderer::new().render(&d, 20, 20, Affine::translate((-490.0, -40.0)), &opts);
    assert!(r.pixel(15, 10)[3] > 0, "the moved rectangle draws at x 505");
}

/// In Outline view, an instance of a symbol whose art a Transform effect moves 500 points right is
/// drawn where it is, and another instance of it in a template layer is drawn in Preview, moved:
/// measuring the first does not leave the second measured without the effect.
#[test]
fn an_outline_view_draws_a_symbols_moved_art_in_a_template_layer_after_an_outlined_instance() {
    let mut d = Document::new(600.0, 100.0);
    let mut art = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 500}), visible: true });
    let group = Node::group(d.alloc_id(), vec![Arc::new(art)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(group) });
    let instance = |d: &mut Document| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Moved".into(), xf: Affine::IDENTITY });
    let l = d.layers[0].id;
    let outlined = instance(&mut d);
    d.insert(Some(l), 0, outlined).unwrap();
    let mut sub = Node::layer(d.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(1));
    let kept = instance(&mut d);
    if let NodeKind::Layer { children, template, .. } = &mut sub.kind {
        children.push(Arc::new(kept));
        *template = true;
    }
    d.insert(Some(l), 1, sub).unwrap();
    let opts = RenderOptions { outline: true, background: None, ..Default::default() };
    let mut r = Renderer::new();
    // A frame of the whole document measures the outlined instance first.
    r.render(&d, 600, 100, Affine::IDENTITY, &opts);
    let view = r.render(&d, 20, 20, Affine::translate((-510.0, -40.0)), &opts);
    assert!(view.pixel(15, 10)[3] > 0, "the template's instance draws its moved art at x 525");
}

/// In Outline view, a template layer in a symbol's art is drawn in Preview, with its effects: an
/// instance whose template layer holds a rectangle that a Transform effect moves 500 points right
/// draws it in a view that holds only where it is moved to.
#[test]
fn an_outline_view_draws_the_moved_art_of_a_template_layer_in_a_symbols_art() {
    let mut d = Document::new(600.0, 100.0);
    let mut art = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 500}), visible: true });
    let mut template = Node::layer(d.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(1));
    if let NodeKind::Layer { children, template, .. } = &mut template.kind {
        children.push(Arc::new(art));
        *template = true;
    }
    let group = Node::group(d.alloc_id(), vec![Arc::new(template)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Kept".into(), art: Arc::new(group) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Kept".into(), xf: Affine::IDENTITY });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, instance).unwrap();
    let opts = RenderOptions { outline: true, background: None, ..Default::default() };
    let view = Renderer::new().render(&d, 20, 20, Affine::translate((-510.0, -40.0)), &opts);
    assert!(view.pixel(15, 10)[3] > 0, "the moved rectangle draws at x 525");
}

/// The same when a Transform effect on the group that holds the template layer moves the art 500
/// points left: Outline view draws the group without its effect, so the rectangle still draws at x
/// 500, although in Preview the two effects leave it at x 0.
#[test]
fn an_outline_view_draws_a_template_layers_moved_art_in_a_symbol_whose_group_moves_it_back() {
    let mut d = Document::new(600.0, 100.0);
    let mut art = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 500}), visible: true });
    let mut template = Node::layer(d.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(1));
    if let NodeKind::Layer { children, template, .. } = &mut template.kind {
        children.push(Arc::new(art));
        *template = true;
    }
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(template)]);
    group.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": -500}),
        visible: true,
    });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Kept".into(), art: Arc::new(group) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Kept".into(), xf: Affine::IDENTITY });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, instance).unwrap();
    let opts = RenderOptions { outline: true, background: None, ..Default::default() };
    let view = Renderer::new().render(&d, 20, 20, Affine::translate((-510.0, -40.0)), &opts);
    assert!(view.pixel(15, 10)[3] > 0, "the moved rectangle draws at x 525");
}

/// The same in an instance scaled to 10%, whose art also holds a rectangle at x 500 to 550 outside
/// the template layer: the instance places the template's rectangle at x 0 to 5 before its effect
/// moves it 500 points right, past the instance's visual bounds, which end at x 55.
#[test]
fn an_outline_view_draws_a_template_layers_moved_art_in_a_scaled_symbol_instance() {
    let mut d = Document::new(600.0, 100.0);
    let mut art = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 500}), visible: true });
    let mut template = Node::layer(d.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(1));
    if let NodeKind::Layer { children, template, .. } = &mut template.kind {
        children.push(Arc::new(art));
        *template = true;
    }
    let fixed = Node::path(d.alloc_id(), rect(Rect::new(500.0, 0.0, 550.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let group = Node::group(d.alloc_id(), vec![Arc::new(template), Arc::new(fixed)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Kept".into(), art: Arc::new(group) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Kept".into(), xf: Affine::scale(0.1) });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, instance).unwrap();
    let opts = RenderOptions { outline: true, background: None, ..Default::default() };
    let view = Renderer::new().render(&d, 20, 20, Affine::translate((-495.0, -5.0)), &opts);
    assert!((5..=10).any(|x| view.pixel(x, 2)[3] > 0), "the moved rectangle draws at x 500 to 505");
}

/// Outline view draws the members of a clip group in a symbol's art whole, past the clip that the
/// instance's visual bounds stop at, so a view that holds only a member past the clip draws it.
#[test]
fn a_narrow_outline_view_draws_a_symbol_clip_groups_member_past_the_clip() {
    let mut d = Document::new(600.0, 100.0);
    let clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    let far = Node::path(d.alloc_id(), rect(Rect::new(500.0, 0.0, 600.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(far)], clip: true });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Clipped".into(), art: Arc::new(group) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: Affine::IDENTITY });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, instance).unwrap();
    let opts = RenderOptions { outline: true, background: None, ..Default::default() };
    let r = Renderer::new().render(&d, 20, 20, Affine::translate((-490.0, -40.0)), &opts);
    assert!((8..=11).any(|x| r.pixel(x, 10)[3] > 0), "the far rectangle's outline draws at x 500");
}

/// The same for a clipping layer with a Pathfinder effect in a symbol's art: Outline view draws
/// its members without the effect, whole, past the clip.
#[test]
fn a_narrow_outline_view_draws_a_symbol_clipping_layers_member_past_the_clip() {
    let mut d = clipping_layer_with("pathfinder.divide");
    let art = Node::group(d.alloc_id(), vec![d.layers[0].clone()]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Clipped".into(), art: Arc::new(art) });
    let mut host = Node::layer(d.alloc_id(), "Host", vectorcraft_doc::LayerColor::Preset(1));
    if let NodeKind::Layer { children, .. } = &mut host.kind {
        children.push(Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Clipped".into(), xf: Affine::IDENTITY })));
    }
    d.layers = vec![Arc::new(host)];
    let opts = RenderOptions { outline: true, background: None, ..Default::default() };
    let r = Renderer::new().render(&d, 20, 20, Affine::translate((-490.0, -40.0)), &opts);
    assert!((8..=11).any(|x| r.pixel(x, 10)[3] > 0), "the far rectangle's outline draws at x 500");
}

/// The same when the template layer is in the art of a symbol whose instance is in the art of the
/// symbol the outlined instance shows.
#[test]
fn an_outline_view_draws_the_moved_art_of_a_template_layer_in_a_nested_symbols_art() {
    let mut d = Document::new(600.0, 100.0);
    let mut art = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    art.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 500}), visible: true });
    let mut template = Node::layer(d.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(1));
    if let NodeKind::Layer { children, template, .. } = &mut template.kind {
        children.push(Arc::new(art));
        *template = true;
    }
    let group = Node::group(d.alloc_id(), vec![Arc::new(template)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Kept".into(), art: Arc::new(group) });
    let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Kept".into(), xf: Affine::IDENTITY });
    let outer = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(outer) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: Affine::IDENTITY });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, instance).unwrap();
    let opts = RenderOptions { outline: true, background: None, ..Default::default() };
    let view = Renderer::new().render(&d, 20, 20, Affine::translate((-510.0, -40.0)), &opts);
    assert!(view.pixel(15, 10)[3] > 0, "the moved rectangle draws at x 525");
}

/// In Outline view the art of a symbol with effects is checked for template layers once, however
/// many of its instances a layer's bounds measure.
#[test]
fn outline_bounds_check_a_symbols_art_for_template_layers_once() {
    let runs = |instances: usize| {
        let mut d = Document::new(600.0, 100.0);
        let mut art =
            Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        art.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveH": 500}),
            visible: true,
        });
        let group = Node::group(d.alloc_id(), vec![Arc::new(art)]);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Moved".into(), art: Arc::new(group) });
        let l = d.layers[0].id;
        for k in 0..instances {
            let xf = Affine::translate((k as f64 * 60.0, 0.0));
            let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Moved".into(), xf });
            d.insert(Some(l), 0, instance).unwrap();
        }
        let symbols = d.symbol_boxes();
        let _outline = crate::placed_document::LayerMode { options: false, outline: true, images: false }.enter();
        assert!(crate::fx::cull_bounds(&symbols, &d.layers[0]).is_some(), "the layer is measured");
        symbols.art_measured()
    };
    assert_eq!(runs(5), runs(1), "measures run on the symbol's art for 5 instances and for 1");
}

#[test]
fn a_narrow_view_draws_a_path_guide_a_clipping_layers_pathfinder_result_keeps() {
    let mut d = clipping_layer_with("pathfinder.trap");
    let layer = Arc::make_mut(&mut d.layers[0]);
    let NodeKind::Layer { children, .. } = &mut layer.kind else { panic!("a layer") };
    let far = Arc::make_mut(&mut children[2]);
    let NodeKind::Path { guide, .. } = &mut far.kind else { panic!("a path") };
    *guide = true;
    add_past_its_budget(layer);
    let symbols = d.symbol_boxes();
    assert!(crate::fx::cull_bounds(&symbols, &d.layers[0]).is_some_and(|b| b.x1 >= 600.0), "viewport bounds include the retained guide");
    let r = Renderer::new().render(&d, 20, 20, Affine::translate((-490.0, -40.0)), &RenderOptions { background: None, ..Default::default() });
    assert!((8..=11).any(|x| (0..r.height).any(|y| r.pixel(x, y)[3] > 0)), "the retained path guide draws past the clip at x 500");
}

#[test]
fn a_clipping_layer_reuses_its_pathfinder_result_between_bounds_and_drawing() {
    let d = clipping_layer_with("pathfinder.add");
    let symbols = d.symbol_boxes();
    let mut measured = Renderer::new();
    let bounds = measured.bounds_of(&symbols, &d.layers[0]);
    assert!(bounds.is_some_and(|b| b.x1 >= 600.0), "the bounds include the far result");
    assert_eq!(measured.live.evaluated, 1, "cold bounds measurement caches the layer's one Pathfinder result");

    let mut renderer = Renderer::new();
    let r = renderer.render(&d, 40, 100, Affine::translate((-520.0, 0.0)), &RenderOptions::default());
    assert_eq!(r.pixel(20, 50), BLACK, "the result draws past the clip");
    assert_eq!(renderer.live.evaluated, 1, "a cold render shares one Pathfinder evaluation between bounds and drawing");
}

#[test]
fn a_clipping_layer_past_the_pathfinder_budget_is_measured_by_the_members_it_draws_unclipped() {
    let mut d = clipping_layer_with("pathfinder.intersect");
    // An unpainted line inside the clip with more segments than a live Pathfinder effect takes in
    // (65,536): the layer draws its members as they are, without the clip.
    let points = (0..=70_000).map(|i| Point::new(10.0 + f64::from(i) / 7_000.0, 50.0 + f64::from(i % 2))).collect::<Vec<_>>();
    let line = PathData::single(SubPath::polyline(&points, false));
    let line = Arc::unwrap_or_clone(path(&mut d, line, FillRule::NonZero));
    let l = d.layers[0].id;
    d.insert(Some(l), 1, line).unwrap();
    let whole = Renderer::new().render(&d, 600, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(whole.pixel(550, 50), BLACK, "the layer draws the far rectangle, past the clip");
    let layer = d.layers[0].clone();
    let symbols = d.symbol_boxes();
    let reaches = |b: Option<Rect>| b.is_some_and(|b| b.x1 >= 600.0);
    let effects = effect_bounds(&symbols, &layer);
    assert!(reaches(effects), "the effect bounds take in the far rectangle: {effects:?}");
    let rasterized = crate::bounds::drawn_bounds(&d, &layer);
    assert!(reaches(rasterized), "Rasterize's bounds take in the far rectangle: {rasterized:?}");
    let r = Renderer::new().render(&d, 40, 100, Affine::translate((-520.0, 0.0)), &RenderOptions::default());
    assert_eq!(r.pixel(20, 50), BLACK, "a fresh renderer draws the far rectangle in a view of x 520 to 560");
}

#[test]
fn clip_regions_are_cached_per_clipping_path() {
    let mut d = Document::new(100.0, 100.0);
    let clip = path(&mut d, rect(Rect::new(0.0, 0.0, 50.0, 100.0)), FillRule::NonZero);
    let mut r = Renderer::new();
    let first = r.clip_of(&d, &clip).unwrap();
    assert!(Arc::ptr_eq(&first, &r.clip_of(&d, &clip).unwrap()));
    assert_eq!(first.1, FillRule::NonZero);
}

#[test]
fn retained_containers_measure_painted_descendants() {
    for (painted, mixed) in [(false, false), (true, false), (false, true), (true, true)] {
        for layer in [false, true] {
            let mut d = clipping_layer_with("pathfinder.trap");
            let far = {
                let children = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
                let far = Arc::make_mut(&mut children[2]);
                far.appearance = Appearance::basic(if painted { Paint::solid(Color::BLACK) } else { Paint::None }, Paint::None, 0.0).into();
                children[2].clone()
            };
            let near = d.layers[0].children().unwrap()[1].clone();
            let children = if mixed { vec![near, far] } else { vec![far] };
            let inner = Arc::new(Node::group(d.alloc_id(), children));
            let mut container = Node::group(d.alloc_id(), vec![inner]);
            if layer {
                let mut kind = d.layers[0].kind.clone();
                if let NodeKind::Layer { children, clip, .. } = &mut kind {
                    *children = container.children().unwrap().clone();
                    *clip = false;
                }
                container.kind = kind;
            }
            Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[2] = Arc::new(container);
            add_past_its_budget(Arc::make_mut(&mut d.layers[0]));
            let symbols = d.symbol_boxes();
            for bounds in [
                crate::effect_bounds(&symbols, &d.layers[0]),
                Renderer::new().effect_bounds(&symbols, &d.layers[0]),
                crate::encode::art_bounds(&d),
                crate::drawn_bounds(&d, &d.layers[0]),
                Renderer::new().art_bounds_on(&d, Rect::new(450.0, 0.0, 650.0, 100.0)),
            ] {
                assert_eq!(bounds.is_some_and(|b| b.x1 >= 600.0), painted, "only painted descendants extend output bounds: {bounds:?}");
            }
        }
    }
}

#[test]
fn mask_contours_under_a_pathfinder_effect_leave_artboard_gaps_empty() {
    for (compound, trap) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut d = clipping_layer_with("pathfinder.trap");
        let mut data = rect(Rect::new(0.0, 0.0, 50.0, 100.0));
        let other = rect(Rect::new(300.0, 0.0, 350.0, 100.0));
        data.subpaths.extend(other.subpaths);
        let mut mask = Node::path(d.alloc_id(), data, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        if compound {
            let child = Arc::new(mask.clone());
            mask.id = d.alloc_id();
            mask.kind = NodeKind::Compound { children: vec![child], rule: FillRule::NonZero };
        }
        let layer = Arc::make_mut(&mut d.layers[0]);
        let children = layer.children_mut().unwrap();
        children.truncate(1);
        children[0] = Arc::new(mask);
        if !trap {
            add_past_its_budget(layer);
        }
        for (board, present) in [
            (Rect::new(10.0, 10.0, 40.0, 90.0), true),
            (Rect::new(150.0, 10.0, 200.0, 90.0), false),
            (Rect::new(310.0, 10.0, 340.0, 90.0), true),
            (Rect::new(400.0, 10.0, 450.0, 90.0), false),
        ] {
            let bounds = crate::encode::art_bounds_on(&d, board);
            assert_eq!(bounds.is_some(), present, "the mask's contours determine art on the board, trap {trap}: {bounds:?}");
            assert_eq!(bounds, Renderer::new().art_bounds_on(&d, board));
        }
    }
}

#[test]
fn shadowed_output_omits_hidden_retained_descendants() {
    for visible in [false, true] {
        let mut d = clipping_layer_with("pathfinder.trap");
        let far = {
            let children = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
            Arc::make_mut(&mut children[2]).visible = visible;
            children[2].clone()
        };
        let mut near = d.layers[0].children().unwrap()[1].as_ref().clone();
        near.id = d.alloc_id();
        let inner = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(near), far]));
        let group = Arc::new(Node::group(d.alloc_id(), vec![inner]));
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[2] = group;
        add_past_its_budget(Arc::make_mut(&mut d.layers[0]));
        let original = d.layers[0].clone();
        let mut outer = Node::group(d.alloc_id(), vec![original]);
        outer.appearance.effects.push(vectorcraft_doc::Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({"x": 0, "y": 10, "blur": 0}),
            visible: true,
        });
        let top = Arc::new(outer);
        let mut layer = Node::layer(d.alloc_id(), "Output", vectorcraft_doc::LayerColor::Preset(1));
        layer.children_mut().unwrap().push(top.clone());
        d.layers[0] = Arc::new(layer);
        let symbols = d.symbol_boxes();
        for bounds in [crate::effect_bounds(&symbols, &top), Renderer::new().effect_bounds(&symbols, &top), crate::encode::art_bounds(&d)] {
            assert!(bounds.is_some_and(|b| b.x1 >= 50.0), "visible near art stays measured: {bounds:?}");
            assert_eq!(bounds.is_some_and(|b| b.x1 >= 600.0), visible, "only visible descendants extend shadowed output: {bounds:?}");
        }
    }
}

#[test]
fn branching_symbol_output_has_a_shared_placement_budget() {
    for depth in [2, 12] {
        let mut d = Document::new(200.0, 100.0);
        let path = Node::path(d.alloc_id(), rect(Rect::new(10.0, 10.0, 50.0, 90.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let mut art = Node::group(d.alloc_id(), vec![Arc::new(path)]);
        art.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
        art.appearance.effects.push(vectorcraft_doc::Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({"x": 30, "y": 10, "blur": 0}),
            visible: true,
        });
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Base".into(), art: Arc::new(art) });
        let mut name = "Base".to_string();
        for level in 0..depth {
            let children = [0.0, 1.0]
                .into_iter()
                .map(|x| Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.clone(), xf: Affine::translate((x, 0.0)) })))
                .collect();
            let art = Arc::new(Node::group(d.alloc_id(), children));
            name = format!("Level {level}");
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.clone(), art });
        }
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name, xf: Affine::IDENTITY });
        let symbols = d.symbol_boxes();
        let bounds = crate::effect_bounds(&symbols, &instance);
        assert!(
            bounds.is_some_and(|b| b.x0 <= 10.0 && b.x1 >= 80.0 + f64::from(depth)),
            "budget fallback contains every painted placement: {bounds:?}"
        );
        assert!(symbols.art_measured() < 2_000, "branching placements share bounded work: {} measurements", symbols.art_measured());
    }
}

#[test]
fn unrelated_hidden_source_geometry_keeps_cached_and_standalone_bounds_aligned() {
    let mut d = Document::new(200.0, 100.0);
    let near = Node::path(d.alloc_id(), rect(Rect::new(10.0, 10.0, 40.0, 60.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut far =
        Node::path(d.alloc_id(), rect(Rect::new(140.0, 10.0, 170.0, 60.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    far.visible = false;
    let mut source = Node::group(d.alloc_id(), vec![Arc::new(near), Arc::new(far)]);
    source.appearance.effects.push(vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 0, "y": 6, "blur": 0}),
        visible: true,
    });
    let top = Arc::new(source);
    let symbols = d.symbol_boxes();
    let viewport = crate::painted_bounds(&d, &top);
    assert!(viewport.is_some_and(|b| b.x1 >= 170.0), "ordinary culling keeps conservative source geometry");
    assert_eq!(crate::effect_bounds(&symbols, &top), viewport, "standalone measurements preserve unrelated source geometry");
    assert_eq!(Renderer::new().effect_bounds(&symbols, &top), viewport, "cached measurements preserve the same source geometry");
}

#[test]
fn a_retained_mask_keeps_its_painted_effects() {
    let mut d = clipping_layer_with("pathfinder.trap");
    let mut mask = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    mask.appearance.effects.push(vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 100, "y": 0, "blur": 0, "opacity": 100}),
        visible: true,
    });
    let layer = Arc::make_mut(&mut d.layers[0]);
    *layer.children_mut().unwrap() = vec![Arc::new(mask)];
    add_past_its_budget(layer);
    let image = Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() });
    assert!(image.pixel(125, 50)[3] > 0, "the retained mask paints its shadow outside the clip");
    let board = Rect::new(110.0, 20.0, 140.0, 80.0);
    let bounds = crate::encode::art_bounds_on(&d, board);
    assert!(bounds.is_some_and(|b| b.x1 >= 150.0), "the retained mask's painted effect gives the artboard bounds: {bounds:?}");
    assert_eq!(bounds, Renderer::new().art_bounds_on(&d, board), "both entry points keep the mask's painted effects");
}

#[test]
fn retained_sublayer_effects_give_transformed_fit_bounds() {
    for (shadow, visible) in [(false, true), (true, true), (true, false)] {
        let mut d = Document::new(400.0, 400.0);
        let path = Node::path(d.alloc_id(), rect(Rect::new(20.0, 20.0, 60.0, 60.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let mut sublayer = Node::layer(d.alloc_id(), "Shadow", vectorcraft_doc::LayerColor::Preset(1));
        sublayer.children_mut().unwrap().push(Arc::new(path));
        sublayer.visible = visible;
        if shadow {
            sublayer.appearance.effects.push(vectorcraft_doc::Effect {
                id: "stylize.dropShadow".into(),
                params: serde_json::json!({"x": 100, "y": 0, "blur": 0, "opacity": 100}),
                visible: true,
            });
        }
        let layer = Arc::make_mut(&mut d.layers[0]);
        layer.children_mut().unwrap().push(Arc::new(sublayer));
        layer.appearance.effects = vec![
            vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true },
            vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveV": 200}), visible: true },
        ];
        for (x, present) in [(30.0, visible), (145.0, shadow && visible), (300.0, false)] {
            let board = Rect::new(x, 230.0, x + 10.0, 250.0);
            let bounds = crate::encode::art_bounds_on(&d, board);
            assert_eq!(bounds.is_some(), present, "retained sublayer effects contribute where they paint: {bounds:?}");
            assert_eq!(bounds, Renderer::new().art_bounds_on(&d, board));
        }
    }
}

#[test]
fn exhausted_symbol_extents_share_unmodified_sources_across_instances() {
    let mut d = Document::new(400.0, 100.0);
    let leaf = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Leaf".into(), art: Arc::new(leaf) });
    let children: Vec<_> = (0..16)
        .map(|x| Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Leaf".into(), xf: Affine::translate((f64::from(x), 0.0)) })))
        .collect();
    let members = children.len();
    let source = Arc::new(Node::group(d.alloc_id(), children));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Many".into(), art: source.clone() });
    let children: Vec<_> = (0..128)
        .map(|x| {
            Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Many".into(), xf: Affine::translate((f64::from(x * 2), 0.0)) }))
        })
        .collect();
    let placements = children.len();
    let last = children.last().unwrap().geometric_bounds_with(&d.symbol_boxes()).unwrap();
    let group = Node::group(d.alloc_id(), children);
    let symbols = d.symbol_boxes();
    let bounds = crate::fx::effect_cull_bounds_with_budget(&symbols, &group, 0).unwrap();
    assert!(bounds.union(last) == bounds, "the final source placement stays in the fallback bounds");
    assert!(
        symbols.art_measured() < placements * members,
        "exhaustion shares source measurements instead of expanding every placement: {}",
        symbols.art_measured()
    );
}

#[test]
fn retained_result_descendants_evaluate_geometry_before_blank_pruning() {
    for layer in [false, true] {
        let mut d = Document::new(300.0, 150.0);
        let near = Node::path(d.alloc_id(), rect(Rect::new(40.0, 40.0, 70.0, 90.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let far = path(&mut d, rect(Rect::new(220.0, 40.0, 250.0, 90.0)), FillRule::NonZero);
        let mut inner =
            if layer { Node::layer(d.alloc_id(), "Reflected", vectorcraft_doc::LayerColor::Preset(1)) } else { Node::group(d.alloc_id(), vec![]) };
        *inner.children_mut().unwrap() = vec![Arc::new(near), far];
        inner.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"reflectX": true}),
            visible: true,
        });
        let mut outer = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
        outer.appearance.effects.extend([
            vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true },
            vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 1}), visible: true },
        ]);
        let l = d.layers[0].id;
        d.insert(Some(l), 0, outer).unwrap();
        let top = &d.layers[0].children().unwrap()[0];
        let image =
            Renderer::new().render(&d, 300, 150, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() });
        assert!(image.pixel(235, 60)[3] > 0, "the reflection uses the blank rectangle in its reference box");
        assert_eq!(image.pixel(55, 60), CLEAR, "the painted rectangle moved away");
        for bounds in [
            crate::drawn_bounds(&d, top),
            crate::effect_bounds(&d.symbol_boxes(), top),
            Renderer::new().effect_bounds(&d.symbol_boxes(), top),
            crate::encode::art_bounds(&d),
        ] {
            assert!(
                bounds.is_some_and(|b| b.contains((235.0, 60.0)) && b.x0 > 100.0),
                "measurement evaluates descendants before pruning their reference geometry: layer {layer}: {bounds:?}"
            );
        }
        let board = Rect::new(230.0, 50.0, 240.0, 70.0);
        assert!(crate::encode::art_bounds_on(&d, board).is_some(), "Fit includes the reflected art");
        assert!(Renderer::new().art_bounds_on(&d, board).is_some(), "cached Fit includes the reflected art");
    }
}

/// A Trap effect keeps the group inside it, whose own Transform effect moves the image that a Transform
/// effect after Rasterize turns: the bounds take in the corners of that image where the canvas draws them.
#[test]
fn a_group_kept_by_a_trap_effect_is_measured_with_its_members_turned_image() {
    let effect = |id: &str, params: serde_json::Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let trap = || effect("pathfinder.trap", serde_json::json!({}));
    let moved = |by: f64| effect("distort.transform", serde_json::json!({"moveH": by}));
    for container in ["group", "clipping layer", "moved layer"] {
        let mut d = Document::new(300.0, 100.0);
        // The diamond turns into a square 28 pt wide, and the square image of it into a diamond 57 pt wide.
        let corners = [Point::new(50.0, 30.0), Point::new(70.0, 50.0), Point::new(50.0, 70.0), Point::new(30.0, 50.0)];
        let diamond = PathData::single(SubPath::polyline(&corners, true));
        let mut member = Node::path(d.alloc_id(), diamond, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        member.appearance.effects =
            vec![effect("rasterize", serde_json::json!({"background": "white"})), effect("distort.transform", serde_json::json!({"rotate": 45}))];
        let mut inner = Node::group(d.alloc_id(), vec![Arc::new(member)]);
        inner.appearance.effects = vec![moved(if container == "moved layer" { 60.0 } else { 100.0 })];
        let mut outer = vec![Arc::new(inner)];
        match container {
            "group" => {
                let mut group = Node::group(d.alloc_id(), outer);
                group.appearance.effects = vec![trap(), effect("blur.gaussian", serde_json::json!({"radius": 1}))];
                outer = vec![Arc::new(group)];
            }
            "clipping layer" => {
                // The turned image lies in the clip.
                outer.insert(0, path(&mut d, rect(Rect::new(0.0, 0.0, 180.0, 100.0)), FillRule::NonZero));
                let layer = Arc::make_mut(&mut d.layers[0]);
                layer.set_clips(true);
                layer.appearance.effects = vec![trap()];
            }
            _ => Arc::make_mut(&mut d.layers[0]).appearance.effects = vec![trap(), moved(40.0)],
        }
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = outer;

        let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
        let image = Renderer::new().render(&d, 300, 100, Affine::IDENTITY, &opts);
        assert!(image.pixel(174, 50)[3] > 0, "{container}: the turned image");
        assert_eq!(image.pixel(174, 60), CLEAR, "{container}: beside the corner of the turned image");
        let symbols = d.symbol_boxes();
        for (what, bounds) in [
            ("effect bounds", crate::effect_bounds(&symbols, &d.layers[0])),
            ("the renderer's effect bounds", Renderer::new().effect_bounds(&symbols, &d.layers[0])),
            ("drawn bounds", crate::drawn_bounds(&d, &d.layers[0])),
            ("art bounds", crate::encode::art_bounds(&d)),
        ] {
            assert!(bounds.is_some_and(|b| b.contains((174.0, 50.0)) && b.x1 < 190.0), "{container}, {what}: {bounds:?}");
        }
        let board = Rect::new(172.0, 45.0, 176.0, 55.0);
        assert!(crate::encode::art_bounds_on(&d, board).is_some(), "{container}: the artboard over the corner has art");
        assert!(Renderer::new().art_bounds_on(&d, board).is_some(), "{container}: so it has with kept bounds");
    }
}

#[test]
fn retained_result_paint_generators_keep_blank_source_geometry() {
    for effect in ["cropMarks", "svg.filter"] {
        for evaluated in [false, true] {
            for (layer, operation) in [(false, false), (true, false), (false, true), (true, true)] {
                let mut d = Document::new(300.0, 150.0);
                let blank = path(&mut d, rect(Rect::new(100.0, 40.0, 160.0, 90.0)), FillRule::NonZero);
                let mut inner = if layer {
                    Node::layer(d.alloc_id(), "Generated paint", vectorcraft_doc::LayerColor::Preset(1))
                } else {
                    Node::group(d.alloc_id(), vec![])
                };
                *inner.children_mut().unwrap() = vec![blank];
                if operation {
                    inner.appearance.effects.push(vectorcraft_doc::Effect {
                        id: "pathfinder.trap".into(),
                        params: serde_json::json!({}),
                        visible: true,
                    });
                }
                inner.appearance.effects.push(vectorcraft_doc::Effect {
                    id: effect.into(),
                    params: if effect == "svg.filter" {
                        serde_json::json!({"xml": "<filter id=\"Flood\" filterUnits=\"userSpaceOnUse\" x=\"100\" y=\"40\" width=\"60\" height=\"50\"><feFlood flood-color=\"red\"/></filter>"})
                    } else {
                        serde_json::json!({})
                    },
                    visible: true,
                });
                let mask = path(&mut d, rect(Rect::new(0.0, 0.0, 30.0, 30.0)), FillRule::NonZero);
                let mut outer = if evaluated {
                    Node::group(d.alloc_id(), vec![Arc::new(inner)])
                } else {
                    let mut n = Node::layer(d.alloc_id(), "Clipping Trap", vectorcraft_doc::LayerColor::Preset(1));
                    *n.children_mut().unwrap() = vec![mask, Arc::new(inner)];
                    if let NodeKind::Layer { clip, .. } = &mut n.kind {
                        *clip = true;
                    }
                    n
                };
                if !evaluated {
                    add_past_its_budget(&mut outer);
                } else {
                    outer.appearance.effects.push(vectorcraft_doc::Effect {
                        id: "pathfinder.trap".into(),
                        params: serde_json::json!({}),
                        visible: true,
                    });
                    outer.appearance.effects.push(vectorcraft_doc::Effect {
                        id: "stylize.dropShadow".into(),
                        params: serde_json::json!({"x": 0, "y": 2, "blur": 0}),
                        visible: true,
                    });
                }
                let l = d.layers[0].id;
                d.insert(Some(l), 0, outer).unwrap();
                let top = &d.layers[0].children().unwrap()[0];
                let image = Renderer::new().render(
                    &d,
                    300,
                    150,
                    Affine::IDENTITY,
                    &RenderOptions { background: None, artboards: false, ..Default::default() },
                );
                // The flood has an explicit region: transparent input otherwise uses the whole
                // offscreen raster as its box. Select solid paint for a one-pixel Fit artboard.
                let alpha = if effect == "svg.filter" { 200 } else { 1 };
                let (x, y) = (65..190)
                    .find_map(|x| (10..120).find(|&y| image.pixel(x, y)[3] >= alpha).map(|y| (x, y)))
                    .expect("the retained effect generates paint from blank geometry");
                for bounds in [
                    crate::drawn_bounds(&d, top),
                    crate::effect_bounds(&d.symbol_boxes(), top),
                    Renderer::new().effect_bounds(&d.symbol_boxes(), top),
                    crate::encode::art_bounds(&d),
                ] {
                    assert!(
                        bounds.is_some_and(|b| b.inflate(1.0, 1.0).contains((f64::from(x), f64::from(y)))),
                        "measurement preserves paint-generating source geometry: {effect}, evaluated {evaluated}, layer {layer}, operation {operation}: {bounds:?}"
                    );
                }
                let board = Rect::new(f64::from(x), f64::from(y), f64::from(x) + 1.0, f64::from(y) + 1.0);
                assert!(
                    crate::encode::art_bounds_on(&d, board).is_some(),
                    "Fit includes generated paint: {effect}, evaluated {evaluated}, layer {layer}, operation {operation}"
                );
                assert!(Renderer::new().art_bounds_on(&d, board).is_some(), "cached Fit includes generated paint");
            }
        }
    }
}

/// Repeated board measurements must reuse retained solids, including those inside a filtered
/// result container. Blank reference geometry is still excluded from the output bounds.
#[test]
fn retained_result_measurements_reuse_solids_across_artboards() {
    retained_result_reuse_solids(false);
}

#[test]
fn evaluated_retained_results_reuse_solids_across_artboards() {
    retained_result_reuse_solids(true);
}

fn retained_result_reuse_solids(evaluate: bool) {
    let _fonts = crate::tests_fontchange::fonts_steady();
    crate::tests_fontchange::with_fonts_unchanged(|| {
        for container in ["leaf", "unchanged group", "filtered group"] {
            let mut d = Document::new(400.0, 150.0);
            let mut solid =
                Node::path(d.alloc_id(), rect(Rect::new(60.0, 40.0, 90.0, 70.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            solid.appearance.effects.push(vectorcraft_doc::Effect {
                id: "threeD.extrude".into(),
                params: serde_json::json!({"depth": 10, "position": "isometricTop"}),
                visible: true,
            });
            let mut member = Arc::new(solid);
            if container != "leaf" {
                let mut children = vec![member];
                if container == "filtered group" {
                    children.push(path(&mut d, rect(Rect::new(300.0, 0.0, 350.0, 100.0)), FillRule::NonZero));
                }
                let mut group = Node::group(d.alloc_id(), children);
                if evaluate {
                    group.appearance.effects.push(vectorcraft_doc::Effect {
                        id: "distort.transform".into(),
                        params: serde_json::json!({"moveH": 15}),
                        visible: true,
                    });
                }
                member = Arc::new(group);
            }
            let mask = path(&mut d, rect(Rect::new(0.0, 0.0, 30.0, 100.0)), FillRule::NonZero);
            let mut outer = Node::layer(d.alloc_id(), "Clipped", vectorcraft_doc::LayerColor::Preset(1));
            *outer.children_mut().unwrap() = vec![mask, member];
            outer.set_clips(true);
            add_past_its_budget(&mut outer);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, outer).unwrap();
            let outer = &d.layers[0].children().unwrap()[0];
            let symbols = d.symbol_boxes();
            for export in [false, true] {
                let mut r = Renderer::new();
                let revisions =
                    || (vectorcraft_doc::placed_document::reads_revision(), vectorcraft_text::layout_inputs(), crate::effects::plugin_revision());
                let before = revisions();
                let measure =
                    |r: &mut Renderer| if export { r.art_bounds_on(&d, Rect::new(0.0, 0.0, 400.0, 150.0)) } else { r.effect_bounds(&symbols, outer) };
                let first = measure(&mut r).unwrap();
                let built = r.stats.three_d_built;
                assert!(built > 0, "the retained solid is measured");
                assert!(first.x1 > 60.0 && first.x1 < 300.0, "solid included, blank omitted: {first:?}");
                for _ in 0..3 {
                    assert_eq!(measure(&mut r), Some(first));
                }
                if revisions() == before {
                    assert_eq!(
                        r.stats.three_d_built, built,
                        "reuse the solid across boards: container={container}, export={export}, evaluate={evaluate}"
                    );
                }
                r.let_go_of_measured();
                assert!(r.pass_result_art.is_empty(), "filtered trees go with the measurement pass");
                assert_eq!(measure(&mut r), Some(first), "a released pass can be measured again");
            }
        }
    });
}

/// A filtered evaluation depends on external art as well as its source address. An unavailable
/// read may become available, and a later read may extend the artwork without editing the node.
#[test]
fn retained_result_filter_remeasures_changed_placed_art() {
    for export in [false, true] {
        let mut d = Document::new(400.0, 150.0);
        let file = vectorcraft_doc::PlacedDocument {
            link: Default::default(),
            key: format!("retained-result-filter-reload-{export}"),
            bounding: false,
            page_box: Default::default(),
            width: 100.0,
            height: 100.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        d.images.insert(file.key.clone(), vectorcraft_doc::ImageBlob::new("application/json", vec![]));
        let placed = Arc::new(Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(file.clone()))));
        let mut group = Node::group(d.alloc_id(), vec![placed]);
        group.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
        let mask = path(&mut d, rect(Rect::new(0.0, 0.0, 10.0, 100.0)), FillRule::NonZero);
        let mut outer = Node::layer(d.alloc_id(), "Clipped", vectorcraft_doc::LayerColor::Preset(1));
        *outer.children_mut().unwrap() = vec![mask, Arc::new(group)];
        outer.set_clips(true);
        add_past_its_budget(&mut outer);
        let layer = d.layers[0].id;
        let id = d.insert(Some(layer), 0, outer).unwrap();
        let mut r = Renderer::new();
        let measure = |r: &mut Renderer, d: &Document| {
            if export {
                r.art_bounds_on(d, Rect::new(0.0, 0.0, 400.0, 150.0))
            } else {
                r.effect_bounds(&d.symbol_boxes(), &d.layers[0].children().unwrap()[0])
            }
        };
        let unavailable = measure(&mut r, &d);
        assert_eq!(unavailable, measure(&mut Renderer::new(), &d), "unavailable reads remain conservative");
        let mut first = None;
        for width in [80.0, 180.0] {
            let source = Document::new(100.0, 100.0);
            let art =
                Node::path(NodeId(1), rect(Rect::new(20.0, 20.0, width, 60.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            vectorcraft_doc::placed_document::prime(&file, Arc::new(vec![]), (source, art, Rect::new(0.0, 0.0, 100.0, 100.0)));
            let bounds = measure(&mut r, &d).unwrap();
            assert_eq!(Some(bounds), measure(&mut Renderer::new(), &d), "reload matches a fresh measurement");
            if let Some(first) = first {
                assert!(bounds.x1 > first, "new read extends the evaluated result: {bounds:?}");
            }
            first = Some(bounds.x1);
        }
        let before = measure(&mut r, &d).unwrap();
        let outer = d.node_mut(id).unwrap();
        let group = Arc::make_mut(&mut outer.children_mut().unwrap()[1]);
        group.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveH": 20}),
            visible: true,
        });
        let after = measure(&mut r, &d).unwrap();
        assert!(after.x1 > before.x1, "an edited source gets a separate evaluation");
        assert_eq!(Some(after), measure(&mut Renderer::new(), &d));
    }
}

#[test]
fn transparent_retained_results_do_not_extend_output_bounds() {
    for (grouped, transformed) in [(false, false), (true, false), (false, true), (true, true)] {
        for opacity in [0.0, 0.5, 1.0] {
            let mut d = clipping_layer_with("pathfinder.trap");
            let children = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
            let mut far = (**children.last().unwrap()).clone();
            if grouped {
                far = Node::group(NodeId(9000), vec![Arc::new(far)]);
            }
            far.opacity = opacity;
            *children.last_mut().unwrap() = Arc::new(far);
            if transformed {
                Arc::make_mut(&mut d.layers[0]).appearance.effects.push(vectorcraft_doc::Effect {
                    id: "distort.transform".into(),
                    params: serde_json::json!({}),
                    visible: true,
                });
            } else {
                add_past_its_budget(Arc::make_mut(&mut d.layers[0]));
            }
            // The transformed Trap layer keeps its clip. The other layer draws its members without it.
            let paints_far = opacity > 0.0 && !transformed;
            let symbols = d.symbol_boxes();
            let top = &d.layers[0];
            for bounds in [crate::effect_bounds(&symbols, top), crate::drawn_bounds(&d, top), crate::encode::drawn_bounds(&symbols, top)] {
                assert_eq!(bounds.is_some_and(|b| b.x1 >= 600.0), paints_far, "only positive-opacity results extend output: {bounds:?}");
            }
            let board = Rect::new(510.0, 10.0, 590.0, 90.0);
            assert_eq!(crate::encode::art_bounds_on(&d, board).is_some(), paints_far);
            assert_eq!(Renderer::new().art_bounds_on(&d, board).is_some(), paints_far);
            let image =
                Renderer::new().render(&d, 600, 100, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() });
            assert_eq!(image.pixel(550, 50)[3] > 0, paints_far, "output bounds follow the retained paint");
            if !transformed {
                assert!(Renderer::new().bounds_of(&symbols, top).is_some_and(|b| b.x1 >= 600.0), "outline culling retains transparent geometry");
            }
        }
    }
}

#[test]
fn retained_mask_identity_transform_keeps_contour_gaps_empty() {
    for visible in [false, true] {
        for compound in [false, true] {
            let mut d = clipping_layer_with("pathfinder.trap");
            let mut data = rect(Rect::new(0.0, 0.0, 50.0, 100.0));
            data.subpaths.extend(rect(Rect::new(300.0, 0.0, 350.0, 100.0)).subpaths);
            let mut mask = Node::path(d.alloc_id(), data, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            if compound {
                let child = Arc::new(mask.clone());
                mask.id = d.alloc_id();
                mask.kind = NodeKind::Compound { children: vec![child], rule: FillRule::NonZero };
            }
            mask.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({}), visible });
            let layer = Arc::make_mut(&mut d.layers[0]);
            *layer.children_mut().unwrap() = vec![Arc::new(mask)];
            add_past_its_budget(layer);
            for (board, present) in [
                (Rect::new(10.0, 10.0, 40.0, 90.0), true),
                (Rect::new(150.0, 10.0, 200.0, 90.0), false),
                (Rect::new(310.0, 10.0, 340.0, 90.0), true),
                (Rect::new(400.0, 10.0, 450.0, 90.0), false),
            ] {
                let bounds = crate::encode::art_bounds_on(&d, board);
                assert_eq!(bounds.is_some(), present, "evaluated retained mask contours leave gaps empty: {bounds:?}");
                assert_eq!(bounds, Renderer::new().art_bounds_on(&d, board));
            }
        }
    }
}

#[test]
fn retained_container_masks_keep_descendant_paint() {
    for shadow in [false, true] {
        for container in ["group", "nested group", "layer"] {
            for visible in [false, true] {
                let mut d = clipping_layer_with("pathfinder.trap");
                let mut child = Node::path(
                    d.alloc_id(),
                    rect(Rect::new(20.0, 20.0, 70.0, 80.0)),
                    Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), if shadow { 0.0 } else { 20.0 }),
                );
                child.visible = visible;
                if shadow {
                    child.appearance.effects.push(vectorcraft_doc::Effect {
                        id: "stylize.dropShadow".into(),
                        params: serde_json::json!({"x": 100, "y": 0, "blur": 0, "opacity": 100}),
                        visible: true,
                    });
                }
                let mut mask = Node::group(d.alloc_id(), vec![Arc::new(child)]);
                if container == "nested group" {
                    mask = Node::group(d.alloc_id(), vec![Arc::new(mask)]);
                } else if container == "layer" {
                    let children = mask.children().unwrap().clone();
                    mask = Node::layer(d.alloc_id(), "Mask", vectorcraft_doc::LayerColor::Preset(1));
                    *mask.children_mut().unwrap() = children;
                }
                let layer = Arc::make_mut(&mut d.layers[0]);
                *layer.children_mut().unwrap() = vec![Arc::new(mask)];
                add_past_its_budget(layer);
                let x = if shadow { 145 } else { 75 };
                let board = Rect::new(x as f64 - 1.0, 45.0, x as f64 + 1.0, 55.0);
                let mut renderer = Renderer::new();
                let image =
                    renderer.render(&d, 200, 100, Affine::IDENTITY, &RenderOptions { background: None, artboards: false, ..Default::default() });
                assert_eq!(image.pixel(x, 50)[3] > 0, visible, "{container}, shadow={shadow}: descendant paints outside mask contours");
                let bounds = crate::encode::art_bounds_on(&d, board);
                assert_eq!(bounds.is_some(), visible, "{container}, shadow={shadow}: descendant paint determines artboard bounds: {bounds:?}");
                assert_eq!(bounds, renderer.art_bounds_on(&d, board), "cached bounds retain the same descendant paint");
                assert_eq!(bounds, renderer.art_bounds_on(&d, board), "repeated boards retain descendant paint");
            }
        }
    }
}
