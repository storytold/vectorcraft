//! The tiles of overprinting pattern fills: their objects cover each other, as on the canvas, and
//! overprint what is below the fill.

use craft_geom::{BezPath, FillRule};
use kurbo::Shape;
use vectorcraft_color::BlendMode;
use vectorcraft_doc::pattern::{MAX_COMPARED_TILE_OBJECTS, Overlap, TileType};
use vectorcraft_doc::{ColorMode, NodeId, PatternDef};

use super::*;
use crate::scene::{Page, Scene};

const YELLOW: &str = "0 0 1 0 k";
const CYAN: &str = "1 0 0 0 k";
const MAGENTA: &str = "0 1 0 0 k";
const KNOCKS_OUT: &str = "some overprinting patterns knock out what is below them";

fn cyan() -> Paint {
    Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))
}

fn magenta() -> Paint {
    Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0))
}

fn filled(area: Rect, paint: Paint) -> Node {
    Node::path(NodeId(0), shapes::rectangle(area), Appearance::basic(paint, Paint::None, 0.0))
}

/// A square of `paint` from `from` to `to` on both axes.
fn square(from: f64, to: f64, paint: Paint) -> Node {
    filled(Rect::new(from, from, to, to), paint)
}

/// A yellow 200 × 200 CMYK page with `area` filled with 10 × 10 tiles of `art`.
fn tiled(art: Vec<Node>, area: Rect, overprint: bool) -> Document {
    let mut d = Document::new(200.0, 200.0);
    d.color_mode = ColorMode::Cmyk;
    let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    d.patterns.push(PatternDef { tile, ..PatternDef::new("Tile", art.into_iter().map(Arc::new).collect()) });
    let page = filled(Rect::new(0.0, 0.0, 200.0, 200.0), Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)));
    let mut fill = filled(area, vectorcraft_doc::pattern::pattern_paint("Tile"));
    fill.appearance.fill_mut().unwrap().overprint = overprint;
    let layer = d.layers[0].id;
    for mut n in [page, fill] {
        n.id = d.alloc_id();
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    d
}

/// One tile, at 20 to 30 pt on both axes.
fn one() -> Rect {
    Rect::new(20.0, 20.0, 30.0, 30.0)
}

fn page(d: &Document) -> Page {
    Scene::new(d, &opts(d)).run()
}

fn warned(page: &Page) -> bool {
    page.warnings.iter().any(|w| w.starts_with(KNOCKS_OUT))
}

/// The colors that the fills of `body` print at (`x`, `y`): a fill that doesn't overprint takes the
/// others away. Strokes, gradients and images are not read.
fn inks_at(body: &str, x: f64, y: f64) -> Vec<String> {
    #[derive(Clone)]
    struct State {
        xf: Affine,
        shown: bool,
        overprints: bool,
        color: String,
    }
    let at = Point::new(x, y);
    let mut state = State { xf: Affine::IDENTITY, shown: true, overprints: false, color: String::new() };
    let (mut saved, mut path, mut inks) = (vec![], BezPath::new(), vec![]);
    for line in body.lines() {
        let (args, op) = line.rsplit_once(' ').unwrap_or(("", line));
        let numbers = if matches!(op, "cm" | "m" | "l" | "c") { args } else { "" };
        let n: Vec<f64> = numbers.split_whitespace().map(|v| v.trim_matches(['[', ']']).parse().unwrap()).collect();
        let point = |i: usize| state.xf * Point::new(n[i], n[i + 1]);
        let rule = if op.ends_with('*') { FillRule::EvenOdd } else { FillRule::NonZero };
        match op {
            "q" => saved.push(state.clone()),
            "Q" => state = saved.pop().unwrap(),
            "cm" => state.xf *= Affine::new([n[0], n[1], n[2], n[3], n[4], n[5]]),
            "m" => path.move_to(point(0)),
            "l" => path.line_to(point(0)),
            "c" => path.curve_to(point(0), point(2), point(4)),
            "h" => path.close_path(),
            "op" => state.overprints = args == "true",
            "k" | "setcolor" => state.color = line.to_string(),
            "S" => path = BezPath::new(),
            "W" | "W*" | "f" | "f*" => {
                let winding = std::mem::take(&mut path).winding(at);
                let inside = if rule == FillRule::EvenOdd { winding % 2 != 0 } else { winding != 0 };
                if op.starts_with('W') {
                    state.shown &= inside;
                } else if inside && state.shown {
                    if !state.overprints {
                        inks.clear();
                    }
                    inks.push(state.color.clone());
                }
            }
            _ => {}
        }
    }
    inks
}

