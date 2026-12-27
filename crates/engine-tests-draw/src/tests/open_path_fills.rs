//! Document Setup › Don't Fill Open Paths (`document.setup {dontFillOpenPaths}`): an open path shows,
//! prints and exports without its fill, keeps the fill in the document, and stays a path in the files
//! that can hold one that nothing paints.

use craft_geom::{PathData, Point};
use serde_json::{Value, json};
use vectorcraft_doc::{AppearanceItem, Node, NodeId, NodeKind, hit};
use vectorcraft_render::{RenderOptions, Rendered, Renderer};

use crate::cmd::clipboard::{Clipboard, art_resources};
use crate::*;

/// Three corners of a triangle, not joined back to the first one.
const BENT: &str = "M20 20 L80 20 L80 70";
/// An open path with handles.
const CURVED: &str = "M20 20 C40 5 60 5 80 20 L80 70";
/// Inside the area a fill of [`BENT`] and [`CURVED`] paints, away from the path itself.
const INSIDE: Point = Point::new(70.0, 35.0);
/// Inside the box around [`BENT`] and [`CURVED`], away from the area their fill paints.
const OUTSIDE: Point = Point::new(30.0, 60.0);

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn session() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    s
}

fn set(s: &mut Session, on: bool) {
    run(s, "document.setup", json!({"dontFillOpenPaths": on}));
}

/// The path `d` with a red fill and no stroke.
fn filled(s: &mut Session, d: &str) -> NodeId {
    let id = run(s, "path.create", json!({"d": d}))["id"].as_u64().unwrap();
    run(s, "paint.setFill", json!({"color": "#ff0000", "ids": [id]}));
    run(s, "paint.setStroke", json!({"none": true, "ids": [id]}));
    NodeId(id)
}

fn stroked(s: &mut Session, id: NodeId) {
    run(s, "paint.setStroke", json!({"color": "#000000", "ids": [id.0]}));
}

fn doc(s: &Session) -> &Document {
    &s.doc().unwrap().doc
}

fn picture(s: &Session) -> Rendered {
    Renderer::new().render(doc(s), 100, 100, Affine::IDENTITY, &RenderOptions::default())
}

fn shows(r: &Rendered, p: Point) -> bool {
    r.pixel(p.x as u32, p.y as u32)[3] > 128
}

fn paints(n: &Node, fills: bool) -> bool {
    n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none() && matches!(i, AppearanceItem::Fill(_)) == fills)
}

/// The paths of `d`, each with whether a fill and whether a stroke paints it.
fn paths(d: &Document) -> Vec<(PathData, bool, bool)> {
    let mut out = vec![];
    d.walk(|n| {
        if let NodeKind::Path { path, .. } = &n.kind {
            out.push((path.clone(), paints(n, true), paints(n, false)));
        }
    });
    out
}

fn bytes(s: &mut Session, p: &Value) -> Vec<u8> {
    let r = run(s, "document.export", p.clone());
    vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
}

/// The art in the document exported with `p`, read as another app reads it: without the VectorCraft
/// document that every EPS and version 14 `.ai` file carries.
fn drawn(s: &mut Session, p: &Value) -> Document {
    if p["aiVersion"] == "14" {
        let data = vectorcraft_pdf::illustrator_data(&bytes(s, p), None).expect("an editing copy");
        return vectorcraft_eps::ai_alone(&data).unwrap().0;
    }
    let back = if p["format"] == "eps" {
        let mut file = bytes(s, p);
        let native = b"%VectorCraft_BeginData: native";
        let at = file.windows(native.len()).position(|w| w == native).expect("the document it carries") + native.len();
        file[at - 1] = b'x';
        opened(&file, "eps")
    } else {
        reopened(s, p)
    };
    doc(&back).clone()
}

/// The document exported with `p` and opened again.
fn reopened(s: &mut Session, p: &Value) -> Session {
    let ext = match p["format"].as_str().unwrap() {
        "hpgl" => "plt",
        f => f,
    };
    opened(&bytes(s, p), ext)
}

