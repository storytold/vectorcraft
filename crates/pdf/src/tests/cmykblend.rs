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
                Some((head.lines().last().unwrap().parse().unwrap(), body))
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

/// A path or a symbol instance that isolates blending is written in a group of its own, so blending
/// inside it does not reach the paper and the page's group is isolated.
#[test]
fn blending_kept_by_an_isolating_path_or_symbol_leaves_the_page_group_isolated() {
    for (isolate_art, isolate_symbol) in [(false, false), (false, true), (true, false)] {
        for (grouped, in_symbol) in [(false, false), (false, true), (true, true), (true, false)] {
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
                art.isolate = isolate_symbol;
            }
            add(&mut d, art);
            let t = text(&d);
            let kept = isolate_art || (isolate_symbol && in_symbol);
            let case = format!("isolate art {isolate_art}, isolate symbol {isolate_symbol}, grouped {grouped}, in symbol {in_symbol}");
            assert!(t.contains("/CS/DeviceCMYK"), "{case}: the page has no CMYK group");
            assert_eq!(t.contains("/S/Alpha"), !kept, "{case}: non-isolated page group");
            // The page's group and the object's.
            assert_eq!(t.matches("/Itrue").count(), if kept { 2 } else { 0 }, "{case}: isolated groups");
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

/// A half-opaque instance, or a half-opaque group around one, isolates what blends in the symbol's
/// art from the page no more than a half-opaque group around that art does.
#[test]
fn half_opaque_symbol_art_blends_with_a_cmyk_page() {
    let art = |d: &mut Document, blend| {
        let mut member = square(|n| n.blend = blend);
        member.id = d.alloc_id();
        Node::group(NodeId(0), vec![Arc::new(member)])
    };
    for blend in [BlendMode::Multiply, BlendMode::Normal] {
        let mut plain = magenta(ColorMode::Cmyk);
        let mut around = art(&mut plain, blend);
        around.opacity = 0.5;
        add(&mut plain, around);
        let plain = text(&plain);
        assert_eq!(plain.contains("/S/Alpha"), blend == BlendMode::Multiply, "{blend:?}: the art in a group");
        for grouped in [false, true] {
            let mut d = magenta(ColorMode::Cmyk);
            let art = art(&mut d, blend);
            let mut n = symbol(&mut d, "Art", art);
            if grouped {
                n.id = d.alloc_id();
                n = Node::group(NodeId(0), vec![Arc::new(n)]);
            }
            n.opacity = 0.5;
            add(&mut d, n);
            let t = text(&d);
            for key in ["/S/Transparency", "/CS/DeviceCMYK", "/Itrue", "/S/Alpha", "/BM/Multiply"] {
                assert_eq!(t.matches(key).count(), plain.matches(key).count(), "{blend:?}, grouped {grouped}: {key}");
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
        let mut n = symbol(&mut d, "Art", art.clone());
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
fn blending_of_symbol_art_in_a_translucent_group_reaches_the_paper_unless_the_group_isolates_it() {
    for isolate in [false, true] {
        let mut d = magenta(ColorMode::Cmyk);
        let mut n = symbol(&mut d, "Art", square(|n| n.blend = BlendMode::Multiply));
        n.id = d.alloc_id();
        let mut g = Node::group(NodeId(0), vec![Arc::new(n)]);
        (g.opacity, g.isolate) = (0.5, isolate);
        add(&mut d, g);
        let t = text(&d);
        assert!(t.contains("/CS/DeviceCMYK"), "isolate {isolate}: {t}");
        // The page's group and the group at 50% opacity are both isolated, or both are drawn through
        // an alpha mask in groups without `/I`.
        assert_eq!(t.contains("/Itrue"), isolate, "isolate {isolate}: {t}");
        assert_eq!(t.contains("/S/Alpha"), !isolate, "isolate {isolate}: {t}");
    }
}

/// The page at `artboard` of `d`, exported alone.
fn page_file(d: &Document, artboard: usize) -> Vec<u8> {
    export(d, &PdfOptions { artboards: Some(vec![artboard]), ..PdfOptions::uncompressed() }).unwrap()
}

/// A written file as text with spaces removed.
fn spaceless(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace(' ', "")
}

/// The group the page at `artboard` of `d` is written in, exported alone: "none", "isolated" or
/// "open" (non-isolated). Groups that art or color glyphs open of their own count as the page's.
fn page_group(d: &Document, artboard: usize) -> &'static str {
    group_in(&page_file(d, artboard))
}

/// [`page_group`] of the first page, without the groups that its art opens of its own. An RGB
/// document writes those too, but no group for the page.
fn own_page_group(d: &Document) -> &'static str {
    own_group_in(d, |d| page_file(d, 0))
}

/// [`own_page_group`] of the file that `write` writes. The uses of masks are counted, as a group in the
/// art that does not isolate shares the mask of the page's group.
fn own_group_in(d: &Document, write: impl Fn(&Document) -> Vec<u8>) -> &'static str {
    let mut rgb = d.clone();
    rgb.color_mode = ColorMode::Rgb;
    let [own, art] = [write(d), write(&rgb)].map(|file| {
        let t = spaceless(&file);
        ["/S/Transparency", "/SMask"].map(|key| t.matches(key).count())
    });
    match (own[0] > art[0], own[1] > art[1]) {
        (false, _) => "none",
        (true, false) => "isolated",
        (true, true) => "open",
    }
}

/// [`page_group`] of a written file.
fn group_in(bytes: &[u8]) -> &'static str {
    let t = spaceless(bytes);
    match (t.contains("/CS/DeviceCMYK"), t.contains("/S/Alpha")) {
        (false, _) => "none",
        (true, false) => "isolated",
        (true, true) => "open",
    }
}

/// Changes of a square's fill, which open no group of their own, and the page group each asks for.
const FILLS: [(f32, BlendMode, &str); 3] =
    [(1.0, BlendMode::Normal, "none"), (0.5, BlendMode::Normal, "isolated"), (1.0, BlendMode::Multiply, "open")];

fn filled(opacity: f32, blend: BlendMode) -> Node {
    square(|n| {
        let fill = n.appearance.fill_mut().unwrap();
        (fill.opacity, fill.blend) = (opacity, blend);
    })
}

#[test]
fn blend_steps_can_show_transparency_of_hidden_fills() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    for (hidden, expected) in [(true, "isolated"), (false, "none")] {
        let mut d = magenta(ColorMode::Cmyk);
        let mut first = square(|_| ());
        first.id = d.alloc_id();
        let mut second = square(|n| {
            if hidden {
                let fill = n.appearance.fill_mut().unwrap();
                (fill.visible, fill.opacity) = (false, 0.5);
            }
        });
        second.id = d.alloc_id();
        second.transform(Affine::translate((10.0, 0.0)), false);
        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() };
        add(&mut d, Node::new(NodeId(0), NodeKind::Blend { children: vec![Arc::new(first), Arc::new(second)], spec: Box::new(spec) }));
        assert_eq!(page_group(&d, 0), expected);
    }
}