#[test]
fn an_object_of_an_overprinting_tile_covers_the_ones_below_it() {
    let d = tiled(vec![square(0.0, 8.0, cyan()), square(2.0, 6.0, magenta())], one(), true);
    let written = page(&d);
    assert_eq!(inks_at(&written.body, 24.5, 24.5), [YELLOW, MAGENTA], "{}", written.body);
    assert_eq!(inks_at(&written.body, 21.0, 21.0), [YELLOW, CYAN], "{}", written.body);
    assert!(!warned(&written), "{:?}", written.warnings);
}

/// A page that the output device separates is written in the inks of each color alone, which leave each
/// other's plates as they are.
#[test]
fn an_object_covers_the_ones_below_it_on_an_in_rip_page() {
    let d = tiled(vec![square(0.0, 8.0, cyan()), square(2.0, 6.0, magenta())], one(), true);
    let body = Scene::new(&d, &opts(&d)).in_rip(true).run().body;
    let covered = inks_at(&body, 24.5, 24.5);
    let beside = inks_at(&body, 21.0, 21.0);
    assert_eq!((covered.len(), beside.len()), (2, 2), "{body}");
    assert_eq!((covered[0].as_str(), beside[0].as_str()), (YELLOW, YELLOW), "{body}");
    assert!(covered[1].starts_with("VCdn") && beside[1].starts_with("VCdn") && covered[1] != beside[1], "{body}");
}

#[test]
fn a_stroke_covers_the_fill_below_it() {
    let line = shapes::line(Point::new(0.0, 5.0), Point::new(10.0, 5.0));
    let line = Node::path(NodeId(0), line, Appearance::basic(Paint::None, magenta(), 4.0));
    let mut both = square(0.0, 10.0, cyan());
    both.appearance = Appearance::basic(cyan(), magenta(), 2.0).into();
    let area = one();
    let separate = page(&tiled(vec![square(0.0, 10.0, cyan()), line], area, true));
    assert_eq!(inks_at(&separate.body, 25.5, 25.25), [YELLOW], "the cyan leaves the stroke's area to it: {}", separate.body);
    assert_eq!(inks_at(&separate.body, 25.5, 21.0), [YELLOW, CYAN], "{}", separate.body);
    let one_object = page(&tiled(vec![both], area, true));
    assert_eq!(inks_at(&one_object.body, 20.5, 25.0), [YELLOW], "{}", one_object.body);
    assert_eq!(inks_at(&one_object.body, 25.0, 25.0), [YELLOW, CYAN], "{}", one_object.body);
    assert!(!warned(&separate) && !warned(&one_object));
}

#[test]
fn a_device_hairline_over_another_color_knocks_out() {
    let line = shapes::line(Point::new(2.0, 5.0), Point::new(8.0, 5.0));
    let stroke = Node::path(NodeId(0), line, Appearance::basic(Paint::None, magenta(), 0.00003));
    let written = page(&tiled(vec![square(0.0, 10.0, cyan()), stroke], one(), true));
    assert!(written.body.contains("\n0 w "), "{}", written.body);
    assert_eq!(inks_at(&written.body, 25.0, 24.0), [CYAN]);
    assert!(warned(&written), "{:?}", written.warnings);
}

/// A stroke thinner than the distance at which two objects count as side by side prints as a line too.
#[test]
fn a_stroke_of_any_width_over_another_color_knocks_out() {
    let line = shapes::line(Point::new(2.0, 5.0), Point::new(8.0, 5.0));
    let stroke = Node::path(NodeId(0), line, Appearance::basic(Paint::None, magenta(), 1e-10));
    let over = |under: f64| page(&tiled(vec![square(0.0, under, cyan()), stroke.clone()], one(), true));
    assert_eq!([warned(&over(10.0)), warned(&over(3.0))], [true, false]);
    assert_eq!(inks_at(&over(10.0).body, 25.0, 24.0), [CYAN]);
}

/// A device pixel of a hairline just outside the fill can reach into it.
#[test]
fn a_device_hairline_next_to_the_fill_counts_as_shown() {
    let at = |x: f64, page_scale: f64| {
        let line = shapes::line(Point::new(x, 2.0), Point::new(x, 8.0));
        let stroke = Node::path(NodeId(0), line, Appearance::basic(Paint::None, magenta(), 0.00003));
        let d = tiled(vec![square(0.0, 10.0, cyan()), stroke], Rect::new(20.0, 20.0, 24.0, 30.0), true);
        warned(&Scene::new(&d, &opts(&d)).placed_by(Affine::scale(page_scale)).run())
    };
    assert_eq!([at(4.9, 1.0), at(5.5, 1.0), at(5.5, 0.5)], [true, false, true]);
}

