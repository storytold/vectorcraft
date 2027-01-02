//! Non-isolated transparency groups: blending inside a group with opacity or a blend mode reaches
//! the art below the group unless Isolate Blending is on (checked against the reference formulas).

use crate::*;
use craft_geom::shapes;
use vectorcraft_color::blend::{blend_rgb, composite};
use vectorcraft_color::{BlendMode as Blend, Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Knockout, Node, OpacityMask, StrokeLayer};

/// The backdrop colour (a full-page rectangle) and the blended child's colour.
const B: [f32; 3] = [0.8, 0.6, 0.2];
const S: [f32; 3] = [0.5, 0.5, 1.0];

fn rect(d: &mut Document, r: Rect, c: [f32; 3]) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::rgb(c[0], c[1], c[2])), Paint::None, 0.0))
}

/// An unpainted clipping path, as Make Clipping Mask leaves it (a painted one paints too).
fn clip_path(d: &mut Document, r: Rect) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::None, Paint::None, 0.0))
}

/// A Multiply rectangle at 20..80 (the group's content).
fn multiply(d: &mut Document) -> Node {
    let mut n = rect(d, Rect::new(20.0, 20.0, 80.0, 80.0), S);
    n.blend = Blend::Multiply;
    n
}

/// A Multiply rectangle of color `c` at `r`.
fn multiply_in(d: &mut Document, r: Rect, c: [f32; 3]) -> Node {
    let mut n = rect(d, r, c);
    n.blend = Blend::Multiply;
    n
}

/// The backdrop, then `top` (built by `make`), in a 100 × 100 document.
fn doc(make: impl FnOnce(&mut Document) -> Node) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let below = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), B);
    let top = make(&mut d);
    let l = d.layers[0].id;
    d.insert(Some(l), usize::MAX, below).unwrap();
    d.insert(Some(l), usize::MAX, top).unwrap();
    d
}

/// A group of `children` with `opacity`, `blend` and isolation.
fn group(d: &mut Document, children: Vec<Node>, opacity: f32, blend: Blend, isolate: bool) -> Node {
    let mut g = Node::group(d.alloc_id(), children.into_iter().map(Arc::new).collect());
    (g.opacity, g.blend, g.isolate) = (opacity, blend, isolate);
    g
}

fn render_with(r: &mut Renderer, d: &Document, opts: &RenderOptions) -> Rendered {
    r.render(d, 100, 100, Affine::IDENTITY, opts)
}

fn render(d: &Document) -> Rendered {
    render_with(&mut Renderer::new(), d, &RenderOptions::default())
}

fn rgb(p: [u8; 4]) -> [u8; 3] {
    [p[0], p[1], p[2]]
}

fn to8(c: [f32; 3]) -> [u8; 3] {
    c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn lerp(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

fn assert_near(got: [u8; 4], want: [f32; 3], what: &str) {
    let w = to8(want);
    assert!(rgb(got).iter().zip(w).all(|(a, b)| (*a as i32 - b as i32).abs() <= 2) && got[3] == 255, "{what}: {got:?}, want {w:?}");
}

#[test]
fn a_multiply_child_of_a_half_opaque_group_multiplies_with_the_backdrop() {
    let multiplied = blend_rgb(Blend::Multiply, B, S);
    for isolate in [false, true] {
        let d = doc(|d| {
            let m = multiply(d);
            group(d, vec![m], 0.5, Blend::Normal, isolate)
        });
        let r = render(&d);
        // Non-isolated: the child multiplies with the backdrop, then the group is half opaque.
        // Isolated: the child multiplies with nothing, so the group shows its plain colour.
        let inside = if isolate { lerp(B, S, 0.5) } else { lerp(B, multiplied, 0.5) };
        assert_near(r.pixel(50, 50), inside, &format!("isolate {isolate}"));
        assert_near(r.pixel(10, 10), B, "outside the group");
    }
}

#[test]
fn a_group_blend_mode_applies_again_to_the_non_isolated_result() {
    // The child (opaque) multiplies with the backdrop; the group then screens that result onto the
    // backdrop at 60%.
    let d = doc(|d| {
        let m = multiply(d);
        group(d, vec![m], 0.6, Blend::Screen, false)
    });
    let g = blend_rgb(Blend::Multiply, B, S);
    let o = composite(Blend::Screen, [B[0], B[1], B[2], 1.0], [g[0], g[1], g[2], 0.6]);
    assert_near(render(&d).pixel(50, 50), [o[0], o[1], o[2]], "screened multiply");
}

/// A new symbol of `d` named `name` with art `art`, and an instance of it in place.
fn instance_of(d: &mut Document, name: &str, art: Node) -> Node {
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: name.into(), art: Arc::new(art) });
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
}

/// `n` with half of it hidden by a white opacity mask.
fn half_masked(d: &mut Document, mut n: Node) -> Node {
    let white = rect(d, Rect::new(0.0, 0.0, 50.0, 100.0), [1.0; 3]);
    n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(white, true)));
    n
}

fn assert_same_picture(got: &Rendered, want: &Rendered, what: &str) {
    assert_eq!((got.pixels.len(), want.pixels.len()), (40_000, 40_000), "{what}: 100 × 100 pixels");
    let worst = got.pixels.iter().zip(&want.pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(worst <= 1, "{what}: differs by {worst}/255");
}

/// A group around an instance blends with the art below as the group around the symbol's art does.
#[test]
fn a_group_around_an_instance_blends_as_the_symbols_art_does() {
    type Make = fn(&mut Document, Node) -> Node;
    let around: [(&str, Make); 7] = [
        ("half opaque", |d, n| group(d, vec![n], 0.5, Blend::Normal, false)),
        ("screened", |d, n| group(d, vec![n], 0.6, Blend::Screen, false)),
        ("isolated", |d, n| group(d, vec![n], 0.5, Blend::Normal, true)),
        ("masked", |d, n| {
            let g = group(d, vec![n], 1.0, Blend::Normal, false);
            half_masked(d, g)
        }),
        ("clipped", |d, n| {
            let clip = clip_path(d, Rect::new(30.0, 30.0, 70.0, 70.0));
            let mut g = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(n)], clip: true });
            g.opacity = 0.5;
            g
        }),
        ("knockout", |d, n| {
            let lower = rect(d, Rect::new(10.0, 10.0, 60.0, 60.0), [0.1, 0.9, 0.3]);
            let mut g = group(d, vec![lower, n], 1.0, Blend::Normal, false);
            g.knockout = Knockout::On;
            g
        }),
        ("in another group", |d, n| {
            let inner = group(d, vec![n], 1.0, Blend::Normal, false);
            group(d, vec![inner], 0.5, Blend::Normal, false)
        }),
    ];
    let shown: [(&str, Make); 3] = [
        ("instance", |d, art| instance_of(d, "Mark", art)),
        ("nested instance", |d, art| {
            let inner = instance_of(d, "Mark", art);
            let holder = group(d, vec![inner], 1.0, Blend::Normal, false);
            instance_of(d, "Holder", holder)
        }),
        ("instance with an override", |d, mut art| {
            let member = Arc::make_mut(&mut art.children_mut().unwrap()[0]);
            let blend = std::mem::replace(&mut member.blend, Blend::Normal);
            let mut n = instance_of(d, "Mark", art);
            n.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { path: vec![0], blend: Some(blend), ..Default::default() }];
            n
        }),
    ];
    for (what, wrap) in around {
        let drawn = |show: Option<Make>, blend: Blend| {
            render(&doc(|d| {
                let mut member = multiply(d);
                member.blend = blend;
                let art = group(d, vec![member], 1.0, Blend::Normal, false);
                let n = if let Some(show) = show { show(d, art) } else { art };
                wrap(d, n)
            }))
        };
        for blend in [Blend::Normal, Blend::Multiply] {
            let art = drawn(None, blend);
            for (how, show) in shown {
                assert_same_picture(&drawn(Some(show), blend), &art, &format!("{what}, {how}, {blend:?}"));
            }
        }
        // The blue channel of the square is full: Multiply lets the backdrop's 20% through.
        let [plain, multiplied] = [Blend::Normal, Blend::Multiply].map(|blend| drawn(None, blend).pixel(40, 40)[2]);
        assert_eq!(plain.abs_diff(multiplied) > 40, what != "isolated", "{what}: blue is {plain} plain and {multiplied} multiplied");
    }
}

/// A half-opaque group in a symbol's art multiplies with the square below it in that art when the
/// instance is an element of an isolated knockout group, as when the art itself is.
#[test]
fn groups_in_symbol_art_blend_with_the_art_below_them_in_a_knockout_group() {
    const LOWER: [f32; 3] = [0.9, 0.5, 0.2];
    let want = lerp(LOWER, blend_rgb(Blend::Multiply, LOWER, S), 0.5);
    for how in ["art", "instance", "instance in a group", "nested instance"] {
        let drawn = render(&doc(|d| {
            let m = multiply(d);
            let half = group(d, vec![m], 0.5, Blend::Normal, false);
            let lower = rect(d, Rect::new(20.0, 20.0, 80.0, 80.0), LOWER);
            let mut n = group(d, vec![lower, half], 1.0, Blend::Normal, false);
            // One element of the knockout group, not two.
            n.knockout = Knockout::Off;
            if how != "art" {
                n = instance_of(d, "Mark", n);
            }
            if how == "nested instance" {
                n = instance_of(d, "Holder", n);
            } else if how == "instance in a group" {
                n = group(d, vec![n], 1.0, Blend::Normal, false);
            }
            let below = rect(d, Rect::new(20.0, 20.0, 80.0, 80.0), [1.0, 0.0, 0.0]);
            let mut knockout = group(d, vec![below, n], 1.0, Blend::Normal, true);
            knockout.knockout = Knockout::On;
            knockout
        }));
        assert_near(drawn.pixel(40, 50), want, how);
    }
}

/// Half-opaque and masked instances, with no group around them, blend with the art below through
/// their own transparency. Isolate Blending on the instance ends that.
#[test]
fn a_transparent_instance_blends_as_its_symbols_art_does() {
    let multiplied = blend_rgb(Blend::Multiply, B, S);
    for isolate in [false, true] {
        let inside = if isolate { S } else { multiplied };
        let make = |masked: bool, grouped: bool| {
            render(&doc(|d| {
                let m = multiply(d);
                let art = group(d, vec![m], 1.0, Blend::Normal, false);
                let mut n = instance_of(d, "Mark", art);
                n.isolate = isolate;
                if grouped {
                    return group(d, vec![n], 0.5, Blend::Normal, false);
                }
                if masked {
                    return half_masked(d, n);
                }
                n.opacity = 0.5;
                n
            }))
        };
        assert_near(make(false, false).pixel(40, 50), lerp(B, inside, 0.5), &format!("half opaque, isolate {isolate}"));
        assert_near(make(false, true).pixel(40, 50), lerp(B, inside, 0.5), &format!("in a half-opaque group, isolate {isolate}"));
        let masked = make(true, false);
        assert_near(masked.pixel(40, 50), inside, &format!("masked, isolate {isolate}"));
        assert_near(masked.pixel(60, 50), B, &format!("hidden by the mask, isolate {isolate}"));
    }
}

/// A renderer that drew a group around an instance draws it anew when the symbol's art, or the art
/// of a symbol in that, takes another blend mode. The group itself is the same object throughout.
#[test]
fn a_group_around_an_instance_follows_its_symbols_blend_mode() {
    for nested in [false, true] {
        let mut d = doc(|d| {
            let member = rect(d, Rect::new(20.0, 20.0, 80.0, 80.0), S);
            let mut n = instance_of(d, "Mark", member);
            if nested {
                let holder = group(d, vec![n], 1.0, Blend::Normal, false);
                n = instance_of(d, "Holder", holder);
            }
            let inner = group(d, vec![n], 1.0, Blend::Normal, false);
            group(d, vec![inner], 0.5, Blend::Normal, false)
        });
        let mut r = Renderer::new();
        for blend in [Blend::Normal, Blend::Multiply, Blend::Screen, Blend::Normal] {
            Arc::make_mut(&mut d.symbols[0].art).blend = blend;
            let drawn = render_with(&mut r, &d, &RenderOptions::default());
            let what = format!("{blend:?}, nested {nested}");
            assert_near(drawn.pixel(50, 50), lerp(B, blend_rgb(blend, B, S), 0.5), &what);
        }
    }
}

/// Symbols that hold each other draw to the end in a half-opaque group.
#[test]
fn a_group_around_symbols_that_hold_each_other_is_drawn() {
    let d = doc(|d| {
        let back = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "B".into(), xf: Affine::IDENTITY });
        let m = multiply(d);
        let art = group(d, vec![m, back], 1.0, Blend::Normal, false);
        let a = instance_of(d, "A", art);
        let holder = group(d, vec![a.clone()], 1.0, Blend::Normal, false);
        instance_of(d, "B", holder);
        group(d, vec![a], 0.5, Blend::Normal, false)
    });
    assert_eq!(d.symbols.len(), 2);
    let drawn = render(&d).pixel(50, 50);
    // Each time round, the square multiplies with the picture below it once more.
    let once = to8(lerp(B, blend_rgb(Blend::Multiply, B, S), 0.5));
    assert!(drawn[3] == 255 && rgb(drawn).iter().zip(once).filter(|(got, most)| **got <= most + 2).count() == 3, "{drawn:?}, at most {once:?}");
}