#[test]
fn each_page_has_the_cmyk_group_its_own_artboard_asks_for() {
    // The second artboard is apart from the first, or touches its right edge.
    for left in [300.0, 100.0] {
        for (first, second) in [(0, 1), (0, 2), (1, 0), (1, 2), (2, 1)] {
            let mut d = magenta(ColorMode::Cmyk);
            let mut artboard = d.artboards[0].clone();
            artboard.id += 1;
            artboard.rect = Rect::new(left, 0.0, left + 100.0, 100.0);
            d.artboards.push(artboard);
            for (at, (opacity, blend, _)) in [(0.0, FILLS[first]), (left, FILLS[second])] {
                let mut n = rect(Rect::new(at, 0.0, at + 100.0, 50.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
                let fill = n.appearance.fill_mut().unwrap();
                (fill.opacity, fill.blend) = (opacity, blend);
                add(&mut d, n);
            }
            let groups = [page_group(&d, 0), page_group(&d, 1)];
            assert_eq!(groups, [FILLS[first].2, FILLS[second].2], "second artboard at {left}");
            // In one file, each page keeps its own group.
            let t = text(&d);
            let count = |group: &str| groups.iter().filter(|g| **g == group).count();
            assert_eq!((t.matches("/Itrue").count(), t.matches("/S/Alpha").count()), (count("isolated"), count("open")), "second artboard at {left}");
        }
    }
}

#[test]
fn each_page_counts_only_the_symbol_or_repeat_art_drawn_on_it() {
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    for repeated in [false, true] {
        let mut d = magenta(ColorMode::Cmyk);
        let mut artboard = d.artboards[0].clone();
        artboard.id += 1;
        artboard.rect = Rect::new(100.0, 0.0, 200.0, 100.0);
        d.artboards.push(artboard);
        let color = Color::cmyk(1.0, 0.0, 0.0, 0.0);
        let opaque = rect(Rect::new(20.0, 20.0, 80.0, 80.0), color);
        let mut multiply = rect(Rect::new(120.0, 20.0, 180.0, 80.0), color);
        multiply.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
        let art = Node::group(NodeId(0), vec![Arc::new(opaque), Arc::new(multiply)]);
        let n = if repeated {
            let mut repeat = RepeatSpec::grid(vec![Arc::new(art)], 0.0, 0.0);
            if let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind {
                (*rows, *cols) = (1, 1);
            }
            Node::new(NodeId(0), NodeKind::Repeat(repeat))
        } else {
            symbol(&mut d, "Art", art)
        };
        add(&mut d, n);
        assert_eq!([page_group(&d, 0), page_group(&d, 1)], ["none", "open"], "repeated {repeated}");
    }
}

/// A 300 by 100 pt page of a 100 pt square artboard, with a copy at each of `copies`.
fn sheet(copies: &[craft_geom::Vec2]) -> crate::export::Sheet<'_> {
    let page = Rect::new(0.0, 0.0, 300.0, 100.0);
    crate::export::Sheet {
        size: (300.0, 100.0),
        unit: 1.0,
        trim: page,
        bleed: page,
        view: Affine::IDENTITY,
        window: None,
        place: Affine::IDENTITY,
        copies,
        area: Rect::new(0.0, 0.0, 100.0, 100.0),
        clip: false,
        marks: None,
        negative: false,
        links: false,
    }
}

/// The group of the page `sheet` of `d`, when the export may draw `limit` symbol objects.
fn sheet_group(d: &Document, limit: u64, sheet: &crate::export::Sheet) -> &'static str {
    group_in(&sheet_file(d, limit, sheet))
}

/// The file with the page `sheet` of `d`, when the export may draw `limit` symbol objects.
fn sheet_file(d: &Document, limit: u64, sheet: &crate::export::Sheet) -> Vec<u8> {
    let set = PdfSettings { compression: CompressionSettings { compress_text: false, ..Default::default() }, ..Default::default() };
    let mut w = crate::export::Writer::new(d, &set, "Sheet", None, d.color_mode == ColorMode::Cmyk).unwrap();
    let mut ex = crate::export::Exporter::new(d, &set);
    ex.symbol_limit = limit;
    w.page(&mut ex, sheet).unwrap();
    w.absorb(ex);
    w.finish(&mut std::collections::HashSet::new(), false).unwrap().0
}

/// The group of a page of `d` with `copies` copies, when the export may draw `limit` symbol objects.
fn page_group_within(d: &Document, limit: u64, copies: usize) -> &'static str {
    let moves: Vec<_> = (0..copies).map(|i| craft_geom::Vec2::new(100.0 * i as f64, 0.0)).collect();
    sheet_group(d, limit, &sheet(&moves))
}

