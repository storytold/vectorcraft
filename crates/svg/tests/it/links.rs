//! Links (`<a xlink:href>`, <https://www.w3.org/TR/SVG2/linking.html#Links>) in exported SVG: none is
//! inside another, and each object leads to the innermost link around it. Import reads them back.

use std::sync::Arc;

use craft_geom::{Affine, Rect, shapes};
use craft_svg::tree::draw::resvg;
use craft_svg::tree::usvg::roxmltree;
use serde_json::json;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, Document, Effect, ImageObject, Knockout, LayerColor, Node, NodeKind, RepeatSpec, Symbol};
use vectorcraft_svg::{ExportOptions, ObjectIds, Output, export, export_full, import, import_with_report};

const OUTER: &str = "https://example.com/outer";
const INNER: &str = "https://example.com/inner";
/// The start of the warning that links inside another link are left out.
// test-lint: allow copied-message an integration test sees only the public API, and the crate keeps this text private
const NESTED_LINKS: &str = "links inside linked symbols";

/// A 20 pt square at `x` that links to `url`, unless that is empty.
fn square(d: &mut Document, x: f64, url: &str) -> Arc<Node> {
    let look = Appearance::basic(Paint::solid(Color::rgb8(x as u8, 90, 220)), Paint::None, 0.0);
    let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), look);
    link(&mut n, url);
    Arc::new(n)
}

fn link(n: &mut Node, url: &str) {
    if !url.is_empty() {
        n.edit_attrs(|a| a.url = url.into());
    }
}

fn add(d: &mut Document, n: Node) {
    let l = d.layers[0].id;
    d.insert(Some(l), usize::MAX, n).unwrap();
}

/// The element's `xlink:href`.
fn href<'a>(n: roxmltree::Node<'a, '_>) -> Option<&'a str> {
    n.attribute(("http://www.w3.org/1999/xlink", "href"))
}

/// Where each shape and `<use>` drawn by `svg` leads, in paint order: the links around it, from the
/// innermost.
fn leads(svg: &str) -> Vec<Vec<String>> {
    let xml = roxmltree::Document::parse(svg).unwrap();
    let drawn = |n: &roxmltree::Node| {
        matches!(n.tag_name().name(), "rect" | "path" | "polygon" | "use") && !n.ancestors().any(|a| a.tag_name().name() == "defs")
    };
    let around = |n: roxmltree::Node| n.ancestors().filter(|a| a.tag_name().name() == "a").filter_map(href).map(str::to_string).collect();
    xml.descendants().filter(drawn).map(around).collect()
}

/// The URLs of the objects of `d` that have one, in paint order.
fn urls(d: &Document) -> Vec<String> {
    let mut out = vec![];
    d.walk(|n| out.extend(n.url().map(str::to_string)));
    out
}

fn resvg_render(svg: &str) -> Vec<u8> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).expect("parse");
    let mut pm = resvg::tiny_skia::Pixmap::new(100, 40).unwrap();
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pm.as_mut());
    pm.data().to_vec()
}

/// The layers (`L`), groups (`G`) and other objects (`o`) of `d`, each with the end of its URL.
fn outline(d: &Document) -> String {
    fn of(n: &Node) -> String {
        let link = n.url().and_then(|url| url.rsplit('/').next()).map(|end| format!("({end})")).unwrap_or_default();
        let Some(children) = n.children() else { return format!("o{link}") };
        let inside: Vec<String> = children.iter().map(|c| of(c)).collect();
        format!("{}{link}[{}]", if n.is_layer() { "L" } else { "G" }, inside.join(" "))
    }
    d.layers.iter().map(|l| of(l)).collect::<Vec<_>>().join(" ")
}

