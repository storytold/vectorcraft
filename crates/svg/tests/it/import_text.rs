//! SVG `<text>` import fidelity: placement in the tree, type on a path, per-character positions,
//! paints and the style cascade.

use craft_geom::{Affine, Point, Rect};
use vectorcraft_color::{GradientKind, Paint};
use vectorcraft_doc::{CharStyle, Document, GlyphForm, Justify, Node, NodeKind, TextKind, TextObject};
use vectorcraft_svg::{import, import_with_report};
use vectorcraft_text::{FontDb, layout, spacing_scale};

fn svg(body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="400" height="300">{body}</svg>"#)
}

fn open(body: &str) -> Document {
    import(&svg(body)).unwrap_or_else(|e| panic!("{e}"))
}

/// All non-layer nodes in paint order.
fn art(d: &Document) -> Vec<&Node> {
    let mut v = Vec::new();
    d.walk(|n| {
        if !n.is_layer() {
            v.push(n)
        }
    });
    v
}

fn texts(d: &Document) -> Vec<&TextObject> {
    art(d)
        .into_iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Text(t) => Some(&**t),
            _ => None,
        })
        .collect()
}

fn only_text(d: &Document) -> &TextObject {
    let t = texts(d);
    assert_eq!(t.len(), 1, "{:?}", art(d).iter().map(|n| &n.kind).collect::<Vec<_>>());
    t[0]
}

/// Document-space pen position of each glyph.
fn glyph_origins(t: &TextObject) -> Vec<Point> {
    layout(FontDb::global(), t).glyphs.iter().map(|g| t.xf * g.origin).collect()
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() < tol
}