#[test]
fn art_off_the_paper_does_not_count_for_the_cmyk_page_group() {
    use craft_geom::Vec2;

    // Cyan multiplied over the left half of the artboard, and 50% cyan over the right half.
    let half = |x: f64, opacity: f32, blend: BlendMode| {
        let mut n = rect(Rect::new(x, 20.0, x + 40.0, 80.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
        let fill = n.appearance.fill_mut().unwrap();
        (fill.opacity, fill.blend) = (opacity, blend);
        n
    };
    let mut multiplied = magenta(ColorMode::Cmyk);
    add(&mut multiplied, half(5.0, 1.0, BlendMode::Multiply));
    let mut both = multiplied.clone();
    add(&mut both, half(55.0, 0.5, BlendMode::Normal));
    let left = |x: f64| Affine::translate((x, 0.0));
    let window = |x0: f64| Some(Rect::new(x0, 0.0, 300.0, 100.0));
    let one = [Vec2::ZERO];
    let whole_too = [Vec2::ZERO, Vec2::new(100.0, 0.0)];
    let off_too = [Vec2::ZERO, Vec2::new(-100.0, 0.0)];
    for (name, place, window, copies, clip, left_half_shows) in [
        ("whole", left(0.0), None, &one[..], true, true),
        ("left half off the paper", left(-50.0), None, &one[..], true, false),
        ("left half off the paper, not clipped", left(-50.0), None, &one[..], false, false),
        ("right half off the paper", left(250.0), None, &one[..], true, true),
        ("left half outside the window", left(0.0), window(50.0), &one[..], true, false),
        ("enlarged, left half off the paper", left(-100.0) * Affine::scale(2.0), None, &one[..], true, false),
        ("left half off the paper, and a whole copy", left(-50.0), None, &whole_too[..], true, true),
        ("left half off the paper, and a copy off it", left(-50.0), None, &off_too[..], true, false),
        ("left half off the paper, and an unclipped copy off it", left(-50.0), None, &off_too[..], false, true),
    ] {
        let sheet = crate::export::Sheet { place, window, clip, ..sheet(copies) };
        let groups = [&multiplied, &both].map(|d| sheet_group(d, vectorcraft_doc::MAX_SYMBOL_NODES, &sheet));
        assert_eq!(groups, if left_half_shows { ["open", "open"] } else { ["none", "isolated"] }, "{name}");
    }
}

/// The measured box of the stroke ends 5 pt before the paper, and leaves the size of its brush art
/// out.
#[test]
fn brush_art_that_reaches_onto_the_paper_counts_for_the_cmyk_page_group() {
    use vectorcraft_doc::symbol_overrides::SymbolOverride;
    let black = || Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    for (side, group) in [(80.0, "open"), (40.0, "none")] {
        for drawn in ["on the page", "in a symbol", "painted by the instance"] {
            let mut d = magenta(ColorMode::Cmyk);
            store_multiplied_brush(&mut d, side);
            let paint = if drawn == "painted by the instance" { Paint::None } else { black() };
            let mut n = brushed_line(paint);
            if drawn != "on the page" {
                n = symbol(&mut d, "Art", n);
            }
            if drawn == "painted by the instance" {
                d.symbols[0].dynamic = true;
                n.extras_mut().symbol_overrides = vec![SymbolOverride { stroke: Some(black()), ..Default::default() }];
            }
            add(&mut d, n);
            assert_eq!(cropped_page_group(&d), group, "{side} pt brush art, {drawn}");
        }
    }
}

/// A clipping path that hides the whole brushed stroke, which blends as an object.
#[test]
fn clipped_brush_art_does_not_count_for_the_cmyk_page_group_of_a_cropped_page() {
    // The brush art ends at x = 70.
    for (left, group) in [(75.0, "none"), (0.0, "open")] {
        let mut d = magenta(ColorMode::Cmyk);
        store_multiplied_brush(&mut d, 80.0);
        let clip = Node::path(NodeId(0), shapes::rectangle(Rect::new(left, 0.0, 100.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        let mut line = brushed_line(Paint::solid(Color::BLACK));
        line.blend = BlendMode::Multiply;
        let children = [clip, line].map(|mut n| {
            n.id = d.alloc_id();
            Arc::new(n)
        });
        add(&mut d, Node::new(NodeId(0), NodeKind::Group { children: children.into(), clip: true }));
        assert_eq!(cropped_page_group(&d), group, "clip from {left}");
    }
}

/// The tile's art lies outside the page's area when it is read in the space of the page.
#[test]
fn brushed_type_in_a_pattern_tile_counts_for_the_cmyk_page_group_of_a_cropped_page() {
    let mut d = magenta(ColorMode::Cmyk);
    store_multiplied_brush(&mut d, 4.0);
    let style = CharStyle { size: 40.0, ..Default::default() };
    let mut letter = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(500.0, 500.0), "A", style))));
    (letter.appearance, letter.blend) = (brushed(Paint::solid(Color::BLACK)).into(), BlendMode::Multiply);
    d.patterns.push(vectorcraft_doc::pattern::PatternDef::new("Tile", vec![Arc::new(letter)]));
    add(&mut d, square(|n| n.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"))));
    assert_eq!(cropped_page_group(&d), "open");
}

/// Stores a scatter brush "Brush", a cyan square with sides of `side` that multiplies.
fn store_multiplied_brush(d: &mut Document, side: f64) {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    let mut art = rect(Rect::new(0.0, 0.0, side, side), Color::cmyk(1.0, 0.0, 0.0, 0.0));
    art.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
    store(d, &[Brush { name: "Brush".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
}

/// A 1 pt stroke of `paint` with the brush "Brush".
fn brushed(paint: Paint) -> Appearance {
    let mut look = Appearance::basic(Paint::None, paint, 1.0);
    look.stroke_mut().unwrap().brush = Some("Brush".into());
    look
}

/// A vertical line at x = 30 with the stroke [`brushed`] gives.
fn brushed_line(paint: Paint) -> Node {
    Node::path(NodeId(0), shapes::line((30.0, 10.0).into(), (30.0, 90.0).into()), brushed(paint))
}

/// The group of a page whose paper shows the artboard of `d` from x = 60, without the groups that its
/// art opens of its own.
fn cropped_page_group(d: &Document) -> &'static str {
    let copies = [craft_geom::Vec2::ZERO];
    let sheet = crate::export::Sheet { place: Affine::translate((-60.0, 0.0)), clip: true, ..sheet(&copies) };
    own_group_in(d, |d| sheet_file(d, vectorcraft_doc::MAX_SYMBOL_NODES, &sheet))
}

#[test]
fn symbol_art_past_the_object_limit_does_not_count_for_the_cmyk_page_group() {
    use vectorcraft_color::{Gradient, GradientPaint};

    // A group of three squares, one of them multiplied: 4 objects.
    let multiply = || filled(1.0, BlendMode::Multiply);
    let art = Node::group(NodeId(0), vec![Arc::new(square(|_| ())), Arc::new(square(|_| ())), Arc::new(multiply())]);
    let mut d = magenta(ColorMode::Cmyk);
    let instance = symbol(&mut d, "Art", art);
    add(&mut d, instance);
    // Two copies on the page share the limit.
    for (limit, copies, expected) in [(3, 1, "none"), (4, 1, "open"), (7, 2, "none"), (8, 2, "open")] {
        assert_eq!(page_group_within(&d, limit, copies), expected, "{copies} copies within {limit} objects");
    }

    // Inline graphics are drawn whatever the limit.
    let style = CharStyle { size: 40.0, fill: Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), ..Default::default() };
    let mut t = TextObject::point(Point::new(20.0, 80.0), "", style.clone());
    t.runs = vec![TextRun::inline(InlineArt::new("Art"), style)];
    add(&mut d, Node::new(NodeId(0), NodeKind::Text(Box::new(t))));
    assert_eq!(page_group_within(&d, 3, 1), "open");

    // The 9-slice guides cut the square into nine clip groups of a clipping path and a copy: 29
    // objects with the square's group and the art's.
    let mut d = magenta(ColorMode::Cmyk);
    let mut sliced = multiply();
    let fill = sliced.appearance.fill_mut().unwrap();
    fill.paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let mut instance = symbol(&mut d, "Sliced", Node::group(NodeId(0), vec![Arc::new(sliced)]));
    d.set_symbol_nine_slice("Sliced", Some(vectorcraft_doc::SymbolNineSlice::default()));
    if let NodeKind::SymbolInstance { xf, .. } = &mut instance.kind {
        *xf = Affine::scale_non_uniform(1.2, 1.1);
    }
    add(&mut d, instance);
    for (limit, expected) in [(28, "none"), (29, "open")] {
        assert_eq!(page_group_within(&d, limit, 1), expected, "9-slice art within {limit} objects");
    }
}

#[test]
fn the_blend_mode_of_an_instance_past_the_object_limit_does_not_count_for_the_cmyk_page_group() {
    use vectorcraft_color::{Gradient, GradientPaint};

    // An instance of a group of two opaque squares: 3 objects.
    let mut d = magenta(ColorMode::Cmyk);
    let mut instance = symbol(&mut d, "Art", Node::group(NodeId(0), vec![Arc::new(square(|_| ())), Arc::new(square(|_| ()))]));
    instance.blend = BlendMode::Multiply;
    // Another symbol draws it in a group: 2 objects more.
    let mut nested = d.clone();
    let outer = symbol(&mut nested, "Outer", Node::group(NodeId(0), vec![Arc::new(instance.clone())]));
    add(&mut nested, outer);
    for (limit, expected) in [(2, "none"), (5, "open")] {
        assert_eq!(page_group_within(&nested, limit, 1), expected, "nested, within {limit} objects");
    }
    add(&mut d, instance);
    // Two copies on the page share the limit.
    for (limit, copies, expected) in [(2, 1, "none"), (3, 1, "open"), (5, 2, "none"), (6, 2, "open")] {
        assert_eq!(page_group_within(&d, limit, copies), expected, "{copies} copies within {limit} objects");
    }

    // The 9-slice guides cut the square with a gradient into nine clip groups of a clipping path
    // and a copy: 29 objects with the square's group and the art's.
    let mut d = magenta(ColorMode::Cmyk);
    let sliced = square(|n| n.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())))));
    let mut instance = symbol(&mut d, "Sliced", Node::group(NodeId(0), vec![Arc::new(sliced)]));
    d.set_symbol_nine_slice("Sliced", Some(vectorcraft_doc::SymbolNineSlice::default()));
    instance.blend = BlendMode::Multiply;
    if let NodeKind::SymbolInstance { xf, .. } = &mut instance.kind {
        *xf = Affine::scale_non_uniform(1.2, 1.1);
    }
    add(&mut d, instance);
    for (limit, expected) in [(28, "none"), (29, "open")] {
        assert_eq!(page_group_within(&d, limit, 1), expected, "9-slice art within {limit} objects");
    }
}

