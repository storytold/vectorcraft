//! SVG import passes over a color it can't read, as CSS does: the element keeps the color it has
//! without it, and a warning names one that has no other (#14048).

use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, Node, NodeKind};
use vectorcraft_effects::RasterFx;
use vectorcraft_svg::{base64_encode, import_with_report, svg_filters};

fn svg(body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200" viewBox="0 0 200 200">{body}</svg>"#)
}

fn open(body: &str) -> (Document, Vec<String>) {
    import_with_report(&svg(body)).unwrap()
}

/// The object of `doc` named `name`.
fn named<'a>(doc: &'a Document, name: &str) -> &'a Node {
    let mut found = None;
    doc.walk(|n| {
        if n.name.as_deref() == Some(name) {
            found = Some(n);
        }
    });
    found.unwrap_or_else(|| panic!("no object {name}"))
}

fn rgb(r: u8, g: u8, b: u8) -> Paint {
    Paint::solid(Color::rgb8(r, g, b))
}

fn fill(doc: &Document, name: &str) -> Paint {
    named(doc, name).appearance.fill_paint()
}

/// The fills of the characters of the only type object.
fn type_fills(doc: &Document) -> Vec<Paint> {
    let mut fills = vec![];
    doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            fills.extend(t.runs.iter().map(|r| r.style.fill.clone()));
        }
    });
    fills
}

