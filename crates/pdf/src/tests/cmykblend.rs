//! Blending in CMYK documents: transparency groups blend in DeviceCMYK.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{
    Appearance, CharStyle, ColorMode, Document, InlineArt, LayerColor, Node, NodeId, NodeKind, OpacityMask, Symbol, TextObject, TextRun,
};

use crate::*;

fn rect(r: Rect, c: Color) -> Node {
    Node::path(NodeId(0), shapes::rectangle(r), Appearance::basic(Paint::solid(c), Paint::None, 0.0))
}

fn add(d: &mut Document, mut n: Node) {
    n.id = d.alloc_id();
    let l = d.layers[0].id;
    d.insert(Some(l), usize::MAX, n).unwrap();
}

/// Magenta with cyan multiplied over it: in a group when `grouped`, else at the top of the page.
fn doc(mode: ColorMode, grouped: bool) -> Document {
    let mut d = Document::new_with_mode(100.0, 100.0, mode);
    add(&mut d, rect(Rect::new(0.0, 0.0, 100.0, 100.0), Color::cmyk(0.0, 1.0, 0.0, 0.0)));
    let mut top = rect(Rect::new(20.0, 20.0, 80.0, 80.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
    top.blend = BlendMode::Multiply;
    if grouped {
        top.id = d.alloc_id();
        let mut g = Node::group(NodeId(0), vec![Arc::new(top)]);
        g.opacity = 0.5;
        add(&mut d, g);
    } else {
        add(&mut d, top);
    }
    d
}

/// The file's text with spaces removed (content streams uncompressed), after checking it reads.
fn text(d: &Document) -> String {
    let bytes = export(d, &PdfOptions::uncompressed()).unwrap();
    import(&bytes).expect("the rewritten file still reads");
    String::from_utf8_lossy(&bytes).replace(' ', "")
}

#[test]
fn groups_of_cmyk_documents_blend_in_device_cmyk() {
    for grouped in [true, false] {
        let t = text(&doc(ColorMode::Cmyk, grouped));
        // Top-level blending gets a group of its own, so it blends in CMYK too.
        assert!(t.contains("/S/Transparency") && t.contains("/CS/DeviceCMYK"), "grouped {grouped}: {t}");
        assert!(!t.contains("/CS/DeviceRGB"), "grouped {grouped}: {t}");
        assert!(t.contains("/BM/Multiply"));
    }
    // Compressed output gets the same group dictionaries.
    let bytes = export(&doc(ColorMode::Cmyk, true), &PdfOptions::default()).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("/CS/DeviceCMYK"));
}

#[test]
fn rgb_documents_and_opaque_cmyk_pages_are_unchanged() {
    let t = text(&doc(ColorMode::Rgb, true));
    assert!(t.contains("/CS/DeviceRGB") && !t.contains("/CS/DeviceCMYK"), "{t}");
    let mut d = doc(ColorMode::Cmyk, false);
    let top = d.layers[0].children().unwrap()[1].id;
    d.node_mut(top).unwrap().blend = BlendMode::Normal;
    assert!(!text(&d).contains("/Transparency"));
}

#[test]
fn soft_mask_groups_keep_screen_luminance() {
    let mut d = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
    let mut n = rect(Rect::new(0.0, 0.0, 100.0, 100.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    n.extras_mut().mask = Some(Box::new(OpacityMask::new(rect(Rect::new(0.0, 0.0, 50.0, 100.0), Color::WHITE), true)));
    add(&mut d, n);
    let t = text(&d);
    // The page's group blends in CMYK; the mask's group measures luminance in RGB.
    assert!(t.contains("/CS/DeviceCMYK") && t.contains("/S/Luminosity") && t.contains("/CS/DeviceRGB"), "{t}");
}

/// The soft mask below a partly transparent element of a knockout group divides gray levels with a
/// Color Dodge ([`crate::export`]). The group the Color Dodge is in and those it draws blend in the
/// RGB space of the mask's own group, whatever space the page blends in.
#[test]
fn groups_inside_a_knockout_mask_keep_the_rgb_of_the_mask() {
    for profiles in [ProfileInclusion::None, ProfileInclusion::All] {
        let mut d = magenta(ColorMode::Cmyk);
        let mut children = vec![square(|_| ()), square(|n| n.appearance.fill_mut().unwrap().opacity = 0.5)];
        children[1].opacity = 0.5;
        for n in &mut children {
            n.id = d.alloc_id();
        }
        let mut group = Node::group(NodeId(0), children.into_iter().map(Arc::new).collect());
        group.knockout = vectorcraft_doc::Knockout::On;
        add(&mut d, group);
        let mut options = PdfOptions::uncompressed();
        options.settings.output.profiles = Some(profiles);
        let bytes = export(&d, &options).unwrap();
        let file = String::from_utf8_lossy(&bytes);
        // Each object's number and what it holds.
        let objects: Vec<(u32, &str)> = file
            .split("endobj\n")
            .filter_map(|o| {
                let (head, body) = o.split_once(" 0 obj\n")?;
                Some((head.lines().last()?.parse().ok()?, body))
            })
            .collect();
        let number = |text: &str| objects.iter().find(|(_, body)| body.contains(text)).unwrap_or_else(|| panic!("{profiles:?}: no {text}")).0;
        let body = |n: u32| objects.iter().find(|(m, _)| *m == n).unwrap().1;
        // What a form's group blends in: `/DeviceRGB` or a reference to a color space.
        let space = |form: &str| form.split("/CS").nth(1).unwrap().split(['>', '/']).find(|s| !s.is_empty()).unwrap().trim().to_string();
        let mask = body(number("/S/Luminosity")).split("/G ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
        let rgb = space(body(mask));

        let dodge = number("/BM/ColorDodge");
        let resources = number(&format!(" {dodge} 0 R"));
        let form = body(number(&format!("/Resources {resources} 0 R")));
        assert_eq!(space(form), rgb, "{profiles:?}: the group with the Color Dodge");
        // The groups a resource dictionary names.
        let drawn = |resources: u32| -> Vec<&str> {
            let named = body(resources).split("/XObject<<").nth(1).unwrap().split(">>").next().unwrap();
            named.split('/').skip(1).map(|x| body(x.split(' ').nth(1).unwrap().parse().unwrap())).collect()
        };
        for group in drawn(resources) {
            assert_eq!(space(group), rgb, "{profiles:?}: a group in the mask");
        }
        // The group that holds the page's art blends in CMYK.
        let page = body(number("/Type/Page/")).split("/Resources ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
        for group in drawn(page) {
            assert_ne!(space(group), rgb, "{profiles:?}: the page's group");
        }
    }
}

#[test]
fn constant_alpha_masks_are_white() {
    // #1286: a black cover hides the whole page in readers that take the mask's luminosity.
    for grouped in [true, false] {
        let t = text(&doc(ColorMode::Cmyk, grouped));
        assert!(t.contains("/S/Alpha") && t.contains("111rg") && !t.contains("000rg"), "grouped {grouped}: {t}");
    }
}

#[test]
fn a_cmyk_page_without_blending_through_is_an_isolated_group() {
    // #2156: CoreGraphics drops most of a page put in a non-isolated group. Without a blend mode
    // reaching the paper, isolating the page's group changes nothing it draws.
    let mut d = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
    add(&mut d, rect(Rect::new(0.0, 0.0, 100.0, 100.0), Color::cmyk(0.0, 1.0, 0.0, 0.0)));
    let mut top = rect(Rect::new(20.0, 20.0, 80.0, 80.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
    top.opacity = 0.6;
    add(&mut d, top);
    let t = text(&d);
    assert!(t.contains("/Itrue") && t.contains("/CS/DeviceCMYK") && !t.contains("/S/Alpha"), "{t}");
    // Blending that reaches the paper keeps the page's group non-isolated.
    for grouped in [true, false] {
        let t = text(&doc(ColorMode::Cmyk, grouped));
        assert!(!t.contains("/Itrue") && t.contains("/S/Alpha"), "grouped {grouped}: {t}");
    }
}

/// A symbol of `d` named `name` whose art is `art`, and an instance of it.
fn symbol(d: &mut Document, name: &str, art: Node) -> Node {
    d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
}

/// An opaque magenta page of `mode`.
fn magenta(mode: ColorMode) -> Document {
    let mut d = Document::new_with_mode(100.0, 100.0, mode);
    add(&mut d, rect(Rect::new(0.0, 0.0, 100.0, 100.0), Color::cmyk(0.0, 1.0, 0.0, 0.0)));
    d
}

/// A cyan square changed by `change`.
fn square(change: impl FnOnce(&mut Node)) -> Node {
    let mut n = rect(Rect::new(20.0, 20.0, 80.0, 80.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
    change(&mut n);
    n
}

/// [`square`] filled with a gradient whose first stop is half transparent.
fn fading_square() -> Node {
    use vectorcraft_color::{Gradient, GradientPaint};
    let mut gradient = Gradient::default();
    gradient.stops[0].opacity = 0.5;
    square(|n| n.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(gradient)))))
}

#[test]
fn hidden_pdf_layers_count_for_the_cmyk_page_group() {
    for nested in [false, true] {
        for kind in ["layer opacity", "object blend", "symbol blend", "hidden object", "template layer"] {
            let mut d = magenta(ColorMode::Cmyk);
            let mut layer = Node::layer(d.alloc_id(), "Hidden", LayerColor::Preset(1));
            layer.visible = false;
            let mut art = match kind {
                "layer opacity" => {
                    layer.opacity = 0.5;
                    square(|_| ())
                }
                "object blend" => square(|n| n.blend = BlendMode::Multiply),
                "hidden object" => square(|n| (n.blend, n.visible) = (BlendMode::Multiply, false)),
                _ => symbol(&mut d, "Art", square(|n| n.blend = BlendMode::Multiply)),
            };
            if let NodeKind::Layer { template, printable, .. } = &mut layer.kind {
                *template = kind == "template layer";
                *printable = !nested;
            }
            art.id = d.alloc_id();
            layer.children_mut().unwrap().push(Arc::new(art));
            if nested {
                Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(layer));
            } else {
                d.layers.push(Arc::new(layer));
            }
            assert!(!text(&d).contains("/Transparency"), "{kind}, nested {nested}: without PDF layers");
            let opts = PdfOptions::uncompressed();
            let opts = PdfOptions { settings: PdfSettings { create_layers: true, ..opts.settings }, ..opts };
            let bytes = export(&d, &opts).unwrap();
            let t = String::from_utf8_lossy(&bytes).replace(' ', "");
            let groups = if matches!(kind, "layer opacity" | "object blend" | "symbol blend") { 2 } else { 0 };
            assert_eq!(t.matches("/CS/DeviceCMYK").count(), groups, "{kind}, nested {nested}: CMYK groups");
            assert_eq!(t.contains("/S/Alpha"), matches!(kind, "object blend" | "symbol blend"), "{kind}, nested {nested}: page isolation");
        }
    }
}

#[test]
fn opaque_symbol_leaves_do_not_isolate_blending() {
    for isolate_art in [false, true] {
        for (grouped, in_symbol) in [(false, true), (true, true), (true, false)] {
            let mut d = magenta(ColorMode::Cmyk);
            let mut art = square(|n| {
                n.isolate = isolate_art;
                n.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
            });
            if grouped {
                art.id = d.alloc_id();
                art = Node::group(NodeId(0), vec![Arc::new(art)]);
            }
            if in_symbol {
                art = symbol(&mut d, "Art", art);
                art.isolate = !isolate_art;
            }
            add(&mut d, art);
            let t = text(&d);
            assert!(
                t.contains("/CS/DeviceCMYK") && t.contains("/S/Alpha"),
                "isolate art {isolate_art}, grouped {grouped}, in symbol {in_symbol}: non-isolated page group"
            );
        }
    }
}

#[test]
fn transparent_symbol_art_puts_a_cmyk_page_in_a_group() {
    let mask = |n: &mut Node| {
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(rect(Rect::new(0.0, 0.0, 50.0, 100.0), Color::WHITE), true)));
    };
    let cases: [(&str, Node); 5] = [
        ("transparent gradient stop", fading_square()),
        ("opacity", square(|n| n.opacity = 0.5)),
        ("blend mode", square(|n| n.blend = BlendMode::Multiply)),
        ("opacity mask", square(mask)),
        ("fill blend mode", square(|n| n.appearance.fill_mut().unwrap().blend = BlendMode::Multiply)),
    ];
    for (name, art) in cases {
        let mut plain = magenta(ColorMode::Cmyk);
        add(&mut plain, art.clone());
        let plain = text(&plain);
        for nested in [false, true] {
            let mut d = magenta(ColorMode::Cmyk);
            let mut n = symbol(&mut d, "Art", Node::group(NodeId(0), vec![Arc::new(art.clone())]));
            if nested {
                n = symbol(&mut d, "Outer", n);
            }
            add(&mut d, n);
            let t = text(&d);
            // The page's group, isolated as the group of the same art drawn without a symbol.
            assert!(t.contains("/CS/DeviceCMYK"), "{name}, nested {nested}: the page has no CMYK group");
            for key in ["/S/Transparency", "/CS/DeviceCMYK", "/Itrue", "/S/Alpha"] {
                assert_eq!(t.matches(key).count(), plain.matches(key).count(), "{name}, nested {nested}: {key}");
            }
        }
    }
}

#[test]
fn transparent_inline_graphics_put_a_cmyk_page_in_a_group() {
    // The page's group next to the group of the 50% art, and the page's group with its constant mask.
    for (opacity, blend, isolated) in [(0.5, BlendMode::Normal, true), (1.0, BlendMode::Multiply, false)] {
        let mut d = magenta(ColorMode::Cmyk);
        symbol(&mut d, "Art", square(|n| (n.opacity, n.blend) = (opacity, blend)));
        let style = CharStyle { size: 40.0, fill: Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), ..Default::default() };
        let mut t = TextObject::point(Point::new(20.0, 80.0), "A", style.clone());
        t.runs.push(TextRun::inline(InlineArt::new("Art"), style));
        add(&mut d, Node::new(NodeId(0), NodeKind::Text(Box::new(t))));
        let t = text(&d);
        assert_eq!(t.matches("/CS/DeviceCMYK").count(), 2, "{blend:?}: CMYK groups");
        assert_eq!(!t.contains("/S/Alpha"), isolated, "{blend:?}");
    }
}

#[test]
fn inline_graphics_count_for_the_cmyk_page_group_through_the_inline_depth_limit() {
    let limit = vectorcraft_doc::MAX_INLINE_DEPTH;
    for depth in [limit, limit + 1] {
        let mut d = magenta(ColorMode::Cmyk);
        let mut art = square(|n| n.blend = BlendMode::Multiply);
        for i in 0..depth {
            let name = format!("Art{i}");
            symbol(&mut d, &name, art);
            let style = CharStyle { size: 40.0, fill: Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), ..Default::default() };
            let mut t = TextObject::point(Point::new(20.0, 80.0), "", style.clone());
            t.runs = vec![TextRun::inline(InlineArt::new(name), style)];
            art = Node::new(NodeId(0), NodeKind::Text(Box::new(t)));
        }
        add(&mut d, art);
        let t = text(&d);
        if depth == limit {
            assert!(t.contains("/CS/DeviceCMYK"));
        } else {
            assert!(!t.contains("/Transparency"));
        }
    }
}

#[test]
fn symbol_art_that_draws_no_transparency_leaves_a_cmyk_page_without_a_group() {
    let half = || square(|n| n.opacity = 0.5);
    let opaque = || square(|_| ());
    let mut hidden_instance = magenta(ColorMode::Cmyk);
    let mut n = symbol(&mut hidden_instance, "Art", half());
    n.visible = false;
    add(&mut hidden_instance, n);
    let mut unused = magenta(ColorMode::Cmyk);
    symbol(&mut unused, "Art", half());
    let mut hidden_part = magenta(ColorMode::Cmyk);
    let art = Node::group(NodeId(0), vec![Arc::new(opaque()), Arc::new(square(|n| (n.opacity, n.visible) = (0.5, false)))]);
    let n = symbol(&mut hidden_part, "Art", art);
    add(&mut hidden_part, n);
    // An instance on a layer that is not written.
    let on_layer = |change: fn(&mut bool, &mut bool)| {
        let mut d = magenta(ColorMode::Cmyk);
        let mut n = symbol(&mut d, "Art", half());
        n.id = d.alloc_id();
        let mut layer = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
        let NodeKind::Layer { children, template, printable, .. } = &mut layer.kind else { panic!("a layer") };
        children.push(Arc::new(n));
        change(template, printable);
        d.layers.push(Arc::new(layer));
        d
    };
    let documents = [
        ("hidden instance", hidden_instance),
        ("unused symbol", unused),
        ("hidden object in the art", hidden_part),
        ("template layer", on_layer(|template, _| *template = true)),
        ("layer that does not print", on_layer(|_, printable| *printable = false)),
    ];
    for (name, d) in documents {
        assert!(!text(&d).contains("/Transparency"), "{name}");
    }
    // An instance draws the art of a symbol whose root object is hidden.
    let mut hidden_root = magenta(ColorMode::Cmyk);
    let n = symbol(&mut hidden_root, "Art", square(|n| (n.opacity, n.visible) = (0.5, false)));
    add(&mut hidden_root, n);
    assert_eq!(text(&hidden_root).matches("/CS/DeviceCMYK").count(), 2, "hidden root: the page's group and the group of the 50% art");
}

#[test]
fn unwritten_layers_leave_a_cmyk_page_without_a_group() {
    for template_layer in [false, true] {
        for in_symbol in [false, true] {
            let mut d = magenta(ColorMode::Cmyk);
            let mut layer = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
            let NodeKind::Layer { children, template, printable, .. } = &mut layer.kind else { panic!("a layer") };
            *template = template_layer;
            *printable = template_layer;
            let mut n = square(|n| n.blend = BlendMode::Multiply);
            n.id = d.alloc_id();
            children.push(Arc::new(n));
            if in_symbol {
                let art = Node::group(d.alloc_id(), vec![Arc::new(layer)]);
                let n = symbol(&mut d, "Art", art);
                add(&mut d, n);
            } else {
                d.layers.push(Arc::new(layer));
            }
            assert!(!text(&d).contains("/Transparency"), "template {template_layer}, in symbol {in_symbol}");
        }
    }
}

#[test]
fn a_repeater_color_that_makes_symbol_art_opaque_leaves_a_cmyk_page_without_a_group() {
    let art = fading_square();
    for repainted in [false, true] {
        let mut d = magenta(ColorMode::Cmyk);
        let first = symbol(&mut d, "Art", art.clone());
        let mut n = first.clone();
        n.extras_mut().repeater_color = repainted.then(|| Box::new(Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0))));
        add(&mut d, n);
        assert_eq!(text(&d).contains("/CS/DeviceCMYK"), !repainted, "repainted {repainted}");
    }
}