/// A 100 × 100 file placed in place under `key`, read as `art`. A read file holds no layers of its own.
fn placed_as(d: &mut Document, key: &str, mut file: Document, art: Node) -> Node {
    use vectorcraft_doc::{ImageBlob, LinkInfo, PlacedDocument, placed_document};
    file.layers.clear();
    let p = PlacedDocument {
        link: LinkInfo::new("/art/card.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: 100.0,
        height: 100.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
    placed_document::prime(&p, blob.bytes.clone(), (file, art, Rect::new(0.0, 0.0, 100.0, 100.0)));
    d.images.insert(key.into(), blob);
    Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p)))
}

/// The groups [`assert_blends_as_drawn_directly`] puts around art: a half-opaque one, a masked one
/// and one that isolates.
fn around(d: &mut Document, how: &str, n: Node) -> Node {
    match how {
        "masked" => {
            let g = group(d, vec![n], 1.0, Blend::Normal, false);
            half_masked(d, g)
        }
        _ => group(d, vec![n], 0.5, Blend::Normal, how == "isolated"),
    }
}

/// In each group of [`around`], what `show` makes draws as `direct`, the same art as objects of the
/// document. Both get the blend mode of the art, and `direct` blends with the art below the group
/// unless that isolates.
fn assert_blends_as_drawn_directly(what: &str, show: &dyn Fn(&mut Document, Blend) -> Node, direct: &dyn Fn(&mut Document, Blend) -> Node) {
    for how in ["half opaque", "masked", "isolated"] {
        let drawn = |make: &dyn Fn(&mut Document, Blend) -> Node, blend| {
            render(&doc(|d| {
                let n = make(d, blend);
                around(d, how, n)
            }))
        };
        let [plain, multiplied] = [Blend::Normal, Blend::Multiply].map(|blend| {
            let art = drawn(direct, blend);
            assert_same_picture(&drawn(show, blend), &art, &format!("{what}, {how}, {blend:?}"));
            art
        });
        let differ = blue_differences(&plain, &multiplied);
        assert_eq!(differ >= 100, how != "isolated", "{what}, {how}: {differ} pixels show the blend mode");
    }
}

/// How many pixels of `a` and `b` differ in the blue channel, which is full in the art: Multiply lets the
/// backdrop's 20% through.
fn blue_differences(a: &Rendered, b: &Rendered) -> usize {
    let blue = |r: &Rendered| r.pixels.iter().skip(2).step_by(4).copied().collect::<Vec<u8>>();
    blue(a).into_iter().zip(blue(b)).filter(|(a, b)| a.abs_diff(*b) > 40).count()
}

/// A group around a placed document blends with the art below as the group around the art of its file
/// does, also when that art is in a file placed in the file or in a symbol of it.
#[test]
fn a_group_around_a_placed_document_blends_as_the_files_art_does() {
    let art = |d: &mut Document, blend: Blend| {
        let mut member = multiply(d);
        member.blend = blend;
        group(d, vec![member], 1.0, Blend::Normal, false)
    };
    for how in ["file", "symbol in a file", "file in a file"] {
        let show = |d: &mut Document, blend: Blend| {
            let mut file = Document::new(100.0, 100.0);
            let mut n = art(&mut file, blend);
            if how == "symbol in a file" {
                n = instance_of(&mut file, "Mark", n);
            } else if how == "file in a file" {
                let mut inner = Document::new(100.0, 100.0);
                let page = art(&mut inner, blend);
                n = placed_as(&mut file, &format!("isolation-inner {blend:?}"), inner, page);
            }
            placed_as(d, &format!("isolation {how} {blend:?}"), file, n)
        };
        assert_blends_as_drawn_directly(how, &show, &art);
    }
}

#[test]
fn composite_overprint_preview_includes_placed_art() {
    let top = |d: &mut Document| {
        let mut n = rect(d, Rect::new(20.0, 20.0, 80.0, 80.0), S);
        n.appearance.fill_mut().unwrap().overprint = true;
        n
    };
    let mut renderer = Renderer::new();
    let preview = RenderOptions { overprint_preview: true, ..Default::default() };
    for grouped in [false, true] {
        let wrap = |d: &mut Document, n: Node| if grouped { group(d, vec![n], 0.5, Blend::Normal, false) } else { n };
        let direct = doc(|d| {
            let n = top(d);
            wrap(d, n)
        });
        let expected = render_with(&mut renderer, &direct, &preview).pixel(50, 50);
        let knockout = render(&direct).pixel(50, 50);
        assert_ne!(expected, knockout, "the direct fill overprints the backdrop");

        for (nested, prepared) in [(false, false), (true, false), (false, true)] {
            let with_file = doc(|d| {
                let mut file = Document::new(100.0, 100.0);
                let mut art = top(&mut file);
                let key = format!("overprint preview: nested {nested}, grouped {grouped}, prepared {prepared}");
                if nested {
                    let mut outer = Document::new(100.0, 100.0);
                    art = placed_as(&mut outer, &format!("inner {key}"), file, art);
                    file = outer;
                }
                let prepared_read = prepared.then(|| (file.clone(), art.clone()));
                let n = placed_as(d, &key, file, art);
                if let Some((file, art)) = prepared_read {
                    let NodeKind::PlacedDocument(placed) = &n.kind else { panic!("expected a placed file") };
                    let bytes = d.images[&key].bytes.clone();
                    // A prepared read can still have the document's default layer alongside its art.
                    d.keep_placed_read(placed, bytes, (file, art, Rect::new(0.0, 0.0, 100.0, 100.0)));
                }
                wrap(d, n)
            });
            let case = format!("nested {nested}, grouped {grouped}, prepared {prepared}");
            assert_eq!(render(&with_file).pixel(50, 50), knockout, "{case}: ordinary preview");
            let overprinted = render_with(&mut renderer, &with_file, &preview).pixel(50, 50);
            assert_eq!(overprinted, expected, "{case}: Overprint Preview");
        }
    }
}

/// Separations Preview blends what a placed file overprints with the ink below a half-opaque placed
/// document, or a half-opaque group around it: 50% cyan leaves solid cyan solid on the cyan plate.
#[test]
fn an_overprint_in_a_half_opaque_file_leaves_the_solid_ink_below_solid_on_its_plate() {
    use vectorcraft_doc::ColorMode;
    let cyan = |ink: f32| Paint::solid(Color::cmyk(ink, 0.0, 0.0, 0.0));
    let covered = |how: &str, grouped: bool, overprint: bool| {
        let mut d = doc(|d| {
            let mut file = Document::new(100.0, 100.0);
            file.color_mode = ColorMode::Cmyk;
            let mut tint = rect(&mut file, Rect::new(20.0, 20.0, 80.0, 80.0), S);
            tint.appearance.set_fill(cyan(0.5));
            tint.appearance.fill_mut().unwrap().overprint = overprint;
            let mut art = group(&mut file, vec![tint], 1.0, Blend::Normal, false);
            let key = format!("isolation-plate {how}, {grouped}, {overprint}");
            if how == "symbol in a file" {
                art = instance_of(&mut file, "Mark", art);
            } else if how == "file in a file" {
                let mut outer = Document::new(100.0, 100.0);
                outer.color_mode = ColorMode::Cmyk;
                art = placed_as(&mut outer, &format!("inner {key}"), file, art);
                file = outer;
            }
            let mut n = placed_as(d, &key, file, art);
            if grouped {
                return group(d, vec![n], 0.5, Blend::Normal, false);
            }
            n.opacity = 0.5;
            n
        });
        d.color_mode = ColorMode::Cmyk;
        let below = d.layers[0].children().unwrap()[0].id;
        d.node_mut(below).unwrap().appearance.set_fill(cyan(1.0));
        // The same objects drawn before in their own colors.
        let mut r = Renderer::new();
        render_with(&mut r, &d, &RenderOptions::default());
        proof::sample_plate(&mut r, &d, &proof::ProofSetup::default(), "Cyan", craft_geom::Point::new(50.0, 50.0)).unwrap()
    };
    for how in ["file", "symbol in a file", "file in a file"] {
        for grouped in [false, true] {
            let [over, out] = [true, false].map(|overprint| covered(how, grouped, overprint));
            assert!(over > 98.0, "{how}, grouped {grouped}: {over}% cyan");
            assert!((60.0..90.0).contains(&out), "{how}, grouped {grouped}: {out}% cyan where it knocks out");
        }
    }
}

/// A line from x 20 to 80 with the brush "Brush" of `d`.
fn brushed_line(d: &mut Document) -> Node {
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("Brush".into());
    Node::path(d.alloc_id(), shapes::line((20.0, 50.0).into(), (80.0, 50.0).into()), look)
}

/// An overprinting brushed stroke in a half-opaque group keeps the stronger ink of each channel on a
/// print plate, also when the group is in a placed file, in the tile of a pattern in that file or in a
/// file that a repeat in that file shows.
#[test]
fn an_overprinting_brushed_stroke_in_a_file_blends_on_the_plate_it_is_drawn_on() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    use vectorcraft_doc::{BrushPlate, pattern::PatternDef};
    let art = |d: &mut Document| {
        let mark = rect(d, Rect::new(0.0, 0.0, 20.0, 20.0), S);
        let kind = BrushKind::Scatter(Scatter { art: mark, spacing: (150.0, 150.0), ..Default::default() });
        store(d, &[Brush { name: "Brush".into(), kind }]);
        let mut line = brushed_line(d);
        line.appearance.stroke_mut().unwrap().overprint = true;
        let half = group(d, vec![line], 0.5, Blend::Normal, false);
        let below = rect(d, Rect::new(0.0, 0.0, 100.0, 100.0), B);
        group(d, vec![below, half], 1.0, Blend::Normal, false)
    };
    let drawn = |how: &str| {
        let mut d = doc(|d| {
            if how == "document" {
                return art(d);
            }
            let mut file = Document::new(100.0, 100.0);
            let mut n = art(&mut file);
            if how == "pattern in a file" {
                let tile = Rect::new(0.0, 0.0, 100.0, 100.0);
                file.patterns.push(PatternDef { tile, ..PatternDef::new("Tile", vec![Arc::new(n)]) });
                n = rect(&mut file, tile, B);
                n.appearance.set_fill(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY });
            } else if how == "file in a repeat in a file" {
                let mut outer = Document::new(100.0, 100.0);
                let inner = placed_as(&mut outer, "isolation-brush-plate inner", file, n);
                let repeat = vectorcraft_doc::RepeatSpec::mirror(vec![Arc::new(inner)], 45.0, 6.0);
                n = Node::new(outer.alloc_id(), NodeKind::Repeat(repeat));
                file = outer;
            }
            placed_as(d, &format!("isolation-brush-plate {how}"), file, n)
        });
        d.brush_plate = Some(BrushPlate::new(|_| {}, None));
        render(&d)
    };
    for how in ["document", "file", "pattern in a file", "file in a repeat in a file"] {
        let r = drawn(how);
        // The mark has less red than the art below and more blue: Darken takes its red alone.
        let count = |shows: fn(&[u8]) -> bool| r.pixels.chunks(4).filter(|p| shows(p)).count();
        assert!(count(|p| p[0] < 175) > 100, "{how}: the mark darkens the red below");
        assert_eq!(count(|p| p[2] > 55), 0, "{how}: the mark leaves the blue below as it is");
    }
}

/// A group around a stroke with a Scatter, Art or Pattern brush blends with the art below as the
/// group around the pieces of the brush does.
#[test]
fn a_group_around_a_brushed_stroke_blends_as_the_brush_art_does() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization, PatternBrush, Scatter, store, stroke_pieces};
    type Kind = fn(Node) -> BrushKind;
    let kinds: [(&str, Kind); 3] = [
        ("Scatter", |art| BrushKind::Scatter(Scatter { art, spacing: (150.0, 150.0), ..Default::default() })),
        ("Art", |art| BrushKind::Art(ArtBrush { art, colorization: Colorization::None, ..Default::default() })),
        ("Pattern", |side| BrushKind::Pattern(PatternBrush { side, colorization: Colorization::None, ..Default::default() })),
    ];
    for (what, kind) in kinds {
        let brush = |d: &mut Document, blend| {
            let mut art = rect(d, Rect::new(0.0, 0.0, 20.0, 20.0), S);
            art.blend = blend;
            Brush { name: "Brush".into(), kind: kind(art) }
        };
        let show = |d: &mut Document, blend: Blend| {
            let brush = brush(d, blend);
            store(d, &[brush]);
            brushed_line(d)
        };
        let direct = |d: &mut Document, blend: Blend| {
            let (brush, line) = (brush(d, blend), brushed_line(d));
            let path = line.path_data().unwrap().to_bezpath();
            let mut pieces = stroke_pieces(d, &brush, &path, line.appearance.stroke().unwrap());
            assert!(!pieces.is_empty(), "{what}");
            for n in &mut pieces {
                n.id = d.alloc_id();
            }
            group(d, pieces, 1.0, Blend::Normal, false)
        };
        assert_blends_as_drawn_directly(what, &show, &direct);
    }
}