#[test]
fn transparency_in_pattern_tiles_puts_a_cmyk_page_in_a_group() {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    for (opacity, blend, group) in FILLS {
        for painted in ["fill", "stroke", "nested pattern", "characters", "symbol art"] {
            let mut d = magenta(ColorMode::Cmyk);
            d.patterns.push(PatternDef::new("Tile", vec![Arc::new(filled(opacity, blend))]));
            let tiled = |name: &str| square(|n| n.appearance.set_fill(pattern_paint(name)));
            let n = match painted {
                "fill" => tiled("Tile"),
                "stroke" => square(|n| n.appearance = Appearance::basic(Paint::None, pattern_paint("Tile"), 10.0).into()),
                "nested pattern" => {
                    d.patterns.push(PatternDef::new("Outer", vec![Arc::new(tiled("Tile"))]));
                    tiled("Outer")
                }
                "characters" => {
                    let style = CharStyle { size: 40.0, fill: pattern_paint("Tile"), ..Default::default() };
                    Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 80.0), "A", style))))
                }
                _ => symbol(&mut d, "Art", tiled("Tile")),
            };
            add(&mut d, n);
            assert_eq!(page_group(&d, 0), group, "{painted}, {blend:?} at {opacity}");
        }
    }
}

/// A freeform gradient is drawn from its own points: one that is see-through asks for the page's group,
/// whatever its stops say.
#[test]
fn see_through_freeform_points_put_a_cmyk_page_in_a_group() {
    use vectorcraft_color::{Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint};
    let mut gradient = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Gradient::default() });
    let clear = FreeformPoint { opacity: 0.5, ..FreeformPoint::new(Point::new(30.0, 50.0), Color::BLACK) };
    gradient.freeform = Some(Freeform { points: vec![clear, FreeformPoint::new(Point::new(70.0, 50.0), Color::WHITE)], ..Default::default() });
    assert_eq!(gradient.gradient.stops.iter().map(|s| s.opacity).collect::<Vec<_>>(), [1.0, 1.0]);
    let mut d = magenta(ColorMode::Cmyk);
    add(&mut d, square(|n| n.appearance.set_fill(Paint::Gradient(Box::new(gradient)))));
    assert_eq!(page_group(&d, 0), "isolated");
}

/// A hidden object of a tile is not written, so its blending does not count for the page's group.
#[test]
fn hidden_objects_of_a_pattern_tile_open_no_cmyk_page_group() {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    for (visible, group) in [(true, "open"), (false, "isolated")] {
        let mut d = magenta(ColorMode::Cmyk);
        let tile = vec![Arc::new(filled(0.5, BlendMode::Normal)), Arc::new(Node { visible, ..filled(1.0, BlendMode::Multiply) })];
        d.patterns.push(PatternDef::new("Tile", tile));
        add(&mut d, square(|n| n.appearance.set_fill(pattern_paint("Tile"))));
        assert_eq!(page_group(&d, 0), group, "the blending object is visible: {visible}");
    }
}

#[test]
fn a_pattern_paints_transform_decides_how_its_blending_counts_for_the_cmyk_page_group() {
    use vectorcraft_doc::pattern::PatternDef;
    // A placement past the PDF number limits is written as tile instances, which a translucent
    // paint isolates. A flat placement draws no tiles.
    for (transform, opaque, translucent) in [
        (Affine::IDENTITY, "open", "open"),
        (Affine::translate((2e9, 0.0)), "open", "isolated"),
        (Affine::new([1.0, 0.0, 0.0, 0.0, 0.0, 0.0]), "none", "isolated"),
    ] {
        let paint = |name: &str, xf: Affine| Paint::Pattern { pattern: name.into(), xf };
        for (opacity, group) in [(1.0, opaque), (0.5, translucent)] {
            let tiled = || {
                square(|n| {
                    let fill = n.appearance.fill_mut().unwrap();
                    (fill.paint, fill.opacity) = (paint("Tile", transform), opacity);
                })
            };
            for painted in ["fill", "stroke", "nested pattern", "symbol art"] {
                let mut d = magenta(ColorMode::Cmyk);
                d.patterns.push(PatternDef::new("Tile", vec![Arc::new(filled(1.0, BlendMode::Multiply))]));
                let n = match painted {
                    "fill" => tiled(),
                    "stroke" => {
                        let mut look = Appearance::basic(Paint::None, paint("Tile", transform), 10.0);
                        look.stroke_mut().unwrap().opacity = opacity;
                        square(|n| n.appearance = look.into())
                    }
                    "nested pattern" => {
                        d.patterns.push(PatternDef::new("Outer", vec![Arc::new(tiled())]));
                        square(|n| n.appearance.set_fill(paint("Outer", Affine::IDENTITY)))
                    }
                    _ => symbol(&mut d, "Art", tiled()),
                };
                add(&mut d, n);
                assert_eq!(own_page_group(&d), group, "{painted} at {opacity}, placed by {transform:?}");
            }
        }
        let mut d = magenta(ColorMode::Cmyk);
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(filled(1.0, BlendMode::Multiply))]));
        let style = CharStyle { size: 40.0, fill: paint("Tile", transform), ..Default::default() };
        add(&mut d, Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 80.0), "A", style)))));
        assert_eq!(page_group(&d, 0), opaque, "characters placed by {transform:?}");
    }
}