/// A linked layer comes back as a layer with its link, with an id and without one: alone, among other
/// layers, as a sublayer, with an effect, and beside an empty layer with an effect.
#[test]
fn linked_layers_come_back_as_layers_with_their_links() {
    let shadow = || Effect { id: "stylize.dropShadow".into(), params: json!({"x": 2, "y": 0, "blur": 2, "mode": "normal"}), visible: true };
    let linked_layer = |d: &mut Document, name: &str, x: f64| {
        let mut layer = Node::layer(d.alloc_id(), name, LayerColor::Preset(0));
        link(&mut layer, OUTER);
        layer.children_mut().unwrap().extend([square(d, x, ""), square(d, x + 20.0, "")]);
        layer
    };
    let mut alone = Document::new(100.0, 40.0);
    alone.layers = vec![Arc::new(linked_layer(&mut alone, "Alone", 5.0))];

    let mut several = Document::new(100.0, 40.0);
    let mut sublayer = Node::layer(several.alloc_id(), "Sublayer", LayerColor::Preset(0));
    link(&mut sublayer, INNER);
    sublayer.children_mut().unwrap().push(square(&mut several, 5.0, ""));
    let below = square(&mut several, 1.0, "");
    add(&mut several, Arc::unwrap_or_clone(below));
    add(&mut several, sublayer);
    let plain = linked_layer(&mut several, "Plain", 25.0);
    let mut with_effect = linked_layer(&mut several, "With effect", 45.0);
    with_effect.appearance.effects.push(shadow());
    let mut empty = Node::layer(several.alloc_id(), "Empty", LayerColor::Preset(0));
    empty.appearance.effects.push(shadow());
    several.layers.extend([plain, with_effect, empty].map(Arc::new));

    for (d, want, effects) in [(alone, "L(outer)[o o]", vec![0]), (several, "L[o L(inner)[o]] L(outer)[o o] L(outer)[o o] L[]", vec![0, 0, 1, 1])] {
        assert_eq!(outline(&d), want);
        for object_ids in [ObjectIds::LayerNames, ObjectIds::Minimal] {
            let svg = export(&d, &ExportOptions { object_ids, ..Default::default() });
            let back = import(&svg).unwrap();
            assert_eq!(outline(&back), want, "{object_ids:?}: {svg}");
            assert_eq!(back.layers.iter().map(|l| l.appearance.effects.len()).collect::<Vec<_>>(), effects, "{object_ids:?}: {svg}");
            if object_ids == ObjectIds::LayerNames {
                let names = |d: &Document| d.layers.iter().map(|l| l.name.clone()).collect::<Vec<_>>();
                assert_eq!(names(&back), names(&d), "{svg}");
            }
        }
    }
}