#[test]
fn metadata_ids_preserve_the_original_text_cascade() {
    for (rules, text, color) in [
        ("text:not(.x){fill:red!important} text{fill:blue!important}", r#"<text y="20">Hi</text>"#, (255, 0, 0)),
        ("#t{fill:blue} [id]{fill:red}", r#"<text id="t" y="20">Hi</text>"#, (0, 0, 255)),
        ("#holder{fill:blue} g[id]{fill:red}", r#"<g id="holder"><text y="20"><tspan>Hi</tspan></text></g>"#, (0, 0, 255)),
    ] {
        for metadata in [false, true] {
            let attribute = if metadata { r#" data-note="kept""# } else { "" };
            let doc = open(&format!(r#"<style>{rules} rect[id]{{fill:black}}</style>{text}<rect width="5" height="5"{attribute}/>"#));
            let expected = Paint::solid(vectorcraft_color::Color::rgb8(color.0, color.1, color.2));
            assert_eq!(only_text(&doc).runs[0].style.fill, expected, "{rules}, metadata {metadata}");
        }
    }
}

#[test]
fn metadata_ids_preserve_text_preprocessing_and_relative_styles() {
    for body in [
        r#"<style>g{font-size:10px} text{font-size:2em} tspan{font-size:1.5em}</style><g transform="translate(4 5)"><text y="20">A<tspan>B</tspan></text></g>"#,
        r#"<style>text{display:none;fill:red}</style><text y="20">Hidden</text>"#,
        r#"<style>text{transform:translate(10px,20px)}</style><text y="20">Moved</text>"#,
        r##"<defs><path id="p" d="M0 20L150 20"/></defs><text font-size="12"><textPath href="#p">Path</textPath></text>"##,
    ] {
        let load = |attribute: &str| {
            let doc = open(&format!(r#"<style>rect[id]{{fill:black}}</style>{body}<rect width="5" height="5"{attribute}/>"#));
            art(&doc)
                .into_iter()
                .filter_map(|n| match &n.kind {
                    NodeKind::Text(t) => Some((n.visible, serde_json::to_value(t).unwrap())),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let expected = load("");
        assert!(!expected.is_empty(), "{body}");
        assert_eq!(load(r#" data-note="kept""#), expected, "{body}");
    }
}

#[test]
fn text_keeps_its_z_order_between_shapes() {
    let d = open(r#"<rect width="10" height="10"/><text x="5" y="20">Hi</text><rect y="30" width="10" height="10"/>"#);
    let kinds: Vec<&str> = art(&d)
        .iter()
        .map(|n| match n.kind {
            NodeKind::Text(_) => "text",
            NodeKind::Path { .. } => "path",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["path", "text", "path"]);
    let t = only_text(&d);
    assert_eq!(t.plain_text(), "Hi");
    assert!(t.xf.translation().to_point().distance(Point::new(5.0, 20.0)) < 1e-9);
}

#[test]
fn a_css_transform_places_text() {
    // A `transform` declaration in a rule or `style` beats the attribute, as on shapes.
    for body in [
        r#"<style>text { transform: translate(10px, 20px) }</style><text transform="translate(300 0)" y="20">Moved</text>"#,
        r#"<text style="transform: translate(10px, 20px)" transform="translate(300 0)" y="20">Moved</text>"#,
    ] {
        let d = open(body);
        let t = only_text(&d);
        assert!(t.xf.translation().to_point().distance(Point::new(10.0, 40.0)) < 1e-9, "{body}: {:?}", t.xf);
    }
}

#[test]
fn text_keeps_its_parent_group_clip_and_mask() {
    let d = open(
        r##"<defs><clipPath id="c"><rect width="50" height="50"/></clipPath>
        <mask id="m"><rect width="100" height="100" fill="white"/></mask></defs>
        <g id="outer" transform="translate(10 20)"><rect width="5" height="5"/>
          <g clip-path="url(#c)"><text id="clipped" y="30">In clip</text></g>
          <text id="own" y="60" clip-path="url(#c)" opacity="0.5">Own clip</text>
          <text id="masked" y="90" mask="url(#m)">Masked</text>
        </g><rect width="5" height="5"/>"##,
    );
    // Two top-level children (a group and a rect): no layers, everything stays on Layer 1.
    assert_eq!(d.layers.len(), 1);
    let top = d.layers[0].children().unwrap();
    assert_eq!(top.len(), 2);
    assert_eq!(top[0].name.as_deref(), Some("outer"));
    let inner = top[0].children().unwrap();
    assert_eq!(inner.len(), 4, "rect, clip group, clip group, masked text");
    // `<g clip-path>` around the text → a clip group holding the clip path and the text.
    let NodeKind::Group { children, clip: true } = &inner[1].kind else { panic!("{:?}", inner[1].kind) };
    assert!(matches!(children[0].kind, NodeKind::Path { clipping: true, .. }));
    let NodeKind::Text(t) = &children[1].kind else { panic!() };
    assert_eq!(children[1].name.as_deref(), Some("clipped"));
    assert!(t.xf.translation().to_point().distance(Point::new(10.0, 50.0)) < 1e-9, "{:?}", t.xf);
    // The text's own clip-path and opacity.
    let NodeKind::Group { children, clip: true } = &inner[2].kind else { panic!("{:?}", inner[2].kind) };
    assert!((inner[2].opacity - 0.5).abs() < 1e-6);
    assert!(matches!(children[1].kind, NodeKind::Text(_)) && children[1].name.as_deref() == Some("own"));
    // The text's own mask.
    assert!(matches!(inner[3].kind, NodeKind::Text(_)));
    assert!(inner[3].extras().mask.is_some());
    assert_eq!(inner[3].name.as_deref(), Some("masked"));
}

#[test]
fn top_level_text_joins_the_layer_below_it() {
    let d = open(r#"<g id="Back"><rect width="5" height="5"/></g><text y="20">Note</text><g id="Front"><rect width="5" height="5"/></g>"#);
    assert_eq!(d.layers.iter().map(|l| l.name.as_deref().unwrap()).collect::<Vec<_>>(), ["Back", "Front"]);
    let back = d.layers[0].children().unwrap();
    assert_eq!(back.len(), 2);
    assert!(matches!(back[1].kind, NodeKind::Text(_)));
    // Text before the first layer goes to its bottom.
    let d = open(r#"<text y="20">First</text><g id="Only"><rect width="5" height="5"/></g>"#);
    let only = d.layers[0].children().unwrap();
    assert!(matches!(only[0].kind, NodeKind::Text(_)) && matches!(only[1].kind, NodeKind::Path { .. }));
}

/// A `<use>` that shows a text is an object as the text is, with an id or without one, whatever it
/// passes on and through however many `<use>`s: it joins the layer below it.
#[test]
fn a_top_level_use_of_a_text_joins_the_layer_below_it() {
    let layer = |id: &str| format!(r#"<g id="{id}"><rect width="5" height="5"/></g>"#);
    let layer_names = |d: &Document| d.layers.iter().filter_map(|l| l.name.clone()).collect::<Vec<_>>();
    let defs = r##"<defs><text id="t" y="20">Note</text><use id="u" href="#t"/></defs>"##;
    for shown in [
        r##"<use id="Shown" href="#t"/>"##,
        r##"<use href="#t"/>"##,
        r##"<use id="Shown" href="#t" font-size="30"/>"##,
        r##"<use href="#t" font-size="30"/>"##,
        r##"<use id="Shown" href="#u"/>"##,
        r##"<use href="#u"/>"##,
    ] {
        for (open_art, close_art) in [("", ""), (r#"<g transform="translate(5 5)">"#, "</g>")] {
            let d = open(&format!("{defs}{open_art}{}{shown}{}{close_art}", layer("Back"), layer("Front")));
            assert_eq!(layer_names(&d), ["Back", "Front"], "{shown}");
            let back = d.layers[0].children().unwrap();
            assert_eq!(back.len(), 2, "{shown}");
            let mut texts = vec![];
            back[1].walk(&mut |n| {
                if let NodeKind::Text(t) = &n.kind {
                    texts.push(t.plain_text());
                }
            });
            assert_eq!(texts, ["Note"], "{shown}");
            let name = shown.contains("Shown").then_some("Shown");
            assert!(name.is_none() || back[1].name.as_deref() == name, "{shown}: {:?}", back[1].name);
        }
    }
    // With nothing else beside them there are no layers in the file.
    let d = open(&format!(r##"{defs}<use id="A" href="#t"/><use id="B" href="#t" y="40"/>"##));
    assert_eq!(layer_names(&d), ["Layer 1"]);
    assert_eq!(d.layers[0].children().unwrap().len(), 2);
}

#[test]
fn hidden_text_is_skipped_and_use_instances_are_kept() {
    let d = open(
        r##"<text y="10" display="none">gone</text><g visibility="hidden"><text y="20">hidden</text></g>
        <defs><text id="t" y="30">Used</text></defs><use href="#t" x="10"/><use xlink:href="#t" x="50"/>"##,
    );
    // An undisplayed text comes back as a hidden object (since SVG import keeps hidden objects).
    let hidden: Vec<&Node> = art(&d).into_iter().filter(|n| !n.visible).collect();
    assert!(matches!(hidden.as_slice(), [n] if matches!(&n.kind, NodeKind::Text(t) if t.plain_text() == "gone")), "{hidden:?}");
    let t: Vec<&TextObject> = art(&d)
        .into_iter()
        .filter(|n| n.visible)
        .filter_map(|n| match &n.kind {
            NodeKind::Text(t) => Some(&**t),
            _ => None,
        })
        .collect();
    assert_eq!(t.len(), 2);
    assert!(t.iter().all(|t| t.plain_text() == "Used"));
    assert!(t[0].xf.translation().to_point().distance(Point::new(10.0, 30.0)) < 1e-9);
    assert!(t[1].xf.translation().to_point().distance(Point::new(50.0, 30.0)) < 1e-9);
}

/// SVG 2 §5.6 (https://www.w3.org/TR/SVG2/struct.html#UseElement): the element a `<use>` shows
/// inherits from the `<use>`, not from where it is defined.
#[test]
fn a_use_of_a_text_passes_its_properties_on_to_the_text() {
    let d = open(
        r##"<defs font-size="30"><text id="t" y="50">HI</text></defs>
        <use href="#t" font-size="100" fill="red"/><g font-weight="bold"><use href="#t" x="200"/></g>
        <use href="#t" y="200" opacity="0.5" style="font-size:20px"/>"##,
    );
    let t = texts(&d);
    assert_eq!(t.len(), 3, "{t:?}");
    let s: Vec<CharStyle> = t.iter().map(|t| t.first_style()).collect();
    assert!(close(s[0].size, 100.0, 1e-9), "{}", s[0].size);
    assert_eq!(s[0].fill, Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0)));
    assert!(close(s[1].size, 12.0, 1e-9), "the defaults, not the <defs>'s 30: {}", s[1].size);
    assert_eq!(s[1].font_style, "Bold");
    assert_eq!(s[1].fill, Paint::solid(vectorcraft_color::Color::BLACK));
    assert!(close(s[2].size, 20.0, 1e-9), "{}", s[2].size);
    assert!(t[0].xf.translation().to_point().distance(Point::new(0.0, 50.0)) < 1e-9, "{:?}", t[0].xf);
    assert!(t[1].xf.translation().to_point().distance(Point::new(200.0, 50.0)) < 1e-9, "{:?}", t[1].xf);
    assert!(t[2].xf.translation().to_point().distance(Point::new(0.0, 250.0)) < 1e-9, "{:?}", t[2].xf);
    // The `<use>`'s opacity stays on the object it becomes.
    let faded: Vec<&Node> = art(&d).into_iter().filter(|n| (n.opacity - 0.5).abs() < 1e-6).collect();
    assert_eq!(faded.len(), 1, "{faded:?}");
    // The text's own properties win over the `<use>`'s.
    let d = open(r##"<defs><text id="t" y="50" font-size="20" fill="blue">HI</text></defs><use href="#t" font-size="100" fill="red"/>"##);
    let s = only_text(&d).first_style();
    assert!(close(s.size, 20.0, 1e-9), "{}", s.size);
    assert_eq!(s.fill, Paint::solid(vectorcraft_color::Color::rgb8(0, 0, 255)));
}

fn red() -> Paint {
    Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0))
}

/// A text in what a `<use>` shows inherits through it from the `<use>` too, each `<use>` its own.
#[test]
fn a_use_passes_its_properties_on_to_the_texts_in_what_it_shows() {
    let inner = r#"<g id="inner"><text y="50">HI</text></g>"#;
    for shown in [
        r#"<g id="shown"><text y="50">HI</text></g>"#.to_string(),
        r#"<g id="shown"><g><text y="50">HI</text></g></g>"#.to_string(),
        format!(r##"{inner}<use id="shown" href="#inner"/>"##),
        r##"<text id="t" y="50">HI</text><g id="shown"><use xlink:href="#t"/></g>"##.to_string(),
        format!(r##"{inner}<g id="shown"><use href="#inner"/></g>"##),
    ] {
        let d = open(&format!(
            r##"<defs font-size="30">{shown}</defs><use href="#shown" font-size="100" fill="red" font-weight="bold"/>
            <g style="font-size:20px"><use xlink:href="#shown" y="100"/></g><use href="#shown" y="200"/>"##
        ));
        let t = texts(&d);
        assert_eq!(t.len(), 3, "{shown}: {t:?}");
        let s: Vec<CharStyle> = t.iter().map(|t| t.first_style()).collect();
        for (i, size) in [100.0, 20.0, 12.0].into_iter().enumerate() {
            assert!(close(s[i].size, size, 1e-9), "{shown}: {} for {size}", s[i].size);
            let at = Point::new(0.0, 50.0 + 100.0 * i as f64);
            assert!(t[i].xf.translation().to_point().distance(at) < 1e-9, "{shown}: {:?}", t[i].xf);
        }
        assert_eq!((&s[0].fill, s[0].font_style.as_str()), (&red(), "Bold"), "{shown}");
        assert_eq!(s[1].fill, Paint::solid(vectorcraft_color::Color::BLACK), "{shown}");
        assert_ne!(s[1].font_style, "Bold", "{shown}");
    }
}

/// What a container sets itself wins over the `<use>`, and what it doesn't set is inherited.
#[test]
fn a_container_shown_by_a_use_keeps_what_it_sets() {
    let d = open(r##"<defs><g id="g" font-size="30"><text y="50">HI</text></g></defs><use href="#g" font-size="100" fill="red"/>"##);
    let s = only_text(&d).first_style();
    assert!(close(s.size, 30.0, 1e-9), "{}", s.size);
    assert_eq!(s.fill, red());
}

/// A container drawn where it stands keeps the properties it inherits there.
#[test]
fn a_drawn_container_and_a_use_of_it_each_inherit_where_they_stand() {
    let d = open(r##"<g font-size="20"><g id="g"><text y="50">HI</text></g></g><use href="#g" y="100" fill="red"/>"##);
    let s: Vec<CharStyle> = texts(&d).iter().map(|t| t.first_style()).collect();
    assert_eq!(s.len(), 2, "{s:?}");
    assert!(close(s[0].size, 20.0, 1e-9) && close(s[1].size, 12.0, 1e-9), "{s:?}");
    assert_eq!((&s[0].fill, &s[1].fill), (&Paint::solid(vectorcraft_color::Color::BLACK), &red()));
}

/// The text of a symbol inherits from the `<use>` that makes the symbol, and a `<use>` that passes
/// other properties on shows its own.
#[test]
fn uses_of_a_symbol_pass_their_properties_on_to_its_text() {
    let d = open(
        r##"<symbol id="s"><text x="20" y="150">HI</text></symbol><use href="#s" font-size="40" fill="red"/>
        <use href="#s" font-size="20"/>"##,
    );
    assert_eq!(d.symbols.len(), 1);
    fn text_in(n: &Node) -> Option<&TextObject> {
        match &n.kind {
            NodeKind::Text(t) => Some(t),
            _ => n.children()?.iter().find_map(|c| text_in(c)),
        }
    }
    let made = text_in(&d.symbols[0].art).unwrap();
    assert!(close(made.first_style().size, 40.0, 1e-9), "{made:?}");
    assert_eq!(made.first_style().fill, red());
    let t = texts(&d);
    let last = t.last().unwrap().first_style();
    assert!(close(last.size, 20.0, 1e-9), "{last:?}");
    assert_eq!(last.fill, Paint::solid(vectorcraft_color::Color::BLACK));
}

/// The fills of the paths of `d`, in paint order.
fn path_fills(d: &Document) -> Vec<Paint> {
    art(d).into_iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).map(|n| n.appearance.fill_paint()).collect()
}

/// The art beside a text in what a `<use>` shows keeps the style that rules give it there, however
/// they select it.
#[test]
fn art_beside_a_text_in_a_use_keeps_the_style_of_its_rules() {
    let blue = Paint::solid(vectorcraft_color::Color::rgb8(0, 0, 255));
    let nested = r#"style="background:linear-gradient(rgb(0,0,0),red)""#;
    for (rules, before, style, fill) in [
        ("#g > rect{fill:#f00}", "", "", red()),
        ("#r{fill:#f00}", "", "", red()),
        ("#r{fill:#f00}", "", r#"style="""#, red()),
        ("#r{fill:#f00}", "", nested, red()),
        ("#g rect:first-child{fill:#f00}", "", "", red()),
        ("path + g{fill:#f00}", "<path/>", "", red()),
        ("rect{fill:#f00!important} #r{fill:#0f0}", "", "", red()),
        ("g:first-child{fill:#f00}", "", "", red()),
        ("g:first-child{fill:#f00}", "<path/>", "", blue),
    ] {
        let d = open(&format!(
            r##"<style>{rules}</style><defs>{before}<g id="g"><rect id="r" {style} width="9" height="9"/><text y="50">HI</text></g></defs>
            <use href="#g" font-size="40" fill="#00f"/>"##
        ));
        assert!(close(only_text(&d).first_style().size, 40.0, 1e-9), "{rules}");
        assert_eq!(path_fills(&d), [fill], "{rules} {before} {style}");
    }
}

/// Rules that name what stands around a container style it in a `<use>` as where it stands.
#[test]
fn rules_match_what_a_use_shows_where_it_stands() {
    let shown = r#"<g id="g"><rect width="9" height="9"/><text y="50">HI</text></g>"#;
    let d = open(&format!(r##"<style>rect{{fill:#f00}} defs rect{{fill:none}}</style>{shown}<use href="#g" y="100" font-size="40"/>"##));
    assert_eq!(path_fills(&d), [red(), red()]);
    let d = open(&format!(
        r##"<style>.art rect{{fill:#f00}}</style><defs><switch class="art">{shown}</switch></defs><use href="#g" font-size="40" fill="#00f"/>"##
    ));
    assert_eq!(path_fills(&d), [red()]);
    assert!(close(only_text(&d).first_style().size, 40.0, 1e-9));
}

/// A file opens where an entity repeats elements that rules match, and where the container shown
/// uses namespaces that elements around or in it declare.
#[test]
fn containers_with_entities_and_namespaces_open() {
    let d = import(
        r##"<!DOCTYPE svg [<!ENTITY r "<rect width='9' height='9'/>">]><svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">
        <style>rect{fill:#f00}</style><defs><g id="g"><text y="50">HI</text>&r;&r;</g></defs><use href="#g"/></svg>"##,
    )
    .unwrap();
    assert_eq!(path_fills(&d), [red(), red()]);
    assert_eq!(only_text(&d).plain_text(), "HI");
    // A `<use>` an entity repeats passes on the same in each place, as it did.
    let d = import(
        r##"<!DOCTYPE svg [<!ENTITY u "<use href='#g'/>">]><svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">
        <defs><g id="g"><text y="50">HI</text></g></defs><g>&u;</g><g fill="#f00">&u;</g></svg>"##,
    )
    .unwrap();
    assert_eq!(texts(&d)[0].first_style().fill, Paint::solid(vectorcraft_color::Color::BLACK));
    let d = open(
        r##"<defs><switch xmlns:o="urn:other"><g id="g"><p:note xmlns:p="urn:p"/><text y="50">HI</text><rect o:note="x" width="9" height="9"/></g></switch></defs>
        <use href="#g" font-size="40"/>"##,
    );
    assert!(close(only_text(&d).first_style().size, 40.0, 1e-9));
    assert_eq!(path_fills(&d).len(), 1);
}

/// `xml:space` passes from a `<use>` to a text as the other properties do.
#[test]
fn a_use_passes_its_white_space_on_to_the_text() {
    let d = open(
        r##"<defs><text id="t" y="50">a  b</text><g id="g"><text y="90">a  b</text></g></defs><use href="#t"/>
        <use href="#t" xml:space="preserve"/><use href="#g" xml:space="preserve"/>"##,
    );
    let t: Vec<String> = texts(&d).iter().map(|t| t.plain_text()).collect();
    assert_eq!(t, ["a b", "a  b", "a  b"]);
}

/// Where each text of `d` starts and the top left corner of each path, in paint order, in what symbol instances
/// show too.
fn starts(d: &Document) -> (Vec<Point>, Vec<Point>) {
    fn visit(d: &Document, n: &Node, xf: Affine, texts: &mut Vec<Point>, corners: &mut Vec<Point>) {
        match &n.kind {
            NodeKind::Text(t) => texts.push((xf * t.xf).translation().to_point()),
            NodeKind::Path { .. } => corners.push(xf * n.geometric_bounds().unwrap().origin()),
            NodeKind::SymbolInstance { symbol, xf: placed } => {
                let shown = d.symbols.iter().find(|s| s.name == *symbol).unwrap();
                visit(d, &shown.art, xf * *placed, texts, corners);
            }
            _ => n.children().into_iter().flatten().for_each(|c| visit(d, c, xf, texts, corners)),
        }
    }
    let (mut texts, mut corners) = (vec![], vec![]);
    d.layers.iter().for_each(|l| visit(d, l, Affine::IDENTITY, &mut texts, &mut corners));
    (texts, corners)
}

/// Style sheets match a text in a symbol by the attributes that the file has: an `<svg>` around it that takes
/// its size from the symbol's `viewBox` has no `width` attribute.
#[test]
fn symbol_viewport_lengths_leave_text_selectors_unchanged() {
    let blue = Paint::solid(vectorcraft_color::Color::rgb8(0, 0, 255));
    for (rule, fill) in [("svg[width] > text", blue), (r#"text[x="50%"]"#, red())] {
        let d = open(&format!(
            r##"<style>{rule} {{ fill: #f00 }}</style>
            <symbol id="s" viewBox="0 0 100 80"><svg><text x="50%" y="25%" fill="#00f">HI</text></svg></symbol>
            <use href="#s" width="200" height="160"/>"##
        ));
        let mut fills: Vec<_> = texts(&d).into_iter().map(|t| t.first_style().fill.clone()).collect();
        for symbol in &d.symbols {
            symbol.art.walk(&mut |n| {
                if let NodeKind::Text(t) = &n.kind {
                    fills.push(t.first_style().fill.clone());
                }
            });
        }
        assert!(!fills.is_empty(), "{rule}");
        assert!(fills.iter().all(|f| *f == fill), "{rule}: {fills:?}");
        let (positions, _) = starts(&d);
        assert_eq!(positions.len(), 1, "{rule}");
        assert!(positions[0].distance(Point::new(100.0, 40.0)) < 1e-3, "{rule}: {positions:?}");
    }
}

/// The lengths that place a text in percent are of the viewport around it where it shows (SVG 2 §8.9,
/// https://www.w3.org/TR/SVG2/coords.html#Units): that of a nested `<svg>`, or of a `<symbol>` as its `<use>`
/// sizes it. The text stands where a shape with the same lengths does.
#[test]
fn percentages_place_a_text_in_the_viewport_around_it() {
    for (open_art, close_art, at) in [
        ("", "", (200.0, 150.0)),
        (r#"<svg x="10" y="20" width="100" height="80" overflow="visible">"#, "</svg>", (60.0, 60.0)),
        (r#"<svg width="100" height="80" viewBox="0 0 50 20" overflow="visible">"#, "</svg>", (50.0, 40.0)),
        (r#"<svg width="100" overflow="visible">"#, "</svg>", (50.0, 150.0)),
        (r#"<svg width="5em" height="4em" font-size="20" overflow="visible">"#, "</svg>", (50.0, 40.0)),
        (r#"<svg width="50%" height="50%" overflow="visible"><svg width="50%" height="50%" overflow="visible">"#, "</svg></svg>", (50.0, 37.5)),
        // What a `<use>` shows is in the viewport around the `<use>`.
        (r#"<defs><g id="g">"#, r##"</g></defs><svg width="100" height="80" overflow="visible"><use href="#g"/></svg>"##, (50.0, 40.0)),
        (
            r##"<defs><use id="u" href="#g"/><g id="g">"##,
            r##"</g></defs><svg width="100" height="80" overflow="visible"><use href="#u"/></svg>"##,
            (50.0, 40.0),
        ),
        // A `<use>` sizes a `<symbol>`, and each side it has of an `<svg>`.
        (r#"<symbol id="s" overflow="visible">"#, r##"</symbol><use href="#s" x="10"/>"##, (210.0, 150.0)),
        (r#"<symbol id="s" overflow="visible">"#, r##"</symbol><use href="#s" x="10" width="100" height="80"/>"##, (60.0, 40.0)),
        (r#"<symbol id="s" viewBox="0 0 50 20" overflow="visible">"#, r##"</symbol><use href="#s" width="100" height="80"/>"##, (50.0, 40.0)),
        // Its `viewBox` sizes the `<svg>`s and the other symbols in it, also those without a size.
        (
            r#"<symbol id="s" viewBox="0 0 100 80" overflow="visible"><svg x="10%" width="50%" height="50%" overflow="visible">"#,
            r##"</svg></symbol><use href="#s" width="200" height="160"/>"##,
            (70.0, 40.0),
        ),
        (
            r#"<symbol id="s" viewBox="0 0 100 80" overflow="visible"><svg viewBox="0 0 50 40">"#,
            r##"</svg></symbol><use href="#s" width="200" height="160"/>"##,
            (100.0, 80.0),
        ),
        (
            r#"<symbol id="s" viewBox="0 0 100 80" overflow="visible"><svg width="bad" height="80" overflow="visible">"#,
            r##"</svg></symbol><use href="#s" width="200" height="160"/>"##,
            (100.0, 80.0),
        ),
        (
            r#"<symbol id="s" viewBox="0 0 100 80" overflow="visible"><svg width="50 %" height="80" overflow="visible">"#,
            r##"</svg></symbol><use href="#s" width="200" height="160"/>"##,
            (100.0, 80.0),
        ),
        (
            r##"<symbol id="s" viewBox="0 0 100 80" overflow="visible"><use href="#i"/></symbol><symbol id="i" overflow="visible">"##,
            r##"</symbol><use href="#s" width="200" height="160"/>"##,
            (100.0, 80.0),
        ),
        (r#"<defs><svg id="s" width="50" height="50" overflow="visible">"#, r##"</svg></defs><use href="#s" width="100"/>"##, (50.0, 25.0)),
        (r#"<defs><svg id="s" width="50" height="50" overflow="visible">"#, r##"</svg></defs><use href="#s" width="bad"/>"##, (200.0, 25.0)),
        (
            r#"<defs><svg id="s" width="60" height="60" overflow="visible">"#,
            r##"</svg></defs><svg width="200" height="100" overflow="visible"><use href="#s" width="50%" height="50%"/></svg>"##,
            (50.0, 25.0),
        ),
    ] {
        for text in [
            r#"<text x="50%" y="50%">HI</text>"#,
            r#"<text><tspan x="50%" y="50%">HI</tspan></text>"#,
            r#"<text dx="50%" dy="50%">HI</text>"#,
            r##"<use href="#t" x="50%" y="50%"/>"##,
            r##"<use href="#t" x="50%" y="50%" font-size="30"/>"##,
        ] {
            let d = open(&format!(r#"<defs><text id="t">HI</text></defs>{open_art}{text}<rect x="50%" y="50%" width="9" height="9"/>{close_art}"#));
            let (texts, corners) = starts(&d);
            assert_eq!((texts.len(), corners.len()), (1, 1), "{text} in {open_art}");
            assert!(corners[0].distance(Point::from(at)) < 1e-3, "the shape beside {text} in {open_art}: {corners:?}, not {at:?}");
            assert!(texts[0].distance(Point::from(at)) < 1e-3, "{text} in {open_art}: {texts:?}, not {at:?}");
        }
    }
}

/// Each `<use>` of a container, or of a `<symbol>` at a size of its own, places the texts in it by its viewport.
#[test]
fn percentages_place_a_text_in_each_viewport_that_shows_it() {
    for (open_art, close_art, at) in [
        (
            r#"<defs><g id="g">"#,
            r##"</g></defs><svg width="100" height="80" overflow="visible"><use href="#g"/></svg><use href="#g"/>"##,
            [(50.0, 40.0), (200.0, 150.0)],
        ),
        (r#"<svg width="100" height="80" overflow="visible"><g id="g">"#, r##"</g></svg><use href="#g"/>"##, [(50.0, 40.0), (200.0, 150.0)]),
        (
            r#"<symbol id="g" overflow="visible">"#,
            r##"</symbol><use href="#g" width="100" height="80"/><use href="#g" width="200" height="160"/>"##,
            [(50.0, 40.0), (100.0, 80.0)],
        ),
    ] {
        for text in [r#"<text x="50%" y="50%">HI</text>"#, r##"<use href="#t" x="50%" y="50%" font-size="30"/>"##] {
            let d = open(&format!(r#"<defs><text id="t">HI</text></defs>{open_art}{text}<rect x="50%" y="50%" width="9" height="9"/>{close_art}"#));
            let (texts, corners) = starts(&d);
            assert_eq!((texts.len(), corners.len()), (2, 2), "{text} in {open_art}");
            for (i, at) in at.into_iter().map(Point::from).enumerate() {
                assert!(corners[i].distance(at) < 1e-3, "the shape beside {text} in {open_art}: {corners:?}, not {at:?}");
                assert!(texts[i].distance(at) < 1e-3, "{text} in {open_art}: {texts:?}, not {at:?}");
            }
        }
    }
}

/// A text in a `<symbol>` with a `viewBox` has the places it gives in percent in that `viewBox` where the symbol
/// shows, and in the viewport around the `<use>` where one shows the text by itself.
#[test]
fn percentages_place_a_text_shown_by_itself_outside_its_symbol() {
    let (symbol, text) = (r##"<use href="#s" width="100" height="80"/>"##, r##"<use href="#t"/>"##);
    for (shown, at) in [
        (symbol.to_string(), &[(50.0, 40.0)][..]),
        (text.to_string(), &[(200.0, 150.0)]),
        (format!("{symbol}{text}"), &[(50.0, 40.0), (200.0, 150.0)]),
    ] {
        let d = open(&format!(r#"<symbol id="s" viewBox="0 0 100 100" overflow="visible"><text id="t" x="50%" y="50%">HI</text></symbol>{shown}"#));
        let texts = starts(&d).0;
        assert_eq!(texts.len(), at.len(), "{shown}");
        for (start, at) in texts.iter().zip(at.iter().copied().map(Point::from)) {
            assert!(start.distance(at) < 1e-3, "{shown}: {texts:?}, not {at:?}");
        }
    }
}

/// The lengths of a text's stroke in percent are of the diagonal of the viewport divided by the square root of two
/// (SVG 2 §13.5.2, https://www.w3.org/TR/SVG2/painting.html#StrokeWidth), as those of a shape's stroke are.
#[test]
fn percentages_stroke_a_text_by_the_viewport_around_it() {
    for (sheet, look) in [
        ("", r##"stroke="#f00" stroke-width="1%" stroke-dasharray="4% 2%" stroke-dashoffset="3%""##),
        ("", r##"style="stroke:#f00;stroke-width:1%;stroke-dasharray:4% 2%;stroke-dashoffset:3%""##),
        ("<style>.s{stroke:#f00;stroke-width:1%;stroke-dasharray:4% 2%;stroke-dashoffset:3%}</style>", r#"class="s""#),
    ] {
        let d = open(&format!(
            r##"{sheet}<defs><g id="g" {look}><text y="50">HI</text><rect width="9" height="9"/></g></defs><use href="#g"/>
            <svg width="100" height="100" overflow="visible"><use href="#g"/></svg>"##
        ));
        let strokes: Vec<_> = art(&d)
            .into_iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Text(t) => Some((t.first_style().stroke_width, t.first_style().stroke_dash)),
                NodeKind::Path { .. } => n.appearance.stroke().map(|s| (s.width, s.dash.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(strokes.len(), 4, "{look}: {strokes:?}");
        // The text and the rectangle in the 400 × 300 of the root, then in the 100 × 100 of the nested `<svg>`.
        for ((width, dash), across) in strokes.into_iter().zip([125_000.0_f64.sqrt(), 125_000.0_f64.sqrt(), 100.0, 100.0]) {
            let dash = dash.unwrap();
            assert_eq!(dash.pattern.len(), 2, "{look}: {dash:?}");
            for (length, part) in [(width, 0.01), (dash.pattern[0], 0.04), (dash.pattern[1], 0.02), (dash.offset, 0.03)] {
                assert!(close(length, part * across, 1e-3), "{look}: {width} and {dash:?} across {across}");
            }
        }
    }
    // A style can write the name of a property in capitals.
    for (sheet, look) in [("", r#"style="STROKE-WIDTH:1%""#), ("<style>.s{STROKE-WIDTH:1%}</style>", r#"class="s""#)] {
        let d = open(&format!(
            r##"{sheet}<defs><g id="g" stroke="#f00" {look}><text y="50">HI</text></g></defs><use href="#g"/>
            <svg width="100" height="100" overflow="visible"><use href="#g"/></svg>"##
        ));
        let widths: Vec<f64> = texts(&d).iter().map(|t| t.first_style().stroke_width).collect();
        assert_eq!(widths.len(), 2, "{look}: {widths:?}");
        assert!(close(widths[0], 0.01 * 125_000.0_f64.sqrt(), 1e-3) && close(widths[1], 1.0, 1e-3), "{look}: {widths:?}");
    }
}

/// A `<use>` in the container it shows is left out, and the container opens as it stands.
#[test]
fn a_use_inside_the_container_it_shows_opens() {
    let d = open(r##"<g><g id="g" font-size="20"><text y="50">HI</text><use href="#g" fill="red"/></g></g>"##);
    let s = only_text(&d).first_style();
    assert!(close(s.size, 20.0, 1e-9), "{}", s.size);
    assert_eq!(s.fill, Paint::solid(vectorcraft_color::Color::BLACK));
    // So is one of a container around the one shown.
    let d = open(r##"<defs><g id="a"><g id="b"><text y="50">HI</text><use href="#a"/></g></g></defs><use href="#b" fill="red"/>"##);
    assert_eq!(only_text(&d).first_style().fill, red());
}

/// A container past the limit on what is copied for `<use>` elements shows its text as it stands,
/// and the `<use>` elements after it still pass their properties on.
#[test]
fn a_use_of_a_container_past_the_limit_leaves_the_others_theirs() {
    let long = "x".repeat(1 << 20);
    let (d, w) = import_with_report(&svg(&format!(
        r##"<defs><g id="big"><!--{long}--><text y="50">HI</text></g><g id="g"><text y="50">HI</text></g><text id="t" y="50">HI</text></defs>
        <use href="#big" font-size="30"/><use href="#g" font-size="40"/><use href="#t" font-size="50"/>"##
    )))
    .unwrap();
    let sizes: Vec<f64> = texts(&d).iter().map(|t| t.first_style().size).collect();
    assert_eq!(sizes.len(), 3, "{sizes:?}");
    assert!(sizes.iter().zip([12.0, 40.0, 50.0]).all(|(&size, given)| close(size, given, 1e-9)), "{sizes:?}");
    assert_eq!(w.iter().filter(|w| w.contains("groups with text shown through <use> elements")).count(), 1, "{w:?}");
    // One whose text stays as it is needs no copy, and one that nothing shows doesn't count first.
    let group = |id: &str| format!(r##"<g id="{id}"><!--{}--><text y="50">HI</text></g>"##, "x".repeat(600 << 10));
    let unseen = r##"<use href="#a" font-size="30"/>"##;
    // In an unused symbol, an element the import doesn't read, a switch that shows its first child, and a
    // group for another language.
    for unseen in [
        format!("<symbol>{unseen}</symbol>"),
        format!("<unknown>{unseen}</unknown>"),
        format!("<switch><g/>{unseen}</switch>"),
        format!(r#"<g systemLanguage="de">{unseen}</g>"#),
    ] {
        let (d, w) = import_with_report(&svg(&format!(
            r##"<defs>{}{}</defs>{unseen}<use href="#a"/><use href="#b" font-size="40"/>"##,
            group("a"),
            group("b")
        )))
        .unwrap();
        let sizes: Vec<f64> = texts(&d).iter().map(|t| t.first_style().size).collect();
        assert_eq!(sizes.len(), 2, "{unseen} {sizes:?}");
        assert!(close(sizes[0], 12.0, 1e-9) && close(sizes[1], 40.0, 1e-9), "{unseen} {sizes:?} {w:?}");
    }
    // Nor does one that doesn't show in a group that is copied: in a switch after its first child, in a
    // shape, and in a group for another language or that isn't displayed.
    for hidden in [
        format!("<switch><g/>{unseen}</switch>"),
        format!(r#"<path d="M0 0H9V9Z">{unseen}</path>"#),
        format!(r#"<g systemLanguage="de">{unseen}</g>"#),
        format!(r#"<g display="none">{unseen}</g>"#),
        format!(r#"<style>.n{{display:none}}</style><g class="n">{unseen}</g>"#),
    ] {
        let (d, w) = import_with_report(&svg(&format!(
            r##"<defs>{}{}<g id="h"><text y="50">HI</text>{hidden}</g></defs><use href="#h" font-size="20"/><use href="#b" font-size="40"/>"##,
            group("a"),
            group("b")
        )))
        .unwrap();
        let sizes: Vec<f64> = texts(&d).iter().map(|t| t.first_style().size).collect();
        assert_eq!(sizes.len(), 2, "{hidden} {sizes:?}");
        assert!(close(sizes[0], 20.0, 1e-9) && close(sizes[1], 40.0, 1e-9), "{hidden} {sizes:?} {w:?}");
    }
}

/// A condition such as `systemLanguage` in a namespace of its own is none: the element shows, and its
/// text takes the properties of the `<use>` that shows it.
#[test]
fn conditions_in_another_namespace_hide_nothing() {
    let conditions = r#"xmlns:m="urn:m" m:systemLanguage="de" m:requiredFeatures="none" m:requiredExtensions="none""#;
    for body in [
        r##"<text GIVEN y="50">HI</text>"##,
        r##"<clipPath id="c"><text GIVEN y="50">HI</text></clipPath><rect width="99" height="99" clip-path="url(#c)"/>"##,
        r##"<defs><g id="g"><text y="50">HI</text></g></defs><switch><use GIVEN href="#g" fill="red"/><g/></switch>"##,
        r##"<defs><g id="g"><switch><text GIVEN y="50">HI</text><g/></switch></g></defs><use href="#g" fill="red"/>"##,
    ] {
        let plain = open(&body.replace("GIVEN ", ""));
        assert!(!texts(&plain).is_empty(), "{body}");
        // The texts alone: the object of a `<use>` keeps the attributes of other namespaces.
        assert_eq!(texts(&open(&body.replace("GIVEN", conditions))), texts(&plain), "{body}");
    }
}

/// A container that can't be copied takes nothing from the limit on what is copied.
#[test]
fn a_container_that_is_not_copied_leaves_the_limit_to_the_others() {
    let group = |id: &str| format!(r##"<g id="{id}"><!--{}--><text y="50">HI</text></g>"##, "x".repeat(600 << 10));
    // The elements around the first give a prefix of the root another meaning.
    let (d, w) = import_with_report(&svg(&format!(
        r##"<defs><g xmlns:xlink="urn:other">{}</g>{}</defs><use href="#a" font-size="30"/><use href="#b" font-size="40"/>"##,
        group("a"),
        group("b")
    )))
    .unwrap();
    let sizes: Vec<f64> = texts(&d).iter().map(|t| t.first_style().size).collect();
    assert_eq!(sizes.len(), 2, "{sizes:?}");
    assert!(close(sizes[0], 12.0, 1e-9) && close(sizes[1], 40.0, 1e-9), "{sizes:?} {w:?}");
    // Nor does what a `<use>` in it shows.
    let (d, w) = import_with_report(&svg(&format!(
        r##"<defs>{}{}<g xmlns:xlink="urn:other"><g id="h"><use href="#a"/></g></g></defs>
        <use href="#h" font-size="30"/><use href="#b" font-size="40"/>"##,
        group("a"),
        group("b")
    )))
    .unwrap();
    let sizes: Vec<f64> = texts(&d).iter().map(|t| t.first_style().size).collect();
    assert_eq!(sizes.len(), 2, "{sizes:?}");
    assert!(close(sizes[0], 12.0, 1e-9) && close(sizes[1], 40.0, 1e-9), "{sizes:?} {w:?}");
    // Nor is it read again for each `<use>`: 1,100 elements 1,000 times over are past what is read.
    let unread = "<o/>".repeat(1100);
    let uses: String = (0..1000).map(|i| format!(r##"<use href="#a" font-size="{}"/>"##, 50 + i)).collect();
    let (d, w) = import_with_report(&svg(&format!(
        r##"<defs><g xmlns:xlink="urn:other"><g id="a"><text y="50">HI</text>{unread}</g></g><g id="b"><text y="50">HI</text></g></defs>
        {uses}<use href="#b" font-size="40"/>"##
    )))
    .unwrap();
    let last = texts(&d).last().unwrap().first_style().size;
    assert!(close(last, 40.0, 1e-9), "{last} {w:?}");
    assert!(!w.iter().any(|w| w.contains("groups with text shown through <use> elements")), "{w:?}");
}

/// A text or a `<use>` of one that declares its own namespace prefix opens as one without a prefix.
#[test]
fn texts_and_uses_that_declare_their_prefix_open_as_the_others() {
    let text = r#"<text id="t" y="50">HI</text>"#;
    for body in [
        // In a copy, where the text it links to stands for the `<use>`.
        format!(r##"<defs>{text}<g id="g"><S:use NS href="#t"/></g></defs><use href="#g" fill="red"/>"##),
        format!(r##"<defs>{text}</defs><S:use NS href="#t" fill="red"/>"##),
        r##"<S:text NS y="50" fill="red">HI</S:text>"##.to_string(),
        r##"<clipPath id="c"><S:text NS id="t" y="50">HI</S:text></clipPath><rect width="99" height="99" clip-path="url(#c)"/><use href="#t"/>"##
            .to_string(),
        format!(
            r##"<defs>{}</defs><clipPath id="d"><rect width="40" height="90"/></clipPath>
            <clipPath id="c"><S:use NS id="u" href="#t" clip-path="url(#d)"/></clipPath><rect width="99" height="99" clip-path="url(#c)"/><use href="#u"/>"##,
            text.replace("<text", r##"<text clip-path="url(#d)""##)
        ),
    ] {
        let plain = import_with_report(&svg(&body.replace("S:", "").replace("NS ", ""))).unwrap();
        let prefixed = body.replace("S:", "s:").replace("NS ", r#"xmlns:s="http://www.w3.org/2000/svg" "#);
        assert_eq!(import_with_report(&svg(&prefixed)).unwrap(), plain, "{body}");
        assert!(!texts(&plain.0).is_empty(), "{body}");
    }
    let d =
        open(&format!(r##"<defs>{text}<g id="g"><s:use xmlns:s="http://www.w3.org/2000/svg" href="#t"/></g></defs><use href="#g" fill="red"/>"##));
    assert_eq!(only_text(&d).first_style().fill, red());
}

/// Style sheets with too many rules to write in the elements stay, and the text in a group a
/// `<use>` shows then keeps its own properties, with a warning.
#[test]
fn a_use_of_a_container_under_too_many_rules_opens_with_a_warning() {
    let rules: String = (0..1001).map(|i| format!(".c{i}{{fill:#f00}}")).collect();
    let rects = r#"<rect width="9" height="9"/>"#.repeat(1000);
    let (d, w) = import_with_report(&svg(&format!(
        r##"<style>{rules}</style>{rects}<defs><g id="g"><text y="50">HI</text></g></defs><use href="#g" font-size="40"/>"##
    )))
    .unwrap();
    assert!(close(only_text(&d).first_style().size, 12.0, 1e-9));
    assert_eq!(w.iter().filter(|w| w.contains("style sheets could not be written")).count(), 1, "{w:?}");
    // simplecss keeps the function as one value. The parts counter sees a comment in the
    // function and counts every semicolon from there on: 3,999,999 parts before inlining.
    // Inlining adds the fill declaration and a final semicolon, for 4,000,001 parts.
    let parts = ";".repeat(3_999_998);
    let (d, w) = import_with_report(&svg(&format!(
        r##"<style>rect{{fill:#f00}}</style><rect style="x:f(/*{parts}*/)" width="9" height="9"/>
        <defs><g id="g"><text y="50">HI</text></g></defs><use href="#g" font-size="40"/>"##
    )))
    .unwrap();
    assert!(close(only_text(&d).first_style().size, 12.0, 1e-9));
    assert_eq!(path_fills(&d), [red()]);
    assert_eq!(w.iter().filter(|w| w.contains("style sheets could not be written")).count(), 1, "{w:?}");
}

/// A long declaration on artwork outside the copied group fits within the parts limit.
#[test]
fn a_long_style_value_allows_style_sheets_to_be_written() {
    let family = "x".repeat(4_000_001);
    let (d, w) = import_with_report(&svg(&format!(
        r##"<style>rect{{fill:#f00}}</style><rect style="font-family:{family}" width="9" height="9"/>
        <defs><g id="g"><text y="50">HI</text></g></defs><use href="#g" font-size="40"/>"##
    )))
    .unwrap();
    assert!(close(only_text(&d).first_style().size, 40.0, 1e-9), "{w:?}");
    assert!(!w.iter().any(|w| w.contains("style sheets could not be written")), "{w:?}");
}

/// A `<use>` of a group past the limit on what is copied leaves the work on texts to the others, and one
/// of a group that is copied leaves it to those that link to a text.
#[test]
fn uses_of_groups_leave_the_work_on_texts_to_the_others() {
    // As above, the text on this path in more than eleven sizes is past the limit on that work.
    let path = format!(r#"<path id="p" d="M0 0{}"/>"#, "h1".repeat(90_000));
    let uses: String = (1..=13).map(|i| format!(r##"<use href="#long" font-size="{}"/>"##, i * 10)).collect();
    let long = "x".repeat(1 << 20);
    for (comment, last, over) in [(long.as_str(), "g", false), ("", "t", true)] {
        let (d, w) = import_with_report(&svg(&format!(
            r##"<defs>{path}<g id="long"><!--{comment}--><text><textPath href="#p">HI</textPath></text></g>
            <text id="t" y="50">HI</text><g id="g"><text y="50">HI</text></g></defs>{uses}<use href="#{last}" font-size="45"/>"##
        )))
        .unwrap();
        let sizes: Vec<f64> = texts(&d).iter().map(|t| t.first_style().size).collect();
        assert_eq!(sizes.len(), 14, "{last} {sizes:?}");
        assert!(close(sizes[13], 45.0, 1e-9), "{last} {sizes:?} {w:?}");
        assert!(close(sizes[0], if over { 10.0 } else { 12.0 }, 1e-9), "{last} {sizes:?}");
        assert_eq!(w.iter().any(|w| w.contains("KiB of text and text paths shown through <use> elements")), over, "{last} {w:?}");
        assert_eq!(w.iter().any(|w| w.contains("groups with text shown through <use> elements")), !over, "{last} {w:?}");
    }
    // Nor do groups that an entity holds part of take any of it.
    let groups: String = (1..=13).map(|i| format!(r##"<g id="e{i}"><text><textPath href="#p">HI</textPath></text>&e;</g>"##)).collect();
    let uses: String = (1..=13).map(|i| format!(r##"<use href="#e{i}" font-size="{}"/>"##, i * 10)).collect();
    let (d, w) = import_with_report(&format!(
        "<!DOCTYPE svg [<!ENTITY e \"<rect width='9' height='9'/>\">]>{}",
        svg(&format!(r##"<defs>{path}{groups}<g id="g"><text y="50">HI</text></g></defs>{uses}<use href="#g" font-size="45"/>"##))
    ))
    .unwrap();
    let last = texts(&d).last().unwrap().first_style().size;
    assert!(close(last, 45.0, 1e-9), "{last} {w:?}");
}

/// What a group draws beside its text stays in the copy that shows the text in other properties, also
/// where white space in its `display` keeps it from being `none`, or its `style` gives it two.
#[test]
fn a_copied_group_keeps_its_other_art() {
    let twice = "display:inline!important;display:none!important";
    for display in [r#"display=" none ""#.to_string(), format!(r#"style="{twice}""#)] {
        let art = |size: &str| {
            open(&format!(
                r##"<defs><g id="g"><text y="50">HI</text><rect {display} width="9" height="9" fill="#f00"/></g></defs><use href="#g" {size}/>"##
            ))
        };
        let (plain, copied) = (art(""), art(r#"font-size="40""#));
        assert_eq!(path_fills(&plain), [red()], "{display}");
        assert_eq!(path_fills(&copied), [red()], "{display}");
        assert!(close(only_text(&copied).first_style().size, 40.0, 1e-9), "{display}");
    }
    // A `<use>` in such a group shows too, also where a rule gives the first of the two.
    for (sheet, style) in [("", twice), (".a{display:inline!important}", "display:none!important")] {
        let shown = format!(r#"class="a" style="{style}""#);
        // On the group, and on the `<use>` itself.
        for (group, used) in [(shown.as_str(), ""), ("", shown.as_str())] {
            let d = open(&format!(
                r##"<style>{sheet}</style><defs><text id="t" y="50">HI</text><g id="g"><g {group}><use href="#t" font-size="40" {used}/></g></g></defs>
                <use href="#g"/>"##
            ));
            assert!(close(only_text(&d).first_style().size, 40.0, 1e-9), "{sheet} {group} {used}");
        }
    }
}

/// A name in capitals in a `style` is no `display` to usvg, so it doesn't show a `<use>` the next one hides.
#[test]
fn a_display_in_capitals_shows_no_use() {
    let d = open(
        r##"<defs><text id="t" y="50">HI</text><g id="g"><use href="#t" font-size="40" style="DISPLAY:inline!important;display:none!important"/></g></defs>
        <use href="#g"/>"##,
    );
    assert_eq!(texts(&d).len(), 0);
}

/// A text or a `<use>` of one in the value of an entity opens, whichever quotes the value stands in.
#[test]
fn texts_in_entities_open_whatever_the_quotes() {
    let text = r#"<defs><text id="t" y="50">HI</text></defs>"#;
    for (held, defs) in [("<text y='50' font-size='40'>HI</text>", ""), ("<use href='#t' font-size='40'/>", text)] {
        for value in [format!("\"{held}\""), format!("'{}'", held.replace('\'', "\""))] {
            let d = import(&format!("<!DOCTYPE svg [<!ENTITY e {value}>]>{}", svg(&format!("{defs}<g>&e;</g>")))).unwrap();
            assert_eq!(only_text(&d).plain_text(), "HI", "{value}");
            assert!(close(only_text(&d).first_style().size, 40.0, 1e-9), "{value}");
        }
    }
}

/// A property an attribute in the SVG namespace sets passes on as one without a namespace does, the first
/// of a name counting, and one in another namespace sets none.
#[test]
fn properties_with_a_namespace_prefix_pass_on_to_the_texts() {
    let text = r#"<text id="t" y="50">HI</text>"#;
    let s = r#"xmlns:s="http://www.w3.org/2000/svg""#;
    for (body, given) in [
        (format!(r##"<g {s} s:font-size="40">{text}</g><use href="#t"/>"##), vec![40.0, 12.0]),
        (format!(r##"<defs>{text}</defs><g {s} s:font-size="40"><use href="#t"/></g><use href="#t"/>"##), vec![40.0, 12.0]),
        (
            format!(r##"<defs><g {s} s:font-size="40" font-size="20">{text}</g></defs><g {s} font-size="20" s:font-size="40"><use href="#t"/></g>"##),
            vec![20.0],
        ),
        (format!(r##"<g xmlns:o="urn:o" o:font-size="40">{text}</g>"##), vec![12.0]),
    ] {
        let sizes: Vec<f64> = texts(&open(&body)).iter().map(|t| t.first_style().size).collect();
        assert_eq!(sizes.len(), given.len(), "{body} {sizes:?}");
        assert!(sizes.iter().zip(given).all(|(&size, given)| close(size, given, 1e-9)), "{body} {sizes:?}");
    }
}

/// Where a group can't be copied for the namespaces around it or for an entity, and its text would take
/// something from the `<use>`, the import says so once.
#[test]
fn uses_of_groups_that_can_not_be_copied_open_with_a_warning() {
    let warned = |doctype: &str, body: &str, warning: &str, size: f64| {
        let (d, w) = import_with_report(&format!("{doctype}{}", svg(body))).unwrap();
        let sizes: Vec<f64> = texts(&d).iter().map(|t| t.first_style().size).collect();
        assert!(sizes.len() == 2 && sizes.iter().all(|&s| close(s, size, 1e-9)), "{body} {sizes:?}");
        w.iter().filter(|w| w.contains(warning)).count()
    };
    let uses = r##"<use href="#g" font-size="30"/><use href="#g" y="90" font-size="40"/>"##;
    let rebound = |text: &str| format!(r##"<defs><g xmlns:xlink="urn:other"><g id="g"><text y="50" {text}>HI</text></g></g></defs>{uses}"##);
    assert_eq!(warned("", &rebound(""), "namespace prefix", 12.0), 1);
    assert_eq!(warned("", &rebound(r#"font-size="9""#), "namespace prefix", 9.0), 0, "the text takes nothing from the <use>");

    let entity = |text: &str| format!("<!DOCTYPE svg [<!ENTITY e \"{text}\">]>");
    let part = r##"<defs><g id="g"><text y="50">HI</text>&e;</g></defs>"##;
    assert_eq!(warned(&entity("<rect width='9' height='9'/>"), &format!("{part}{uses}"), "XML entity", 12.0), 1);
    let whole = r##"<defs><g id="g">&e;</g></defs>"##;
    assert_eq!(warned(&entity("<text y='50'>HI</text>"), &format!("{whole}{uses}"), "XML entity", 12.0), 1);
    let shown = r##"<defs><g id="g"><text y="50">HI</text></g></defs>&e;&e;"##;
    assert_eq!(warned(&entity("<use href='#g' font-size='30'/>"), shown, "XML entity", 12.0), 1);
}

/// The language of the run that holds `part`.
fn language_of<'a>(t: &'a TextObject, part: &str) -> Option<&'a str> {
    let run = t.runs.iter().find(|r| r.text.contains(part)).unwrap_or_else(|| panic!("no run holds {part}: {:?}", t.runs));
    run.style.language.as_deref()
}

/// SVG 2 §5.11.3 (https://www.w3.org/TR/SVG2/struct.html#LangSpaceAttrs): characters take the
/// language of the nearest element that sets one, and `xml:lang` wins over `lang`.
#[test]
fn text_takes_the_nearest_language() {
    let d = open(
        r#"<g xml:lang="de"><text y="20">outer<tspan lang="fr">plain<tspan>nested</tspan></tspan><tspan lang="it" xml:lang="ES">both</tspan><tspan
        xml:lang="">none</tspan><tspan xmlns:o="urn:other" o:lang="pl">foreign</tspan></text></g><text y="60">untagged</text>"#,
    );
    let t = texts(&d);
    assert_eq!(t.len(), 2, "{t:?}");
    for (part, language) in
        [("outer", Some("de")), ("plain", Some("fr")), ("nested", Some("fr")), ("both", Some("es")), ("none", None), ("foreign", Some("de"))]
    {
        assert_eq!(language_of(t[0], part), language, "{part}");
    }
    assert_eq!(language_of(t[1], "untagged"), None);
}

/// The default language is stored as none, a tag the language list lacks stays as the file writes
/// it, and a value that is no language tag gives no language, not the one around it.
#[test]
fn language_tags_are_read_as_type_stores_them() {
    let longest = "de-Latn-DE-1996-x-aaaaaaaa-bbbbbbbb";
    assert_eq!(longest.len(), 35);
    let too_long = format!("{longest}-c");
    for (tag, language) in [
        ("en-us", None),
        ("en", None),
        ("en-AU", Some("en-AU")),
        (" TR ", Some("tr")),
        ("EL", Some("el")),
        ("Uk", Some("uk")),
        ("fr-CA", Some("fr-CA")),
        ("en-ca", Some("en-CA")),
        ("PT-br", Some("pt-BR")),
        ("NN", Some("nn")),
        ("x-unknown", Some("x-unknown")),
        (longest, Some(longest)),
        (too_long.as_str(), None),
        ("not a tag", None),
        ("de--CH", None),
        ("1996", None),
        ("abcdefghi", None),
        // A name in the language list is not its tag.
        ("English: UK", None),
        ("German", None),
        ("en-GB-oed", Some("en-GB-oed")),
        // Extended language, script, region, variants, extensions and private use, in that order.
        ("zh-yue-Hant-HK", Some("zh-yue-Hant-HK")),
        ("es-419", Some("es-419")),
        ("sl-rozaj-1994", Some("sl-rozaj-1994")),
        ("de-a-ab-cd-u-co-phonebk-x-y", Some("de-a-ab-cd-u-co-phonebk-x-y")),
        // Of the tags that start with `i-`, only the registered ones.
        ("i-klingon", Some("i-klingon")),
        ("I-Default", Some("I-Default")),
        ("i-foo", None),
        ("i-klingon-x", None),
        ("i", None),
        ("de-DE-Latn", None),
        ("de-a", None),
        ("de-a-b", None),
        ("de-x", None),
        ("x", None),
    ] {
        let d = open(&format!(r#"<text y="20" xml:lang="nl">Dutch <tspan xml:lang="{tag}">inner</tspan></text>"#));
        let t = only_text(&d);
        assert_eq!(language_of(t, "Dutch"), Some("nl"), "{tag}");
        assert_eq!(language_of(t, "inner"), language, "{tag}");
    }
}

/// A text shown by `<use>` takes the `<use>`'s language, also where two of them differ in nothing
/// else.
#[test]
fn a_use_passes_its_language_on_to_the_text() {
    for name in ["lang", "xml:lang"] {
        let d = open(&format!(
            r##"<defs xml:lang="nl"><text id="t" y="50">HI</text></defs><use href="#t" {name}="de"/><use href="#t" {name}="fr"/><use href="#t"/>"##
        ));
        let languages: Vec<_> = texts(&d).into_iter().map(|t| language_of(t, "HI")).collect();
        assert_eq!(languages, [Some("de"), Some("fr"), None], "{name}");
    }
}

/// A `<use>` inside the text it shows does not make the text inherit from itself.
#[test]
fn a_use_inside_the_text_it_shows_opens() {
    let d = open(r##"<text id="t" y="50" font-size="20">HI<use href="#t" font-size="100"/><tspan><use href="#t"/></tspan></text>"##);
    let t = texts(&d);
    assert_eq!(t.len(), 1, "{t:?}");
    assert_eq!(t[0].plain_text(), "HI");
    assert!(close(t[0].first_style().size, 20.0, 1e-9), "{t:?}");
}

/// Past 1 MiB of text built for `<use>` elements, the rest show their text with its own properties.
#[test]
fn uses_of_a_long_text_stop_taking_their_properties_past_the_limit() {
    let long = "a".repeat(350_000);
    let uses: String = (1..=4).map(|i| format!(r##"<use href="#t" font-size="{}"/>"##, i * 10)).collect();
    let (d, w) = import_with_report(&svg(&format!(r##"<defs><text id="t" y="50">{long}</text></defs>{uses}"##))).unwrap();
    let sizes: Vec<f64> = texts(&d).iter().map(|t| t.first_style().size).collect();
    assert_eq!(sizes.len(), 4, "{sizes:?}");
    assert!(close(sizes[0], 10.0, 1e-9) && close(sizes[1], 20.0, 1e-9), "{sizes:?}");
    assert!(close(sizes[2], 12.0, 1e-9) && close(sizes[3], 12.0, 1e-9), "{sizes:?}");
    assert_eq!(w.iter().filter(|w| w.contains("KiB of text and text paths shown through <use> elements")).count(), 1, "{w:?}");
}

/// The path a text follows counts toward that limit: each `<use>` of the text lays it out along
/// the whole path again.
#[test]
fn uses_of_a_text_on_a_long_path_stop_taking_their_properties_past_the_limit() {
    // Stay under the per-path command cap. Eleven distinct styles fit within the aggregate
    // budget, and the twelfth takes it over.
    let d = format!("M0 0{}", "h1".repeat(90_000));
    let uses: String = (1..=13).map(|i| format!(r##"<use href="#t" font-size="{}"/>"##, i * 10)).collect();
    let body = format!(r##"<defs><path id="p" d="{d}"/><text id="t"><textPath href="#p">HI</textPath></text></defs>{uses}"##);
    let (d, w) = import_with_report(&svg(&body)).unwrap();
    let text = texts(&d);
    assert_eq!(text.len(), 13, "{w:?}");
    let sizes: Vec<f64> = text.iter().map(|t| t.first_style().size).collect();
    assert!(text.iter().all(|t| matches!(t.kind, TextKind::OnPath { .. })), "{w:?}");
    assert!(sizes[..11].iter().enumerate().all(|(i, &size)| close(size, ((i + 1) * 10) as f64, 1e-9)), "{sizes:?}");
    assert!(sizes[11..].iter().all(|&size| close(size, 12.0, 1e-9)), "{sizes:?}");
    assert_eq!(w.iter().filter(|w| w.contains("KiB of text and text paths shown through <use> elements")).count(), 1, "{w:?}");
    // These 300 uses of the same text on a short path fit within the budget.
    let uses: String = (1..=300).map(|i| format!(r##"<use href="#t" font-size="{i}"/>"##)).collect();
    let body = format!(r##"<defs><path id="p" d="M0 20L150 20"/><text id="t"><textPath href="#p">HI</textPath></text></defs>{uses}"##);
    let (d, w) = import_with_report(&svg(&body)).unwrap();
    let text = texts(&d);
    assert_eq!(text.len(), 300, "{w:?}");
    assert!(text.iter().enumerate().all(|(i, t)| close(t.first_style().size, (i + 1) as f64, 1e-9)), "{w:?}");
    assert!(!w.iter().any(|w| w.contains("shown through <use> elements")), "{w:?}");
}

/// Many `<use>` elements of one text that inherit the same properties each get it.
#[test]
fn many_uses_of_a_text_in_one_group_all_take_its_properties() {
    let uses: String = (0..200).map(|i| format!(r##"<use href="#t" x="{i}"/>"##)).collect();
    let d = open(&format!(r##"<defs><text id="t" y="50">HI</text></defs><g font-size="40">{uses}</g>"##));
    let t = texts(&d);
    assert_eq!(t.len(), 200);
    assert!(t.iter().all(|t| close(t.first_style().size, 40.0, 1e-9)));
    assert!(t[199].xf.translation().to_point().distance(Point::new(199.0, 50.0)) < 1e-9, "{:?}", t[199].xf);
}

#[test]
fn text_path_becomes_type_on_a_path() {
    let d = open(
        r##"<path id="p" d="M10 100 L210 100" fill="none" stroke="black"/>
        <text font-size="10"><textPath href="#p" startOffset="25%">Curve</textPath></text>
        <text font-size="10"><textPath xlink:href="#p" startOffset="20">Twenty</textPath></text>
        <text font-size="10" text-anchor="middle"><textPath href="#p" startOffset="50%">Mid</textPath></text>"##,
    );
    let t = texts(&d);
    assert_eq!(t.len(), 3);
    let TextKind::OnPath { path, start, .. } = &t[0].kind else { panic!("{:?}", t[0].kind) };
    assert!(close(*start, 0.25, 1e-9));
    let b = t[0].xf.transform_rect_bbox(path.bounds().unwrap());
    assert!(close(b.x0, 10.0, 1e-6) && close(b.x1, 210.0, 1e-6) && close(b.y0, 100.0, 1e-6), "{b:?}");
    assert_eq!(t[0].plain_text(), "Curve");
    let TextKind::OnPath { start, .. } = &t[1].kind else { panic!() };
    assert!(close(*start, 0.1, 1e-6), "{start}");
    // Anchored in the middle: the text starts half its width before the offset.
    let TextKind::OnPath { start, .. } = &t[2].kind else { panic!() };
    let first = glyph_origins(t[2])[0];
    let width: f64 = layout(FontDb::global(), t[2]).glyphs.iter().map(|g| g.advance).sum();
    assert!(*start < 0.5 && close(first.x + width / 2.0, 110.0, 0.5), "{start} {first:?} {width}");
    assert_eq!(t[2].para.justify, Justify::Left);
}

#[test]
fn text_path_arcs_correct_small_radii_for_inline_and_referenced_paths() {
    let source = r##"<defs><path id="p" d="M50 150 A0.000001 0.000001 0 0 1 , 150 150" transform="translate(0 20)"/></defs>
        <text><textPath path="M50 150 A0.000001 0.000001 0 0 , 1 150 150">Inline</textPath></text>
        <text><textPath href="#p">Referenced</textPath></text>"##;
    let doc = open(source);
    let text = texts(&doc);
    assert_eq!(text.len(), 2);
    for (object, y) in text.into_iter().zip([150.0, 170.0]) {
        let TextKind::OnPath { path, .. } = &object.kind else { panic!("expected editable text on an arc") };
        let bounds = object.xf.transform_rect_bbox(path.bounds().unwrap());
        assert!(close(bounds.y1, y, 1e-9) && close(bounds.height(), 50.0, 1e-9), "{bounds:?}");
    }
}

#[test]
fn invalid_text_path_arcs_keep_text_with_a_warning() {
    for source in [
        r#"<text><textPath path="M0 100 L100 100 A10">Text</textPath></text>"#,
        r##"<defs><path id="p" d="M0 100 L100 100 A10"/></defs><text><textPath href="#p">Text</textPath></text>"##,
    ] {
        let (doc, warnings) = import_with_report(&svg(source)).unwrap();
        let text = only_text(&doc);
        assert!(matches!(text.kind, TextKind::Point), "{source}");
        assert_eq!(text.plain_text(), "Text");
        assert!(warnings.iter().any(|warning| warning.contains("textPath")), "{warnings:?}");
    }
}

#[test]
fn large_text_paths_without_arcs_stay_editable_on_the_path() {
    let data = format!("M0 100{}", "h1".repeat(350_000));
    let source = format!(r#"<text><textPath path="{data}">Text</textPath></text>"#);
    let (doc, warnings) = import_with_report(&svg(&source)).unwrap();
    let text = only_text(&doc);
    let TextKind::OnPath { path, .. } = &text.kind else { panic!("expected editable text on a path: {warnings:?}") };
    assert_eq!(path.subpaths[0].segment_count(), 350_000);
    assert_eq!(text.plain_text(), "Text");
}

#[test]
fn oversized_text_paths_keep_text_with_a_warning() {
    let data = format!("M0 100 A10 10 0 0 1 20 100 {}", "h1 ".repeat(100_000));
    for source in [
        format!(r#"<text><textPath path="{data}">Text</textPath></text>"#),
        format!(r##"<defs><path id="p" d="{data}"/></defs><text><textPath href="#p">Text</textPath></text>"##),
    ] {
        let (doc, warnings) = import_with_report(&svg(&source)).unwrap();
        let text = only_text(&doc);
        assert!(matches!(text.kind, TextKind::Point));
        assert_eq!(text.plain_text(), "Text");
        assert!(warnings.iter().any(|warning| warning.contains("textPath")), "{warnings:?}");
    }
}

#[test]
fn a_text_path_transform_that_overflows_keeps_text_with_a_warning() {
    let source = r##"<defs><path id="p" d="M0 100 A10 10 0 0 1 20 100" transform="scale(1e308)"/></defs>
        <text><textPath href="#p">Text</textPath></text>"##;
    let (doc, warnings) = import_with_report(&svg(source)).unwrap();
    let text = only_text(&doc);
    assert!(matches!(text.kind, TextKind::Point));
    assert_eq!(text.plain_text(), "Text");
    assert!(warnings.iter().any(|warning| warning.contains("textPath")), "{warnings:?}");
}

#[test]
fn text_path_start_offset_is_scaled_by_the_path_length() {
    // A path 400 long whose pathLength is 100: a startOffset of 50 lies 200 along it. A
    // percentage stays a share of the computed length. Huge values of both still give their
    // ratio. With a pathLength of 0, an offset of 0 stays at the start and any other offset lies
    // past the end, as does an offset too large to scale on a short path.
    let d = open(
        r##"<path id="p" d="M0 100 H400" pathLength="100" fill="none" stroke="black"/>
        <path id="z" d="M0 200 H400" pathLength="0" fill="none" stroke="black"/>
        <path id="h" d="M0 300 H400" pathLength="1e308" fill="none" stroke="black"/>
        <path id="s" d="M0 400 H0.1" pathLength="1e-10" fill="none" stroke="black"/>
        <text font-size="10"><textPath href="#p" startOffset="50">Half</textPath></text>
        <text font-size="10"><textPath href="#p" startOffset="25%">Quarter</textPath></text>
        <text font-size="10"><textPath href="#h" startOffset="5e307">Huge</textPath></text>
        <text font-size="10"><textPath href="#z" startOffset="0">Zero</textPath></text>
        <text font-size="10"><textPath href="#z" startOffset="50">Fifty</textPath></text>
        <text font-size="10"><textPath href="#s" startOffset="1e308">Past</textPath></text>"##,
    );
    let t = texts(&d);
    assert_eq!(t.len(), 6);
    let start_of = |t: &TextObject| match t.kind {
        TextKind::OnPath { start, .. } => start,
        _ => panic!("{:?}", t.kind),
    };
    assert!(close(start_of(t[0]), 0.5, 1e-9), "{}", start_of(t[0]));
    assert!(close(start_of(t[1]), 0.25, 1e-9), "{}", start_of(t[1]));
    assert!(close(start_of(t[2]), 0.5, 1e-9), "{}", start_of(t[2]));
    assert_eq!(start_of(t[3]), 0.0);
    assert_eq!(start_of(t[4]), 1.0);
    assert_eq!(start_of(t[5]), 1.0);
}

#[test]
fn text_on_a_closed_path_wraps_past_the_path_start() {
    // A closed path 400 long: text anchored before its start, or offset past its end, wraps
    // around the path instead of stopping at its start or end.
    let d = open(
        r##"<path id="p" d="M50 50 H150 V150 H50 Z" fill="none" stroke="black"/>
        <text font-size="20" text-anchor="end"><textPath href="#p">Wave</textPath></text>
        <text font-size="20"><textPath href="#p" startOffset="440">Wave</textPath></text>
        <text font-size="20" direction="rtl"><textPath href="#p">Wave</textPath></text>
        <text font-size="20" text-anchor="middle"><textPath href="#p">Wave</textPath></text>
        <text font-size="20"><textPath href="#p" startOffset="-40">Wave</textPath></text>
        <text font-size="20"><textPath href="#p" startOffset="-10%">Wave</textPath></text>
        <path id="q" d="M50 50 H150 V150 H50 Z M200 50 H300 V150 H200 Z" fill="none" stroke="black"/>
        <text font-size="20" text-anchor="end"><textPath href="#q">Wave</textPath></text>
        <path id="o" d="M50 50 H150 V150 H50" fill="none" stroke="black"/>
        <text font-size="20" text-anchor="end"><textPath href="#o">Wave</textPath></text>
        <text font-size="20"><textPath href="#o" startOffset="440">Wave</textPath></text>"##,
    );
    let t = texts(&d);
    assert_eq!(t.len(), 9);
    let start_of = |t: &TextObject| match t.kind {
        TextKind::OnPath { start, .. } => start,
        _ => panic!("{:?}", t.kind),
    };
    let width: f64 = layout(FontDb::global(), t[0]).glyphs.iter().map(|g| g.advance).sum();
    assert!(width > 0.0);
    // Ending at the path's start: the text starts its width before the end of the loop.
    assert!(close(start_of(t[0]), 1.0 - width / 400.0, 1e-6), "{} {width}", start_of(t[0]));
    assert!(close(start_of(t[1]), 0.1, 1e-9), "{}", start_of(t[1]));
    // Right-to-left text starts at its edge toward the path's end, here the path's start.
    assert!(close(start_of(t[2]), 1.0 - width / 400.0, 1e-6), "{} {width}", start_of(t[2]));
    // Centered on the path's start: half the text before it, half after.
    assert!(close(start_of(t[3]), 1.0 - width / 800.0, 1e-6), "{} {width}", start_of(t[3]));
    // A negative startOffset, in user units or as a percentage, counts back from the path's end.
    assert!(close(start_of(t[4]), 0.9, 1e-9), "{}", start_of(t[4]));
    assert!(close(start_of(t[5]), 0.9, 1e-9), "{}", start_of(t[5]));
    // A path of two closed subpaths does not wrap: the text starts at the path's start. An open
    // path does not wrap either: text anchored before its start starts there
    // (`text_on_an_open_path_starts_before_the_path`), and text offset past its end starts at
    // its end.
    assert_eq!(start_of(t[6]), 0.0);
    assert!(close(start_of(t[7]), -width / 300.0, 1e-6), "{} {width}", start_of(t[7]));
    assert_eq!(start_of(t[8]), 1.0);

    // Laid out, the end-anchored text draws every glyph up the left side and ends at the start
    // point; the centered text crosses the start point from the left side onto the top.
    let lay = layout(FontDb::global(), t[0]);
    assert!(!lay.overflow);
    assert_eq!(lay.glyphs.len(), 4);
    for g in &lay.glyphs {
        let o = t[0].xf * g.origin;
        assert!(close(o.x, 50.0, 0.05) && o.y > 50.0 && o.y < 150.0, "{o:?}");
    }
    let last = lay.glyphs.last().map(|g| t[0].xf * (g.origin + baseline_dir(g.angle) * g.advance));
    assert!(last.is_some_and(|p| close(p.x, 50.0, 0.05) && close(p.y, 50.0, 0.05)), "{last:?}");
    let lay = layout(FontDb::global(), t[3]);
    assert!(!lay.overflow);
    assert_eq!(lay.glyphs.len(), 4);
    let first = t[3].xf * lay.glyphs[0].origin;
    assert!(close(first.x, 50.0, 0.05) && first.y > 50.0, "{first:?}");
    let last = t[3].xf * lay.glyphs[3].origin;
    assert!(close(last.y, 50.0, 0.05) && last.x > 50.0, "{last:?}");

    // Text longer than the loop draws its first characters, whatever its anchor.
    let d = open(
        r##"<path id="s" d="M0 0 H20 V20 H0 Z" fill="none" stroke="black"/>
        <text font-size="20" text-anchor="end"><textPath href="#s">Wave Wave Wave</textPath></text>"##,
    );
    let t = only_text(&d);
    let lay = layout(FontDb::global(), t);
    assert!(lay.overflow);
    assert!(!lay.glyphs.is_empty() && lay.glyphs.len() < 14, "{}", lay.glyphs.len());
    assert!(lay.glyphs.iter().enumerate().all(|(i, g)| g.byte == i), "{:?}", lay.glyphs.iter().map(|g| g.byte).collect::<Vec<_>>());
}

#[test]
fn text_on_an_open_path_starts_before_the_path() {
    // An open path 300 long. Text anchored, or offset, before its start starts that far before it,
    // and only the characters whose middle is on the path are drawn; the text keeps every character.
    let d = open(
        r##"<path id="o" d="M50 50 H150 V150 H50" fill="none" stroke="black"/>
        <text font-size="20" text-anchor="end"><textPath href="#o">Wave</textPath></text>
        <text font-size="20" text-anchor="middle"><textPath href="#o">Wave</textPath></text>
        <text font-size="20"><textPath href="#o" startOffset="-20%">Wave</textPath></text>
        <text font-size="20"><textPath href="#o">Wave</textPath></text>"##,
    );
    let t = texts(&d);
    assert_eq!(t.len(), 4);
    let start_of = |t: &TextObject| match t.kind {
        TextKind::OnPath { start, .. } => start,
        _ => panic!("{:?}", t.kind),
    };
    let whole = layout(FontDb::global(), t[3]);
    let width: f64 = whole.glyphs.iter().map(|g| g.advance).sum();
    assert!(width > 0.0 && width < 60.0, "{width}");
    assert!(close(start_of(t[0]), -width / 300.0, 1e-6), "{} {width}", start_of(t[0]));
    assert!(close(start_of(t[1]), -width / 600.0, 1e-6), "{} {width}", start_of(t[1]));
    assert!(close(start_of(t[2]), -0.2, 1e-9), "{}", start_of(t[2]));
    let drawn = |t: &TextObject| {
        let lay = layout(FontDb::global(), t);
        assert!(!lay.overflow && lay.glyphs.len() == 4, "{} {}", lay.overflow, lay.glyphs.len());
        assert_eq!(t.plain_text(), "Wave");
        lay.glyphs.iter().map(|g| !g.outline.elements().is_empty()).collect::<Vec<_>>()
    };
    // Ending at the path's start: nothing is drawn.
    assert_eq!(drawn(t[0]), [false; 4]);
    // Centered on the path's start: the characters whose middle is past the start are drawn, the
    // last ones of the text.
    // (A hidden glyph has no advance: the advances are the ones the text takes on the path.)
    let middle = drawn(t[1]);
    let mut x = -width / 2.0;
    for (g, shown) in whole.glyphs.iter().zip(&middle) {
        assert_eq!(*shown, x + g.advance / 2.0 >= 0.0, "{x} {middle:?}");
        x += g.advance;
    }
    assert!(middle.iter().any(|d| *d) && !middle[0] && middle[3], "{middle:?}");
    // 60 before the start, more than the text's width: nothing is drawn.
    assert_eq!(drawn(t[2]), [false; 4]);
    assert_eq!(drawn(t[3]), [true; 4]);
}

/// The unit vector along a glyph's baseline.
fn baseline_dir(angle: f64) -> craft_geom::Vec2 {
    craft_geom::Vec2::new(angle.cos(), angle.sin())
}

#[test]
fn per_character_positions_rotation_and_shifts() {
    let d = open(r#"<text x="10 30 60" y="50" rotate="15 -30" dy="0 -4" font-size="12">abcd</text>"#);
    let t = only_text(&d);
    assert_eq!(t.plain_text(), "abcd");
    let origins = |t: &TextObject| layout(FontDb::global(), t).glyphs.iter().map(|g| t.xf * (g.xf * Point::ZERO)).collect::<Vec<_>>();
    let flat = open(r#"<text x="10 30 60" y="50" dy="0 -4" font-size="12">abcd</text>"#);
    let (o, expected) = (origins(t), origins(only_text(&flat)));
    assert_eq!(o.len(), expected.len());
    assert!(o.iter().zip(expected).all(|(a, b)| a.distance(b) < 0.01), "{o:?}");
    assert!(close(o[0].x, 10.0, 0.01) && close(o[1].x, 30.0, 0.01) && close(o[2].x, 60.0, 0.01), "{o:?}");
    assert!(o.iter().zip([50.0, 46.0, 46.0, 46.0]).all(|(p, y)| close(p.y, y, 0.01)), "{o:?}");
    let chars: Vec<CharStyle> = t.runs.iter().flat_map(|r| r.text.chars().map(|_| r.style.clone())).collect();
    let rot: Vec<f64> = chars.iter().map(|s| s.rotation).collect();
    assert_eq!(rot, [-15.0, 30.0, 30.0, 30.0], "the last rotate value repeats");
}

#[test]
fn rotated_pair_keeps_the_fonts_turned_placement_offset() {
    use vectorcraft_text::test_fonts::{PAIR_KERNING_FAMILY, pair_kerning_font};
    let db = FontDb::global();
    db.add_font(pair_kerning_font().unwrap());
    let load = |rotate: &str| open(&format!(r#"<text x="10" y="50" font-family="{PAIR_KERNING_FAMILY}" font-size="100" {rotate}>AV</text>"#));
    let flat_doc = load("");
    let turned_doc = load(r#"rotate="90""#);
    let flat = only_text(&flat_doc);
    let turned = only_text(&turned_doc);
    let reference = layout(db, flat);
    let actual = layout(db, turned);
    assert_eq!((reference.glyphs.len(), actual.glyphs.len()), (2, 2));
    let v = &reference.glyphs[1];
    assert!((v.xf * Point::ZERO).distance(v.xf * v.pivot) > 1.0, "the fixture must offset V");
    for (a, b) in reference.glyphs.iter().zip(&actual.glyphs) {
        assert_eq!((a.byte, a.gid), (b.byte, b.gid));
        let pen = a.xf * a.pivot;
        let offset = a.xf * Point::ZERO - pen;
        let rotated = Affine::rotate(std::f64::consts::FRAC_PI_2) * Point::new(offset.x, offset.y);
        let expected = flat.xf * (pen + rotated.to_vec2());
        let drawn = turned.xf * (b.xf * Point::ZERO);
        assert!(drawn.distance(expected) < 0.01, "{drawn:?} vs {expected:?}");
    }
}

#[test]
fn different_rotations_split_a_ligature_at_its_placed_characters() {
    use vectorcraft_text::test_fonts::{CATEGORIES_FAMILY, categories_font};
    let db = FontDb::global();
    db.add_font(categories_font().unwrap());
    let d = open(&format!(r#"<text x="10 40" y="50" rotate="0 90" font-family="{CATEGORIES_FAMILY}" font-size="24">fi</text>"#));
    let t = only_text(&d);
    let lay = layout(db, t);
    assert_eq!(lay.glyphs.iter().map(|g| (g.byte, g.len)).collect::<Vec<_>>(), [(0, 1), (1, 1)]);
    for (g, x) in lay.glyphs.iter().zip([10.0, 40.0]) {
        let drawn = t.xf * (g.xf * Point::ZERO);
        let expected = Point::new(x, 50.0);
        assert!(drawn.distance(expected) < 0.01, "{drawn:?} vs {expected:?}");
    }
}

/// The second line starts with a character turned upside down whose `dy` puts it above the first
/// line's baseline.
#[test]
fn a_line_that_starts_with_a_raised_turned_character_stays_a_line() {
    let d = open(
        r#"<text font-size="12"><tspan x="10" y="50">ab</tspan><tspan x="10" y="58" dy="-10" rotate="-180">c</tspan><tspan x="30" y="58">d</tspan></text>"#,
    );
    let t = only_text(&d);
    assert_eq!(t.plain_text(), "ab\ncd");
    let lay = layout(FontDb::global(), t);
    let pens: Vec<_> = lay.glyphs.iter().filter(|g| g.byte > 2).map(|g| t.xf * (g.xf * g.pivot)).collect();
    assert_eq!(pens.len(), 2);
    assert!(pens[0].distance(Point::new(10.0, 48.0)) < 0.02 && pens[1].distance(Point::new(30.0, 58.0)) < 0.02, "{pens:?}");
    // A turned character's baseline shift is in its `dy` too, at the start of a line or in it.
    for (first, second) in [(-9.0, 0.0), (0.0, 12.0)] {
        let d = open(&format!(
            r#"<text font-size="12"><tspan x="10" y="50" dy="{first}" rotate="-30">H</tspan><tspan x="20" y="50" dy="{second}" rotate="-30">E</tspan><tspan x="30" y="50">LLO</tspan></text>"#
        ));
        let t = only_text(&d);
        assert_eq!(t.plain_text(), "HELLO");
        let lay = layout(FontDb::global(), t);
        let pens: Vec<_> = lay.glyphs.iter().take(3).map(|g| t.xf * (g.xf * g.pivot)).collect();
        for (pen, at) in pens.iter().zip([(10.0, 50.0 + first), (20.0, 50.0 + second), (30.0, 50.0)]) {
            assert!(pen.distance(Point::new(at.0, at.1)) < 0.02, "{pens:?}");
        }
    }
    // A `dy` moves the line of a character back at the text's start or without a y.
    for (y, dy) in [(r#"y="20""#, 40), ("", 20)] {
        let d = open(&format!(
            r#"<text y="20" font-size="16" rotate="30"><tspan x="0" y="20" dy="20">ab</tspan><tspan x="0" {y} dy="{dy}">cd</tspan></text>"#
        ));
        let t = only_text(&d);
        assert_eq!(t.plain_text(), "ab\ncd");
        let lay = layout(FontDb::global(), t);
        let c = lay.glyphs.iter().find(|g| g.byte == 3).unwrap();
        assert!((t.xf * (c.xf * c.pivot)).distance(Point::new(0.0, 60.0)) < 0.02);
    }
}

#[test]
fn rotated_rtl_text_keeps_its_drawn_pens() {
    let pens = |turns: &str| {
        let d = open(&format!(r#"<text x="120" y="50" direction="rtl" font-size="18" {turns}>אבג</text>"#));
        let t = only_text(&d);
        let lay = layout(FontDb::global(), t);
        assert_eq!(lay.glyphs.len(), 3);
        assert!(lay.glyphs.iter().all(|g| g.rtl));
        lay.glyphs.iter().map(|g| t.xf * (g.xf * g.pivot)).collect::<Vec<_>>()
    };
    let flat = pens("");
    let turned = pens(r#"rotate="30 90 -20""#);
    assert!(flat.iter().zip(&turned).all(|(a, b)| a.distance(*b) < 0.01), "{flat:?} vs {turned:?}");
}

/// A soft hyphen takes no spacing: the letters beside it stay in place when the text turns.
#[test]
fn rotated_text_with_a_soft_hyphen_keeps_its_drawn_pens() {
    let pens = |turns: &str| {
        let d = open(&format!(r#"<text x="10" y="50" font-size="18" {turns}>co&#xad;operate</text>"#));
        let t = only_text(&d);
        assert_eq!(t.plain_text(), "co\u{ad}operate");
        let lay = layout(FontDb::global(), t);
        lay.glyphs.iter().filter(|g| g.byte != 2).map(|g| t.xf * (g.xf * g.pivot)).collect::<Vec<_>>()
    };
    let flat = pens("");
    let turned = pens(r#"rotate="180""#);
    assert_eq!((flat.len(), turned.len()), (9, 9));
    assert!(flat.iter().zip(&turned).all(|(a, b)| a.distance(*b) < 0.01), "{flat:?} vs {turned:?}");
}

#[test]
fn rotated_text_on_a_straight_path_keeps_its_drawn_pens() {
    let pens = |turns: &str| {
        let (d, warnings) = import_with_report(&svg(&format!(
            r##"<defs><path id="p" d="M 12 40 H 260"/></defs><text font-size="18" {turns}><textPath href="#p" startOffset="25">AVB</textPath></text>"##
        )))
        .unwrap();
        assert!(!warnings.iter().any(|w| w.contains("rotated text on this textPath")), "{warnings:?}");
        let t = only_text(&d);
        assert!(matches!(t.kind, TextKind::OnPath { .. }));
        layout(FontDb::global(), t).glyphs.iter().map(|g| t.xf * (g.xf * g.pivot)).collect::<Vec<_>>()
    };
    let flat = pens("");
    let turned = pens(r#"rotate="30 90 -20""#);
    assert_eq!((flat.len(), turned.len()), (3, 3));
    assert!(flat.iter().zip(&turned).all(|(a, b)| a.distance(*b) < 0.01), "{flat:?} vs {turned:?}");
}

#[test]
fn rotated_text_on_a_curved_path_warns_once() {
    let (doc, warnings) = import_with_report(&svg(
        r##"<defs><path id="p" d="M 12 40 Q 130 5 260 40"/></defs><text id="curved" font-size="18" rotate="30 90 -20"><textPath href="#p">AVB</textPath></text>"##,
    ))
    .unwrap();
    let t = only_text(&doc);
    assert!(matches!(t.kind, TextKind::OnPath { .. }));
    assert_eq!(t.runs.iter().map(|r| r.style.rotation).collect::<Vec<_>>(), [-30.0, -90.0, 20.0]);
    let warnings: Vec<_> = warnings.iter().filter(|w| w.contains("rotated text on this textPath")).collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("curved"), "{warnings:?}");
}

#[test]
fn equal_rotations_keep_a_ligature_and_its_drawn_pen() {
    use vectorcraft_text::test_fonts::{CATEGORIES_FAMILY, categories_font};
    let db = FontDb::global();
    db.add_font(categories_font().unwrap());
    let laid = |turns: &str| {
        let d = open(&format!(r#"<text x="10" y="50" font-family="{CATEGORIES_FAMILY}" font-size="24" {turns}>fiH</text>"#));
        let t = only_text(&d);
        let lay = layout(db, t);
        assert_eq!(lay.glyphs.iter().map(|g| (g.byte, g.len)).collect::<Vec<_>>(), [(0, 2), (2, 1)]);
        lay.glyphs.iter().map(|g| (g.gid, t.xf * (g.xf * g.pivot))).collect::<Vec<_>>()
    };
    let flat = laid("");
    let turned = laid(r#"rotate="90 90 0""#);
    for ((a_id, a), (b_id, b)) in flat.into_iter().zip(turned) {
        assert_eq!(a_id, b_id);
        assert!(a.distance(b) < 0.01, "{a:?} vs {b:?}");
    }
}

#[test]
fn per_character_positions_with_middle_anchor() {
    // SVG anchors each absolutely placed chunk on its own: `a` is centred on 50, `b` on 100.
    let d = open(r#"<text x="50 100" y="40" text-anchor="middle" font-size="20">ab</text>"#);
    let t = only_text(&d);
    let lay = layout(FontDb::global(), t);
    // Natural advance: the kerning that moves `b` onto its x is added after `a`.
    let natural = |i: usize| lay.glyphs[i].advance - t.runs[i].style.kerning.unwrap_or(0.0) / 1000.0 * t.runs[i].style.size;
    let mid = |i: usize| (t.xf * lay.glyphs[i].origin).x + natural(i) / 2.0;
    assert_eq!(t.runs.len(), 2);
    assert!(close(mid(0), 50.0, 0.05) && close(mid(1), 100.0, 0.05), "{} {}", mid(0), mid(1));
}

/// `text-anchor` aligns a line's advance, which ends after its last character's letter spacing,
/// and VectorCraft aligns a line without that tracking: the imported lines move back by their
/// share of it and stay where a reader draws them, and a centred or right-aligned tracked line
/// exported and read back stays where it was (export anchors lines the same way).
#[test]
fn anchored_letter_spaced_lines_stay_where_a_reader_draws_them() {
    let starts = |t: &TextObject| {
        let lay = layout(FontDb::global(), t);
        lay.lines.iter().map(|l| (t.xf * lay.glyphs[l.glyph_start].origin).x).collect::<Vec<_>>()
    };
    let advances = |t: &TextObject| {
        let lay = layout(FontDb::global(), t);
        lay.lines.iter().map(|l| lay.glyphs[l.glyph_start..l.glyph_end].iter().map(|g| g.advance).sum::<f64>()).collect::<Vec<_>>()
    };
    for (anchor, share) in [("middle", 0.5), ("end", 1.0)] {
        let d = open(&format!(r#"<text x="200" y="100" text-anchor="{anchor}" letter-spacing="8" font-size="40">WAVE</text>"#));
        let t = only_text(&d);
        let (start, advance) = (starts(t)[0], advances(t)[0]);
        assert!(close(start, 200.0 - share * advance, 1e-6), "{anchor}: the line starts at {start}, not {}", 200.0 - share * advance);
        let back = import(&vectorcraft_svg::export(&d, &vectorcraft_svg::ExportOptions::default())).unwrap();
        let again = starts(only_text(&back))[0];
        assert!(close(again, start, 1e-6), "{anchor}: read back, the line starts at {again}, not {start}");
    }
    // Lines anchored differently: each moves by its own share.
    let d = open(
        r#"<text y="100" font-size="20" letter-spacing="4"><tspan x="200" text-anchor="middle">Wave</tspan><tspan x="200" dy="30" text-anchor="end">Line</tspan></text>"#,
    );
    let t = only_text(&d);
    let (s, a) = (starts(t), advances(t));
    assert!(close(s[0], 200.0 - a[0] / 2.0, 1e-6) && close(s[1], 200.0 - a[1], 1e-6), "{s:?} {a:?}");
}

/// Document-space left and right edges of the advance of each laid-out line.
fn line_edges(t: &TextObject) -> Vec<(f64, f64)> {
    let lay = layout(FontDb::global(), t);
    lay.lines
        .iter()
        .map(|l| {
            let g = &lay.glyphs[l.glyph_start..l.glyph_end];
            let left = g.iter().map(|g| (t.xf * g.origin).x).fold(f64::INFINITY, f64::min);
            let right = g.iter().map(|g| (t.xf * g.origin).x + g.advance).fold(f64::NEG_INFINITY, f64::max);
            (left, right)
        })
        .collect()
}

/// SVG 2 §11.10.1.1 (https://www.w3.org/TR/SVG2/text.html#TextAnchoringProperties): with
/// `direction: rtl`, `start` puts the right side of the text at its position and `end` puts the
/// left side there; `middle` centers it either way. The direction is the effective one of the element that
/// holds the chunk's first character.
#[test]
fn rtl_point_text_start_and_end_use_directional_edges() {
    // (markup, share of the advance left of x = 200)
    for (body, share) in [
        (r#"<text x="200" y="60" direction="rtl" font-size="20">Wave</text>"#, 1.0),
        (r#"<text x="200" y="60" direction="rtl" text-anchor="start" font-size="20">Wave</text>"#, 1.0),
        (r#"<text x="200" y="60" direction="rtl" text-anchor="middle" font-size="20">Wave</text>"#, 0.5),
        (r#"<text x="200" y="60" direction="rtl" text-anchor="end" font-size="20">Wave</text>"#, 0.0),
        (r#"<g direction="rtl"><text x="200" y="60" font-size="20">Wave</text></g>"#, 1.0),
        (r#"<g direction="rtl" text-anchor="end"><text x="200" y="60" font-size="20">Wave</text></g>"#, 0.0),
        (r#"<text x="200" y="60" direction="rtl" font-size="20"><tspan direction="ltr">Wave</tspan></text>"#, 0.0),
        (r#"<text x="200" y="60" text-anchor="start" font-size="20">Wave</text>"#, 0.0),
        (r#"<text x="200" y="60" direction="ltr" text-anchor="end" font-size="20">Wave</text>"#, 1.0),
        // CSS keywords are case-insensitive.
        (r#"<text x="200" y="60" direction="RTL" font-size="20">Wave</text>"#, 1.0),
        (r#"<text x="200" y="60" style="direction: Rtl" text-anchor="end" font-size="20">Wave</text>"#, 0.0),
        // With `unicode-bidi: plaintext`, the direction of the chunk's first strong character.
        (r#"<text x="200" y="60" unicode-bidi="plaintext" font-size="20">&#x5D0;&#x5D1;&#x5D2;</text>"#, 1.0),
        (r#"<text x="200" y="60" unicode-bidi="plaintext" text-anchor="end" font-size="20">12 &#x5D0;&#x5D1;</text>"#, 0.0),
        (r#"<text x="200" y="60" direction="rtl" unicode-bidi="plaintext" font-size="20">Wave</text>"#, 0.0),
        (r#"<text x="200" y="60" direction="rtl" unicode-bidi="plaintext" text-anchor="end" font-size="20">12</text>"#, 1.0),
    ] {
        let d = open(body);
        let (left, right) = line_edges(only_text(&d))[0];
        let want = 200.0 - share * (right - left);
        assert!(close(left, want, 1e-6), "{body}: the advance spans {left}..{right}, so it does not start at {want}");
    }
}

/// On a path, right-to-left text anchored by `start` ends at `startOffset` and one anchored by
/// `end` begins there (its glyphs run from the path's start in visual order); `middle` centers it.
#[test]
fn rtl_type_on_a_path_starts_at_its_directional_edge() {
    // (anchor, direction, share of the advance before the offset)
    for (anchor, direction, share) in [("start", "rtl", 1.0), ("middle", "rtl", 0.5), ("end", "rtl", 0.0), ("start", "ltr", 0.0), ("end", "ltr", 1.0)]
    {
        let d = open(&format!(
            r##"<path id="p" d="M0 100 L400 100" fill="none"/>
            <text font-size="20" text-anchor="{anchor}" direction="{direction}"><textPath href="#p" startOffset="200">Wave</textPath></text>"##
        ));
        let t = only_text(&d);
        assert!(matches!(t.kind, TextKind::OnPath { .. }), "{:?}", t.kind);
        let lay = layout(FontDb::global(), t);
        let left = lay.glyphs.iter().map(|g| (t.xf * g.origin).x).fold(f64::INFINITY, f64::min);
        let width: f64 = lay.glyphs.iter().map(|g| g.advance).sum();
        let want = 200.0 - share * width;
        assert!(close(left, want, 0.05), "{anchor} {direction}: the text starts at {left}, not {want}");
    }
}

/// Letter-spaced right-to-left lines: a line keeps the tracking after each of its characters, and
/// its whole advance sits on its anchor as `start`, `middle` and `end` place it.
#[test]
fn rtl_letter_spaced_lines_stay_on_their_anchor() {
    for (anchor, share) in [("start", 1.0), ("middle", 0.5), ("end", 0.0)] {
        let d = open(&format!(r#"<text x="200" y="100" direction="rtl" text-anchor="{anchor}" letter-spacing="8" font-size="40">WAVE</text>"#));
        let t = only_text(&d);
        let (left, right) = line_edges(t)[0];
        let want = 200.0 - share * (right - left);
        assert!(close(left, want, 1e-6), "{anchor}: the advance spans {left}..{right}, so it does not start at {want}");
        let natural = {
            let d = open(&format!(r#"<text x="200" y="100" direction="rtl" text-anchor="{anchor}" font-size="40">WAVE</text>"#));
            let (l, r) = line_edges(only_text(&d))[0];
            r - l
        };
        assert!(close(right - left, natural + 4.0 * 8.0, 1e-6), "{anchor}: the advance {} holds the tracking of all 4 letters", right - left);
    }
    // A right-to-left line anchored by `start` beside a left-to-right `middle` line: each keeps its own anchor.
    let d = open(
        r#"<text y="100" font-size="20" letter-spacing="4"><tspan x="200" direction="rtl">Wave</tspan><tspan x="200" dy="30" text-anchor="middle">Line</tspan></text>"#,
    );
    let t = only_text(&d);
    let e = line_edges(t);
    assert_eq!(e.len(), 2, "{e:?}");
    assert!(close(e[0].1, 200.0, 1e-6), "the right-to-left line ends at 200: {e:?}");
    let lay = layout(FontDb::global(), t);
    let a: f64 = lay.glyphs[lay.lines[1].glyph_start..lay.lines[1].glyph_end].iter().map(|g| g.advance).sum();
    assert!(close(e[1].0, 200.0 - a / 2.0, 1e-6), "the middle line is centered on 200 with its tracking: {e:?}");
}

/// The spaces at a line's end are part of the advance `text-anchor` aligns, tracked or not, on
/// left-to-right and right-to-left lines and after a right-to-left character, and an exported
/// line reads back where it was.
#[test]
fn anchored_lines_that_end_in_spaces_stay_where_a_reader_draws_them() {
    // (attributes, text, share of the advance left of x = 200)
    for (attributes, text, share) in [
        (r#"text-anchor="middle" letter-spacing="8""#, "WAVE  ", 0.5),
        (r#"text-anchor="end" letter-spacing="8""#, "WAVE  ", 1.0),
        (r#"text-anchor="middle""#, "WAVE  ", 0.5),
        (r#"text-anchor="middle""#, "WAVE אב  ", 0.5),
        (r#"text-anchor="end""#, "WAVE אב  ", 1.0),
        (r#"direction="rtl""#, "WAVE  ", 1.0),
        (r#"direction="rtl" text-anchor="middle""#, "WAVE  ", 0.5),
        (r#"direction="rtl" text-anchor="middle" letter-spacing="8""#, "WAVE  ", 0.5),
        (r#"direction="rtl" text-anchor="end""#, "WAVE  ", 0.0),
    ] {
        let d = open(&format!(r#"<text x="200" y="100" xml:space="preserve" font-size="40" {attributes}>{text}</text>"#));
        let t = only_text(&d);
        assert_eq!(t.plain_text(), text, "{attributes}: the spaces are kept");
        let (left, right) = line_edges(t)[0];
        let want = 200.0 - share * (right - left);
        assert!(close(left, want, 1e-6), "{attributes} {text:?}: the advance spans {left}..{right}, so it does not start at {want}");
        // A right-to-left line with letter spacing is exported as outlines.
        if attributes.contains("rtl") && attributes.contains("letter-spacing") {
            continue;
        }
        let back = import(&vectorcraft_svg::export(&d, &vectorcraft_svg::ExportOptions::default())).unwrap();
        let (again, _) = line_edges(only_text(&back))[0];
        assert!(close(again, left, 1e-3), "{attributes}: read back, the line starts at {again}, not {left}");
    }
}

/// A space before a line's end counts on that line alone: lines that need different moves each
/// sit on their own anchor, left-to-right and right-to-left.
#[test]
fn lines_that_end_in_a_space_keep_their_anchor_beside_lines_that_do_not() {
    // (attributes of the `<text>`, share of the advance of an `end` line left of x = 200)
    for (attributes, end) in [(r#"letter-spacing="4""#, 1.0), (r#"direction="rtl""#, 0.0)] {
        let d = open(&format!(
            r#"<text y="60" font-size="20" {attributes}><tspan x="200" text-anchor="middle">Wave </tspan><tspan x="200" dy="30" text-anchor="end">Long </tspan><tspan x="200" dy="30" text-anchor="end">Line</tspan></text>"#
        ));
        let t = only_text(&d);
        assert_eq!(t.plain_text(), "Wave \nLong \nLine");
        for ((left, right), share) in line_edges(t).into_iter().zip([0.5, end, end]) {
            let want = 200.0 - share * (right - left);
            assert!(close(left, want, 1e-6), "{attributes}: the advance spans {left}..{right}, so it does not start at {want}");
        }
    }
    // A line of absolutely placed characters: every line is placed by its glyphs' edges already.
    let d = open(
        r#"<text y="40" font-size="20" direction="rtl" text-anchor="end"><tspan x="200">Wave </tspan><tspan x="50 100" dy="30">ab</tspan></text>"#,
    );
    let e = line_edges(only_text(&d));
    assert_eq!(e.len(), 2, "{e:?}");
    assert!(close(e[0].0, 200.0, 0.05) && close(e[1].0, 50.0, 0.05), "{e:?}");
    // A line separator's lines share one paragraph: the spaces of the second don't move the first.
    let d = open(r#"<text x="200" y="100" xml:space="preserve" font-size="20" direction="rtl" text-anchor="end">AB&#x2028;CD   </text>"#);
    let e = line_edges(only_text(&d));
    assert!(close(e[0].0, 200.0, 1e-6), "{e:?}");
    // The spaces before the separator are at the end of the first line, and count on it.
    for (attributes, text, share) in [
        (r#"direction="rtl" text-anchor="end""#, "AB   &#x2028;CD", 0.0),
        (r#"direction="rtl" text-anchor="middle""#, "AB   &#x2028;CD", 0.5),
        (r#"text-anchor="middle""#, "WAVE אב  &#x2028;CD", 0.5),
        (r#"text-anchor="end""#, "WAVE אב  &#x2028;CD", 1.0),
    ] {
        let d = open(&format!(r#"<text x="200" y="100" xml:space="preserve" font-size="20" {attributes}>{text}</text>"#));
        let e = line_edges(only_text(&d));
        assert_eq!(e.len(), 2, "{attributes}: {e:?}");
        let (left, right) = e[0];
        let want = 200.0 - share * (right - left);
        assert!(close(left, want, 1e-6), "{attributes}: the first line spans {left}..{right}, so it does not start at {want}");
    }
    // A line of only spaces draws nothing: it gets no indent beside lines that move alike or not at all.
    for spacing in ["", r#"letter-spacing="4""#] {
        let d = open(&format!(
            r#"<text font-size="20" text-anchor="middle" {spacing}><tspan x="200" y="40">Hello</tspan><tspan x="200" y="65"> </tspan><tspan x="200" y="90">World</tspan></text>"#
        ));
        let t = only_text(&d);
        assert_eq!(t.plain_text(), "Hello\n \nWorld");
        assert!(t.paras.is_empty(), "{spacing}: every line keeps the same paragraph style");
        let (left, right) = line_edges(t)[0];
        assert!(close((left + right) / 2.0, 200.0, 1e-6), "{spacing}: the first line spans {left}..{right}");
    }
}

/// Lines at different x keep their places on type whose transform scales it, up or down: the
/// scale goes into the type's size, and into the indents that place its lines.
#[test]
fn lines_of_scaled_type_keep_their_own_x() {
    // (scale, font size, first x, second x, dy): 20 pt lines at 200 and 260 in the document
    for (scale, size, a, b, dy) in [(2.0, 10.0, 100.0, 130.0, 15.0), (0.1, 200.0, 2000.0, 2600.0, 300.0)] {
        for (attributes, share) in [("", 0.0), (r#"text-anchor="middle""#, 0.5), (r#"direction="rtl" text-anchor="end""#, 0.0)] {
            let d = open(&format!(
                r#"<text transform="scale({scale})" y="{dy}" font-size="{size}" {attributes}><tspan x="{a}">Wave </tspan><tspan x="{b}" dy="{dy}">Line</tspan></text>"#
            ));
            let t = only_text(&d);
            assert!(!t.runs.is_empty() && t.runs.iter().all(|r| close(r.style.size, 20.0, 1e-4)), "the scale goes into the size");
            for ((left, right), x) in line_edges(t).into_iter().zip([200.0, 260.0]) {
                let want = x - share * (right - left);
                assert!(close(left, want, 1e-3), "scale({scale}) {attributes}: the advance spans {left}..{right}, so it does not start at {want}");
            }
        }
    }
}

/// Each line is a chunk anchored by the `text-anchor` and `direction` of its first character.
#[test]
fn rtl_lines_use_each_chunk_first_character_direction_and_anchor() {
    let d = open(
        r#"<text y="60" font-size="20"><tspan x="200" direction="rtl">Wave</tspan><tspan x="200" dy="30">Line</tspan><tspan x="200" dy="30" direction="rtl" text-anchor="end">Last</tspan><tspan x="200" dy="30" direction="rtl" text-anchor="middle">Mid</tspan></text>"#,
    );
    let e = line_edges(only_text(&d));
    assert_eq!(e.len(), 4, "{e:?}");
    assert!(close(e[0].1, 200.0, 1e-6), "a right-to-left start line ends at 200: {e:?}");
    assert!(close(e[1].0, 200.0, 1e-6), "a left-to-right start line starts at 200: {e:?}");
    assert!(close(e[2].0, 200.0, 1e-6), "a right-to-left end line starts at 200: {e:?}");
    assert!(close((e[3].0 + e[3].1) / 2.0, 200.0, 1e-6), "a middle line is centered on 200: {e:?}");
}

/// The Character Direction of the run holding `part`.
fn char_direction_of(t: &TextObject, part: &str) -> Option<vectorcraft_doc::ParaDirection> {
    t.runs.iter().find(|r| r.text.contains(part)).unwrap_or_else(|| panic!("no run holds {part:?}: {:?}", t.runs)).style.char_direction
}

/// SVG 1.1 §10.7.4: a `<tspan>` whose `unicode-bidi` is `embed` or `bidi-override` opens a bidi
/// embedding in its `direction`; with `normal`, its `direction` leaves the ordering alone. The
/// embedding becomes the Character Direction of its characters, and the `<text>` keeps its own
/// paragraph direction. https://www.w3.org/TR/SVG11/text.html#RelationshipWithBi-directionality
#[test]
fn a_tspan_bidi_embedding_becomes_its_character_direction() {
    use vectorcraft_doc::ParaDirection::{LeftToRight as Ltr, RightToLeft as Rtl};
    let read = |body: &str| {
        let (d, w) = import_with_report(&svg(body)).unwrap_or_else(|e| panic!("{e}"));
        (only_text(&d).clone(), w)
    };
    // (outer direction, inner direction, unicode-bidi, the inner run's Character Direction, a warning)
    for (outer, inner, bidi, want, warns) in [
        ("ltr", "rtl", "embed", Some(Rtl), false),
        ("rtl", "ltr", "embed", Some(Ltr), false),
        ("ltr", "rtl", "bidi-override", Some(Rtl), true),
        ("rtl", "ltr", "bidi-override", Some(Ltr), true),
        ("ltr", "rtl", "normal", None, false),
        ("rtl", "ltr", "normal", None, false),
        ("ltr", "rtl", "EMBED", Some(Rtl), false),
        ("ltr", "RTL", "embed", Some(Rtl), false),
        ("RTL", "ltr", "embed", Some(Ltr), false),
        ("ltr", "rtl", "sideways", None, false),
    ] {
        let (t, w) = read(&format!(
            r#"<text x="20" y="40" font-size="20" direction="{outer}">ab <tspan direction="{inner}" unicode-bidi="{bidi}">1 2</tspan> cd</text>"#
        ));
        let case = format!("{outer} text, {inner} {bidi} tspan");
        assert_eq!(t.plain_text(), "ab 1 2 cd", "{case}: the characters stay in logical order");
        assert_eq!(char_direction_of(&t, "1 2"), want, "{case}: {:?}", t.runs);
        assert_eq!(char_direction_of(&t, "ab"), None, "{case}");
        assert_eq!(t.para_at(0).direction == Some(Rtl), outer.eq_ignore_ascii_case("rtl"), "{case}: the paragraph keeps the text's direction");
        assert_eq!(w.iter().any(|w| w.contains("bidi-override") && w.contains("not supported")), warns, "{case}: {w:?}");
        if !warns {
            assert!(w.is_empty(), "{case}: {w:?}");
        }
    }
    // In left-to-right text, digits in a right-to-left embedding are drawn right to left.
    let order = |bidi: &str| {
        let (t, _) = read(&format!(r#"<text x="20" y="40" font-size="20">ab <tspan direction="rtl" unicode-bidi="{bidi}">1 2</tspan></text>"#));
        let lay = layout(FontDb::global(), &t);
        let x = |byte: usize| lay.glyphs.iter().find(|g| g.byte == byte).map(|g| g.origin.x).unwrap_or_else(|| panic!("no glyph at {byte}"));
        x(3) < x(5)
    };
    assert!(!order("embed"), "an embedding draws 2 before 1");
    assert!(order("normal"), "without one, 1 comes first");
}

/// `unicode-bidi` is not inherited: a `<tspan>` without one stays in its parent's embedding, and
/// `inherit` takes the parent's value. CSS rules and `style` set it as they set any property.
#[test]
fn unicode_bidi_is_not_inherited_and_reads_from_the_cascade() {
    use vectorcraft_doc::ParaDirection::{LeftToRight as Ltr, RightToLeft as Rtl};
    let read = |body: &str| {
        let (d, w) = import_with_report(&svg(body)).unwrap_or_else(|e| panic!("{e}"));
        (only_text(&d).clone(), w)
    };
    // An inner `<tspan>` with only a `direction` stays in the outer embedding.
    let (t, w) = read(r#"<text y="40">ab <tspan direction="rtl" unicode-bidi="embed">12 <tspan direction="ltr">34</tspan></tspan> cd</text>"#);
    assert_eq!((char_direction_of(&t, "12"), char_direction_of(&t, "34"), char_direction_of(&t, "cd")), (Some(Rtl), Some(Rtl), None), "{:?}", t.runs);
    assert!(w.is_empty(), "{w:?}");
    // `inherit` opens an embedding of its own, inside the outer one: kept one level deep, with a warning.
    let (t, w) = read(
        r#"<text y="40">ab <tspan direction="rtl" unicode-bidi="embed">12 <tspan direction="ltr" unicode-bidi="inherit">34</tspan></tspan></text>"#,
    );
    assert_eq!((char_direction_of(&t, "12"), char_direction_of(&t, "34")), (Some(Rtl), Some(Ltr)), "{:?}", t.runs);
    assert!(w.len() == 1 && w[0].contains("inside another"), "{w:?}");
    // A `unicode-bidi` on the `<text>` or a group is not passed on to the `<tspan>`.
    let (t, _) = read(r#"<g unicode-bidi="embed"><text y="40" unicode-bidi="embed">ab <tspan direction="rtl">12</tspan></text></g>"#);
    assert!(!t.runs.is_empty() && t.runs.iter().all(|r| r.style.char_direction.is_none()), "{:?}", t.runs);
    // From a CSS rule and from `style`; `direction` inherits from the `<text>`.
    for body in [
        r#"<style>.e{unicode-bidi:embed}</style><text y="40" direction="rtl">ab <tspan class="e">12</tspan></text>"#,
        r#"<text y="40" direction="rtl">ab <tspan style="unicode-bidi: embed">12</tspan></text>"#,
    ] {
        let (t, w) = read(body);
        assert_eq!(char_direction_of(&t, "12"), Some(Rtl), "{body}: {:?}", t.runs);
        assert_eq!(char_direction_of(&t, "ab"), None, "{body}: {:?}", t.runs);
        assert!(w.is_empty(), "{body}: {w:?}");
    }
    // On a path and in a link too.
    let (t, _) = read(
        r##"<defs><path id="p" d="M20 100 H380"/></defs><text><textPath href="#p">ab <tspan direction="ltr" unicode-bidi="embed">12</tspan> <a href="https://example.com/"><tspan direction="rtl" unicode-bidi="embed">34</tspan></a></textPath></text>"##,
    );
    assert!(matches!(t.kind, TextKind::OnPath { .. }));
    assert_eq!((char_direction_of(&t, "12"), char_direction_of(&t, "34")), (Some(Ltr), Some(Rtl)), "{:?}", t.runs);
}

/// The text model holds embeddings only: isolates and overrides become embeddings in their
/// `direction`, and `plaintext` one in the direction of its first strong character, each with a
/// warning once a text (CSS Writing Modes 3 §2.2,
/// https://www.w3.org/TR/css-writing-modes-3/#unicode-bidi).
#[test]
fn unicode_bidi_values_the_text_model_cannot_hold_are_reported() {
    use vectorcraft_doc::ParaDirection::{LeftToRight as Ltr, RightToLeft as Rtl};
    for (bidi, dir, text, want, says) in [
        ("isolate", "rtl", "12", Some(Rtl), "isolation is not supported"),
        ("isolate-override", "rtl", "12", Some(Rtl), "isolation and override are not supported"),
        ("plaintext", "ltr", "\u{5D0}\u{5D1}", Some(Rtl), "first strong character"),
        ("plaintext", "rtl", "12 ab", Some(Ltr), "first strong character"),
    ] {
        let body = format!(
            r#"<text id="t" y="40">ab <tspan direction="{dir}" unicode-bidi="{bidi}">{text}</tspan> <tspan direction="{dir}" unicode-bidi="{bidi}">{text}</tspan></text>"#
        );
        let (d, w) = import_with_report(&svg(&body)).unwrap_or_else(|e| panic!("{e}"));
        let t = only_text(&d);
        assert_eq!(char_direction_of(t, text), want, "{bidi}: {:?}", t.runs);
        assert!(w.len() == 1 && w[0].starts_with("text 't': ") && w[0].contains(&format!("\"{bidi}\"")) && w[0].contains(says), "{bidi}: {w:?}");
    }
    // `plaintext` looks for the first strong character among the characters imported, however far in.
    let far = format!("{}\u{5D0}\u{5D1}", "1 ".repeat(1500));
    for (body, part, want) in [
        (r#"<tspan display="none">&#x5D0;&#x5D1;</tspan>ab"#.to_string(), "ab", Ltr),
        (format!("<tspan>{far}</tspan>"), "\u{5D0}", Rtl),
        (format!("<tspan>\n</tspan>12 <tspan>{far}</tspan>"), "\u{5D0}", Rtl),
        // An isolate that opens in one text node and closes in a later one is skipped whole.
        ("&#x2067;ab<tspan>&#x2069;&#x5D0;</tspan>".to_string(), "\u{5D0}", Rtl),
        ("&#x2067;ab<tspan>cd</tspan>&#x2069;&#x5D0;".to_string(), "\u{5D0}", Rtl),
        // An isolate that opens in a nested `plaintext` element and closes after it hides the rest of that element.
        (r#"<tspan unicode-bidi="plaintext">&#x2067;ab</tspan>&#x2069;&#x5D0;"#.to_string(), "\u{5D0}", Rtl),
        (r#"<tspan unicode-bidi="plaintext">&#x2067;ab</tspan>&#x2069;&#x5D0;"#.to_string(), "ab", Ltr),
    ] {
        let (d, _) =
            import_with_report(&svg(&format!(r#"<text y="40">x <tspan direction="ltr" unicode-bidi="plaintext">{body}</tspan></text>"#))).unwrap();
        let t = only_text(&d);
        assert_eq!(char_direction_of(t, part), Some(want), "{body}: {:?}", t.runs);
    }
    // `plaintext` on the `<text>`: each paragraph runs in the direction of its first strong character.
    for (body, want) in [
        ("<text y=\"40\" unicode-bidi=\"plaintext\">12 \u{5D0}\u{5D1} cd</text>", vec![Some(Rtl)]),
        (r#"<text y="40" direction="rtl" unicode-bidi="plaintext">12 ab</text>"#, vec![Some(Ltr)]),
        (
            "<text unicode-bidi=\"plaintext\"><tspan x=\"10\" y=\"20\">ab</tspan><tspan x=\"10\" dy=\"40\">\u{5D0}\u{5D1} cd</tspan></text>",
            vec![Some(Ltr), Some(Rtl)],
        ),
        // A paragraph without a strong character runs left to right.
        (
            "<text unicode-bidi=\"plaintext\"><tspan x=\"10\" y=\"20\">\u{5D0}\u{5D1}</tspan><tspan x=\"10\" dy=\"40\">1-2</tspan></text>",
            vec![Some(Rtl), Some(Ltr)],
        ),
    ] {
        let (d, w) = import_with_report(&svg(body)).unwrap();
        let t = only_text(&d);
        let got: Vec<_> = (0..t.paragraph_styles().len()).map(|i| t.para_at(i).direction).collect();
        assert_eq!(got, want, "{body}");
        assert!(w.is_empty(), "{body}: {w:?}");
    }
    // Absolutely placed characters sit on their x in the direction of their own paragraph.
    let (d, _) = import_with_report(&svg(
        r#"<text unicode-bidi="plaintext" font-size="20"><tspan x="200" y="40">&#x5D0;&#x5D1;</tspan><tspan x="100" y="80">ab &#x5D0;&#x5D1; cd</tspan><tspan x="300">ef</tspan></text>"#,
    ))
    .unwrap();
    let t = only_text(&d);
    assert_eq!((t.para_at(0).direction, t.para_at(1).direction), (Some(Rtl), Some(Ltr)));
    let lay = layout(FontDb::global(), t);
    for (byte, x) in [(5, 100.0), (15, 300.0)] {
        let g = lay.glyphs.iter().find(|g| g.byte == byte).unwrap_or_else(|| panic!("no glyph at {byte}"));
        let left = (t.xf * g.origin).x;
        assert!(close(left, x, 0.05), "the character at {byte} starts at {left}, not {x}");
    }
    // An override on the `<text>` keeps its paragraph direction.
    let (d, w) = import_with_report(&svg(r#"<text y="40" direction="rtl" unicode-bidi="bidi-override">ab</text>"#)).unwrap();
    assert_eq!(only_text(&d).para_at(0).direction, Some(Rtl));
    assert!(w.len() == 1 && w[0].contains("override on the text"), "{w:?}");
}

/// A line starts at its own x, also when it is anchored as the line before it is and when another
/// line holds absolutely placed characters.
#[test]
fn each_line_starts_at_its_own_x() {
    let d = open(r#"<text y="40" font-size="20"><tspan x="50">Wave</tspan><tspan x="120" dy="30">Line</tspan></text>"#);
    let e = line_edges(only_text(&d));
    assert!(close(e[0].0, 50.0, 1e-6) && close(e[1].0, 120.0, 1e-6), "{e:?}");
    let d = open(r#"<text y="40" font-size="20" text-anchor="end"><tspan x="150">Wave</tspan><tspan x="100" dy="30">Line</tspan></text>"#);
    let e = line_edges(only_text(&d));
    assert!(close(e[0].1, 150.0, 1e-6) && close(e[1].1, 100.0, 1e-6), "{e:?}");
    let d = open(r#"<text y="40" font-size="20"><tspan x="50 100">ab</tspan><tspan x="200" dy="30" direction="rtl">Line</tspan></text>"#);
    let t = only_text(&d);
    let e = line_edges(t);
    assert_eq!(e.len(), 2, "{e:?}");
    assert!(close(e[0].0, 50.0, 0.05) && close(e[1].1, 200.0, 0.05), "{e:?}");
    let b = (t.xf * layout(FontDb::global(), t).glyphs[1].origin).x;
    assert!(close(b, 100.0, 0.05), "b starts at {b}");
}

/// Absolutely placed chunks are anchored on their own, each by the `text-anchor` and `direction`
/// of its first character, whatever the first chunk's anchor.
#[test]
fn absolutely_placed_chunks_use_their_own_rtl_anchor() {
    // (markup, share of each chunk's advance left of its x)
    for (body, shares) in [
        (r#"<text x="80 200" y="40" font-size="20">a<tspan direction="rtl">b</tspan></text>"#, [0.0, 1.0]),
        (r#"<text x="80 200" y="40" font-size="20">a<tspan direction="rtl" text-anchor="end">b</tspan></text>"#, [0.0, 0.0]),
        (r#"<text y="40" font-size="20"><tspan x="80">a</tspan><tspan x="200" direction="rtl">b</tspan></text>"#, [0.0, 1.0]),
        (r#"<text x="80 200" y="40" text-anchor="middle" font-size="20">a<tspan direction="rtl" text-anchor="end">b</tspan></text>"#, [0.5, 0.0]),
        (r#"<text x="80 200" y="40" text-anchor="middle" font-size="20">a<tspan direction="rtl" text-anchor="start">b</tspan></text>"#, [0.5, 1.0]),
        (r#"<text x="80 200" y="40" text-anchor="middle" font-size="20">a<tspan direction="rtl">b</tspan></text>"#, [0.5, 0.5]),
        (r#"<text x="80 200" y="40" direction="rtl" font-size="20">ab</text>"#, [1.0, 1.0]),
    ] {
        let d = open(body);
        let t = only_text(&d);
        let lay = layout(FontDb::global(), t);
        assert_eq!(lay.glyphs.len(), 2, "{body}");
        // Natural advance: the kerning that moves `b` onto its x is added after `a`.
        let style = |i: usize| t.runs.iter().flat_map(|r| r.text.chars().map(move |_| &r.style)).nth(i).unwrap();
        let natural = |i: usize| lay.glyphs[i].advance - style(i).kerning.unwrap_or(0.0) / 1000.0 * style(i).size;
        for (i, (x, share)) in [80.0, 200.0].into_iter().zip(shares).enumerate() {
            let left = (t.xf * lay.glyphs[i].origin).x;
            let want = x - share * natural(i);
            assert!(close(left, want, 0.05), "{body}: chunk {i} starts at {left}, not {want}");
        }
    }
}

/// A right-to-left chunk of several characters is anchored by its visual edges: its first
/// character is drawn at its right, so the chunk runs left from that character's right edge.
#[test]
fn absolutely_placed_rtl_chunks_of_several_characters_anchor_by_their_visual_edges() {
    // (markup, share of the right-to-left chunk's advance left of x = 200)
    for (body, share) in [
        (r#"<text x="80 200" y="40" font-size="20">a<tspan direction="rtl">אב</tspan></text>"#, 1.0),
        (r#"<text x="80 200" y="40" font-size="20">a<tspan direction="rtl" text-anchor="middle">אב</tspan></text>"#, 0.5),
        (r#"<text x="80 200" y="40" font-size="20">a<tspan direction="rtl" text-anchor="end">אב</tspan></text>"#, 0.0),
        (r#"<text x="80 200" y="40" font-size="20">a<tspan text-anchor="end">אב</tspan></text>"#, 1.0),
        // A digit is not a strong character: the text still runs left to right.
        (r#"<text x="80 200" y="40" font-size="20">1<tspan direction="rtl" text-anchor="end">אב</tspan></text>"#, 0.0),
        // The chunk starts a line, and another line holds absolutely placed characters.
        (r#"<text y="40" font-size="20"><tspan x="200" direction="rtl">אב</tspan><tspan x="50 100" dy="30">ab</tspan></text>"#, 1.0),
        (
            r#"<text y="40" font-size="20"><tspan x="200" direction="rtl" text-anchor="middle">אב</tspan><tspan x="50 100" dy="30">ab</tspan></text>"#,
            0.5,
        ),
        (
            r#"<text y="40" font-size="20"><tspan x="200" direction="rtl" text-anchor="end">אב</tspan><tspan x="50 100" dy="30">ab</tspan></text>"#,
            0.0,
        ),
    ] {
        let d = open(body);
        let t = only_text(&d);
        let lay = layout(FontDb::global(), t);
        let chunk: Vec<_> = lay.glyphs.iter().filter(|g| g.rtl).collect();
        assert_eq!(chunk.len(), 2, "{body}");
        assert!(chunk.iter().all(|g| g.advance > 1.0), "{body}: both letters have an advance");
        let left = chunk.iter().map(|g| (t.xf * g.origin).x).fold(f64::INFINITY, f64::min);
        let right = chunk.iter().map(|g| (t.xf * g.origin).x + g.advance).fold(f64::NEG_INFINITY, f64::max);
        let want = 200.0 - share * (right - left);
        assert!(close(left, want, 0.05), "{body}: the chunk spans {left}..{right}, so it does not start at {want}");
        // The first character is the right one of the two.
        let first = lay.glyphs.iter().filter(|g| g.rtl).min_by_key(|g| g.byte).map(|g| (t.xf * g.origin).x);
        assert!(first.is_some_and(|x| x > left + 1.0), "{body}: the first character starts at {first:?}, the chunk at {left}");
    }
}

/// Document-space left and right edges of the natural advance of the characters in `bytes` (the
/// manual kerning that places the next chunk left out: it is at a glyph's right when the glyph runs
/// left to right and at its left when it runs right to left).
fn chunk_edges(t: &TextObject, bytes: std::ops::Range<usize>) -> (f64, f64) {
    let lay = layout(FontDb::global(), t);
    let mut starts = vec![];
    let mut at = 0;
    for r in &t.runs {
        starts.push((at, &r.style));
        at += r.text.len();
    }
    let style = |byte: usize| starts.iter().rev().find(|(s, _)| *s <= byte).map(|(_, st)| *st).unwrap();
    let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
    for g in lay.glyphs.iter().filter(|g| bytes.contains(&g.byte)) {
        let st = style(g.byte);
        let kern = st.kerning.unwrap_or(0.0) / 1000.0 * st.size * spacing_scale(st, false);
        let x = (t.xf * g.origin).x;
        let (l, r) = if g.rtl { (x + kern, x + g.advance) } else { (x, x + g.advance - kern) };
        (left, right) = (left.min(l), right.max(r));
    }
    assert!(left.is_finite(), "no glyph in {bytes:?}");
    (left, right)
}

/// SVG 1.1 §10.4 and SVG 2 §11.10.1.1 (https://www.w3.org/TR/SVG2/text.html#TextAnchoringProperties):
/// every absolutely placed character starts a chunk anchored on its own x, also in right-to-left
/// text whose characters run right to left, on any line.
#[test]
fn absolutely_placed_right_to_left_characters_sit_on_their_own_x() {
    // (markup, share of each chunk's advance left of its x, each chunk's bytes and x)
    let two_lines = |anchor: &str| {
        format!(
            r#"<text direction="rtl" text-anchor="{anchor}" font-size="20"><tspan x="20" y="40">ab</tspan><tspan x="100 160" y="80 80">אב</tspan></text>"#
        )
    };
    type Chunks = Vec<(std::ops::Range<usize>, f64)>;
    let cases: Vec<(String, f64, Chunks)> = vec![
        (two_lines("start"), 1.0, vec![(0..2, 20.0), (3..5, 100.0), (5..7, 160.0)]),
        (two_lines("middle"), 0.5, vec![(0..2, 20.0), (3..5, 100.0), (5..7, 160.0)]),
        (two_lines("end"), 0.0, vec![(0..2, 20.0), (3..5, 100.0), (5..7, 160.0)]),
        (r#"<text x="100 160" y="80" direction="rtl" font-size="20">אב</text>"#.into(), 1.0, vec![(0..2, 100.0), (2..4, 160.0)]),
        (r#"<text x="100 160" y="80" direction="rtl" text-anchor="end" font-size="20">אב</text>"#.into(), 0.0, vec![(0..2, 100.0), (2..4, 160.0)]),
        // Three lines, the characters of the last out of order and overlapping.
        (
            r#"<text direction="rtl" font-size="20"><tspan x="300" y="40">אב</tspan><tspan x="60 120" y="80">גד</tspan><tspan x="200 90 205" y="120">הוז</tspan></text>"#.into(),
            1.0,
            vec![(0..4, 300.0), (5..7, 60.0), (7..9, 120.0), (10..12, 200.0), (12..14, 90.0), (14..16, 205.0)],
        ),
        // Left-to-right characters among right-to-left ones on the same line.
        (r#"<text x="100 160 220" y="80" direction="rtl" font-size="20">אbc</text>"#.into(), 1.0, vec![(0..2, 100.0), (2..3, 160.0), (3..4, 220.0)]),
        // Chunks of several characters.
        (
            r#"<text direction="rtl" font-size="20"><tspan x="20" y="40">ab</tspan><tspan x="100" y="80">אב</tspan><tspan x="250">גד</tspan></text>"#.into(),
            1.0,
            vec![(0..2, 20.0), (3..7, 100.0), (7..11, 250.0)],
        ),
        (
            r#"<text direction="rtl" text-anchor="middle" font-size="20"><tspan x="20" y="40">ab</tspan><tspan x="100" y="80">אב</tspan><tspan x="250">גד</tspan></text>"#.into(),
            0.5,
            vec![(0..2, 20.0), (3..7, 100.0), (7..11, 250.0)],
        ),
        // A placed character after a letter with a combining mark.
        (
            r#"<text direction="rtl" font-size="20"><tspan x="100" y="80">&#x5D0;&#x5B8;</tspan><tspan x="160">&#x5D1;</tspan></text>"#.into(),
            1.0,
            vec![(4..6, 160.0)],
        ),
        (r#"<text font-size="20"><tspan x="100" y="80">e&#x301;</tspan><tspan x="160">b</tspan></text>"#.into(), 0.0, vec![(3..4, 160.0)]),
        // Characters stretched by `lengthAdjust`, whose kerning is drawn at their scale.
        (
            r#"<text direction="rtl" font-size="20"><tspan x="20" y="40">ab</tspan><tspan x="100 160" y="80 80" textLength="12" lengthAdjust="spacingAndGlyphs">אב</tspan></text>"#.into(),
            1.0,
            vec![(0..2, 20.0), (3..5, 100.0), (5..7, 160.0)],
        ),
        // Left to right, the right-to-left characters still each start at their own x.
        (
            r#"<text direction="ltr" font-size="20"><tspan x="20" y="40">ab</tspan><tspan x="100 160" y="80 80">אב</tspan></text>"#.into(),
            0.0,
            vec![(0..2, 20.0), (3..5, 100.0), (5..7, 160.0)],
        ),
        (
            r#"<text font-size="20"><tspan x="20" y="40">ab</tspan><tspan x="100 160" y="80 80">cd</tspan></text>"#.into(),
            0.0,
            vec![(0..2, 20.0), (3..4, 100.0), (4..5, 160.0)],
        ),
    ];
    let unplaced = |w: &[String]| w.iter().any(|w| w.contains("point type objects"));
    for (body, share, chunks) in cases {
        let (d, w) = import_with_report(&svg(&body)).unwrap();
        assert!(!unplaced(&w), "{body}: {w:?}");
        let t = only_text(&d);
        if body.contains("lengthAdjust") {
            assert!(t.runs.iter().any(|r| r.style.h_scale < 99.0), "{body}: {:?}", t.runs);
        }
        for (bytes, x) in chunks {
            let (left, right) = chunk_edges(t, bytes.clone());
            let want = x - share * (right - left);
            assert!(close(left, want, 0.05), "{body}: the chunk {bytes:?} spans {left}..{right}, so it does not start at {want}");
        }
    }
}

/// The document-space edges of character `ch`, in whichever text of `d` holds it (as
/// [`chunk_edges`] measures them), and the y it is drawn at (its baseline moved by its baseline
/// shift).
fn char_edges(d: &Document, ch: char) -> (f64, f64, f64) {
    let t = texts(d).into_iter().find(|t| t.plain_text().contains(ch)).unwrap_or_else(|| panic!("no text holds {ch}"));
    let at = t.plain_text().find(ch).unwrap();
    let (left, right) = chunk_edges(t, at..at + ch.len_utf8());
    let shift = t.runs.iter().find(|r| r.text.contains(ch)).unwrap().style.baseline_shift;
    let y = layout(FontDb::global(), t).glyphs.iter().find(|g| g.byte == at).map(|g| (t.xf * g.origin).y).unwrap() - shift;
    (left, right, y)
}

/// SVG 2 › Text (https://www.w3.org/TR/SVG2/text.html): each absolute position starts a chunk,
/// and bidi reordering happens only within a chunk. A left-to-right character drawn right before a
/// right-to-left one has no kerning between them in one text object, so such a text imports as a
/// group of point type objects, each character on its own x.
#[test]
fn absolutely_placed_characters_one_object_cannot_place_import_as_a_group() {
    // (markup, the characters of its objects in order, each character with the x its right edge
    // sits on and its baseline)
    type Case = (&'static str, &'static str, Vec<(char, f64, f64)>);
    let cases: Vec<Case> = vec![
        (
            r#"<text id="t" x="100 160 220" y="80" direction="rtl" font-size="20">אbג</text>"#,
            "אbג",
            vec![('א', 100.0, 80.0), ('b', 160.0, 80.0), ('ג', 220.0, 80.0)],
        ),
        (
            r#"<text id="t" x="100 160 220 280" y="80" direction="rtl" font-size="20">אbגd</text>"#,
            "אbגd",
            vec![('א', 100.0, 80.0), ('b', 160.0, 80.0), ('ג', 220.0, 80.0), ('d', 280.0, 80.0)],
        ),
        // x values that decrease.
        (
            r#"<text id="t" x="220 160 100" y="80" direction="rtl" font-size="20">אbג</text>"#,
            "אbג",
            vec![('א', 220.0, 80.0), ('b', 160.0, 80.0), ('ג', 100.0, 80.0)],
        ),
        // On a second line, and with a baseline of its own.
        (
            r#"<text id="t" direction="rtl" font-size="20"><tspan x="40" y="40">אב</tspan><tspan x="100 160 220" y="80 80 90">גbד</tspan></text>"#,
            "אבגbד",
            vec![('א', 40.0, 40.0), ('ג', 100.0, 80.0), ('b', 160.0, 80.0), ('ד', 220.0, 90.0)],
        ),
    ];
    for (body, text, chars) in cases {
        let (d, w) = import_with_report(&svg(body)).unwrap();
        assert!(w.iter().any(|w| w.contains("point type objects in a group")), "{body}: {w:?}");
        let top = d.layers[0].children().unwrap();
        assert_eq!(top.len(), 1, "{body}: {top:?}");
        assert_eq!(top[0].name.as_deref(), Some("t"), "{body}: the group takes the element's id");
        let NodeKind::Group { children, clip: false } = &top[0].kind else { panic!("{body}: {:?}", top[0].kind) };
        assert!(children.len() > 1 && children.iter().all(|c| matches!(c.kind, NodeKind::Text(_))), "{body}: {children:?}");
        let all: String = texts(&d).iter().map(|t| t.plain_text().replace('\n', "")).collect();
        assert_eq!(all, text, "{body}: every character once, in order");
        for (ch, x, y) in chars {
            let (left, right, base) = char_edges(&d, ch);
            assert!(close(right, x, 0.05), "{body}: {ch} spans {left}..{right}, not ending at {x}");
            assert!(close(base, y, 1e-6), "{body}: {ch} sits on {base}, not {y}");
        }
    }
    // Placed characters one object can place stay one object, also when their x values decrease.
    for (body, chars) in [
        (r#"<text x="100 160 220" y="80" direction="rtl" font-size="20">אbc</text>"#, [('א', 100.0), ('b', 160.0), ('c', 220.0)]),
        (r#"<text x="220 160 100" y="80" direction="rtl" font-size="20">אבג</text>"#, [('א', 220.0), ('ב', 160.0), ('ג', 100.0)]),
    ] {
        let (d, w) = import_with_report(&svg(body)).unwrap();
        assert!(!w.iter().any(|w| w.contains("point type objects")), "{body}: {w:?}");
        only_text(&d);
        for (ch, x) in chars {
            let (left, right, _) = char_edges(&d, ch);
            assert!(close(right, x, 0.05), "{body}: {ch} spans {left}..{right}, not ending at {x}");
        }
    }
}

/// The kerning that puts an absolutely placed character on its x turns off the pair kerning of the
/// character before it, which changes the width of that character's own chunk: that chunk still
/// sits on its x.
#[test]
fn absolutely_placed_characters_sit_on_their_x_when_kerning_turns_pair_kerning_off() {
    let body = r#"<text x="100 160 220 280" y="80" direction="rtl" font-size="20">אbcd</text>"#;
    let (d, w) = import_with_report(&svg(body)).unwrap();
    assert!(!w.iter().any(|w| w.contains("point type objects")), "{body}: {w:?}");
    only_text(&d);
    for (ch, x) in [('א', 100.0), ('b', 160.0), ('c', 220.0), ('d', 280.0)] {
        let (left, right, _) = char_edges(&d, ch);
        assert!(close(right, x, 0.05), "{body}: {ch} spans {left}..{right}, not ending at {x}");
    }
}

#[test]
fn a_small_line_gap_in_tiny_type_keeps_its_leading() {
    // 0.0085 against an auto leading of 0.006 differs by less than 0.01 but is not a whole multiple of it.
    let d = open(r#"<text x="1" y="1" font-size="0.005">One<tspan x="1" dy="0.0085">Two</tspan></text>"#);
    let t = only_text(&d);
    let two = t.runs.iter().find(|r| r.text.contains("Two")).unwrap().style.leading;
    assert!(two.is_some_and(|l| close(l, 0.0085, 1e-9)), "{two:?}");
}

#[test]
fn blank_lines_in_tiny_type_keep_their_own_spacing() {
    // B sits 0.0085 below A (kept as its leading); C is three 0.006 lines below B, so the two blank
    // lines between them must be 0.006 apart, not carry B's 0.0085.
    let d = open(r#"<text x="1" y="1" font-size="0.005">A<tspan x="1" dy="0.0085">B</tspan><tspan x="1" dy="0.018">C</tspan></text>"#);
    let t = only_text(&d);
    let blank = t.runs.iter().find(|r| r.text == "\n\n").expect("a run of the two blank lines");
    assert!(blank.style.leading.is_some_and(|l| close(l, 0.006, 1e-9)), "{:?}", blank.style.leading);
}

#[test]
fn tspan_lines_dx_and_baseline_shift() {
    let d = open(
        r#"<text x="10" y="20" font-size="10">One<tspan x="10" dy="20">Two</tspan><tspan x="10" dy="12">Three</tspan>
        <tspan dx="5">four</tspan><tspan baseline-shift="super">2</tspan><tspan baseline-shift="-3">x</tspan></text>"#,
    );
    let t = only_text(&d);
    assert_eq!(t.plain_text(), "One\nTwo\nThree four2x");
    let lay = layout(FontDb::global(), t);
    let base: Vec<f64> = lay.lines.iter().map(|l| (t.xf * Point::new(0.0, l.baseline)).y).collect();
    assert!(close(base[0], 20.0, 1e-6) && close(base[1], 40.0, 1e-6) && close(base[2], 52.0, 1e-6), "{base:?}");
    let run = |s: &str| t.runs.iter().find(|r| r.text.contains(s)).unwrap().style.clone();
    assert_eq!(run("Two").leading, Some(20.0));
    assert_eq!(run("Three").leading, None, "12 pt is the auto leading of 10 pt type");
    assert!(close(run("2").baseline_shift, 4.0, 1e-9) && close(run("x").baseline_shift, -3.0, 1e-9));
    // dx on "four": the space before it gets 5 pt of kerning.
    let sp = t.runs.iter().find(|r| r.text.ends_with(' ')).unwrap();
    assert!(close(sp.style.kerning.unwrap(), 500.0, 1e-6), "{:?}", t.runs);
}

#[test]
fn weights_spacing_and_decoration() {
    let d = open(
        r#"<text y="20" font-size="10" font-weight="300" letter-spacing="1" word-spacing="2">a b<tspan font-weight="600">c</tspan><tspan font-weight="bolder">d</tspan><tspan font-weight="900" font-style="italic">e</tspan><tspan font-style="italic">f</tspan><tspan text-decoration="underline" font-weight="normal">g</tspan></text>"#,
    );
    let t = only_text(&d);
    let style = |c: char| t.runs.iter().find(|r| r.text.contains(c)).unwrap().style.clone();
    assert_eq!(style('a').font_style, "Light");
    assert_eq!(style('c').font_style, "SemiBold");
    assert_eq!(style('d').font_style, "Regular", "bolder than 300 is 400");
    assert_eq!(style('e').font_style, "Black Italic");
    assert_eq!(style('f').font_style, "Light Italic");
    assert!(style('g').underline && style('g').font_style == "Regular");
    assert!(close(style('a').tracking, 100.0, 1e-9));
    assert!(close(style(' ').kerning.unwrap(), 200.0, 1e-9), "word spacing kerns spaces");
    assert_eq!(style('a').kerning, None);
}

/// Where each glyph is drawn in the document: its pen position moved by its baseline shift.
fn drawn_at(t: &TextObject) -> Vec<Point> {
    layout(FontDb::global(), t).glyphs.iter().map(|g| t.xf * (g.xf * Point::ZERO)).collect()
}

/// The baseline of each character of the only text of `body`, from its first line's y of 100 down.
fn baselines(body: &str) -> Vec<f64> {
    drawn_at(only_text(&open(body))).iter().map(|o| o.y - 100.0).collect()
}

/// `dominant-baseline` and `alignment-baseline` say which baseline of the type is at its `y`
/// (SVG 1.1 §10.9.2, https://www.w3.org/TR/SVG11/text.html#BaselineAlignmentProperties). Type with
/// one baseline moves as a whole and keeps a baseline shift of 0.
#[test]
fn type_is_placed_by_the_baseline_it_asks_for() {
    let text = |attrs: &str| only_text(&open(&format!(r#"<text x="10" y="100" font-size="40" {attrs}>xpH</text>"#))).clone();
    let down = |attrs: &str| {
        let t = text(attrs);
        assert!(t.runs.iter().all(|r| r.style.baseline_shift == 0.0), "{attrs}: {:?}", t.runs);
        drawn_at(&t)[0].y - 100.0
    };
    let dominant = |v: &str| down(&format!(r#"dominant-baseline="{v}""#));
    let face = FontDb::global().style_face(&text("").runs[0].style).unwrap();
    let em = 40.0 / face.units_per_em();
    let x_height = face.x_height() * em;
    let (top, bottom) = (dominant("text-before-edge"), dominant("text-after-edge"));
    assert!(close(dominant("middle"), x_height / 2.0, 1e-6), "half the x-height: {} {x_height}", dominant("middle"));
    assert!(top > face.cap_height() * em && bottom < 0.0, "all of the type is below y, or above it: {top} {bottom}");
    assert!(close(dominant("central"), (top + bottom) / 2.0, 1e-6), "between the edges");
    let (hanging, mathematical) = (dominant("hanging"), dominant("mathematical"));
    assert!(top > hanging && hanging > mathematical && mathematical > 0.0, "{top} {hanging} {mathematical}");
    for (a, b) in [("text-top", top), ("text-bottom", bottom), ("ideographic", bottom), ("MIDDLE", dominant("middle"))] {
        assert!(close(dominant(a), b, 1e-6), "{a}");
    }
    for v in ["auto", "alphabetic", "nonsense", "before-edge"] {
        assert_eq!(dominant(v), 0.0, "{v}");
    }
    for (v, same) in [("middle", "middle"), ("before-edge", "text-before-edge"), ("after-edge", "text-after-edge"), ("hanging", "hanging")] {
        assert!(close(down(&format!(r#"alignment-baseline="{v}""#)), dominant(same), 1e-6), "{v}");
    }
}

/// `dominant-baseline` is inherited and `alignment-baseline` is not, and characters placed by
/// another baseline than their line's take the difference as baseline shift.
#[test]
fn a_baseline_that_changes_in_a_line_becomes_baseline_shift() {
    let at = |v: &str| baselines(&format!(r#"<text y="100" font-size="40" dominant-baseline="{v}">H</text>"#))[0];
    let (middle, hanging) = (at("middle"), at("hanging"));
    assert!(hanging > middle && middle > 1.0, "{hanging} {middle}");
    let line = |outer: &str, tspan: &str| format!(r#"<text y="100" font-size="40" {outer}>H<tspan {tspan}>x</tspan></text>"#);
    let dominant = r#"dominant-baseline="hanging""#;
    for (body, expected) in [
        (line("", r#"dominant-baseline="middle""#), [0.0, middle]),
        (line("", r#"alignment-baseline="middle""#), [0.0, middle]),
        (line(dominant, ""), [hanging, hanging]),
        (line(dominant, r#"dominant-baseline="auto""#), [hanging, hanging]),
        (line(dominant, r#"dominant-baseline="inherit""#), [hanging, hanging]),
        (line(dominant, r#"dominant-baseline="alphabetic""#), [hanging, 0.0]),
        (line(dominant, r#"alignment-baseline="middle""#), [hanging, middle]),
        (line(dominant, r#"alignment-baseline="baseline""#), [hanging, hanging]),
        (line(r#"alignment-baseline="hanging""#, ""), [hanging, 0.0]),
        (line(r#"alignment-baseline="hanging""#, r#"alignment-baseline="inherit""#), [hanging, hanging]),
        // Each size by its own metrics, and a baseline shift on top.
        (line(r#"dominant-baseline="middle""#, r#"font-size="20""#), [middle, middle / 2.0]),
        (line(r#"dominant-baseline="middle""#, r#"baseline-shift="5""#), [middle, middle - 5.0]),
        (format!("<g {dominant}>{}</g>", line("", "")), [hanging, hanging]),
        (format!("<g {dominant}>{}</g>", line(r#"dominant-baseline="auto""#, "")), [0.0, 0.0]),
        (format!(r#"<g {dominant}><g dominant-baseline="auto">{}</g></g>"#, line("", "")), [0.0, 0.0]),
        (line(r#"xmlns:x="urn:x" x:dominant-baseline="hanging" x:alignment-baseline="hanging""#, ""), [0.0, 0.0]),
        (format!(r#"<g alignment-baseline="hanging">{}</g>"#, line("", "")), [0.0, 0.0]),
        (format!("<style>text{{dominant-baseline:hanging}}</style>{}", line("", "")), [hanging, hanging]),
        // A `<use>` passes it on.
        (format!(r##"<defs>{}</defs><use href="#t" {dominant}/>"##, line(r#"id="t""#, "")), [hanging, hanging]),
    ] {
        let got = baselines(&body);
        assert!(got.len() == 2 && got.iter().zip(expected).all(|(a, b)| close(*a, b, 1e-6)), "{body}: {got:?}, not {expected:?}");
    }
}

/// Lines are found by where their characters are placed: a character on the line with another
/// baseline stays on it, and each line starts on the baseline of its own first character.
#[test]
fn lines_keep_to_their_own_baselines() {
    let at = |v: &str, size: f64| baselines(&format!(r#"<text y="100" font-size="{size}" dominant-baseline="{v}">H</text>"#))[0];
    let one = r#"<text x="10" y="100" font-size="40">H<tspan x="60" y="100" dominant-baseline="text-before-edge">x</tspan></text>"#;
    assert_eq!(only_text(&open(one)).plain_text(), "Hx");
    assert!(close(baselines(one)[1], at("text-before-edge", 40.0), 1e-6), "{:?}", baselines(one));
    let two =
        r#"<text dominant-baseline="hanging" font-size="40"><tspan x="10" y="100">H</tspan><tspan x="10" y="150" font-size="20">x</tspan></text>"#;
    let d = open(two);
    let t = only_text(&d);
    assert_eq!(t.plain_text(), "H\nx");
    assert!(t.runs.iter().all(|r| r.style.baseline_shift == 0.0), "{:?}", t.runs);
    let got = drawn_at(t);
    assert!(close(got[0].y, 100.0 + at("hanging", 40.0), 1e-6) && close(got[1].y, 150.0 + at("hanging", 20.0), 1e-6), "{got:?}");
    // The space between two lines that name their baseline themselves isn't raised off the first.
    let spaced = r#"<text font-size="40"><tspan x="10" y="100" alignment-baseline="middle">One</tspan> <tspan x="10" y="150" alignment-baseline="middle">Two</tspan></text>"#;
    let d = open(spaced);
    let t = only_text(&d);
    assert_eq!(t.plain_text(), "One \nTwo");
    assert!(t.runs.iter().all(|r| r.style.baseline_shift == 0.0), "{:?}", t.runs);
    // Smaller type beside larger type hanging from the same y: the next small line is still a line,
    // though its baseline is only a little below the large type's.
    let beside = r#"<text dominant-baseline="hanging"><tspan x="0" y="100" font-size="40">72</tspan><tspan x="60" y="100" font-size="12">beats</tspan><tspan x="60" y="126" font-size="12">per minute</tspan></text>"#;
    let d = open(beside);
    assert_eq!(only_text(&d).plain_text(), "72beats\nper minute");
    let (got, small) = (drawn_at(only_text(&d)), 100.0 + at("hanging", 12.0));
    assert!(close(got[2].y, small, 1e-6) && close(got[7].y, small + 26.0, 1e-6) && close(got[7].x, 60.0, 0.05), "{got:?}");
    // A text one object can't place is cut into several, each character still on its own baseline.
    let cut = r#"<text x="100 160 220" y="100" direction="rtl" font-size="20" dominant-baseline="hanging">א<tspan dominant-baseline="middle">b</tspan>ג</text>"#;
    let d = open(cut);
    assert!(texts(&d).len() > 1);
    for t in texts(&d) {
        for (g, o) in layout(FontDb::global(), t).glyphs.iter().zip(drawn_at(t)) {
            let expected = at(if t.plain_text()[g.byte..].starts_with('b') { "middle" } else { "hanging" }, 20.0);
            assert!(close(o.y, 100.0 + expected, 1e-6), "{:?} at {o:?}, not {expected}", t.plain_text());
        }
    }
}

/// On a path the type moves off it by the same distance, and in vertical type the baseline asked
/// for runs down the column, which is the central one otherwise.
#[test]
fn type_on_a_path_and_vertical_type_are_placed_by_the_baseline_they_ask_for() {
    let on_path = |attrs: &str| baselines(&format!(r#"<text font-size="40" {attrs}><textPath path="M10 100H300">Hx</textPath></text>"#));
    let point = |attrs: &str| baselines(&format!(r#"<text y="100" font-size="40" {attrs}>Hx</text>"#));
    for v in ["middle", "text-before-edge", "text-after-edge"] {
        let attrs = format!(r#"dominant-baseline="{v}""#);
        let (got, expected) = (on_path(&attrs), point(&attrs));
        assert!(expected[0].abs() > 1.0, "{v}: {expected:?}");
        assert!(got.len() == 2 && got.iter().zip(&expected).all(|(a, b)| close(*a, *b, 1e-6)), "{v}: {got:?} {expected:?}");
    }
    // How far left of the column's x the baseline runs: the glyphs' tops point right.
    let column = |attrs: &str, body: &str| -> Vec<f64> {
        let body = format!(r#"<text x="200" y="20" writing-mode="tb" font-size="40" {attrs}>{body}</text>"#);
        drawn_at(only_text(&open(&body))).iter().map(|o| 200.0 - o.x).collect()
    };
    let all = |v: &str| column(&format!(r#"dominant-baseline="{v}""#), "Hx");
    let same = |a: &[f64], b: &[f64]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| close(*a, *b, 1e-6));
    assert!(same(&all("central"), &column("", "Hx")), "{:?}", all("central"));
    assert!(same(&all("alphabetic"), &[0.0, 0.0]), "{:?}", all("alphabetic"));
    let middle = point(r#"dominant-baseline="middle""#);
    assert!(same(&all("middle"), &middle), "{:?} {middle:?}", all("middle"));
    let mixed = column("", r#"H<tspan dominant-baseline="middle">x</tspan>"#);
    assert!(same(&mixed, &[column("", "Hx")[0], middle[1]]), "{mixed:?}");
}

/// Type placed by another baseline opens in the same place from a file saved with it, and saving that
/// one again writes the same file.
#[test]
fn type_placed_by_another_baseline_saves_and_opens_in_place() {
    for body in [
        r#"<text x="10" y="100" font-size="40" dominant-baseline="middle">One<tspan font-size="20">two</tspan></text>"#,
        r#"<text x="10" y="100" font-size="40">One<tspan alignment-baseline="middle">two</tspan></text>"#,
    ] {
        let d = open(body);
        let save = |d: &Document| vectorcraft_svg::export(d, &vectorcraft_svg::ExportOptions::default());
        let saved = save(&d);
        let back = import(&saved).unwrap();
        let (was, is) = (drawn_at(only_text(&d)), drawn_at(only_text(&back)));
        assert!(was.iter().any(|o| o.y > 101.0), "{body}: {was:?} is off its baseline");
        assert!(was.len() == is.len() && was.iter().zip(&is).all(|(a, b)| a.distance(*b) < 0.05), "{body}: {was:?} {is:?}\n{saved}");
        assert_eq!(save(&back), saved, "{body}");
    }
}

/// Font-size keywords scale `medium` (12), `larger` and `smaller` scale the parent's size by 1.2,
/// and `bolder` and `lighter` step from the parent's weight as CSS's relative-weight table says.
#[test]
fn font_size_keywords_and_relative_weights_follow_the_parent() {
    let d = open(
        r#"<text y="20">a<tspan font-size="x-large">b</tspan><tspan font-size="10">c<tspan font-size="larger">d</tspan><tspan font-size="smaller">e</tspan></tspan><tspan font-weight="500">f<tspan font-weight="bolder">g</tspan></tspan><tspan font-weight="600">h<tspan font-weight="bolder">i</tspan></tspan><tspan font-weight="700">j<tspan font-weight="lighter">k</tspan></tspan><tspan font-weight="900">l<tspan font-weight="lighter">m</tspan></tspan></text>"#,
    );
    let t = only_text(&d);
    let style = |c: char| t.runs.iter().find(|r| r.text.contains(c)).unwrap().style.clone();
    let size = |c: char| style(c).size;
    assert!(close(size('b'), 18.0, 1e-9), "x-large is 3/2 of medium: {}", size('b'));
    assert!(close(size('d'), 12.0, 1e-9), "larger than 10: {}", size('d'));
    assert!(close(size('e'), 10.0 / 1.2, 1e-9), "smaller than 10: {}", size('e'));
    assert_eq!(style('g').font_style, "Bold", "bolder than 500 is 700");
    assert_eq!(style('i').font_style, "Black", "bolder than 600 is 900");
    assert_eq!(style('k').font_style, "Regular", "lighter than 700 is 400");
    assert_eq!(style('m').font_style, "Bold", "lighter than 900 is 700");
}

/// `font-variation-settings` becomes the characters' Variable Font settings, inherited as CSS
/// inherits it; `normal` and `initial` set none, and `unset` and a value CSS ignores leave the
/// inherited settings.
#[test]
fn font_variation_settings_become_variable_font_settings() {
    let d = open(
        r#"<text y="20" style="font-variation-settings: 'wght' 650, &quot;wdth&quot; 87.5">a<tspan>b</tspan><tspan style="font-variation-settings: normal">c</tspan><tspan style="font-variation-settings: 'weight' 650">d</tspan><tspan style="font-variation-settings: 'wght' heavy">e</tspan><tspan style="font-variation-settings: initial">f</tspan><tspan style="font-variation-settings: unset">g</tspan></text>"#,
    );
    let t = only_text(&d);
    let axes = |c: char| t.runs.iter().find(|r| r.text.contains(c)).unwrap().style.font_axes.clone().into_iter().collect::<Vec<_>>();
    let set = vec![("wdth".to_string(), 87.5), ("wght".to_string(), 650.0)];
    for c in ['a', 'b', 'd', 'e', 'g'] {
        assert_eq!(axes(c), set, "{c}");
    }
    for c in ['c', 'f'] {
        assert!(axes(c).is_empty(), "{c}: {:?}", axes(c));
    }
}

/// `font-kerning: none` turns the font's pair kerning off, `auto` and `normal` inside it turn it on
/// again, and it is inherited as CSS inherits it. As an attribute it does nothing, in browsers too:
/// it is no presentation attribute. The `kern` of `font-feature-settings` takes precedence over it.
#[test]
fn font_kerning_none_leaves_the_letters_at_their_own_widths() {
    let open_text = |body: &str| only_text(&open(body)).clone();
    let (own, kerned) = (r#"<text y="90" font-size="80" kerning="0">AVAX</text>"#, r#"<text y="90" font-size="80">AVAX</text>"#);
    let (own, kerned) = (glyph_origins(&open_text(own)), glyph_origins(&open_text(kerned)));
    assert!(own[1].x > kerned[1].x + 1.0, "the font kerns A and V: {own:?} {kerned:?}");
    let inside = |css: &str| format!(r#"<text y="90" font-size="80" style="font-kerning:none"><tspan style="{css}">AVAX</tspan></text>"#);
    for (body, expected) in [
        (r#"<text y="90" font-size="80" style="font-kerning:none">AVAX</text>"#.to_string(), &own),
        (r#"<style>g{font-kerning:NONE}</style><g><text y="90" font-size="80">AVAX</text></g>"#.to_string(), &own),
        (inside("font-kerning:unset"), &own),
        (inside("font-kerning:nonsense"), &own),
        (inside("font:80px sans-serif;font-kerning:none"), &own),
        (inside("font-kerning:auto"), &kerned),
        (inside("font-kerning:normal"), &kerned),
        (inside("font-kerning:initial"), &kerned),
        (r#"<text y="90" font-size="80" font-kerning="none">AVAX</text>"#.to_string(), &kerned),
        (r#"<text y="90" font-size="80" style="font-feature-settings:'kern' 0">AVAX</text>"#.to_string(), &own),
        (inside("font-kerning:normal;font-feature-settings:'kern' off"), &own),
        (inside("font-feature-settings:'kern'"), &kerned),
        (inside("font-feature-settings:'liga' 0"), &own),
    ] {
        let got = glyph_origins(&open_text(&body));
        assert!(got.len() == 4 && got.iter().zip(expected).all(|(a, b)| close(a.x, b.x, 1e-6)), "{body}: {got:?}, not {expected:?}");
    }
    // The `font` shorthand sets `font-kerning` back to `auto`.
    let t = open_text(&inside("font:80px sans-serif"));
    assert_eq!(t.runs[0].style.kerning, None);
}

/// A manually kerned letter saved as SVG opens with the next one where it was, and saving again
/// writes the same file.
#[test]
fn manual_kerning_saved_as_svg_opens_in_place() {
    for kerning in [-250.0, 0.0, 120.0] {
        let st = CharStyle { size: 80.0, ..CharStyle::default() };
        let mut t = TextObject::point(Point::new(10.0, 90.0), "A", CharStyle { kerning: Some(kerning), ..st.clone() });
        t.runs.push(vectorcraft_doc::TextRun { text: "VAX".into(), style: st, inline: None });
        let mut d = Document::new(400.0, 120.0);
        let (layer, node) = (d.layers[0].id, Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))));
        d.insert(Some(layer), 0, node).unwrap();
        let save = |d: &Document| vectorcraft_svg::export(d, &vectorcraft_svg::ExportOptions::default());
        let saved = save(&d);
        let back = import(&saved).unwrap();
        let (was, is) = (glyph_origins(only_text(&d)), glyph_origins(only_text(&back)));
        assert!(was.len() == is.len() && was.iter().zip(&is).all(|(a, b)| a.distance(*b) < 0.05), "{kerning}: {was:?} opened at {is:?}\n{saved}");
        let again = save(&back);
        assert_eq!(save(&import(&again).unwrap()), again, "{kerning}");
    }
}

/// `font-feature-settings` becomes the characters' OpenType settings, inherited as CSS inherits it.
/// Capital forms (`case`) are those of All Caps, which would turn other letters to capitals, so they
/// are read where an element's characters are all capitals.
#[test]
fn font_feature_settings_become_opentype_settings() {
    let d = open(
        r#"<text y="20" style="font-feature-settings: 'case', &quot;dlig&quot; 2, 'salt' 2, 'zzzz' 1">A<tspan>b</tspan><tspan style="font-feature-settings: normal">C</tspan><tspan style="font-feature-settings: 'dlig' maybe">D</tspan><tspan style="font-feature-settings: unset">E</tspan><tspan style="font-feature-settings: 'liga' 0, 'calt' off, 'fwid', 'palt'">F</tspan></text>"#,
    );
    let t = only_text(&d);
    let settings = |c: char| {
        let st = &t.runs.iter().find(|r| r.text.contains(c)).unwrap().style;
        (st.features.join(" "), st.all_caps, st.glyph_form, st.proportional_metrics)
    };
    let default = GlyphForm::Default;
    for c in ['A', 'D', 'E'] {
        assert_eq!(settings(c), ("dlig salt=2".to_string(), true, default, false), "{c}");
    }
    assert_eq!(settings('b'), ("dlig salt=2".to_string(), false, default, false));
    assert_eq!(settings('C'), (String::new(), false, default, false));
    assert_eq!(settings('F'), ("-calt -liga".to_string(), false, GlyphForm::FullWidth, true));
}

/// A declaration of font settings that CSS ignores leaves the ones it follows, on the element, in a rule
/// or in an attribute. One that a variable makes invalid counts as not set: the inherited settings
/// apply, and not those it follows.
#[test]
fn ignored_font_settings_leave_the_ones_they_follow() {
    // Longer than the values that are read.
    let long = format!("{}1", " ".repeat(5000));
    let d = open(&format!(
        r#"<style>.r {{ font-feature-settings: 'dlig'; font-variation-settings: 'wght' 300 }} .s {{ font-feature-settings: 'dlig' maybe; font-variation-settings: 'wght' }}</style>
        <text y="20" style="--bad: nope; font-feature-settings: 'liga' 0; font-variation-settings: 'wght' 650">a<tspan style="font-feature-settings: 'dlig'; font-feature-settings: 'liga' nope; font-variation-settings: 'wght' 300; font-variation-settings: 'wght' heavy">b</tspan><tspan class="r s">c</tspan><tspan class="r" style="font-feature-settings: {long}; font-variation-settings: 'wdth' 80{long}">d</tspan><tspan class="r" style="font-feature-settings: var(--bad); font-variation-settings: var(--bad)">e</tspan><tspan class="r" style="font-feature-settings: unset; font-variation-settings: inherit">f</tspan><tspan font-feature-settings="{long}" font-variation-settings="{long}">g</tspan><tspan style="font-feature-settings: 'dlig'; font-feature-settings: 'var(' -1; font-variation-settings: 'wght' 300; font-variation-settings: 'var(' heavy">h</tspan></text>"#
    ));
    let t = only_text(&d);
    for (c, features, weight) in [
        ('a', "-liga", 650.0),
        ('b', "dlig", 300.0),
        ('c', "dlig", 300.0),
        ('d', "dlig", 300.0),
        ('e', "-liga", 650.0),
        ('f', "-liga", 650.0),
        ('g', "-liga", 650.0),
        // A `var(` in quotes is no variable.
        ('h', "dlig", 300.0),
    ] {
        let st = &t.runs.iter().find(|r| r.text.contains(c)).unwrap().style;
        assert_eq!((st.features.join(" ").as_str(), st.font_axes.get("wght")), (features, Some(&weight)), "{c}");
    }
}

/// `revert-layer` in a `style` attribute leaves what the rules set, over the attribute's other
/// declarations of the property, and in a rule what the presentation attribute sets. A later or an
/// important value overrides it.
#[test]
fn revert_layer_leaves_the_settings_of_the_layer_below() {
    let d = open(
        r#"<style>.r { font-feature-settings: 'dlig'; font-size: 20px } .i { font-feature-settings: 'dlig' !important } .l { font-feature-settings: revert-layer } .m { font-feature-settings: revert-layer !important }</style>
        <text y="20" style="font-feature-settings: 'liga' 0; font-size: 30px">a<tspan class="r" style="font-feature-settings: revert-layer; font-size: revert-layer">b</tspan><tspan class="r" style="font-feature-settings: 'smcp' !important; font-feature-settings: Revert-Layer !important; font-size: 9px; font-size: revert-layer">c</tspan><tspan class="r" style="font-feature-settings: revert-layer; font-feature-settings: 'smcp'; font-size: 9px !important; font-size: revert-layer">d</tspan><tspan class="r" style="font-feature-settings: revert-layer; font-feature-settings: 'smcp' nope">e</tspan><tspan class="i r" style="font-feature-settings: revert-layer !important">f</tspan><tspan style="font-feature-settings: revert-layer">g</tspan><tspan class="r l" font-feature-settings="'smcp'">h</tspan><tspan class="r m" style="font-feature-settings: 'smcp'">i</tspan></text>"#,
    );
    let t = only_text(&d);
    for (c, features, size) in [
        ('a', "-liga", 30.0),
        ('b', "dlig", 20.0),
        ('c', "dlig", 20.0),
        ('d', "smcp", 9.0),
        ('e', "dlig", 20.0),
        ('f', "dlig", 20.0),
        ('g', "-liga", 30.0),
        ('h', "smcp", 20.0),
        ('i', "-liga", 20.0),
    ] {
        let st = &t.runs.iter().find(|r| r.text.contains(c)).unwrap().style;
        assert_eq!((st.features.join(" ").as_str(), st.size), (features, size), "{c}");
    }
}

/// A value that isn't a size, a weight or a style overrides none, and `revert-layer` before it still
/// leaves what the rules set.
#[test]
fn a_font_value_that_is_none_overrides_nothing() {
    let sheet = "text{font-family:'Source Sans 3'}.r{font-size:20px;font-weight:bold;font-style:italic}";
    for (style, size, name) in [
        ("font-size:bogus;font-weight:bogus;font-style:bogus", 20.0, "Bold Italic"),
        ("font-size:-1px;font-weight:0;font-style:12deg", 20.0, "Bold Italic"),
        ("font-size:1bogus", 20.0, "Bold Italic"),
        ("font-size:9px;font-size:revert-layer;font-size:bogus", 20.0, "Bold Italic"),
        ("font-weight:normal;font-weight:revert-layer;font-weight:bogus", 20.0, "Bold Italic"),
        ("font-style:normal;font-style:revert-layer;font-style:bogus", 20.0, "Bold Italic"),
        ("font-size:revert-layer;font-weight:revert-layer;font-size:9px;font-weight:normal", 9.0, "Italic"),
    ] {
        let d = open(&format!(r#"<style>{sheet}</style><text y="20" class="r" style="{style}">a</text>"#));
        let st = &only_text(&d).runs[0].style;
        assert_eq!((st.size, st.font_style.as_str()), (size, name), "{style}");
    }
}

/// The `font` shorthand sets the font features and variation settings back to none, with a variable
/// in it too, and settings after it are kept.
#[test]
fn the_font_shorthand_clears_inherited_font_settings() {
    let d = open(
        r#"<text y="20" style="--size: 12px; font-feature-settings: 'smcp', 'liga' 0; font-variation-settings: 'wght' 650">a<tspan style="font: 12px Inter">b</tspan><tspan style="font: var(--size) Inter">c</tspan><tspan style="font: 12px Inter; font-feature-settings: 'dlig'">d</tspan><tspan style="font-feature-settings: 'dlig'; font: 12px 'var(x'">e</tspan></text>"#,
    );
    let t = only_text(&d);
    for (c, features, axes) in [('a', "-liga smcp", 1), ('b', "", 0), ('c', "", 0), ('d', "dlig", 0), ('e', "", 0)] {
        let st = &t.runs.iter().find(|r| r.text.contains(c)).unwrap().style;
        assert_eq!((st.features.join(" ").as_str(), st.font_axes.len()), (features, axes), "{c}");
    }
}

/// A `font` shorthand that names a keyword of CSS as a family, without quotes, is ignored with all it
/// sets, as in CSS (https://www.w3.org/TR/css-fonts-4/#family-name-syntax). In quotes or with another
/// word it is a name.
#[test]
fn a_font_shorthand_with_a_keyword_for_a_family_is_ignored() {
    let open_with = |font: &str| {
        open(&format!(
            r#"<text y="20" font-size="30" style="font-feature-settings: 'dlig'; font-variation-settings: 'wght' 650"><tspan style="font: {font}">a</tspan></text>"#
        ))
    };
    for (font, ignored) in [
        ("12px inherit", true),
        ("bold 12px/1.5 Initial", true),
        ("12px Inter, unset", true),
        ("12px revert-layer, Inter", true),
        ("12px default", true),
        ("12px 'inherit'", false),
        ("12px Inherit Sans", false),
        ("12px 'One, unset, two'", false),
    ] {
        let d = open_with(font);
        let st = &only_text(&d).runs[0].style;
        let around = (st.size, st.features.join(" "), st.font_axes.len());
        let expected = if ignored { (30.0, "dlig".to_string(), 1) } else { (12.0, String::new(), 0) };
        assert_eq!(around, expected, "{font}");
    }
}

/// A value from a variable keeps the `!important` of its declaration, over another important one of the
/// element or of a rule.
#[test]
fn a_value_from_a_variable_keeps_its_importance() {
    let d = open(
        r#"<style>.off { font-feature-settings: 'dlig' !important; font-weight: 400 !important; fill: #00f !important }
        #c { font-feature-settings: var(--f) !important; font-weight: var(--w) !important; fill: var(--p) !important }</style>
        <text y="20" style="--f: 'smcp'; --w: 700; --p: #f00"><tspan style="font-feature-settings: 'dlig' !important; font-feature-settings: var(--f) !important; font-weight: 400 !important; font-weight: var(--w) !important; fill: #00f !important; fill: var(--p) !important">a</tspan><tspan class="off" style="font-feature-settings: var(--f) !important; font-weight: var(--w) !important; fill: var(--p) !important">b</tspan><tspan class="off" id="c">c</tspan><tspan class="off" style="font-feature-settings: var(--f); font-weight: var(--w); fill: var(--p)">d</tspan></text>"#,
    );
    let t = only_text(&d);
    for (c, features, weight, fill) in [
        ('a', "smcp", "Bold", (255, 0, 0)),
        ('b', "smcp", "Bold", (255, 0, 0)),
        ('c', "smcp", "Bold", (255, 0, 0)),
        // Without it, the important one of the rule stays.
        ('d', "dlig", "Regular", (0, 0, 255)),
    ] {
        let st = &t.runs.iter().find(|r| r.text.contains(c)).unwrap().style;
        assert_eq!((st.features.join(" ").as_str(), st.font_style.as_str()), (features, weight), "{c}");
        assert_eq!(st.fill, Paint::solid(vectorcraft_color::Color::rgb8(fill.0, fill.1, fill.2)), "{c}");
    }
    // An object it hides opens hidden.
    let d = open(r#"<rect width="9" height="9" style="--d: none; display: var(--d) !important"/>"#);
    assert_eq!(art(&d).iter().map(|n| n.visible).collect::<Vec<_>>(), [false]);
}

/// A `font` that is a keyword sets the size and the settings too: `initial` to the ones type starts
/// with, and the others to the ones around the element, over those that the element sets before.
#[test]
fn a_font_keyword_sets_the_size_and_the_font_settings() {
    for (font, inherits) in [
        ("initial", false),
        ("Initial", false),
        ("var(--missing, initial)", false),
        ("inherit", true),
        ("unset", true),
        ("revert", true),
        ("var(--missing, inherit)", true),
    ] {
        let d = open(&format!(
            r#"<text y="20" style="font-size: 30px; font-feature-settings: 'smcp'; font-variation-settings: 'wght' 650">a<tspan style="font-size: 20px; font-feature-settings: 'dlig'; font-variation-settings: 'wght' 300; font: {font}">b</tspan></text>"#
        ));
        let t = only_text(&d);
        let style = |c: char| &t.runs.iter().find(|r| r.text.contains(c)).unwrap().style;
        let (around, st) = (style('a'), style('b'));
        assert_eq!((around.features.join(" ").as_str(), around.font_axes.get("wght")), ("smcp", Some(&650.0)), "{font}");
        if inherits {
            assert_eq!((&st.features, &st.font_axes, st.size), (&around.features, &around.font_axes, around.size), "{font}");
        } else {
            assert!(st.features.is_empty() && st.font_axes.is_empty(), "{font}: {:?} {:?}", st.features, st.font_axes);
            assert!((st.size - 12.0).abs() < 1e-9, "{font}: {}", st.size);
        }
    }
}

/// The optical size setting of the characters of `t` that hold `c`.
fn optical_size(t: &TextObject, c: char) -> Option<f64> {
    t.runs.iter().find(|r| r.text.contains(c)).unwrap().style.font_axes.get("opsz").copied()
}

/// Type in a font with an optical size axis takes the font size as its optical size, within the axis,
/// unless `font-optical-sizing` is `none` or the variation settings hold one
/// (https://www.w3.org/TR/css-fonts-4/#font-optical-sizing-def). The font's axis runs from 6 to 144
/// and is 12 by default.
#[test]
fn type_takes_its_optical_size_from_the_font_size() {
    use vectorcraft_text::test_fonts::{OPTICAL_SIZE_FAMILY, optical_size_font};
    FontDb::global().add_font(optical_size_font().unwrap());
    let font = format!("'{OPTICAL_SIZE_FAMILY}'");
    let d = open(&format!(
        r#"<text y="20" font-family="{font}" font-size="30" style="--size: 40px; --auto: auto">a
        <tspan font-size="2">b</tspan><tspan font-size="500">c</tspan><tspan font-size="12">d</tspan>
        <tspan font-optical-sizing="none">e</tspan>
        <tspan style="font-variation-settings: 'wght' 650">f</tspan><tspan style="font-variation-settings: 'opsz' 20">g</tspan>
        <tspan font-family="No Such Font">h</tspan><tspan font-family="Source Sans 3">i</tspan>
        <tspan style="font-optical-sizing: none">j
        <tspan style="font-optical-sizing: inherit">k</tspan><tspan style="font-optical-sizing: small">l</tspan>
        <tspan style="font-variation-settings: 'opsz' 20">m</tspan><tspan style="font-optical-sizing: AUTO">n</tspan>
        <tspan style="font-optical-sizing: initial">o</tspan><tspan style="font-optical-sizing: var(--auto)">p</tspan>
        <tspan style="font-optical-sizing: var(--missing, initial)">q</tspan><tspan style="font: 40px {font}">r</tspan>
        <tspan style="font: var(--size) {font}">s</tspan><tspan style="font: initial; font-size: 50px">t</tspan>
        </tspan><tspan style="font-optical-sizing: none; font-optical-sizing: small">u</tspan>
        <tspan style="font-optical-sizing: none !important; font-optical-sizing: var(--auto) !important">v</tspan>
        <tspan style="font-variation-settings: 'opsz' 12">w</tspan>
        <tspan style="font-variation-settings: 'opsz' 12; font-optical-sizing: none">x</tspan></text>"#
    ));
    let t = only_text(&d);
    for (c, size) in [
        ('a', Some(30.0)),
        ('b', Some(6.0)),
        ('c', Some(144.0)),
        // The size the font has by default is no setting.
        ('d', None),
        // No presentation attribute.
        ('e', Some(30.0)),
        ('f', Some(30.0)),
        ('g', Some(20.0)),
        ('h', None),
        ('i', None),
        ('j', None),
        ('k', None),
        ('l', None),
        ('m', Some(20.0)),
        ('n', Some(30.0)),
        ('o', Some(30.0)),
        ('p', Some(30.0)),
        ('q', Some(30.0)),
        ('r', Some(40.0)),
        ('s', Some(40.0)),
        ('t', Some(50.0)),
        ('u', None),
        // The variable's value keeps the importance of its declaration.
        ('v', Some(30.0)),
        // The file sets the font's own size: with `none` the type draws at it without a setting.
        ('w', Some(12.0)),
        ('x', None),
    ] {
        assert_eq!(optical_size(t, c), size, "{c}");
    }
    let weight = t.runs.iter().find(|r| r.text.contains('f')).unwrap().style.font_axes.get("wght");
    assert_eq!(weight, Some(&650.0));
}

/// The font size that gives the optical size is the one in the text's user units: a transform and the
/// size of the drawing don't change it, and a `<use>` with another font size does. Saved as SVG, the
/// type opens with the same one.
#[test]
fn the_optical_size_follows_the_font_size_in_user_units() {
    use vectorcraft_text::test_fonts::{OPTICAL_SIZE_FAMILY, optical_size_font};
    FontDb::global().add_font(optical_size_font().unwrap());
    let sizes = |d: &Document| texts(d).into_iter().map(|t| optical_size(t, 'a')).collect::<Vec<_>>();
    let family = format!(r#"font-family="{OPTICAL_SIZE_FAMILY}""#);
    let scaled = open(&format!(r#"<g transform="scale(3)"><text y="20" {family} font-size="30">a</text></g>"#));
    assert_eq!(sizes(&scaled), [Some(30.0)]);
    let uses = r##"<use href="#t" font-size="20"/><use href="#t" font-size="60"/>"##;
    let used = open(&format!(r#"<defs><text id="t" y="50" {family}>a</text></defs>{uses}"#));
    assert_eq!(sizes(&used), [Some(20.0), Some(60.0)]);
    // 12 points are 16 pixels in a drawing with a physical size.
    let text = format!(r#"<text y="50" {family} font-size="12pt">a</text>"#);
    let physical = import(&format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="4in" height="3in">{text}</svg>"#)).unwrap();
    assert_eq!(sizes(&physical), [Some(16.0)]);
    let saved = vectorcraft_svg::export(&physical, &vectorcraft_svg::ExportOptions::default());
    assert!(saved.contains("&quot;opsz&quot; 16") && !saved.contains("font-optical-sizing"), "{saved}");
    assert_eq!(sizes(&import(&saved).unwrap()), [Some(16.0)]);
}

/// Flowed text takes one style, that of its first paragraph, so its capitals there aren't All Caps.
#[test]
fn flowed_text_with_capital_forms_keeps_its_letters() {
    let d = open(
        r#"<flowRoot style="font-feature-settings: 'case', 'dlig'"><flowRegion><rect width="200" height="100"/></flowRegion><flowPara>TITLE</flowPara><flowPara>body</flowPara></flowRoot>"#,
    );
    let t = only_text(&d);
    assert_eq!(t.plain_text(), "TITLE\nbody");
    assert!(t.runs.iter().map(|r| (r.style.all_caps, r.style.features.join(" "))).eq([(false, "dlig".to_string())]), "{:?}", t.runs);
}

#[test]
fn comment_markers_inside_css_strings_are_not_comments() {
    let d = open(r#"<style>text { font-family: "A/*B"; fill: red }</style><text y="10">x</text>"#);
    let t = only_text(&d);
    assert_eq!(t.first_style().fill.color().map(|c| c.to_hex()).as_deref(), Some("#ff0000"));
}

#[test]
fn css_selectors_reach_text() {
    let d = open(
        r#"<style>
        text { font-family: Inter }
        g text { fill: #ff0000 }
        #big { font-size: 30px }
        .a.b { fill: #00ff00 }
        g > text.only-child { fill: #0000ff }
        </style>
        <text id="plain" y="10">p</text>
        <g><text id="big" y="40">g</text><text class="a b" y="80">ab</text><text class="a" y="90">a</text><text class="only-child" y="100">c</text></g>"#,
    );
    let t = texts(&d);
    let fill = |i: usize| t[i].first_style().fill.color().map(|c| c.to_hex());
    assert_eq!(t[0].first_style().font_family, "Inter");
    assert_eq!(fill(0).as_deref(), Some("#000000"));
    assert_eq!(fill(1).as_deref(), Some("#ff0000"), "descendant selector");
    assert!(close(t[1].first_style().size, 30.0, 1e-9), "#id selector");
    assert_eq!(fill(2).as_deref(), Some("#00ff00"), "multiple classes");
    assert_eq!(fill(3).as_deref(), Some("#ff0000"), "one of two classes doesn't match .a.b");
    assert_eq!(fill(4).as_deref(), Some("#0000ff"), "child combinator");
}

#[test]
fn gradient_fill_resolves_in_text_space() {
    let d = open(
        r##"<defs>
          <linearGradient id="user" gradientUnits="userSpaceOnUse" x1="20" y1="0" x2="120" y2="0"><stop offset="0" stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient>
          <linearGradient id="box"><stop offset="0" stop-color="#0f0"/><stop offset="1" stop-color="#000"/></linearGradient>
          <radialGradient id="r"><stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#000"/></radialGradient>
        </defs>
        <text x="20" y="50" font-size="20" fill="url(#user)" stroke="url(#r)">Gradient<tspan fill="url(#box)">Box</tspan></text>"##,
    );
    let t = only_text(&d);
    let Paint::Gradient(g) = &t.runs[0].style.fill else { panic!("{:?}", t.runs[0].style.fill) };
    assert_eq!(g.gradient.kind, GradientKind::Linear);
    assert_eq!(g.gradient.stops[0].color.to_hex(), "#ff0000");
    // Text space has its origin at the text's x/y.
    let geom = g.geom.unwrap();
    assert!(geom.start.distance(Point::new(0.0, -50.0)) < 1e-6 && geom.end.distance(Point::new(100.0, -50.0)) < 1e-6, "{geom:?}");
    let Paint::Gradient(s) = &t.runs[0].style.stroke else { panic!("{:?}", t.runs[0].style.stroke) };
    assert_eq!(s.gradient.kind, GradientKind::Radial);
    // objectBoundingBox: the gradient spans the laid-out text.
    let Paint::Gradient(b) = &t.runs[1].style.fill else { panic!("{:?}", t.runs[1].style.fill) };
    let bounds = layout(FontDb::global(), t).bounds;
    let geom = b.geom.unwrap();
    assert!(close(geom.start.x, bounds.x0, 1e-3) && close(geom.end.x, bounds.x1, 1e-3), "{geom:?} {bounds:?}");
    assert_eq!(t.runs[1].text, "Box");
}

#[test]
fn pattern_fill_on_text_and_shapes() {
    let d = open(
        r##"<defs><pattern id="dots" width="10" height="10" patternUnits="userSpaceOnUse" x="2"><circle cx="5" cy="5" r="3" fill="red"/></pattern></defs>
        <rect width="100" height="100" fill="url(#dots)"/><text x="10" y="50" fill="url(#dots)">P</text>"##,
    );
    assert_eq!(d.patterns.len(), 1);
    let p = &d.patterns[0];
    assert_eq!(p.name, "dots");
    assert_eq!(p.tile, Rect::new(0.0, 0.0, 10.0, 10.0));
    let NodeKind::Group { clip: true, children } = &p.art[0].kind else { panic!("content is clipped to the tile") };
    assert_eq!(children.len(), 2);
    let a = art(&d);
    let Paint::Pattern { pattern, xf } = a[0].appearance.fill_paint() else { panic!() };
    assert_eq!(pattern, "dots");
    assert!(xf.translation().to_point().distance(Point::new(2.0, 0.0)) < 1e-9);
    let t = only_text(&d);
    let Paint::Pattern { pattern, xf } = &t.runs[0].style.fill else { panic!("{:?}", t.runs[0].style.fill) };
    assert_eq!(pattern, "dots");
    // In text space (origin at 10, 50) the tiles stay where they are in the document.
    assert!(xf.translation().to_point().distance(Point::new(-8.0, -50.0)) < 1e-9, "{xf:?}");
}

#[test]
fn vertical_writing_mode_runs_down_a_path() {
    let d = open(r#"<text x="100" y="20" writing-mode="tb" font-size="10">Down</text>"#);
    let t = only_text(&d);
    let TextKind::OnPath { path, start, .. } = &t.kind else { panic!("{:?}", t.kind) };
    assert_eq!(*start, 0.0);
    let b = path.bounds().unwrap();
    assert!(close(b.x0, b.x1, 1e-9) && close(b.y0, 20.0, 1e-9) && b.height() > 20.0, "{b:?}");
    let o = glyph_origins(t);
    assert_eq!(o.len(), 4, "{o:?}");
    assert!(o.windows(2).all(|w| w[1].y > w[0].y), "glyphs step down: {o:?}");
    // The em box is centred on the column.
    let lay = layout(FontDb::global(), t);
    assert!(lay.bounds.x0 < 100.0 && lay.bounds.x1 > 100.0, "{:?}", lay.bounds);
}

#[test]
fn unusable_text_path_falls_back_to_point_type_with_a_warning() {
    let (d, w) = import_with_report(&svg(r##"<text x="5" y="10"><textPath href="#missing">Lost</textPath></text>"##)).unwrap();
    let t = only_text(&d);
    assert!(matches!(t.kind, TextKind::Point));
    assert_eq!(t.plain_text(), "Lost");
    assert!(w.iter().any(|w| w.contains("textPath")), "{w:?}");
}

#[test]
fn white_space_handling() {
    let d = open("<text y=\"10\">  Hello\n   big\tworld  </text><text y=\"30\" xml:space=\"preserve\"> a  b </text>");
    let t = texts(&d);
    assert_eq!(t[0].plain_text(), "Hello big world");
    assert_eq!(t[1].plain_text(), " a  b ");
}

/// The nearest `white-space` or `xml:space` decides, and `white-space` where one element has both.
#[test]
fn css_white_space_decides_which_spaces_are_kept() {
    let d = open(concat!(
        "<style>.chart text { white-space: pre; }</style>",
        "<g class=\"chart\"><text y=\"10\">Coef    Est  SE </text></g>",
        "<text y=\"30\" style=\"white-space: pre;\">    return\n1</text>",
        "<text y=\"50\"><tspan style=\"white-space:pre-wrap\">  a  b </tspan>  c  </text>",
        "<text y=\"70\" xml:space=\"preserve\" style=\"white-space:normal\">  d  e  </text>",
        "<g xml:space=\"preserve\"><text y=\"90\">  f  g</text></g>",
        "<text y=\"110\" style=\"--spaces:pre;white-space:var(--spaces)\">  h  i</text>",
        "<g style=\"white-space:pre\"><text y=\"130\" style=\"white-space:initial\">j  k</text></g>",
        "<text y=\"150\" style=\"white-space:pre\">l  m<tspan style=\"white-space:initial\">n  o</tspan></text>",
        "<text y=\"170\">p<tspan xml:space=\"preserve\" style=\"white-space:inherit\">q  r</tspan></text>",
        "<text y=\"190\">s<tspan xml:space=\"preserve\" style=\"white-space:unset\">t  u</tspan></text>",
        "<text y=\"210\">v<tspan xml:space=\"preserve\" style=\"white-space:var(--none)\">w  x</tspan></text>",
    ));
    let found: Vec<String> = texts(&d).iter().map(|t| t.plain_text()).collect();
    assert_eq!(found, ["Coef    Est  SE ", "    return 1", "  a  b  c", "d e", "  f  g", "  h  i", "j k", "l  mn o", "pq r", "st u", "vw x"]);
}

/// A `white-space` that isn't one leaves the one it follows, in the same declarations and in those of a rule, and the
/// presentation attribute.
#[test]
fn an_invalid_white_space_overrides_none() {
    let d = open(concat!(
        "<style>.kept { white-space: pre; } .late { white-space: bogus !important; }</style>",
        "<text y=\"10\" style=\"white-space:pre;white-space:bogus\">a  b</text>",
        "<text y=\"30\" class=\"kept\" style=\"white-space:bogus\">c  d</text>",
        "<text y=\"50\" class=\"late\" style=\"white-space:PRE-wrap\">e  f</text>",
        "<text y=\"70\" white-space=\"pre\" style=\"white-space:bogus\">g  h</text>",
        // One that a variable gives is known too late for that: the element inherits.
        "<text y=\"90\" class=\"kept\" style=\"--ws:bogus;white-space:var(--ws)\">i  j</text>",
    ));
    let found: Vec<String> = texts(&d).iter().map(|t| t.plain_text()).collect();
    assert_eq!(found, ["a  b", "c  d", "e  f", "g  h", "i j"]);
}

/// The values of the longhands are values too, one of each at most.
#[test]
fn white_space_takes_the_values_of_its_longhands() {
    let read = |value: &str| {
        let d = open(&format!("<text y=\"10\" style=\"white-space:pre;white-space:{value}\">a  b</text>"));
        texts(&d)[0].plain_text()
    };
    assert_eq!(["collapse", "wrap", "nowrap collapse", "preserve-breaks"].map(read), ["a b"; 4]);
    let read = |value: &str| {
        let d = open(&format!("<text y=\"10\" style=\"white-space:normal;white-space:{value}\">a  b</text>"));
        texts(&d)[0].plain_text()
    };
    assert_eq!(["preserve", "Preserve nowrap", "wrap break-spaces"].map(read), ["a  b"; 3]);
    assert_eq!(["preserve preserve", "pre nowrap", "wrap preserve wrap"].map(read), ["a b"; 3], "these aren't values");
}

/// A comment doesn't join the words beside it, and a no-break space is part of the value, in a `style` attribute, in a
/// rule and in a variable.
#[test]
fn white_space_is_read_with_its_comments_and_no_break_spaces() {
    for (value, shown) in [
        ("pre/**/-wrap", "a b"),
        ("pre/* one *//* two */-wrap", "a b"),
        ("preserve\u{a0}", "a b"),
        ("preserve\u{a0}!important", "a b"),
        ("preserve ", "a  b"),
        ("pre-wrap/* note */", "a  b"),
        ("preserve/**/nowrap", "a  b"),
    ] {
        for (place, svg) in [
            ("style", format!("<text y=\"10\" style=\"white-space:normal;white-space:{value}\">a  b</text>")),
            ("rule", format!("<style>text {{ white-space:normal;white-space:{value} }}</style><text y=\"10\">a  b</text>")),
            ("variable", format!("<text y=\"10\" style=\"--ws:{value};white-space:var(--ws)\">a  b</text>")),
        ] {
            assert_eq!(texts(&open(&svg))[0].plain_text(), shown, "{place}: {value:?}");
        }
    }
    // A comment in a selector is no descendant combinator.
    let d = open("<style>.a/**/.b { white-space:pre }</style><text y=\"10\" class=\"a b\">a  b</text>");
    assert_eq!(texts(&d)[0].plain_text(), "a  b");
    let d = open("<style>g/**/text { white-space:pre }</style><g><text y=\"10\">a  b</text></g>");
    assert_eq!(texts(&d)[0].plain_text(), "a b");
    // Braces in a value end no `style` attribute.
    let d = open("<text y=\"10\" style=\"--c:{};white-space:normal;white-space:pre/**/-wrap\">a  b</text>");
    assert_eq!(texts(&d)[0].plain_text(), "a b");
}

/// A value from a variable overrides an `!important` one where its declaration did, and no other.
#[test]
fn a_white_space_from_a_variable_stays_important() {
    let d = open(concat!(
        "<style>text { --ws: pre; } .one { white-space: normal !important; } .two.b { white-space: var(--ws) !important; }",
        ".two { white-space: normal !important; }</style>",
        "<text y=\"10\" class=\"one\" style=\"white-space:var(--ws)!important\">a  b</text>",
        "<text y=\"30\" class=\"one\" style=\"white-space:var(--ws)\">c  d</text>",
        "<text y=\"50\" class=\"two b\">e  f</text>",
        "<text y=\"70\" style=\"white-space:normal!important;white-space:var(--ws)!important\">g  h</text>",
    ));
    let found: Vec<String> = texts(&d).iter().map(|t| t.plain_text()).collect();
    assert_eq!(found, ["a  b", "c d", "e  f", "g  h"]);
}

#[test]
fn placeholder_ids_never_clash_with_the_files() {
    let d = open(r#"<rect id="vectorcraft-text-0" width="5" height="5"/><text y="20">Safe</text>"#);
    assert_eq!(only_text(&d).plain_text(), "Safe");
    assert_eq!(art(&d)[0].name.as_deref(), Some("vectorcraft-text-0"));
}

#[test]
fn linked_text_keeps_its_url_and_stroke_style() {
    let d = open(
        r#"<rect width="5" height="5"/><a href="https://example.com/t"><text y="20" stroke="red" stroke-width="0.1em" stroke-linejoin="round" stroke-dasharray="2 1">Go</text></a>"#,
    );
    let n = art(&d).into_iter().find(|n| matches!(n.kind, NodeKind::Text(_))).unwrap();
    assert_eq!(n.url(), Some("https://example.com/t"));
    let st = only_text(&d).first_style();
    assert!(close(st.stroke_width, 1.2, 1e-9), "{}", st.stroke_width);
    assert_eq!(st.stroke_join, vectorcraft_doc::LineJoin::Round);
    assert_eq!(st.stroke_dash.as_ref().map(|d| d.pattern.clone()), Some(vec![2.0, 1.0]));
}

#[test]
fn plain_texts_among_siblings_stay_texts() {
    let d = open(
        r#"<g><rect width="5" height="5"/><text y="20">A</text><g><text y="30">B</text></g><rect y="40" width="5" height="5"/></g><g><text y="50">C</text></g>"#,
    );
    let kinds: Vec<&str> = art(&d)
        .iter()
        .map(|n| match n.kind {
            NodeKind::Text(_) => "text",
            NodeKind::Path { .. } => "path",
            NodeKind::Group { .. } => "group",
            _ => "other",
        })
        .collect();
    assert_eq!(texts(&d).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["A", "B", "C"], "{kinds:?}");
    assert_eq!(kinds.iter().filter(|k| **k == "path").count(), 2, "{kinds:?}");
}

#[test]
fn far_off_positions_stay_finite() {
    let d = open(r#"<text x="1e308 -1e308 1e308" y="1e308" dx="1e308 1e308" dy="1e308 1e308" rotate="inf 5" text-anchor="middle">abc</text>"#);
    let t = only_text(&d);
    // test-lint: allow all-unguarded an affine transform has 6 coefficients
    assert!(t.xf.as_coeffs().iter().all(|v| v.is_finite()), "{:?}", t.xf);
    for r in &t.runs {
        assert!(r.style.baseline_shift.is_finite() && r.style.kerning.is_none_or(f64::is_finite) && r.style.rotation.is_finite(), "{r:?}");
    }
}

/// Drawn bounds of the laid-out text in the document.
fn drawn(t: &TextObject) -> Rect {
    t.xf.transform_rect_bbox(layout(FontDb::global(), t).bounds)
}

/// The linear part of a transform.
fn linear(t: &TextObject) -> [f64; 4] {
    let [a, b, c, d, ..] = t.xf.as_coeffs();
    [a, b, c, d]
}

fn close4(a: [f64; 4], b: [f64; 4]) -> bool {
    // usvg's transforms are single precision.
    a.iter().zip(b).all(|(a, b)| close(*a, b, 1e-6))
}

#[test]
fn a_scale_above_text_becomes_its_size() {
    // #396: a group's or the text's own scale is the size the type shows and draws at.
    let d = open(
        r#"<text x="50" y="100" font-size="7">HHHH Hamburg</text>
        <g transform="scale(3)"><text x="16" y="60" font-size="7">HHHH Hamburg</text></g>
        <text x="50" y="400" font-size="7" transform="scale(2)">HHHH Hamburg</text>"#,
    );
    let t = texts(&d);
    let sizes: Vec<f64> = t.iter().map(|t| t.first_style().size).collect();
    assert!(close(sizes[0], 7.0, 1e-9) && close(sizes[1], 21.0, 1e-9) && close(sizes[2], 14.0, 1e-9), "{sizes:?}");
    for t in &t {
        assert!(close4(linear(t), [1.0, 0.0, 0.0, 1.0]), "{:?}", t.xf);
    }
    assert!(t[1].xf.translation().to_point().distance(Point::new(48.0, 180.0)) < 1e-9, "{:?}", t[1].xf);
    assert!(t[2].xf.translation().to_point().distance(Point::new(100.0, 800.0)) < 1e-9, "{:?}", t[2].xf);
    // Drawn as large as their sizes say.
    let h: Vec<f64> = t.iter().map(|t| drawn(t).height() / t.first_style().size).collect();
    assert!(close(h[1], h[0], 1e-6) && close(h[2], h[0], 1e-6), "{h:?}");
}

#[test]
fn a_viewbox_scale_becomes_the_size() {
    let d = import(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="306" height="396" viewBox="0 0 612 792"><text x="50" y="100" font-size="7">HH</text></svg>"#,
    )
    .unwrap();
    let t = only_text(&d);
    assert!(close(t.first_style().size, 3.5, 1e-9), "{}", t.first_style().size);
    assert!(close4(linear(t), [1.0, 0.0, 0.0, 1.0]), "{:?}", t.xf);
    assert!(t.xf.translation().to_point().distance(Point::new(25.0, 50.0)) < 1e-9, "{:?}", t.xf);
}

#[test]
fn a_rotated_scale_scales_every_length_and_keeps_the_rotation() {
    // The same text written at twice the size: the scale moves into size, leading, baseline
    // shift and the character strokes; spacing in ems stays.
    let scaled = open(
        r#"<text transform="translate(100 50) rotate(30) scale(2)" x="5" y="10" font-size="7" letter-spacing="1" word-spacing="2" stroke="red" stroke-width="0.5" stroke-dasharray="1 2">Ab <tspan baseline-shift="3">c</tspan><tspan x="5" dy="12">Two</tspan></text>"#,
    );
    let written = open(
        r#"<text transform="translate(100 50) rotate(30)" x="10" y="20" font-size="14" letter-spacing="2" word-spacing="4" stroke="red" stroke-width="1" stroke-dasharray="2 4">Ab <tspan baseline-shift="6">c</tspan><tspan x="10" dy="24">Two</tspan></text>"#,
    );
    let (s, w) = (only_text(&scaled), only_text(&written));
    assert_eq!(s.runs, w.runs);
    assert!(s.runs.iter().any(|r| r.style.leading == Some(24.0) && r.text.contains("Two")), "{:?}", s.runs);
    assert!(close(s.xf.determinant(), 1.0, 1e-6), "{:?}", s.xf);
    let r = 30f64.to_radians();
    assert!(close4(linear(s), [r.cos(), r.sin(), -r.sin(), r.cos()]), "{:?}", s.xf);
    for (a, b) in glyph_origins(s).iter().zip(glyph_origins(w)) {
        assert!(a.distance(b) < 1e-6, "{a:?} {b:?}");
    }
}

#[test]
fn a_stretch_or_skew_stays_the_transform() {
    // The scale across the baseline is the size; a stretch along it or a skew stays.
    let d = open(
        r#"<text x="10" y="20" font-size="7" transform="scale(3 1)">HH</text>
        <text x="10" y="20" font-size="7" transform="scale(1 3)">HH</text>
        <text x="10" y="20" font-size="7" transform="skewX(20)">HH</text>"#,
    );
    let t = texts(&d);
    let sizes: Vec<f64> = t.iter().map(|t| t.first_style().size).collect();
    assert!(close(sizes[0], 7.0, 1e-9) && close(sizes[1], 21.0, 1e-9) && close(sizes[2], 7.0, 1e-9), "{sizes:?}");
    assert!(close4(linear(t[0]), [3.0, 0.0, 0.0, 1.0]), "{:?}", t[0].xf);
    assert!(close4(linear(t[1]), [1.0 / 3.0, 0.0, 0.0, 1.0]), "{:?}", t[1].xf);
    assert!(close4(linear(t[2]), [1.0, 0.0, 20f64.to_radians().tan(), 1.0]), "{:?}", t[2].xf);
    // `scale(1 3)` draws three times as tall as `scale(3 1)`, a third as wide.
    let (wide, tall) = (drawn(t[0]), drawn(t[1]));
    assert!(close(tall.height(), 3.0 * wide.height(), 1e-6) && close(3.0 * tall.width(), wide.width(), 1e-6), "{wide:?} {tall:?}");
    assert!(t[1].xf.translation().to_point().distance(Point::new(10.0, 60.0)) < 1e-9, "{:?}", t[1].xf);
}

#[test]
fn type_on_a_scaled_path_takes_the_scale() {
    let d = open(
        r##"<g transform="scale(2)"><path id="p" d="M10 100 L110 100" fill="none"/>
        <text font-size="10"><textPath href="#p">Curve</textPath></text></g>"##,
    );
    let t = only_text(&d);
    assert!(close(t.first_style().size, 20.0, 1e-9), "{}", t.first_style().size);
    assert!(close(t.xf.determinant(), 1.0, 1e-6), "{:?}", t.xf);
    let TextKind::OnPath { path, .. } = &t.kind else { panic!("{:?}", t.kind) };
    let b = t.xf.transform_rect_bbox(path.bounds().unwrap());
    assert!(close(b.x0, 20.0, 1e-9) && close(b.x1, 220.0, 1e-9) && close(b.y0, 200.0, 1e-9), "{b:?}");
}

#[test]
fn folded_sizes_stay_in_the_character_panels_range() {
    // Past 1296 pt (or under 0.1 pt) the rest of the scale stays the transform.
    let d = open(
        r#"<g transform="scale(20)"><text y="10" font-size="100">Big</text></g>
        <g transform="scale(0.001)"><text y="10" font-size="7">Small</text></g>
        <text y="10" font-size="2000">Huge</text>"#,
    );
    let t = texts(&d);
    let size = |i: usize| t[i].first_style().size;
    assert!(close(size(0), 1296.0, 1e-9) && close(size(0) * linear(t[0])[0], 2000.0, 1e-9), "{:?}", t[0].xf);
    assert!(close(size(1), 0.1, 1e-9) && close(size(1) * linear(t[1])[0], 0.007, 1e-9), "{:?}", t[1].xf);
    assert!(close(size(2), 2000.0, 1e-9) && close4(linear(t[2]), [1.0, 0.0, 0.0, 1.0]), "unscaled type keeps its size");
}

#[test]
fn gradients_on_scaled_text_stay_in_place() {
    let d = open(
        r##"<defs><linearGradient id="user" gradientUnits="userSpaceOnUse" x1="20" y1="0" x2="120" y2="0"><stop offset="0" stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient></defs>
        <g transform="scale(2)"><text x="20" y="50" font-size="20" fill="url(#user)">Gradient</text></g>"##,
    );
    let t = only_text(&d);
    assert!(close(t.first_style().size, 40.0, 1e-9));
    let Paint::Gradient(g) = &t.runs[0].style.fill else { panic!("{:?}", t.runs[0].style.fill) };
    let geom = g.geom.unwrap();
    let (start, end) = (t.xf * geom.start, t.xf * geom.end);
    assert!(start.distance(Point::new(40.0, 0.0)) < 1e-6 && end.distance(Point::new(240.0, 0.0)) < 1e-6, "{start:?} {end:?}");
}

/// The start of a type-on-a-path object's path and a point a little way along it, in document
/// space.
fn path_start(t: &TextObject) -> (Point, Point) {
    use craft_geom::kurbo::{ParamCurve, PathEl};
    let TextKind::OnPath { path, .. } = &t.kind else { panic!("{:?}", t.kind) };
    let mut bp = path.to_bezpath();
    bp.apply_affine(t.xf);
    let PathEl::MoveTo(p0) = bp.elements()[0] else { panic!("{bp:?}") };
    let next = bp.segments().next().unwrap().eval(0.05);
    (p0, next)
}

#[test]
fn text_path_follows_basic_shapes_as_their_equivalent_paths() {
    let (d, w) = import_with_report(&svg(r##"<circle id="c" cx="150" cy="150" r="100"/>
        <ellipse id="e" cx="150" cy="150" rx="80" ry="40" transform="translate(10 0)"/>
        <rect id="r" x="20" y="30" width="100" height="60" rx="10"/>
        <rect id="s" x="20" y="30" width="100" height="60"/>
        <line id="l" x1="10" y1="200" x2="210" y2="200"/>
        <polyline id="pl" points="10,10 110,10 110,60"/>
        <polygon id="pg" points="10 10, 60 10, 35 50"/>
        <text font-size="10"><textPath xlink:href="#c">TEXT ON A CIRCLE</textPath></text>
        <text font-size="10"><textPath href="#e">Ellipse</textPath></text>
        <text font-size="10"><textPath href="#r">Rounded</textPath></text>
        <text font-size="10"><textPath href="#s">Square</textPath></text>
        <text font-size="10"><textPath href="#l">Line</textPath></text>
        <text font-size="10"><textPath href="#pl">Polyline</textPath></text>
        <text font-size="10"><textPath href="#pg">Polygon</textPath></text>"##))
    .unwrap();
    assert!(!w.iter().any(|w| w.contains("textPath")), "{w:?}");
    let t = texts(&d);
    assert_eq!(t.len(), 7);
    assert!(t.iter().all(|t| matches!(t.kind, TextKind::OnPath { .. })), "{:?}", t.iter().map(|t| &t.kind).collect::<Vec<_>>());
    let near = |a: Point, b: Point| (a - b).hypot() < 1e-6;
    // Circle: starts at 3 o'clock and runs clockwise (down first, y pointing down), around the circle.
    let (p0, next) = path_start(t[0]);
    assert!(near(p0, Point::new(250.0, 150.0)) && next.y > p0.y && next.x < p0.x, "{p0:?} {next:?}");
    let TextKind::OnPath { path, .. } = &t[0].kind else { panic!("not on a path") };
    let b = t[0].xf.transform_rect_bbox(path.bounds().unwrap());
    assert!(close(b.x0, 50.0, 1e-6) && close(b.y0, 50.0, 1e-6) && close(b.x1, 250.0, 1e-6) && close(b.y1, 250.0, 1e-6), "{b:?}");
    assert!(path.is_closed());
    // Ellipse, with the shape's own transform.
    let (p0, next) = path_start(t[1]);
    assert!(near(p0, Point::new(240.0, 150.0)) && next.y > p0.y, "{p0:?} {next:?}");
    // Rounded rect: after the top-left corner, along the top edge to the right.
    let (p0, next) = path_start(t[2]);
    assert!(near(p0, Point::new(30.0, 30.0)) && next.x > p0.x && close(next.y, 30.0, 1e-9), "{p0:?} {next:?}");
    let (p0, next) = path_start(t[3]);
    assert!(near(p0, Point::new(20.0, 30.0)) && next.x > p0.x, "{p0:?} {next:?}");
    // Line, polyline and polygon follow their points.
    assert!(near(path_start(t[4]).0, Point::new(10.0, 200.0)));
    assert!(near(path_start(t[5]).0, Point::new(10.0, 10.0)));
    let TextKind::OnPath { path, .. } = &t[6].kind else { panic!("not on a path") };
    assert!(path.is_closed() && near(path_start(t[6]).0, Point::new(10.0, 10.0)));
    assert_eq!(t[0].plain_text(), "TEXT ON A CIRCLE");
}

/// A shape that type follows is measured where it stands, in the viewport and the font size there, also where a
/// `<use>` shows the type somewhere else.
#[test]
fn text_path_follows_a_shape_measured_where_it_stands() {
    let d = open(
        r##"<svg width="100" height="80" overflow="visible"><line id="l" font-size="20" x1="1em" y1="50%" x2="90%" y2="50%"/>
        <text id="t" font-size="10"><textPath href="#l">HI</textPath></text></svg>
        <use href="#t" y="100"/><use href="#t" y="200" fill="red"/>"##,
    );
    let t = texts(&d);
    assert_eq!(t.len(), 3, "{t:?}");
    for (t, y) in t.into_iter().zip([40.0, 140.0, 240.0]) {
        let TextKind::OnPath { path, .. } = &t.kind else { panic!("{:?}", t.kind) };
        let b = t.xf.transform_rect_bbox(path.bounds().unwrap());
        assert!(close(b.x0, 20.0, 1e-6) && close(b.x1, 90.0, 1e-6) && close(b.y0, y, 1e-6) && close(b.y1, y, 1e-6), "{b:?} at {y}");
    }
}

#[test]
fn text_path_to_an_empty_shape_still_falls_back_to_point_type() {
    let (d, w) =
        import_with_report(&svg(r##"<circle id="c" cx="5" cy="5" r="0"/><text x="5" y="10"><textPath href="#c">Zero</textPath></text>"##)).unwrap();
    assert!(matches!(only_text(&d).kind, TextKind::Point));
    assert!(w.iter().any(|w| w.contains("textPath")), "{w:?}");
}

/// #1557: the `font` shorthand sets the type's size, weight and style.
#[test]
fn the_font_shorthand_styles_type() {
    let d = open(r#"<text x="10" y="40" style="font: italic bold 30px sans-serif">Deco</text>"#);
    let t = only_text(&d);
    let st = &t.runs[0].style;
    assert!(close(st.size * t.xf.determinant().abs().sqrt(), 30.0, 1e-6), "{}", st.size);
    let style = st.font_style.to_ascii_lowercase();
    assert!(style.contains("bold") && style.contains("italic"), "{style}");
}

/// Inkscape's flowed text (`<flowRoot>`) becomes area type in its region's rectangle, a paragraph
/// per `<flowPara>`; another kind of region is left out with a warning, not silently.
#[test]
fn flowed_text_becomes_area_type() {
    let (d, w) = import_with_report(&svg(
        r#"<flowRoot style="font-size:16px;font-family:sans-serif"><flowRegion><rect x="20" y="30" width="100" height="160"/></flowRegion><flowPara>This is   flowed text</flowPara><flowPara>Second <flowSpan>one</flowSpan></flowPara></flowRoot>
        <flowRoot><flowRegion><path d="M0 0 L10 0 L5 10 Z"/></flowRegion><flowPara>Lost</flowPara></flowRoot>"#,
    ))
    .unwrap();
    let t = only_text(&d);
    assert_eq!(t.plain_text(), "This is flowed text\nSecond one");
    let TextKind::Area { frame } = &t.kind else { panic!("{:?}", t.kind) };
    let b = t.xf.transform_rect_bbox(frame.bounds().unwrap());
    assert!(close(b.x0, 20.0, 1e-6) && close(b.y0, 30.0, 1e-6) && close(b.x1, 120.0, 1e-6) && close(b.y1, 190.0, 1e-6), "{b:?}");
    assert!(close(t.runs[0].style.size * t.xf.determinant().abs().sqrt(), 16.0, 1e-6));
    assert!(w.iter().any(|w| w.contains("flowRoot")), "{w:?}");
}

/// The rectangle of flowed text is measured in the viewport and the font size around it.
#[test]
fn the_frame_of_flowed_text_is_measured_where_it_stands() {
    let d = open(
        r#"<svg x="5" width="200" height="100" overflow="visible"><flowRoot font-size="10"><flowRegion>
        <rect x="1em" y="20%" width="50%" height="50%"/></flowRegion><flowPara>Note</flowPara></flowRoot></svg>"#,
    );
    let t = only_text(&d);
    let TextKind::Area { frame } = &t.kind else { panic!("{:?}", t.kind) };
    let b = t.xf.transform_rect_bbox(frame.bounds().unwrap());
    assert!(close(b.x0, 15.0, 1e-6) && close(b.y0, 20.0, 1e-6) && close(b.x1, 115.0, 1e-6) && close(b.y1, 70.0, 1e-6), "{b:?}");
}

/// Flowed text keeps the language of each paragraph and span, with white space collapsed across
/// them, and stays one run where they share a language.
#[test]
fn flowed_text_keeps_its_languages() {
    let flow = |paras: &str| {
        let d = open(&format!(r#"<flowRoot lang="nl"><flowRegion><rect width="200" height="160"/></flowRegion>{paras}</flowRoot>"#));
        let t = only_text(&d);
        t.runs.iter().map(|r| (r.text.clone(), r.style.language.clone())).collect::<Vec<_>>()
    };
    let run = |text: &str, language: Option<&str>| (text.to_string(), language.map(str::to_string));
    assert_eq!(
        flow(
            r#"<flowPara/><flowPara xml:lang="de">  Grün <flowSpan xml:lang="fr"> bleu </flowSpan> rot </flowPara><flowPara> geel  </flowPara><flowPara lang="">x</flowPara>"#
        ),
        [run("\nGrün ", Some("de")), run("bleu ", Some("fr")), run("rot\n", Some("de")), run("geel\n", Some("nl")), run("x", None)]
    );
    assert_eq!(flow("<flowPara>een <flowSpan>twee</flowSpan></flowPara><flowPara>drie</flowPara>"), [run("een twee\ndrie", Some("nl"))]);
    // A space between two spans has the language of the first white space there, and white space at
    // either end of a paragraph goes.
    let space = r#"<flowSpan xml:lang="fr"> </flowSpan>"#;
    assert_eq!(flow(&format!("<flowPara>a{space}b</flowPara>")), [run("a", Some("nl")), run(" ", Some("fr")), run("b", Some("nl"))]);
    assert_eq!(flow(&format!("<flowPara>a{space} b</flowPara>")), [run("a", Some("nl")), run(" ", Some("fr")), run("b", Some("nl"))]);
    assert_eq!(flow(&format!("<flowPara>a {space}b</flowPara>")), [run("a b", Some("nl"))]);
    assert_eq!(flow(&format!("<flowPara>{space}a{space}</flowPara><flowPara>{space}b</flowPara>")), [run("a\nb", Some("nl"))]);
}

/// Flowed text that can't be read is left out with a warning each, and never stops the import: no
/// region, a region too large for numbers, a flowRoot inside a flowRoot (read once, as the outer one).
#[test]
fn flowed_text_that_cannot_be_read_is_reported() {
    let (d, w) = import_with_report(&svg(
        r#"<flowRoot id="none"><flowPara>No region</flowPara></flowRoot>
        <flowRoot id="huge"><flowRegion><rect width="1e999" height="10"/></flowRegion><flowPara>Huge</flowPara></flowRoot>
        <flowRoot id="far"><flowRegion><rect x="1e308" width="1e308" height="10" transform="scale(1e308)"/></flowRegion><flowPara>Far</flowPara></flowRoot>
        <flowRoot id="outer"><flowRegion><rect width="50" height="50"/></flowRegion><flowPara>Outer</flowPara><flowRoot><flowRegion><rect width="5" height="5"/></flowRegion><flowPara>inner</flowPara></flowRoot></flowRoot>"#,
    ))
    .unwrap();
    assert_eq!(only_text(&d).plain_text(), "Outer\ninner");
    for id in ["none", "huge", "far"] {
        assert!(w.iter().any(|w| w.contains(id) && w.contains("flowRoot")), "{id}: {w:?}");
    }
}

/// Total advance of a single-line text.
fn advance(t: &TextObject) -> f64 {
    layout(FontDb::global(), t).glyphs.iter().map(|g| g.advance).sum()
}

/// SVG 1.1 §10.9.1: `textLength` fits the characters to that advance, by spacing them out
/// (`lengthAdjust="spacing"`, the default) or by stretching them (`spacingAndGlyphs`).
/// https://www.w3.org/TR/SVG11/text.html#TextElementTextLengthAttribute
#[test]
fn text_length_fits_the_advance() {
    let natural = advance(only_text(&open(r#"<text x="20" y="100" font-size="20">Hello World</text>"#)));
    for adjust in ["spacingAndGlyphs", "spacing"] {
        for want in [50.0, 150.0, 300.0] {
            let (d, w) = import_with_report(&svg(&format!(
                r#"<text x="20" y="100" font-size="20" textLength="{want}" lengthAdjust="{adjust}">Hello World</text>"#
            )))
            .unwrap();
            assert!(w.is_empty(), "{w:?}");
            let t = only_text(&d);
            assert_eq!(t.plain_text(), "Hello World");
            let got = advance(t);
            assert!(close(got, want, 0.05), "{adjust} {want}: {got} (natural {natural})");
            let scaled = t.runs.iter().all(|r| close(r.style.h_scale, 100.0 * want / natural, 0.5));
            assert_eq!(scaled, adjust == "spacingAndGlyphs", "{adjust} {want}: {:?}", t.runs);
        }
    }
    // On a tspan, only its characters are fitted; units and percentages of the viewport resolve.
    let t = open(r#"<text x="20" y="100" font-size="20">Hi <tspan textLength="25%">there</tspan>!</text>"#);
    let t = only_text(&t);
    let lay = layout(FontDb::global(), t);
    let span: f64 = lay.glyphs.iter().filter(|g| (3..8).contains(&g.byte)).map(|g| g.advance).sum();
    assert!(close(span, 100.0, 0.05), "{span}");
    // The viewport of a nested `<svg>`, where the text is in one.
    let t = open(r#"<svg width="300" height="100" overflow="visible"><text x="20" y="80" font-size="20" textLength="50%">Hello World</text></svg>"#);
    let got = advance(only_text(&t));
    assert!(close(got, 150.0, 0.05), "{got}");
    // A negative length is ignored.
    let t = open(r#"<text x="20" y="100" font-size="20" textLength="-5">Hello World</text>"#);
    assert!(close(advance(only_text(&t)), natural, 1e-6));
}
