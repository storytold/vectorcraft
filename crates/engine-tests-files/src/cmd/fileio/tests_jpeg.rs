//! JPEG Options: colour model, coding method, scans, profile and image maps; JPEG files named
//! `.jpe`, `.jfif`, `.jfi` and `.jif` open and place.

use serde_json::{Value, json};

use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_jpeg.rs");

#[test]
fn image_maps_list_the_objects_with_a_url() {
    let mut s = session();
    // Areas cover the visual bounds: no stroke, so they are the shapes' own.
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 5, "width": 20, "height": 10})).unwrap();
    s.execute("attributes.set", &json!({"url": "https://example.com/a?b=1&c=2", "imageMap": "rectangle"})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 35, "y": 20, "width": 20, "height": 10})).unwrap();
    s.execute("attributes.set", &json!({"url": "https://example.com/round", "imageMap": "polygon"})).unwrap();
    // A URL without a map shape makes no area.
    s.execute("shape.rectangle", &json!({"x": 0, "y": 30, "width": 5, "height": 5})).unwrap();
    s.execute("attributes.set", &json!({"url": "https://example.com/none"})).unwrap();

    let r = s.execute("document.export", &json!({"format": "jpg", "imageMap": "client", "ppi": 144})).unwrap();
    let linked = r["linked"].as_array().unwrap();
    assert_eq!(linked.len(), 1);
    assert_eq!(linked[0]["name"], "Untitled-1.html");
    let html = String::from_utf8(b64(&linked[0])).unwrap();
    assert!(html.contains("<img src=\"Untitled-1.jpg\" width=\"120\" height=\"80\" usemap=\"#Untitled-1\""), "{html}");
    assert!(html.contains("<area shape=\"rect\" coords=\"20,10,60,30\" href=\"https://example.com/a?b=1&amp;c=2\""), "{html}");
    let poly = html.lines().find(|l| l.contains("shape=\"poly\"")).expect("a polygon area");
    assert!(poly.contains("coords=\"70,50,") && !poly.contains(",70,50\""), "the ellipse's outline, not closed twice: {poly}");
    assert!(html.find("example.com/round") < html.find("example.com/a?"), "topmost first: {html}");
    assert!(!html.contains("example.com/none"));

    let r = s.execute("document.export", &json!({"format": "jpg", "imageMap": "server"})).unwrap();
    let map = String::from_utf8(b64(&r["linked"][0])).unwrap();
    assert_eq!(r["linked"][0]["name"], "Untitled-1.map");
    assert!(map.lines().any(|l| l == "rect https://example.com/a?b=1&c=2 10,5 30,15"), "{map}");
    assert!(map.lines().any(|l| l.starts_with("poly https://example.com/round ")), "{map}");

    // Written next to the image, named after it.
    let dir = std::env::temp_dir().join(format!("vc-imagemap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("pic.jpeg");
    let r = s.execute("document.export", &json!({"path": path.to_string_lossy(), "imageMap": "client"})).unwrap();
    assert_eq!(r["linked"][0], dir.join("pic.html").to_string_lossy().as_ref());
    assert!(std::fs::read_to_string(dir.join("pic.html")).unwrap().contains("src=\"pic.jpeg\""));
    let _ = std::fs::remove_dir_all(dir);
    // A document portal folder keeps only the answered name: the map beside the image is refused,
    // and the message names the image map among the options to change.
    let portal = "/run/user/1000/doc/a1b2c3d4/pic.jpeg";
    let error = s.execute("document.export", &json!({"path": portal, "imageMap": "client"})).unwrap_err().to_string();
    assert!(error.contains("only “pic.jpeg”") && error.contains("1 other file ") && error.contains("an image map"), "{error}");
    assert!(error.contains("change the options so that the export writes only “pic.jpeg”"), "{error}");
    // One file only: Export for Screens can't add the map.
    assert!(s.execute("document.exportForScreens", &json!({"formats": [{"format": "jpg", "imageMap": "client"}]})).is_err());
}

/// The group that Expand Appearance makes of an ellipse and its copies has the URL, and with the Polygon
/// shape one area for each outline in it that the image shows: the fill and the stroke of a copy share
/// one, a clip group has that of its clipping path, and a path one for each subpath. With type in it,
/// the area of the group is a rectangle.
#[test]
fn an_image_map_follows_the_outlines_of_expanded_pieces() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Document, Node, NodeKind, TextObject};

    let mut s = session();
    s.execute("shape.ellipse", &json!({"x": 5, "y": 5, "width": 20, "height": 10})).unwrap();
    s.execute("attributes.set", &json!({"url": "https://example.com/round", "imageMap": "polygon"})).unwrap();
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": 30, "copies": 2}})).unwrap();
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let areas = |s: &mut Session| {
        let r = s.execute("document.export", &json!({"format": "jpg", "imageMap": "server"})).unwrap();
        String::from_utf8(b64(&r["linked"][0])).unwrap()
    };
    let map = areas(&mut s);
    assert_eq!(map.matches("poly https://example.com/round ").count(), 2, "{map}");
    assert!(!map.contains("rect "), "{map}");

    let insert = |s: &mut Session, make: &dyn Fn(&mut Document) -> Node| {
        s.edit("Insert", |d, _| {
            let n = make(d);
            let group = d.layers[0].children().unwrap()[0].id;
            d.insert(Some(group), 0, n).unwrap();
            Ok(())
        })
        .unwrap();
    };
    insert(&mut s, &|d| {
        // Two squares in one path clip the group.
        let mut squares = shapes::rectangle(Rect::new(5.0, 20.0, 10.0, 25.0));
        squares.subpaths.extend(shapes::rectangle(Rect::new(20.0, 20.0, 25.0, 25.0)).subpaths);
        let mut clip = Node::path(d.alloc_id(), squares, Default::default());
        clip.set_clipping_path(true);
        let mut group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(clip)]);
        group.set_clips(true);
        group
    });
    let map = areas(&mut s);
    assert_eq!(map.matches("poly https://example.com/round ").count(), 4, "{map}");

    insert(&mut s, &|d| {
        let text = TextObject::point(craft_geom::Point::new(5.0, 35.0), "a", Default::default());
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)))
    });
    let map = areas(&mut s);
    assert_eq!((map.matches("rect https://example.com/round ").count(), map.contains("poly ")), (1, false), "{map}");
}