/// An `<a>` around a group without the layer mark is a linked group in one layer with the other art, and so
/// is an `<a>` with an id. Text beside a linked layer stays outside of the link, with that layer as a sublayer.
#[test]
fn a_link_adds_no_layer_and_takes_no_text_beside_it() {
    for (art, want) in [
        (r#"<g id="A"><rect width="9" height="9"/></g><a xlink:href="u/b"><g id="B"><rect width="9" height="9"/></g></a>"#, "L[G[o] G(b)[o]]"),
        (r#"<a id="A" xlink:href="u/a"><rect width="9" height="9"/><rect x="20" width="9" height="9"/></a>"#, "L[G(a)[o o]]"),
        (r#"<a xlink:href="u/a"><g id="A" data-vc-layer="layer"><rect width="9" height="9"/></g></a><text y="20">T</text>"#, "L[L(a)[o] o]"),
    ] {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="99" height="99">{art}</svg>"#);
        assert_eq!(outline(&import(&svg).unwrap()), want, "{art}");
    }
}

/// In a linked group or layer, a member's own link wins and the other members have the outer one, at
/// any depth and with the art in the same order.
#[test]
fn a_linked_member_of_a_linked_group_or_layer_keeps_its_own_link() {
    for in_layer in [false, true] {
        let mut d = Document::new(100.0, 40.0);
        let nested = vec![square(&mut d, 25.0, INNER), square(&mut d, 45.0, "")];
        let nested = Arc::new(Node::group(d.alloc_id(), nested));
        let members = vec![square(&mut d, 5.0, ""), nested, square(&mut d, 65.0, "")];
        if in_layer {
            for m in members {
                add(&mut d, Arc::unwrap_or_clone(m));
            }
            link(Arc::make_mut(&mut d.layers[0]), OUTER);
        } else {
            let mut g = Node::group(d.alloc_id(), members);
            link(&mut g, OUTER);
            add(&mut d, g);
        }
        let out = export_full(&d, &ExportOptions::default(), None);
        assert_eq!(leads(&out.svg), [[OUTER], [INNER], [OUTER], [OUTER]], "layer {in_layer}: {}", out.svg);
        assert_eq!(out.warnings, Vec::<String>::new(), "layer {in_layer}");
        // Import gives each square its link back.
        assert_eq!(urls(&import(&out.svg).unwrap()), [OUTER, INNER, OUTER, OUTER], "layer {in_layer}: {}", out.svg);
    }
}

/// Hidden members that the options keep have the link of the group around them, and import gives it back
/// to them, also when a knockout group writes them as its own. One that writes nothing has no `<a>`.
#[test]
fn hidden_members_have_the_link_of_the_group_around_them() {
    for knockout in [false, true] {
        let mut d = Document::new(100.0, 40.0);
        let hidden = |mut n: Arc<Node>| {
            Arc::make_mut(&mut n).visible = false;
            n
        };
        let members = vec![
            square(&mut d, 5.0, INNER),
            hidden(square(&mut d, 30.0, "")),
            hidden(square(&mut d, 55.0, INNER)),
            hidden(Arc::new(Node::path(d.alloc_id(), Default::default(), Appearance::default_art()))),
        ];
        let mut g = Node::group(d.alloc_id(), members);
        link(&mut g, OUTER);
        if knockout {
            g = Node::group(d.alloc_id(), vec![Arc::new(g)]);
            g.knockout = Knockout::On;
        }
        add(&mut d, g);
        let svg = export(&d, &ExportOptions { hidden_layers: true, ..Default::default() });
        assert_eq!(leads(&svg), [[INNER], [OUTER], [OUTER]], "knockout {knockout}: {svg}");
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let displays: Vec<_> = xml.descendants().filter(|n| n.has_tag_name("a")).map(|n| n.attribute("display")).collect();
        assert_eq!(displays, [None, Some("none"), Some("none")], "knockout {knockout}: {svg}");
        let mut paths = vec![];
        import(&svg).unwrap().walk(|n| {
            if matches!(n.kind, NodeKind::Path { .. }) {
                paths.push((n.visible, n.url().unwrap_or_default().to_string()));
            }
        });
        assert_eq!(paths, [(true, INNER.to_string()), (false, OUTER.to_string()), (false, OUTER.to_string())], "knockout {knockout}: {svg}");
    }
}

/// The opacity of a linked group applies to the group as a whole, also with a link of its own in it.
#[test]
fn a_translucent_linked_group_with_a_linked_member_looks_the_same() {
    let picture = |outer: &str, inner: &str| {
        let mut d = Document::new(100.0, 40.0);
        // The squares overlap: faded one by one, the lower one would show through.
        let members = vec![square(&mut d, 5.0, ""), square(&mut d, 15.0, inner), square(&mut d, 25.0, "")];
        let mut g = Node::group(d.alloc_id(), members);
        g.opacity = 0.5;
        link(&mut g, outer);
        add(&mut d, g);
        export(&d, &ExportOptions::default())
    };
    let (plain, linked) = (picture("", ""), picture(OUTER, INNER));
    assert_eq!(leads(&linked), [[OUTER], [INNER], [OUTER]], "{linked}");
    assert!(resvg_render(&plain) == resvg_render(&linked), "{linked}");
}

/// Linked objects whose members link nowhere else keep one link around them.
#[test]
fn a_linked_group_without_other_links_has_one_link() {
    for inner in ["", OUTER] {
        let mut d = Document::new(100.0, 40.0);
        let members = vec![square(&mut d, 5.0, inner), square(&mut d, 45.0, "")];
        let mut g = Node::group(d.alloc_id(), members);
        link(&mut g, OUTER);
        add(&mut d, g);
        let svg = export(&d, &ExportOptions::default());
        assert_eq!(svg.matches("<a ").count(), 1, "{svg}");
        assert_eq!(leads(&svg), [[OUTER], [OUTER]], "{svg}");
    }
}

#[test]
fn a_linked_member_that_writes_nothing_does_not_split_the_group_link() {
    for missing_symbol in [false, true] {
        let mut d = Document::new(100.0, 40.0);
        let id = d.alloc_id();
        let mut empty = if missing_symbol {
            Node::new(id, NodeKind::SymbolInstance { symbol: "Missing".into(), xf: Affine::IDENTITY })
        } else {
            Node::path(id, Default::default(), Appearance::default_art())
        };
        link(&mut empty, INNER);
        let members = vec![square(&mut d, 5.0, ""), Arc::new(empty), square(&mut d, 45.0, "")];
        let mut g = Node::group(d.alloc_id(), members);
        link(&mut g, OUTER);
        add(&mut d, g);
        let svg = export(&d, &ExportOptions::default());
        assert_eq!(svg.matches("<a ").count(), 1, "missing symbol {missing_symbol}: {svg}");
        assert_eq!(leads(&svg), [[OUTER], [OUTER]], "missing symbol {missing_symbol}: {svg}");
    }
}

/// An image without pixels writes nothing unless its file can be named, which a colorized one never
/// does: only the image that names its file has a link of its own.
#[test]
fn a_linked_image_splits_the_group_link_only_when_it_is_written() {
    for (what, file, colorized, written) in [
        ("missing", None, false, false),
        ("missing and colorized", Some("photo.png"), true, false),
        ("missing with a file", Some("photo.png"), false, true),
    ] {
        let mut d = Document::new(100.0, 40.0);
        let im = ImageObject {
            key: "missing".into(),
            width: 10,
            height: 10,
            xf: Affine::translate((25.0, 10.0)),
            link: file.map(Into::into),
            placement: Default::default(),
            pixels: None,
        };
        let mut image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
        if colorized {
            image.extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb8(200, 0, 0))));
        }
        link(&mut image, INNER);
        let members = vec![square(&mut d, 5.0, ""), Arc::new(image), square(&mut d, 45.0, "")];
        let mut g = Node::group(d.alloc_id(), members);
        link(&mut g, OUTER);
        add(&mut d, g);
        let svg = export(&d, &ExportOptions::default());
        assert_eq!(leads(&svg), [[OUTER], [OUTER]], "{what}: {svg}");
        assert_eq!(svg.matches("<a ").count(), if written { 3 } else { 1 }, "{what}: {svg}");
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let image = xml.descendants().find(|n| n.has_tag_name(("http://www.w3.org/2000/svg", "image")));
        let own = image.and_then(|n| n.ancestors().find(|a| a.tag_name().name() == "a")).and_then(href);
        assert_eq!(own, written.then_some(INNER), "{what}: {svg}");
    }
}