/// So can one of a hairline around type, on the characters or on the object: the fill shows the type from a
/// point farther away than it does with a stroke that prints at its width.
#[test]
fn a_device_hairline_around_type_next_to_the_fill_counts_as_shown() {
    use vectorcraft_doc::{CharStyle, TextObject};

    let text = |style: CharStyle| Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(6.0, 7.0), "A", style))));
    let plain = || CharStyle { size: 3.0, fill: magenta(), ..CharStyle::default() };
    let left = text(plain()).visual_bounds().unwrap().x0;
    // The fill ends `gap` to the left of the type without its stroke. Its tile starts at 20 pt.
    let warns = |on_characters: bool, width: f64, gap: f64| {
        let stroke = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
        let n = if on_characters {
            text(CharStyle { stroke, stroke_width: width, ..plain() })
        } else {
            Node { appearance: Appearance::basic(Paint::None, stroke, width).into(), ..text(plain()) }
        };
        warned(&page(&tiled(vec![square(0.0, 10.0, cyan()), n], Rect::new(20.0, 20.0, 20.0 + left - gap, 30.0), true)))
    };
    for on_characters in [true, false] {
        let farthest = |width: f64| (-10..30).rev().map(|i| f64::from(i) * 0.1).find(|&gap| warns(on_characters, width, gap)).unwrap();
        let (hairline, line) = (farthest(0.00001), farthest(0.02));
        assert!((hairline - line - 1.0).abs() < 0.25, "a stroke on the characters: {on_characters}, {hairline} beside {line}");
    }
}

/// What the fill leaves out of its tiles can't print in anything.
#[test]
fn an_object_without_an_outline_knocks_out_only_where_the_fill_shows_it() {
    use vectorcraft_doc::{CharStyle, InlineArt, Symbol, TextKind, TextObject, TextRun};

    let clip = square(5.0, 8.0, Paint::None);
    let clipped = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(square(0.0, 9.0, magenta()))], clip: true });
    let style = CharStyle { size: 3.0, fill: magenta(), ..CharStyle::default() };
    let mut text = TextObject::point(Point::new(6.0, 9.0), "A", style);
    let mut second = text.runs[0].clone();
    second.style.fill = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    text.runs.push(second);
    let type_in_two_paints = Node::new(NodeId(0), NodeKind::Text(Box::new(text)));
    let small = CharStyle { size: 1.0, fill: magenta(), ..CharStyle::default() };
    let mut framed = TextObject::point(Point::ZERO, "A", small.clone());
    framed.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(6.0, 6.0, 9.0, 9.0)) };
    framed.type_path_paint = Some(Box::new(Appearance::basic(magenta(), Paint::None, 0.0)));
    let mut inline = TextObject::point(Point::new(6.0, 7.5), "A", small.clone());
    let mark = InlineArt { bounds: Some(Rect::new(0.0, 0.0, 1.0, 1.0)), ..InlineArt::new("Mark") };
    inline.runs.push(TextRun::inline(mark, small));
    let [framed, inline] = [framed, inline].map(|t| Node::new(NodeId(0), NodeKind::Text(Box::new(t))));
    let tiled = |art: Vec<Node>, area: Rect, overprint: bool| {
        let mut d = tiled(art, area, overprint);
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(square(0.0, 1.0, magenta())) });
        d
    };
    let cases = [
        ("clipped art", clipped),
        ("type in two paints", type_in_two_paints),
        ("type in a painted frame", framed),
        ("type with an inline graphic", inline),
    ];
    for (case, above) in cases {
        let art = vec![square(0.0, 8.0, cyan()), square(1.0, 3.0, magenta()), above];
        let part = page(&tiled(art.clone(), Rect::new(20.0, 20.0, 24.0, 24.0), true));
        assert_eq!(inks_at(&part.body, 23.5, 23.5), [YELLOW, CYAN], "{case}: {}", part.body);
        assert_eq!(inks_at(&part.body, 22.0, 22.0), [YELLOW, MAGENTA], "{case}: {}", part.body);
        assert!(!warned(&part), "{case}: {:?}", part.warnings);
        let whole = page(&tiled(art, one(), true));
        assert_eq!(inks_at(&whole.body, 23.5, 23.5), [CYAN], "{case}: {}", whole.body);
        assert!(warned(&whole), "{case}: {:?}", whole.warnings);
    }
}