/// The strokes that a group paints its members with blend with the art below a group around it as strokes of
/// the members do: by their own blend mode, and by the art of their brush, also when a translucent stroke
/// paints several members.
#[test]
fn a_group_around_a_group_with_a_stroke_of_its_own_blends_as_that_stroke_does() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    let with_stroke = |d: &mut Document, members: Vec<Node>, stroke: &StrokeLayer| {
        let mut g = group(d, members, 1.0, Blend::Normal, false);
        g.appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke.clone())], ..Default::default() }.into();
        g
    };
    let square = |d: &mut Document| rect(d, Rect::new(20.0, 20.0, 80.0, 80.0), S);
    let wide = |blend: Blend| StrokeLayer { blend, ..StrokeLayer::new(Paint::solid(Color::rgb(S[0], S[1], S[2])), 20.0) };
    let show = |d: &mut Document, blend: Blend| {
        let member = square(d);
        with_stroke(d, vec![member], &wide(blend))
    };
    let direct = |d: &mut Document, blend: Blend| {
        let (member, mut line) = (square(d), square(d));
        line.appearance = Appearance { items: vec![AppearanceItem::Stroke(wide(blend))], ..Default::default() }.into();
        group(d, vec![member, line], 1.0, Blend::Normal, false)
    };
    assert_blends_as_drawn_directly("a blend mode", &show, &direct);

    let lines = |d: &mut Document, blend: Blend| {
        let mut art = rect(d, Rect::new(0.0, 0.0, 20.0, 20.0), S);
        art.blend = blend;
        let kind = BrushKind::Scatter(Scatter { art, spacing: (150.0, 150.0), ..Default::default() });
        store(d, &[Brush { name: "Brush".into(), kind }]);
        let (upper, mut lower) = (brushed_line(d), brushed_line(d));
        lower.transform(Affine::translate((0.0, 30.0)), false);
        vec![upper, lower]
    };
    for opacity in [1.0, 0.5] {
        let show = |d: &mut Document, blend: Blend| {
            let mut members = lines(d, blend);
            let Some(AppearanceItem::Stroke(mut stroke)) = members[0].appearance.items.last().cloned() else { panic!("a stroke") };
            stroke.opacity = opacity;
            for member in &mut members {
                member.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
            }
            with_stroke(d, members, &stroke)
        };
        let direct = |d: &mut Document, blend: Blend| {
            let members = lines(d, blend);
            group(d, members, opacity, Blend::Normal, false)
        };
        assert_blends_as_drawn_directly(&format!("brush art at {opacity}"), &show, &direct);

        let [plain, multiplied] = [Blend::Normal, Blend::Multiply].map(|blend| {
            let art = in_a_knockout_element(&direct, blend);
            assert_same_picture(&in_a_knockout_element(&show, blend), &art, &format!("a knockout element at {opacity}, {blend:?}"));
            art
        });
        let differ = blue_differences(&plain, &multiplied);
        assert!(differ >= 100, "a knockout element at {opacity}: {differ} pixels show the blend mode");
    }
}

/// What `make` makes, over a rectangle in the backdrop color, as an element of an isolated knockout group.
fn in_a_knockout_element(make: &dyn Fn(&mut Document, Blend) -> Node, blend: Blend) -> Rendered {
    render(&doc(|d| {
        let whole = Rect::new(0.0, 0.0, 100.0, 100.0);
        let (lower, n) = (rect(d, whole, B), make(d, blend));
        let mut element = group(d, vec![lower, n], 1.0, Blend::Normal, false);
        // One element of the knockout group, not two.
        element.knockout = Knockout::Off;
        let below = rect(d, whole, [1.0, 0.0, 0.0]);
        let mut knockout = group(d, vec![below, element], 1.0, Blend::Normal, true);
        knockout.knockout = Knockout::On;
        knockout
    }))
}

/// The tile of a pattern is drawn as a picture of its own: a blend mode in it shows neither the art
/// below a half-opaque group nor what is below the painted object.
#[test]
fn a_blend_mode_in_a_pattern_tile_does_not_reach_the_art_below() {
    let drawn = |blend: Blend, grouped: bool| {
        render(&doc(|d| {
            let mut art = rect(d, Rect::new(0.0, 0.0, 20.0, 20.0), S);
            art.blend = blend;
            d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(art)]));
            let mut n = rect(d, Rect::new(20.0, 20.0, 80.0, 80.0), S);
            n.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
            if grouped { group(d, vec![n], 0.5, Blend::Normal, false) } else { n }
        }))
    };
    for grouped in [false, true] {
        let plain = drawn(Blend::Normal, grouped);
        assert_near(plain.pixel(50, 50), if grouped { lerp(B, S, 0.5) } else { S }, &format!("Normal, grouped {grouped}"));
        assert_same_picture(&drawn(Blend::Multiply, grouped), &plain, &format!("grouped {grouped}"));
    }
}

/// A renderer that drew a group around a brushed stroke or a placed document draws it anew when the
/// brush, or the file, takes another blend mode. The group itself is the same object throughout.
#[test]
fn a_group_around_brush_art_or_a_file_follows_its_blend_mode() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    const KEY: &str = "isolation-follows";
    for file in [false, true] {
        let mut d = doc(|d| {
            let n = if file {
                let mut read = Document::new(100.0, 100.0);
                let art = multiply(&mut read);
                placed_as(d, KEY, read, art)
            } else {
                brushed_line(d)
            };
            let inner = group(d, vec![n], 1.0, Blend::Normal, false);
            group(d, vec![inner], 0.5, Blend::Normal, false)
        });
        let mut r = Renderer::new();
        for blend in [Blend::Normal, Blend::Multiply, Blend::Screen, Blend::Normal] {
            if file {
                let mut read = Document::new(100.0, 100.0);
                let mut art = multiply(&mut read);
                art.blend = blend;
                placed_as(&mut d, KEY, read, art);
            } else {
                let mut art = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), S);
                art.blend = blend;
                let kind = BrushKind::Scatter(Scatter { art, spacing: (150.0, 150.0), ..Default::default() });
                store(&mut d, &[Brush { name: "Brush".into(), kind }]);
            }
            let drawn = render_with(&mut r, &d, &RenderOptions::default());
            let again = render(&d);
            assert_same_picture(&drawn, &again, &format!("{blend:?}, file {file}"));
            if file {
                assert_near(drawn.pixel(50, 50), lerp(B, blend_rgb(blend, B, S), 0.5), &format!("{blend:?}"));
            }
        }
    }
}

/// A symbol whose art holds an instance of that symbol draws without that instance, however it is
/// held: by itself, with effects, in a group with effects or a clip group, as an opacity mask, or in a
/// live object. The square beside it is drawn once.
#[test]
fn a_symbol_that_holds_itself_draws_without_the_inner_instance() {
    use vectorcraft_doc::live::EnvelopeKind;
    use vectorcraft_doc::{Effect, RepeatSpec};
    type Holder = fn(&mut Document, Node) -> Node;
    fn effect(mut n: Node, id: &str, params: serde_json::Value) -> Node {
        n.appearance.effects.push(Effect { id: id.into(), params, visible: true });
        n
    }
    let holders: [(&str, Holder); 9] = [
        ("itself", |_, n| n),
        ("blurred", |_, n| effect(n, "blur.gaussian", serde_json::json!({"radius": 2}))),
        ("roughened", |_, n| effect(n, "distort.roughen", serde_json::json!({"size": 2}))),
        ("roughened group", |d, n| effect(group(d, vec![n], 1.0, Blend::Normal, false), "distort.roughen", serde_json::json!({"size": 2}))),
        ("mask", |d, n| {
            let mut masked = rect(d, Rect::new(90.0, 90.0, 95.0, 95.0), S);
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(n, true)));
            masked
        }),
        ("blend", |d, n| {
            let far = rect(d, Rect::new(90.0, 90.0, 95.0, 95.0), S);
            Node::new(d.alloc_id(), NodeKind::Blend { children: vec![Arc::new(n), Arc::new(far)], spec: Default::default() })
        }),
        ("repeat", |d, n| Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(n)], 3, Some(5.0))))),
        ("envelope", |d, n| {
            let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 10.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
            let envelope = NodeKind::Envelope {
                content: vec![Arc::new(n)],
                kind: Box::new(kind),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            };
            Node::new(d.alloc_id(), envelope)
        }),
        ("clip group", |d, n| {
            let clip = clip_path(d, Rect::new(0.0, 0.0, 100.0, 100.0));
            let mut held = group(d, vec![clip, n], 1.0, Blend::Normal, false);
            held.set_clips(true);
            held
        }),
    ];
    for (what, hold) in holders {
        let d = doc(|d| {
            let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Self".into(), xf: Affine::IDENTITY });
            let held = hold(d, inner);
            let square = multiply(d);
            let art = group(d, vec![square, held], 1.0, Blend::Normal, false);
            instance_of(d, "Self", art)
        });
        // In the square, beside the steps of the blend. A second square would multiply once more.
        assert_near(render(&d).pixel(25, 75), blend_rgb(Blend::Multiply, B, S), what);
    }
}

/// The opacity mask of an instance can be another instance of its symbol: the mask is not art of the
/// symbol, so it is drawn, for the instance alone, with effects and in an envelope.
#[test]
fn an_instance_masked_by_its_own_symbol_shows_through_the_mask() {
    use vectorcraft_doc::live::EnvelopeKind;
    for what in ["plain", "blurred", "roughened", "envelope"] {
        let d = doc(|d| {
            // The art fills the 20 × 20 square that an envelope measures an instance by, and the instance
            // shows it from 20 to 80.
            let art = rect(d, Rect::new(-10.0, -10.0, 10.0, 10.0), [1.0; 3]);
            let mut n = instance_of(d, "Mark", art);
            let shown = |x: f64| NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((x, 50.0)) * Affine::scale(3.0) };
            n.kind = shown(50.0);
            // The mask shows the art from x 50 on.
            let over = shown(80.0);
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Node::new(d.alloc_id(), over), true)));
            let effect = match what {
                "blurred" => Some(("blur.gaussian", serde_json::json!({"radius": 1}))),
                "roughened" => Some(("distort.roughen", serde_json::json!({"size": 1}))),
                _ => None,
            };
            if let Some((id, params)) = effect {
                n.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
            }
            if what != "envelope" {
                return n;
            }
            let envelope = NodeKind::Envelope {
                content: vec![Arc::new(n)],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 10.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            };
            Node::new(d.alloc_id(), envelope)
        });
        let drawn = render(&d);
        assert_near(drawn.pixel(65, 50), [1.0; 3], &format!("{what}, where the mask is white"));
        assert_near(drawn.pixel(32, 50), B, &format!("{what}, where the mask is empty"));
    }
}

/// A group that blends with the art below is drawn offscreen in the box of what it draws. An instance
/// in it of a symbol that holds itself, whose art has no known box, widens it to the canvas when that
/// instance draws or the steps of a blend can show it, not when it is hidden or left out of the frame.
#[test]
fn only_a_drawn_symbol_that_holds_itself_widens_the_offscreen_box_of_a_group() {
    let whole = |what: &str| {
        let mut left_out = None;
        let d = doc(|d| {
            let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Self".into(), xf: Affine::IDENTITY });
            let mark = rect(d, Rect::new(40.0, 40.0, 50.0, 50.0), S);
            let art = group(d, vec![mark, inner], 1.0, Blend::Normal, false);
            let mut shown = instance_of(d, "Self", art);
            // The square that stands for the art in the bounds of the group lies inside `square`.
            shown.kind = NodeKind::SymbolInstance { symbol: "Self".into(), xf: Affine::translate((50.0, 50.0)) };
            let mut hidden = shown.clone();
            hidden.visible = false;
            let held = match what {
                "shown" => shown,
                "hidden" => hidden,
                "in a hidden group" => {
                    let mut g = group(d, vec![shown], 1.0, Blend::Normal, false);
                    g.visible = false;
                    g
                }
                "left out" => {
                    left_out = Some(shown.id);
                    shown
                }
                // The copies of a Repeat have other ids, so they draw.
                "left out in a repeat" => {
                    left_out = Some(shown.id);
                    let copies = vectorcraft_doc::RepeatSpec::radial(vec![Arc::new(shown)], 3, Some(5.0));
                    Node::new(d.alloc_id(), NodeKind::Repeat(copies))
                }
                "blended" => {
                    let mut other = hidden.clone();
                    other.id = d.alloc_id();
                    Node::new(d.alloc_id(), NodeKind::Blend { children: vec![Arc::new(hidden), Arc::new(other)], spec: Default::default() })
                }
                _ => panic!("{what}"),
            };
            let square = multiply(d);
            group(d, vec![square, held], 0.5, Blend::Normal, false)
        });
        let opts = RenderOptions { hidden: left_out.into_iter().collect(), ..Default::default() };
        OFFSCREEN_PIXELS.set(0);
        render_with(&mut Renderer::new(), &d, &opts);
        OFFSCREEN_PIXELS.get() >= 10_000
    };
    for what in ["shown", "blended", "left out in a repeat"] {
        assert!(whole(what), "{what}");
    }
    for what in ["hidden", "in a hidden group", "left out"] {
        assert!(!whole(what), "{what}");
    }
}