#[test]
fn an_instance_change_that_makes_symbol_art_transparent_puts_a_cmyk_page_in_a_group() {
    use vectorcraft_doc::symbol_overrides::SymbolOverride;
    // The change, and whether the page's group is isolated (`None` without a group).
    let cases = [
        (None, None),
        (Some(SymbolOverride { opacity: Some(0.5), ..Default::default() }), Some(true)),
        (Some(SymbolOverride { blend: Some(BlendMode::Multiply), ..Default::default() }), Some(false)),
    ];
    for (change, isolated) in cases {
        let mut d = magenta(ColorMode::Cmyk);
        let unchanged = symbol(&mut d, "Art", square(|_| ()));
        d.symbols[0].dynamic = true;
        let mut n = unchanged.clone();
        n.extras_mut().symbol_overrides.extend(change.clone());
        // The symbol's unchanged art is searched first.
        add(&mut d, unchanged);
        add(&mut d, n);
        let t = text(&d);
        assert_eq!(t.contains("/Transparency"), isolated.is_some(), "{change:?}: group");
        assert_eq!(t.contains("/CS/DeviceCMYK"), isolated.is_some(), "{change:?}: CMYK group");
        assert_eq!(t.contains("/Itrue"), isolated == Some(true), "{change:?}: isolated");
        assert_eq!(t.contains("/S/Alpha"), isolated == Some(false), "{change:?}: non-isolated");
    }
}