#[test]
fn a_linked_empty_path_with_an_svg_filter_keeps_its_link() {
    let mut d = Document::new(100.0, 40.0);
    let mut empty = Node::path(d.alloc_id(), Default::default(), Appearance::default_art());
    let xml = r##"<filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="20" height="20">
        <feFlood flood-color="#ff0000"/>
    </filter>"##;
    empty.appearance.effects.push(Effect { id: "svg.filter".into(), params: json!({ "xml": xml }), visible: true });
    link(&mut empty, INNER);
    add(&mut d, empty);

    let svg = export(&d, &ExportOptions::default());
    let xml = roxmltree::Document::parse(&svg).unwrap();
    let filtered = xml.descendants().find(|n| n.attribute("filter").is_some()).expect("filtered object");
    let anchor = filtered.ancestors().find(|n| n.has_tag_name("a"));
    assert_eq!(anchor.and_then(href), Some(INNER), "{svg}");
}

/// Guides and objects that write nothing leave no `<a>` for their own or inherited links.
#[test]
fn objects_that_write_nothing_leave_no_empty_link() {
    for outer in ["", OUTER] {
        let mut d = Document::new(100.0, 40.0);
        let mut line = square(&mut d, 5.0, INNER);
        let NodeKind::Path { guide, .. } = &mut Arc::make_mut(&mut line).kind else { panic!("a path") };
        *guide = true;
        let mut missing = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Missing".into(), xf: Affine::IDENTITY });
        link(&mut missing, INNER);
        let mut empty = Node::path(d.alloc_id(), Default::default(), Appearance::default_art());
        link(&mut empty, INNER);
        let members = vec![line, square(&mut d, 25.0, INNER), Arc::new(missing), Arc::new(empty), square(&mut d, 45.0, "")];
        let mut g = Node::group(d.alloc_id(), members);
        link(&mut g, outer);
        add(&mut d, g);
        let svg = export(&d, &ExportOptions::default());
        let last = if outer.is_empty() { vec![] } else { vec![outer.to_string()] };
        assert_eq!(leads(&svg), [vec![INNER.to_string()], last], "{outer:?}: {svg}");
        assert_eq!(svg.matches("<a ").count(), if outer.is_empty() { 1 } else { 2 }, "{outer:?}: {svg}");
    }
}

