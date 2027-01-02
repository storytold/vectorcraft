//! SVG import reads the art that `<use>` elements link to in other SVG files
//! (<https://www.w3.org/TR/SVG2/struct.html#UseElement>).

use std::path::Path;
use std::sync::Mutex;

use craft_svg::tree::draw::resvg;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, LinkInfo, NodeKind};
use vectorcraft_svg::{ImportOptions, MAX_ELEMENT_DEPTH, MAX_NESTED_SVG_READS, import_with, import_within};
use vectorcraft_testkit::raster::{Image, assert_similar, render_artboard};

const ONE_LEFT_OUT: &str = "1 use element was left out: the art it links to in another file wasn't read";

fn svg(body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="200" height="120">{body}</svg>"#)
}

/// What importing an SVG gave.
struct Opened {
    doc: Document,
    warnings: Vec<String>,
    /// The files asked for, in order, each as its folder's name and its own.
    asked: Vec<String>,
}

/// Import SVG text `text`, which is in a folder with `files`.
fn open(text: &str, files: &[(&str, String)]) -> Opened {
    open_in("/art", text, files)
}

fn open_in(folder: &str, text: &str, files: &[(&str, String)]) -> Opened {
    open_file(folder, None, text, files)
}

/// Import SVG text `text`, the SVG at the path `file` in `folder` when it has one, which is in a folder with `files`.
fn open_file(folder: &str, file: Option<&str>, text: &str, files: &[(&str, String)]) -> Opened {
    let asked = Mutex::new(vec![]);
    let read = |path: &str| {
        let path = Path::new(path);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let folder = path.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned();
        asked.lock().unwrap().push([folder, name].join("/"));
        let (_, text) = files.iter().find(|(file, _)| path.ends_with(*file))?;
        Some((text.clone().into_bytes(), LinkInfo::new(path.to_string_lossy().into_owned())))
    };
    let (doc, warnings) = import_with(text, &ImportOptions { folder: Some(folder), file, read: Some(&read) }).unwrap();
    Opened { doc, warnings, asked: asked.into_inner().unwrap() }
}

/// The fill and stroke of each path, in paint order.
fn paints(doc: &Document) -> Vec<(Paint, Paint)> {
    let mut out = vec![];
    doc.walk(|n| {
        if n.path_data().is_some() {
            out.push((n.appearance.fill_paint(), n.appearance.stroke_paint()));
        }
    });
    out
}

fn left_out(warnings: &[String]) -> Vec<&str> {
    warnings.iter().map(String::as_str).filter(|w| w.contains("left out")).collect()
}

fn rgb(r: u8, g: u8, b: u8) -> Paint {
    Paint::solid(Color::rgb8(r, g, b))
}

/// The SVG rendered by resvg on white at 1 px/pt.
fn resvg_render(svg: &str) -> Image {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).unwrap();
    let mut pixels = resvg::tiny_skia::Pixmap::new(200, 120).unwrap();
    pixels.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixels.as_mut());
    Image { width: 200, height: 120, rgba: pixels.data().to_vec() }
}