#[test]
fn a_repeater_boundary_does_not_count_for_the_cmyk_page_group() {
    use vectorcraft_doc::{RepeatKind, RepeatSpec};
    for clipped in [false, true] {
        for in_symbol in [false, true] {
            for blend_source in [false, true] {
                let mut d = magenta(ColorMode::Cmyk);
                let multiply = |n: &mut Node| n.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
                let mut source = square(|n| {
                    if blend_source {
                        multiply(n);
                    }
                });
                source.id = d.alloc_id();
                let mut boundary = square(multiply);
                boundary.id = d.alloc_id();
                let mut spec = RepeatSpec::repeater(vec![Arc::new(source)], Arc::new(boundary));
                let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
                grid.clipped = clipped;
                grid.fixed_tile_count = true;
                let mut n = Node::new(NodeId(0), NodeKind::Repeat(spec));
                if in_symbol {
                    n = symbol(&mut d, "Art", n);
                }
                add(&mut d, n);
                let t = text(&d);
                assert_eq!(t.contains("/Transparency"), blend_source, "clipped {clipped}, in symbol {in_symbol}, source blends {blend_source}");
                // The copies' blending is written when it counts.
                assert_eq!(t.contains("/BM/Multiply"), blend_source, "clipped {clipped}, in symbol {in_symbol}, source blends {blend_source}");
            }
        }
    }
}