/// Rounding puts the right edge of the first fill 3.7e-9 past the side of the clipped art that it touches, in
/// the space of a pattern placed 1e8 pt away. The second fill shows 1 pt of that art.
#[test]
fn clipped_art_at_the_edge_of_a_far_fill_does_not_knock_out() {
    let clip = square(4.0, 8.0, Paint::None);
    let clipped = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(square(0.0, 9.0, magenta()))], clip: true });
    let far = Affine::new([3.0, 0.0, 0.0, 3.0, 100_000_001.0, 0.0]);
    let warns = |right: f64| {
        let mut d = tiled(vec![square(0.0, 8.0, cyan()), clipped.clone()], Rect::new(11.0, 30.0, right, 60.0), true);
        let id = d.layers[0].children().unwrap()[1].id;
        d.node_mut(id).unwrap().appearance.fill_mut().unwrap().paint = Paint::Pattern { pattern: "Tile".into(), xf: far };
        warned(&page(&d))
    };
    assert_eq!([warns(23.0), warns(26.0)], [false, true]);
}

/// The tiles are placed by the box of the art, which leaves out the art of a symbol. Here that lies 10,000
/// tiles away.
#[test]
fn symbol_art_that_no_tile_of_the_fill_shows_does_not_knock_out() {
    let far = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Far".into(), xf: Affine::scale(0.01) });
    let mut d = tiled(vec![square(0.0, 4.0, cyan()), far], one(), true);
    let art = Arc::new(square(1e7, 1e7 + 400.0, magenta()));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Far".into(), art });
    let written = page(&d);
    assert_eq!(inks_at(&written.body, 22.0, 22.0), [YELLOW, CYAN], "{}", written.body);
    assert!(!warned(&written), "{:?}", written.warnings);
}

/// Each tile of the outer pattern draws the same inner tiles.
#[test]
fn the_cuts_of_a_pattern_in_a_tile_are_found_once() {
    let inner = square(0.0, 10.0, vectorcraft_doc::pattern::pattern_paint("Inner"));
    let searched = |side: f64| {
        let mut d = tiled(vec![inner.clone()], Rect::new(20.0, 20.0, 20.0 + side, 20.0 + side), true);
        let art = vec![Arc::new(square(0.0, 4.0, cyan())), Arc::new(square(1.0, 3.0, magenta()))];
        d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 5.0, 5.0), ..PatternDef::new("Inner", art) });
        Scene::new(&d, &opts(&d)).run_counting_cut_searches()
    };
    let (_, one_tile) = searched(10.0);
    let (written, nine_tiles) = searched(30.0);
    assert_eq!((one_tile, nine_tiles), (2, 2));
    for at in [20.0, 35.0, 45.0] {
        assert_eq!(inks_at(&written.body, at + 2.0, at + 2.0), [YELLOW, MAGENTA], "at {at}: {}", written.body);
        assert_eq!(inks_at(&written.body, at + 0.5, at + 0.5), [YELLOW, CYAN], "at {at}: {}", written.body);
    }
    assert!(!warned(&written), "{:?}", written.warnings);
}

#[test]
fn a_dashed_stroke_cuts_at_its_written_dash_positions() {
    let line = shapes::line(Point::new(0.0, 5.0), Point::new(10.0, 5.0));
    let mut look = Appearance::basic(Paint::None, magenta(), 1.0);
    look.stroke_mut().unwrap().dash = Some(vectorcraft_doc::Dash { pattern: vec![0.050049, 0.050049], offset: 0.000049, align_corners: false });
    let dashed = Node::path(NodeId(0), line, look);
    let written = page(&tiled(vec![square(0.0, 10.0, cyan()), dashed], one(), true));
    assert!(written.body.contains("[0.05 0.05 ] 0 d\n"));
    assert_eq!(inks_at(&written.body, 28.53, 25.0), [YELLOW]);
    assert_eq!(inks_at(&written.body, 28.554, 25.0), [YELLOW, CYAN]);
    assert!(!warned(&written));
}

/// The left tile is in front: its cyan covers the magenta of the tile to its right.
#[test]
fn a_tile_covers_the_ones_below_it() {
    let art = vec![filled(Rect::new(0.0, 0.0, 12.0, 5.0), cyan()), filled(Rect::new(0.0, 0.0, 3.0, 5.0), magenta())];
    let written = page(&tiled(art, Rect::new(20.0, 20.0, 50.0, 30.0), true));
    for (x, ink) in [(21.0, CYAN), (22.5, MAGENTA), (25.0, CYAN), (31.0, CYAN), (32.5, MAGENTA), (35.0, CYAN), (41.0, CYAN), (42.5, MAGENTA)] {
        assert_eq!(inks_at(&written.body, x, 22.0), [YELLOW, ink], "at {x}: {}", written.body);
    }
    assert!(!warned(&written), "{:?}", written.warnings);
}