/// An instance with Crop Marks, alone or after another effect, draws its symbol's art inside the
/// marks: the instance in the group that the effect makes is not one in the symbol's own art.
#[test]
fn an_instance_with_crop_marks_draws_its_art() {
    let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let shadow = effect("stylize.dropShadow", serde_json::json!({"x": 5, "y": 5, "blur": 0}));
    for effects in [vec![], vec![shadow]] {
        let d = doc(|d| {
            let art = rect(d, Rect::new(20.0, 20.0, 80.0, 80.0), S);
            let mut n = instance_of(d, "Mark", art);
            n.appearance.effects = effects.iter().cloned().chain([effect("cropMarks", serde_json::json!({}))]).collect();
            assert!(effects::has_crop_marks(&n));
            n
        });
        assert_near(render(&d).pixel(50, 50), S, &format!("{effects:?}"));
    }
}

/// An open black path with a sharp corner at `x`, 50.5 pointing left, its stroke `width` wide with
/// a miter that reaches 50 times half the drawn width past the corner.
fn sharp_corner(d: &mut Document, x: f64, width: f64) -> Node {
    use craft_geom::{Anchor, PathData, Point, SubPath};
    let anchors = [(x + 40.0, 49.7), (x, 50.5), (x + 40.0, 51.3)].map(|(x, y)| Anchor::corner(Point::new(x, y)));
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width);
    let stroke = look.stroke_mut().unwrap();
    (stroke.join, stroke.miter_limit) = (vectorcraft_doc::LineJoin::Miter, 100.0);
    Node::path(d.alloc_id(), PathData::single(SubPath::new(anchors.to_vec(), false)), look)
}

/// A stroke drawn wider than its weight keeps its whole miter in the art drawn offscreen: a group
/// that blends with its backdrop, a masked object, an element of a knockout group, an instance of a
/// symbol, a live object, an object with effects, and an element drawn once because of the knockout
/// groups around it.
#[test]
fn a_miter_drawn_wider_than_its_stroke_is_whole_in_offscreen_art() {
    type Make = fn(&mut Document) -> Node;
    let cases: [(&str, Make); 10] = [
        ("group", |d| {
            let mut n = sharp_corner(d, 50.0, 0.01);
            n.blend = Blend::Multiply;
            group(d, vec![n], 0.5, Blend::Normal, false)
        }),
        ("blended group", |d| {
            let mut n = sharp_corner(d, 50.0, 0.01);
            n.blend = Blend::Multiply;
            group(d, vec![n], 1.0, Blend::Multiply, false)
        }),
        ("masked object", |d| {
            let mask = rect(d, Rect::new(0.0, 0.0, 100.0, 100.0), [1.0; 3]);
            let mut n = sharp_corner(d, 50.0, 0.01);
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
            n
        }),
        ("knockout group", |d| {
            let mut n = sharp_corner(d, 50.0, 0.01);
            n.blend = Blend::Multiply;
            // The group is drawn over a region the corner's own box does not set.
            let wide = rect(d, Rect::new(5.0, 5.0, 95.0, 10.0), S);
            let mut g = group(d, vec![wide, n], 1.0, Blend::Normal, false);
            g.knockout = Knockout::On;
            g
        }),
        ("symbol instance", |d| {
            let art = sharp_corner(d, 0.0, 0.01);
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Corner".into(), art: Arc::new(art) });
            let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Corner".into(), xf: Affine::translate((50.0, 0.0)) });
            n.blend = Blend::Multiply;
            group(d, vec![n], 0.5, Blend::Normal, false)
        }),
        ("scaled symbol stroke", |d| {
            let art = sharp_corner(d, 0.0, 1.0);
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Corner".into(), art: Arc::new(art) });
            let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Corner".into(), xf: Affine::translate((50.0, 0.0)) });
            n.scale_art_strokes(0.01);
            n.blend = Blend::Multiply;
            group(d, vec![n], 0.5, Blend::Normal, false)
        }),
        ("overridden symbol stroke", |d| {
            let mut art = sharp_corner(d, 0.0, 0.01);
            art.appearance.set_stroke(Paint::None);
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Corner".into(), art: Arc::new(art) });
            let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Corner".into(), xf: Affine::translate((50.0, 0.0)) });
            n.extras_mut().symbol_overrides =
                vec![vectorcraft_doc::SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
            n.blend = Blend::Multiply;
            group(d, vec![n], 0.5, Blend::Normal, false)
        }),
        ("live object", |d| {
            let mut n = sharp_corner(d, 50.0, 0.01);
            n.blend = Blend::Multiply;
            // One copy, in its source's place: another copy would widen the region.
            let mut spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(n)], 0.0, 0.0);
            if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
                (*rows, *cols) = (1, 1);
            }
            let mut live = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
            live.opacity = 0.5;
            live
        }),
        ("group with an effect", |d| {
            let mut n = sharp_corner(d, 50.0, 0.01);
            n.blend = Blend::Multiply;
            let mut g = group(d, vec![n], 0.5, Blend::Normal, false);
            // The shadow lies behind the art and adds nothing to its bounds.
            let params = serde_json::json!({"x": 0, "y": 0, "blur": 0});
            g.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
            g
        }),
        ("deeply nested knockout element", |d| {
            let n = sharp_corner(d, 50.0, 0.01);
            // An element that holds a group counts as nesting. Nothing here blends, so only the
            // element at half opacity is drawn offscreen.
            let inner = group(d, vec![n], 1.0, Blend::Normal, false);
            let mut g = group(d, vec![inner], 0.5, Blend::Normal, false);
            for _ in 0..=crate::group::MAX_KNOCKOUT_PASSES {
                g = group(d, vec![g], 1.0, Blend::Normal, false);
                g.knockout = Knockout::On;
            }
            g
        }),
    ];
    for (what, make) in cases {
        let d = doc(make);
        let mut r = Renderer::new();
        // Zoomed in first: the reach measured there is shorter.
        let near = Affine::scale(4.0) * Affine::translate((-40.0, -40.0));
        r.render(&d, 100, 100, near, &RenderOptions::default());
        let drawn = render_with(&mut r, &d, &RenderOptions::default());
        let below = drawn.pixel(20, 50);
        assert_near(below, B, "left of the miter");
        for x in 40..=46 {
            assert!(drawn.pixel(x, 50)[0] + 4 < below[0], "{what}: the miter is cut at x {x}: {:?}", drawn.pixel(x, 50));
        }
    }
}

/// Only strokes drawn wider than their weight reach past an object's bounds.
#[test]
fn only_widened_strokes_reach_past_the_bounds() {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let mut d = Document::new(100.0, 100.0);
    let typed = |d: &mut Document, stroke_width: f64| {
        let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width, ..Default::default() };
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::ZERO, "A", style))))
    };
    let (thick, thin) = (sharp_corner(&mut d, 50.0, 1.0), sharp_corner(&mut d, 50.0, 0.01));
    let (thick_type, thin_type) = (typed(&mut d, 5.0), typed(&mut d, 0.01));
    let [thick_art, thin_art] = [("Thick", &thick), ("Thin", &thin)].map(|(name, art)| {
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: Arc::new(art.clone()) });
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::scale(0.1) })
    });
    let symbols = d.symbol_boxes();
    let past = |n: Node, px: f64| crate::changed::widened_past_bounds(&symbols, &n, px).0;
    let holding = |n: &Node| Node::group(NodeId(900), vec![Arc::new(n.clone())]);
    let mut scaled = thick_art.clone();
    scaled.scale_art_strokes(0.01);
    let mut overridden = thin_art.clone();
    overridden.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { stroke: Some(Paint::None), ..Default::default() }];
    assert!(past(holding(&scaled), 1.0) > 0.0, "a scaled stroke is drawn wider");
    assert_eq!(past(holding(&overridden), 1.0), 0.0, "the override removes the stroke");
    let together = |a: &Node, b: &Node| Node::group(NodeId(900), vec![Arc::new(a.clone()), Arc::new(b.clone())]);
    assert!(past(together(&thick_art, &scaled), 1.0) > 0.0, "the scaled instance has its own measurement");
    assert!(past(together(&overridden, &thin_art), 1.0) > 0.0, "the override does not hide the other instance's stroke");
    for (thick, thin) in [(thick, thin), (thick_type, thin_type), (thick_art, thin_art)] {
        assert_eq!(past(holding(&thick), 1.0), 0.0, "no stroke is drawn wider");
        assert!(past(holding(&thick), 20.0) > 0.0, "zoomed out it is");
        assert!(past(holding(&thin), 1.0) > 0.0, "a thin stroke is");
    }
}

/// A bounding crop inside a symbol does not hide the reach of a thin corner in the same group.
#[test]
fn unmeasured_symbol_art_keeps_the_reach_of_a_widened_stroke() {
    use vectorcraft_doc::{ImageBlob, LinkInfo, PlacedDocument, Symbol};
    let mut d = Document::new(100.0, 100.0);
    let corner = sharp_corner(&mut d, 50.0, 0.01);
    let p = PlacedDocument {
        link: LinkInfo::new("placed.vectorcraft"),
        key: "placed".into(),
        bounding: true,
        page_box: Default::default(),
        width: 20.0,
        height: 20.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    d.images.insert(p.key.clone(), ImageBlob::new("application/json", Vec::new()));
    let placed = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p)));
    let art = Node::group(d.alloc_id(), vec![Arc::new(placed), Arc::new(corner.clone())]);
    d.symbols.push(Symbol { dynamic: false, name: "Mixed".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mixed".into(), xf: Affine::IDENTITY });
    let symbols = d.symbol_boxes();
    let past = |n: &Node| crate::changed::widened_past_bounds(&symbols, n, 1.0).0;
    assert!(past(&corner) > 0.0);
    assert_eq!(past(&instance), past(&corner));
}

/// A large symbol keeps the reach of its late paths, and exhausting the symbol budget leaves the
/// reach of ordinary paths available.
#[test]
fn corners_inside_and_after_expensive_symbol_art_keep_their_reach() {
    let mut d = Document::new(100.0, 100.0);
    // The root and its children fill the 65,536-node symbol budget without any strokes.
    let children: Vec<_> = (0..65_535).map(|_| Arc::new(Node::group(d.alloc_id(), vec![]))).collect();
    let mut shorter = children[..39_998].to_vec();
    let art = Node::group(d.alloc_id(), children);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Large".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Large".into(), xf: Affine::IDENTITY });
    let corner = sharp_corner(&mut d, 50.0, 0.01);
    let group = Node::group(d.alloc_id(), vec![Arc::new(instance.clone()), Arc::new(corner.clone())]);
    let symbols = d.symbol_boxes();
    let past = |n: &Node| crate::changed::widened_past_bounds(&symbols, n, 1.0).0;
    assert!(past(&corner) > 0.0);
    assert_eq!(past(&group), past(&corner));

    // The corner is the last child of a 40,000-node symbol.
    shorter.push(Arc::new(corner.clone()));
    d.symbols[0].art = Arc::new(Node::group(d.alloc_id(), shorter));
    let symbols = d.symbol_boxes();
    let past = |n: &Node| crate::changed::widened_past_bounds(&symbols, n, 1.0).0;
    assert_eq!(past(&instance), past(&corner));
}

/// Hidden symbol art counts against the budget for preparing instance overrides.
#[test]
fn oversized_overridden_symbol_adds_no_reach_and_keeps_plain_corner_reach() {
    let mut d = Document::new(100.0, 100.0);
    let corner = sharp_corner(&mut d, 50.0, 0.01);
    let mut unpainted = corner.clone();
    unpainted.appearance.stroke_mut().unwrap().paint = Paint::None;
    let mut children = vec![Arc::new(unpainted)];
    children.extend((0..65_537).map(|_| {
        let mut hidden = Node::group(d.alloc_id(), vec![]);
        hidden.visible = false;
        Arc::new(hidden)
    }));
    let art = Node::group(d.alloc_id(), children);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Large".into(), art: Arc::new(art) });
    let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Large".into(), xf: Affine::IDENTITY });
    instance.extras_mut().symbol_overrides =
        vec![vectorcraft_doc::SymbolOverride { path: vec![0], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
    let group = Node::group(d.alloc_id(), vec![Arc::new(instance.clone()), Arc::new(corner.clone())]);
    let symbols = d.symbol_boxes();
    let past = |n: &Node| crate::changed::widened_past_bounds(&symbols, n, 1.0).0;
    assert!(past(&corner) > 0.0);
    assert_eq!(past(&instance), 0.0, "the overridden art exceeds the copy budget");
    assert_eq!(past(&group), past(&corner));
}

/// The reach of an inline graphic is measured again when its symbol changes: the text that shows it
/// stays the same object.
#[test]
fn the_reach_of_an_inline_graphic_follows_its_symbol() {
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    let mut d = Document::new(100.0, 100.0);
    let art = sharp_corner(&mut d, 0.0, 0.01);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
    let style = CharStyle { size: 20.0, ..Default::default() };
    let mut t = TextObject::point(craft_geom::Point::new(50.0, 50.0), "", style.clone());
    t.runs[0] = TextRun::inline(InlineArt::new("Mark"), style);
    let mut scaled = t.clone();
    scaled.xf = Affine::scale_non_uniform(4.0, 0.25);
    let scaled_text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(scaled)));
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    assert!(crate::changed::widened_past_bounds(&d.symbol_boxes(), &text, 1.0).1, "the reach is not kept with the text");
    let mut past = |change: fn(&mut vectorcraft_doc::StrokeLayer)| {
        let mut art = Node::clone(&d.symbols[0].art);
        change(art.appearance.stroke_mut().unwrap());
        d.symbols[0].art = Arc::new(art);
        crate::changed::widened_past_bounds(&d.symbol_boxes(), &text, 1.0).0
    };
    // Layout can scale the graphic down until a thick stroke is drawn wider than its weight.
    let thick = past(|st| st.width = 1.0);
    assert!(thick >= 25.0, "a quarter of a pixel times the miter limit: {thick}");
    let short = past(|st| st.miter_limit = 1.0);
    assert!(short < thick, "the new miter limit is read: {short}");

    let style = CharStyle {
        stroke: Paint::solid(Color::BLACK),
        stroke_width: 5.0,
        stroke_join: vectorcraft_doc::LineJoin::Miter,
        stroke_miter_limit: 100.0,
        ..Default::default()
    };
    let art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::ZERO, "A", style))));
    d.symbols[0].art = Arc::new(art);
    let typed = crate::changed::widened_past_bounds(&d.symbol_boxes(), &text, 1.0).0;
    assert!(typed >= 25.0, "a quarter of a pixel times the character miter limit: {typed}");
    assert!(typed <= thick, "the character stroke's stored weight stays inside the bounds: {typed}");
    let scaled = crate::changed::widened_past_bounds(&d.symbol_boxes(), &scaled_text, 1.0).0;
    assert_eq!(scaled - 2.0, 4.0 * (typed - 2.0));

    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    let (reach, outside) = crate::changed::widened_past_bounds(&d.symbol_boxes(), &instance, 1.0);
    assert_eq!(reach, 0.0);
    assert!(outside, "the character stroke's reach can change with 9-slice scaling");
}