/// A link in a template sublayer leaves one link around the exported layer.
#[test]
fn a_linked_template_member_does_not_split_the_layer_link() {
    let mut d = Document::new(100.0, 40.0);
    let mut sublayer = Node::layer(d.alloc_id(), "Template", LayerColor::Preset(0));
    let NodeKind::Layer { template, children, .. } = &mut sublayer.kind else { panic!("a layer") };
    *template = true;
    children.push(square(&mut d, 25.0, INNER));
    link(&mut sublayer, INNER);
    add(&mut d, sublayer);
    for x in [5.0, 45.0] {
        let member = square(&mut d, x, "");
        add(&mut d, Arc::unwrap_or_clone(member));
    }
    link(Arc::make_mut(&mut d.layers[0]), OUTER);
    let Output { svg, warnings, .. } = export_full(&d, &ExportOptions::default(), None);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(svg.matches("<a ").count(), 1, "{svg}");
    assert_eq!(leads(&svg), [[OUTER], [OUTER]], "{svg}");
}

/// A knockout group writes the members of a plain group in it as its own elements: they keep that
/// group's link, with masks between translucent elements and without.
#[test]
fn a_plain_group_in_a_knockout_group_keeps_its_link() {
    for (outer, opacity) in [("", 1.0), (OUTER, 1.0), (OUTER, 0.5)] {
        let mut d = Document::new(100.0, 40.0);
        let mut last = square(&mut d, 25.0, "");
        Arc::make_mut(&mut last).opacity = opacity;
        let members = vec![square(&mut d, 15.0, ""), last];
        let mut nested = Node::group(d.alloc_id(), members);
        link(&mut nested, INNER);
        let members = vec![square(&mut d, 5.0, ""), Arc::new(nested)];
        let mut g = Node::group(d.alloc_id(), members);
        g.knockout = Knockout::On;
        link(&mut g, outer);
        add(&mut d, g);
        let svg = export(&d, &ExportOptions::default());
        let first = if outer.is_empty() { vec![] } else { vec![outer.to_string()] };
        assert_eq!(leads(&svg), [first, vec![INNER.into()], vec![INNER.into()]], "{outer:?} at {opacity}: {svg}");
    }
}

/// The link of a clipping path without a fill or stroke is not written, so the group keeps one link.
#[test]
fn an_unpainted_clipping_path_does_not_split_the_link_of_its_group() {
    for (painted, on_top) in [(false, false), (false, true), (true, false)] {
        let mut d = Document::new(100.0, 40.0);
        let mut clip = square(&mut d, 5.0, INNER);
        Arc::make_mut(&mut clip).set_clipping_path(true);
        if !painted {
            Arc::make_mut(&mut clip).appearance = Appearance::default().into();
        }
        let mut members = vec![clip, square(&mut d, 5.0, ""), square(&mut d, 15.0, "")];
        if on_top {
            members.rotate_left(1);
        }
        let mut g = Node::group(d.alloc_id(), members);
        g.set_clips(true);
        link(&mut g, OUTER);
        add(&mut d, g);
        let svg = export(&d, &ExportOptions::default());
        let want: &[&[&str]] = if painted { &[&[INNER], &[OUTER], &[OUTER]] } else { &[&[OUTER], &[OUTER]] };
        assert_eq!(leads(&svg), want, "painted {painted}, on top {on_top}: {svg}");
        assert_eq!(svg.matches("<a ").count(), if painted { 3 } else { 1 }, "painted {painted}, on top {on_top}: {svg}");
    }
}

/// The lowest object that a clipping path on top of it clips keeps a link of its own.
#[test]
fn a_linked_group_under_its_clipping_path_keeps_its_link() {
    let mut d = Document::new(100.0, 40.0);
    let mut linked = Node::group(d.alloc_id(), vec![square(&mut d, 5.0, "")]);
    link(&mut linked, INNER);
    let mut clip = square(&mut d, 5.0, "");
    let shape = Arc::make_mut(&mut clip);
    shape.set_clipping_path(true);
    shape.appearance = Appearance::default().into();
    let mut g = Node::group(d.alloc_id(), vec![Arc::new(linked), square(&mut d, 15.0, ""), clip]);
    g.set_clips(true);
    link(&mut g, OUTER);
    add(&mut d, g);
    let svg = export(&d, &ExportOptions::default());
    assert_eq!(leads(&svg), [[INNER], [OUTER]], "{svg}");
}

/// The copies that a linked repeat makes of a linked object lead where the object does, and those of
/// the others where the repeat does.
#[test]
fn the_copies_in_a_linked_repeat_keep_the_links_of_their_objects() {
    let mut d = Document::new(200.0, 200.0);
    let source = vec![square(&mut d, 5.0, INNER), square(&mut d, 45.0, "")];
    let mut n = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::radial(source, 3, Some(40.0))));
    link(&mut n, OUTER);
    add(&mut d, n);
    let svg = export(&d, &ExportOptions::default());
    let mut leads = leads(&svg);
    leads.sort();
    assert_eq!(leads, [[INNER], [INNER], [INNER], [OUTER], [OUTER], [OUTER]], "{svg}");
}