#[test]
fn a_pattern_written_as_its_tiles_counts_apart_from_its_tiling() {
    use vectorcraft_doc::pattern::PatternDef;
    // In the tiling, the inner paint is past the PDF number limits, so it is written as tile
    // instances that isolate its blending. The tile instances may be drawn already placed, and the
    // inner paint with them, which can make it a tiling pattern.
    let paint = |name: &str, xf: Affine| Paint::Pattern { pattern: name.into(), xf };
    let far = Affine::translate((2e9, 0.0));
    let placed = |xf: Affine| square(|n| n.appearance.set_fill(paint("Outer", xf)));
    let (tiling, tiles) = (placed(Affine::IDENTITY), placed(far * Affine::scale(2e3)));
    for (name, objects, group) in [
        ("tiling", vec![&tiling], "isolated"),
        ("tiles", vec![&tiles], "open"),
        ("tiling, then tiles", vec![&tiling, &tiles], "open"),
        ("tiles, then tiling", vec![&tiles, &tiling], "open"),
    ] {
        let mut d = magenta(ColorMode::Cmyk);
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(filled(1.0, BlendMode::Multiply))]));
        let inner = square(|n| {
            let fill = n.appearance.fill_mut().unwrap();
            (fill.paint, fill.opacity) = (paint("Tile", far), 0.5);
        });
        d.patterns.push(PatternDef::new("Outer", vec![Arc::new(inner)]));
        for in_symbol in [false, true] {
            let mut d = d.clone();
            for (i, n) in objects.iter().enumerate() {
                let n = if in_symbol { symbol(&mut d, &format!("Art {i}"), (*n).clone()) } else { (*n).clone() };
                add(&mut d, n);
            }
            assert_eq!(page_group(&d, 0), group, "{name}, in symbols: {in_symbol}");
        }
    }
}

#[test]
fn a_nested_pattern_paint_in_tile_instances_keeps_its_transform_for_the_cmyk_page_group() {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    let far = |pattern: &str| Paint::Pattern { pattern: pattern.into(), xf: Affine::translate((2e9, 0.0)) };
    // Both patterns are written as tile instances, and the inner paint isolates its blending.
    let mut d = magenta(ColorMode::Cmyk);
    d.patterns.push(PatternDef::new("Tile", vec![Arc::new(filled(1.0, BlendMode::Multiply))]));
    let inner = square(|n| {
        let fill = n.appearance.fill_mut().unwrap();
        (fill.paint, fill.opacity) = (far("Tile"), 0.5);
    });
    d.patterns.push(PatternDef::new("Outer", vec![Arc::new(inner)]));
    add(&mut d, square(|n| n.appearance.set_fill(far("Outer"))));
    assert_eq!(own_page_group(&d), "isolated", "two patterns placed far away");

    // The outer paint draws tile instances, which count as a level of nesting, and the paints in them
    // draw tilings. The innermost paint of five patterns is past the nesting limit and is written as
    // one color, which does not blend below 100% opacity.
    for (levels, group) in [(4, "open"), (5, "isolated")] {
        for in_symbol in [false, true] {
            let mut d = magenta(ColorMode::Cmyk);
            d.patterns.push(PatternDef::new(&format!("Level {levels}"), vec![Arc::new(filled(1.0, BlendMode::Multiply))]));
            for level in 1..levels {
                let inner = square(|n| {
                    let fill = n.appearance.fill_mut().unwrap();
                    (fill.paint, fill.opacity) = (pattern_paint(&format!("Level {}", level + 1)), if level == levels - 1 { 0.5 } else { 1.0 });
                });
                let inner = if in_symbol && level == 1 { symbol(&mut d, "Art", inner) } else { inner };
                d.patterns.push(PatternDef::new(&format!("Level {level}"), vec![Arc::new(inner)]));
            }
            add(&mut d, square(|n| n.appearance.set_fill(far("Level 1"))));
            assert_eq!(own_page_group(&d), group, "{levels} nested patterns, in symbol: {in_symbol}");
        }
    }
}

#[test]
fn transparency_in_brush_art_puts_a_cmyk_page_in_a_group() {
    use vectorcraft_brush::{ArtBrush, Bristle, Brush, BrushKind, Scatter, store};
    let stroked = |kind: BrushKind, opacity: f32| {
        let mut d = magenta(ColorMode::Cmyk);
        store(&mut d, &[Brush { name: "Brush".into(), kind }]);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), 1.0);
        let stroke = look.stroke_mut().unwrap();
        (stroke.brush, stroke.opacity) = (Some("Brush".into()), opacity);
        add(&mut d, Node::path(NodeId(0), shapes::line((10.0, 50.0).into(), (90.0, 50.0).into()), look));
        d
    };
    for (opacity, blend, group) in FILLS {
        let art = filled(opacity, blend);
        let kinds = [BrushKind::Scatter(Scatter { art: art.clone(), ..Default::default() }), BrushKind::Art(ArtBrush { art, ..Default::default() })];
        for kind in kinds {
            let name = format!("{} brush, {blend:?} at {opacity}", if matches!(kind, BrushKind::Art(_)) { "art" } else { "scatter" });
            assert_eq!(page_group(&stroked(kind.clone(), 1.0), 0), group, "{name}");
            // The brush art of a 50% stroke is in an isolated group.
            assert_eq!(own_page_group(&stroked(kind, 0.5)), "isolated", "{name}, 50% stroke");
        }
    }
    assert_eq!(own_page_group(&stroked(BrushKind::Bristle(Bristle::default()), 1.0)), "isolated", "bristle brush");
}

#[test]
fn scatter_art_counts_for_the_cmyk_page_group_only_when_a_copy_fits() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    let mut d = magenta(ColorMode::Cmyk);
    let mut art = rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
    art.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
    let kind = BrushKind::Scatter(Scatter { art, spacing: (600.0, 600.0), ..Default::default() });
    store(&mut d, &[Brush { name: "Brush".into(), kind }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), 1.0);
    look.stroke_mut().unwrap().brush = Some("Brush".into());
    // At 600% spacing the first copy is 30 points along the line.
    let short = Node::path(NodeId(0), shapes::line((1.0, 5.0).into(), (11.0, 5.0).into()), look.clone());
    let mut tiled = d.clone();
    tiled.patterns.push(PatternDef::new("Tile", vec![Arc::new(short.clone()), Arc::new(filled(1.0, BlendMode::Normal))]));
    add(&mut tiled, square(|n| n.appearance.set_fill(pattern_paint("Tile"))));
    assert_eq!(page_group(&tiled, 0), "none");
    add(&mut d, short.clone());
    assert_eq!(page_group(&d, 0), "none");
    let mut enlarged = d.clone();
    symbol(&mut enlarged, "Art", short);
    add(&mut enlarged, Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::scale(8.0) }));
    assert_eq!(page_group(&enlarged, 0), "open");
    add(&mut d, Node::path(NodeId(0), shapes::line((10.0, 70.0).into(), (90.0, 70.0).into()), look));
    assert_eq!(page_group(&d, 0), "open");
}

