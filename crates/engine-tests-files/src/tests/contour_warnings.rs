//! What exports, print jobs and commands say about a contour gradient that a raster effect draws at a
//! lower resolution.

use craft_geom::{Affine, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId, NodeKind, Symbol};
use vectorcraft_render::effects::contour::ContourRaster;
use vectorcraft_render::with_contour_work_limit;

use crate::Session;

/// A 200 pt artboard and a square, from `x` across, that Rasterize turns into an image of a contour
/// gradient that runs to its middle.
fn add_square(d: &mut Document, x: f64) -> NodeId {
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let contour = Some(ContourGradient { distance: 80.0, ..Default::default() });
    let paint = GradientPaint { contour, ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops)) };
    let square = shapes::rectangle(Rect::new(x, 20.0, x + 160.0, 180.0));
    let mut node = Node::path(d.alloc_id(), square, Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0));
    let params = json!({"useDocumentResolution": false, "resolution": 72});
    node.appearance.effects.push(Effect { id: "rasterize".into(), params, visible: true });
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, node).unwrap()
}

/// A session with such a square, and its id.
fn session(x: f64) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let id = s.edit("square", |d, _| Ok(add_square(d, x))).unwrap();
    (s, id)
}

/// A black fill without a stroke.
fn black() -> Appearance {
    Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)
}

/// How many of `warnings` say that a contour gradient has a lower resolution.
fn told<'a>(warnings: impl IntoIterator<Item = &'a str>) -> usize {
    warnings.into_iter().filter(|w| *w == ContourRaster::REDUCED_WARNING).count()
}

fn list<'a>(reply: &'a Value, key: &str) -> Vec<&'a str> {
    reply[key].as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

/// Each file says once that the gradient in it has a lower resolution, but not when the art is off its
/// page or the gradient has the resolution asked for.
#[test]
fn files_say_that_the_contour_in_an_effects_image_has_a_lower_resolution() {
    let export = |x: f64, format: &str| {
        let mut d = Document::new(200.0, 200.0);
        add_square(&mut d, x);
        let (_, warnings) = crate::cmd::fileio::encode_with_warnings(&d, format, &json!({"artboard": 0})).unwrap();
        told(warnings.iter().map(String::as_str))
    };
    for format in ["png", "pdf", "svg", "eps", "emf"] {
        let limited = |x: f64| with_contour_work_limit(1 << 14, || export(x, format));
        assert_eq!([limited(20.0), limited(600.0)], [1, 0], "{format}: on the page, off it");
        assert_eq!(export(20.0, format), 0, "{format}: at the resolution asked for");
    }
}

/// A symbol that no instance shows gives no note, also when its name is that of a field of the file.
#[test]
fn a_contour_in_an_unused_symbol_is_not_told() {
    let export = |placed: bool| {
        let mut d = Document::new(200.0, 200.0);
        let id = add_square(&mut d, 20.0);
        let art = d.remove(id).unwrap();
        d.symbols.push(Symbol { name: "title".into(), art, dynamic: false });
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut nodes = vec![Node::path(d.alloc_id(), shapes::rectangle(Rect::new(5.0, 5.0, 10.0, 10.0)), black)];
        if placed {
            nodes.push(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "title".into(), xf: Affine::IDENTITY }));
        }
        let layer = d.layers[0].id;
        for node in nodes {
            d.insert(Some(layer), usize::MAX, node).unwrap();
        }
        let (_, warnings) = crate::cmd::fileio::encode_with_warnings(&d, "emf", &json!({"artboard": 0})).unwrap();
        told(warnings.iter().map(String::as_str))
    };
    assert_eq!([true, false].map(|placed| with_contour_work_limit(1 << 14, || export(placed))), [1, 0], "with an instance, without one");
}