fn opened(file: &[u8], ext: &str) -> Session {
    let data = vectorcraft_format::base64_encode(file);
    let mut o = Session::new();
    run(&mut o, "document.open", json!({"name": format!("art.{ext}"), "dataBase64": data}));
    o
}

/// Does `got` hold the open path `want`, somewhere on the page, drawn from either end?
fn same_open_path(got: &PathData, want: &PathData, handles: bool) -> bool {
    let ([g], [w]) = (&got.subpaths[..], &want.subpaths[..]) else { return false };
    let points = |anchors: &mut dyn Iterator<Item = [Point; 3]>| -> Vec<Point> {
        anchors.flat_map(|[p, a, b]| if handles { vec![a, p, b] } else { vec![p] }).collect()
    };
    let forward = points(&mut g.anchors.iter().map(|a| [a.p, a.h_in, a.h_out]));
    let backward = points(&mut g.anchors.iter().rev().map(|a| [a.p, a.h_out, a.h_in]));
    let want = points(&mut w.anchors.iter().map(|a| [a.p, a.h_in, a.h_out]));
    let close = |got: &[Point]| got.len() == want.len() && got.iter().zip(&want).all(|(g, w)| ((*g - got[0]) - (*w - want[0])).hypot() < 0.2);
    !g.closed && (close(&forward) || close(&backward))
}

/// Does a filled path of `found` cover the area that a fill of `want` ([`BENT`] or [`CURVED`])
/// covers, somewhere on the page: a path of its size, over [`INSIDE`] and not over [`OUTSIDE`]?
fn holds_the_fill_of(found: &[(PathData, bool, bool)], want: &PathData) -> bool {
    let w = want.bounds().unwrap();
    found.iter().filter(|(_, fill, _)| *fill).any(|(path, ..)| {
        let Some(g) = path.bounds() else { return false };
        let covers = |p: Point| craft_geom::hit::fill_contains(&path.to_bezpath(), Default::default(), p + (g.origin() - w.origin()));
        (g.width() - w.width()).abs() < 1.0 && (g.height() - w.height()).abs() < 1.0 && covers(INSIDE) && !covers(OUTSIDE)
    })
}

fn path_of(s: &Session, id: NodeId) -> PathData {
    let NodeKind::Path { path, .. } = &doc(s).node(id).unwrap().kind else { panic!("a path") };
    path.clone()
}

#[test]
fn an_open_path_shows_no_fill_while_the_setting_is_on_and_keeps_it() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    let object = doc(&s).node(id).unwrap().clone();
    assert!(shows(&picture(&s), INSIDE), "off by default");
    set(&mut s, true);
    assert!(!shows(&picture(&s), INSIDE));
    assert_eq!(*doc(&s).node(id).unwrap(), object, "the object is as it was");
    run(&mut s, "edit.undo", json!({}));
    assert!(shows(&picture(&s), INSIDE));
    run(&mut s, "edit.redo", json!({}));
    assert!(!shows(&picture(&s), INSIDE));
    run(&mut s, "path.close", json!({"id": id.0}));
    assert!(shows(&picture(&s), INSIDE), "a closed path shows its fill");
}

#[test]
fn the_setting_is_one_undo_step_and_none_when_it_does_not_change() {
    let mut s = session();
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = steps(&s);
    set(&mut s, false);
    assert_eq!(steps(&s), before);
    set(&mut s, true);
    set(&mut s, true);
    assert_eq!(steps(&s), before + 1);
    assert_eq!(run(&mut s, "document.setup", json!({}))["dontFillOpenPaths"], true);
}