/// Two files that use one id and one class name each keep their own colors, and the type selector of the
/// SVG's style sheet doesn't reach the other file's art.
#[test]
fn ids_and_style_sheets_keep_to_their_file() {
    let body = r##"<style>.a{fill:#0000ff} rect{stroke:#00ff00}</style>
        <rect id="r" class="a" width="20" height="20"/><use href="other.svg#r" x="50"/><use href="#r" x="100"/>"##;
    let other = svg(r#"<style>.a{fill:#ff0000}</style><rect id="r" class="a" width="20" height="20"/>"#);
    let opened = open(&svg(body), &[("other.svg", other)]);
    let own = (rgb(0, 0, 255), rgb(0, 255, 0));
    assert_eq!(paints(&opened.doc), [own.clone(), (rgb(255, 0, 0), Paint::None), own]);
    assert!(opened.warnings.is_empty(), "{:?}", opened.warnings);
}

/// Empty and padded stylesheet types leave linked art visible and leave local paint alone.
#[test]
fn ignored_stylesheet_types_allow_linked_art() {
    let files = [("other.svg", svg(r##"<rect id="r" width="9" height="9" fill="#0000ff"/>"##))];
    for kind in ["", " text/css "] {
        let text = svg(&format!(
            r##"<style type="{kind}">rect{{fill:#00ff00}}</style>
            <rect width="9" height="9" fill="#ff0000"/><use href="other.svg#r" x="20"/>"##
        ));
        let opened = open(&text, &files);
        assert_eq!(paints(&opened.doc), [(rgb(255, 0, 0), Paint::None), (rgb(0, 0, 255), Paint::None)], "{kind:?}");
        assert!(left_out(&opened.warnings).is_empty(), "{:?}", opened.warnings);
    }
}

/// The art looks as it does in one file, with the gradient, the clip path and the `<use>` of its own
/// file, though the SVG has others with the same ids.
#[test]
fn linked_art_keeps_the_resources_of_its_file() {
    let own = r##"<linearGradient id="g"><stop stop-color="#0f0"/><stop offset="1" stop-color="#0f0"/></linearGradient>
        <clipPath id="c"><rect width="5" height="5"/></clipPath><path id="dot" d="M0 0h5v5z"/>
        <rect y="100" width="20" height="20" fill="url(#g)"/>"##;
    let art = |gradient: &str, clip: &str, dot: &str| {
        let defs = format!(
            r##"<defs><linearGradient id="{gradient}"><stop stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient>
            <clipPath id="{clip}"><circle cx="40" cy="40" r="30"/></clipPath><rect id="{dot}" width="20" height="20"/></defs>"##
        );
        let badge = format!(
            r##"<g id="badge"><rect width="80" height="80" fill="url(#{gradient})" style="clip-path:url( '#{clip}' )"/>
            <use xlink:href="#{dot}" x="90" fill="green"/></g>"##
        );
        format!("{defs}{badge}")
    };
    let text = svg(&format!(r##"{own}<use href="other.svg#badge" x="10" y="10"/>"##));
    let opened = open(&text, &[("other.svg", svg(&art("g", "c", "dot")))]);
    assert!(opened.warnings.is_empty(), "{:?}", opened.warnings);
    let one_file = svg(&format!(r##"{own}<defs>{}</defs><use href="#badge" x="10" y="10"/>"##, art("g2", "c2", "dot2")));
    assert_similar(&render_artboard(&opened.doc), &resvg_render(&one_file), 24.0, 0.003);
}

/// Linked art inherits from the `<use>`, not from the elements around it in its file. A pattern inherits
/// from those around it, and nothing from the SVG's root.
#[test]
fn linked_art_inherits_from_the_use_and_its_patterns_from_their_file() {
    let other = r##"<svg xmlns="http://www.w3.org/2000/svg" fill="#ff0000"><rect id="plain" width="20" height="20"/>
        <g fill="#0000ff"><pattern id="dots" width="10" height="10" patternUnits="userSpaceOnUse"><rect width="10" height="10"/></pattern></g>
        <rect id="dotted" width="20" height="20" fill="url(#dots)"/></svg>"##;
    let text = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120" fill="none"><g fill="#00ff00"><use href="other.svg#plain"/></g>
        <use href="other.svg#dotted" x="50"/></svg>"##;
    let opened = open(text, &[("other.svg", other.to_string())]);
    let fills: Vec<Paint> = paints(&opened.doc).into_iter().map(|(fill, _)| fill).collect();
    let [plain, Paint::Pattern { pattern, .. }] = &fills[..] else { panic!("{fills:?}") };
    assert_eq!((plain, pattern.as_str()), (&rgb(0, 255, 0), "dots"));
    let mut tiles = vec![];
    for art in &opened.doc.patterns[0].art {
        art.walk(&mut |n| {
            if n.path_data().is_some() && !n.appearance.fill_paint().is_none() {
                tiles.push(n.appearance.fill_paint());
            }
        });
    }
    assert_eq!(tiles, [rgb(0, 0, 255)]);
}

#[test]
fn linked_text_takes_type_properties_from_the_use_or_its_own_resource() {
    let other = svg(r##"<pattern id="tile" patternUnits="userSpaceOnUse" width="100" height="80">
        <text y="20">Default</text><g font-size="18" font-family="serif"><text y="50">Styled</text></g></pattern>
        <rect id="r" width="100" height="80" fill="url(#tile)"/><text id="t" y="110">Shown</text>"##);
    let body = r##"<use href="other.svg#r"/><use href="other.svg#t" font-size="22" font-family="monospace"/>"##;
    let text = svg(body).replacen("<svg ", "<svg style='font-size:48px;font-family:sans-serif' ", 1);
    let files = [("other.svg", other)];
    let opened = open(&text, &files);
    let default = open(&svg(body), &files);
    let mut shown = vec![];
    opened.doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            shown.extend(t.runs.iter().map(|r| r.style.size));
        }
    });
    assert_eq!(shown, [22.0]);
    let tile_styles = |doc: &Document| {
        let mut styles = vec![];
        for art in &doc.patterns[0].art {
            art.walk(&mut |n| {
                if let NodeKind::Text(t) = &n.kind {
                    styles.extend(t.runs.iter().map(|r| (r.style.size, r.style.font_family.clone())));
                }
            });
        }
        styles
    };
    let styles = tile_styles(&opened.doc);
    assert_eq!(styles, tile_styles(&default.doc));
    assert_eq!(styles.iter().map(|(size, _)| *size).collect::<Vec<_>>(), [12.0, 18.0]);
}

/// A `<use>` of another file's `<symbol>` becomes an instance of a symbol with that symbol's name.
#[test]
fn a_symbol_of_another_file_keeps_its_name() {
    let other = svg(r##"<symbol id="leaf" overflow="visible"><rect width="20" height="20" fill="#ff0000"/></symbol>"##);
    let opened = open(&svg(r##"<use href="other.svg#leaf"/><use href="other.svg#leaf" x="50"/>"##), &[("other.svg", other)]);
    let names: Vec<&str> = opened.doc.symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["leaf"]);
    let mut instances = 0;
    opened.doc.walk(|n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
    assert_eq!((instances, opened.asked), (2, vec!["art/other.svg".to_string()]));
}

/// A placed symbol brings in its linked art, and an unused symbol leaves its file unread.
#[test]
fn only_the_placed_symbol_reads_linked_art() {
    let text = svg(r##"<defs><symbol id="unused"><use href="unused.svg#r"/></symbol>
        <symbol id="badge" overflow="visible"><use href="badge.svg#r"/></symbol></defs><use href="#badge"/>"##);
    let rect = svg(r##"<rect id="r" width="9" height="9" fill="#0000ff"/>"##);
    let opened = open(&text, &[("unused.svg", rect.clone()), ("badge.svg", rect)]);
    assert_eq!(opened.asked, ["art/badge.svg"]);
    assert_eq!(opened.doc.symbols.len(), 1);
    let badge = &opened.doc.symbols[0];
    assert_eq!(badge.name, "badge");
    let mut fills = vec![];
    badge.art.walk(&mut |n| {
        if n.path_data().is_some() {
            fills.push(n.appearance.fill_paint());
        }
    });
    assert_eq!(fills, [rgb(0, 0, 255)]);
}

/// The links of a linked file are found in its own folder, and a file that several of them lead to is read
/// once.
#[test]
fn links_in_a_linked_file_start_in_its_folder() {
    let sheet = svg(r##"<g id="a"><image href="100%25%20dot.png" width="9" height="9"/><use href="more.svg#b"/><use href="./more.svg#c"/></g>"##);
    let more = svg(r#"<rect id="b" width="9" height="9"/><rect id="c" width="5" height="5"/>"#);
    let opened = open(&svg(r##"<use href="img/sheet.svg#a"/>"##), &[("sheet.svg", sheet), ("more.svg", more)]);
    assert_eq!(opened.asked, ["img/sheet.svg", "img/more.svg", "img/100% dot.png"]);
    assert_eq!(paints(&opened.doc).len(), 2, "{:?}", opened.warnings);
}

/// A copied group skips unused definitions and draws the shape it references from its defs once.
#[test]
fn a_copied_group_only_takes_definitions_it_references() {
    let sheet = svg(r##"<g id="group">
        <defs><rect id="dot" width="9" height="9"/><use href="unused-defs.svg#a"/></defs>
        <symbol id="unused"><use href="unused-symbol.svg#a"/></symbol>
        <pattern id="tile" width="1" height="1"><use href="unused-pattern.svg#a"/></pattern>
        <use href="#dot" x="20"/>
        </g>"##);
    let opened = open(&svg(r##"<use href="sheet.svg#group"/>"##), &[("sheet.svg", sheet)]);
    assert_eq!(opened.asked, ["art/sheet.svg"]);
    assert_eq!(paints(&opened.doc).len(), 1);
    assert!(opened.warnings.is_empty(), "{:?}", opened.warnings);
}

/// Links to elements a use cannot show count as left out while a link to a shape still draws.
#[test]
fn linked_elements_that_a_use_cannot_show_are_left_out() {
    let sheet = svg(r#"<title id="title">Sheet</title><linearGradient id="gradient"/><clipPath id="clip"/>
        <defs id="defs"/><rect id="shape" width="9" height="9"/>"#);
    let files = [("sheet.svg", sheet)];
    for id in ["title", "gradient", "clip", "defs"] {
        let body = format!(r##"<use href="sheet.svg#{id}"/><use href="sheet.svg#shape"/>"##);
        let opened = open(&svg(&body), &files);
        assert_eq!(paints(&opened.doc).len(), 1, "{id}");
        assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT], "{id}");
    }
}

/// Files whose art leads back to itself show it once.
#[test]
fn a_circle_across_files_stops_where_it_leads_back() {
    let linking = |other: &str| svg(&format!(r##"<g id="a"><rect width="9" height="9"/><use href="{other}#a" x="10"/></g>"##));
    let files = [("one.svg", linking("two.svg")), ("two.svg", linking("one.svg")), ("self.svg", linking("self.svg")), ("local.svg", linking(""))];
    for (file, shapes) in [("one.svg", 2), ("self.svg", 1), ("local.svg", 1)] {
        let opened = open(&svg(&format!(r##"<use href="{file}#a"/><rect width="5" height="5"/>"##)), &files);
        assert_eq!(paints(&opened.doc).len(), shapes + 1, "{file}");
        assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT], "{file}");
        assert_eq!(opened.asked.len(), shapes, "{file}: each file is read once");
    }
}

#[test]
fn a_circle_across_files_can_close_through_a_group() {
    let one = svg(r##"<g id="group"><rect width="5" height="5"/><use id="first" href="two.svg#second"/></g>"##);
    let two = svg(r##"<g id="second"><rect width="9" height="9"/><use href="one.svg#group" x="10"/></g>"##);
    let opened = open(&svg(r##"<use href="one.svg#first"/>"##), &[("one.svg", one), ("two.svg", two)]);
    assert_eq!(paints(&opened.doc).len(), 1);
    assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT]);
}

/// The widths of the paths, in paint order. Each of them draws or clips.
fn widths(doc: &Document) -> Vec<i64> {
    let mut out = vec![];
    doc.walk(|n| {
        if let Some(bounds) = n.path_data().and_then(|path| path.bounds()) {
            let draws = n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke();
            assert!(draws || n.is_clipping_path(), "a path neither draws nor clips");
            out.push(bounds.width().round() as i64);
        }
    });
    out
}

/// Empty groups take no objects from the cap, so the icon can fit even when the drawing does not.
#[test]
fn linked_art_fits_by_imported_objects() {
    let cap = 8;
    let empty = "<g/>".repeat(cap + 1);
    let text = svg(&format!(r##"{empty}<use href="large.svg#art"/><use href="icon.svg#r"/>"##));
    let drawing = svg(&format!(r#"<g id="art">{}</g>"#, r#"<rect width="20" height="8"/>"#.repeat(cap + 1)));
    let icon = svg(&rect(6));
    let (doc, warnings) = open_within(&text, &[("large.svg", drawing), ("icon.svg", icon)], cap);
    assert_eq!(widths(&doc), [6]);
    assert_eq!(left_out(&warnings), [ONE_LEFT_OUT]);
}

/// The small icon fits within the bounded search even when many larger pieces of art are linked before it.
#[test]
fn small_linked_art_fits_after_many_larger_links() {
    let cap = 8;
    let rectangles = r#"<rect width="20" height="8"/>"#.repeat(cap + 1);
    let drawing: String = (0..100).map(|i| format!(r#"<g id="art{i}">{rectangles}</g>"#)).collect();
    let uses: String = (0..100).map(|i| format!(r##"<use href="large.svg#art{i}"/>"##)).collect();
    let text = svg(&format!(r##"{uses}<use href="icon.svg#r"/>"##));
    let (doc, warnings) = open_within(&text, &[("large.svg", svg(&drawing)), ("icon.svg", svg(&rect(6)))], cap);
    assert_eq!(widths(&doc), [6]);
    assert_eq!(left_out(&warnings), ["100 use elements were left out: the art they link to in another file wasn't read"]);
}

/// Import an SVG in a folder with `files`, within the given object cap.
fn open_within(text: &str, files: &[(&str, String)], cap: usize) -> (Document, Vec<String>) {
    let read = |path: &str| {
        let path = Path::new(path);
        let (_, art) = files.iter().find(|(file, _)| path.ends_with(*file))?;
        Some((art.as_bytes().to_vec(), LinkInfo::new(path.to_string_lossy().into_owned())))
    };
    let opts = ImportOptions { folder: Some("/art"), file: None, read: Some(&read) };
    import_within(text, &opts, cap).unwrap()
}

/// A rectangle `width` wide with id `r`.
fn rect(width: u32) -> String {
    format!(r#"<rect id="r" width="{width}" height="8"/>"#)
}

/// Only the branch of a `<switch>` that is drawn has its files read. A `<use>` still shows an element of another
/// branch, before or after the drawn one.
#[test]
fn a_linked_switch_reads_only_the_chosen_branch_and_referenced_art() {
    let drawn = r#"<rect width="8" height="8"/>"#;
    let undrawn = r##"<use href="unused.svg#r"/><rect id="extra" width="16" height="8"/>"##;
    for branches in [format!("{drawn}<g>{undrawn}</g>"), format!(r#"<g requiredExtensions="unsupported">{undrawn}</g>{drawn}"#)] {
        let sheet = svg(&format!(r##"<g id="group"><switch>{branches}</switch><use href="#extra" x="20"/></g>"##));
        let opened = open(&svg(r##"<use href="sheet.svg#group"/>"##), &[("sheet.svg", sheet), ("unused.svg", svg(&rect(24)))]);
        assert_eq!(opened.asked, ["art/sheet.svg"]);
        assert_eq!(widths(&opened.doc), [8, 16]);
        assert!(left_out(&opened.warnings).is_empty(), "{:?}", opened.warnings);
    }
}

#[test]
fn an_undrawn_linked_switch_branch_can_warn_about_html_content() {
    let sheet =
        svg(r#"<switch id="art"><g requiredFeatures="unsupported"><foreignObject width="9" height="9">text</foreignObject></g><g/></switch>"#);
    let opened = open(&svg(r##"<use href="sheet.svg#art"/>"##), &[("sheet.svg", sheet)]);
    assert_eq!(left_out(&opened.warnings), ["1 object with HTML content (foreignObject) was left out"]);
}

/// The image files of a `<switch>` branch copied only for the warning about HTML content aren't read, nor are
/// those of its filters. An image of the branch that a `<use>` shows is read.
#[test]
fn the_images_of_an_undrawn_switch_branch_beside_html_content_are_not_read() {
    let html = r#"<foreignObject width="9" height="9">text</foreignObject>"#;
    let image = r#"<image id="i" href="unused.svg" width="9" height="9"/>"#;
    let filtered = r##"<filter id="f"><feImage href="unused.svg"/></filter><rect width="9" height="9" filter="url(#f)"/>"##;
    let html_left_out = "1 object with HTML content (foreignObject) was left out";
    for (branches, more, asked, warnings) in [
        (format!(r#"<g requiredFeatures="unsupported">{html}{image}{filtered}</g><g/>"#), "", &["art/sheet.svg"][..], &[html_left_out][..]),
        (format!(r#"<g requiredFeatures="unsupported">{image}</g>{html}<g/>"#), "", &["art/sheet.svg"], &[]),
        (
            format!(r#"<g requiredFeatures="unsupported">{html}{image}</g><g/>"#),
            r##"<use href="#i"/>"##,
            &["art/sheet.svg", "art/unused.svg"],
            &[html_left_out],
        ),
    ] {
        let sheet = svg(&format!(r#"<g id="art"><switch>{branches}</switch>{more}</g>"#));
        let opened = open(&svg(r##"<use href="sheet.svg#art"/>"##), &[("sheet.svg", sheet), ("unused.svg", svg(&rect(8)))]);
        assert_eq!(opened.asked, asked);
        assert_eq!(left_out(&opened.warnings), warnings, "{asked:?}");
    }
}

/// The image of such a branch is read when the last of the files that are followed shows it.
#[test]
fn an_image_of_an_undrawn_switch_branch_that_the_last_file_shows_is_read() {
    let html = r#"<foreignObject width="9" height="9">text</foreignObject>"#;
    let sheet =
        format!(r#"<switch id="art"><g requiredFeatures="unsupported">{html}<image id="i" href="shown.svg" width="9" height="9"/></g><g/></switch>"#);
    let to = |link: &str| svg(&format!(r#"<use id="a" href="{link}"/>"#));
    let files = [
        ("one.svg", to("two.svg#a")),
        ("two.svg", to("three.svg#a")),
        ("three.svg", to("four.svg#a")),
        ("four.svg", to("sheet.svg#i")),
        ("sheet.svg", svg(&sheet)),
        ("shown.svg", svg(&rect(8))),
    ];
    let opened = open(&svg(r#"<use href="sheet.svg#art"/><use href="one.svg#a"/>"#), &files);
    assert_eq!(opened.asked, ["sheet", "one", "two", "three", "four", "shown"].map(|name| format!("art/{name}.svg")));
    assert_eq!(widths(&opened.doc).len(), 1);
}

#[test]
fn a_circle_through_an_undrawn_switch_branch_leaves_nothing_out() {
    let main = svg(r##"<use href="two.svg#b"/><g id="a"><rect width="8" height="8"/><use href="two.svg#b" x="20"/></g>"##);
    let two = svg(r##"<g id="b"><rect width="16" height="8"/><switch>
        <rect width="24" height="8"/><use href="main.svg#a"/>
        </switch></g>"##);
    let opened = open(&main, &[("main.svg", main.clone()), ("two.svg", two)]);
    assert_eq!(opened.asked, ["art/two.svg"]);
    assert_eq!(widths(&opened.doc), [16, 24, 8, 16, 24]);
    assert!(left_out(&opened.warnings).is_empty(), "{:?}", opened.warnings);
}

/// Each `<use>` of a group around it is left out and counted, and the art of another file still shows.
#[test]
fn each_use_of_a_group_around_it_is_left_out() {
    let one = svg(&format!(r##"<g id="group"><g id="first"><use href="#group"/><use href="#group"/>{}</g></g>"##, rect(8)));
    let files = [("one.svg", one), ("other.svg", svg(&rect(16)))];
    let opened = open(&svg(r##"<use href="one.svg#first"/><use href="other.svg#r" y="20"/>"##), &files);
    assert_eq!(widths(&opened.doc), [8, 16]);
    assert_eq!(left_out(&opened.warnings), ["2 use elements were left out: the art they link to in another file wasn't read"]);
}

/// Two ways lead from an element back to the group around it. Both show their art, and each is cut where it
/// leads back.
#[test]
fn two_ways_back_to_a_group_are_both_cut() {
    let one = svg(r##"<g id="group"><g id="first"><use href="two.svg#s1"/><use href="two.svg#s2"/></g></g>"##);
    let back = |id: &str, width: u32| format!(r##"<g id="{id}">{}<use href="one.svg#group"/></g>"##, rect(width));
    let files = [("one.svg", one), ("two.svg", svg(&(back("s1", 8) + &back("s2", 16)))), ("other.svg", svg(&rect(24)))];
    let opened = open(&svg(r##"<use href="one.svg#first"/><use href="other.svg#r" y="20"/>"##), &files);
    assert_eq!(widths(&opened.doc), [8, 16, 24]);
    assert_eq!(left_out(&opened.warnings), ["2 use elements were left out: the art they link to in another file wasn't read"]);
}

/// An element in the `<defs>` of a group leads back to the group, which is written around it.
#[test]
fn a_circle_through_the_definitions_of_a_group_is_cut() {
    let one = svg(&format!(r##"<g id="group">{}<defs><g id="first">{}<use href="two.svg#second"/></g></defs></g>"##, rect(8), rect(16)));
    let files = [("one.svg", one), ("two.svg", svg(r##"<use id="second" href="one.svg#group"/>"##)), ("other.svg", svg(&rect(24)))];
    let opened = open(&svg(r##"<use href="one.svg#first"/><use href="other.svg#r" y="20"/>"##), &files);
    assert_eq!(widths(&opened.doc), [16, 24]);
    assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT]);
}

/// Two groups of an SVG link to each other through the name of its own file. The first shows the second, which
/// leaves out the link back.
#[test]
fn a_circle_through_the_own_file_is_cut() {
    let text = svg(&format!(
        r##"<g id="a">{}<use href="own.svg#b"/></g><g id="b">{}<use href="own.svg#a"/></g><use href="other.svg#r"/>"##,
        rect(8),
        rect(16)
    ));
    let opened = open(&text, &[("own.svg", text.clone()), ("other.svg", svg(&rect(24)))]);
    assert_eq!(widths(&opened.doc), [8, 16, 16, 24]);
    assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT]);
}

/// The first drawn group shows both rectangles, and the second group leaves out its link back.
#[test]
fn a_circle_through_definitions_is_cut_in_drawing_order() {
    let group = |id: &str, width: u32, to: &str| format!(r#"<g id="{id}"><rect width="{width}" height="8"/><use href="{to}"/></g>"#);
    let drawing = r##"<use href="#a"/><use href="#b"/>"##;
    let groups = |file: &str| group("b", 16, &format!("{file}#a")) + &group("a", 8, &format!("{file}#b"));
    let text = svg(&format!("<defs>{}</defs>{drawing}", groups("own.svg")));
    let opened = open(&text, &[("own.svg", text.clone())]);
    assert_eq!(widths(&opened.doc), [8, 16, 16]);
    assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT]);

    let defs = r##"<defs><g id="b"><use href="other.svg#b"/></g><g id="a"><use href="other.svg#a"/></g></defs>"##;
    let other = svg(&format!("<defs>{}</defs>", groups("other.svg")));
    let opened = open(&svg(&format!("{defs}{drawing}")), &[("other.svg", other)]);
    assert_eq!(widths(&opened.doc), [8, 16, 16]);
    assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT]);
}

/// Another file links back to the SVG's own art, to the group with the link to it or to one around that. The link
/// back is left out. When the other file's art is drawn first, it shows the SVG's group, whose link is the one
/// that leads back.
#[test]
fn a_circle_through_another_file_and_the_own_one_is_cut() {
    let a = format!(r##"<g id="a">{}<use href="two.svg#b"/></g>"##, rect(8));
    let around = format!(r##"<g id="around">{a}</g>"##);
    let after = format!(r##"<use href="two.svg#b"/>{a}"##);
    let hidden = format!(r##"<defs>{a}</defs><use href="two.svg#b"/>"##);
    let cases = [(&a, "a", vec![8, 16]), (&around, "around", vec![8, 16]), (&after, "a", vec![16, 8, 8]), (&hidden, "a", vec![16, 8])];
    for (body, back, expected) in cases {
        let text = svg(body);
        let two = svg(&format!(r##"<g id="b">{}<use href="main.svg#{back}"/></g>"##, rect(16)));
        let opened = open(&text, &[("main.svg", text.clone()), ("two.svg", two)]);
        assert_eq!(widths(&opened.doc), expected, "{body}");
        assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT], "{body}");
        assert_eq!(opened.asked, ["art/two.svg", "art/main.svg"], "{body}");
    }
}

/// Art in the SVG's `<defs>` that only another file shows brings in its own links, also at the last of the four
/// files. From there a link to a fifth file is left out, and one within the SVG is followed.
#[test]
fn other_files_show_the_own_art_with_its_links() {
    let link = |id: &str, width: u32, to: &str| format!(r##"<g id="{id}">{}<use href="{to}"/></g>"##, rect(width));
    let hidden = |to: &str| format!("<defs>{}</defs>", link("hidden", 8, to));
    let files = |text: &str| {
        [
            ("main.svg", text.to_string()),
            ("1.svg", svg(&link("a", 1, "2.svg#a"))),
            ("2.svg", svg(&link("a", 2, "3.svg#a"))),
            ("3.svg", svg(&link("a", 3, "main.svg#hidden"))),
            ("leaf.svg", svg(&rect(24))),
        ]
    };
    let text = svg(&format!(r##"{}<use href="3.svg#a"/>"##, hidden("leaf.svg#r")));
    let opened = open(&text, &files(&text));
    assert_eq!(widths(&opened.doc), [3, 8, 24]);
    assert!(opened.warnings.is_empty(), "{:?}", opened.warnings);

    let leaf = r#"<defs><rect id="leaf" width="4" height="8"/></defs>"#;
    for (to, shown, count) in [("leaf.svg#r", vec![1, 2, 3, 8], 1), ("main.svg#leaf", vec![1, 2, 3, 8, 4], 0)] {
        let text = svg(&format!(r##"{leaf}{}<use href="1.svg#a"/>"##, hidden(to)));
        let opened = open(&text, &files(&text));
        assert_eq!(widths(&opened.doc), shown, "{to}");
        assert_eq!(left_out(&opened.warnings), vec![ONE_LEFT_OUT; count], "{to}");
        assert_eq!(opened.asked, ["art/1.svg", "art/2.svg", "art/3.svg", "art/main.svg"], "{to}");
    }
}

/// usvg reads nothing in a `<foreignObject>` and draws no marker inside itself, so a way back through either is
/// no circle.
#[test]
fn a_way_back_that_is_not_drawn_leaves_nothing_out() {
    let foreign = format!(r##"<g id="a"><use href="own.svg#b"/></g><g id="b">{}<foreignObject><use href="#a"/></foreignObject></g>"##, rect(8));
    let marker = r##"<marker id="m"><use href="own.svg#p"/></marker><path id="p" d="M0 0h8v8z" marker-end="url(#m)"/>"##;
    for body in [foreign.as_str(), marker] {
        let text = svg(body);
        let opened = open(&text, &[("own.svg", text.clone())]);
        assert_eq!(widths(&opened.doc).first(), Some(&8), "{body}");
        assert!(!opened.warnings.iter().any(|w| w == ONE_LEFT_OUT), "{body}: {:?}", opened.warnings);
    }
}

/// A circle through a marker and a pattern is cut, and the art of another file still shows.
#[test]
fn a_circle_through_a_marker_and_a_pattern_is_cut() {
    let one = svg(r##"<pattern id="pat" width="4" height="4" patternUnits="userSpaceOnUse"><use href="two.svg#p"/></pattern>
        <path id="a" d="M0 0h8v8z" fill="url(#pat)"/>"##);
    let two = svg(r##"<marker id="m"><use href="one.svg#a"/></marker><path id="p" d="M0 0h4v4z" marker-end="url(#m)"/>"##);
    let files = [("one.svg", one), ("two.svg", two), ("other.svg", svg(&rect(24)))];
    let opened = open(&svg(r##"<use href="one.svg#a"/><use href="other.svg#r" y="20"/>"##), &files);
    let shown = widths(&opened.doc);
    assert_eq!((shown.first(), shown.last()), (Some(&8), Some(&24)));
    assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT]);
}

/// An element that isn't drawn, but is around the art copied, is written around it: a circle through it is cut.
#[test]
fn a_circle_through_an_element_that_is_not_drawn_is_cut() {
    let body = format!(r##"<g id="group">{}<defs><foreignObject><g id="first"><use href="two.svg#u"/></g></foreignObject></defs></g>"##, rect(8));
    let files = [("one.svg", svg(&body)), ("two.svg", svg(r##"<use id="u" href="one.svg#group"/>"##)), ("other.svg", svg(&rect(24)))];
    let opened = open(&svg(r##"<use href="one.svg#first"/><use href="other.svg#r"/>"##), &files);
    assert_eq!(widths(&opened.doc), [24]);
    assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT]);
}

/// An entity repeats a link that is in a circle at one place and not at the other. The two share one text, so
/// both are left out.
#[test]
fn a_link_repeated_by_an_entity_is_left_out_everywhere() {
    let body = format!(r##"<g id="a">{}&u;</g>&u;"##, rect(8));
    let text = format!(r##"<!DOCTYPE svg [<!ENTITY u '<use href="own.svg#a" x="20"/>'>]>{}"##, svg(&body));
    let opened = open(&text, &[("own.svg", text.clone())]);
    assert_eq!(widths(&opened.doc), [8]);
    assert_eq!(left_out(&opened.warnings), ["2 use elements were left out: the art they link to in another file wasn't read"]);
}

/// A link of an `<a>` in another file doesn't name the art of the imported SVG with the same id.
#[test]
fn a_hidden_layer_stays_beside_a_link_with_its_id() {
    let text = svg(&format!(r##"<g id="layer" display="none">{}</g><use href="icons.svg#a"/>"##, rect(8)));
    let icons = svg(&format!(r##"<g id="a"><a href="#layer">{}</a></g>"##, rect(16)));
    let opened = open(&text, &[("icons.svg", icons)]);
    assert_eq!(widths(&opened.doc), [8, 16]);
}

/// An effect made of a filter of another file has the filter's own id as its name, whatever label the filter
/// has, and as much of a longer one as a name may have (255 characters).
#[test]
fn a_filter_of_another_file_keeps_its_name() {
    let (long, longest) = ("R".repeat(300), "R".repeat(255));
    for (id, label, name) in [("Rough", "", "Rough"), ("Rough", r#"data-name="""#, "Rough"), (&long, "", &longest)] {
        let filter = format!(r#"<filter id="{id}" {label}><feTurbulence baseFrequency="0.05"/></filter>"#);
        let other = svg(&format!(r##"{filter}<rect id="r" width="9" height="9" filter="url(#{id})"/>"##));
        let opened = open(&svg(r##"<use href="other.svg#r"/>"##), &[("other.svg", other)]);
        let mut names = vec![];
        opened.doc.walk(|n| names.extend(n.appearance.effects.iter().map(|e| e.params["name"].as_str().unwrap_or_default().to_string())));
        assert_eq!(names, [name], "{label}");
    }
}

/// The files of art whose conditions fail aren't read, in the drawing or in another file, so they don't use
/// up how many may be read.
#[test]
fn art_whose_conditions_fail_reads_no_files() {
    let missing: String = (0..MAX_NESTED_SVG_READS).map(|i| format!(r##"<use href="{i}.svg#a"/>"##)).collect();
    let rejected = format!(r##"<g id="g" requiredExtensions="unsupported">{missing}</g><use href="#g"/>"##);
    let rect = svg(r#"<rect id="a" width="9" height="9"/>"#);
    // The pattern that such type and its spans are painted with isn't read either.
    let painted = r##"<text requiredExtensions="unsupported" fill="url(#p)">a<tspan stroke="url(#p)">b</tspan></text>"##;
    let rejected = format!(r##"<pattern id="p" width="9" height="9">{missing}</pattern>{painted}{rejected}"##);
    let sheet = svg(&format!(r##"<g id="art">{rejected}<use href="more.svg#a"/></g>"##));
    let files = [("more.svg", rect), ("sheet.svg", sheet)];
    for (text, asked) in [
        (svg(&format!(r##"{rejected}<use href="more.svg#a"/>"##)), &["art/more.svg"][..]),
        (svg(r##"<use href="sheet.svg#art"/>"##), &["art/sheet.svg", "art/more.svg"]),
    ] {
        let opened = open(&text, &files);
        assert_eq!(opened.asked, asked);
        assert_eq!(paints(&opened.doc).len(), 1, "{asked:?}");
        assert!(left_out(&opened.warnings).is_empty(), "{:?}", opened.warnings);
    }
    // Art with HTML content is copied for the warning about that, but its files aren't read either.
    let html = r#"<foreignObject width="9" height="9">text</foreignObject>"#;
    let undrawn = format!(r#"<g requiredFeatures="unsupported">{html}{missing}</g>"#);
    let drawn = r##"<g><use href="more.svg#a"/></g>"##;
    // What a `<switch>` draws stands in for the HTML content.
    for (art, warnings) in [
        (format!("{undrawn}{drawn}"), &["1 object with HTML content (foreignObject) was left out"][..]),
        (format!("<switch>{undrawn}{drawn}</switch>"), &[]),
    ] {
        let sheet = svg(&format!(r#"<g id="art">{art}</g>"#));
        let more = svg(r#"<rect id="a" width="9" height="9"/>"#);
        let opened = open(&svg(r##"<use href="sheet.svg#art"/>"##), &[("sheet.svg", sheet), ("more.svg", more)]);
        assert_eq!(opened.asked, ["art/sheet.svg", "art/more.svg"]);
        assert_eq!(paints(&opened.doc).len(), 1, "{warnings:?}");
        assert_eq!(left_out(&opened.warnings), warnings);
    }
}

/// Art whose conditions fail draws nothing with the paint of the group around it, so the files of that paint
/// aren't read. A pattern in the same group, which inherits that paint, still reads them, whichever comes first.
#[test]
fn the_paint_around_art_whose_conditions_fail_reads_no_files() {
    let pattern = |id: &str, art: &str| format!(r#"<pattern id="{id}" patternUnits="userSpaceOnUse" width="9" height="9">{art}</pattern>"#);
    let paint = pattern("paint", r#"<use href="more.svg#a"/>"#);
    let tile = pattern("tile", r#"<rect width="5" height="5"/>"#);
    let (hidden, shown) = (r##"<use href="sheet.svg#hidden"/>"##, r##"<use href="sheet.svg#shown"/>"##);
    for art in [
        r#"<text id="hidden" y="20" requiredExtensions="unsupported">a<tspan>b</tspan></text>"#,
        r#"<rect id="hidden" width="20" height="20" requiredExtensions="unsupported"/>"#,
    ] {
        let rect = r##"<rect id="shown" width="20" height="20" fill="url(#tile)"/>"##;
        let sheet = svg(&format!(r##"{paint}<g fill="url(#paint)">{art}{tile}</g>{rect}"##));
        let files = [("sheet.svg", sheet), ("more.svg", svg(r#"<rect id="a" width="9" height="9"/>"#))];
        for (uses, asked, painted) in [
            (hidden.to_string(), &["art/sheet.svg"][..], 0),
            (format!("{hidden}{shown}"), &["art/sheet.svg", "art/more.svg"], 1),
            (format!("{shown}{hidden}"), &["art/sheet.svg", "art/more.svg"], 1),
        ] {
            let opened = open(&svg(&format!(r#"<rect width="5" height="5"/>{uses}"#)), &files);
            assert_eq!(opened.asked, asked, "{art} {uses}");
            let fills: Vec<Paint> = paints(&opened.doc).into_iter().map(|(fill, _)| fill).collect();
            assert_eq!(fills.len(), 1 + painted, "{art} {uses}: {fills:?}");
            assert_eq!(fills.iter().filter(|fill| matches!(fill, Paint::Pattern { .. })).count(), painted, "{art} {uses}: {fills:?}");
        }
    }
}

/// Art of another file that isn't displayed reads no files, so it doesn't use up how many may be read, but a
/// link into it still shows what it leads to.
#[test]
fn undisplayed_linked_art_reads_no_files() {
    let missing: String = (0..MAX_NESTED_SVG_READS).map(|i| format!(r##"<use href="{i}.svg#a"/>"##)).collect();
    let shown = r##"<use href="more.svg#a"/>"##;
    let link = r##"<use href="sheet.svg#art"/>"##;
    let hidden_link = r##"<use href="sheet.svg#hidden"/><use href="sheet.svg#art"/>"##;
    for (what, uses, art) in [
        ("a group", link, format!(r##"<g id="art">{shown}<g display="none">{missing}</g></g>"##)),
        ("a style", link, format!(r##"<g id="art">{shown}<g style="display:none">{missing}</g></g>"##)),
        ("a use", link, format!(r##"<defs><g id="g" display="none">{missing}</g></defs><g id="art">{shown}<use href="#g"/></g>"##)),
        ("a link", hidden_link, format!(r##"<g id="hidden" display="none">{missing}</g><g id="art">{shown}</g>"##)),
        ("art in it", link, format!(r##"<g id="art"><g display="none"><g id="in">{shown}</g>{missing}</g><use href="#in"/></g>"##)),
        // usvg replaces an `!important` value by no later one, so this group shows.
        ("an important display", link, format!(r##"<g id="art" style="display:inline!important;display:none!important">{shown}</g>"##)),
    ] {
        let more = svg(r#"<rect id="a" width="9" height="9"/>"#);
        let opened = open(&svg(uses), &[("sheet.svg", svg(&art)), ("more.svg", more)]);
        assert_eq!(opened.asked, ["art/sheet.svg", "art/more.svg"], "{what}");
        assert_eq!(paints(&opened.doc).len(), 1, "{what}");
        assert!(left_out(&opened.warnings).is_empty(), "{what}: {:?}", opened.warnings);
    }
}

/// A link in the fourth file to art in a hidden group of the first one shows it, though no fifth file is read.
#[test]
fn the_last_file_shows_art_in_a_hidden_group_of_the_first() {
    let next = |file: &str| svg(&format!(r##"<g id="a"><use href="{file}#a"/></g>"##));
    let first = svg(&format!(r##"<g id="a"><g display="none"><g id="r">{}</g></g><use href="2.svg#a"/></g>"##, rect(8)));
    let last = svg(r##"<g id="a"><use href="1.svg#r"/></g>"##);
    let files = [("1.svg", first), ("2.svg", next("3.svg")), ("3.svg", next("4.svg")), ("4.svg", last)];
    let opened = open(&svg(r##"<use href="1.svg#a"/>"##), &files);
    assert_eq!(opened.asked, ["art/1.svg", "art/2.svg", "art/3.svg", "art/4.svg"]);
    assert_eq!(widths(&opened.doc), [8]);
    assert!(left_out(&opened.warnings).is_empty(), "{:?}", opened.warnings);
}

/// A filter of another file named with a space before the `(` is copied and keeps its name.
#[test]
fn a_filter_named_with_a_space_is_copied() {
    let filter = r#"<filter id="Rough"><feTurbulence baseFrequency="0.05"/></filter>"#;
    let other = svg(&format!(r##"{filter}<rect id="r" width="9" height="9" filter="url (#Rough)"/>"##));
    let opened = open(&svg(r##"<use href="other.svg#r"/>"##), &[("other.svg", other)]);
    let mut names = vec![];
    opened.doc.walk(|n| names.extend(n.appearance.effects.iter().map(|e| e.params["name"].as_str().unwrap_or_default().to_string())));
    assert_eq!(names, ["Rough"]);
}

/// The text in a pattern of another file takes its underline and language from its own file.
#[test]
fn text_in_a_linked_pattern_keeps_its_language_and_decoration() {
    let tile = r##"<pattern id="tile" patternUnits="userSpaceOnUse" width="100" height="80"><text y="20">Text</text></pattern>
        <rect id="r" width="100" height="80" fill="url(#tile)"/>"##;
    let root = |attributes: &str, body: &str| svg(body).replacen("<svg ", &format!("<svg {attributes} "), 1);
    let turkish = r#"text-decoration="underline" xml:lang="tr""#;
    for (attributes, expected) in [("", (false, None)), (r#"text-decoration="line-through" xml:lang="de""#, (true, Some("de".to_string())))] {
        let opened = open(&root(turkish, r##"<use href="other.svg#r"/>"##), &[("other.svg", root(attributes, tile))]);
        let mut styles = vec![];
        for art in &opened.doc.patterns[0].art {
            art.walk(&mut |n| {
                if let NodeKind::Text(t) = &n.kind {
                    styles.extend(t.runs.iter().map(|r| (r.style.underline, r.style.strikethrough, r.style.language.clone())));
                }
            });
        }
        assert_eq!(styles, [(false, expected.0, expected.1)], "{attributes}");
    }
}

/// A link of an SVG to its own file is one to its own art, which is left out where it leads back to art
/// around the `<use>`. Element names may have a namespace prefix.
#[test]
fn a_link_to_the_file_itself_shows_the_art_in_it() {
    let text = svg(r##"<style>rect{fill:#ff0000}</style><g id="a"><rect id="r" width="9" height="9"/><use href="own.svg#a" x="20"/></g>
        <use href="own.svg#r" x="40"/><use href="prefixed.svg#r" x="60"/>"##);
    let prefixed = r##"<s:svg xmlns:s="http://www.w3.org/2000/svg"><s:rect id="r" width="9" height="9" fill="#0000ff"/></s:svg>"##;
    let opened = open(&text, &[("own.svg", text.clone()), ("prefixed.svg", prefixed.to_string())]);
    let red = (rgb(255, 0, 0), Paint::None);
    assert_eq!(paints(&opened.doc), [red.clone(), red, (rgb(0, 0, 255), Paint::None)]);
    assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT]);
}

/// Of two matching files, the first resolves locally and the second supplies its own copy.
#[test]
fn the_first_matching_file_stays_local() {
    let text = svg(r##"<defs><g id="a"><use href="leaf.svg#r"/></g><rect id="r" width="9" height="9" fill="#0000ff"/></defs>
        <use href="own.svg#a"/><use href="duplicate.svg#r" x="20"/>"##);
    let leaf = svg(r##"<rect id="r" width="9" height="9" fill="#ff0000"/>"##);
    let opened = open(&text, &[("own.svg", text.clone()), ("duplicate.svg", text.clone()), ("leaf.svg", leaf)]);
    assert_eq!(paints(&opened.doc), [(rgb(255, 0, 0), Paint::None), (rgb(0, 0, 255), Paint::None)]);
    assert!(left_out(&opened.warnings).is_empty(), "{:?}", opened.warnings);
}

/// A file with the text of the SVG, whose path is known, shows its art once: the link in that file leads back to
/// itself. Without the path, the file is taken for the SVG's own.
#[test]
fn a_file_with_the_same_text_is_not_the_svg_itself() {
    let text = svg(&format!(r##"<g id="a">{}<use href="copy.svg#a" x="20"/></g>"##, rect(8)));
    let files = [("copy.svg", text.clone())];
    for (file, shown) in [(Some("/art/main.svg"), vec![8, 8]), (Some("/art/copy.svg"), vec![8]), (None, vec![8])] {
        let opened = open_file("/art", file, &text, &files);
        assert_eq!(widths(&opened.doc), shown, "{file:?}");
        assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT], "{file:?}");
        assert_eq!(opened.asked, ["art/copy.svg"], "{file:?}");
    }
}

/// A file with the text of the SVG links to the SVG's own path: the link leads back to the art around the first one.
#[test]
fn a_circle_through_a_file_with_the_same_text_is_cut() {
    let text = svg(&format!(r##"<g id="a">{}<use href="copy.svg#b"/></g><defs><g id="b">{}<use href="main.svg#a"/></g></defs>"##, rect(8), rect(16)));
    let opened = open_file("/art", Some("/art/main.svg"), &text, &[("main.svg", text.clone()), ("copy.svg", text.clone())]);
    assert_eq!(widths(&opened.doc), [8, 16]);
    assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT]);
    assert_eq!(opened.asked, ["art/copy.svg", "art/main.svg"]);
}

/// The SVG's own file is known by any path to it, and its art is that of the text imported, also when the file
/// has changed since.
#[test]
fn the_own_file_is_known_by_any_path_to_it() {
    let dir = vectorcraft_testkit::TempDir::new("svg-linked-use-own-path");
    let file = dir.join("main.svg");
    std::fs::write(&file, "").unwrap();
    std::fs::create_dir(dir.join("img")).unwrap();
    let mut links = vec!["main.svg", "./main.svg", "img/../main.svg", "%6dain.svg"];
    // Where the file system ignores letter case.
    links.extend(dir.join("MAIN.svg").exists().then_some("MAIN.svg"));
    let changed = svg(&format!(r##"<g id="a">{}</g>"##, rect(24)));
    let files = [("main.svg", changed.clone()), ("MAIN.svg", changed)];
    for link in links {
        let text = svg(&format!(r##"<g id="a">{}<use href="{link}#a"/></g>"##, rect(8)));
        let opened = open_file(dir.to_str().unwrap(), file.to_str(), &text, &files);
        assert_eq!(widths(&opened.doc), [8], "{link}");
        assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT], "{link}");
        assert_eq!(opened.asked.len(), 1, "{link}");
    }
}

/// A link to the SVG's file beside it, or to its folder, leads to the SVG's own art. One in another folder is a file
/// of its own, as its relative links start there.
#[cfg(unix)]
#[test]
fn the_own_file_is_known_through_links_to_it() {
    use std::os::unix::fs::symlink;
    let dir = vectorcraft_testkit::TempDir::new("svg-linked-use-own-links");
    let file = dir.join("main.svg");
    std::fs::write(&file, "").unwrap();
    std::fs::create_dir(dir.join("other")).unwrap();
    symlink(&file, dir.join("alias.svg")).unwrap();
    std::fs::hard_link(&file, dir.join("hard.svg")).unwrap();
    symlink(&file, dir.join("other/alias.svg")).unwrap();
    symlink(&*dir, dir.join("folder")).unwrap();
    let linked = svg(&format!(r##"<g id="a">{}</g>"##, rect(24)));
    let files = [("main.svg", linked.clone()), ("alias.svg", linked.clone()), ("hard.svg", linked)];
    let cases = [("alias.svg", vec![8], 1), ("hard.svg", vec![8], 1), ("folder/main.svg", vec![8], 1), ("other/alias.svg", vec![8, 24], 0)];
    for (link, shown, count) in cases {
        let text = svg(&format!(r##"<g id="a">{}<use href="{link}#a"/></g>"##, rect(8)));
        let opened = open_file(dir.to_str().unwrap(), file.to_str(), &text, &files);
        assert_eq!(widths(&opened.doc), shown, "{link}");
        assert_eq!(left_out(&opened.warnings), vec![ONE_LEFT_OUT; count], "{link}");
    }
}

/// A `<use>` that links to the SVG's own file is left out when the file may not be read, as with any other file.
#[test]
fn an_own_file_that_cannot_be_read_is_left_out() {
    let text = svg(&format!(r##"<defs>{}</defs><use href="main.svg#r"/><rect width="8" height="8"/>"##, rect(24)));
    let opened = open_file("/art", Some("/art/main.svg"), &text, &[]);
    assert_eq!(widths(&opened.doc), [8]);
    assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT]);
    assert_eq!(opened.asked, ["art/main.svg"]);
}

/// Links are followed through four files. The `<use>` that leads to a fifth is left out, unless a shorter
/// way leads to the same art.
#[test]
fn links_through_more_than_four_files_are_left_out() {
    let names = ["1.svg", "2.svg", "3.svg", "4.svg", "5.svg", "6.svg"];
    let files: Vec<(&str, String)> = names
        .windows(2)
        .map(|pair| (pair[0], svg(&format!(r##"<g id="a"><rect width="9" height="9"/><use href="{}#a" x="10"/></g>"##, pair[1]))))
        .collect();
    let opened = open(&svg(r##"<use href="1.svg#a"/>"##), &files);
    assert_eq!(opened.asked, ["art/1.svg", "art/2.svg", "art/3.svg", "art/4.svg"]);
    assert_eq!(paints(&opened.doc).len(), 4);
    assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT]);
    // The fifth file's own link is to a sixth that isn't there.
    let opened = open(&svg(r##"<use href="1.svg#a"/><use href="5.svg#a"/>"##), &files);
    assert_eq!(paints(&opened.doc).len(), 6);
    assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT]);
}

/// A `<use>` whose art can't be read is left out with a warning, and the rest of the SVG opens.
#[test]
fn art_that_cannot_be_read_is_left_out_with_a_warning() {
    // Three patterns that paint with each other in a circle, for which an import is refused.
    let pattern = |id: &str, fill: &str| {
        format!(r#"<pattern id="{id}" width="4" height="4" patternUnits="userSpaceOnUse"><rect width="2" height="2" fill="url(#{fill})"/></pattern>"#)
    };
    let patterns = pattern("p", "q") + &pattern("q", "s") + &pattern("s", "p");
    let ring = format!(r##"{patterns}<rect id="a" width="9" height="9" fill="url(#p)"/>"##);
    let good = svg(r#"<rect id="a" width="9" height="9"/>"#);
    let files = [("good.svg", good), ("ring.svg", svg(&ring)), ("broken.svg", "<svg><g id='a'></svg>".into())];
    let cases = [
        ("missing.svg#a", 1),
        ("missing.svg", 1),
        ("good.svg#b", 1),
        ("good.svg#", 0),
        ("broken.svg#a", 1),
        ("broken.svg", 1),
        ("ring.svg#a", 1),
        ("https://example.com/good.svg#a", 0),
        ("data:image/svg+xml,good.svg#a", 0),
    ];
    for (link, asked) in cases {
        let opened = open(&svg(&format!(r##"<use href="{link}"/><rect width="5" height="5"/>"##)), &files);
        assert_eq!(paints(&opened.doc).len(), 1, "{link}");
        assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT], "{link}");
        assert_eq!(opened.asked.len(), asked, "{link}");
    }
}

/// A link without a fragment shows the whole file, which has the size of the `<use>` when that has one, else its
/// own, whether or not its root element has an id.
#[test]
fn a_link_without_a_fragment_shows_the_whole_file() {
    for id in ["", r#"id="root""#] {
        let icon = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" {id} width="10" height="10" viewBox="0 0 10 10" overflow="visible" fill="#ff0000">
            <style>#b{{fill:#0000ff}}</style><rect width="5" height="5"/><rect id="b" width="3" height="5"/></svg>"##
        );
        let text = svg(r##"<use href="icon.svg"/><use href="icon.svg" x="50" width="40" height="40"/><use href="icon.svg#b" x="100"/>"##);
        let opened = open(&text, &[("icon.svg", icon)]);
        assert_eq!(widths(&opened.doc), [5, 3, 20, 12, 3], "{id}");
        let (red, blue) = ((rgb(255, 0, 0), Paint::None), (rgb(0, 0, 255), Paint::None));
        assert_eq!(paints(&opened.doc), [red.clone(), blue.clone(), red, blue.clone(), blue], "{id}");
        assert!(opened.warnings.is_empty(), "{id}: {:?}", opened.warnings);
        assert_eq!(opened.asked, ["art/icon.svg"], "{id}");
    }
}

/// A `<use>` of a symbol or an SVG shows nothing with a width or a height of zero, or when what it shows has
/// an empty `viewBox`, wherever that is. A `<use>` of any other element has no size.
#[test]
fn a_use_of_zero_size_shows_nothing() {
    let art = rect(8);
    let symbol = format!(r#"<symbol id="s" viewBox="0 0 20 20">{art}</symbol>"#);
    let nested = format!(r#"<svg id="n" width="20" height="20">{art}</svg>"#);
    let empty = format!(r#"<symbol id="e" viewBox="0 0 0 20">{art}</symbol><defs><svg id="v" viewBox="0,0,20,0">{art}</svg></defs>"#);
    let files = [("icons.svg", svg(&symbol)), ("icon.svg", svg(&art))];
    for (link, size, defs) in [
        ("#s", r#"width="0" height="20""#, symbol.clone()),
        ("#s", r#"width="20" height="0px""#, symbol.clone()),
        ("#s", r#"height="0%""#, symbol.clone()),
        ("#n", r#"width="0""#, format!("<defs>{nested}</defs>")),
        ("#e", r#"width="20" height="20""#, empty.clone()),
        ("#v", r#"width="20" height="20""#, empty),
        ("icons.svg#s", r#"width="0" height="20""#, String::new()),
        ("icon.svg", r#"height="0""#, String::new()),
    ] {
        for href in ["href", "xlink:href"] {
            let body = format!(r##"{defs}<use {href}="{link}" {size}/><rect width="4" height="4"/>"##);
            let opened = open(&svg(&body), &files);
            assert_eq!(widths(&opened.doc), [4], "{link} {size} {href}");
            let image = vectorcraft_svg::base64_encode(svg(&body).as_bytes());
            let opened = open(&svg(&format!(r#"<image href="data:image/svg+xml;base64,{image}" width="200" height="120"/>"#)), &[]);
            let shown = widths(&opened.doc);
            assert_eq!([4, 8].map(|width| shown.contains(&width)), [true, false], "{link} {size} {href} in an SVG image: {shown:?}");
        }
    }
    let plain = svg(r##"<defs><g id="g"><rect width="9" height="9"/></g></defs><use href="#g" width="0" height="0"/>"##);
    assert_eq!(widths(&open(&plain, &[]).doc), [9]);
}

/// A nested SVG of zero size shows nothing where it stands. What it defines can be used, and a `<use>` that
/// gives it a size shows it.
#[test]
fn a_nested_svg_of_zero_size_shows_nothing() {
    let art = rect(8);
    for size in [r#"width="0" height="0""#, r#"width="20" height="0mm" style="fill:red""#, r#"viewBox="0 0 0 0" style="display:inline!important""#] {
        let text = svg(&format!(r##"<svg {size}><g id="a">{art}</g></svg><use href="#a" x="50"/><rect width="4" height="4"/>"##));
        let opened = open(&text, &[]);
        assert_eq!(widths(&opened.doc), [8, 4], "{size}");
        assert!(opened.warnings.is_empty(), "{size}: {:?}", opened.warnings);
    }
    // Two beside each other, so that one starts where the other ends.
    let sized: String = ["m", "n"].map(|id| format!(r#"<svg id="{id}" width="0" height="0" overflow="visible">{art}</svg>"#)).concat();
    let uses = r##"<use href="#m" width="20" height="20"/><use href="#n" width="20" height="20"/>"##;
    for body in [format!("{sized}{uses}"), format!("<defs>{sized}</defs>{uses}")] {
        assert_eq!(widths(&open(&svg(&body), &[]).doc), [8, 8], "{body}");
    }
    // The same in an SVG image: how many of the two kinds of rectangle it shows.
    let plain = format!(r#"<svg width="0" height="20" overflow="visible">{art}</svg>"#);
    let important = format!(r#"<svg width="0" height="20" overflow="visible" style="display:inline!important">{art}</svg>"#);
    for (body, shown) in [(plain, 0), (important, 0), (format!("{sized}{uses}"), 2)] {
        let image = vectorcraft_svg::base64_encode(svg(&format!(r#"{body}<rect width="4" height="4"/>"#)).as_bytes());
        let opened = open(&svg(&format!(r#"<image href="data:image/svg+xml;base64,{image}" width="200" height="120"/>"#)), &[]);
        let found = widths(&opened.doc);
        assert_eq!([8, 4].map(|width| found.iter().filter(|w| **w == width).count()), [shown, 1], "{body}: {found:?}");
        assert!(opened.warnings.is_empty(), "{body}: {:?}", opened.warnings);
    }
}

/// Zero-size SVGs in one another, in a file whose deepest branch is another one, at the depth limit: each one
/// that is wrapped leaves a level less for those in it.
#[test]
fn zero_size_svg_wrappers_count_toward_those_inside() {
    let deepest = MAX_ELEMENT_DEPTH - 3;
    let beside = format!("<defs>{}{}{}</defs>", "<g>".repeat(deepest), rect(16), "</g>".repeat(deepest));
    let open_tag = r#"<svg width="0" height="0" overflow="visible" style="display:inline!important">"#;
    // The root, the two SVGs and their rectangle are the other four levels.
    for (groups, warned) in [(MAX_ELEMENT_DEPTH - 6, 0), (MAX_ELEMENT_DEPTH - 5, 1)] {
        let nested = format!("{}{open_tag}{open_tag}{}</svg></svg>{}", "<g>".repeat(groups), rect(24), "</g>".repeat(groups));
        let opened = open(&svg(&format!("{beside}{nested}{}", rect(8))), &[]);
        assert_eq!(widths(&opened.doc), [8], "{groups}");
        assert_eq!(left_out(&opened.warnings).len(), warned, "{groups}: {:?}", opened.warnings);
    }
}

#[test]
fn zero_size_svg_wrappers_fit_by_branch() {
    // The root, the nested SVG, and its rectangle account for the other three levels.
    let groups = MAX_ELEMENT_DEPTH - 3;
    let text = svg(&format!(
        r##"{}<svg width="0" height="0" overflow="visible" style="display:inline!important">{}</svg>{}<svg id="shallow" width="0" height="0" overflow="visible">{}</svg><use href="#shallow" width="20" height="20"/>"##,
        "<g>".repeat(groups),
        rect(16),
        "</g>".repeat(groups),
        rect(8),
    ));
    let opened = open(&text, &[]);
    assert_eq!(widths(&opened.doc), [8]);
    assert_eq!(left_out(&opened.warnings).len(), 1, "{:?}", opened.warnings);
}

/// A `<use>` in a zero-size SVG leads to another one, whose art nests as deep as import allows with one group
/// more: a group around each would be one too many, although neither SVG is in the other.
#[test]
fn zero_size_svg_wrappers_count_along_links() {
    let open_tag = r#"<svg width="0" height="0" overflow="visible" style="fill:red!important">"#;
    // The root, the two SVGs, the `<use>`, the group it shows and the rectangle are the other six levels.
    for (groups, warned) in [(MAX_ELEMENT_DEPTH - 8, 0), (MAX_ELEMENT_DEPTH - 7, 1)] {
        let deep = format!("{}{}{}", "<g>".repeat(groups), rect(16), "</g>".repeat(groups));
        let shown = format!(r##"{open_tag}<use href="#x"/></svg><defs><g id="x">{open_tag}{deep}</svg></g></defs>"##);
        let opened = open(&svg(&format!("{shown}{}", rect(8))), &[]);
        assert_eq!(widths(&opened.doc), [8], "{groups}");
        assert_eq!(left_out(&opened.warnings).len(), warned, "{groups}: {:?}", opened.warnings);
    }
}

/// A hidden SVG takes no room from a zero-size one beside it, or in groups beside it.
#[test]
fn a_hidden_svg_leaves_room_around_a_deep_zero_size_svg_on_another_branch() {
    // The root, the nested SVG, its rectangle and the element around that SVG account for the other levels.
    let groups = MAX_ELEMENT_DEPTH - 4;
    let hidden = format!(r#"<svg display="none" overflow="visible">{}</svg>"#, rect(16));
    for (in_groups, beside) in [("", hidden.as_str()), (hidden.as_str(), "")] {
        let text = svg(&format!(
            r##"{}{in_groups}<svg id="n" width="0" height="0" overflow="visible">{}</svg>{}<use href="#n" width="20" height="20"/>{beside}"##,
            "<g>".repeat(groups),
            rect(8),
            "</g>".repeat(groups),
        ));
        let opened = open(&text, &[]);
        assert_eq!(widths(&opened.doc).iter().filter(|width| **width == 8).count(), 1, "{beside}");
        assert_eq!(left_out(&opened.warnings), [""; 0], "{beside}");
    }
}

/// Hidden SVGs side by side take one level together, however many there are.
#[test]
fn hidden_svgs_side_by_side_leave_room_around_a_zero_size_svg() {
    let hidden = format!(r#"<svg display="none" overflow="visible">{}</svg>"#, rect(16)).repeat(MAX_ELEMENT_DEPTH);
    let shown = format!(r##"<svg id="n" width="0" height="0" overflow="visible">{}</svg><use href="#n" width="20" height="20"/>"##, rect(8));
    let opened = open(&svg(&format!("{hidden}{shown}")), &[]);
    assert_eq!(widths(&opened.doc).iter().filter(|width| **width == 8).count(), 1);
    assert_eq!(left_out(&opened.warnings), [""; 0]);
}

/// An SVG of zero size that is undisplayed too has no art to come back hidden, wherever `display` is set.
#[test]
fn a_hidden_svg_of_zero_size_shows_nothing() {
    for (sheet, hidden) in
        [("<style>.z{display:none!important}</style>", r#"class="z""#), ("", r#"display="none""#), ("", r#"style="display:none!important""#)]
    {
        let nested = format!(r#"<svg {hidden} width="0" height="0" overflow="visible">{}</svg>"#, rect(16));
        let opened = open(&svg(&format!("{sheet}{nested}{}", rect(8))), &[]);
        assert_eq!(widths(&opened.doc), [8], "{hidden}");
    }
}

/// Style rules that select elements by the link of a `<use>` of zero size, or by where an SVG is, still reach
/// the art beside them.
#[test]
fn style_rules_match_beside_art_of_zero_size() {
    let art = rect(8);
    let red = r#"<rect class="r" width="4" height="4"/>"#;
    for body in [
        format!(
            r##"<style>use[href="#n"] + rect{{fill:#ff0000}}</style><defs><g><svg id="n">{art}</svg></g></defs><use href="#n" width="0"/>{red}"##
        ),
        format!(
            r##"<style>svg + rect{{fill:#ff0000}}</style><svg id="n" width="0" height="0" overflow="visible"><g fill="#ff0000">{art}</g></svg>{red}<use href="#n" width="20" height="20"/>"##
        ),
    ] {
        let paints = paints(&open(&svg(&body), &[]).doc);
        let fills: Vec<&Paint> = paints.iter().map(|(fill, _)| fill).collect();
        assert_eq!(fills, vec![&rgb(255, 0, 0); body.matches("fill=").count() + 1], "{body}");
    }
}

#[test]
fn split_style_sheets_warn_when_zero_size_edits_can_change_matches() {
    let warning = "style rules may not apply beside art of zero size: the style sheet can't be moved into the elements";
    let nested = r#"<svg id="n" width="0" height="20"><rect width="8" height="8"/></svg>"#;
    for (rule, width, expected) in [
        (r##"use[href="#n"] + rect{fill:red}"##, 0, vec![warning]),
        ("svg + use + rect{fill:red}", 20, vec![warning]),
        ("rect{fill:red!important}", 0, vec![]),
    ] {
        let text = svg(&format!(
            r##"<style>{rule}<!-- split -->rect{{stroke:red}}</style>{nested}<use href="#n" width="{width}"/><rect width="4" height="4"/>"##
        ));
        assert_eq!(open(&text, &[]).warnings, expected, "{rule}");
    }
}

#[test]
fn split_style_sheet_warns_when_important_display_can_show_a_zero_size_svg() {
    let text = svg(&format!(
        r##"<style>#n{{display:inline!important}}<!-- split -->rect{{stroke:red}}</style><svg id="n" width="0" height="20">{}</svg>"##,
        rect(8),
    ));
    let opened = open(&text, &[]);
    assert_eq!(widths(&opened.doc), [8]);
    assert_eq!(opened.warnings, ["an SVG of zero size may be shown: the style sheet can't be moved into the elements"]);
}

#[test]
fn a_zero_size_svg_in_an_xml_entity_is_shown_with_a_warning() {
    let entity = format!(r#"<!DOCTYPE svg [<!ENTITY n '<svg id="n" width="0" height="20" overflow="visible">{}</svg>'>]>"#, rect(8));
    let opened = open(&format!("{entity}{}", svg("&n;")), &[]);
    assert_eq!(widths(&opened.doc), [8]);
    assert_eq!(opened.warnings, ["an SVG of zero size is shown: it is in an XML entity"]);

    let used = svg(r##"<defs>&n;</defs><use href="#n" width="20"/>"##);
    let opened = open(&format!("{entity}{used}"), &[]);
    assert_eq!(widths(&opened.doc), [8]);
    assert!(opened.warnings.is_empty(), "{:?}", opened.warnings);
}

/// A link to the whole file the `<use>` is in leads back to art around it, also from another file.
#[test]
fn a_link_to_the_whole_file_around_it_is_left_out() {
    let more = svg(&format!(r##"<g id="a">{}<use href="own.svg"/><use href="more.svg"/></g>"##, rect(16)));
    for id in ["", r#"id="root""#] {
        let text = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" {id} width="200" height="120">{}<use href="own.svg"/><use href="more.svg#a"/></svg>"##,
            rect(8)
        );
        let opened = open_file("/art", Some("/art/own.svg"), &text, &[("own.svg", text.clone()), ("more.svg", more.clone())]);
        assert_eq!(widths(&opened.doc), [8, 16], "{id}");
        assert_eq!(left_out(&opened.warnings), ["3 use elements were left out: the art they link to in another file wasn't read"], "{id}");
    }
}

/// When the art of other files is past the import limits together, the elements that fit come in, whichever
/// order they are linked in.
#[test]
fn only_the_linked_art_that_does_not_fit_is_left_out() {
    let large = svg(&format!(r#"<g id="a">{}</g>"#, r#"<rect width="9" height="9"/>"#.repeat(2_000)));
    let uses = r##"<use href="large.svg#a"/>"##.repeat(600);
    let text = svg(&format!(r##"<use href="one.svg#r"/>{uses}<use href="two.svg#r"/>{}"##, rect(5)));
    let opened = open(&text, &[("one.svg", svg(&rect(8))), ("large.svg", large), ("two.svg", svg(&rect(16)))]);
    assert_eq!(widths(&opened.doc), [8, 16, 5]);
    assert_eq!(left_out(&opened.warnings), ["600 use elements were left out: the art they link to in another file wasn't read"]);
    assert_eq!(opened.asked, ["art/one.svg", "art/large.svg", "art/two.svg"]);
}

/// A file past the import limits by itself is left out, and the files after it are read. The file has a small
/// element: that the rest of it is past the limits leaves that one out too.
#[test]
fn a_file_past_the_limits_leaves_the_others_to_be_read() {
    // Each group shows the one before it ten times: ten million rectangles.
    let groups: String = (1..=7).map(|n| format!(r##"<g id="g{n}">{}</g>"##, format!(r##"<use href="#g{}"/>"##, n - 1).repeat(10))).collect();
    let bomb = svg(&format!(r#"<rect id="g0" width="9" height="9"/>{groups}"#));
    let opened = open(&svg(r##"<use href="bomb.svg#g0"/><use href="small.svg#r"/>"##), &[("bomb.svg", bomb), ("small.svg", svg(&rect(8)))]);
    assert_eq!(widths(&opened.doc), [8]);
    assert_eq!(left_out(&opened.warnings), [ONE_LEFT_OUT]);
}

/// The link of an `<a>` in the art of another file comes in, as a link from the imported SVG.
#[test]
fn links_in_linked_art_are_kept() {
    let icons = svg(&format!(r##"<g id="a"><a href="https://example.com/x">{}</a><a href="help.html">{}</a></g>"##, rect(8), rect(16)));
    let opened = open(&svg(r##"<use href="img/icons.svg#a"/>"##), &[("icons.svg", icons)]);
    let mut urls = vec![];
    opened.doc.walk(|n| urls.extend(n.url().map(str::to_string)));
    assert_eq!(urls, ["https://example.com/x", "img/help.html"]);
    assert_eq!(widths(&opened.doc), [8, 16]);
    assert!(opened.warnings.is_empty(), "{:?}", opened.warnings);
}

/// Art that would make the SVG expand past the limits is left out, and so are the files past the limit on
/// how many are read.
#[test]
fn linked_art_counts_toward_the_import_limits() {
    let large = svg(&format!(r#"<g id="a">{}</g>"#, r#"<rect width="9" height="9"/>"#.repeat(2_000)));
    let uses = r##"<use href="large.svg#a"/>"##;
    let own = r#"<rect width="5" height="5"/>"#;
    let opened = open(&svg(&format!("{uses}{own}")), &[("large.svg", large.clone())]);
    assert_eq!((paints(&opened.doc).len(), opened.warnings), (2_001, vec![]));
    let opened = open(&svg(&format!("{}{own}", uses.repeat(600))), &[("large.svg", large)]);
    assert_eq!(paints(&opened.doc).len(), 1);
    assert_eq!(left_out(&opened.warnings), ["600 use elements were left out: the art they link to in another file wasn't read"]);
    assert_eq!(opened.asked, ["art/large.svg"]);

    let many: String = (0..MAX_NESTED_SVG_READS + 10).map(|i| format!(r##"<use href="{i}.svg#a"/>"##)).collect();
    let opened = open(&svg(&format!("{many}{own}")), &[]);
    assert_eq!((opened.asked.len(), paints(&opened.doc).len()), (MAX_NESTED_SVG_READS, 1));
}

/// The drawing and its dependencies read their files while unused definitions leave theirs unread.
#[test]
fn only_shown_uses_read_files() {
    let unused: String = (0..MAX_NESTED_SVG_READS).map(|i| format!(r##"<use href="{i}.svg#a"/>"##)).collect();
    let text = svg(&format!(r##"<defs>{unused}<g id="shown"><use href="sheet.svg#a"/></g></defs><use href="direct.svg#a"/><use href="#shown"/>"##));
    let rect = svg(r#"<rect id="a" width="9" height="9"/>"#);
    let sheet = svg(r##"<use id="a" href="nested.svg#a"/>"##);
    let opened = open(&text, &[("direct.svg", rect.clone()), ("sheet.svg", sheet), ("nested.svg", rect)]);
    assert_eq!(opened.asked, ["art/direct.svg", "art/sheet.svg", "art/nested.svg"]);
    assert_eq!(paints(&opened.doc).len(), 2);
    assert!(left_out(&opened.warnings).is_empty(), "{:?}", opened.warnings);
}

/// Aliases of one SVG resolve its relative links from each alias's folder.
#[cfg(unix)]
#[test]
fn file_aliases_in_different_folders_resolve_their_own_links() {
    let dir = vectorcraft_testkit::temp_dir("svg-linked-use-alias-folders");
    let file = dir.join("shared.svg");
    std::fs::write(&file, "").unwrap();
    for folder in ["one", "two"] {
        let folder = dir.join(folder);
        std::fs::create_dir(&folder).unwrap();
        std::os::unix::fs::symlink(&file, folder.join("sheet.svg")).unwrap();
    }
    let text = svg(r##"<use href="one/sheet.svg#a"/><use href="two/sheet.svg#a" x="20"/>"##);
    let files = [
        ("sheet.svg", svg(r##"<use id="a" href="more.svg#b"/>"##)),
        ("one/more.svg", svg(r##"<rect id="b" width="9" height="9" fill="#ff0000"/>"##)),
        ("two/more.svg", svg(r##"<rect id="b" width="9" height="9" fill="#0000ff"/>"##)),
    ];
    let opened = open_in(dir.to_str().unwrap(), &text, &files);
    assert_eq!(paints(&opened.doc), [(rgb(255, 0, 0), Paint::None), (rgb(0, 0, 255), Paint::None)]);
    assert!(opened.warnings.is_empty(), "{:?}", opened.warnings);
}

/// An alias in the same folder shares its file's read at the read limit.
#[cfg(unix)]
#[test]
fn a_file_alias_reuses_a_read_at_the_limit() {
    let dir = vectorcraft_testkit::temp_dir("svg-linked-use-alias");
    let file = dir.join("first.svg");
    let alias = dir.join("alias.svg");
    std::fs::write(&file, "").unwrap();
    std::os::unix::fs::symlink(&file, &alias).unwrap();
    let missing: String = (1..MAX_NESTED_SVG_READS).map(|i| format!(r##"<use href="{i}.svg#a"/>"##)).collect();
    let text = svg(&format!(r##"<use href="first.svg#a"/>{missing}<use href="alias.svg#a" x="20"/>"##));
    let opened = open_in(dir.to_str().unwrap(), &text, &[("first.svg", svg(r#"<rect id="a" width="9" height="9"/>"#))]);
    assert_eq!(opened.asked.len(), MAX_NESTED_SVG_READS);
    assert_eq!(paints(&opened.doc).len(), 2);
}