#[test]
fn inline_graphics_of_an_unpainted_clipping_path_do_not_count_for_the_cmyk_page_group() {
    use vectorcraft_doc::TextKind;

    for (painted, painted_frame) in [(false, false), (true, false), (false, true)] {
        let mut d = magenta(ColorMode::Cmyk);
        symbol(&mut d, "Art", square(|n| n.blend = BlendMode::Multiply));
        let fill = if painted { Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)) } else { Paint::None };
        let style = CharStyle { size: 40.0, fill, ..Default::default() };
        let mut t = TextObject::point(Point::new(20.0, 80.0), "A", style.clone());
        if painted_frame {
            t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)) };
            t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0)));
        }
        t.runs.push(TextRun::inline(InlineArt::new("Art"), style));
        let mut clip = Node::new(NodeId(0), NodeKind::Text(Box::new(t)));
        clip.id = d.alloc_id();
        let mut art = square(|_| ());
        art.id = d.alloc_id();
        add(&mut d, Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true }));
        assert_eq!(text(&d).contains("/CS/DeviceCMYK"), painted, "painted {painted}, painted frame {painted_frame}");
    }
}

#[test]
fn unwritten_blending_keeps_a_translucent_group_open_to_symbol_blending() {
    let mut d = magenta(ColorMode::Cmyk);
    let mut layer = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
    let NodeKind::Layer { children, printable, .. } = &mut layer.kind else { panic!("a layer") };
    *printable = false;
    let mut n = square(|n| n.blend = BlendMode::Multiply);
    n.id = d.alloc_id();
    children.push(Arc::new(n));
    let mut n = symbol(&mut d, "Art", square(|n| n.blend = BlendMode::Multiply));
    n.id = d.alloc_id();
    let mut g = Node::group(NodeId(0), vec![Arc::new(layer), Arc::new(n)]);
    g.opacity = 0.5;
    add(&mut d, g);
    let t = text(&d);
    assert!(t.contains("/CS/DeviceCMYK") && t.contains("/S/Alpha") && !t.contains("/Itrue"), "the page's group is isolated: {t}");
}