#[test]
fn the_setting_is_saved_and_a_file_without_it_opens_with_it_off() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    let off = bytes(&mut s, &json!({"format": "vectorcraft"}));
    set(&mut s, true);
    let back = reopened(&mut s, &json!({"format": "vectorcraft"}));
    assert!(doc(&back).setup.dont_fill_open_paths);
    assert_eq!(doc(&back).node(id).unwrap().appearance, doc(&s).node(id).unwrap().appearance, "its fill is saved");
    let plain = vectorcraft_format::load(&off).unwrap();
    assert!(!plain.setup.dont_fill_open_paths);
    let saved = |d: &Document| serde_json::to_string(d).unwrap().contains("dontFillOpenPaths");
    assert!(!saved(&plain) && saved(doc(&back)), "written only when on");
}

#[test]
fn a_click_inside_an_unfilled_open_path_does_not_select_it() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    stroked(&mut s, id);
    let hit = |s: &Session, p: Point| hit::hit_test(doc(s), p, Default::default()).map(|h| h.leaf);
    assert_eq!(hit(&s, INSIDE), Some(id));
    set(&mut s, true);
    assert_eq!(hit(&s, INSIDE), None);
    assert_eq!(hit(&s, Point::new(50.0, 20.0)), Some(id), "its stroke");
}

#[test]
fn one_renderer_draws_the_art_again_when_the_setting_changes() {
    let mut s = session();
    let path = filled(&mut s, BENT);
    run(&mut s, "select.set", json!({"ids": [path.0]}));
    run(&mut s, "object.pattern.make", json!({"name": "Tile"}));
    run(&mut s, "object.pattern.done", json!({}));
    let rect = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100}))["id"].clone();
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [rect]}));
    run(&mut s, "paint.setFill", json!({"swatch": "Tile", "ids": [rect]}));
    run(&mut s, "select.set", json!({"ids": [path.0]}));
    run(&mut s, "edit.clear", json!({}));
    let mut r = Renderer::new();
    let mut ink = |s: &Session| {
        let picture = r.render(doc(s), 100, 100, Affine::IDENTITY, &RenderOptions::default());
        (0..100).flat_map(|y| (0..100).map(move |x| (x, y))).filter(|&(x, y)| picture.pixel(x, y)[3] > 128).count()
    };
    let filled = ink(&s);
    assert!(filled > 0, "the tile's open path is filled");
    set(&mut s, true);
    assert_eq!(ink(&s), 0, "the cached tile is not used");
    set(&mut s, false);
    assert_eq!(ink(&s), filled);
}

#[test]
fn a_preview_of_the_art_has_another_key_with_the_setting_on() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    let key = |s: &Session| art_resources(doc(s), [doc(s).node(id).unwrap()]).key;
    let off = key(&s);
    set(&mut s, true);
    assert_ne!(key(&s), off);
    set(&mut s, false);
    assert_eq!(key(&s), off);
}

/// Each vector format that can hold the path: an open path with a fill and no stroke is in the file
/// with the same points and no fill, and opens again as an open path.
#[test]
fn vector_files_hold_an_unpainted_open_path() {
    let formats = [
        json!({"format": "svg", "preserveEditing": false}),
        json!({"format": "pdf", "preserveEditing": false}),
        json!({"format": "pdf", "preserveEditing": false, "compatibility": "1.3"}),
        json!({"format": "eps"}),
        json!({"format": "eps", "editableEps": true}),
        json!({"format": "ai", "aiVersion": "14"}),
        json!({"format": "ai", "aiVersion": "7"}),
        json!({"format": "cmx"}),
    ];
    for p in formats {
        let mut s = session();
        let id = filled(&mut s, CURVED);
        set(&mut s, true);
        let found = paths(&drawn(&mut s, &p));
        let [(path, fill, stroke)] = &found[..] else { panic!("{p}: {found:?}") };
        assert!(!fill && !stroke, "{p}: the path is not painted");
        assert!(same_open_path(path, &path_of(&s, id), true), "{p}: {path:?}");
        // The fill is there with the setting off, so the path above lost it to the setting.
        set(&mut s, false);
        let off = paths(&drawn(&mut s, &p));
        assert!(holds_the_fill_of(&off, &path_of(&s, id)), "{p}: filled with the setting off: {off:?}");
    }
}