/// A line whose stroke the image shows makes the area a rectangle. A line outside the artboard or
/// without a stroke leaves the square's polygon.
#[test]
fn an_image_map_area_covers_a_path_with_a_line_and_a_square() {
    use craft_geom::{Point, Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, ImageMap, Node, StrokeAlign};

    let export = |path, appearance| {
        let mut s = session();
        s.edit("Insert", |d, _| {
            let mut node = Node::path(d.alloc_id(), path, appearance);
            node.edit_attrs(|attrs| {
                attrs.url = "https://example.com/path".into();
                attrs.image_map = ImageMap::Polygon;
            });
            d.insert(Some(d.layers[0].id), 0, node).unwrap();
            Ok(())
        })
        .unwrap();
        let r = s.execute("document.export", &json!({"format": "jpg", "imageMap": "server"})).unwrap();
        String::from_utf8(b64(&r["linked"][0])).unwrap()
    };
    let path_with_square = |line_y| {
        let mut path = shapes::line(Point::new(5.0, line_y), Point::new(15.0, line_y));
        path.subpaths.extend(shapes::rectangle(Rect::new(20.0, 20.0, 30.0, 30.0)).subpaths);
        path
    };
    let areas = |line_y, appearance| export(path_with_square(line_y), appearance);

    let map = areas(5.0, Appearance::default_art());
    assert_eq!(map.matches("rect https://example.com/path ").count(), 1, "{map}");
    assert!(!map.contains("poly "), "{map}");

    let map = areas(100.0, Appearance::default_art());
    assert_eq!(map.matches("poly https://example.com/path ").count(), 1, "{map}");
    assert!(!map.contains("rect "), "{map}");

    // The path of the line is 2 pt below the artboard and its stroke reaches 4 pt.
    let red = Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0));
    let map = areas(42.0, Appearance::basic(red.clone(), red.clone(), 8.0));
    assert_eq!(map.matches("rect https://example.com/path ").count(), 1, "{map}");
    assert!(!map.contains("poly "), "{map}");

    // A 3 pt stroke ends 0.5 pt below the artboard. Aligned outside it is drawn twice as wide along the
    // line too, because the path ends with a closed subpath, and reaches 1 pt into the image.
    for (align, shape) in [(StrokeAlign::Center, "poly"), (StrokeAlign::Outside, "rect")] {
        let mut look = Appearance::basic(red.clone(), red.clone(), 3.0);
        look.stroke_mut().unwrap().align = align;
        let map = areas(42.0, look);
        assert_eq!(map.matches(&format!("{shape} https://example.com/path ")).count(), 1, "{align:?}: {map}");
        assert_eq!(map.matches("https://example.com/path ").count(), 1, "{align:?}: {map}");
    }

    // The closed line is 2 pt below the artboard. The path ends open, so the stroke reaches 4 pt on either side.
    let mut path = path_with_square(42.0);
    path.subpaths[0].closed = true;
    path.subpaths.extend(shapes::line(Point::new(35.0, 50.0), Point::new(45.0, 50.0)).subpaths);
    let mut look = Appearance::basic(red.clone(), red.clone(), 8.0);
    look.stroke_mut().unwrap().align = StrokeAlign::Inside;
    let map = export(path, look);
    assert_eq!(map.matches("rect https://example.com/path ").count(), 1, "{map}");
    assert!(!map.contains("poly "), "{map}");

    // A line has no corner for a miter to reach out of, so this stroke ends 1.5 pt below the artboard.
    let map = areas(42.0, Appearance::default_art());
    assert_eq!(map.matches("poly https://example.com/path ").count(), 1, "{map}");
    assert!(!map.contains("rect "), "{map}");

    let map = areas(5.0, Appearance::basic(red.clone(), Paint::None, 0.0));
    assert_eq!(map.matches("poly https://example.com/path ").count(), 1, "{map}");
    assert!(!map.contains("rect "), "{map}");

    // A stroke at 0% opacity draws nothing.
    let mut clear = Appearance::basic(red.clone(), red, 8.0);
    clear.stroke_mut().unwrap().opacity = 0.0;
    let map = areas(5.0, clear);
    assert_eq!(map.matches("poly https://example.com/path ").count(), 1, "{map}");
    assert!(!map.contains("rect "), "{map}");
}