/// An `.ai` file of version 7 that leaves out see-through images gives no note on a gradient in one.
#[test]
fn a_contour_in_an_image_left_out_is_not_told() {
    let export = |images: &str| {
        let mut d = Document::new(200.0, 200.0);
        let id = add_square(&mut d, 20.0);
        if let Some(Paint::Gradient(g)) = d.node_mut(id).and_then(|n| n.appearance.fill_mut()).map(|fill| &mut fill.paint) {
            g.gradient.stops[0].opacity = 0.5;
        }
        let params = json!({"aiVersion": 7, "transparentImages": images});
        let (_, warnings) = crate::cmd::fileio::encode_with_warnings(&d, "ai", &params).unwrap();
        told(warnings.iter().map(String::as_str))
    };
    assert_eq!(["flatten", "omit"].map(|images| with_contour_work_limit(1 << 14, || export(images))), [1, 0], "flattened, left out");
}

/// An export of slices gives the note only when one of its images shows the gradient. The square ends 20 pt
/// before the second slice, which is the width of a pixel at 5% of the size.
#[test]
fn slices_give_the_note_only_when_they_show_the_contour() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    s.edit("square", |d, _| Ok(add_square(d, 20.0))).unwrap();
    let mut slice = |x: f64| s.execute("object.slice.create", &json!({"x": x, "y": 0, "width": 200, "height": 200})).unwrap()["id"].clone();
    let slices = [slice(0.0), slice(200.0)];
    let export = |s: &mut Session, scope: &str, percent: f64| {
        let params = json!({"slices": scope, "percent": percent});
        let reply = with_contour_work_limit(1 << 14, || s.execute("document.exportForWeb", &params)).unwrap();
        told(list(&reply, "warnings"))
    };
    for percent in [100.0, 5.0] {
        let found = slices.each_ref().map(|id| {
            s.execute("object.slice.select", &json!({"slices": [id]})).unwrap();
            export(&mut s, "selected", percent)
        });
        assert_eq!(found, [1, 0], "at {percent}%: the slice over the square, the one beside it");
        assert_eq!(export(&mut s, "none", percent), 1, "at {percent}%: the whole image");
    }
}

/// The flattener preset of a print job prepares all of the art, and the job gives the note only for
/// the gradients on its pages.
#[test]
fn a_flattened_print_job_tells_only_of_the_contours_on_its_pages() {
    // A see-through black rectangle over the square.
    let print = |x: f64, (left, right): (f64, f64), format: &str| {
        let (mut s, id) = session(x);
        s.edit("see-through", |d, _| {
            d.node_mut(id).unwrap().appearance.effects.clear();
            let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let mut over = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(left, 30.0, right, 170.0)), black);
            over.opacity = 0.5;
            let layer = d.layers[0].id;
            d.insert(Some(layer), usize::MAX, over).unwrap();
            Ok(())
        })
        .unwrap();
        s.execute("flattener.presets.save", &json!({"name": "All Raster", "preset": "high", "balance": 0})).unwrap();
        let settings = json!({"advanced": {"flattenerPreset": "All Raster"}});
        let reply = s.execute("file.print", &json!({"settings": settings, "format": format})).unwrap();
        told(list(&reply, "warnings"))
    };
    for format in ["pdf", "postscript"] {
        let limited = |x: f64, over: (f64, f64)| with_contour_work_limit(1 << 14, || print(x, over, format));
        assert_eq!([limited(20.0, (30.0, 170.0)), limited(700.0, (710.0, 850.0))], [1, 0], "{format}: on the page, off it");
        assert_eq!(limited(100.0, (230.0, 250.0)), 1, "{format}: on the page, made into an image by art off it");
        assert_eq!(limited(700.0, (100.0, 850.0)), 0, "{format}: off the page, under art that reaches it");
    }
}