/// A level line and four sides of a box whose ends meet without being joined: the forms a PDF reader
/// can take for something else.
#[test]
fn a_pdf_holds_a_level_line_and_an_unjoined_box_as_open_paths() {
    for d in ["M20 50 L80 50", "M50 20 L50 80", "M20 20 L80 20 L80 70 L20 70 L20 20"] {
        let mut s = session();
        let id = filled(&mut s, d);
        set(&mut s, true);
        let back = reopened(&mut s, &json!({"format": "pdf", "preserveEditing": false}));
        let found = paths(doc(&back));
        let [(path, false, false)] = &found[..] else { panic!("{d}: {found:?}") };
        assert!(same_open_path(path, &path_of(&s, id), true), "{d}: {path:?}");
        assert!(!shows(&picture(&back), INSIDE), "{d}");
    }
}

/// CAD drawings and plots have no unpainted path: the open path is in them as plain lines.
#[test]
fn drawings_and_plots_hold_the_open_path_as_lines() {
    vectorcraft_cad::dwg::allow_in_process();
    for p in [json!({"format": "dxf"}), json!({"format": "dwg"}), json!({"format": "hpgl"})] {
        let mut s = session();
        let id = filled(&mut s, BENT);
        set(&mut s, true);
        let back = reopened(&mut s, &p);
        let found = paths(doc(&back));
        let [(path, false, _)] = &found[..] else { panic!("{p}: {found:?}") };
        assert!(same_open_path(path, &path_of(&s, id), false), "{p}: {path:?}");
    }
}

/// The metafile formats have no unpainted path either: the path is left out, with a warning.
#[test]
fn metafiles_leave_an_unpainted_open_path_out_with_a_warning() {
    for format in ["emf", "wmf", "pict"] {
        let mut s = session();
        let id = filled(&mut s, BENT);
        let want = path_of(&s, id);
        let warned = |s: &mut Session| {
            let r = run(s, "document.export", json!({"format": format}));
            r["warnings"].as_array().is_some_and(|w| w.iter().any(|w| w.as_str().unwrap().contains("open paths left without")))
        };
        let held = |s: &mut Session| paths(doc(&reopened(s, &json!({"format": format}))));
        assert!(!warned(&mut s), "{format}: filled");
        let off = held(&mut s);
        assert!(holds_the_fill_of(&off, &want), "{format}: filled with the setting off: {off:?}");
        set(&mut s, true);
        assert!(warned(&mut s), "{format}");
        let found = held(&mut s);
        let shows_it = |(path, fill, stroke): &&(PathData, bool, bool)| *fill || *stroke || same_open_path(path, &want, false);
        let left_in: Vec<_> = found.iter().filter(shows_it).collect();
        assert!(left_in.is_empty(), "{format}: {left_in:?}");
    }
}

/// A path of an open and a closed subpath has the fill of the closed one alone in each vector format.
#[test]
fn vector_files_fill_only_the_closed_subpath_of_a_path() {
    let formats = [
        json!({"format": "svg", "preserveEditing": false}),
        json!({"format": "pdf", "preserveEditing": false}),
        json!({"format": "eps"}),
        json!({"format": "ai", "aiVersion": "14"}),
        json!({"format": "ai", "aiVersion": "7"}),
    ];
    for p in formats {
        let mut s = session();
        filled(&mut s, "M20 20 L80 20 L80 70 M10 80 L30 80 L30 95 Z");
        // The widths and heights of what is filled. The members of a compound path have its appearance
        // and draw nothing of their own.
        let fills = |s: &mut Session| -> Vec<(f64, f64)> {
            let (mut out, mut members) = (vec![], std::collections::HashSet::new());
            drawn(s, &p).walk(|n| {
                if let NodeKind::Compound { children, .. } = &n.kind {
                    members.extend(children.iter().map(|c| c.id));
                }
                if paints(n, true)
                    && !members.contains(&n.id)
                    && let Some(b) = n.geometric_bounds()
                {
                    out.push((b.width().round(), b.height().round()));
                }
            });
            out
        };
        assert_eq!(fills(&mut s), [(70.0, 75.0)], "{p}: filled with the setting off");
        set(&mut s, true);
        assert_eq!(fills(&mut s), [(20.0, 15.0)], "{p}: the closed subpath");
    }
}