#[test]
fn inline_character_strokes_follow_the_symbol_natural_size() {
    use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
    let mut d = Document::new(100.0, 100.0);
    let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 0.01, ..Default::default() };
    let art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::ZERO, "A", style))));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
    let style = CharStyle::default();
    let mut t = TextObject::point(craft_geom::Point::ZERO, "", style.clone());
    t.runs[0] = TextRun::inline(InlineArt::new("Mark"), style);
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let normal = crate::changed::widened_past_bounds(&d.symbol_boxes(), &text, 1.0).0;
    d.unknown.insert("symbolSizes".into(), serde_json::json!({ "Mark": [80.0, 5.0] }));
    let wide = crate::changed::widened_past_bounds(&d.symbol_boxes(), &text, 1.0).0;
    assert!(wide > normal);
}

#[test]
fn character_strokes_in_a_stretched_slice_follow_the_cell() {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let mut d = Document::new(100.0, 100.0);
    let style = CharStyle { size: 10.0, stroke: Paint::solid(Color::BLACK), stroke_width: 0.01, ..Default::default() };
    let mut t = TextObject::point(craft_geom::Point::new(50.0, 50.0), "A", style);
    t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).ink_bounds().unwrap());
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t.clone())));
    let frame = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), B);
    let art = Node::group(d.alloc_id(), vec![Arc::new(frame.clone()), Arc::new(text.clone())]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Type".into(), art: Arc::new(art) });
    d.set_symbol_nine_slice("Type", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let xf = Affine::translate((10.0, 20.0)) * Affine::scale_non_uniform(2.0, 1.0);
    let map = d.symbol_slice_map("Type", xf).unwrap();
    t.xf = map.one_cell(&text, &d).unwrap() * t.xf;
    let plain = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Type".into(), xf });
    let symbols = d.symbol_boxes();
    let past = |n: &Node| crate::changed::widened_past_bounds(&symbols, n, 1.0).0;
    let expected = past(&plain);
    assert!(expected > past(&text));
    assert_eq!(past(&instance), expected);

    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Letter".into(), art: Arc::new(text) });
    let nested = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Letter".into(), xf: Affine::IDENTITY });
    d.symbols[0].art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(frame), Arc::new(nested)]));
    let symbols = d.symbol_boxes();
    assert_eq!(crate::changed::widened_past_bounds(&symbols, &instance, 1.0).0, expected);
}

/// 9-slice art too large to place still measures a character stroke at the scales of the cells,
/// not at the scale of the whole instance.
#[test]
fn character_strokes_in_large_sliced_art_follow_the_cells() {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    // In a corner cell, which keeps its size, a 0.4 pt stroke is drawn wider. At the instance's
    // scale it would not be. The middle cell stretches more than the instance, and is squeezed to
    // nothing at half the width, where it draws no stroke.
    for (x, stroke_width, scale) in [(5.0, 0.4, 4.0), (45.0, 0.01, 4.0), (5.0, 0.4, 0.5)] {
        let mut d = Document::new(100.0, 100.0);
        let style = CharStyle { size: 10.0, stroke: Paint::solid(Color::BLACK), stroke_width, ..Default::default() };
        let mut t = TextObject::point(craft_geom::Point::new(x, 20.0), "A", style);
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).ink_bounds().unwrap());
        let text = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))));
        let nested = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Letter".into(), xf: Affine::IDENTITY }));
        let frame = Arc::new(rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), B));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Letter".into(), art: text.clone() });
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Type".into(), art: text.clone() });
        d.set_symbol_nine_slice("Type", Some(vectorcraft_doc::SymbolNineSlice::default()));
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::scale_non_uniform(scale, 1.0) });
        // Hidden objects count toward the copy that placing makes, and here they exceed the limit.
        let mut hidden = Node::group(d.alloc_id(), vec![]);
        hidden.visible = false;
        let hidden = Arc::new(hidden);
        let past = |d: &mut Document, typed: &Arc<Node>, hidden_nodes: usize| {
            let mut children = vec![frame.clone(), typed.clone()];
            children.extend((0..hidden_nodes).map(|_| hidden.clone()));
            d.symbols[1].art = Arc::new(Node::group(NodeId(900), children));
            crate::changed::widened_past_bounds(&d.symbol_boxes(), &instance, 1.0).0
        };
        let placed = past(&mut d, &text, 0);
        assert!(placed > 0.0, "the stroke at {x} is drawn wider in its cell");
        for typed in [&text, &nested] {
            assert_eq!(past(&mut d, typed, 65_537), placed, "the stroke at {x} keeps its reach at {scale}");
        }

        // A nested symbol, with guides or without, is walked once for all the cells: two walks would
        // pass the limit before the last one reaches the letter.
        let empty = Arc::new(Node::group(d.alloc_id(), vec![]));
        let mut children = vec![empty; 40_000];
        let mut guided = children.clone();
        guided.push(frame.clone());
        let art = Arc::new(Node::group(d.alloc_id(), guided));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Guided".into(), art });
        d.set_symbol_nine_slice("Guided", Some(vectorcraft_doc::SymbolNineSlice::default()));
        let guided = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Guided".into(), xf: Affine::IDENTITY }));
        let before = Arc::new(Node::group(d.alloc_id(), vec![guided, nested.clone()]));
        assert_eq!(past(&mut d, &before, 65_537), placed, "the stroke at {x} after a large symbol with guides keeps its reach at {scale}");

        children.push(text.clone());
        d.symbols[0].art = Arc::new(Node::group(d.alloc_id(), children));
        assert_eq!(past(&mut d, &nested, 65_537), placed, "the stroke at {x} in a large nested symbol keeps its reach at {scale}");
    }
}

#[test]
fn a_clip_group_does_not_isolate_its_children() {
    let d = doc(|d| {
        let clip = clip_path(d, Rect::new(30.0, 30.0, 70.0, 70.0));
        let m = multiply(d);
        Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(m)], clip: true })
    });
    let r = render(&d);
    assert_near(r.pixel(50, 50), blend_rgb(Blend::Multiply, B, S), "inside the clip");
    assert_near(r.pixel(25, 25), B, "clipped away");
}

#[test]
fn a_non_isolated_group_inside_a_clip_group_stays_clipped() {
    // The half-opaque group copies its backdrop while the clip is in force: the clip still applies
    // to it and to what follows.
    let d = doc(|d| {
        let clip = clip_path(d, Rect::new(30.0, 30.0, 70.0, 70.0));
        let m = multiply(d);
        let g = group(d, vec![m], 0.5, Blend::Normal, false);
        let after = rect(d, Rect::new(0.0, 60.0, 100.0, 100.0), S);
        let children = [clip, g, after].into_iter().map(Arc::new).collect();
        Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })
    });
    let r = render(&d);
    assert_near(r.pixel(50, 40), lerp(B, blend_rgb(Blend::Multiply, B, S), 0.5), "inside the clip");
    assert_near(r.pixel(25, 50), B, "group clipped away");
    assert_near(r.pixel(50, 65), S, "later art inside the clip");
    assert_near(r.pixel(50, 85), B, "later art clipped away");
}

#[test]
fn a_masked_object_blends_with_the_backdrop() {
    let d = doc(|d| {
        let m = multiply(d);
        let mut g = group(d, vec![m], 1.0, Blend::Normal, false);
        // A 50% grey mask over the whole group.
        let art = rect(d, Rect::new(0.0, 0.0, 100.0, 100.0), [0.5; 3]);
        g.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        g
    });
    assert_near(render(&d).pixel(50, 50), lerp(B, blend_rgb(Blend::Multiply, B, S), 0.5), "masked multiply");
}

#[test]
fn a_non_isolated_group_inside_an_isolated_one_blends_with_its_siblings_below() {
    // An isolated group holding a green square, then a 50% group with the Multiply child: the
    // child multiplies with the green (the isolated group's own art), not with the backdrop.
    const G: [f32; 3] = [0.2, 0.9, 0.4];
    let d = doc(|d| {
        let green = rect(d, Rect::new(10.0, 10.0, 90.0, 90.0), G);
        let m = multiply(d);
        let inner = group(d, vec![m], 0.5, Blend::Normal, false);
        group(d, vec![green, inner], 1.0, Blend::Normal, true)
    });
    assert_near(render(&d).pixel(50, 50), lerp(G, blend_rgb(Blend::Multiply, G, S), 0.5), "multiplied with the sibling");
}

/// Two translucent groups in each other, both as large as the page, fit the offscreen budget: the
/// Multiply child reaches the backdrop through both.
#[test]
fn a_multiply_child_of_two_page_sized_translucent_groups_multiplies_with_the_backdrop() {
    let d = doc(|d| {
        let m = multiply_in(d, Rect::new(0.0, 0.0, 100.0, 100.0), S);
        let inner = group(d, vec![m], 0.9, Blend::Normal, false);
        group(d, vec![inner], 0.9, Blend::Normal, false)
    });
    let mut r = Renderer::new();
    let frame = render_with(&mut r, &d, &RenderOptions::default());
    assert_near(frame.pixel(50, 50), lerp(B, blend_rgb(Blend::Multiply, B, S), 0.81), "multiplied through both groups");
    assert_eq!(r.stats.view_sized, 0, "both groups fit the budget");
    assert_eq!(r.offscreen_live, 0);
}

#[test]
fn a_non_isolated_knockout_group_composites_its_children_against_the_backdrop() {
    // Two Multiply squares overlapping at 40..60 in a knockout group: in the overlap the top one
    // multiplies with the backdrop only (it knocks out the one below).
    const T: [f32; 3] = [1.0, 0.4, 0.6];
    for isolate in [false, true] {
        let d = doc(|d| {
            let mut lower = rect(d, Rect::new(10.0, 10.0, 60.0, 90.0), S);
            let mut upper = rect(d, Rect::new(40.0, 10.0, 90.0, 90.0), T);
            (lower.blend, upper.blend) = (Blend::Multiply, Blend::Multiply);
            let mut g = group(d, vec![lower, upper], 1.0, Blend::Normal, isolate);
            g.knockout = Knockout::On;
            g
        });
        let r = render(&d);
        let (overlap, alone) = if isolate { (T, S) } else { (blend_rgb(Blend::Multiply, B, T), blend_rgb(Blend::Multiply, B, S)) };
        assert_near(r.pixel(50, 50), overlap, &format!("overlap, isolate {isolate}"));
        assert_near(r.pixel(20, 50), alone, &format!("lower alone, isolate {isolate}"));
    }
}

#[test]
fn a_knockout_group_paints_through_nested_neutral_groups_in_order() {
    const T: [f32; 3] = [1.0, 0.4, 0.6];
    for isolate in [false, true] {
        let make = |nested| {
            doc(|d| {
                let mut lower = rect(d, Rect::new(10.0, 10.0, 60.0, 90.0), S);
                let mut upper = rect(d, Rect::new(40.0, 10.0, 90.0, 90.0), T);
                (lower.blend, upper.blend) = (Blend::Multiply, Blend::Multiply);
                let children = if nested {
                    let mut hidden = rect(d, Rect::new(10.0, 10.0, 90.0, 90.0), [0.0, 1.0, 0.0]);
                    hidden.visible = false;
                    let inner = group(d, vec![hidden, upper], 1.0, Blend::Normal, false);
                    assert!(inner.passes_knockout_through());
                    vec![lower, inner]
                } else {
                    vec![lower, upper]
                };
                let mut outer = group(d, children, 1.0, Blend::Normal, isolate);
                outer.knockout = Knockout::On;
                outer
            })
        };
        let flat = render(&make(false));
        let nested = render(&make(true));
        for (x, y) in [(20, 50), (50, 50), (80, 50)] {
            assert_eq!(nested.pixel(x, y), flat.pixel(x, y), "paint order and backdrop at ({x}, {y}), isolated {isolate}");
        }
    }
}