#[test]
fn a_display_p3_color_leaves_the_color_before_it() {
    let (doc, warnings) = open(
        r##"<path id="square" d="M10 10h80v80h-80z" fill="#FF0000" style="fill:#FF0000;fill:color(display-p3 1 0 0);fill-opacity:1"/>
        <path id="outline" d="M20 120h60v60h-60z" fill="none" stroke="#00AA00" stroke-width="10" style="stroke:#00AA00;stroke:color(display-p3 0 .6 0)"/>"##,
    );
    assert_eq!(fill(&doc, "square"), rgb(255, 0, 0));
    assert_eq!(named(&doc, "outline").appearance.stroke_paint(), rgb(0, 170, 0));
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn srgb_colors_with_a_slash_or_a_percentage_alpha_are_read() {
    let (doc, warnings) = open(
        r##"<path id="hsl" d="M0 0h9v9z" fill="hsl(240 100% 50% / 50%)"/>
        <path id="slash" d="M0 0h9v9z" fill="rgb(255 0 0 / 0.5)"/>
        <path id="comma" d="M0 0h9v9z" style="fill:rgba(255,0,0,50%)"/>
        <path id="hwb" d="M0 0h9v9z" fill="hwb(120 0% 0% / 50%)"/>"##,
    );
    for (name, paint) in [("hsl", rgb(0, 0, 255)), ("slash", rgb(255, 0, 0)), ("comma", rgb(255, 0, 0)), ("hwb", rgb(0, 255, 0))] {
        let layer = named(&doc, name).appearance.fill().unwrap();
        assert_eq!(layer.paint, paint, "{name}");
        assert!((layer.opacity - 0.5).abs() < 0.01, "{name}: {}", layer.opacity);
    }
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn style_sheets_attributes_and_type_pass_over_unreadable_colors() {
    let (doc, warnings) = open(
        r##"<style>
            .plain { fill: #f00; fill: lab(50% 40 60) }
            .strong { fill: #0f0 !important; fill: lab(50% 40 60) !important }
            #lone { fill: oklch(70% 0.1 200) }
        </style>
        <path id="rule" class="plain" d="M0 0h9v9z"/>
        <path id="important" class="strong" d="M0 0h9v9z" style="fill:#00f"/>
        <path id="lone" d="M0 0h9v9z" fill="#00f"/>
        <text y="50" style="fill:#f00;fill:color(display-p3 1 0 0)">a<tspan class="plain" style="fill:oklch(70% 0.1 200)">b</tspan></text>"##,
    );
    assert_eq!(fill(&doc, "rule"), rgb(255, 0, 0));
    assert_eq!(fill(&doc, "important"), rgb(0, 255, 0));
    assert_eq!(fill(&doc, "lone"), rgb(0, 0, 255), "the attribute is what is left");
    let fills = type_fills(&doc);
    assert!(!fills.is_empty() && fills.iter().all(|f| *f == rgb(255, 0, 0)), "{fills:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn gradient_stops_and_filters_pass_over_unreadable_colors() {
    let (doc, warnings) = open(
        r##"<defs>
            <linearGradient id="g"><stop offset="0" style="stop-color:#f00;stop-color:color(display-p3 1 0 0)"/><stop offset="1" stop-color="#00f"/></linearGradient>
            <filter id="f"><feDropShadow dx="4" dy="5" stdDeviation="2" style="flood-color:#0f0;flood-color:lab(80% -80 80)"/></filter>
        </defs>
        <path id="shaded" d="M10 10h80v80h-80z" fill="url(#g)"/>
        <path id="shadowed" d="M100 100h50v50h-50z" fill="#fff" filter="url(#f)"/>"##,
    );
    let Paint::Gradient(g) = fill(&doc, "shaded") else { panic!("{:?}", fill(&doc, "shaded")) };
    let stops: Vec<Color> = g.gradient.stops.iter().map(|s| s.color).collect();
    assert_eq!(stops, [Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255)]);
    let mut shadows = vec![];
    doc.walk(|n| {
        shadows.extend(vectorcraft_effects::raster_effects(&n.appearance.effects).into_iter().filter_map(|fx| match fx {
            RasterFx::DropShadow { color, .. } => Some(color),
            _ => None,
        }));
    });
    assert_eq!(shadows, [Color::rgb8(0, 255, 0)]);
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn a_color_with_no_other_is_inherited_and_named() {
    let (doc, warnings) = open(
        r##"<g fill="#0f0" stroke="#00f">
            <path id="child" d="M0 0h9v9z" fill="oklch(70% 0.1 200)" style="stroke:lab(50% 40 60)"/>
        </g>
        <path id="alone" d="M0 0h9v9z" fill="oklch(70% 0.1 200)"/>"##,
    );
    assert_eq!(fill(&doc, "child"), rgb(0, 255, 0));
    assert_eq!(named(&doc, "child").appearance.stroke_paint(), rgb(0, 0, 255));
    assert_eq!(fill(&doc, "alone"), rgb(0, 0, 0));
    assert_eq!(warnings, ["colors that can't be read were left out: oklch(70% 0.1 200), lab(50% 40 60)"]);
    // A stop's color isn't inherited: it is the initial one, black.
    let (doc, warnings) = open(
        r##"<linearGradient id="g"><stop offset="0" stop-color="lab(1 2 3)"/><stop offset="1" stop-color="#00f"/></linearGradient>
        <path id="shaded" d="M10 10h80v80h-80z" fill="url(#g)"/>"##,
    );
    assert!(matches!(fill(&doc, "shaded"), Paint::Gradient(g) if g.gradient.stops[0].color == Color::rgb8(0, 0, 0)));
    assert_eq!(warnings, ["colors that can't be read were left out: lab(1 2 3)"]);
}

#[test]
fn a_color_passed_over_leaves_the_elements_other_colors_in_charge() {
    let (doc, warnings) = open(
        r##"<g style="fill:#f00 !important"><path id="own" d="M0 0h9v9z" fill="lab(1 2 3)" style="fill:#00f"/></g>
        <path id="unset" d="M0 0h9v9z" color="#f00" style="color:unset" fill="currentColor"/>"##,
    );
    assert_eq!(fill(&doc, "own"), rgb(0, 0, 255), "not the parent's important color");
    assert_eq!(fill(&doc, "unset"), rgb(0, 0, 0), "nothing above has a color");
    assert!(warnings.is_empty(), "{warnings:?}");
    let unread = "<style>svg{color:unset;color:lab(1 2 3)}</style>";
    for (attributes, sheet) in [(r#"style="color:unset""#, ""), ("", "<style>svg{color:unset}</style>"), ("", unread)] {
        let body = svg(&format!(r#"{sheet}<path id="p" d="M0 0h9v9z" fill="currentColor"/>"#));
        let (doc, _) = import_with_report(&body.replace("<svg ", &format!(r##"<svg color="#f00" {attributes} "##))).unwrap();
        assert_eq!(fill(&doc, "p"), rgb(0, 0, 0), "nothing is above the root: {attributes}{sheet}");
    }
    let (doc, warnings) = open(r##"<path id="gone" d="M0 0h9v9z" style="fill:#f00;fill:url(#gone) lab(50% 40 60)"/>"##);
    assert_eq!(fill(&doc, "gone"), rgb(255, 0, 0), "neither the paint server nor its fallback is there");
    assert!(warnings.is_empty(), "{warnings:?}");
    let (doc, warnings) = open(r##"<style>[fill="currentcolor"] { stroke: #f00 }</style><path id="selected" d="M0 0h9v9z" fill="currentcolor"/>"##);
    assert_eq!(named(&doc, "selected").appearance.stroke_paint(), rgb(255, 0, 0), "the style sheet still selects it");
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn a_value_that_only_looks_readable_is_passed_over() {
    let (doc, warnings) = open(
        r##"<style>path { fill: blue; fill: redicc-color(x) }</style><style>fill:lab(1 2 3);path{stroke:red}</style>
        <path id="p" d="M0 0h9v9z"/>"##,
    );
    assert_eq!(fill(&doc, "p"), rgb(0, 0, 255), "not the red of another word");
    assert_eq!(named(&doc, "p").appearance.stroke_paint(), Paint::None, "a declaration outside a block spoils the selector after it");
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn a_paint_server_link_is_read_in_any_case() {
    let (doc, warnings) = open(
        r##"<linearGradient id="g"><stop offset="0" stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient>
        <path id="style" d="M0 0h9v9z" style="fill:#f00;fill:URL(#g) red"/>
        <path id="attribute" d="M0 0h9v9z" fill="URL(#g)"/>"##,
    );
    for name in ["style", "attribute"] {
        assert!(matches!(fill(&doc, name), Paint::Gradient(_)), "{name}: {:?}", fill(&doc, name));
    }
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn an_unreadable_current_color_is_named_only_where_it_paints() {
    let body = |fill: &str| format!(r##"<g style="color:#f00;color:lab(1 2 3)"><path id="p" d="M0 0h9v9z" fill="{fill}"/></g>"##);
    let (doc, warnings) = open(&body("currentcolor"));
    assert_eq!(fill(&doc, "p"), rgb(255, 0, 0));
    assert!(warnings.is_empty(), "{warnings:?}");
    let lone = |fill: &str| open(&body(fill).replace("color:#f00;", "")).1;
    assert_eq!(lone("currentColor"), ["colors that can't be read were left out: lab(1 2 3)"]);
    assert!(lone("#00f").is_empty());
    // Also through a rule, a `color` that passes its parent's on, and a shadow that names no color.
    for inside in [
        r##"<style>path:first-child{fill:currentColor}</style><g><path d="M0 0h9v9z"/></g>"##,
        r##"<path d="M0 0h9v9z" color="currentColor" fill="currentColor"/>"##,
        r##"<path d="M0 0h9v9z" fill="#00f" style="filter:drop-shadow(2px 2px 2px)"/>"##,
        // Written with a character reference.
        r##"<path d="M0 0h9v9z" fill="current&#67;olor"/>"##,
        r##"<style>path{fill:current&#67;olor}</style><path d="M0 0h9v9z"/>"##,
    ] {
        let (_, warnings) = open(&format!(r##"<g color="lab(1 2 3)">{inside}</g>"##));
        assert!(warnings.iter().any(|w| w.contains("lab(1 2 3)")), "{inside}: {warnings:?}");
    }
}

#[test]
fn an_unset_color_leaves_a_later_one_of_the_element_in_place() {
    let (doc, _) = open(r##"<g style="fill:#f00!important"><path id="p" d="M0 0h9v9z" style="fill:unset;fill:#00f"/></g>"##);
    assert_eq!(fill(&doc, "p"), rgb(0, 0, 255));
    // Also one that another rule gives, or that overrides an attribute that has to stay.
    let sheet = "<style>.a{fill:unset}.b{fill:#00f}[fill]{opacity:1}</style>";
    let shown = |path: &str| {
        let (doc, warnings) = open(&format!(r##"{sheet}<g style="fill:#f00!important"><path id="p" d="M0 0h9v9z" {path}/></g>"##));
        assert!(warnings.is_empty(), "{path}: {warnings:?}");
        fill(&doc, "p")
    };
    assert_eq!(shown(r#"class="a b""#), rgb(0, 0, 255), "a later rule");
    assert_eq!(shown(r##"class="a" style="fill:#00f""##), rgb(0, 0, 255), "the style after a rule");
    assert_eq!(shown(r##"fill="unset" style="fill:#00f""##), rgb(0, 0, 255), "the style after an attribute");
    assert_eq!(shown(r##"class="a" fill="#0f0""##), rgb(255, 0, 0), "no other: the parent's");
}

/// The declaration's importance is its own: neither lost with `inherit` nor the parent's.
#[test]
fn an_important_unset_color_overrides_the_others_of_the_element() {
    let shown = |sheet: &str, path: &str, group: &str| {
        let (doc, warnings) = open(&format!(r##"<style>{sheet}</style><g {group}><path id="p" d="M0 0h9v9z" {path}/></g>"##));
        assert!(warnings.is_empty(), "{sheet} {path}: {warnings:?}");
        fill(&doc, "p")
    };
    for (group, inherited) in [("", rgb(0, 0, 0)), (r##"fill="#0f0""##, rgb(0, 255, 0)), (r##"style="fill:#0f0!important""##, rgb(0, 255, 0))] {
        for (sheet, path) in [
            (".a{fill:unset!important}", r##"class="a" style="fill:#00f""##),
            (".a{fill:unset!important}.b{fill:#00f}", r##"class="a b" fill="#f00""##),
            ("", r##"style="fill:unset!important;fill:#00f""##),
            (".a{fill:#00f}", r##"class="a" style="fill:#f00;fill:revert!important""##),
        ] {
            assert_eq!(shown(sheet, path, group), inherited, "{group} {sheet} {path}");
        }
    }
    // Where another important one wins, that is the color.
    assert_eq!(shown(".a{fill:unset!important}", r##"class="a" style="fill:#00f!important""##, ""), rgb(0, 0, 255));
    assert_eq!(shown(".b{fill:unset!important}", r##"class="a" style="fill:#00f""##, ""), rgb(0, 0, 255), "another element's");
}

/// `revert-layer` in a `style` attribute leaves the color that a rule or the attribute sets, over the
/// others of the `style`, and a later one overrides it.
#[test]
fn a_reverted_layer_leaves_the_color_of_the_rules_and_attributes() {
    let sheet = "<style>.a{fill:#00f}.b{fill:#00f!important}</style>";
    let shown = |path: &str| {
        let (doc, warnings) = open(&format!(r##"{sheet}<g fill="#0f0"><path id="p" d="M0 0h9v9z" {path}/></g>"##));
        assert!(warnings.is_empty(), "{path}: {warnings:?}");
        fill(&doc, "p")
    };
    for (path, color) in [
        (r#"class="a" style="fill:revert-layer""#, rgb(0, 0, 255)),
        (r##"class="a" style="fill:#f00;fill:revert-layer""##, rgb(0, 0, 255)),
        (r##"class="b" style="fill:#f00;fill:revert-layer!important""##, rgb(0, 0, 255)),
        (r##"fill="#f00" style="fill:revert-layer""##, rgb(255, 0, 0)),
        (r##"class="a" style="fill:revert-layer;fill:#f00""##, rgb(255, 0, 0)),
        (r##"class="a" style="fill:#f00!important;fill:revert-layer""##, rgb(255, 0, 0)),
        (r#"style="fill:revert-layer""#, rgb(0, 255, 0)),
        // A paint that can't be read overrides nothing.
        (r##"class="a" style="fill:#f00;fill:revert-layer;fill:url(#gone) lab(50% 0 0)""##, rgb(0, 0, 255)),
        // With a variable to work out.
        (r##"class="a" style="fill:#f00;fill:revert-layer!important;opacity:var(--o,1)""##, rgb(0, 0, 255)),
    ] {
        assert_eq!(shown(path), color, "{path}");
    }
}

/// usvg paints with the fallback where a gradient has no stops and a pattern no content or size.
#[test]
fn an_empty_paint_server_with_an_unreadable_fallback_leaves_the_color_before_it() {
    let sizeless = r#"<pattern id="g" width="5"><path d="M0 0h5v5z"/></pattern>"#;
    for server in [r#"<linearGradient id="g"/>"#, r#"<radialGradient id="g"/>"#, r#"<pattern id="g" width="5" height="5"/>"#, sizeless] {
        let (doc, warnings) = open(&format!(r##"{server}<path id="p" d="M0 0h9v9z" style="fill:#f00;fill:url(#g) lab(1 2 3)"/>"##));
        assert_eq!(fill(&doc, "p"), rgb(255, 0, 0), "{server}");
        assert!(warnings.is_empty(), "{server}: {warnings:?}");
    }
}

#[test]
fn svg_images_pass_over_unreadable_colors() {
    let inner = r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><path id="inner" d="M0 0h20v20h-20z" style="fill:#f00;fill:color(display-p3 1 0 0)"/><path d="M0 0h9v9z" fill="lab(1 2 3)"/></svg>"##;
    let (doc, warnings) = open(&format!(r#"<image width="20" height="20" href="data:image/svg+xml;base64,{}"/>"#, base64_encode(inner.as_bytes())));
    let mut fills = vec![];
    doc.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. }) {
            fills.push(n.appearance.fill_paint());
        }
    });
    assert!(fills.contains(&rgb(255, 0, 0)), "{fills:?}");
    assert_eq!(warnings, ["colors that can't be read were left out: lab(1 2 3)"]);
}

#[test]
fn imported_svg_filters_pass_over_unreadable_colors() {
    let text = svg(r##"<filter id="glow"><feFlood style="flood-color:#0f0;flood-color:lab(80% -80 80)"/></filter>"##);
    let (filters, skipped) = svg_filters(&text, 10, |_| false).unwrap();
    assert_eq!((filters.len(), skipped), (1, 0));
    assert!(filters[0].1.contains("#0f0") && !filters[0].1.contains("lab("), "{filters:?}");
    // One with no other stays in the filter's text, to be edited there.
    let text = svg(r#"<filter id="glow"><feFlood flood-color="lab(80% -80 80)"/></filter>"#);
    let (filters, _) = svg_filters(&text, 10, |_| false).unwrap();
    assert!(filters[0].1.contains("lab(80% -80 80)"), "{filters:?}");
}