#[test]
fn a_column_brick_respects_paint_order_when_the_stagger_wraps() {
    let art = vec![filled(Rect::new(0.0, 0.0, 26.0, 9.0), cyan()), filled(Rect::new(0.0, 5.0, 4.0, 9.0), magenta())];
    let mut d = tiled(art, Rect::new(1.0, 10.0, 18.0, 30.0), true);
    d.patterns[0].tile_type = TileType::BrickByColumn { offset: 0.5000001 };
    d.patterns[0].overlap = Overlap { right_in_front: true, bottom_in_front: true };
    let written = page(&d);
    // Column 0 starts at y = 10 and 20 in rows 1 and 2. Its cyan covers the magenta
    // from column 1, whose tiles start near y = 5 and 15 in rows 0 and 1.
    for y in [12.0, 22.0] {
        assert_eq!(inks_at(&written.body, 12.0, y), [YELLOW, CYAN], "at {y}: {}", written.body);
    }
    assert!(!warned(&written), "{:?}", written.warnings);
}

#[test]
fn an_object_of_a_symbol_and_of_a_clipping_group_is_covered() {
    let clip = square(0.0, 4.0, Paint::None);
    let clipped = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(square(0.0, 8.0, cyan()))], clip: true });
    let mut d = tiled(vec![clipped, square(2.0, 6.0, magenta())], one(), true);
    let written = page(&d);
    for (at, inks) in [(21.0, vec![YELLOW, CYAN]), (23.0, vec![YELLOW, MAGENTA]), (25.0, vec![YELLOW, MAGENTA]), (27.0, vec![YELLOW])] {
        assert_eq!(inks_at(&written.body, at, at), inks, "at {at}: {}", written.body);
    }
    let members = vec![Arc::new(square(0.0, 8.0, cyan())), Arc::new(square(2.0, 6.0, magenta()))];
    let art = Arc::new(Node::new(NodeId(0), NodeKind::Group { children: members, clip: false }));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art });
    d.patterns[0].art = vec![Arc::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::scale(0.5) }))];
    let written = page(&d);
    assert_eq!(inks_at(&written.body, 22.0, 22.0), [YELLOW, MAGENTA], "{}", written.body);
    assert_eq!(inks_at(&written.body, 20.5, 20.5), [YELLOW, CYAN], "{}", written.body);
}

/// A tile is drawn where the box of its art reaches the fill, and that box can leave out the art of a
/// symbol. Only the tiles that are drawn cover others.
#[test]
fn a_tile_that_is_not_drawn_covers_nothing() {
    // Magenta from 11 to 14 pt, over the cyan of the tile below and to the right.
    let far = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Far".into(), xf: Affine::scale(0.01) });
    let printed = |area: Rect| {
        let mut d = tiled(vec![square(0.0, 4.0, cyan()), far.clone()], area, true);
        let art = Arc::new(square(1100.0, 1400.0, magenta()));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Far".into(), art });
        inks_at(&page(&d).body, 22.0, 22.0)
    };
    assert_eq!(printed(Rect::new(10.0, 10.0, 30.0, 30.0)), [YELLOW, MAGENTA]);
    assert_eq!(printed(one()), [YELLOW, CYAN]);
}

#[test]
fn tile_art_far_from_its_tile_overprints() {
    let far = 100_000.0;
    let art = vec![square(far, far + 4.0, cyan()), filled(Rect::new(far + 4.0, far, far + 8.0, far + 4.0), magenta())];
    let written = page(&tiled(art, one(), true));
    assert_eq!(inks_at(&written.body, 22.0, 22.0), [YELLOW, CYAN], "{}", written.body);
    assert_eq!(inks_at(&written.body, 26.0, 22.0), [YELLOW, MAGENTA], "{}", written.body);
    assert!(!warned(&written), "{:?}", written.warnings);
}