#[test]
fn unused_pattern_brush_corners_do_not_count_for_the_cmyk_page_group() {
    use vectorcraft_brush::{Brush, BrushKind, PatternBrush, store};
    let mut d = magenta(ColorMode::Cmyk);
    let side = rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let mut corner = side.clone();
    corner.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
    let kind = BrushKind::Pattern(PatternBrush { side, outer_corner: Some(corner.clone()), inner_corner: Some(corner), ..Default::default() });
    store(&mut d, &[Brush { name: "Brush".into(), kind }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), 1.0);
    look.stroke_mut().unwrap().brush = Some("Brush".into());
    add(&mut d, Node::path(NodeId(0), shapes::line((10.0, 50.0).into(), (90.0, 50.0).into()), look.clone()));
    assert_eq!(page_group(&d, 0), "none");
    let mut path = craft_geom::BezPath::new();
    path.move_to((10.0, 20.0));
    path.line_to((60.0, 20.0));
    path.line_to((60.0, 80.0));
    add(&mut d, Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&path), look));
    assert_eq!(page_group(&d, 0), "open");
}

#[test]
fn symbols_left_out_of_brush_art_do_not_count_for_the_cmyk_page_group() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    for (brushed, expected) in [(true, "none"), (false, "open")] {
        let mut d = magenta(ColorMode::Cmyk);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), 1.0);
        look.stroke_mut().unwrap().brush = Some("Brush".into());
        let mut children = vec![Arc::new(filled(1.0, BlendMode::Multiply))];
        if brushed {
            children.push(Arc::new(Node::path(NodeId(0), shapes::line((20.0, 50.0).into(), (80.0, 50.0).into()), look.clone())));
        }
        let instance = symbol(&mut d, "Art", Node::group(NodeId(0), children));
        let art = Node::group(NodeId(0), vec![Arc::new(square(|_| ())), Arc::new(instance)]);
        store(&mut d, &[Brush { name: "Brush".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        add(&mut d, Node::path(NodeId(0), shapes::line((10.0, 50.0).into(), (90.0, 50.0).into()), look));
        assert_eq!(page_group(&d, 0), expected, "brushed symbol art: {brushed}");
    }
}

#[test]
fn a_brushed_strokes_paint_counts_for_the_cmyk_page_group_where_the_brush_uses_it() {
    use vectorcraft_brush::{ArtBrush, Bristle, Brush, BrushKind, Calligraphic, store};
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    // An art brush draws its own opaque art; a calligraphic brush fills its shape with the pattern.
    let opaque = BrushKind::Art(ArtBrush { art: square(|_| ()), ..Default::default() });
    for (kind, group, area_text) in [
        (opaque, "none", false),
        (BrushKind::Calligraphic(Calligraphic::default()), "open", false),
        (BrushKind::Bristle(Bristle::default()), "isolated", false),
        (BrushKind::Calligraphic(Calligraphic::default()), "open", true),
    ] {
        let mut d = magenta(ColorMode::Cmyk);
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(filled(1.0, BlendMode::Multiply))]));
        store(&mut d, &[Brush { name: "Brush".into(), kind }]);
        let mut look = Appearance::basic(Paint::None, pattern_paint("Tile"), 1.0);
        look.stroke_mut().unwrap().brush = Some("Brush".into());
        if area_text {
            let mut artboard = d.artboards[0].clone();
            artboard.id += 1;
            artboard.rect = Rect::new(100.0, 0.0, 200.0, 100.0);
            d.artboards.push(artboard);
            let style = CharStyle { size: 20.0, ..Default::default() };
            let mut t = TextObject::point(Point::new(0.0, 0.0), "A", style);
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 190.0, 90.0)) };
            let mut n = Node::new(NodeId(0), NodeKind::Text(Box::new(t)));
            n.appearance = look.into();
            add(&mut d, n);
            assert_eq!([page_group(&d, 0), page_group(&d, 1)], [group, "none"]);
        } else {
            add(&mut d, Node::path(NodeId(0), shapes::line((10.0, 50.0).into(), (90.0, 50.0).into()), look));
            assert_eq!(own_page_group(&d), group);
        }
    }
}

#[test]
fn a_brushed_stroke_without_a_paint_on_type_does_not_count_for_the_cmyk_page_group() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    let mut art = rect(Rect::new(0.0, 0.0, 4.0, 4.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
    art.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
    let kind = BrushKind::Scatter(Scatter { art, ..Default::default() });
    // A page the letters do not reach has no group, whether or not the object itself blends.
    for (paint, blend, groups) in [
        (Paint::solid(Color::BLACK), BlendMode::Normal, ["open", "none"]),
        (Paint::None, BlendMode::Normal, ["none", "none"]),
        (Paint::None, BlendMode::Multiply, ["open", "none"]),
    ] {
        let mut d = magenta(ColorMode::Cmyk);
        store(&mut d, &[Brush { name: "Brush".into(), kind: kind.clone() }]);
        let mut artboard = d.artboards[0].clone();
        artboard.id += 1;
        artboard.rect = Rect::new(100.0, 0.0, 200.0, 100.0);
        d.artboards.push(artboard);
        let style = CharStyle { size: 40.0, ..Default::default() };
        let mut t = TextObject::point(Point::new(0.0, 0.0), "A", style);
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 190.0, 90.0)) };
        let mut n = Node::new(NodeId(0), NodeKind::Text(Box::new(t)));
        let name = format!("painted: {}, {blend:?}", !paint.is_none());
        let mut look = Appearance::basic(Paint::None, paint, 1.0);
        look.stroke_mut().unwrap().brush = Some("Brush".into());
        (n.appearance, n.blend) = (look.into(), blend);
        add(&mut d, n);
        assert_eq!([page_group(&d, 0), page_group(&d, 1)], groups, "{name}");
    }
}

#[test]
fn the_blend_mode_of_a_stroke_without_a_paint_leaves_the_cmyk_page_group_isolated() {
    let line = || Node::path(NodeId(0), shapes::line((10.0, 50.0).into(), (90.0, 50.0).into()), Appearance::default());
    let letters = || {
        let style = CharStyle { size: 40.0, ..Default::default() };
        Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), "A", style))))
    };
    for (name, object) in [("path", line()), ("type", letters())] {
        for (paint, group) in [(Paint::solid(Color::BLACK), "open"), (Paint::None, "isolated")] {
            let mut d = magenta(ColorMode::Cmyk);
            add(&mut d, filled(0.5, BlendMode::Normal));
            let mut look = Appearance::basic(Paint::None, paint, 1.0);
            look.stroke_mut().unwrap().blend = BlendMode::Multiply;
            let mut n = object.clone();
            n.appearance = look.into();
            add(&mut d, n);
            assert_eq!(page_group(&d, 0), group, "{name}");
        }
    }
}