/// The art of a brush is drawn in copies along a stroke: an open path in it that nothing paints is no
/// object of the document, so a file has only the line.
#[test]
fn a_brushs_unpainted_open_paths_are_not_written_along_the_stroke() {
    let svg = json!({"format": "svg", "preserveEditing": false});
    for p in [json!({"format": "dxf"}), json!({"format": "eps"}), json!({"format": "pdf", "preserveEditing": false}), svg] {
        let mut s = session();
        let art = filled(&mut s, "M10 10 L18 10 L18 18");
        run(&mut s, "brush.new", json!({"type": "scatter", "name": "Corners", "ids": [art.0]}));
        run(&mut s, "select.set", json!({"ids": [art.0]}));
        run(&mut s, "edit.clear", json!({}));
        let line = run(&mut s, "path.create", json!({"d": "M10 50 L90 50"}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"none": true, "ids": [line]}));
        run(&mut s, "select.set", json!({"ids": [line]}));
        run(&mut s, "brush.apply", json!({"name": "Corners"}));
        assert!(!paths(&drawn(&mut s, &p)).is_empty(), "{p}: the copies are drawn");
        set(&mut s, true);
        let found = paths(&drawn(&mut s, &p));
        assert!(found.is_empty(), "{p}: {found:?}");
    }
}