/// Tiles whose objects have nothing to cover are written as those of a fill that knocks out, but for the
/// overprint state.
#[test]
fn tiles_without_a_covered_color_are_written_without_a_clip() {
    let mut mixes = square(2.0, 6.0, magenta());
    mixes.appearance.fill_mut().unwrap().overprint = true;
    let stops = vec![
        GradientStop { opacity: 0.0, ..GradientStop::new(0.0, Color::BLACK) },
        GradientStop { opacity: 0.0, ..GradientStop::new(1.0, Color::WHITE) },
    ];
    let clear = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Contour, stops))));
    let cases = [
        ("apart", vec![square(0.0, 4.0, cyan()), square(5.0, 9.0, magenta())]),
        ("side by side", vec![square(0.0, 4.0, cyan()), filled(Rect::new(4.0, 0.0, 10.0, 10.0), magenta())]),
        ("one color", vec![square(0.0, 8.0, cyan()), square(2.0, 6.0, cyan())]),
        ("overprinting on its own", vec![square(0.0, 8.0, cyan()), mixes]),
        ("transparent contour gradient", vec![square(0.0, 8.0, cyan()), square(0.5, 6.0, clear)]),
    ];
    let bare = |page: &Page| page.body.replace("true op\n", "").replace("false op\n", "");
    for (case, art) in cases {
        let written = page(&tiled(art.clone(), one(), true));
        assert_eq!(inks_at(&written.body, 21.0, 21.0), [YELLOW, CYAN], "{case}: {}", written.body);
        assert_eq!(bare(&written), bare(&page(&tiled(art, one(), false))), "{case}");
        assert!(!warned(&written), "{case}: {:?}", written.warnings);
    }
}

#[test]
fn tiles_that_knock_out_or_make_a_plate_have_no_cuts() {
    let art = || vec![square(0.0, 8.0, cyan()), square(2.0, 6.0, magenta())];
    let plain = page(&tiled(art(), one(), false));
    assert!(!plain.body.contains("W*") && !plain.body.contains(" op\n"), "{}", plain.body);
    let d = tiled(art(), one(), true);
    let plate = Scene::new(&d, &opts(&d)).on_plate(true).run();
    assert!(plate.body.contains("true op\n") && !plate.body.contains("W*"), "{}", plate.body);
}

/// Tiles whose objects can't be cut out of one another knock out what is below the fill, with a warning.
#[test]
fn tiles_that_cannot_be_cut_knock_out() {
    let stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 1.0, 0.0, 0.0)), GradientStop { opacity: 0.5, ..GradientStop::new(1.0, Color::BLACK) }];
    let faded = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let clip = square(2.0, 6.0, Paint::None);
    let clipped = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(square(0.0, 8.0, magenta()))], clip: true });
    let dot = |i: usize| {
        let (x, y) = ((i % 50) as f64 * 0.2, (i / 50) as f64 * 0.2);
        filled(Rect::new(x, y, x + 0.1, y + 0.1), cyan())
    };
    let dots = |n: usize| (0..n).map(dot).collect::<Vec<_>>();
    let cases = [
        ("a see-through gradient", vec![square(0.0, 8.0, cyan()), square(2.0, 6.0, faded)], (21.0, 21.0)),
        ("clipped art", vec![square(0.0, 8.0, cyan()), clipped], (21.0, 21.0)),
        ("too many objects", dots(MAX_COMPARED_TILE_OBJECTS + 1), (20.05, 20.05)),
    ];
    for (case, art, (x, y)) in cases {
        let written = page(&tiled(art, one(), true));
        assert_eq!(inks_at(&written.body, x, y), [CYAN], "{case}: {}", written.body);
        assert!(warned(&written), "{case}: {:?}", written.warnings);
    }
    let written = page(&tiled(dots(MAX_COMPARED_TILE_OBJECTS), one(), true));
    assert_eq!(inks_at(&written.body, 20.05, 20.05), [YELLOW, CYAN]);
    assert!(!warned(&written), "{:?}", written.warnings);
}

/// A brush stroke alone in its tile overprints. One over another color has no outline to cut it by.
#[test]
fn a_brush_stroke_overprints_unless_it_covers_another_color() {
    let brushed = |under: Option<Node>| {
        let line = shapes::line(Point::new(2.0, 5.0), Point::new(8.0, 5.0));
        let mut look = Appearance::basic(Paint::None, magenta(), 1.0);
        look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        page(&tiled(under.into_iter().chain([Node::path(NodeId(0), line, look)]).collect(), one(), true))
    };
    let alone = brushed(None);
    assert_eq!(inks_at(&alone.body, 25.0, 25.0), [YELLOW, MAGENTA], "{}", alone.body);
    assert!(!warned(&alone), "{:?}", alone.warnings);
    let over = brushed(Some(square(0.0, 10.0, cyan())));
    assert_eq!(inks_at(&over.body, 25.0, 25.0), [MAGENTA], "{}", over.body);
    assert!(warned(&over), "{:?}", over.warnings);
}