/// An instance's link covers the links in its symbol's art, which other instances keep: each kind has
/// a definition of its own, whichever is written first.
#[test]
fn a_linked_instance_shows_its_symbol_without_the_links_in_it() {
    for links in [[OUTER, "", OUTER, ""], ["", OUTER, "", OUTER]] {
        let mut d = Document::new(100.0, 40.0);
        let art = vec![square(&mut d, 0.0, INNER), square(&mut d, 5.0, "")];
        let art = Arc::new(Node::group(d.alloc_id(), art));
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art });
        for (i, url) in links.into_iter().enumerate() {
            let xf = Affine::translate((20.0 * i as f64, 0.0));
            let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf });
            link(&mut n, url);
            add(&mut d, n);
        }
        let Output { svg, warnings, .. } = export_full(&d, &ExportOptions::default(), None);
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let links_in = |id: &str| {
            let def = xml.descendants().find(|n| n.tag_name().name() == "symbol" && n.attribute("id") == Some(id)).unwrap();
            def.descendants().filter(|n| n.tag_name().name() == "a").filter_map(href).map(str::to_string).collect::<Vec<_>>()
        };
        let uses = xml.descendants().filter(|n| n.tag_name().name() == "use");
        let inside: Vec<Vec<String>> = uses.map(|n| links_in(href(n).unwrap().trim_start_matches('#'))).collect();
        let want = links.map(|url| if url.is_empty() { vec![INNER.to_string()] } else { vec![] });
        assert_eq!(inside, want, "{svg}");
        let around = links.map(|url| if url.is_empty() { vec![] } else { vec![url.to_string()] });
        assert_eq!(leads(&svg), around, "{svg}");
        assert_eq!(svg.matches("<symbol ").count(), 2, "{svg}");
        assert_eq!(warnings.iter().filter(|w| w.starts_with(NESTED_LINKS)).count(), 1, "{warnings:?}");
    }
}

/// A flattened group's link can be lost only if a knockout element inherits it.
#[test]
fn a_linked_instance_warns_only_about_flattened_group_links_its_elements_inherit() {
    for own in [OUTER, ""] {
        let mut d = Document::new(100.0, 40.0);
        let member = square(&mut d, 25.0, own);
        let mut nested = Node::group(d.alloc_id(), vec![member]);
        link(&mut nested, INNER);
        let members = vec![square(&mut d, 5.0, ""), Arc::new(nested)];
        let mut art = Node::group(d.alloc_id(), members);
        art.knockout = Knockout::On;
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
        let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
        link(&mut n, OUTER);
        add(&mut d, n);
        let Output { svg, warnings, .. } = export_full(&d, &ExportOptions::default(), None);
        assert_eq!(leads(&svg), [[OUTER]], "{svg}");
        assert_eq!(warnings.iter().any(|w| w.starts_with(NESTED_LINKS)), own.is_empty(), "{own:?}: {warnings:?}");
    }
}

/// Import takes the plain `href` of an element before its `xlink:href`, in either order, and no `href` of
/// another namespace (<https://www.w3.org/TR/SVG2/linking.html#XLinkRefAttrs>).
#[test]
fn import_takes_the_plain_href_in_any_order() {
    let (plain, xlink) = (format!(r#"href="{INNER}""#), format!(r#"xlink:href="{OUTER}""#));
    let other = r#"my:href="https://example.com/other""#;
    for (links, url) in [
        (format!("{xlink} {plain}"), Some(INNER)),
        (format!("{plain} {xlink}"), Some(INNER)),
        (xlink.clone(), Some(OUTER)),
        (format!("{other} {xlink}"), Some(OUTER)),
        (format!("{other} {plain}"), Some(INNER)),
        (other.to_string(), None),
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:my="https://example.com/my" width="100" height="40"><script {links}/><a {links}><rect width="20" height="20"/></a></svg>"#
        );
        let d = import(&svg).unwrap();
        assert_eq!(urls(&d), Vec::from_iter(url), "{links}");
        assert_eq!(d.svg_scripts, Vec::from_iter(url), "{links}");
    }
}

/// An SVG that shows `art` twice by a `<use>`, with a clip path `c` and a mask `m`.
fn shown_twice(sheet: &str, art: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="40"><style>{sheet}</style><defs>
        <clipPath id="c"><circle cx="5" cy="5" r="5"/></clipPath>
        <mask id="m"><rect width="9" height="9" fill="white"/></mask>
        <g id="g">{art}</g></defs><use href="#g"/><use href="#g" x="50"/></svg>"##
    )
}