/// The page of the art's bounds and the crop of a selection leave no room along a stroke for brush
/// art that nothing paints.
#[test]
fn a_brushs_unpainted_open_paths_add_no_room_to_an_export() {
    let mut s = session();
    let art = filled(&mut s, "M10 10 L18 10 L18 18");
    run(&mut s, "brush.new", json!({"type": "scatter", "name": "Corners", "ids": [art.0]}));
    run(&mut s, "select.set", json!({"ids": [art.0]}));
    run(&mut s, "edit.clear", json!({}));
    let line = NodeId(run(&mut s, "path.create", json!({"d": "M10 50 L90 50"}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setFill", json!({"none": true, "ids": [line.0]}));
    run(&mut s, "select.set", json!({"ids": [line.0]}));
    run(&mut s, "brush.apply", json!({"name": "Corners"}));
    let heights = |s: &Session| {
        let page = vectorcraft_render::encode::output_bounds(doc(s)).unwrap();
        // The line is the selection.
        let (_, crop) = crate::cmd::fileio::selection_doc(s.doc().unwrap(), "document.exportSelection", "svg").unwrap();
        (page.height(), crop.height())
    };
    let (page, crop) = heights(&s);
    assert!(page > 6.0 && crop > 6.0, "the filled copies are drawn: {page}, {crop}");
    set(&mut s, true);
    let (page, crop) = heights(&s);
    assert!(page < 3.0 && crop < 3.0, "only the line is left: {page}, {crop}");
}

/// The open steps of a blend in a brush's art, which take their fill from a closed key, are not
/// written either.
#[test]
fn the_open_steps_of_a_blend_in_a_brush_are_not_written_along_the_stroke() {
    let mut s = session();
    let bent = filled(&mut s, "M10 10 L18 10 L18 18");
    let closed = filled(&mut s, "M30 10 L38 10 L38 18 Z");
    let blend = run(&mut s, "object.blend.make", json!({"ids": [bent.0, closed.0], "steps": 3}))["id"].clone();
    run(&mut s, "brush.new", json!({"type": "scatter", "name": "Steps", "ids": [blend]}));
    run(&mut s, "select.set", json!({"ids": [blend]}));
    run(&mut s, "edit.clear", json!({}));
    let line = run(&mut s, "path.create", json!({"d": "M10 50 L90 50"}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"none": true, "ids": [line]}));
    run(&mut s, "select.set", json!({"ids": [line]}));
    run(&mut s, "brush.apply", json!({"name": "Steps"}));
    set(&mut s, true);
    let found = paths(&drawn(&mut s, &json!({"format": "eps"})));
    assert!(found.iter().any(|(_, fill, _)| *fill), "the closed steps are drawn: {found:?}");
    assert!(!found.iter().any(|(_, fill, stroke)| !fill && !stroke), "{found:?}");
}

/// A path with neither fill nor stroke of its own is written as before.
#[test]
fn a_path_without_a_fill_of_its_own_is_not_marked() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    run(&mut s, "paint.setFill", json!({"none": true, "ids": [id.0]}));
    set(&mut s, true);
    let p = json!({"format": "eps"});
    let on = paths(&drawn(&mut s, &p)).len();
    set(&mut s, false);
    assert_eq!(on, paths(&drawn(&mut s, &p)).len());
}

/// A stroked open path keeps its stroke and its shape in a file, and no second, unpainted path is
/// written beside it.
#[test]
fn a_stroked_open_path_exports_once_without_its_fill() {
    for p in [json!({"format": "svg", "preserveEditing": false}), json!({"format": "pdf", "preserveEditing": false}), json!({"format": "eps"})] {
        let mut s = session();
        let id = filled(&mut s, BENT);
        stroked(&mut s, id);
        set(&mut s, true);
        let found = paths(&drawn(&mut s, &p));
        assert!(matches!(&found[..], [(path, false, true)] if !path.subpaths[0].closed), "{p}: {found:?}");
    }
}

/// The native document a file carries for VectorCraft keeps the fill and the setting.
#[test]
fn a_file_with_editing_data_reopens_with_the_fill_and_the_setting() {
    for p in [json!({"format": "svg", "preserveEditing": true}), json!({"format": "pdf", "preserveEditing": true}), json!({"format": "ai"})] {
        let mut s = session();
        let id = filled(&mut s, BENT);
        set(&mut s, true);
        let back = reopened(&mut s, &p);
        assert!(doc(&back).setup.dont_fill_open_paths, "{p}");
        assert!(paints(doc(&back).node(id).unwrap(), true), "{p}");
    }
}

#[test]
fn a_picture_file_shows_no_fill_and_keeps_its_size() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    set(&mut s, true);
    run(&mut s, "shape.rectangle", json!({"x": 0, "y": 80, "width": 10, "height": 10}));
    // The size and samples of the art's own box.
    let png = |s: &mut Session| {
        let image = craft_image_codecs::decode(&bytes(s, &json!({"format": "png", "useArtboards": false}))).unwrap();
        (image.dimensions(), image.into_data())
    };
    let unfilled = png(&mut s);
    // As an ordinary path with no fill and no stroke.
    run(&mut s, "paint.setFill", json!({"none": true, "ids": [id.0]}));
    let plain = png(&mut s);
    assert_eq!(unfilled.0, plain.0);
    assert!(unfilled.1 == plain.1, "the same picture");
    run(&mut s, "edit.undo", json!({}));
    set(&mut s, false);
    assert!(png(&mut s).1 != plain.1, "the fill shows with the setting off");
}