/// Only the line with an arrowhead reaches as far as that does. A 1 pt line 1 pt below the image, without the
/// arrowhead of the other line, leaves the square's polygon, in a path and in a compound path.
#[test]
fn an_image_map_area_reaches_for_an_arrowhead_on_its_own_line() {
    use craft_geom::{FillRule, PathData, Point, Rect, shapes};
    use vectorcraft_doc::{Appearance, Arrowhead, ImageMap, Node, NodeKind};

    let areas = |lines: [[Point; 2]; 2], appearance: &Appearance, compound: bool| {
        let mut s = session();
        s.edit("Insert", |d, _| {
            let mut parts: Vec<PathData> = lines.map(|[from, to]| shapes::line(from, to)).into();
            parts.push(shapes::rectangle(Rect::new(20.0, 20.0, 30.0, 30.0)));
            let mut node = if compound {
                let children = parts.into_iter().map(|path| std::sync::Arc::new(Node::path(d.alloc_id(), path, Appearance::default()))).collect();
                Node::new(d.alloc_id(), NodeKind::Compound { children, rule: FillRule::NonZero })
            } else {
                let mut path = PathData::default();
                path.subpaths.extend(parts.into_iter().flat_map(|part| part.subpaths));
                Node::path(d.alloc_id(), path, Appearance::default())
            };
            node.appearance = appearance.clone().into();
            node.edit_attrs(|attrs| {
                attrs.url = "https://example.com/path".into();
                attrs.image_map = ImageMap::Polygon;
            });
            d.insert(Some(d.layers[0].id), 0, node).unwrap();
            Ok(())
        })
        .unwrap();
        let r = s.execute("document.export", &json!({"format": "jpg", "imageMap": "server"})).unwrap();
        String::from_utf8(b64(&r["linked"][0])).unwrap()
    };

    let mut start = Appearance::default_art();
    start.stroke_mut().unwrap().start_arrow = Some(Arrowhead::Triangle);
    // The path ends with the closed square, so the stroke names the line with its end arrowhead.
    let mut end = Appearance::default_art();
    let stroke = end.stroke_mut().unwrap();
    (stroke.end_arrow, stroke.end_arrow_subpath) = (Some(Arrowhead::Triangle), Some(1));
    let (near, far) = ([Point::new(5.0, 41.0), Point::new(15.0, 41.0)], [Point::new(5.0, 100.0), Point::new(15.0, 100.0)]);
    // Two lines from one point 10 pt below the image: the first, with the arrowhead, leads away from it.
    let shared = Point::new(5.0, 50.0);
    let from_one_point = [[shared, Point::new(5.0, 60.0)], [shared, near[0]]];
    for (name, look, lines, shape) in [
        ("start", &start, [near, far], "rect"),
        ("start", &start, [far, near], "poly"),
        ("start", &start, from_one_point, "poly"),
        ("end", &end, [far, near], "rect"),
        ("end", &end, [near, far], "poly"),
    ] {
        for compound in [false, true] {
            let map = areas(lines, look, compound);
            assert_eq!(map.matches(&format!("{shape} https://example.com/path ")).count(), 1, "{name} {lines:?} {compound}: {map}");
            assert_eq!(map.matches("https://example.com/path ").count(), 1, "{name} {lines:?} {compound}: {map}");
        }
    }
}