#[test]
fn see_through_images_put_a_cmyk_page_in_a_group() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};
    let with_image = |png: Vec<u8>| {
        let mut d = magenta(ColorMode::Cmyk);
        d.images.insert("img".into(), vectorcraft_doc::ImageBlob::png(png));
        let xf = Affine::translate((20.0, 20.0)) * Affine::scale(30.0);
        let im = vectorcraft_doc::ImageObject { key: "img".into(), width: 2, height: 2, xf, link: None, placement: Default::default(), pixels: None };
        add(&mut d, Node::new(NodeId(0), NodeKind::Image(Box::new(im))));
        d
    };
    let placed = |layout: ChannelLayout, pixel: &[u8]| {
        let image = Image::from_raw(2, 2, layout, SampleType::U8, pixel.repeat(4)).unwrap();
        with_image(encode(&image, Format::Png, &EncodeOptions::default()).unwrap())
    };
    let see_through = placed(ChannelLayout::Rgba, &[0, 90, 200, 128]);
    assert_eq!(page_group(&see_through, 0), "isolated", "see-through pixels");
    assert_eq!(page_group(&placed(ChannelLayout::Rgba, &[0, 90, 200, 255]), 0), "none", "an opaque alpha channel");
    assert_eq!(page_group(&placed(ChannelLayout::Rgb, &[0, 90, 200]), 0), "none", "no alpha channel");
    // An opaque colorization keeps the source image's alpha.
    for (alpha, group) in [(128, "isolated"), (255, "none")] {
        let image = Image::from_raw(2, 2, ChannelLayout::GrayA, SampleType::U8, [0, alpha, 255, 255].repeat(2)).unwrap();
        let mut d = with_image(encode(&image, Format::Png, &EncodeOptions::default()).unwrap());
        let id = d.layers[0].children().unwrap().last().unwrap().id;
        {
            let mut extras = d.node_mut(id).unwrap().extras_mut();
            extras.colorize = Some(Box::new(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))));
            extras.colorize_opaque = true;
        }
        assert_eq!(page_group(&d, 0), group, "opaque colorization with alpha {alpha}");
    }
    // An alpha that is opaque at 8 bits a sample only: PDF 1.5 and later hold it at 16.
    for (alpha, group) in [(u16::MAX - 1, "isolated"), (u16::MAX, "none")] {
        let mut png = vec![];
        let deep = image::ImageBuffer::from_pixel(2, 2, image::Rgba([0, 9000, 20000, alpha]));
        image::DynamicImage::ImageRgba16(deep).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        assert!(!crate::images::is_see_through(&vectorcraft_doc::ImageBlob::png(png.clone()), false), "alpha {alpha} at 8 bits");
        assert_eq!(page_group(&with_image(png), 0), group, "alpha {alpha}");
    }
    // Opaque colorization writes the source alpha at 8 bits even in a 16-bit-capable PDF.
    let mut png = vec![];
    let deep = image::ImageBuffer::from_pixel(2, 2, image::LumaA([9000, u16::MAX - 1]));
    image::DynamicImage::ImageLumaA16(deep).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut d = with_image(png);
    assert_eq!(page_group(&d, 0), "isolated", "uncolorized 16-bit alpha");
    let id = d.layers[0].children().unwrap().last().unwrap().id;
    {
        let mut extras = d.node_mut(id).unwrap().extras_mut();
        extras.colorize = Some(Box::new(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))));
        extras.colorize_opaque = true;
    }
    assert_eq!(page_group(&d, 0), "none", "opaque colorization of 16-bit alpha");
    // The image counts on the pages it is on.
    let mut d = see_through;
    let mut artboard = d.artboards[0].clone();
    artboard.id += 1;
    artboard.rect = Rect::new(300.0, 0.0, 400.0, 100.0);
    d.artboards.push(artboard);
    assert_eq!([page_group(&d, 0), page_group(&d, 1)], ["isolated", "none"]);
}

#[test]
fn a_clipping_path_counts_for_the_cmyk_page_group_where_it_paints() {
    let clipped = |clip: Node| {
        let mut d = magenta(ColorMode::Cmyk);
        let children = [clip, square(|_| ())].map(|mut n| {
            n.id = d.alloc_id();
            Arc::new(n)
        });
        add(&mut d, Node::new(NodeId(0), NodeKind::Group { children: children.into(), clip: true }));
        d
    };
    for (opacity, blend, group) in FILLS {
        let painted = clipped(filled(opacity, blend));
        assert_eq!(page_group(&painted, 0), group, "painted, {blend:?} at {opacity}");
        assert_eq!(page_group(&clip_on_top(&painted), 0), group, "painted, above the art, {blend:?} at {opacity}");
        let unpainted = clipped(square(|n| {
            n.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
            (n.opacity, n.blend) = (opacity, blend);
        }));
        assert_eq!(page_group(&unpainted, 0), "none", "unpainted, {blend:?} at {opacity}");
        assert_eq!(page_group(&clip_on_top(&unpainted), 0), "none", "unpainted, above the art, {blend:?} at {opacity}");
    }
}

/// `d` with the clipping path of its clip group, the top object, above the art it clips.
fn clip_on_top(d: &Document) -> Document {
    let mut d = d.clone();
    d.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    assert_eq!(d.layers[0].children().unwrap().last().unwrap().clipping_path_index(), Some(1));
    d
}

#[test]
fn clipped_art_counts_for_the_cmyk_page_group_where_the_clipping_path_shows_it() {
    for (opacity, blend, group) in FILLS {
        // The clipping path overlaps the square, touches its left edge, or has no area.
        for (right, counts) in [(50.0, true), (20.0, false), (10.0, false)] {
            let mut d = magenta(ColorMode::Cmyk);
            let clip = Node::path(NodeId(0), shapes::rectangle(Rect::new(10.0, 10.0, right, 90.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
            let children = [clip, filled(opacity, blend)].map(|mut n| {
                n.id = d.alloc_id();
                Arc::new(n)
            });
            add(&mut d, Node::new(NodeId(0), NodeKind::Group { children: children.into(), clip: true }));
            let expected = if counts { group } else { "none" };
            assert_eq!(page_group(&d, 0), expected, "clip to {right}, {blend:?} at {opacity}");
            assert_eq!(page_group(&clip_on_top(&d), 0), expected, "clip above the art to {right}, {blend:?} at {opacity}");
        }
    }
}

#[test]
fn inline_graphics_that_do_not_fit_leave_a_cmyk_page_without_a_group() {
    for (height, group) in [(85.0, "isolated"), (45.0, "none")] {
        let mut d = magenta(ColorMode::Cmyk);
        symbol(&mut d, "Art", rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::cmyk(1.0, 0.0, 0.0, 0.0)));
        Arc::make_mut(&mut d.symbols[0].art).appearance.fill_mut().unwrap().opacity = 0.5;
        let style = CharStyle { size: 20.0, fill: Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), ..Default::default() };
        let mut t = TextObject::point(Point::new(10.0, 10.0), "A\nA\n", style.clone());
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 80.0, height)) };
        t.runs.push(TextRun::inline(InlineArt::new("Art"), style));
        add(&mut d, Node::new(NodeId(0), NodeKind::Text(Box::new(t))));
        assert_eq!(page_group(&d, 0), group, "a frame {height} pt high");
    }
}

#[test]
fn text_patterns_that_do_not_fit_leave_a_cmyk_page_without_a_group() {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    for (height, group) in [(85.0, "open"), (45.0, "none")] {
        let mut d = magenta(ColorMode::Cmyk);
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(filled(1.0, BlendMode::Multiply))]));
        let style = CharStyle { size: 20.0, fill: Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), ..Default::default() };
        let mut t = TextObject::point(Point::new(10.0, 10.0), "A\nA\n", style.clone());
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 80.0, height)) };
        t.runs.push(TextRun::new("A", CharStyle { fill: pattern_paint("Tile"), ..style }));
        add(&mut d, Node::new(NodeId(0), NodeKind::Text(Box::new(t))));
        assert_eq!(page_group(&d, 0), group, "a frame {height} pt high");
    }
}