/// Object › Rasterize makes its image over what is drawn: a shadow 60 pt below the fill of an open path
/// makes it taller only while the fill is drawn. The image has the same room on every side, as far as
/// the shadow reaches below: 60 pt above and below the 50 pt tall path.
#[test]
fn a_rasterized_open_path_has_no_room_for_the_shadow_of_its_undrawn_fill() {
    let height = |on: bool| {
        let mut s = session();
        let id = filled(&mut s, BENT);
        s.edit("Fixture", |d, _| {
            let shadow = json!({"x": 0, "y": 60, "blur": 0});
            let fill = d.node_mut(id).unwrap().appearance.fill_mut().unwrap();
            fill.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: shadow, visible: true });
            Ok(())
        })
        .unwrap();
        set(&mut s, on);
        run(&mut s, "object.rasterize", json!({"ids": [id.0], "ppi": 72}));
        let mut found = vec![];
        doc(&s).walk(|n| {
            if let NodeKind::Image(image) = &n.kind {
                found.push(image.height);
            }
        });
        let [height] = found[..] else { panic!("{} images", found.len()) };
        height
    };
    assert_eq!((height(true), height(false)), (50, 60 + 50 + 60));
}

/// A path in a transparent group stays in a PDF version that flattens transparency.
#[test]
fn flattened_transparency_keeps_the_unpainted_path() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    let rect = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 60, "width": 40, "height": 30}))["id"].clone();
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [rect]}));
    let group = run(&mut s, "object.group", json!({"ids": [id.0, rect]}))["id"].clone();
    run(&mut s, "transparency.set", json!({"ids": [group], "opacity": 50}));
    set(&mut s, true);
    let want = path_of(&s, id);
    for p in [json!({"format": "pdf", "preserveEditing": false, "compatibility": "1.3"}), json!({"format": "eps"})] {
        let found = paths(&drawn(&mut s, &p));
        assert!(found.iter().any(|(path, fill, stroke)| !fill && !stroke && same_open_path(path, &want, true)), "{p}: {found:?}");
    }
    run(&mut s, "object.flattenTransparency", json!({"ids": [group]}));
    let found = paths(doc(&s));
    assert!(found.iter().any(|(path, fill, stroke)| !fill && !stroke && same_open_path(path, &want, true)), "{found:?}");
    assert!(!shows(&picture(&s), INSIDE));
}

/// A stroke that a symbol instance gives an open path draws in the files, in place of the path that
/// nothing paints.
#[test]
fn an_instances_stroke_on_an_unpainted_open_path_is_written() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    let instance = run(&mut s, "symbol.new", json!({"name": "Mark", "type": "dynamic", "ids": [id.0]}))["id"].clone();
    let art = &doc(&s).symbols.iter().find(|sym| sym.name == "Mark").unwrap().art;
    let at: Vec<u32> = art.children().map_or(vec![], |_| vec![0]);
    run(&mut s, "symbol.instance.setAppearance", json!({"id": instance, "path": at, "stroke": "#0000ff"}));
    set(&mut s, true);
    for p in [json!({"format": "dxf"}), json!({"format": "eps"})] {
        let found = paths(&drawn(&mut s, &p));
        assert!(matches!(&found[..], [(_, false, true)]), "{p}: {found:?}");
    }
}

/// An open path that loses its stroke to an instance stays in the files as a path that nothing paints.
#[test]
fn an_instance_without_the_paths_stroke_keeps_the_open_path_in_a_file() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    stroked(&mut s, id);
    let want = path_of(&s, id);
    let instance = run(&mut s, "symbol.new", json!({"name": "Mark", "type": "dynamic", "ids": [id.0]}))["id"].clone();
    let art = &doc(&s).symbols.iter().find(|sym| sym.name == "Mark").unwrap().art;
    let at: Vec<u32> = art.children().map_or(vec![], |_| vec![0]);
    run(&mut s, "symbol.instance.setAppearance", json!({"id": instance, "path": at, "stroke": {"none": true}}));
    set(&mut s, true);
    let found = paths(&drawn(&mut s, &json!({"format": "eps"})));
    let [(path, false, false)] = &found[..] else { panic!("{found:?}") };
    assert!(same_open_path(path, &want, true), "{path:?}");
}