#[test]
fn a_knockout_group_weights_a_partly_covered_pixel_by_the_coverage_once() {
    // The upper Multiply square's left edge covers half of pixel column 40. There the upper square
    // takes half of the pixel with its color composited against the backdrop, and the lower one
    // keeps the other half (ISO 32000-1 §11.4.6). Right of x = 70 the backdrop is a stripe of
    // another color, which the upper square multiplies with.
    const T: [f32; 3] = [1.0, 0.4, 0.6];
    const STRIPE: [f32; 3] = [0.3, 0.7, 0.9];
    for isolate in [false, true] {
        let mut d = doc(|d| {
            let mut lower = rect(d, Rect::new(10.0, 10.0, 60.0, 90.0), S);
            let mut upper = rect(d, Rect::new(40.5, 10.0, 90.0, 90.0), T);
            (lower.blend, upper.blend) = (Blend::Multiply, Blend::Multiply);
            let mut g = group(d, vec![lower, upper], 1.0, Blend::Normal, isolate);
            g.knockout = Knockout::On;
            g
        });
        let stripe = rect(&mut d, Rect::new(70.0, 0.0, 100.0, 100.0), STRIPE);
        let l = d.layers[0].id;
        d.insert(Some(l), 1, stripe).unwrap();
        let r = render(&d);
        // Isolated, each square multiplies with nothing and shows its own color.
        let multiplied = |b: [f32; 3], c: [f32; 3]| if isolate { c } else { blend_rgb(Blend::Multiply, b, c) };
        assert_near(r.pixel(40, 50), lerp(multiplied(B, S), multiplied(B, T), 0.5), &format!("half-covered edge, isolate {isolate}"));
        assert_near(r.pixel(80, 50), multiplied(STRIPE, T), &format!("over the stripe, isolate {isolate}"));
    }
}

#[test]
fn trim_view_page_group_and_threads_keep_the_non_isolated_look() {
    let d = doc(|d| {
        let m = multiply(d);
        group(d, vec![m], 0.5, Blend::Normal, false)
    });
    let want = lerp(B, blend_rgb(Blend::Multiply, B, S), 0.5);
    let trim = RenderOptions { trim: true, ..Default::default() };
    assert_near(render_with(&mut Renderer::new(), &d, &trim).pixel(50, 50), want, "trim view");
    let mut paged = d.clone();
    paged.page_isolate = true;
    assert_near(render(&paged).pixel(50, 50), want, "isolated page group");
    let mut threaded = Renderer::new();
    threaded.threads = 2;
    let single = render(&d);
    let multi = render_with(&mut threaded, &d, &RenderOptions::default());
    assert_eq!(single.pixels, multi.pixels, "multithreaded rendering copies the backdrop the same way");
}

#[test]
fn copying_the_backdrop_changes_nothing_without_blending() {
    // A plain 50% group renders the same with or without an invisible blending group drawn first
    // (which makes the renderer start again from a picture of the page and mix it back in).
    let plain = doc(|d| {
        let c = rect(d, Rect::new(20.0, 20.0, 80.0, 80.0), S);
        group(d, vec![c], 0.5, Blend::Normal, false)
    });
    let mut flattened = plain.clone();
    let m = multiply(&mut flattened);
    let g = group(&mut flattened, vec![m], 0.5, Blend::Normal, false);
    let l = flattened.layers[0].id;
    // Behind everything but the backdrop, and fully transparent: only the copy happens.
    let mut g = g;
    g.children_mut().unwrap().iter_mut().for_each(|c| Arc::make_mut(c).opacity = 0.0);
    flattened.insert(Some(l), 1, g).unwrap();
    let (a, b) = (render(&plain).pixels, render(&flattened).pixels);
    let worst = a.iter().zip(&b).map(|(x, y)| (*x as i32 - *y as i32).abs()).max().unwrap();
    assert!(worst <= 1, "differs by {worst}/255");
}

/// A 300 × 300 page: the backdrop with a 60% stripe over its right half, then nine objects that
/// do not overlap. Each object copies its backdrop or is drawn between objects that do. Object `i`
/// is on the page when `with(i)` is true.
fn objects_apart(with: impl Fn(usize) -> bool) -> Document {
    let mut d = Document::new(300.0, 300.0);
    let below = rect(&mut d, Rect::new(0.0, 0.0, 300.0, 300.0), B);
    let mut stripe = rect(&mut d, Rect::new(150.0, 0.0, 300.0, 300.0), [0.1, 0.3, 0.9]);
    stripe.opacity = 0.6;
    let cell = |x: f64, y: f64| Rect::new(x, y, x + 50.0, y + 50.0);
    let mut objects = vec![];
    // Objects 0 and 1 are a 50% group and a 70% Screen group, each holding a Multiply child.
    let m = multiply_in(&mut d, cell(10.0, 10.0), S);
    objects.push(group(&mut d, vec![m], 0.5, Blend::Normal, false));
    let m = multiply_in(&mut d, cell(110.0, 10.0), S);
    objects.push(group(&mut d, vec![m], 0.7, Blend::Screen, false));
    // Object 2 is a masked group holding a Multiply child. Its mask art holds a 50% group with a
    // Multiply child.
    let m = multiply_in(&mut d, cell(210.0, 10.0), S);
    let mut masked = group(&mut d, vec![m], 1.0, Blend::Normal, false);
    let white = rect(&mut d, cell(205.0, 5.0), [1.0; 3]);
    let gray = multiply_in(&mut d, Rect::new(220.0, 20.0, 250.0, 50.0), [0.5; 3]);
    let half = group(&mut d, vec![gray], 0.5, Blend::Normal, false);
    let art = group(&mut d, vec![white, half], 1.0, Blend::Normal, false);
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
    objects.push(masked);
    // Object 3 is a knockout group of two Multiply rectangles that overlap.
    let lower = multiply_in(&mut d, Rect::new(10.0, 110.0, 45.0, 160.0), S);
    let upper = multiply_in(&mut d, Rect::new(25.0, 110.0, 60.0, 160.0), [1.0, 0.4, 0.6]);
    let mut knockout = group(&mut d, vec![lower, upper], 1.0, Blend::Normal, false);
    knockout.knockout = Knockout::On;
    objects.push(knockout);
    // Object 4 is an isolated group that holds a 50% group with a Multiply child.
    let green = rect(&mut d, cell(110.0, 110.0), [0.2, 0.9, 0.4]);
    let m = multiply_in(&mut d, Rect::new(120.0, 120.0, 150.0, 150.0), S);
    let half = group(&mut d, vec![m], 0.5, Blend::Normal, false);
    objects.push(group(&mut d, vec![green, half], 1.0, Blend::Normal, true));
    // Object 5 is a clip group that holds a 50% group with a Multiply child and a rectangle after
    // the group.
    let clip = clip_path(&mut d, Rect::new(215.0, 115.0, 255.0, 155.0));
    let m = multiply_in(&mut d, cell(210.0, 110.0), S);
    let half = group(&mut d, vec![m], 0.5, Blend::Normal, false);
    let after = rect(&mut d, Rect::new(210.0, 140.0, 260.0, 160.0), [0.9, 0.9, 0.1]);
    let children = [clip, half, after].into_iter().map(Arc::new).collect();
    objects.push(Node::new(d.alloc_id(), NodeKind::Group { children, clip: true }));
    // Object 6 is a 50% rectangle that is not in a group.
    let mut plain = rect(&mut d, cell(10.0, 210.0), [0.3, 0.2, 0.8]);
    plain.opacity = 0.5;
    objects.push(plain);
    // Object 7 is a Screen group at 100% holding a Multiply child.
    let m = multiply_in(&mut d, cell(110.0, 210.0), S);
    objects.push(group(&mut d, vec![m], 1.0, Blend::Screen, false));
    // Object 8 is a 50% group whose Multiply child reaches past the page's corner.
    let m = multiply_in(&mut d, Rect::new(260.0, 260.0, 330.0, 330.0), S);
    objects.push(group(&mut d, vec![m], 0.5, Blend::Normal, false));
    let l = d.layers[0].id;
    let kept = objects.into_iter().enumerate().filter(|(i, _)| with(*i)).map(|(_, n)| n);
    for n in [below, stripe].into_iter().chain(kept) {
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    d
}

/// The renderer copies the backdrop of several objects in one frame, each from the picture of what
/// it drew before that object. The frame equals the page drawn with each object alone, pixel for
/// pixel, when it is drawn on one thread and on two, turned, composited in floating point, inside
/// an isolated page group, zoomed in until the first group fills the frame, and as the renderer's
/// next frame.
#[test]
fn objects_that_copy_their_backdrop_draw_as_they_do_alone() {
    let (all, none) = (objects_apart(|_| true), objects_apart(|_| false));
    let alone: Vec<Document> = (0..9).map(|i| objects_apart(|j| j == i)).collect();
    let (plain, precise) = (RenderOptions::default(), RenderOptions { precise: true, ..Default::default() });
    let turned = Affine::rotate_about(0.35, craft_geom::Point::new(150.0, 150.0));
    let zoomed = Affine::translate((150.0, 150.0)) * Affine::scale(6.0) * Affine::translate((-35.0, -35.0));
    for (what, threads, view, opts, isolate) in [
        ("one thread", 0, Affine::IDENTITY, &plain, false),
        ("two threads", 2, Affine::IDENTITY, &plain, false),
        ("turned", 0, turned, &plain, false),
        ("floating point", 0, Affine::IDENTITY, &precise, false),
        ("isolated page", 0, Affine::IDENTITY, &plain, true),
        ("zoomed", 0, zoomed, &plain, false),
    ] {
        let mut r = Renderer::new();
        r.threads = threads;
        let mut draw = |d: &Document| {
            let mut d = d.clone();
            d.page_isolate = isolate;
            r.render(&d, 300, 300, view, opts).pixels
        };
        let below = draw(&none);
        let mut want = below.clone();
        for d in &alone {
            let one = draw(d);
            for ((w, o), b) in want.as_chunks_mut::<4>().0.iter_mut().zip(one.as_chunks::<4>().0).zip(below.as_chunks::<4>().0) {
                if o != b {
                    assert_eq!(*w, *b, "{what}: two objects draw on one pixel");
                    *w = *o;
                }
            }
        }
        for frame in 1..=2 {
            let got = draw(&all);
            let differ: Vec<usize> = (0..300 * 300).filter(|i| got[i * 4..i * 4 + 4] != want[i * 4..i * 4 + 4]).collect();
            let at = differ.first().map(|i| (i % 300, i / 300));
            assert!(differ.is_empty(), "{what}, frame {frame}: {} pixels differ, the first at {at:?}", differ.len());
        }
    }
}

/// The renderer copies the backdrop of twenty 50% groups with Multiply children on a 400 × 400
/// page. The images it draws in that frame add up to fewer pixels than the page: it draws no
/// picture of the page back after a copy.
#[test]
fn backdrop_copies_draw_no_picture_of_the_page_back() {
    let mut d = Document::new(400.0, 400.0);
    let l = d.layers[0].id;
    let below = rect(&mut d, Rect::new(0.0, 0.0, 400.0, 400.0), B);
    d.insert(Some(l), usize::MAX, below).unwrap();
    for i in 0..20u32 {
        let (x, y) = (10.0 + f64::from(i % 5) * 80.0, 10.0 + f64::from(i / 5) * 80.0);
        let m = multiply_in(&mut d, Rect::new(x, y, x + 20.0, y + 20.0), S);
        let g = group(&mut d, vec![m], 0.5, Blend::Normal, false);
        d.insert(Some(l), usize::MAX, g).unwrap();
    }
    let drawn = || crate::group::PIXELS_DRAWN.with(std::cell::Cell::get);
    for threads in [0, 2] {
        let mut r = Renderer::new();
        r.threads = threads;
        let before = drawn();
        let frame = r.render(&d, 400, 400, Affine::IDENTITY, &RenderOptions::default());
        let images = drawn() - before;
        assert!(images < 400 * 400, "threads {threads}: {images} pixels drawn as images");
        assert_near(frame.pixel(20, 20), lerp(B, blend_rgb(Blend::Multiply, B, S), 0.5), "inside a group");
    }
}

/// Isolation mode (#833): the art around the isolated group draws at half opacity, above it as
/// well as below; the group's own art as usual.
#[test]
fn isolation_mode_dims_the_art_around_the_isolated_group() {
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let below = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), [0.0, 0.0, 0.0]);
    let inside = rect(&mut d, Rect::new(60.0, 60.0, 100.0, 100.0), [0.0, 0.0, 0.0]);
    let above = rect(&mut d, Rect::new(60.0, 0.0, 100.0, 40.0), [0.0, 0.0, 0.0]);
    let g = group(&mut d, vec![inside], 1.0, Blend::Normal, false);
    let gid = g.id;
    for n in [below, g, above] {
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    let alpha = |img: &Rendered, x: usize, y: usize| img.pixels[(y * 100 + x) * 4 + 3];
    let plain = render(&d);
    let isolated = |id| render_with(&mut Renderer::new(), &d, &RenderOptions { isolated: Some(id), ..Default::default() });
    let dimmed = isolated(gid);
    assert_eq!(alpha(&dimmed, 80, 80), 255, "the isolated group's art");
    for (x, y) in [(20, 20), (80, 20)] {
        assert_eq!(alpha(&plain, x, y), 255);
        assert!((120..=135).contains(&alpha(&dimmed, x, y)), "({x}, {y}): {}", alpha(&dimmed, x, y));
    }
    // An object that isn't in the document dims nothing.
    assert_eq!(isolated(NodeId(u64::MAX)).pixels, plain.pixels);
}