/// The live effects in the art of a brush bring the frame of some type over the cyan, from far outside what
/// the fill shows. No outline cuts the cyan there.
#[test]
fn the_brush_art_of_a_type_frame_covers_as_far_as_its_live_effects_draw() {
    use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};
    use vectorcraft_doc::{CharStyle, TextKind, TextObject};

    let printed = |offset: f64| {
        let mut look = Appearance::basic(Paint::None, magenta(), 1.0);
        look.stroke_mut().unwrap().brush = Some("Grown".into());
        let mut framed = TextObject::point(Point::ZERO, "A", CharStyle { size: 1.0, fill: magenta(), ..CharStyle::default() });
        framed.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(150.0, 150.0, 153.0, 153.0)) };
        framed.type_path_paint = Some(Box::new(look));
        let framed = Node::new(NodeId(0), NodeKind::Text(Box::new(framed)));
        let mut d = tiled(vec![square(0.0, 90.0, cyan()), framed], Rect::new(0.0, 0.0, 100.0, 100.0), true);
        d.patterns[0].tile = Rect::new(0.0, 0.0, 200.0, 200.0);
        let mut art = square(0.0, 2.0, magenta());
        art.appearance.effects =
            vec![vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": offset}), visible: true }];
        let kind = BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() });
        vectorcraft_brush::store(&mut d, &[Brush { name: "Grown".into(), kind }]);
        let written = page(&d);
        (inks_at(&written.body, 80.0, 80.0), warned(&written))
    };
    assert_eq!(printed(80.0), (vec![MAGENTA.to_owned()], true));
    assert_eq!(printed(1.0), (vec![YELLOW.to_owned(), CYAN.to_owned()], false));
}

/// A colorized image marked to overprint mixes with the cyan below it unless it is discarded white
/// or drawn in its own colors. Those images have no outline to cut the cyan by.
#[test]
fn a_colorized_image_over_another_color_overprints_as_it_is_drawn() {
    let gray = image::DynamicImage::ImageLuma8(image::GrayImage::new(1, 1));
    let rgb = image::DynamicImage::ImageRgb8(image::RgbImage::new(1, 1));
    let white = || Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0));
    let doc = |pixels: &image::DynamicImage, color: Paint, blend: BlendMode| {
        let mut png = vec![];
        pixels.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let xf = Affine::translate((2.0, 2.0)) * Affine::scale(4.0);
        let im = ImageObject { key: "dot".into(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(NodeId(0), NodeKind::Image(Box::new(im)));
        n.blend = blend;
        n.extras_mut().colorize = Some(Box::new(color));
        n.extras_mut().colorize_overprint = true;
        let mut d = tiled(vec![square(0.0, 8.0, cyan()), n], one(), true);
        d.images.insert("dot".into(), ImageBlob::png(png));
        d
    };
    let cases = [
        ("a gray image", &gray, magenta(), BlendMode::Normal, true),
        ("a white one", &gray, white(), BlendMode::Normal, false),
        ("one that blends", &gray, magenta(), BlendMode::Multiply, true),
        ("one in its own colors", &rgb, magenta(), BlendMode::Normal, false),
    ];
    for (case, pixels, color, blend, overprints) in cases {
        let written = page(&doc(pixels, color, blend));
        let beside = if overprints { vec![YELLOW, CYAN] } else { vec![CYAN] };
        assert_eq!(inks_at(&written.body, 21.0, 21.0), beside, "{case}: {}", written.body);
        assert_eq!(warned(&written), !overprints, "{case}: {:?}", written.warnings);
        assert!(written.body.contains("image"), "{case}: {}", written.body);
        if blend == BlendMode::Multiply {
            assert!(written.warnings.iter().any(|w| w.starts_with("transparency")), "{case}: {:?}", written.warnings);
        }
        if !overprints {
            let (_, after_cyan) = written.body.split_once("\n1 0 0 0 k\n").unwrap();
            let image_or_overprint = after_cyan.lines().find_map(|line| {
                line.split_whitespace().find(|op| matches!(*op, "image" | "imagemask")).or_else(|| (line == "true op").then_some(line))
            });
            assert!(matches!(image_or_overprint, Some("image" | "imagemask")), "{case}: {}", written.body);
        }
    }
    let mut kept = doc(&gray, white(), BlendMode::Normal);
    kept.setup.discard_white_overprint = false;
    assert!(!warned(&page(&kept)), "white that overprints puts no ink down");
    // On a page that the output device separates, white knocks out on its own.
    let d = doc(&gray, white(), BlendMode::Normal);
    let separated = Scene::new(&d, &opts(&d)).in_rip(true).run();
    assert!(!warned(&separated), "{:?}", separated.warnings);
}

#[test]
fn a_cut_tile_draws_a_plain_stroke_at_the_symbol_nesting_limit() {
    let line = shapes::line(Point::new(2.0, 5.0), Point::new(8.0, 5.0));
    let mut look = Appearance::basic(Paint::None, cyan(), 1.0);
    look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let mut art = Node::path(NodeId(0), line, look);
    let symbols = (0..8)
        .map(|i| {
            let name = format!("Stroke {i}");
            let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.clone(), xf: Affine::IDENTITY });
            vectorcraft_doc::Symbol { dynamic: false, name, art: Arc::new(std::mem::replace(&mut art, instance)) }
        })
        .collect();
    let mut d = tiled(vec![art, square(4.0, 6.0, magenta())], one(), true);
    d.symbols = symbols;
    let written = page(&d);
    assert!(!warned(&written), "{:?}", written.warnings);
    assert!(written.body.contains("W*") && written.body.contains("\nS\n"), "{}", written.body);
}