/// The clip groups of `d`, and its objects with a mask.
fn clips_and_masks(d: &Document) -> (usize, usize) {
    let (mut clips, mut masks) = (0, 0);
    d.walk(|n| {
        clips += usize::from(matches!(n.kind, NodeKind::Group { clip: true, .. }));
        masks += usize::from(n.extras().mask.is_some());
    });
    (clips, masks)
}

/// The links in art that a `<use>` shows come in with each copy, and what marks them clips and masks nothing.
#[test]
fn links_in_art_that_a_use_shows_are_kept() {
    let rect = r#"<rect width="9" height="9"/>"#;
    let link = |url: &str, look: &str| format!(r#"<a href="{url}" {look}>{rect}</a>"#);
    let clip = r##"clip-path="url(#c)""##;
    let mask = r##"mask="url(#m)""##;
    // Rules that win over what is added to a `style`, or match it.
    let rules = "a{clip-path:none!important;mask:none!important}[style]{display:none}";
    let blending = "rect{mix-blend-mode:multiply}";
    for (sheet, art, found, looks) in [
        ("", link(OUTER, "") + &link(INNER, ""), vec![OUTER, INNER], (0, 0)),
        ("", link(OUTER, clip) + &link(INNER, clip), vec![OUTER, INNER], (4, 0)),
        ("path{fill:none;filter:url(#missing)}", link(OUTER, clip), vec![OUTER], (2, 0)),
        ("", link(OUTER, mask), vec![OUTER], (0, 2)),
        (rules, link(OUTER, ""), vec![OUTER], (0, 0)),
        ("a:not(.cut){clip-path:none;mask:none}", link(OUTER, ""), vec![OUTER], (0, 0)),
        ("a:first-child{clip-path:url(#c)}", link(OUTER, ""), vec![OUTER], (2, 0)),
        ("a:first-child{mask:url(#m)}", link(OUTER, ""), vec![OUTER], (0, 2)),
        ("", link(OUTER, &format!(r#"id="named" {clip}"#)), vec![OUTER], (2, 0)),
        (blending, link(OUTER, r#"clip-path="inherit""#), vec![OUTER], (0, 0)),
    ] {
        let svg = shown_twice(sheet, &art);
        let (d, warnings) = import_with_report(&svg).unwrap();
        assert_eq!(urls(&d), found.repeat(2), "{svg}");
        assert_eq!(clips_and_masks(&d), looks, "{svg}");
        assert!(warnings.is_empty(), "{svg}: {warnings:?}");
        if sheet == blending {
            let mut multiplied = 0;
            d.walk(|n| {
                assert!(!n.isolate, "{svg}");
                multiplied += usize::from(n.blend == BlendMode::Multiply);
            });
            assert_eq!(multiplied, 2, "{svg}");
        }
    }
}

/// So do those of art shown in viewports of two sizes, in an `<svg>` or as a symbol, whatever in the file
/// depends on the size.
#[test]
fn links_in_art_shown_in_viewports_of_two_sizes_are_kept() {
    let clip = r##"clip-path="url(#c)""##;
    let center = "*{transform-origin:center}";
    let viewport = |size: u32| format!(r##"<svg width="{size}" height="{size}" overflow="visible"><use href="#g"/></svg>"##);
    let instance = |size: u32| format!(r##"<use href="#g" width="{size}" height="{size}"/>"##);
    for (tag, shown) in [("g", viewport(20) + &viewport(40)), ("symbol", instance(20) + &instance(40))] {
        for (sheet, look, clips) in [
            ("", "", 0),
            ("", clip, 2),
            (center, "", 0),
            (center, clip, 2),
            ("*{transform-origin:center!important}", clip, 2),
            ("svg{stroke:red;stroke-width:5%}", clip, 2),
        ] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="40"><style>{sheet}</style><defs>
                <clipPath id="c"><circle cx="5" cy="5" r="5"/></clipPath>
                <{tag} id="g" overflow="visible"><a href="{OUTER}" {look}><rect width="9" height="9"/></a></{tag}></defs>{shown}</svg>"#
            );
            let (d, warnings) = import_with_report(&svg).unwrap();
            // The links, clip groups and masks of the objects, and of the art each symbol instance shows.
            let (mut links, mut clipped, mut masked) = (vec![], 0, 0);
            let mut see = |n: &Node| {
                links.extend(n.url().map(str::to_string));
                clipped += usize::from(matches!(n.kind, NodeKind::Group { clip: true, .. }));
                masked += usize::from(n.extras().mask.is_some());
            };
            d.walk(|n| match &n.kind {
                NodeKind::SymbolInstance { symbol, .. } => d.symbol(symbol).unwrap().art.walk(&mut see),
                _ => see(n),
            });
            assert_eq!(links, [OUTER; 2], "{svg}");
            assert_eq!((clipped, masked), (clips, 0), "{svg}");
            assert!(warnings.is_empty(), "{svg}: {warnings:?}");
        }
    }
}

/// An `<a>` with both a clip path and a mask leaves no place for a mark: its link is left out with a warning.
#[test]
fn a_link_that_cannot_be_marked_is_left_out_with_a_warning() {
    let both = r##"<a href="https://example.com/a" clip-path="url(#c)" mask="url(#m)"><rect width="9" height="9"/></a>"##;
    let nested = format!(r##"<defs><g id="nested">{both}</g></defs><use href="#nested"/>"##);
    let (d, warnings) = import_with_report(&shown_twice("", &nested)).unwrap();
    assert_eq!(urls(&d), Vec::<String>::new());
    assert_eq!(warnings.iter().filter(|w| w.contains("<a> elements")).count(), 1, "{warnings:?}");
    assert_eq!(clips_and_masks(&d), (2, 2));
}

#[test]
fn a_use_in_unused_defs_gives_no_link_warning() {
    let art = r##"<defs><a id="unused" href="https://example.com/a" clip-path="url(#c)" mask="url(#m)">
        <rect width="9" height="9"/></a><use href="#unused"/></defs><rect width="9" height="9"/>"##;
    let (d, warnings) = import_with_report(&shown_twice("", art)).unwrap();
    assert!(urls(&d).is_empty());
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn art_that_is_not_shown_gives_no_link_warning() {
    let link = r##"<a href="https://example.com/a" clip-path="url(#c)" mask="url(#m)"><rect width="9" height="9"/></a>"##;
    let drawn = r#"<rect width="9" height="9"/>"#;
    for art in [format!("<switch>{drawn}{link}</switch>"), format!(r#"{drawn}<g requiredExtensions="http://example.com/none">{link}</g>"#)] {
        let (d, warnings) = import_with_report(&shown_twice("", &art)).unwrap();
        assert!(urls(&d).is_empty(), "{art}");
        assert!(warnings.is_empty(), "{art}: {warnings:?}");
    }
}

/// The link of an object in a symbol comes back from an exported SVG.
#[test]
fn a_link_in_a_symbol_survives_export_and_import() {
    let mut d = Document::new(100.0, 40.0);
    let children = vec![square(&mut d, 0.0, INNER), square(&mut d, 30.0, "")];
    let art = Arc::new(Node::group(d.alloc_id(), children));
    d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art });
    let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    add(&mut d, n);
    let back = import(&export(&d, &ExportOptions::default())).unwrap();
    let [symbol] = back.symbols.as_slice() else { panic!("{} symbols", back.symbols.len()) };
    let mut found = vec![];
    symbol.art.walk(&mut |n| found.extend(n.url().map(str::to_string)));
    assert_eq!(found, [INNER]);
}

/// A link in a symbol's art is left out with a warning when an instance leads elsewhere, also when the
/// definition was written for an instance that leads to the same place.
#[test]
fn a_shared_definition_warns_about_the_links_it_leaves_out() {
    for (links, warns) in [(vec![INNER], false), (vec![INNER, INNER], false), (vec![INNER, OUTER], true)] {
        let mut d = Document::new(100.0, 40.0);
        let art = square(&mut d, 0.0, INNER);
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art });
        for (i, url) in links.iter().enumerate() {
            let xf = Affine::translate((30.0 * i as f64, 0.0));
            let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf });
            link(&mut n, url);
            add(&mut d, n);
        }
        let out = export_full(&d, &ExportOptions::default(), None);
        assert_eq!(out.svg.matches("<symbol ").count(), 1, "{links:?}: {}", out.svg);
        assert_eq!(out.warnings.iter().any(|w| w.starts_with(NESTED_LINKS)), warns, "{links:?}: {:?}", out.warnings);
    }
}