/// Isolation mode doesn't dim the opacity mask of the isolated object or of a group around it: a
/// white mask, a path or a group of one, shows the masked art whole. The art around the isolated
/// object still dims after the mask is drawn.
#[test]
fn isolation_mode_does_not_dim_the_opacity_mask_of_the_isolated_art() {
    let page = Rect::new(0.0, 0.0, 100.0, 100.0);
    for grouped in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let l = d.layers[0].id;
        let inside = rect(&mut d, Rect::new(10.0, 10.0, 40.0, 40.0), [0.0, 0.0, 0.0]);
        let beside = rect(&mut d, Rect::new(60.0, 10.0, 90.0, 40.0), [0.0, 0.0, 0.0]);
        let inner = group(&mut d, vec![inside], 1.0, Blend::Normal, false);
        let mut mask = rect(&mut d, page, [1.0, 1.0, 1.0]);
        if grouped {
            mask = group(&mut d, vec![mask], 1.0, Blend::Normal, false);
        }
        // The group beside it has the mask too, drawn while that group is dimmed.
        let beside = group(&mut d, vec![beside], 1.0, Blend::Normal, false).with_mask(Some(Box::new(OpacityMask::new(mask.clone(), true))));
        let inner_id = inner.id;
        let outer = group(&mut d, vec![inner, beside], 1.0, Blend::Normal, false).with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        let outer_id = outer.id;
        d.insert(Some(l), usize::MAX, outer).unwrap();
        let alphas = |isolated: Option<NodeId>| {
            let img = render_with(&mut Renderer::new(), &d, &RenderOptions { isolated, ..Default::default() });
            (img.pixel(25, 25)[3], img.pixel(75, 25)[3])
        };
        assert_eq!(alphas(None), (255, 255), "grouped {grouped}: outside isolation mode");
        assert_eq!(alphas(Some(outer_id)), (255, 255), "grouped {grouped}: the masked group isolated");
        let (isolated, around) = alphas(Some(inner_id));
        assert_eq!(isolated, 255, "grouped {grouped}: a group in the masked group isolated");
        assert!((120..=135).contains(&around), "grouped {grouped}: the art beside it: {around}");
    }
}

/// Isolation mode draws the brush art of an isolated path as usual.
#[test]
fn isolation_mode_does_not_dim_the_brush_art_of_the_isolated_path() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let art = rect(&mut d, Rect::new(0.0, 0.0, 80.0, 20.0), [0.0, 0.0, 0.0]);
    let kind = BrushKind::Art(ArtBrush { art, colorization: Colorization::None, ..Default::default() });
    vectorcraft_brush::store(&mut d, &[Brush { name: "Bar".into(), kind }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("Bar".into());
    let line = Node::path(d.alloc_id(), shapes::line((10.0, 50.0).into(), (90.0, 50.0).into()), look);
    let id = line.id;
    d.insert(Some(l), usize::MAX, line).unwrap();
    let other = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), [0.0, 0.0, 0.0]);
    let other_id = other.id;
    d.insert(Some(l), usize::MAX, other).unwrap();
    // One renderer draws every frame, so what a frame leaves behind shows in the next.
    let mut r = Renderer::new();
    let mut alphas = |isolated| {
        let img = render_with(&mut r, &d, &RenderOptions { isolated, ..Default::default() });
        (img.pixel(50, 50)[3], img.pixel(10, 10)[3])
    };
    assert_eq!(alphas(None), (255, 255), "outside isolation mode");
    let (brushed, around) = alphas(Some(id));
    assert_eq!(brushed, 255, "the path isolated");
    assert!((120..=135).contains(&around), "the art around the path: {around}");
    let (brushed, isolated) = alphas(Some(other_id));
    assert_eq!(isolated, 255, "the other object isolated");
    assert!((120..=135).contains(&brushed), "the brush art around it: {brushed}");
}

/// A document with a full-page rectangle of the page color of [`isolated_view`] at the bottom: art
/// for the art over it to blend with, which looks the same however far it is dimmed.
fn doc_over_page_art() -> Document {
    let mut d = Document::new(100.0, 100.0);
    let page = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), B);
    d.insert(Some(d.layers[0].id), usize::MAX, page).unwrap();
    d
}

/// The color [`S`] takes in `blend` over the art of [`doc_over_page_art`] dimmed to `dim`: that art
/// is `dim` opaque, and what is transparent below a color leaves it as it is.
fn blended_over_page(blend: Blend, dim: f32) -> [f32; 3] {
    lerp(S, blend_rgb(blend, B, S), dim)
}

/// The screen view of `d` over the page color [`B`], with `isolated` isolated and the art around it at `dim`.
fn isolated_view(d: &Document, isolated: NodeId, dim: f32) -> Rendered {
    let [r, g, b] = to8(B);
    let opts = RenderOptions { background: Some([r, g, b, 255]), isolated: Some(isolated), isolation_dim: dim, ..Default::default() };
    render_with(&mut Renderer::new(), d, &opts)
}

/// In a knockout group, each run of elements around the isolated object draws dimmed as one, plain
/// paths as well as groups. It knocks out what is below it by as much as it shows: at 0% it leaves
/// the isolated object whole, and at 100% the group draws as it does outside isolation mode.
#[test]
fn isolation_mode_dims_the_elements_of_a_knockout_group_around_the_isolated_object() {
    const RED: [f32; 3] = [1.0, 0.0, 0.0];
    const GREEN: [f32; 3] = [0.0, 1.0, 0.0];
    type Make = fn(&mut Document, Node) -> Node;
    let isolated: [(&str, Make); 4] = [
        ("a path", |_, n| n),
        ("a neutral group", |d, n| group(d, vec![n], 1.0, Blend::Normal, false)),
        ("a neutral group of one element", |d, n| {
            let mut inner = group(d, vec![n], 1.0, Blend::Normal, false);
            inner.knockout = Knockout::Off;
            group(d, vec![inner], 1.0, Blend::Normal, false)
        }),
        ("one element", |d, n| {
            let mut g = group(d, vec![n], 1.0, Blend::Normal, false);
            g.knockout = Knockout::Off;
            g
        }),
    ];
    for (what, make) in isolated {
        for (opacity, blend) in [(1.0, Blend::Normal), (0.5, Blend::Normal), (1.0, Blend::Multiply), (0.5, Blend::Multiply)] {
            let mut d = doc_over_page_art();
            let red = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), RED);
            let over_red = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), S);
            let inside = rect(&mut d, Rect::new(20.0, 20.0, 60.0, 60.0), GREEN);
            let inside = make(&mut d, inside);
            let id = inside.id;
            let mut above = rect(&mut d, Rect::new(50.0, 50.0, 90.0, 90.0), S);
            (above.opacity, above.blend) = (opacity, blend);
            let mut knockout = group(&mut d, vec![red, over_red, inside, above], 1.0, Blend::Normal, false);
            knockout.knockout = Knockout::On;
            d.insert(Some(d.layers[0].id), usize::MAX, knockout).unwrap();
            for dim in [0.0, 0.5, 1.0] {
                // What the element above shows over the page once it has knocked out the art below it.
                let shown = lerp(B, blended_over_page(blend, dim), opacity);
                let img = isolated_view(&d, id, dim);
                let case = |place: &str| format!("{what}, {opacity} {blend:?}, dimmed to {dim}: {place}");
                assert_near(img.pixel(30, 10), lerp(B, RED, dim), &case("the path below"));
                assert_near(img.pixel(10, 10), lerp(B, S, dim), &case("two paths below"));
                assert_near(img.pixel(30, 30), GREEN, &case("the isolated object over the path below"));
                assert_near(img.pixel(55, 55), lerp(GREEN, shown, dim), &case("the path above, over the isolated object"));
                assert_near(img.pixel(80, 80), lerp(B, shown, dim), &case("the path above"));
            }
        }
    }
}

#[test]
fn isolation_mode_dims_siblings_inside_and_above_a_knockout_element() {
    const GREEN: [f32; 3] = [0.0, 1.0, 0.0];
    const RED: [f32; 3] = [1.0, 0.0, 0.0];
    let mut d = doc_over_page_art();
    let object = rect(&mut d, Rect::new(20.0, 20.0, 60.0, 60.0), GREEN);
    let isolated = object.id;
    let beside = rect(&mut d, Rect::new(10.0, 65.0, 40.0, 90.0), RED);
    let mut element = group(&mut d, vec![object, beside], 1.0, Blend::Normal, false);
    element.knockout = Knockout::Off;
    let above = rect(&mut d, Rect::new(50.0, 50.0, 90.0, 90.0), S);
    let mut knockout = group(&mut d, vec![element, above], 1.0, Blend::Normal, false);
    knockout.knockout = Knockout::On;
    d.insert(Some(d.layers[0].id), usize::MAX, knockout).unwrap();

    for dim in [0.0, 0.5, 1.0] {
        let img = isolated_view(&d, isolated, dim);
        let case = |place: &str| format!("{place} at dim {dim}");
        assert_near(img.pixel(30, 30), GREEN, &case("the isolated object"));
        assert_near(img.pixel(20, 75), lerp(B, RED, dim), &case("the sibling inside the element"));
        assert_near(img.pixel(80, 80), lerp(B, S, dim), &case("the sibling above the element"));
        assert_near(img.pixel(55, 55), lerp(GREEN, S, dim), &case("the sibling over the isolated object"));
    }
}

/// Art around the isolated object keeps its blend mode while it is dimmed: it blends with the art
/// below it, and that result fades. A path and a group beside the object, and a path at the top level.
#[test]
fn isolation_mode_blends_the_dimmed_art_with_the_art_below_it() {
    const GREEN: [f32; 3] = [0.2, 0.9, 0.4];
    let mut d = doc_over_page_art();
    let layer = d.layers[0].id;
    let inside = rect(&mut d, Rect::new(20.0, 20.0, 80.0, 80.0), GREEN);
    let id = inside.id;
    let path = multiply_in(&mut d, Rect::new(10.0, 10.0, 40.0, 40.0), S);
    let member = multiply_in(&mut d, Rect::new(60.0, 10.0, 90.0, 40.0), S);
    let grouped = group(&mut d, vec![member], 1.0, Blend::Normal, false);
    let holder = group(&mut d, vec![inside, path, grouped], 1.0, Blend::Normal, false);
    let top = multiply_in(&mut d, Rect::new(10.0, 60.0, 40.0, 90.0), S);
    for n in [holder, top] {
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    for dim in [0.0, 0.5, 0.9, 1.0] {
        let img = isolated_view(&d, id, dim);
        for (what, over_page, over_object) in
            [("a path", (15, 15), (30, 30)), ("a group", (85, 15), (70, 30)), ("at the top level", (15, 85), (30, 70))]
        {
            let [page, object] = [blended_over_page(Blend::Multiply, dim), blend_rgb(Blend::Multiply, GREEN, S)];
            for (below, shown, (x, y)) in [(B, page, over_page), (GREEN, object, over_object)] {
                let want = lerp(below, shown, dim);
                assert_near(img.pixel(x, y), want, &format!("{what}, dimmed to {dim}, at {x}, {y}"));
            }
        }
    }
}

/// The fill and stroke that a clipping path paints are art around an object isolated inside its clip
/// group: they draw dimmed, in their blend mode. With the clip group isolated they draw as usual.
#[test]
fn isolation_mode_dims_the_paint_of_the_clipping_path_around_the_isolated_object() {
    const GREEN: [f32; 3] = [0.0, 1.0, 0.0];
    const BLACK: [f32; 3] = [0.0; 3];
    for (knockout, blend) in [(Knockout::Neutral, Blend::Normal), (Knockout::On, Blend::Normal), (Knockout::Neutral, Blend::Multiply)] {
        let mut d = doc_over_page_art();
        let paint = Appearance::basic(Paint::solid(Color::rgb(S[0], S[1], S[2])), Paint::solid(Color::BLACK), 8.0);
        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 80.0, 80.0)), paint);
        clip.blend = blend;
        let inside = rect(&mut d, Rect::new(40.0, 40.0, 60.0, 60.0), GREEN);
        let inside_id = inside.id;
        let mut clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(inside)], clip: true });
        clipped.knockout = knockout;
        let clipped_id = clipped.id;
        d.insert(Some(d.layers[0].id), usize::MAX, clipped).unwrap();
        for dim in [0.0, 0.5, 1.0] {
            for (isolated, strength) in [(inside_id, dim), (clipped_id, 1.0)] {
                let img = isolated_view(&d, isolated, dim);
                let case = |place: &str| format!("{knockout:?}, {blend:?}, {isolated:?} isolated, dimmed to {dim}: {place}");
                assert_near(img.pixel(25, 25), lerp(B, blended_over_page(blend, dim), strength), &case("the fill"));
                assert_near(img.pixel(7, 45), lerp(B, BLACK, strength), &case("the stroke beside the fill"));
                assert_near(img.pixel(50, 50), GREEN, &case("the clipped object"));
            }
        }
    }
}