/// An SVG file still holds the art of a symbol with an open path in a group once, for all its
/// instances.
#[test]
fn an_svg_shares_a_symbols_art_with_the_setting_on() {
    let mut s = session();
    // The art is 20 pt each way, the size symbol art is kept at: an instance that scales it can't
    // share art with a stroke, which keeps its weight.
    let open = filled(&mut s, "M20 20 L40 20 L40 35");
    stroked(&mut s, open);
    let rect = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 30, "width": 10, "height": 10}))["id"].clone();
    let group = run(&mut s, "object.group", json!({"ids": [open.0, rect]}))["id"].clone();
    run(&mut s, "symbol.new", json!({"name": "Mark", "type": "dynamic", "ids": [group]}));
    run(&mut s, "symbol.place", json!({"name": "Mark", "x": 50, "y": 50}));
    let uses = |s: &mut Session| {
        let file = bytes(s, &json!({"format": "svg", "preserveEditing": false}));
        String::from_utf8(file).unwrap().matches("<use").count()
    };
    let off = uses(&mut s);
    assert!(off >= 2, "{off}");
    set(&mut s, true);
    assert_eq!(uses(&mut s), off);
}

/// What is copied carries the path as it is drawn for other apps, and the object with its fill for
/// VectorCraft.
#[test]
fn a_copy_holds_the_unpainted_path_for_other_apps_and_the_fill_for_its_own() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    set(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "edit.copy", json!({}));
    let own = Clipboard::from_private(&s.clipboard.to_private()).unwrap().to_document();
    let fills = |d: &Document| paths(d).iter().map(|(_, fill, _)| *fill).collect::<Vec<_>>();
    assert!(own.setup.dont_fill_open_paths);
    assert_eq!(fills(&own), [true], "the private copy");
    let mut o = Session::new();
    let svg = s.clipboard.svg().unwrap();
    run(&mut o, "document.open", json!({"name": "copy.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())}));
    let found = paths(doc(&o));
    let [(path, false, false)] = &found[..] else { panic!("{found:?}") };
    assert!(same_open_path(path, &path_of(&s, id), true), "{path:?}");
    run(&mut s, "edit.paste", json!({}));
    assert_eq!(fills(doc(&s)), [true, true], "a paste keeps the fill");
}

/// A clipping path clips as before.
#[test]
fn an_open_clipping_path_still_clips() {
    let mut s = session();
    let rect = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100}))["id"].clone();
    let clip = filled(&mut s, BENT);
    run(&mut s, "select.set", json!({"ids": [rect, clip.0]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    let probes = [INSIDE, Point::new(30.0, 60.0)];
    let before = probes.map(|p| shows(&picture(&s), p));
    assert_eq!(before, [true, false]);
    set(&mut s, true);
    assert_eq!(probes.map(|p| shows(&picture(&s), p)), before);
}

/// Art flattened over an open clipping path takes the color of the path's fill only while it shows.
#[test]
fn flattened_art_has_no_color_of_an_unfilled_clipping_path() {
    for on in [false, true] {
        let mut s = session();
        set(&mut s, on);
        let rect = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"color": "#0000ff", "ids": [rect]}));
        run(&mut s, "paint.setStroke", json!({"none": true, "ids": [rect]}));
        run(&mut s, "transparency.set", json!({"ids": [rect], "opacity": 50}));
        let clip = filled(&mut s, BENT);
        run(&mut s, "object.clippingMask.make", json!({"ids": [rect, clip.0]}));
        run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [clip.0]}));
        run(&mut s, "object.flattenTransparency", json!({"ids": [rect]}));
        let [red, green, blue, _] = picture(&s).pixel(INSIDE.x as u32, INSIDE.y as u32);
        assert!(blue > green, "the blue art shows: {red} {green} {blue}");
        assert_eq!(red > green.saturating_add(20), !on, "{red} {green} {blue}");
    }
}