/// A line of three anchors outlines no area: with a stroke in the image the area is a rectangle, as it
/// is for a line of two.
#[test]
fn an_image_map_area_covers_a_line_with_an_anchor_in_the_middle() {
    use craft_geom::{Point, Rect, shapes};
    use vectorcraft_doc::{Appearance, ImageMap, Node};

    let mut s = session();
    s.edit("Insert", |d, _| {
        let mut path = shapes::line(Point::new(5.0, 5.0), Point::new(15.0, 5.0));
        let middle = shapes::line(Point::new(10.0, 5.0), Point::new(15.0, 5.0)).subpaths[0].anchors[0];
        path.subpaths[0].anchors.insert(1, middle);
        path.subpaths.extend(shapes::rectangle(Rect::new(20.0, 20.0, 30.0, 30.0)).subpaths);
        let mut node = Node::path(d.alloc_id(), path, Appearance::default_art());
        node.edit_attrs(|attrs| {
            attrs.url = "https://example.com/path".into();
            attrs.image_map = ImageMap::Polygon;
        });
        d.insert(Some(d.layers[0].id), 0, node).unwrap();
        Ok(())
    })
    .unwrap();
    let r = s.execute("document.export", &json!({"format": "jpg", "imageMap": "server"})).unwrap();
    let map = String::from_utf8(b64(&r["linked"][0])).unwrap();
    assert_eq!(map.matches("rect https://example.com/path ").count(), 1, "{map}");
    assert!(!map.contains("poly "), "{map}");
}

/// The area of a symbol instance covers its symbol's art, the strokes in it included, as the area of
/// the same art outside a symbol does. So does the area of a group that holds the instance.
#[test]
fn an_image_map_area_covers_the_art_of_a_symbol_instance() {
    let mut s = session();
    // The box of 10 × 10 pt with a 4 pt stroke paints from 2 pt outside its path.
    s.execute("shape.rectangle", &json!({"x": 20, "y": 15, "width": 10, "height": 10})).unwrap();
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    let area = |s: &mut Session, url: &str| {
        s.execute("attributes.set", &json!({"url": url, "imageMap": "rectangle"})).unwrap();
        let r = s.execute("document.export", &json!({"format": "jpg", "imageMap": "server"})).unwrap();
        let map = String::from_utf8(b64(&r["linked"][0])).unwrap();
        let start = format!("rect {url} ");
        map.lines().find_map(|l| l.strip_prefix(start.as_str())).unwrap_or_else(|| panic!("no area for {url}: {map}")).to_owned()
    };
    let plain = area(&mut s, "https://example.com/path");
    assert_eq!(plain, "18,13 32,27");
    s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
    assert_eq!(area(&mut s, "https://example.com/instance"), plain, "the instance");
    s.execute("object.group", &json!({})).unwrap();
    assert_eq!(area(&mut s, "https://example.com/group"), plain, "a group of the instance");
}

/// JPEG files named `.jpe`, `.jfif`, `.jfi` or `.jif` open and place as JPEG, in any case; the
/// dialogs and a drop on the window take them by their extension, the desktop packaging doesn't
/// associate them, and an export picks JPEG by extension only for `.jpg` and `.jpeg` (an explicit
/// `format: "jpg"` writes JPEG to any name).
#[test]
fn jpe_and_jfif_files_open_and_place() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    let jpg = b64(&s.execute("document.export", &json!({"format": "jpg"})).unwrap());
    let data = vectorcraft_format::base64_encode(&jpg);
    for name in ["art.jpe", "ART.JPE", "art.jfif", "ART.JFIF", "art.jfi", "art.Jif"] {
        assert_eq!(readable_format_for_name(name).map(|f| f.id), Some("jpg"), "{name}");
        let r = s.execute("document.open", &json!({"name": name, "dataBase64": data})).unwrap();
        assert_eq!((&r["format"], &r["warnings"]), (&json!("jpg"), &json!([])), "{name}: {r}");
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let r = s.execute("file.place", &json!({"name": name, "dataBase64": data})).unwrap();
        assert_eq!((&r["format"], r["ids"].as_array().map(Vec::len)), (&json!("jpg"), Some(1)), "{name}: {r}");
    }
    let jpeg = ("JPEG", &["jpg", "jpeg", "jpe", "jfif", "jfi", "jif"][..]);
    assert!(open_filters().any(|f| f == jpeg) && place_filters().any(|f| f == jpeg));
    for ext in ["jpe", "jfif", "jfi", "jif"] {
        assert!(OPEN_EXTS.contains(&ext) && PLACE_EXTS.contains(&ext) && UNASSOCIATED_EXTS.contains(&ext), "{ext}");
        assert!(!export_extensions().contains(&ext), "{ext}");
        let path = format!("x.{ext}");
        assert!(format_for_name(&path).is_none() && writable_format(None, Some(&path)).is_err(), "{ext}");
        assert_eq!(writable_format(Some("jpg"), Some(&path)).map(|f| f.id), Ok("jpg"), "{ext}");
        assert!(s.execute("document.export", &json!({"path": path})).is_err(), "{ext}");
    }
}