#[test]
fn isolating_an_unpainted_clipping_path_dims_its_single_image() {
    use vectorcraft_doc::{ImageBlob, ImageObject};

    const RED: [f32; 3] = [1.0, 0.0, 0.0];
    let mut d = doc_over_page_art();
    let png = super::encoded(image::RgbImage::from_pixel(40, 40, image::Rgb(to8(RED))).into(), image::ImageFormat::Png);
    d.images.insert("red".into(), ImageBlob::new("image/png", png));
    let im = ImageObject {
        key: "red".into(),
        width: 40,
        height: 40,
        xf: Affine::translate((20.0, 20.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    let clip = clip_path(&mut d, Rect::new(25.0, 25.0, 55.0, 55.0));
    let isolated = clip.id;
    let region = clip.path_data().unwrap().to_bezpath();
    assert!(matches!(&image.kind, NodeKind::Image(im) if crate::blobs::plain_image(&image, im, Some(&region))));
    let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(image)], clip: true });
    d.insert(Some(d.layers[0].id), usize::MAX, clipped).unwrap();

    for dim in [0.0, 0.5, 1.0] {
        let img = isolated_view(&d, isolated, dim);
        assert_near(img.pixel(40, 40), lerp(B, RED, dim), &format!("the clipped image at dim {dim}"));
    }
}

/// In Outline view, the clipping path and the members of a clip group around the isolated object draw
/// dimmed, a plain path as well as a group.
#[test]
fn isolation_mode_dims_the_members_of_a_clip_group_in_outline_view() {
    let mut d = Document::new(100.0, 100.0);
    let clip = clip_path(&mut d, Rect::new(5.0, 5.0, 95.0, 95.0));
    let path = rect(&mut d, Rect::new(15.0, 15.0, 35.0, 35.0), [0.0; 3]);
    let member = rect(&mut d, Rect::new(45.0, 15.0, 65.0, 35.0), [0.0; 3]);
    let grouped = group(&mut d, vec![member], 1.0, Blend::Normal, false);
    let inside = rect(&mut d, Rect::new(15.0, 55.0, 35.0, 75.0), [0.0; 3]);
    let id = inside.id;
    let children = [clip, path, grouped, inside].into_iter().map(Arc::new).collect();
    let clipped = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
    d.insert(Some(d.layers[0].id), usize::MAX, clipped).unwrap();
    // The darkest pixel across the left edge of each object, in the red channel over white.
    let edges = |isolation_dim: f32| {
        let opts = RenderOptions { background: Some([255; 4]), isolated: Some(id), isolation_dim, outline: true, ..Default::default() };
        let img = render_with(&mut Renderer::new(), &d, &opts);
        [(5, 45), (15, 25), (45, 25), (15, 65)].map(|(x, y)| (x - 2..x + 2).map(|x| img.pixel(x, y)[0]).min().unwrap())
    };
    let [none, half, full] = [0.0, 0.5, 1.0].map(edges);
    for (i, what) in ["the clipping path", "a path", "a group"].into_iter().enumerate() {
        assert_eq!(none[i], 255, "{what} at 0%");
        assert!(full[i] < half[i] && half[i] < 255, "{what}: {} at 50%, {} at 100%", half[i], full[i]);
    }
    assert!(full[3] < 255 && none[3] == full[3] && half[3] == full[3], "the isolated path: {}, {}, {}", none[3], half[3], full[3]);
}

/// A layer with Preview off around the isolated object shows the outline of a clipped object whole, past
/// its clipping path, also when a layer beside it blends and the two are dimmed as one.
#[test]
fn an_outlined_layer_around_the_isolated_object_is_whole_beside_a_blending_layer() {
    let edge = |blend: Blend| {
        let mut d = Document::new(100.0, 100.0);
        let clip = clip_path(&mut d, Rect::new(5.0, 5.0, 25.0, 55.0));
        let member = rect(&mut d, Rect::new(15.0, 15.0, 65.0, 35.0), [0.0; 3]);
        let children = [clip, member].into_iter().map(Arc::new).collect();
        let clipped = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
        let beside = rect(&mut d, Rect::new(5.0, 60.0, 25.0, 80.0), S);
        let isolated = rect(&mut d, Rect::new(70.0, 70.0, 90.0, 90.0), S);
        let id = isolated.id;
        let mut layers = [clipped, beside, isolated].map(|art| {
            let mut layer = Node::layer(d.alloc_id(), "Layer", vectorcraft_doc::LayerColor::Preset(0));
            layer.children_mut().unwrap().push(Arc::new(art));
            layer
        });
        let NodeKind::Layer { preview, .. } = &mut layers[0].kind else { panic!("a layer") };
        *preview = false;
        layers[1].blend = blend;
        d.layers = layers.into_iter().map(Arc::new).collect();
        let opts = RenderOptions { background: Some([255; 4]), isolated: Some(id), isolation_dim: 0.5, ..Default::default() };
        let img = render_with(&mut Renderer::new(), &d, &opts);
        // The darkest pixel across the right edge of the clipped rectangle.
        (63..67).map(|x| img.pixel(x, 25)[0]).min().unwrap()
    };
    let (normal, multiplied) = (edge(Blend::Normal), edge(Blend::Multiply));
    assert!(normal < 250, "the edge shows beside a layer that does not blend: {normal}");
    assert!(multiplied.abs_diff(normal) <= 2, "{multiplied} beside a layer that blends, not {normal}");
}

/// Symbol editing mode entered from an instance of art at 50% opacity, plain, with a drop shadow,
/// or in a clip group in Outline view: the screen view draws the copy on the editing layer and not
/// the instance, so the art shows once, as it does with the instance removed. Without the editing
/// layer isolated (an export), the instance draws.
#[test]
fn symbol_editing_does_not_draw_the_instance_it_was_entered_from() {
    use vectorcraft_doc::{Effect, Symbol, SymbolEdit};
    let editing = |effects: &[Effect], clipped: bool, with_instance: bool| {
        let mut d = Document::new(100.0, 100.0);
        let mut art = rect(&mut d, Rect::new(20.0, 20.0, 80.0, 80.0), S);
        art.opacity = 0.5;
        d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art.clone()) });
        let mut inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
        inst.appearance.effects = effects.to_vec();
        let id = inst.id;
        let l = d.layers[0].id;
        let members: Vec<Node> = with_instance.then_some(inst).into_iter().collect();
        if clipped {
            let clip = clip_path(&mut d, Rect::new(10.0, 10.0, 90.0, 90.0));
            let children = std::iter::once(clip).chain(members).map(Arc::new).collect();
            let g = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
            d.insert(Some(l), usize::MAX, g).unwrap();
        } else {
            for n in members {
                d.insert(Some(l), usize::MAX, n).unwrap();
            }
        }
        let layer = d.add_layer(Some("Square"));
        let copy = d.reid(&art);
        d.insert(Some(layer), usize::MAX, copy).unwrap();
        d.symbol_edit = Some(SymbolEdit {
            symbol: "Square".into(),
            layer,
            instance: Some(id),
            xf: Affine::IDENTITY,
            group: false,
            changed: false,
            back_isolation: None,
            back_layer: None,
        });
        (d, layer)
    };
    let params = serde_json::json!({"x": 4, "y": 4, "blur": 1, "opacity": 100});
    let shadow = Effect { id: "stylize.dropShadow".into(), params, visible: true };
    for (effects, clipped) in [(vec![], false), (vec![shadow], false), (vec![], true)] {
        let what = format!("{} effects, clipped {clipped}", effects.len());
        let (d, layer) = editing(&effects, clipped, true);
        let (alone, alone_layer) = editing(&effects, clipped, false);
        let opts = RenderOptions { outline: clipped, ..Default::default() };
        let screen = |d: &Document, layer| render_with(&mut Renderer::new(), d, &RenderOptions { isolated: Some(layer), ..opts.clone() });
        let shown = screen(&d, layer);
        assert_eq!(shown.pixel(50, 50), screen(&alone, alone_layer).pixel(50, 50), "{what}: the art shows once");
        assert!(shown.pixels == screen(&alone, alone_layer).pixels, "{what}: the view draws as without the instance");
        // An export draws the instance and the copy.
        let export = |d: &Document| render_with(&mut Renderer::new(), d, &opts).pixels;
        assert!(export(&d) != export(&alone), "{what}: an export draws the instance");
    }
}

/// Deeply nested isolated blending groups (#3581): each level is drawn offscreen only while the
/// offscreen pixels alive stay within a few frames' worth; deeper levels are drawn as layers.
#[test]
fn nested_isolated_blending_groups_stay_within_the_offscreen_budget() {
    let d = doc(|d| {
        let mut n = multiply(d);
        for _ in 0..30 {
            n = group(d, vec![n], 1.0, Blend::Multiply, true);
        }
        n
    });
    let drawn = || crate::group::PIXELS_DRAWN.with(std::cell::Cell::get);
    let before = drawn();
    let frame = render(&d);
    let images = drawn() - before;
    // Each level's offscreen region is the content's bounds (20..80) plus `region`'s 2 px
    // antialiasing margin on each side: 64 × 64. A budget of 4 frames fits whole levels only.
    let level = 64 * 64;
    let budget = 4 * 100 * 100 / level * level;
    assert!(images <= budget, "{images} pixels drawn from offscreen groups, budget {budget}");
    assert_near(frame.pixel(50, 50), blend_rgb(Blend::Multiply, B, S), "inside the groups");
    assert_near(frame.pixel(10, 10), B, "outside the groups");
    let mut r = Renderer::new();
    render_with(&mut r, &d, &RenderOptions::default());
    assert!(r.stats.view_sized > 0, "levels past the budget depend on the frame's size");
    let within = doc(|d| {
        let n = multiply(d);
        group(d, vec![n], 1.0, Blend::Multiply, true)
    });
    render_with(&mut r, &within, &RenderOptions::default());
    assert_eq!(r.stats.view_sized, 0, "a group within the budget");
}

/// Nested groups that fill a tile of a picture blend with the art below them as they do in the
/// picture drawn whole.
#[test]
fn nested_groups_blend_alike_in_a_tile_and_in_the_whole_picture() {
    let nested = |groups: usize| {
        doc(|d| {
            let art = multiply(d);
            (0..groups).fold(art, |n, _| group(d, vec![n], 0.9, Blend::Normal, false))
        })
    };
    let d = nested(3);
    let opts = RenderOptions { supersample: false, ..Default::default() };
    let page = Rect::new(0.0, 0.0, 100.0, 100.0);
    let whole = Renderer::new().render_region_with(&d, page, 1.0, &opts);
    let tile = crate::renderer::PixelRect { x: 40, y: 40, width: 20, height: 20 };
    let part = Renderer::new().render_region_part(&d, page, 1.0, &opts, tile, 20);
    let (tiled, drawn) = (part.pixel(10, 10), whole.pixel(50, 50));
    let furthest = tiled.iter().zip(drawn).map(|(a, b)| a.abs_diff(b)).max().unwrap();
    assert!(furthest <= 1, "{tiled:?} in the tile, {drawn:?} in the whole picture");

    // One group more than a tile keeps offscreen: a narrow tile at the picture's edge, which its
    // groups cover with fewer pixels, draws the last one as the others do.
    let deep = nested(17);
    let narrow = crate::renderer::PixelRect { x: 60, y: 40, width: 4, height: 20 };
    let mut r = Renderer::new();
    let full = r.render_region_part(&deep, page, 1.0, &opts, tile, 20).pixel(10, 10);
    let edge = r.render_region_part(&deep, page, 1.0, &opts, narrow, 20).pixel(2, 10);
    assert_eq!(full, edge, "a full tile and a narrow one");
}

/// An isolated type frame composites its stroke blend within the text object before the backdrop.
#[test]
fn isolated_type_frame_strokes_keep_their_own_backdrop() {
    use vectorcraft_doc::{CharStyle, NodeKind, TextKind, TextObject};
    let mut d = doc(|d| {
        let mut text = TextObject::point(craft_geom::Point::new(20.0, 20.0), "", CharStyle::default());
        text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)) };
        let mut paint = Appearance::basic(Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 16.0);
        paint.stroke_mut().unwrap().blend = Blend::Screen;
        text.type_path_paint = Some(Box::new(paint));
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)))
    });
    let id = d.layers[0].children().unwrap()[1].id;
    let ordinary = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default()).pixel(20, 50);
    d.node_mut(id).unwrap().isolate = true;
    let isolated = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default()).pixel(20, 50);
    assert_ne!(ordinary, isolated, "the frame stroke must not screen against the page when isolated");
    assert_eq!(&isolated[..3], &[255, 0, 0]);
}