#[test]
fn each_page_counts_only_the_text_paints_drawn_on_it() {
    use vectorcraft_color::{Gradient, GradientPaint};
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    let mut d = magenta(ColorMode::Cmyk);
    let mut artboard = d.artboards[0].clone();
    artboard.id += 1;
    artboard.rect = Rect::new(100.0, 0.0, 200.0, 100.0);
    d.artboards.push(artboard);
    d.patterns.push(PatternDef::new("Tile", vec![Arc::new(filled(1.0, BlendMode::Multiply))]));
    let mut gradient = Gradient::default();
    gradient.stops[0].opacity = 0.5;
    for (fill, group) in [(pattern_paint("Tile"), "open"), (Paint::Gradient(Box::new(GradientPaint::new(gradient))), "isolated")] {
        let mut d = d.clone();
        let style = CharStyle { size: 20.0, fill: Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), ..Default::default() };
        let mut t = TextObject::point(Point::new(20.0, 60.0), "WWWWWWW", style.clone());
        t.runs.push(TextRun::new("A", CharStyle { fill, ..style }));
        add(&mut d, Node::new(NodeId(0), NodeKind::Text(Box::new(t))));
        assert_eq!([page_group(&d, 0), page_group(&d, 1)], ["none", group]);
    }
}

#[test]
fn text_appearance_patterns_count_only_on_pages_with_letters() {
    use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
    let mut d = magenta(ColorMode::Cmyk);
    let mut artboard = d.artboards[0].clone();
    artboard.id += 1;
    artboard.rect = Rect::new(100.0, 0.0, 200.0, 100.0);
    d.artboards.push(artboard);
    d.patterns.push(PatternDef::new("Tile", vec![Arc::new(filled(1.0, BlendMode::Multiply))]));
    let style = CharStyle { size: 20.0, ..Default::default() };
    let mut t = TextObject::point(Point::new(0.0, 0.0), "A", style);
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 190.0, 90.0)) };
    for object_blend in [false, true] {
        let mut d = d.clone();
        let mut n = Node::new(NodeId(0), NodeKind::Text(Box::new(t.clone())));
        if object_blend {
            n.blend = BlendMode::Multiply;
        } else {
            n.appearance.set_fill(pattern_paint("Tile"));
        }
        add(&mut d, n);
        assert_eq!([page_group(&d, 0), page_group(&d, 1)], ["open", "none"], "object blend: {object_blend}");
    }
}

/// Two artboards that type in the font `family` runs across: only its last letter, the color glyph
/// `E`, is on the second.
fn color_glyph_doc(family: &str) -> Document {
    let mut d = magenta(ColorMode::Cmyk);
    let mut artboard = d.artboards[0].clone();
    artboard.id += 1;
    artboard.rect = Rect::new(100.0, 0.0, 200.0, 100.0);
    d.artboards.push(artboard);
    let fill = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let style = CharStyle { font_family: family.into(), size: 20.0, fill, ..Default::default() };
    let t = TextObject::point(Point::new(20.0, 60.0), "WWWWWWWE", style);
    // The second page has the glyph's art, and the first has letters alone.
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let (glyph, letters) = layout.glyphs.split_last().unwrap();
    assert!(glyph.image.is_some() || glyph.colour.is_some(), "{family}: a color glyph");
    assert!((t.xf * glyph.xf).translation().x > 101.0, "{family}: on the second page");
    assert!(letters.iter().all(|g| g.image.is_none() && g.colour.is_none()), "{family}: plain letters");
    add(&mut d, Node::new(NodeId(0), NodeKind::Text(Box::new(t))));
    d
}

/// The groups of the two pages of [`color_glyph_doc`].
fn color_glyph_page_groups(family: &str) -> [&'static str; 2] {
    let d = color_glyph_doc(family);
    [page_group(&d, 0), page_group(&d, 1)]
}

#[test]
fn see_through_color_layers_of_glyphs_put_a_cmyk_page_in_a_group() {
    use vectorcraft_text::test_fonts::{colr_alpha_font, colr_family, colr_font};
    let fonts = vectorcraft_text::FontDb::global();
    for (family, alpha, group) in [("Pdfgroup Clear Layer", 0.5, "isolated"), ("Pdfgroup Solid Layer", 1.0, "none")] {
        fonts.add_font(colr_alpha_font(family, alpha).unwrap());
        assert_eq!(color_glyph_page_groups(family), ["none", group], "a layer at {alpha}");
    }
    // Blending between the layers of a glyph stays in the glyph. The font in both files holds the
    // groups of the glyph's layers, and the second page adds its own.
    fonts.add_font(colr_font(true).unwrap());
    let d = color_glyph_doc(colr_family(true));
    let files = [0, 1].map(|artboard| spaceless(&page_file(&d, artboard)));
    let [first, second] = files.each_ref().map(|t| t.matches("/CS/DeviceCMYK").count());
    assert!(first > 0, "the glyph's layers are written in groups");
    assert_eq!(second, first + 1, "the page's group");
    assert!(files.iter().all(|t| !t.contains("/S/Alpha")), "the page's group is isolated");
}

#[test]
fn see_through_bitmap_glyphs_put_a_cmyk_page_in_a_group() {
    use vectorcraft_text::test_fonts::{COLOUR_PPEM, colour_bitmap_font_as, solid_png};
    for sbix in [true, false] {
        for (alpha, group) in [(128, "isolated"), (255, "none")] {
            let family = format!("Pdfgroup Bitmap {sbix} {alpha}");
            let png = solid_png(COLOUR_PPEM.into(), [255, 0, 0, alpha]);
            vectorcraft_text::FontDb::global().add_font(colour_bitmap_font_as(&family, sbix, &png).unwrap());
            assert_eq!(color_glyph_page_groups(&family), ["none", group], "sbix {sbix}, alpha {alpha}");
        }
    }
}

/// The square of [`FILLS`] whose index an SVG glyph's `document` holds, for [`super::read_svg_glyphs`].
pub(super) fn glyph_fill(document: &[u8]) -> Option<Node> {
    let (opacity, blend, _) = *FILLS.get(std::str::from_utf8(document).ok()?.parse::<usize>().ok()?)?;
    Some(filled(opacity, blend))
}

#[test]
fn svg_glyph_art_counts_for_the_cmyk_page_group() {
    use vectorcraft_text::test_fonts::{SVG_CHAR, source_sans_gid, svg_font};
    super::read_svg_glyphs();
    let gid = source_sans_gid(SVG_CHAR).unwrap();
    for (index, (opacity, blend, group)) in FILLS.into_iter().enumerate() {
        let family = format!("Pdfgroup Vector {index}");
        vectorcraft_text::FontDb::global().add_font(svg_font(&family, &[(gid, gid, &index.to_string())]).unwrap());
        assert_eq!(color_glyph_page_groups(&family), ["none", group], "{blend:?} at {opacity}");
    }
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