/// The cuts of a fill hold at most 2^20 segments: a shape of 4096 sides fits in the cuts of one tile and
/// not in those of 400.
#[test]
fn cuts_that_would_hold_too_much_knock_out() {
    let corner = |i: i32| {
        let (sin, cos) = (f64::from(i) / 4096.0 * std::f64::consts::TAU).sin_cos();
        Point::new(5.0 + 3.0 * cos, 5.0 + 3.0 * sin)
    };
    let mut ring = BezPath::new();
    ring.move_to(corner(0));
    (1..4096).for_each(|i| ring.line_to(corner(i)));
    ring.close_path();
    let ring = Node::path(NodeId(0), PathData::from_bezpath(&ring), Appearance::basic(magenta(), Paint::None, 0.0));
    let art = || vec![square(1.0, 9.0, cyan()), ring.clone()];
    let few = page(&tiled(art(), one(), true));
    assert_eq!(inks_at(&few.body, 25.0, 25.0), [YELLOW, MAGENTA]);
    assert!(!warned(&few), "{:?}", few.warnings);
    assert!(warned(&page(&tiled(art(), Rect::new(0.0, 0.0, 200.0, 200.0), true))));
}

/// An object is cut for the gradient that covers it only where the page has room for the gradient too: at
/// any page limit, the fill is written with both or left out, also with another pattern fill over it.
#[test]
fn a_cut_tile_at_the_page_limit_is_written_whole_or_left_out() {
    let stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 0.0, 1.0))];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let alone = tiled(vec![square(0.0, 8.0, cyan()), square(2.0, 6.0, gradient)], one(), true);
    let mut dotted = alone.clone();
    dotted.patterns.push(PatternDef { tile: one(), ..PatternDef::new("Dot", vec![Arc::new(square(20.0, 21.0, magenta()))]) });
    let id = dotted.layers[0].children().unwrap().last().unwrap().id;
    let items = &mut dotted.node_mut(id).unwrap().appearance.items;
    let mut dot = items[0].clone();
    let AppearanceItem::Fill(fill) = &mut dot else { panic!("a fill") };
    fill.paint = vectorcraft_doc::pattern::pattern_paint("Dot");
    items.push(dot);

    for (case, d) in [("alone", alone), ("under a dot", dotted)] {
        let page = |max| Scene::new(&d, &opts(&d)).with_max_body(max).run();
        let full = page(usize::MAX).body;
        assert!(full.contains(CYAN) && full.contains("W*") && full.contains("/ShadingType 2"), "{case}: {full}");
        assert_eq!(full.contains(MAGENTA), case == "under a dot", "{case}: {full}");
        let without = page(full.len() - 1);
        assert!(without.body.contains(YELLOW) && !without.body.contains(CYAN), "{case}: {}", without.body);
        assert!(without.warnings.iter().any(|w| w.contains("too large")), "{case}: {:?}", without.warnings);
        for max in 1..=full.len() {
            let body = page(max).body;
            assert_eq!(body.contains(CYAN), body.contains("/ShadingType 2"), "{case}, up to {max}: {body}");
        }
    }
}

/// EPS writes a see-through group opaque with a warning, also where its art is cut.
#[test]
fn a_cut_tile_keeps_the_warning_of_its_groups() {
    let mut group = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(square(0.0, 8.0, cyan()))], clip: false });
    group.blend = BlendMode::Multiply;
    let written = page(&tiled(vec![group, square(2.0, 6.0, magenta())], one(), true));
    assert_eq!(inks_at(&written.body, 24.5, 24.5), [YELLOW, MAGENTA], "{}", written.body);
    assert!(written.warnings.iter().any(|w| w.starts_with("transparency")), "{:?}", written.warnings);
}