/// A see-through contour gradient lies beside the page. A top layer or an object at 0% opacity reaches both it
/// and the art on the page, which has a hidden contour fill. A PDF without transparency and a print job leave
/// that art out of the flattening, so they do not give the note. When Knockout Group is on for the page, the
/// PDF flattens the three together and gives it.
#[test]
fn art_at_no_opacity_joins_the_contour_beside_the_page_only_where_it_is_flattened() {
    let art = |knockout: bool, in_layer: bool| {
        let (mut s, id) = session(700.0);
        s.edit("a layer at no opacity", |d, _| {
            let beside = d.node_mut(id).unwrap();
            beside.opacity = 0.5;
            beside.appearance.effects.clear();
            let mut look = beside.appearance.clone();
            look.fill_mut().unwrap().visible = false;
            look.items.extend(black().items);
            let mut on_page = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0)), black());
            on_page.appearance = look;
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, on_page).unwrap();

            let mut over = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 30.0, 850.0, 170.0)), black());
            if in_layer {
                let mut clear = Node::layer(d.alloc_id(), "Clear", vectorcraft_doc::LayerColor::Preset(1));
                clear.children_mut().unwrap().push(std::sync::Arc::new(over));
                clear.opacity = 0.0;
                d.layers.push(std::sync::Arc::new(clear));
            } else {
                over.opacity = 0.0;
                d.insert(Some(layer), usize::MAX, over).unwrap();
            }
            d.page_knockout = knockout;
            Ok(())
        })
        .unwrap();
        s
    };
    let pdf = |knockout: bool, in_layer: bool| {
        let p = json!({"artboard": 0, "compatibility": "1.3", "preserveEditing": false, "flattener": {"balance": 0}});
        let s = art(knockout, in_layer);
        let export = || crate::cmd::fileio::encode_with_warnings(&s.doc().unwrap().doc, "pdf", &p).unwrap();
        let (_, warnings) = with_contour_work_limit(1 << 14, export);
        told(warnings.iter().map(String::as_str))
    };
    let print = |format: &str, in_layer: bool| {
        let mut s = art(false, in_layer);
        s.execute("flattener.presets.save", &json!({"name": "All Raster", "preset": "high", "balance": 0})).unwrap();
        let settings = json!({"advanced": {"flattenerPreset": "All Raster"}});
        let reply = with_contour_work_limit(1 << 14, || s.execute("file.print", &json!({"settings": settings, "format": format})).unwrap());
        told(list(&reply, "warnings"))
    };
    for in_layer in [true, false] {
        let exported = [pdf(false, in_layer), pdf(true, in_layer)];
        assert_eq!(exported, [0, 1], "a PDF without transparency, Knockout Group off and on, layer {in_layer}");
        let printed = ["pdf", "postscript"].map(|format| print(format, in_layer));
        assert_eq!(printed, [0, 0], "a print job as PDF and as PostScript, layer {in_layer}");
    }
}

/// So does a print job.
#[test]
fn a_print_job_says_that_the_contour_in_an_effects_image_has_a_lower_resolution() {
    let print = |x: f64, format: &str| {
        let (mut s, _) = session(x);
        let reply = s.execute("file.print", &json!({"settings": {}, "format": format})).unwrap();
        told(list(&reply, "warnings"))
    };
    for format in ["pdf", "postscript"] {
        let limited = |x: f64| with_contour_work_limit(1 << 14, || print(x, format));
        assert_eq!([limited(20.0), limited(600.0)], [1, 0], "{format}: on the page, off it");
        assert_eq!(print(20.0, format), 0, "{format}: at the resolution asked for");
    }
}

/// So do the commands that turn the art into images.
#[test]
fn commands_say_that_the_contour_they_rasterize_has_a_lower_resolution() {
    for (command, params) in [("object.rasterize", json!({"ppi": 72})), ("effect.expandAppearance", json!({}))] {
        let run = || {
            let (mut s, id) = session(20.0);
            let mut params = params.clone();
            params["ids"] = json!([id.0]);
            let reply = s.execute(command, &params).unwrap();
            told(list(&reply, "warningDetails"))
        };
        assert_eq!([with_contour_work_limit(1 << 14, run), run()], [1, 0], "{command}");
    }
}
