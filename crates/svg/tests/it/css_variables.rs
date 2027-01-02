//! CSS custom properties and `var()` (#14049). The colors expected are those Chromium and Firefox
//! draw for the same SVGs.

use vectorcraft_svg::{import_with_report, svg_filters};
use vectorcraft_testkit::raster::render_artboard;

fn svg(sheet: &str, body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><style>{sheet}</style>{body}</svg>"#)
}

/// The color in the middle of the SVG with `sheet` and `body`, and the import's warnings.
fn drawn(sheet: &str, body: &str) -> (&'static str, Vec<String>) {
    let (doc, warnings) = import_with_report(&svg(sheet, body)).unwrap();
    let color = match render_artboard(&doc).pixel(20, 20) {
        [255, 0, 0, _] => "red",
        [0, 255, 0, _] => "lime",
        [0, 0, 255, _] => "blue",
        [0, 0, 0, _] => "black",
        [255, 255, 255, _] => "nothing",
        [255, 126..=129, 126..=129, _] => "half red",
        _ => "another color",
    };
    (color, warnings)
}

const RECT: &str = r#"<rect width="40" height="40""#;

#[test]
fn a_variable_has_the_value_of_the_nearest_element_that_sets_it() {
    let cases = [
        (":root{--c:red}", format!(r#"{RECT} fill="var(--c)"/>"#)),
        (":ROOT , .none { --c : red }", format!(r#"{RECT} style="fill: VAR( --c )"/>"#)),
        ("svg{--c:blue}#g{--c:red}", format!(r#"<g id="g"><g>{RECT} fill="var(--c)"/></g></g>"#)),
        ("rect{--c:red;fill:var(--c)}", format!(r#"<g style="--c:blue">{RECT}/></g>"#)),
        ("rect{--c:blue}", format!(r#"{RECT} style="--c:red;fill:var(--c)"/>"#)),
        ("rect{--c:red!important;fill:var(--c)!important}", format!(r#"{RECT} style="--c:blue;fill:blue"/>"#)),
        // Set in a group before, not in this one.
        ("", format!(r#"<g style="--c:blue"/><g>{RECT} fill="var(--c, red)"/></g>"#)),
        // One given by another, by the parent's, in a function, and with a keyword of its own.
        (":root{--a:var(--b);--b:var(--c);--c:red}", format!(r#"{RECT} fill="var(--a)"/>"#)),
        ("", format!(r#"<g style="--c:255, 0, 0">{RECT} style="--d:rgb(var(--c));fill:var(--d)"/></g>"#)),
        ("", format!(r#"<g style="--c:red">{RECT} style="--c:inherit;fill:var(--c,blue)"/></g>"#)),
        ("", format!(r#"<g style="--c:blue">{RECT} style="--c:initial;fill:var(--c,red)"/></g>"#)),
        // The fallback, which may have another.
        ("", format!(r#"{RECT} fill="var(--c, var(--d, rgb(255, 0, 0)))"/>"#)),
        ("", format!(r#"<g fill="red">{RECT} fill="var(--c, inherit)"/></g>"#)),
        // Names are case-sensitive.
        ("", format!(r#"{RECT} style="--C:blue;fill:var(--c,red)"/>"#)),
        // A declaration that isn't one leaves the one before it.
        ("", format!(r#"<g fill="blue">{RECT} style="fill:red;fill:var(c)"/></g>"#)),
        // An important one overrides the important one before it, and not what a child sets itself.
        ("", format!(r#"{RECT} style="--c:red;fill:blue!important;fill:var(--c)!important"/>"#)),
        ("", format!(r#"<g style="--c:blue;fill:var(--c)!important">{RECT} fill="inherit" style="fill:red"/></g>"#)),
        // `currentColor` is the color of the element that is painted.
        ("", format!(r#"<g color="blue" style="--c:currentColor">{RECT} color="red" fill="var(--c)"/></g>"#)),
        ("", format!(r#"<g style="--c:red;color:var(--c)">{RECT} fill="currentColor"/></g>"#)),
        ("<![CDATA[ svg > rect { --c:red; fill:var(--c) } ]]>", format!("{RECT}/>")),
        ("", format!(r#"<linearGradient id="g" style="--c:red"><stop stop-color="var(--c)"/></linearGradient>{RECT} fill="url(#g)"/>"#)),
        ("", r#"<path d="M0 20h40" style="--w:30;stroke:var(--s,red);stroke-width:var(--w)"/>"#.to_string()),
    ];
    for (sheet, body) in cases {
        assert_eq!(drawn(sheet, &body), ("red", vec![]), "{sheet} {body}");
    }
    assert_eq!(drawn("", &format!(r#"{RECT} fill="red" style="opacity:var(--o,.5)"/>"#)).0, "half red");
}

/// Such a property is inherited or has its initial value: what it would have without the `var()`
/// doesn't come back.
#[test]
fn a_property_without_a_value_counts_as_not_set() {
    let cases = [
        ("", r#"fill="var(--no)""#, "--no"),
        ("rect{fill:red}", r#"fill="red" style="fill:var(--no)""#, "--no"),
        ("", r#"style="--a:var(--b);--b:var(--a);fill:var(--a)""#, "--a"),
        ("", r#"style="--a:initial;fill:var(--a)""#, "--a"),
        ("", r#"style="--a:lime;fill:var(--a);stroke:red;stroke-width:var(--n)px""#, "--n"),
    ];
    for (sheet, rect, named) in cases {
        let (color, warnings) = drawn(sheet, &format!(r#"<g fill="lime" stroke-width="0">{RECT} {rect}/></g>"#));
        assert_eq!(color, "lime", "{rect}");
        assert_eq!(warnings, [format!("CSS variables without a usable value were left out: {named}")], "{rect}");
    }
    // A gradient stop doesn't inherit its color.
    let stop = r#"<linearGradient id="g" stop-color="red"><stop stop-color="red" style="stop-color:var(--no)"/></linearGradient>"#;
    assert_eq!(drawn("", &format!(r#"{stop}{RECT} fill="url(#g)"/>"#)).0, "black");
    // An empty value is one, so there is no fallback and nothing to name.
    let empty = drawn("", &format!(r#"<g fill="lime">{RECT} style="--e: ;fill:var(--e, red)"/></g>"#));
    assert_eq!(empty, ("lime", vec![]));
}

/// A color import can't read is passed over when the declaration is read, and a `var()` can only give
/// one after that: then the property counts as not set.
#[test]
fn a_variable_and_a_color_that_cannot_be_read_agree_on_what_is_left() {
    let inside = |rect: &str| drawn("", &format!(r#"<g fill="lime">{RECT} {rect}/></g>"#));
    assert_eq!(inside(r#"style="fill:var(--c, red);fill:lab(1 2 3)""#), ("red", vec![]));
    assert_eq!(inside(r#"style="--c:lab(1 2 3);fill:var(--c);fill:red""#), ("red", vec![]));
    let named = vec!["colors that can't be read were left out: lab(1 2 3)".to_string()];
    for rect in [r#"style="--c:lab(1 2 3);fill:red;fill:var(--c)""#, r#"style="--c:lab(1 2 3)" fill="var(--c)""#, r#"fill="var(--no, lab(1 2 3))""#] {
        assert_eq!(inside(rect), ("lime", named.clone()), "{rect}");
    }
    // The colors import reads and usvg doesn't.
    assert_eq!(inside(r#"style="--c:rgba(255,0,0,50%);fill:var(--c)""#), ("half red", vec![]));
    let gradient = r#"<linearGradient id="g"><stop stop-color="red"/></linearGradient>"#;
    assert_eq!(drawn("", &format!(r#"{gradient}{RECT} style="--g:URL(#g);fill:var(--g)"/>"#)), ("red", vec![]));
    // An attribute that isn't set doesn't bring the parent's importance over the `style`.
    let important = format!(r#"<g style="fill:lime!important">{RECT} fill="var(--no)" style="fill:red"/></g>"#);
    assert_eq!(drawn("", &important), ("red", vec![]));
}

/// The `color` such an element has without one is the initial one, not another of its own.
#[test]
fn a_color_without_a_value_is_black_where_no_element_above_has_one() {
    let named = vec!["colors that can't be read were left out: lab(1 2 3)".to_string()];
    let missing = vec!["CSS variables without a usable value were left out: --no".to_string()];
    for (color, warnings) in [("--c:lab(1 2 3);color:var(--c)", named), ("color:var(--no)", missing), ("--c:currentcolor;color:var(--c)", vec![])] {
        let body = format!(r#"{RECT} color="red" fill="currentColor" style="{color}"/>"#);
        assert_eq!(drawn("", &body), ("black", warnings.clone()), "{color}");
        assert_eq!(drawn("", &format!(r#"<g color="lime">{body}</g>"#)), ("lime", warnings.clone()), "{color}");
        let root = svg("", &format!(r#"{RECT} fill="currentColor"/>"#)).replacen("<svg ", &format!(r#"<svg color="red" style="{color}" "#), 1);
        let (doc, _) = import_with_report(&root).unwrap();
        assert_eq!(render_artboard(&doc).pixel(20, 20)[..3], [0, 0, 0], "{color} on the root");
    }
}

/// A property in a cycle has no value. One that refers to it, or lies between two cycles, does.
#[test]
fn only_the_variables_of_a_cycle_have_no_value() {
    for (vars, color) in [
        ("--a:var(--a, blue)", "red"),
        ("--b:var(--c);--c:var(--b);--a:var(--b, lime)", "lime"),
        ("--b:var(--c);--c:var(--b, blue);--a:var(--b);", "red"),
        ("--b:var(--b);--d:var(--b, lime);--a:var(--d) var(--d2,);--d2: ;", "lime"),
        ("--a:var(--b);--b:var(--a) var(--c);--c:var(--b)", "red"),
        ("--x:var(--x);--a:var(--x, lime);--y:var(--a) var(--y)", "lime"),
    ] {
        assert_eq!(drawn("", &format!(r#"{RECT} style="{vars};fill:var(--a, red)"/>"#)).0, color, "{vars}");
    }
    // The parent's value doesn't come back either.
    assert_eq!(drawn("", &format!(r#"<g style="--a:blue">{RECT} style="--a:var(--a);fill:var(--a, red)"/></g>"#)).0, "red");
}

/// usvg stops reading a block at a custom property, and at a function in a `var()`.
#[test]
fn the_declarations_beside_a_variable_apply() {
    assert_eq!(drawn(".a{--c:1px;fill:red}", &format!(r#"{RECT} class="a"/>"#)).0, "red");
    assert_eq!(drawn("", &format!(r#"{RECT} style="--c:url(a(b));fill:red"/>"#)).0, "red");
    assert_eq!(drawn("rect{stroke:var(--no, rgb(1, 2, 3));stroke-width:0;fill:red}", &format!("{RECT}/>")).0, "red");
    assert_eq!(drawn("rect{fill:var(--no);;fill:red;--c:1px;}", &format!("{RECT}/>")).0, "red");
    // An element that an entity repeats has one `style` for all its places. Where they need others, the file
    // still opens.
    let entity = |body: &str| format!(r#"<!DOCTYPE svg [<!ENTITY r "<path d='M0 0h40v40h-40z'/>">]>{}"#, svg("path{fill:var(--c,red)}", body));
    let (doc, warnings) = import_with_report(&entity("&r;&r;")).unwrap();
    assert_eq!((render_artboard(&doc).over_white(20, 20), warnings), ([255, 0, 0], vec![]));
    let differing = entity(r#"<g style="--c:red">&r;</g><g style="--c:blue">&r;</g>"#);
    assert_eq!(import_with_report(&differing).unwrap().1, ["CSS variables couldn't be worked out"]);
    // The style sheet stays where the places take other rules.
    let sheet = "g path{stroke:red}g g path{stroke:blue}path[style]{opacity:var(--o,1)}";
    let ruled = entity("<g>&r;</g><g><g>&r;</g></g>").replace("path{fill:var(--c,red)}", sheet);
    let (doc, warnings) = import_with_report(&ruled).unwrap();
    let mut strokes = vec![];
    doc.walk(|n| strokes.extend(n.path_data().and(n.appearance.stroke()).map(|s| s.paint.clone())));
    assert_eq!(strokes.len(), 2);
    assert_ne!(strokes[0], strokes[1]);
    assert_eq!(warnings, ["CSS rules that select by an attribute with a variable may not apply"]);
    let filter = "filter:drop-shadow(0 0 2px rgba(0, 0, 0, .5))";
    assert_eq!(drawn("", &format!(r#"{RECT} style="fill:var(--c, red);{filter}"/>"#)).0, "red");
    // One usvg can't read doesn't override those after it.
    let dash = "stroke:lime;stroke-width:var(--w, 60);stroke-dasharray:0.1 999 / 1";
    assert_eq!(drawn("", &format!(r#"{RECT} style="{dash};stroke-dasharray:none"/>"#)).0, "lime");
    assert_eq!(drawn("", &format!(r#"{RECT} style="{dash};stroke-dasharray:var(--d, none)"/>"#)).0, "lime");
    // Text that only looks like either.
    assert_eq!(drawn(".a--b{fill:red}", &format!(r#"{RECT} class="a--b" style="font-family:'var(--x)'"/>"#)), ("red", vec![]));
}

/// `:root`, where style sheets set variables, can set other properties, which usvg drops.
#[test]
fn a_root_rule_sets_its_other_properties() {
    assert_eq!(drawn("svg{fill:blue}:root{fill:red}", &format!("{RECT}/>")).0, "red");
    assert_eq!(drawn(":root{fill:red}", &format!(r#"<svg fill="blue">{RECT}/></svg>"#)).0, "blue", "only the outermost element is the root");
}

#[test]
fn type_svg_images_and_filters_have_the_variables_too() {
    let (doc, warnings) = import_with_report(&svg(
        ":root{--c:red;--s:30px}",
        r#"<text y="30" style="fill:var(--c);font-size:var(--s)">HHH<tspan fill="var(--d, blue)">H</tspan></text>"#,
    ))
    .unwrap();
    let mut runs = vec![];
    doc.walk(|n| {
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            runs.extend(t.runs.iter().map(|r| (r.style.fill.clone(), r.style.size)));
        }
    });
    let solid = |r, g, b| vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(r, g, b));
    assert_eq!(runs, [(solid(255, 0, 0), 30.0), (solid(0, 0, 255), 30.0)]);
    assert!(warnings.is_empty(), "{warnings:?}");
    let image = |rect: &str| {
        let inner = svg(":root{--c:red}", &format!("{RECT} {rect}/>"));
        let url: String = inner.bytes().map(|b| format!("%{b:02x}")).collect();
        drawn("", &format!(r#"<image width="40" height="40" href="data:image/svg+xml,{url}"/>"#))
    };
    assert_eq!(image(r#"fill="var(--c)""#), ("red", vec![]));
    assert_eq!(image(r#"fill="var(--no)""#).1.len(), 1, "named from inside an image");
    let named = vec!["colors that can't be read were left out: lab(1 2 3)".to_string()];
    assert_eq!(image(r#"style="--c:lab(1 2 3);fill:red;fill:var(--c)""#), ("black", named));

    let filter = svg(":root{--c:red}", r#"<filter id="f"><feFlood flood-color="var(--c)"/></filter>"#);
    let (filters, _) = svg_filters(&filter, 10, |_| false).unwrap();
    assert!(filters[0].1.contains("red") && !filters[0].1.contains("var("), "{filters:?}");
}

/// What a `<use>` shows would inherit from the `<use>`: named when that would change it.
#[test]
fn variables_a_use_would_change_are_named() {
    let shown = |sheet: &str, symbol: &str, around: &str, u: &str| {
        let body = format!(r##"<symbol id="s"><rect {symbol} width="40" height="40"/></symbol><g {around}><use href="#s" {u}/></g>"##);
        drawn(sheet, &body).1
    };
    let fill = r#"fill="var(--c, blue)""#;
    let named = ["CSS variables set on or around a <use> don't change what it shows: --c"];
    assert_eq!(shown("", fill, "", r#"style="--c:red""#), named);
    assert_eq!(shown("svg{--c:lime}", fill, r#"style="--c:red""#, ""), named);
    // Set the same there, set again inside, or not used there.
    assert!(shown(":root{--c:red}", fill, r#"style="--c:red""#, "").is_empty());
    assert!(shown("*{--c:red}", fill, "", "").is_empty());
    assert!(shown("", r#"style="--c:lime;fill:var(--c)""#, "", r#"style="--c:red""#).is_empty());
    assert!(shown("", r#"fill="blue""#, "", r#"style="--c:red""#).is_empty());
    // Two `<use>`s: the one with the variable shows something else.
    let other = r##"<rect id="a" width="1" height="1"/><g style="--c:blue"><use href="#a"/></g>"##;
    let body = format!(r##"<defs>{RECT} id="b" fill="var(--c, red)"/></defs>{other}<use href="#b"/>"##);
    assert_eq!(drawn("", &body), ("red", vec![]));
}

/// A warning names three variables and says when there are others.
#[test]
fn a_warning_names_three_variables() {
    let properties = ["fill", "stroke", "stroke-width", "opacity"];
    // How many different variables of `given` a warning names, and whether it says that there are others.
    let named = |warnings: &[String], start: &str, given: &[&str]| {
        let [warning] = warnings else { panic!("one warning: {warnings:?}") };
        let names = warning.strip_prefix(start).unwrap_or_else(|| panic!("{warning}"));
        let (names, others) = names.strip_suffix(" and others").map_or((names, false), |names| (names, true));
        let names: Vec<&str> = names.split(", ").map(|name| name.strip_prefix("--").unwrap_or_else(|| panic!("{warning}"))).collect();
        assert!(names.iter().all(|name| given.contains(name)), "{warning}");
        assert_eq!(given.iter().filter(|name| names.contains(name)).count(), names.len(), "a name is there twice: {warning}");
        (names.len(), others)
    };
    for (count, others) in [(3, false), (4, true)] {
        let given = &properties[..count];
        let unset: String = given.iter().map(|p| format!(r#" {p}="var(--{p})""#)).collect();
        let warnings = drawn("", &format!("{RECT}{unset}/>")).1;
        assert_eq!(named(&warnings, "CSS variables without a usable value were left out: ", given), (3, others), "{warnings:?}");

        let used: String = given.iter().map(|p| format!(r#" {p}="var(--{p}, inherit)""#)).collect();
        let set: String = given.iter().map(|p| format!("--{p}:1;")).collect();
        let body = format!(r##"<symbol id="s">{RECT}{used}/></symbol><use href="#s" style="{set}"/>"##);
        let warnings = drawn("", &body).1;
        let named = named(&warnings, "CSS variables set on or around a <use> don't change what it shows: ", given);
        assert_eq!(named, (3, others), "{warnings:?}");
    }
}

/// What is written for usvg doesn't change what the file's own selectors match.
#[test]
fn selectors_match_the_attributes_as_they_are_written() {
    let var = format!(r#"{RECT} fill="var(--c, blue)"/>"#);
    assert_eq!(drawn("rect:not([style]){fill:red}", &var).0, "red");
    assert_eq!(drawn(r#"[fill="var(--c, blue)"]{fill:red}"#, &var).0, "red");
    assert_eq!(drawn("rect{stroke:var(--c, blue);stroke-width:0;fill:red}rect[style]{fill:blue}", &format!("{RECT}/>")).0, "red");
    // An element in a style sheet, which goes with the sheet's text, doesn't shift the others.
    let sheet = "<style>rect[style]{}<g/></style>";
    let blue = r#"<rect x="50" width="40" height="40" style="--c:blue" fill="var(--c)"/>"#;
    assert_eq!(drawn("", &format!(r#"{sheet}{RECT} style="--c:red" fill="var(--c)"/>{blue}"#)).0, "red");
    // The other rules still apply, those usvg alone reads too.
    let group = format!(r#"<g style="--c:red;opacity:1">{RECT} class="a" stroke="var(--c)" stroke-width="0"/></g>"#);
    for rule in ["rect:first-child{fill:red}", "rect:not(.b){fill:red}", ":root{fill:red}", ".a{fill:var(--c)}"] {
        assert_eq!(drawn(&format!("{rule}rect[style]{{fill:blue}}"), &group).0, "red", "{rule}");
    }
}

/// Browsers read the style sheets anywhere, and draw nothing of what usvg skips.
#[test]
fn style_sheets_count_where_usvg_reads_no_elements() {
    let rect = format!(r#"{RECT} fill="var(--c, blue)"/>"#);
    let sheet = "<style>svg{--c:red}</style>";
    for (open, close) in [("<metadata>", "</metadata>"), ("<foreignObject>", "</foreignObject>"), ("<switch><g/>", "</switch>")] {
        assert_eq!(drawn("", &format!("{open}{sheet}{close}{rect}")).0, "red", "{open}");
    }
    let skipped = format!(r##"<x:g xmlns:x="urn:x">{RECT} fill="var(--no)"/><use href="#s" style="--c:red"/></x:g>"##);
    let shown = format!(r##"<rect id="s" width="40" height="40" fill="var(--c, blue)"/>{skipped}<use href="#s"/>"##);
    assert_eq!(drawn("", &shown), ("blue", vec![]));
    // A `<use>` shows an element in them.
    let inside = format!(r##"<x:g xmlns:x="urn:x">{RECT} id="s" fill="var(--c, red)"/></x:g><use href="#s"/>"##);
    assert_eq!(drawn("", &inside).0, "red");
}

/// The text `text` in an SVG with `sheet`: the size, weight and kerning of its first run.
fn type_style(sheet: &str, text: &str) -> (f64, String, Option<f64>) {
    let (doc, _) = import_with_report(&svg(sheet, text)).unwrap();
    let mut found = None;
    doc.walk(|n| {
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            found = t.runs.first().map(|r| (r.style.size, r.style.font_style.clone(), r.style.kerning));
        }
    });
    found.unwrap()
}

/// Each longhand of a shorthand with a variable has the shorthand's place in the cascade.
#[test]
fn shorthands_with_a_variable_and_longhands_override_each_other_in_order() {
    let size = |sheet: &str, attributes: &str| type_style(sheet, &format!(r#"<text y="30" {attributes}>H</text>"#)).0;
    let sheet = ":root{--f:bold 30px/1.5 sans-serif}";
    assert_eq!(size(sheet, r#"style="font:var(--f);font-size:20px""#), 20.0);
    assert_eq!(size(sheet, r#"style="font-size:20px;font:var(--f)""#), 30.0);
    assert_eq!(size(&format!("{sheet}text{{font:var(--f)}}#big{{font-size:40px}}"), r#"id="big""#), 40.0);
    assert_eq!(size(&format!("{sheet}text{{font:var(--f)}}"), r#"font-size="10""#), 30.0);
    assert!(type_style(sheet, r#"<text y="30" style="font:var(--f)">H</text>"#).1.contains("Bold"));
    assert_eq!(type_style("", r#"<g font-size="40"><text y="30" style="font-size:var(--s, initial)">H</text></g>"#).0, 12.0);
    // One without a variable keeps its place too, with a line height, which usvg can't read.
    let plain = "font:10px/1.5 serif";
    assert_eq!(size("", &format!(r#"style="{plain};font-size:20px;fill:var(--c,red)""#)), 20.0);
    assert_eq!(size("", &format!(r#"style="{plain};font-size:var(--s,30px)""#)), 30.0);
    assert_eq!(size("", &format!(r#"style="font-size:var(--s,30px);{plain}""#)), 10.0);
    assert_eq!(size("", &format!(r#"style="{plain}!important;font-size:20px;fill:var(--c,red)""#)), 10.0);
    // A keyword too. In a `style` attribute, `revert-layer` leaves what a rule sets.
    assert_eq!(size("", r#"style="font-size:20px;font:initial;fill:var(--c,red)""#), 12.0);
    assert_eq!(size("text{font-size:20px}", r#"style="font:revert-layer""#), 20.0);
    assert_eq!(size("text{font-size:20px}", r#"style="font-size:9px;font:revert-layer;fill:var(--c,red)""#), 20.0);
    assert_eq!(size("text{font-size:var(--s,20px)}", r#"style="font-size:9px;font-size:revert-layer!important""#), 20.0);
    assert_eq!(size(&format!("{sheet}text{{font-size:20px}}"), r#"style="font:var(--f);font-size:revert-layer""#), 20.0);
    // Where the rules are written in the `style` of what they match.
    let written = "text[style]{stroke:none}text{font-size:20px}";
    assert_eq!(size(written, r#"style="font-size:9px;font-size:revert-layer;fill:var(--c,red)""#), 20.0);
    // An `inherit` that is overridden doesn't bring the importance of the size above to a length in `em`.
    let group = r#"<g style="font-size:1px!important"><rect width="2em" height="2em" style="font:inherit;font-size:20px;fill:var(--c,red)"/></g>"#;
    assert_eq!(drawn("", group).0, "red");
    // The initial size is a length in `em` too, not the size above.
    for style in ["font:initial;fill:var(--c,red)", "font-size:var(--s,initial);fill:red", "font:var(--f,initial);fill:red"] {
        let group = format!(r#"<g style="font-size:1px"><rect width="2em" height="2em" style="{style}"/></g>"#);
        assert_eq!(drawn("", &group).0, "red", "{style}");
    }
    // So it is in a document without variables, set in a `style` attribute or a style sheet: the square
    // is 24 units wide. An important one takes no notice of the important sizes of other elements, nor of one
    // that it overrides.
    let sheets = [
        ("", "font:initial"),
        ("", "font-size:1px;font:Initial"),
        ("rect{font-size:1px}#a{font:initial}", ""),
        (".unused{font-size:5px!important}", "font:initial!important"),
        (".unused{font-size:5px!important}#a{font:initial!important}", "font-size:1px"),
        ("g{font-size:1px!important}rect{font:initial!important}", ""),
        ("rect{font:initial!important}#a{font:initial!important}", ""),
        // Where sizes of the element or of others differ, the one that wins is still read.
        ("rect{font:initial!important}.unused,g{font:inherit!important}g{font-size:1px!important}", ""),
        ("rect{font:inherit!important}#a{font:initial!important}", ""),
        ("rect{font:inherit!important}", "font:initial!important"),
        ("", "font:inherit!important;font:initial!important"),
        // A keyword after an important size overrides it, in the same block or another.
        ("", "font-size:5px!important;font:initial!important"),
        ("rect{font-size:5px!important;font:initial!important}", ""),
        ("rect{font-size:5px!important}rect{font:initial!important}", ""),
        ("#a{font:initial!important}rect{font-size:5px!important}", ""),
        ("rect{font-size:5px!important}", "font:initial!important"),
        // A size that isn't important doesn't override one of several that are.
        ("", "font:inherit!important;font:initial!important;font-size:1px"),
        ("rect{font:inherit!important}#a{font:initial!important}", "font-size:1px"),
        ("rect{font:initial!important}.unused,g{font:inherit!important}g{font-size:1px!important}", "font-size:1px"),
        // `revert-layer` leaves the size of the rule, over a later value that isn't a size.
        ("rect{font-size:12px}", "font-size:9px;font-size:revert-layer;font-size:bogus"),
        ("rect{font-size:12px}", "font:inherit!important;font-size:5px!important;font-size:revert-layer!important"),
        ("rect{font-size:5px!important}rect{font:initial!important}", "font-size:9px!important;font-size:revert-layer!important"),
        // The one that wins is read where a part of the keyword goes back to the rules.
        ("", "font:inherit!important;font-weight:revert-layer!important;font-size:12px!important"),
        // A value that isn't a size leaves the one it follows, in a rule too.
        ("rect{font-size:12px}", "font-size:bogus"),
        ("rect{font-size:12px}", "font-size:1bogus"),
        ("rect{font-size:12px}rect{font-size:1bogus!important}", ""),
        ("rect:first-child{font-size:5px!important}", "font:initial!important;font-size:1bogus!important"),
        // An `inherit` in any case that is overridden leaves the size that overrides it.
        ("", "font-size:INHERIT!important;font-size:12px!important"),
        ("", "font-size:INHERIT!important;font-size:var(--s,12px)!important"),
        ("rect{font-size:INHERIT!important;font-size:12px!important}", ""),
        // A rule with a selector that only usvg reads takes no importance from the size of an element it
        // doesn't match, and sets the size of one it does.
        ("rect{font:initial!important}circle:first-child{font:inherit!important}", "font-size:1px"),
        ("rect{font:initial!important}circle:first-child{font:inherit!important}#a{font-size:1px}", ""),
        ("rect{font:inherit!important}rect:first-child{font:initial!important}#a{font-size:1px}", ""),
        ("rect:first-child{font:inherit!important}#a{font:initial!important}", "font-size:1px"),
    ];
    for (sheet, style) in sheets {
        let group = format!(r#"<g style="font-size:1px"><rect id="a" width="2em" height="2em" fill="red" style="{style}"/></g>"#);
        assert_eq!(drawn(sheet, &group), ("red", vec![]), "{sheet} {style}");
        let past = group.replace("<rect", r#"<rect x="-4" y="-4""#);
        assert_eq!(drawn(sheet, &past).0, "nothing", "{sheet} {style}");
    }
    // The inherited size, 20 units, counts once: a square 40 units wide.
    let important = "font:initial!important;font:inherit!important";
    for (size, style) in [("2em", "font-size:1px;font:inherit"), ("2em!important", "font-size:1px;font:inherit"), ("2em", important)] {
        let square = |at: i32| {
            let rect = format!(r#"<rect x="{at}" y="{at}" width="2em" height="2em" fill="red" style="{style}"/>"#);
            drawn("", &format!(r#"<g style="font-size:10px"><g style="font-size:{size}">{rect}</g></g>"#))
        };
        assert_eq!((square(-10), square(-30).0), (("red", vec![]), "nothing"), "{size} {style}");
    }
    // So it does from a rule that usvg doesn't read, alone or beside an element with two important sizes.
    for other in ["", r#"<rect class="c"/>"#] {
        let square = |at: i32| {
            let rect = format!(r#"<rect x="{at}" y="{at}" width="2em" height="2em" fill="red"/>"#);
            let body = format!(r#"{other}<g style="font-size:10px"><g style="font-size:2em">{rect}</g></g>"#);
            drawn("rect:not(.b){font:inherit!important}.c{font:initial!important}", &body).0
        };
        assert_eq!((square(-10), square(-30)), ("red", "nothing"), "{other}");
    }
    // So it does where another part of the `font` goes back to the rules.
    let square = |at: i32| {
        let rect = format!(r#"<rect x="{at}" y="{at}" width="2em" height="2em" fill="red" style="font:inherit;font-weight:revert-layer"/>"#);
        drawn("", &format!(r#"<g style="font-size:10px"><g style="font-size:2em">{rect}</g></g>"#)).0
    };
    assert_eq!((square(-10), square(-30)), ("red", "nothing"));
    // It leaves a size from a rule that only usvg matches, and an important one that overrides it.
    let cases = [
        ("*{font:inherit}rect:first-child{font-size:20px}", ""),
        ("rect{font:initial!important}rect{font-size:20px!important}", ""),
        ("#a{font-size:20px!important}rect{font:initial!important}", ""),
        ("*{font:initial!important}rect:first-child{font-size:20px!important}", ""),
        ("rect{font:initial!important}", "font-size:20px!important"),
        ("", "font:initial!important;font-size:20px!important"),
        // usvg doesn't read the first size.
        ("rect:not(.b){font-size:5px!important}#a{font:initial!important}#a{font-size:20px!important}", ""),
        ("rect{font:5px/1.5 serif!important}#a{font:initial!important}#a{font-size:20px!important}", ""),
    ];
    for (rules, style) in cases {
        let rect = |at: i32| format!(r#"<g><rect id="a" x="{at}" y="{at}" width="2em" height="2em" fill="red" style="{style}"/></g>"#);
        let square = |at: i32| drawn(rules, &rect(at)).0;
        assert_eq!((square(-10), square(-30)), ("red", "nothing"), "{rules} {style}");
    }
    // usvg stops at the line height.
    let group = format!(r#"<g style="fill:red">{RECT}/></g>"#);
    assert_eq!(drawn(&format!("{sheet}g{{font:var(--f)}}"), &group).0, "red");
    let marker = |sheet: &str, style: &str| {
        let defs = format!(r#"<marker id="m" markerUnits="userSpaceOnUse" markerWidth="40" markerHeight="40">{RECT} fill="red"/></marker>"#);
        drawn(&format!(":root{{--m:url(#m)}}{sheet}"), &format!(r#"{defs}<path d="M0 0h1" fill="none" stroke="red" style="{style}"/>"#)).0
    };
    assert_eq!(marker("path{marker:var(--m)}", ""), "red");
    assert_eq!(marker("path{marker:var(--m)}", "marker:none"), "nothing");
    assert_eq!(marker("", "marker-start:var(--m);marker:none"), "nothing");
    assert_eq!(marker("", "marker:none;marker-start:var(--m)"), "red");
}

#[test]
fn kerning_mask_type_and_paint_order_read_variables() {
    assert!(type_style("", r#"<text y="30" style="--k:5;kerning:var(--k)">H</text>"#).2.is_some_and(|k| k > 0.0));
    let mask = format!(r#"<mask id="m" style="mask-type:var(--t, alpha)">{RECT}/></mask>"#);
    assert_eq!(drawn("", &format!(r#"{mask}{RECT} fill="red" mask="url(#m)"/>"#)).0, "red");
    // Half the stroke covers the middle, unless the fill is painted over it.
    let order = |value: &str| {
        let rect = format!(r#"{RECT} fill="red" stroke="blue" stroke-width="60" style="paint-order:{value}"/>"#);
        drawn("", &format!(r#"<g style="paint-order:var(--no, stroke)"><g>{rect}</g></g>"#)).0
    };
    assert_eq!(order("var(--no)"), "red");
    assert_eq!(order("var(--no, inherit)"), "red");
    assert_eq!(order("var(--no, normal)"), "blue");
}

/// Where the only text of the SVG with `sheet` and `body` has its baseline.
fn baseline(sheet: &str, body: &str) -> f64 {
    let (doc, _) = import_with_report(&svg(sheet, body)).unwrap();
    let mut found = vec![];
    doc.walk(|n| {
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            found.push(t.xf.translation().y);
        }
    });
    assert_eq!(found.len(), 1, "{body}");
    found[0]
}

/// `dominant-baseline` is inherited when its `var()` has no value, and `alignment-baseline` isn't.
#[test]
fn type_is_placed_by_a_baseline_a_variable_names() {
    let text = |attributes: &str| format!(r#"<text y="30" {attributes}>H</text>"#);
    let plain = baseline("", &text(""));
    let hanging = baseline("", &text(r#"dominant-baseline="hanging""#));
    assert!(hanging > plain + 1.0, "{hanging} {plain}");
    let root = ":root{--b:hanging}";
    for (name, without) in [("dominant-baseline", hanging), ("alignment-baseline", plain)] {
        assert_eq!(baseline(&format!("{root}text{{{name}:var(--b)}}"), &text("")), hanging, "{name} in a style sheet");
        assert_eq!(baseline(root, &text(&format!(r#"style="{name}:var(--b)""#))), hanging, "{name} in a style attribute");
        assert_eq!(baseline(root, &text(&format!(r#"{name}="var(--b)""#))), hanging, "{name} in an attribute of its own");
        let inside = |value: &str| format!(r#"<g {name}="hanging">{}</g>"#, text(&format!(r#"style="{name}:{value}""#)));
        assert_eq!(baseline("", &inside("var(--no)")), without, "{name} without a value");
        assert_eq!(baseline("", &inside("var(--no, initial)")), plain, "{name} with its initial value");
    }
}

#[test]
fn rules_in_an_xml_comment_are_not_read_and_root_is_in_any_case() {
    assert_eq!(drawn(":root{fill:red}<!-- :root{fill:blue} -->", &format!("{RECT}/>")).0, "red");
    assert_eq!(drawn(":ROOT{fill:red}", &format!("{RECT}/>")).0, "red");
    let twice = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" class="x" width="40" height="40"><style>svg:root:root{{fill:red}}svg.x{{fill:blue}}</style>{RECT}/></svg>"#
    );
    let doc = import_with_report(&twice).unwrap().0;
    assert_eq!(render_artboard(&doc).pixel(20, 20)[..3], [255, 0, 0], "each `:root` counts");
}

/// What can't be written: a value too large for each copy of an element, and two in one place.
#[test]
fn an_svg_whose_variables_cannot_be_written_opens_as_it_is() {
    const NOTE: &str = "CSS variables couldn't be worked out";
    let uses = r##"<use href="#r"/>"##.repeat(2048);
    let sheet = format!(":root{{--f:{}}}", "f".repeat(60 << 10));
    let body = format!(r#"{RECT} id="r" fill="red" style="font-family:var(--f)"/>{uses}"#);
    let large = svg(&sheet, &body);
    assert_eq!(import_with_report(&large).unwrap().1, [NOTE]);
    // A `font` that isn't worked out sets nothing.
    let text = r#"<text y="30" style="font-size:20px;font:var(--f)">H</text>"#;
    assert_eq!(type_style(&sheet, &format!("{body}{text}")).0, 20.0);
    let url = vectorcraft_svg::base64_encode(large.as_bytes());
    let image = format!(r#"<image width="40" height="40" href="data:image/svg+xml;base64,{url}"/>"#);
    assert_eq!(drawn("", &image), ("red", vec![NOTE.to_string()]), "in an SVG image");
    let entity = svg("", r#"<g style="--c:red">&r;</g><g style="--c:blue">&r;</g>"#);
    let entity = format!(r#"<!DOCTYPE svg [<!ENTITY r "<path fill='var(--c)' d='M0 0h1v1z'/>">]>{entity}"#);
    assert_eq!(import_with_report(&entity).unwrap().1, [NOTE]);
}

/// HTML isn't imported, so its variables aren't worked out: a box painted with one is still reported.
#[test]
fn html_painted_with_a_variable_is_reported_as_left_out() {
    let html = r#"<foreignObject width="40" height="40"><div xmlns="http://www.w3.org/1999/xhtml" class="box"/></foreignObject>"#;
    let sheet = ":root{--c:red;--bg:blue}.box{height:20px;background:var(--bg)}";
    let (color, warnings) = drawn(sheet, &format!(r#"{RECT} fill="var(--c)"/>{html}"#));
    assert_eq!(color, "red");
    assert!(warnings.len() == 1 && warnings[0].contains("foreignObject"), "{warnings:?}");
}