#[test]
fn blending_of_symbol_art_kept_in_a_translucent_group_leaves_the_page_group_isolated() {
    // The group at 50% opacity is written isolated, so the Multiply inside does not reach the paper.
    let mut d = magenta(ColorMode::Cmyk);
    let n = symbol(&mut d, "Art", square(|n| n.blend = BlendMode::Multiply));
    let mut g = Node::group(NodeId(0), vec![Arc::new(n)]);
    g.opacity = 0.5;
    add(&mut d, g);
    let t = text(&d);
    assert!(t.contains("/CS/DeviceCMYK") && !t.contains("/S/Alpha"), "the page's group is not isolated: {t}");
}

fn rgb_warning(d: &Document) -> Option<String> {
    export_with_report(d, &PdfOptions::uncompressed()).unwrap().warnings.into_iter().find(|w| w.contains("RGB"))
}

#[test]
fn rgb_colours_in_a_cmyk_document_are_reported_and_separated() {
    let mut d = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
    add(&mut d, rect(Rect::new(0.0, 0.0, 50.0, 50.0), Color::rgb(0.11, 0.1, 0.1)));
    add(&mut d, rect(Rect::new(50.0, 0.0, 100.0, 50.0), Color::rgb(0.11, 0.1, 0.1)));
    add(&mut d, rect(Rect::new(0.0, 50.0, 50.0, 100.0), Color::rgb(0.9, 0.2, 0.2)));
    let w = rgb_warning(&d).expect("a warning");
    assert!(w.contains("2 RGB colours"), "{w}");
    // The colours are written as CMYK, not RGB.
    let t = text(&d);
    assert!(t.contains("k0") && !t.contains("rg\n"), "{t}");
}

#[test]
fn cmyk_colours_and_rgb_documents_have_no_rgb_warning() {
    let mut d = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
    add(&mut d, rect(Rect::new(0.0, 0.0, 50.0, 50.0), Color::cmyk(0.0, 0.0, 0.0, 1.0)));
    assert_eq!(rgb_warning(&d), None);
    let mut d = Document::new_with_mode(100.0, 100.0, ColorMode::Rgb);
    add(&mut d, rect(Rect::new(0.0, 0.0, 50.0, 50.0), Color::rgb(0.1, 0.1, 0.1)));
    assert_eq!(rgb_warning(&d), None);
}
