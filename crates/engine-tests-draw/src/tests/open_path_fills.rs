//! Document Setup › Don't Fill Open Paths (`document.setup {dontFillOpenPaths}`): an open path shows,
//! prints and exports without its fill, keeps the fill in the document, and stays a path in the files
//! that can hold one that nothing paints.

use craft_geom::{FillRule, PathData, Point, SubPath};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{AppearanceItem, Effect, FillLayer, Node, NodeId, NodeKind, hit};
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

/// [`paths`] with each compound path that paints: one path of all its subpaths. Its members paint
/// nothing of their own.
fn painted_paths(d: &Document) -> Vec<(PathData, bool, bool)> {
    let mut out = paths(d);
    d.walk(|n| {
        if let NodeKind::Compound { children, .. } = &n.kind
            && (paints(n, true) || paints(n, false))
        {
            let subpaths = children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.iter().cloned()).collect();
            out.push((PathData::new(subpaths), paints(n, true), paints(n, false)));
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
        // Without a background the image would hold nothing, and the command is refused.
        run(&mut s, "object.rasterize", json!({"ids": [id.0], "ppi": 72, "background": "white"}));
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

/// A closed square and, as another subpath, an open corner.
const MIXED: &str = "M10 10 L40 10 L40 40 L10 40 Z M60 10 L90 10 L90 40";
/// Inside the square of [`MIXED`], and inside the area a fill of its open corner paints.
const IN_SQUARE: Point = Point::new(25.0, 25.0);
const IN_CORNER: Point = Point::new(85.0, 20.0);

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn offset(by: f64) -> Effect {
    Effect { id: "path.offsetPath".into(), params: json!({"offset": by}), visible: true }
}

fn own_effect(s: &mut Session, id: NodeId, e: Effect) {
    s.edit("t", |d, _| {
        d.node_mut(id).unwrap().appearance.effects.push(e);
        Ok(())
    })
    .unwrap();
}

/// Run command `id` on objects `ids`, selected.
fn on(s: &mut Session, id: &str, ids: &[NodeId], p: Value) -> Value {
    run(s, "select.set", json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}));
    run(s, id, p)
}

/// The Shape Builder takes a filled open path as a line, as it is drawn.
#[test]
fn the_shape_builder_takes_an_open_path_without_its_fill_as_a_line() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    let found = |s: &mut Session| {
        let r = run(s, "shapeBuilder.regions", json!({"ids": [id.0]}));
        ["regions", "lines"].map(|k| r[k].as_array().unwrap().len())
    };
    assert_eq!(found(&mut s), [1, 0]);
    set(&mut s, true);
    assert_eq!(found(&mut s), [0, 1]);
    // The two parts of a rectangle that the line crosses join.
    let rect = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 40, "width": 100, "height": 20}))["id"].as_u64().unwrap();
    let r = run(&mut s, "shapeBuilder.merge", json!({"ids": [id.0, rect], "points": [[10, 50], [95, 50]]}));
    let NodeKind::Path { path, .. } = &doc(&s).node(NodeId(r["merged"].as_u64().unwrap())).unwrap().kind else { panic!("a path") };
    let area = craft_pathops::area(path, FillRule::NonZero);
    assert!((area - 2000.0).abs() < 1.0, "the rectangle: {area}");
}

/// The Eraser cuts an open path as a line. The pieces stay open and keep the fill in the document.
#[test]
fn the_eraser_cuts_an_open_path_without_its_fill_as_a_line() {
    let mut s = session();
    filled(&mut s, BENT);
    set(&mut s, true);
    run(&mut s, "select.none", json!({}));
    run(&mut s, "path.eraseRegion", json!({"points": [[50, 0], [50, 90]], "size": 4}));
    let found = paths(doc(&s));
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found.iter().all(|(p, fill, _)| *fill && p.subpaths.iter().all(|sp| !sp.closed)), "{found:?}");
    assert!(!shows(&picture(&s), INSIDE));
    set(&mut s, false);
    assert!(shows(&picture(&s), INSIDE), "the longer piece fills its own area again");
}

/// The Eraser takes area from the closed subpaths of a path and cuts its open ones, which stay in it.
#[test]
fn the_eraser_cuts_the_open_subpaths_of_a_mixed_path_as_lines() {
    let mut s = session();
    filled(&mut s, MIXED);
    set(&mut s, true);
    run(&mut s, "select.none", json!({}));
    run(&mut s, "path.eraseRegion", json!({"points": [[0, 25], [100, 25]], "size": 4}));
    let found = paths(doc(&s));
    let [(path, true, _)] = &found[..] else { panic!("{found:?}") };
    let (closed, open): (Vec<_>, Vec<_>) = path.subpaths.iter().cloned().partition(|sp| sp.closed);
    assert_eq!((closed.len(), open.len()), (2, 2), "{path:?}");
    // 30 pt wide, less a 4 pt band across it.
    let area = craft_pathops::area(&PathData::new(closed), FillRule::NonZero);
    assert!((area - 780.0).abs() < 1.0, "{area}");
}

/// Beside an open subpath, the Eraser cuts the stroke of a closed subpath that encloses no area as a line, as
/// it does with the setting off. A closed subpath with an area stays closed.
#[test]
fn the_eraser_cuts_a_stroked_closed_subpath_without_area_as_a_line() {
    for (what, d, closed) in [
        ("a flat subpath", "M10 10 L90 10 Z M10 80 L90 80", 0),
        ("a flat subpath and a square", "M10 10 L90 10 Z M20 30 L40 30 L40 50 L20 50 Z M10 80 L90 80", 1),
    ] {
        for setting in [false, true] {
            let mut s = session();
            let id = filled(&mut s, d);
            stroked(&mut s, id);
            set(&mut s, setting);
            run(&mut s, "select.none", json!({}));
            run(&mut s, "path.eraseRegion", json!({"rect": [45, 5, 10, 10]}));
            let found = paths(doc(&s));
            let [(path, true, true)] = &found[..] else { panic!("{what}, setting {setting}: {found:?}") };
            let crosses = |sp: &SubPath| {
                (0..sp.segment_count()).any(|i| {
                    let c = sp.segment(i);
                    c.p0.y < 11.0 && c.p3.y < 11.0 && c.p0.x.min(c.p3.x) < 50.0 && c.p0.x.max(c.p3.x) > 50.0
                })
            };
            assert!(!path.subpaths.iter().any(crosses), "{what}, setting {setting}: {path:?}");
            let top: Vec<f64> = path.subpaths.iter().flat_map(|sp| sp.anchors.iter()).filter(|a| a.p.y < 11.0).map(|a| a.p.x).collect();
            let kept = [10.0, 45.0, 55.0, 90.0].iter().all(|end| top.iter().any(|x| (x - end).abs() < 0.5));
            assert!(kept, "both sides stay, {what}, setting {setting}: {path:?}");
            assert_eq!(path.subpaths.iter().filter(|sp| sp.closed).count(), closed, "{what}, setting {setting}: {path:?}");
        }
    }
}

/// The subpaths that lose nothing to the Eraser keep their places in a path of open and closed ones.
#[test]
fn the_eraser_keeps_the_order_of_the_subpaths_of_a_mixed_path() {
    let mut s = session();
    let id = filled(&mut s, "M10 10 L90 10 Z M10 80 L90 80 M20 30 L40 30 L40 50 L20 50 Z");
    stroked(&mut s, id);
    set(&mut s, true);
    let before = path_of(&s, id);
    run(&mut s, "select.none", json!({}));
    run(&mut s, "path.eraseRegion", json!({"rect": [80, 75, 20, 10]}));
    let found = paths(doc(&s));
    let [(path, true, true)] = &found[..] else { panic!("{found:?}") };
    let [flat, cut, square] = &path.subpaths[..] else { panic!("{path:?}") };
    assert_eq!((flat, square), (&before.subpaths[0], &before.subpaths[2]));
    assert!(!cut.closed && !cut.anchors.is_empty(), "{cut:?}");
    assert!(cut.anchors.iter().all(|a| a.p.x < 81.0), "{cut:?}");
}

/// Beside an open subpath, the Eraser leaves closed subpaths whose fills cancel each other whole, also with a
/// stroke: opening one of the two rectangles in the outer one would show the fill of the other.
#[test]
fn the_eraser_leaves_closed_subpaths_whose_fills_cancel() {
    let mut s = session();
    let tiles = "M10 10 L10 40 L50 40 L50 10 Z M50 10 L50 40 L90 40 L90 10 Z";
    let id = filled(&mut s, &format!("M10 10 L90 10 L90 40 L10 40 Z {tiles} M10 80 L90 80"));
    stroked(&mut s, id);
    set(&mut s, true);
    run(&mut s, "select.none", json!({}));
    let before = paths(doc(&s));
    run(&mut s, "path.eraseRegion", json!({"rect": [25, 5, 10, 10]}));
    assert_eq!(paths(doc(&s)), before);
}

/// The Eraser cuts the open members of a compound path as lines, not as one area.
#[test]
fn the_eraser_cuts_the_open_members_of_a_compound_path_as_lines() {
    let mut s = session();
    let bent = filled(&mut s, BENT);
    let corner = filled(&mut s, "M10 80 L10 95 L30 95");
    on(&mut s, "object.compoundPath.make", &[bent, corner], json!({}));
    set(&mut s, true);
    run(&mut s, "select.none", json!({}));
    run(&mut s, "path.eraseRegion", json!({"points": [[50, 0], [50, 70]], "size": 4}));
    let found = paths(doc(&s));
    assert!(found.iter().all(|(p, ..)| p.subpaths.iter().all(|sp| !sp.closed)), "{found:?}");
    assert_eq!(found.iter().map(|(p, ..)| p.subpaths.len()).sum::<usize>(), 3, "{found:?}");
}

/// The Eraser takes a ring and the hole in it as one shape when an open path is in the compound path too.
#[test]
fn the_eraser_leaves_nothing_of_a_ring_beside_an_open_path() {
    let mut s = session();
    let ids = ["M10 10 L50 10 L50 50 L10 50 Z", "M20 20 L20 40 L40 40 L40 20 Z", "M70 80 L90 80 L90 95"].map(|d| filled(&mut s, d));
    on(&mut s, "object.compoundPath.make", &ids, json!({}));
    set(&mut s, true);
    run(&mut s, "select.none", json!({}));
    run(&mut s, "path.eraseRegion", json!({"rect": [5, 5, 50, 50]}));
    let found = paths(doc(&s));
    assert_eq!(found.iter().map(|(p, ..)| p.subpaths.len()).sum::<usize>(), 1, "{found:?}");
    assert!(found.iter().all(|(p, ..)| p.subpaths.iter().all(|sp| !sp.closed)), "{found:?}");
}

/// Under the painted stroke of a group or compound path, the Eraser cuts a path of open and closed
/// subpaths as an outline, with the setting on or off: a marquee inside the square makes no hole for that
/// stroke to go around.
#[test]
fn the_eraser_makes_no_hole_in_a_mixed_path_under_a_stroke_around_it() {
    for (compound, setting) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut s = session();
        let id = filled(&mut s, MIXED);
        let around = if compound {
            let other = filled(&mut s, "M10 60 L30 60 L30 80 L10 80 Z");
            on(&mut s, "object.compoundPath.make", &[id, other], json!({}));
            doc(&s).parent_of(id).unwrap()
        } else {
            grouped(&mut s, &[id])
        };
        s.edit("t", |d, _| {
            let black = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 0.0)), 2.0);
            d.node_mut(around).unwrap().appearance.items.push(AppearanceItem::Stroke(black));
            Ok(())
        })
        .unwrap();
        set(&mut s, setting);
        run(&mut s, "select.none", json!({}));
        let before = paths(doc(&s));
        run(&mut s, "path.eraseRegion", json!({"rect": [20, 20, 10, 10]}));
        assert_eq!(paths(doc(&s)), before, "compound {compound}, setting {setting}");
    }
}

/// Live Paint colors its faces from closed paths, so an open path gives none with the setting on or off.
#[test]
fn live_paint_takes_no_color_from_an_open_path() {
    for setting in [false, true] {
        let mut s = session();
        let rect = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 80}))["id"].as_u64().unwrap();
        run(&mut s, "paint.setFill", json!({"color": "#0000ff", "ids": [rect]}));
        let bent = filled(&mut s, BENT);
        set(&mut s, setting);
        let group = on(&mut s, "livePaint.make", &[NodeId(rect), bent], json!({}))["id"].as_u64().unwrap();
        let blue = |s: &Session| picture(s).pixel(INSIDE.x as u32, INSIDE.y as u32)[2] > 200;
        assert!(blue(&s), "made, setting {setting}");
        on(&mut s, "livePaint.expand", &[NodeId(group)], json!({}));
        assert!(blue(&s), "expanded, setting {setting}");
    }
}

/// Pathfinder works with the area an open path encloses, with the setting on too.
#[test]
fn pathfinder_unites_the_area_of_an_open_path() {
    let mut s = session();
    let bent = filled(&mut s, BENT);
    let rect = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 15, "width": 30, "height": 10}))["id"].as_u64().unwrap();
    set(&mut s, true);
    on(&mut s, "object.pathfinder.unite", &[bent, NodeId(rect)], json!({}));
    let found = paths(doc(&s));
    assert!(!found.is_empty() && found.iter().all(|(p, ..)| p.is_closed()), "{found:?}");
    let area: f64 = found.iter().map(|(p, ..)| craft_pathops::area(p, FillRule::NonZero)).sum();
    assert!(area > 1500.0, "the triangle and more: {area}");
}

/// Expand leaves the gradient of an open path that does not draw as it is, with no undo step.
#[test]
fn expand_leaves_a_gradient_that_is_not_drawn() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": {"kind": "linear"}}));
    set(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    let (before, steps) = (doc(&s).node(id).unwrap().clone(), undo_steps(&s));
    assert!(s.execute("object.expand", &json!({})).is_err(), "nothing to expand");
    assert_eq!((doc(&s).node(id).unwrap(), undo_steps(&s)), (&before, steps));
}

/// Expand makes art of a gradient where it is drawn, in the closed subpaths. The open ones stay a path
/// with the gradient, which shows again when the setting goes off.
#[test]
fn expand_keeps_the_open_subpaths_of_a_gradient_path() {
    let mut s = session();
    let id = filled(&mut s, MIXED);
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": {"kind": "linear"}}));
    set(&mut s, true);
    on(&mut s, "object.expand", &[id], json!({}));
    let r = picture(&s);
    assert_eq!([IN_SQUARE, IN_CORNER].map(|p| shows(&r, p)), [true, false]);
    let open: Vec<_> = paths(doc(&s)).into_iter().filter(|(p, ..)| p.subpaths.iter().any(|sp| !sp.closed)).collect();
    assert!(matches!(&open[..], [(p, true, false)] if p.subpaths.len() == 1), "{open:?}");
    set(&mut s, false);
    let r = picture(&s);
    assert_eq!([IN_SQUARE, IN_CORNER].map(|p| shows(&r, p)), [true, true]);
}

/// The fill that stays on the open subpaths keeps the move that a Transform effect with Random on gave
/// it, though the path that has it gets an id of its own.
#[test]
fn expand_keeps_where_random_put_the_fill_of_the_open_subpaths() {
    use vectorcraft_render::effects::{GeomContext, apply_geometry_with};
    let mut s = session();
    let id = filled(&mut s, MIXED);
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": {"kind": "linear"}}));
    let random = transform(json!({"moveH": 400, "moveV": 400, "random": true}));
    fill_effect(&mut s, id, random.clone());
    let corner = PathData::new(path_of(&s, id).subpaths.into_iter().filter(|sp| !sp.closed).collect());
    set(&mut s, true);
    on(&mut s, "object.expand", &[id], json!({"object": false, "stroke": false}));
    let mut open = vec![];
    doc(&s).walk(|n| {
        if let NodeKind::Path { path, .. } = &n.kind
            && path.subpaths.iter().any(|sp| !sp.closed)
        {
            open.push((n.id, path.clone(), n.appearance.items[0].effects().to_vec()));
        }
    });
    let [(copy, path, effects)] = &open[..] else { panic!("{open:?}") };
    let placed = |path: &PathData, effects: &[Effect], seed: NodeId| {
        let ctx = GeomContext { seed: seed.0, ..Default::default() };
        apply_geometry_with(effects, path, path.bounds().unwrap(), &ctx).bounds().unwrap().origin()
    };
    let want = placed(&corner, std::slice::from_ref(&random), id);
    assert!((placed(&corner, &[random], *copy) - want).hypot() > 1.0, "the id of the copy moves it elsewhere");
    let got = placed(path, effects, *copy);
    assert!((got - want).hypot() < 1e-6, "{got:?}, not {want:?}");
}

/// The fill that stays on the open subpaths is where the effects of the whole path put it, though the
/// path that has it holds none of the closed ones.
#[test]
fn expand_keeps_where_effects_put_the_fill_of_the_open_subpaths() {
    let turn = || transform(json!({"rotate": 180}));
    // The effects of the path, and those of its fill. Close Path closes the open corner.
    let cases = [
        (vec![], vec![turn()]),
        (vec![turn()], vec![]),
        (vec![effect("addon.path.close", json!({})), turn()], vec![]),
        (vec![], vec![transform(json!({"rotate": 180, "strokes": true}))]),
    ];
    for (own, row) in cases {
        let what = format!("{own:?}, fill {row:?}");
        let mut s = session();
        let id = filled(&mut s, MIXED);
        run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": {"kind": "linear"}}));
        own.into_iter().for_each(|e| own_effect(&mut s, id, e));
        row.into_iter().for_each(|e| fill_effect(&mut s, id, e));
        set(&mut s, true);
        on(&mut s, "object.expand", &[id], json!({"object": false, "stroke": false}));
        let probes = |s: &Session| [TURNED_SQUARE, TURNED_CORNER].map(|p| shows(&picture(s), p));
        assert_eq!(probes(&s), [true, false], "{what}");
        set(&mut s, false);
        assert_eq!(probes(&s), [true, true], "{what}: the setting is off");
    }
}

/// A live-effect plug-in that fails on the open subpaths alone does not stop Expand: the fill that stays
/// on them keeps the effect.
#[test]
fn expand_keeps_a_plug_in_that_fails_on_the_open_subpaths() {
    use vectorcraft_plugins::{registry, wat as tpl};
    let plugin = "test.engine.openfill.refuses";
    // Only the open subpaths alone end with an open one: the square is the last of the path.
    let module = tpl::when_given(&tpl::manifest(plugin, "effect", "{}"), tpl::Given::Input, r#""closed":false}]"#, r#"{"objects":"none"}"#);
    registry::install_bytes(&wat::parse_str(module).unwrap()).unwrap();
    let mut s = session();
    let id = filled(&mut s, "M60 10 L90 10 L90 40 M10 10 L40 10 L40 40 L10 40 Z");
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": {"kind": "linear"}}));
    let live = format!("plugin.{plugin}");
    fill_effect(&mut s, id, effect(&live, json!({})));
    set(&mut s, true);
    on(&mut s, "object.expand", &[id], json!({"object": false, "stroke": false}));
    let drawn = [IN_SQUARE, IN_CORNER].map(|p| shows(&picture(&s), p));
    registry::remove(plugin);
    let mut open = vec![];
    doc(&s).walk(|n| {
        if n.path_data().is_some_and(|path| path.subpaths.iter().any(|sp| !sp.closed)) {
            let effects = n.appearance.items.iter().flat_map(|i| i.effects());
            open.push(effects.map(|e| e.id.clone()).collect::<Vec<_>>());
        }
    });
    assert_eq!((open, drawn), (vec![vec![live]], [true, false]));
}

/// A live-effect plug-in on the fill that stays on the open subpaths is told which fill of the whole path
/// it is on, as when it is drawn.
#[test]
fn expand_tells_a_plug_in_which_fill_of_the_open_subpaths_it_is_on() {
    use vectorcraft_plugins::{registry, wat as tpl};
    let plugin = "test.engine.openfill.second";
    // Gives an open corner below the path when it is on the second fill, and leaves the path otherwise.
    // It gives the same for the closed subpaths and for the open ones.
    let below = PathData::from_bezpath(&vectorcraft_svg::parse_svg_path("M10 60 L40 60 L40 90").unwrap());
    let output = json!({"objects": [{"path": below}]}).to_string();
    let module = tpl::when_given(&tpl::manifest(plugin, "effect", "{}"), tpl::Given::Params, r#""item":{"fill":1}"#, &output);
    registry::install_bytes(&wat::parse_str(module).unwrap()).unwrap();
    let mut s = session();
    let id = filled(&mut s, MIXED);
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": {"kind": "linear"}}));
    fill_effect(&mut s, id, effect(&format!("plugin.{plugin}"), json!({})));
    s.edit("t", |d, _| {
        // The first fill is too faint to show.
        let faint = FillLayer { opacity: 0.01, ..FillLayer::new(Paint::solid(Color::BLACK)) };
        d.node_mut(id).unwrap().appearance.items.insert(0, AppearanceItem::Fill(faint));
        Ok(())
    })
    .unwrap();
    set(&mut s, true);
    on(&mut s, "object.expand", &[id], json!({"object": false, "stroke": false}));
    // A fill that the plug-in takes for the first one stays in the square or in the corner.
    let probes = |s: &Session| [Point::new(35.0, 65.0), IN_SQUARE, IN_CORNER].map(|p| shows(&picture(s), p));
    let hidden = probes(&s);
    set(&mut s, false);
    let shown = probes(&s);
    registry::remove(plugin);
    assert_eq!((hidden, shown), ([true, false, false], [true, false, false]));
}

/// A blend expands into the steps it draws: the closed ones have the closed key's color, with none of
/// the hidden fill of the open key mixed in. The open paths keep fills.
#[test]
fn a_blend_expands_into_the_colors_it_draws() {
    for command in ["object.blend.expand", "object.expand"] {
        let mut s = session();
        let bent = filled(&mut s, "M10 10 L18 10 L18 18");
        let closed = filled(&mut s, "M80 10 L88 10 L88 18 Z");
        run(&mut s, "paint.setFill", json!({"color": "#0000ff", "ids": [closed.0]}));
        let blend = run(&mut s, "object.blend.make", json!({"ids": [bent.0, closed.0], "steps": 3}))["id"].as_u64().unwrap();
        set(&mut s, true);
        on(&mut s, command, &[NodeId(blend)], json!({}));
        let (mut made, mut unfilled) = (vec![], 0);
        doc(&s).walk(|n| {
            if let NodeKind::Path { path, .. } = &n.kind {
                if path.is_closed() {
                    let Paint::Solid { color, .. } = n.appearance.fill_paint() else { panic!("a solid fill") };
                    made.push(color.to_hex());
                } else if !paints(n, true) {
                    unfilled += 1;
                }
            }
        });
        assert!(made.len() > 1 && made.iter().all(|p| p == "#0000ff"), "{command}: {made:?}");
        assert_eq!(unfilled, 0, "{command}: an open path lost its fill");
    }
}

/// Expand Appearance leaves an open path whose effects make nothing that is drawn as it is.
#[test]
fn expand_appearance_leaves_an_open_path_that_draws_nothing() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    own_effect(&mut s, id, offset(5.0));
    set(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    let (before, steps) = (doc(&s).node(id).unwrap().clone(), undo_steps(&s));
    s.execute("effect.expandAppearance", &json!({})).ok();
    assert_eq!((doc(&s).node(id).unwrap(), undo_steps(&s)), (&before, steps));
    // In a group with art that expands too.
    let rect = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 80, "width": 10, "height": 10}))["id"].as_u64().unwrap();
    own_effect(&mut s, NodeId(rect), offset(2.0));
    let group = on(&mut s, "object.group", &[id, NodeId(rect)], json!({}))["id"].as_u64().unwrap();
    on(&mut s, "effect.expandAppearance", &[NodeId(group)], json!({}));
    assert_eq!(doc(&s).node(id).map(|n| (&n.kind, &n.appearance)), Some((&before.kind, &before.appearance)));
}

/// Expand Appearance and Expand keep the hidden fills of paths that stay open: they show again with
/// the setting off, as they did before.
#[test]
fn what_stays_open_shows_its_fills_again_when_the_setting_goes_off() {
    let shift = |by: f64| Effect { id: "distort.transform".into(), params: json!({"moveH": by}), visible: true };
    let red = || AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
    // What each makes, and a point in the area that a hidden fill paints.
    type Case = (&'static str, fn(&mut Session, Effect, AppearanceItem) -> NodeId, Point);
    let cases: [Case; _] = [
        (
            "a path with Crop Marks around it",
            |s, _, _| {
                let id = filled(s, BENT);
                stroked(s, id);
                own_effect(s, id, Effect { id: "cropMarks".into(), params: json!({}), visible: true });
                id
            },
            INSIDE,
        ),
        (
            "a path with a color adjustment and a second fill with its own Offset Path",
            |s, _, red| {
                let id = filled(s, BENT);
                stroked(s, id);
                own_effect(s, id, Effect { id: "adjust.brightnessContrast".into(), params: json!({"brightness": 10}), visible: true });
                s.edit("t", |d, _| {
                    let mut second = red;
                    second.effects_mut().push(offset(3.0));
                    d.node_mut(id).unwrap().appearance.items.insert(1, second);
                    Ok(())
                })
                .unwrap();
                id
            },
            INSIDE,
        ),
        (
            "the copy that a Transform effect makes of a path that draws nothing",
            |s, _, _| {
                let id = filled(s, "M10 10 L40 10 L40 40");
                own_effect(s, id, offset(1.0));
                let group = NodeId(on(s, "object.group", &[id], json!({}))["id"].as_u64().unwrap());
                own_effect(s, group, Effect { id: "distort.transform".into(), params: json!({"moveV": 50, "copies": 1}), visible: true });
                group
            },
            // In the band that Offset Path makes of the right edge of the path.
            Point::new(40.0, 75.0),
        ),
        (
            "a stroked path of open and closed subpaths",
            |s, shift, _| {
                let id = filled(s, MIXED);
                stroked(s, id);
                own_effect(s, id, shift);
                id
            },
            IN_CORNER,
        ),
        (
            "the fill of a group",
            |s, _, red| {
                let id = filled(s, BENT);
                run(s, "paint.setFill", json!({"none": true, "ids": [id.0]}));
                stroked(s, id);
                let group = NodeId(on(s, "object.group", &[id], json!({}))["id"].as_u64().unwrap());
                s.edit("t", |d, _| {
                    d.node_mut(group).unwrap().appearance.items.push(red);
                    Ok(())
                })
                .unwrap();
                group
            },
            INSIDE,
        ),
        (
            "a second fill with its own Offset Path",
            |s, _, _| {
                let id = filled(s, BENT);
                stroked(s, id);
                s.edit("t", |d, _| {
                    let mut second = FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
                    second.effects.push(offset(3.0));
                    d.node_mut(id).unwrap().appearance.items.insert(1, AppearanceItem::Fill(second));
                    Ok(())
                })
                .unwrap();
                id
            },
            INSIDE,
        ),
        (
            "a path with an Offset Path that moves nothing",
            |s, _, _| {
                let id = filled(s, BENT);
                stroked(s, id);
                own_effect(s, id, offset(0.0));
                id
            },
            INSIDE,
        ),
        (
            "a path with an Offset Path that moves nothing, stored as text",
            |s, _, _| {
                let id = filled(s, BENT);
                stroked(s, id);
                own_effect(s, id, Effect { params: json!({"offset": "0 pt"}), ..offset(0.0) });
                id
            },
            INSIDE,
        ),
        (
            "the steps of a blend",
            |s, shift, _| {
                let ids = ["M10 10 L40 10 L40 40", "M10 60 L40 60 L40 90"].map(|d| filled(s, d));
                let blend = run(s, "object.blend.make", json!({"ids": [ids[0].0, ids[1].0], "steps": 1}))["id"].as_u64().unwrap();
                own_effect(s, NodeId(blend), shift);
                NodeId(blend)
            },
            // The step runs from (10, 35) to (40, 35) and (40, 65), and the keys do not reach it.
            Point::new(38.0, 50.0),
        ),
        (
            "an instance beside one that Offset Path closes",
            |s, shift, _| {
                let art = filled(s, "M10 10 L40 10 L40 40");
                let first = run(s, "symbol.new", json!({"name": "Mark", "ids": [art.0]}))["id"].as_u64().unwrap();
                own_effect(s, NodeId(first), shift);
                let second = run(s, "symbol.place", json!({"name": "Mark", "x": 75, "y": 75}))["id"].as_u64().unwrap();
                own_effect(s, NodeId(second), offset(2.0));
                NodeId(on(s, "object.group", &[NodeId(first), NodeId(second)], json!({}))["id"].as_u64().unwrap())
            },
            Point::new(35.0, 20.0),
        ),
    ];
    for (what, make, at) in cases {
        let mut s = session();
        let id = make(&mut s, shift(1.0), red());
        assert!(shows(&picture(&s), at), "{what}: before");
        set(&mut s, true);
        assert!(!shows(&picture(&s), at), "{what}: the setting is on");
        on(&mut s, "effect.expandAppearance", &[id], json!({}));
        assert!(!shows(&picture(&s), at), "{what}: expanded");
        let added: Vec<_> = doc(&s).symbols.iter().map(|s| s.name.as_str()).filter(|name| *name != "Mark").collect();
        assert_eq!(added, [""; 0], "{what}: the symbols are the document's own");
        set(&mut s, false);
        assert!(shows(&picture(&s), at), "{what}: the setting is off again");
    }
}

/// The art that Expand makes of a gradient and the path of the open subpaths beside it share the
/// object's opacity.
#[test]
fn expand_keeps_the_opacity_of_the_open_subpaths_of_a_gradient_path() {
    let mut s = session();
    let id = filled(&mut s, MIXED);
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": {"kind": "linear"}}));
    run(&mut s, "transparency.set", json!({"ids": [id.0], "opacity": 40}));
    set(&mut s, true);
    on(&mut s, "object.expand", &[id], json!({}));
    set(&mut s, false);
    let r = picture(&s);
    for p in [IN_SQUARE, IN_CORNER] {
        let alpha = r.pixel(p.x as u32, p.y as u32)[3];
        assert!((95..=110).contains(&alpha), "{p:?}: {alpha}");
    }
}

/// A blend that counts its steps by color has fewer of them while its keys draw no fill. Its keys keep
/// their own fills when it expands, and its steps fills between those.
#[test]
fn a_smooth_color_blend_of_open_paths_keeps_its_fills() {
    let mut s = session();
    let keys = ["M10 10 L18 10 L18 18", "M80 10 L88 10 L88 18"].map(|d| filled(&mut s, d));
    run(&mut s, "paint.setFill", json!({"color": "#0000ff", "ids": [keys[1].0]}));
    let blend = run(&mut s, "object.blend.make", json!({"ids": [keys[0].0, keys[1].0], "spacing": "smooth"}))["id"].as_u64().unwrap();
    set(&mut s, true);
    on(&mut s, "object.blend.expand", &[NodeId(blend)], json!({}));
    let fills: Vec<_> = keys.iter().map(|id| doc(&s).node(*id).unwrap().appearance.fill_paint()).collect();
    let hex = |p: &Paint| if let Paint::Solid { color, .. } = p { color.to_hex() } else { "none".into() };
    assert_eq!(fills.iter().map(hex).collect::<Vec<_>>(), ["#ff0000", "#0000ff"]);
    let found = paths(doc(&s));
    assert!(found.len() > 2 && found.iter().all(|(_, fill, _)| *fill), "{found:?}");
}

/// The strokes of the steps are those that are drawn, as wide as in a blend of paths with no fills.
#[test]
fn a_smooth_color_blend_of_open_paths_keeps_the_strokes_it_draws() {
    let widths = |fills: bool| {
        let mut s = session();
        let keys = [("M10 10 L18 10 L18 18", "#ff0000", 1.0), ("M80 10 L88 10 L88 18", "#0000ff", 10.0)].map(|(d, color, width)| {
            let id = filled(&mut s, d);
            run(&mut s, "paint.setFill", if fills { json!({"color": color, "ids": [id.0]}) } else { json!({"none": true, "ids": [id.0]}) });
            stroked(&mut s, id);
            on(&mut s, "stroke.set", &[id], json!({"weight": width}));
            id
        });
        let blend = run(&mut s, "object.blend.make", json!({"ids": [keys[0].0, keys[1].0], "spacing": "smooth"}))["id"].as_u64().unwrap();
        set(&mut s, true);
        on(&mut s, "object.blend.expand", &[NodeId(blend)], json!({}));
        let mut out = vec![];
        doc(&s).walk(|n| {
            if matches!(n.kind, NodeKind::Path { .. }) {
                out.extend(n.appearance.items.iter().filter_map(|i| if let AppearanceItem::Stroke(st) = i { Some(st.width) } else { None }));
            }
        });
        out
    };
    let (drawn, plain) = (widths(true), widths(false));
    assert!(drawn.len() > 2 && drawn.len() == plain.len(), "{} and {}", drawn.len(), plain.len());
    assert!(drawn.iter().zip(&plain).all(|(a, b)| (a - b).abs() < 1e-6), "{drawn:?} {plain:?}");
}

/// After Expand, the open subpaths of a path with two fills show the upper one when the setting goes
/// off, as they did before.
#[test]
fn expand_keeps_the_order_of_the_fills_of_open_subpaths() {
    let mut s = session();
    let id = filled(&mut s, MIXED);
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": {"kind": "linear"}}));
    s.edit("t", |d, _| {
        let red = FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        d.node_mut(id).unwrap().appearance.insert_item(0, AppearanceItem::Fill(red));
        Ok(())
    })
    .unwrap();
    let corner = |s: &Session| picture(s).pixel(IN_CORNER.x as u32, IN_CORNER.y as u32);
    let before = corner(&s);
    assert!(before[0].abs_diff(before[1]) < 10, "the gradient is on top: {before:?}");
    set(&mut s, true);
    on(&mut s, "object.expand", &[id], json!({}));
    assert_eq!(corner(&s)[3], 0);
    set(&mut s, false);
    let after = corner(&s);
    assert!(before.iter().zip(after).all(|(b, a)| b.abs_diff(a) < 10), "{before:?} {after:?}");
}

/// A clipping path that has a closed subpath keeps its fill whole; one of open subpaths does not.
#[test]
fn a_clipping_path_with_a_closed_subpath_keeps_its_fill() {
    for (d, hidden) in [(MIXED, false), (BENT, true)] {
        let mut s = session();
        let rect = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100}))["id"].as_u64().unwrap();
        let clip = filled(&mut s, d);
        set(&mut s, true);
        assert!(doc(&s).hides_open_fill_of(clip), "{d}: before it clips");
        on(&mut s, "object.clippingMask.make", &[NodeId(rect), clip], json!({}));
        assert_eq!(doc(&s).hides_open_fill_of(clip), hidden, "{d}");
    }
}

/// The fill of a group stays on the closed member that a Transform effect turns with an open one: the
/// effect measures both.
#[test]
fn the_fill_of_a_group_follows_the_members_an_effect_turns() {
    let mut s = session();
    let ids = ["M10 10 L30 10 L30 30 L10 30 Z", "M60 10 L90 10 L90 30"].map(|d| filled(&mut s, d));
    run(&mut s, "paint.setFill", json!({"none": true, "ids": [ids[0].0, ids[1].0]}));
    // Offset Path closes a third path, so that the fill goes by the subpaths before the effects.
    let third = filled(&mut s, "M10 80 L30 80 L30 95");
    run(&mut s, "paint.setFill", json!({"none": true, "ids": [third.0]}));
    own_effect(&mut s, third, offset(2.0));
    let inner = NodeId(on(&mut s, "object.group", &ids, json!({}))["id"].as_u64().unwrap());
    own_effect(&mut s, inner, Effect { id: "distort.transform".into(), params: json!({"rotate": 180}), visible: true });
    let group = NodeId(on(&mut s, "object.group", &[inner, third], json!({}))["id"].as_u64().unwrap());
    own_effect(&mut s, group, Effect { id: "distort.transform".into(), params: json!({"moveH": 1}), visible: true });
    s.edit("t", |d, _| {
        d.node_mut(group).unwrap().appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))));
        Ok(())
    })
    .unwrap();
    set(&mut s, true);
    // Turned about the middle of both, the square is at the right end. The band around the third path
    // is not filled.
    let r = picture(&s);
    assert_eq!([(80.0, 20.0), (20.0, 20.0), (31.0, 88.0)].map(|(x, y)| shows(&r, Point::new(x, y))), [true, false, false]);
}

/// An effect that closes an open path under Expand Appearance fills none of what it makes.
#[test]
fn expand_appearance_makes_no_fill_that_is_not_drawn() {
    // Beside the right edge of the path, in the band that Offset Path makes of it.
    for (d, band) in [(BENT, Point::new(78.0, 45.0)), (MIXED, Point::new(88.0, 25.0))] {
        let mut s = session();
        let id = filled(&mut s, d);
        stroked(&mut s, id);
        own_effect(&mut s, id, offset(5.0));
        assert!(shows(&picture(&s), band), "{d}: the setting is off");
        set(&mut s, true);
        assert!(!shows(&picture(&s), band), "{d}: as drawn");
        on(&mut s, "effect.expandAppearance", &[id], json!({}));
        assert!(!shows(&picture(&s), band), "{d}: expanded");
        assert!(painted_paths(doc(&s)).iter().any(|(.., stroke)| *stroke), "{d}: the stroke is there");
    }
}

/// Nor does the effect of a group that closes the paths in it.
#[test]
fn expand_appearance_of_a_group_makes_no_fill_that_is_not_drawn() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    stroked(&mut s, id);
    let group = NodeId(on(&mut s, "object.group", &[id], json!({}))["id"].as_u64().unwrap());
    own_effect(&mut s, group, offset(5.0));
    // Beside the right edge of the path, in the band that Offset Path makes of it.
    let band = Point::new(78.0, 45.0);
    assert!(shows(&picture(&s), band), "the setting is off");
    set(&mut s, true);
    assert!(!shows(&picture(&s), band), "as drawn");
    on(&mut s, "effect.expandAppearance", &[group], json!({}));
    assert!(!shows(&picture(&s), band), "expanded");
}

/// An open path that stays open under Expand Appearance keeps its fill.
#[test]
fn expand_appearance_keeps_the_fill_of_a_path_that_stays_open() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    own_effect(&mut s, id, Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
    set(&mut s, true);
    on(&mut s, "effect.expandAppearance", &[id], json!({}));
    let found = paths(doc(&s));
    assert!(matches!(&found[..], [(p, true, false)] if !p.subpaths[0].closed), "{found:?}");
    assert!(!shows(&picture(&s), INSIDE));
    set(&mut s, false);
    assert!(shows(&picture(&s), INSIDE));
}

fn effect(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// Give the lowest fill of `id` the effect `e`.
fn fill_effect(s: &mut Session, id: NodeId, e: Effect) {
    s.edit("t", |d, _| {
        let fill = d.node_mut(id).unwrap().appearance.items.iter_mut().find(|i| i.is_fill()).unwrap();
        fill.effects_mut().push(e);
        Ok(())
    })
    .unwrap();
}

fn grouped(s: &mut Session, ids: &[NodeId]) -> NodeId {
    NodeId(on(s, "object.group", ids, json!({}))["id"].as_u64().unwrap())
}

/// The images placed in the document.
fn images(s: &Session) -> usize {
    let mut count = 0;
    doc(s).walk(|n| count += usize::from(matches!(n.kind, NodeKind::Image(_))));
    count
}

/// Art that a hidden fill alone would paint, with effects that Expand Appearance bakes or makes images
/// of. Each gives the object to expand.
type Hidden = (&'static str, fn(&mut Session) -> NodeId);
const HIDDEN: &[Hidden] = &[
    ("a blurred path", |s| {
        let id = filled(s, BENT);
        own_effect(s, id, effect("blur.gaussian", json!({"radius": 3})));
        id
    }),
    ("a path with a shadow", |s| {
        let id = filled(s, BENT);
        own_effect(s, id, effect("stylize.dropShadow", json!({})));
        id
    }),
    ("a path whose fill is blurred", |s| {
        let id = filled(s, BENT);
        fill_effect(s, id, effect("blur.gaussian", json!({"radius": 3})));
        id
    }),
    ("a blurred path in a group", |s| {
        let id = filled(s, BENT);
        own_effect(s, id, effect("blur.gaussian", json!({"radius": 3})));
        grouped(s, &[id])
    }),
    ("a blurred group", |s| {
        let ids = [BENT, "M10 60 L30 60 L30 90"].map(|d| filled(s, d));
        let group = grouped(s, &ids);
        own_effect(s, group, effect("blur.gaussian", json!({"radius": 3})));
        group
    }),
    ("a group with Offset Path", |s| {
        let id = filled(s, BENT);
        let group = grouped(s, &[id]);
        own_effect(s, group, offset(4.0));
        group
    }),
    ("a blurred symbol instance", |s| {
        let id = filled(s, BENT);
        let id = NodeId(run(s, "symbol.new", json!({"name": "Mark", "ids": [id.0]}))["id"].as_u64().unwrap());
        own_effect(s, id, effect("blur.gaussian", json!({"radius": 3})));
        id
    }),
    ("a blurred group with a fill around a symbol instance", |s| {
        let id = filled(s, BENT);
        let id = NodeId(run(s, "symbol.new", json!({"name": "Mark", "ids": [id.0]}))["id"].as_u64().unwrap());
        let group = grouped(s, &[id]);
        s.edit("t", |d, _| {
            let red = FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
            d.node_mut(group).unwrap().appearance.items.push(AppearanceItem::Fill(red));
            Ok(())
        })
        .unwrap();
        own_effect(s, group, effect("blur.gaussian", json!({"radius": 3})));
        group
    }),
    ("a blurred blend", |s| {
        let keys = ["M10 10 L40 10 L40 40", "M10 60 L40 60 L40 90"].map(|d| filled(s, d));
        let id = NodeId(run(s, "object.blend.make", json!({"ids": [keys[0].0, keys[1].0], "steps": 1}))["id"].as_u64().unwrap());
        own_effect(s, id, effect("blur.gaussian", json!({"radius": 3})));
        id
    }),
];

/// Expand Appearance leaves art that draws nothing as it is: an image of it would take its hidden fill
/// away.
#[test]
fn expand_appearance_makes_no_image_of_a_hidden_fill() {
    for (what, make) in HIDDEN {
        let mut s = session();
        let id = make(&mut s);
        let shown = shows(&picture(&s), INSIDE) || shows(&picture(&s), Point::new(35.0, 20.0));
        assert!(shown, "{what}: the setting is off");
        set(&mut s, true);
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        let (before, steps) = (doc(&s).layers.clone(), undo_steps(&s));
        assert!(s.execute("effect.expandAppearance", &json!({})).is_err(), "{what}: nothing to expand");
        // Object › Expand… breaks the link of an instance without effects of its own and expands the blend.
        let live = what.contains("around a symbol") || what.contains("blend");
        assert_eq!(crate::cmd::expand::has_expandable(&s), live, "{what}: Object › Expand…");
        assert_eq!((undo_steps(&s), doc(&s).images.len()), (steps, 0), "{what}");
        assert!(doc(&s).layers == before, "{what}: the art is as it was");
    }
}

/// With the setting off, the same art expands: its effects go, and the closed or blurred shapes show.
#[test]
fn the_same_art_expands_with_the_setting_off() {
    for (what, make) in HIDDEN {
        let expanded = |toggle: bool| {
            let mut s = session();
            let id = make(&mut s);
            if toggle {
                set(&mut s, true);
                set(&mut s, false);
            }
            on(&mut s, "effect.expandAppearance", &[id], json!({}));
            s
        };
        let s = expanded(false);
        assert_eq!(images(&s), usize::from(*what != "a group with Offset Path"), "{what}: the images");
        doc(&s).walk(|n| assert!(n.appearance.effects.is_empty(), "{what}: {:?}", n.appearance.effects));
        assert!(doc(&s).layers == doc(&expanded(true)).layers, "{what}: the setting was on before");
    }
}

/// In a group with art that does expand, the path that draws nothing is still there.
#[test]
fn expand_appearance_of_a_group_keeps_a_member_that_draws_nothing() {
    let square = "M10 60 L30 60 L30 80 L10 80 Z";
    // An effect of the path, one of the group, and whether the square shows: dashes leave its middle
    // unpainted.
    let cases = [
        (Some(effect("blur.gaussian", json!({"radius": 3}))), None, true),
        (Some(effect("blur.gaussian", json!({"radius": 3}))), Some(offset(2.0)), true),
        (None, Some(offset(2.0)), true),
        (None, Some(effect("addon.path.dashes", json!({"dash1": 8, "gap1": 4}))), false),
    ];
    for (own, around, middle) in cases {
        let what = format!("{:?} in {:?}", own.as_ref().map(|e| &e.id), around.as_ref().map(|e| &e.id));
        let mut s = session();
        let (bent, closed) = (filled(&mut s, BENT), filled(&mut s, square));
        stroked(&mut s, closed);
        own_effect(&mut s, closed, offset(1.0));
        if let Some(e) = own {
            own_effect(&mut s, bent, e);
        }
        let group = grouped(&mut s, &[bent, closed]);
        if let Some(e) = around {
            own_effect(&mut s, group, e);
        }
        set(&mut s, true);
        let before = picture(&s);
        on(&mut s, "effect.expandAppearance", &[group], json!({}));
        let at = Point::new(20.0, 70.0);
        assert_eq!([shows(&before, at), shows(&picture(&s), at)], [middle; 2], "{what}: the square");
        assert!(!shows(&picture(&s), INSIDE), "{what}: the path is still hidden");
        assert_eq!(images(&s), 0, "{what}");
        // What is left of the path is open and has its red fill.
        let kept = painted_paths(doc(&s)).into_iter().any(|(p, fill, stroke)| {
            let near = p.bounds().is_some_and(|b| b.y1 < 60.0 + 15.0 && b.x1 > 60.0);
            fill && !stroke && near && p.subpaths.iter().all(|sp| !sp.closed)
        });
        assert!(kept, "{what}: {:?}", painted_paths(doc(&s)));
        let mut ids = vec![];
        doc(&s).walk(|n| ids.push(n.id));
        let count = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), count, "{what}: each object has an id of its own");
    }
}

/// A raster effect of a hidden fill makes no image of the stroke beside it, and the fill stays.
#[test]
fn a_raster_effect_of_a_hidden_fill_makes_no_image() {
    for id in ["blur.gaussian", "stylize.dropShadow"] {
        let mut s = session();
        let path = filled(&mut s, BENT);
        stroked(&mut s, path);
        fill_effect(&mut s, path, effect(id, json!({})));
        own_effect(&mut s, path, effect("distort.transform", json!({"moveH": 2})));
        set(&mut s, true);
        on(&mut s, "effect.expandAppearance", &[path], json!({}));
        let found = paths(doc(&s));
        assert_eq!(images(&s), 0, "{id}");
        assert!(found.iter().any(|(.., stroke)| *stroke), "{id}: the stroke is a path: {found:?}");
        assert!(found.iter().any(|(p, fill, _)| *fill && !p.subpaths[0].closed), "{id}: the fill is there: {found:?}");
        assert!(!shows(&picture(&s), INSIDE), "{id}");
        set(&mut s, false);
        assert!(shows(&picture(&s), INSIDE), "{id}: the setting is off");
    }
}

/// The white background of a Rasterize effect draws without the fill, so the path becomes its image.
#[test]
fn a_white_rasterize_background_expands_without_the_fill() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    own_effect(&mut s, id, effect("rasterize", json!({"background": "white"})));
    set(&mut s, true);
    let white = |s: &Session| picture(s).pixel(INSIDE.x as u32, INSIDE.y as u32);
    assert_eq!(white(&s), [255; 4], "as drawn");
    on(&mut s, "effect.expandAppearance", &[id], json!({}));
    assert_eq!((images(&s), white(&s)), (1, [255; 4]));
}

/// The Path Effects that keep an open path open leave its hidden fill on what they make.
#[test]
fn expand_appearance_keeps_the_fill_under_path_effects_that_do_not_close_a_path() {
    for id in ["addAnchors", "smooth", "retract", "reverse", "simplify", "extend", "dashes", "split"] {
        let mut s = session();
        let path = filled(&mut s, BENT);
        stroked(&mut s, path);
        own_effect(&mut s, path, effect(&format!("addon.path.{id}"), json!({})));
        set(&mut s, true);
        on(&mut s, "effect.expandAppearance", &[path], json!({}));
        assert!(!shows(&picture(&s), INSIDE), "{id}: hidden");
        let found = painted_paths(doc(&s));
        assert!(found.iter().any(|(_, fill, _)| *fill), "{id}: {found:?}");
        assert!(found.iter().all(|(p, ..)| p.subpaths.iter().all(|sp| !sp.closed)), "{id}: {found:?}");
    }
    // Nor do dashes of a group take the fill of a path that draws nothing.
    let mut s = session();
    let path = filled(&mut s, BENT);
    let group = grouped(&mut s, &[path]);
    own_effect(&mut s, group, effect("addon.path.dashes", json!({"dash1": 8, "gap1": 4})));
    set(&mut s, true);
    on(&mut s, "effect.expandAppearance", &[group], json!({}));
    let found = painted_paths(doc(&s));
    assert!(found.iter().any(|(p, fill, _)| *fill && p.subpaths.iter().all(|sp| !sp.closed)), "{found:?}");
    let mut effects = 0;
    doc(&s).walk(|n| effects += n.appearance.effects.len());
    assert_eq!(effects, 0, "the dashes are baked");
    // Nor those of a symbol instance the fill of a stroked path in its symbol, alone or with a closed one.
    for beside in [None, Some("M10 60 L30 60 L30 80 L10 80 Z")] {
        let mut s = session();
        let path = filled(&mut s, BENT);
        stroked(&mut s, path);
        let mut art = vec![path.0];
        art.extend(beside.map(|d| filled(&mut s, d).0));
        let instance = NodeId(run(&mut s, "symbol.new", json!({"name": "Mark", "ids": art}))["id"].as_u64().unwrap());
        own_effect(&mut s, instance, effect("addon.path.dashes", json!({"dash1": 8, "gap1": 4})));
        set(&mut s, true);
        on(&mut s, "effect.expandAppearance", &[instance], json!({}));
        let found = painted_paths(doc(&s));
        let right = |p: &PathData| p.bounds().is_some_and(|b| b.x1 > 60.0);
        let kept = found.iter().any(|(p, fill, _)| *fill && right(p) && p.subpaths.iter().all(|sp| !sp.closed));
        assert!(kept, "beside {beside:?}: {found:?}");
        assert!(!shows(&picture(&s), INSIDE), "beside {beside:?}");
    }
    // Close Path does close it: the art has no fill that was not drawn.
    let mut s = session();
    let path = filled(&mut s, BENT);
    stroked(&mut s, path);
    own_effect(&mut s, path, effect("addon.path.close", json!({})));
    set(&mut s, true);
    on(&mut s, "effect.expandAppearance", &[path], json!({}));
    assert!(!shows(&picture(&s), INSIDE), "close");
}

/// A compound path of [`BENT`] and a small open path far from it. Expand Appearance expands one that is
/// a clipping path, and leaves a plain path that is one with its effects.
fn bent_compound(s: &mut Session) -> NodeId {
    let ids = [BENT, "M2 2 L6 2 L6 6"].map(|d| filled(s, d));
    NodeId(on(s, "object.compoundPath.make", &ids, json!({}))["id"].as_u64().unwrap())
}

/// A clipping path given on its own: Offset Path closes it, and its hidden fill does not show behind
/// the art it clips.
#[test]
fn expand_appearance_of_a_clipping_path_alone_makes_no_fill_that_is_not_drawn() {
    let mut s = session();
    let art = filled(&mut s, "M70 60 L78 60 L78 66 L70 66 Z");
    let clip = bent_compound(&mut s);
    on(&mut s, "object.clippingMask.make", &[art, clip], json!({}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [clip.0]}));
    stroked(&mut s, clip);
    own_effect(&mut s, clip, offset(3.0));
    // In the band that Offset Path makes of the right edge of the path.
    let band = Point::new(80.0, 45.0);
    assert!(shows(&picture(&s), band), "the setting is off");
    set(&mut s, true);
    assert!(!shows(&picture(&s), band), "as drawn");
    on(&mut s, "effect.expandAppearance", &[clip], json!({}));
    assert!(!shows(&picture(&s), band), "expanded");
    let mut effects = 0;
    doc(&s).walk(|n| effects += n.appearance.effects.len());
    assert_eq!(effects, 0, "Offset Path is baked");
    assert!(painted_paths(doc(&s)).iter().any(|(.., stroke)| *stroke), "the stroke is there");
}

/// Expand Appearance marks objects and symbols with names for the time it runs. Those that a file
/// already gives to others stay theirs.
#[test]
fn expand_appearance_leaves_the_names_of_other_objects_and_symbols() {
    let mut s = session();
    let path = filled(&mut s, BENT);
    stroked(&mut s, path);
    own_effect(&mut s, path, offset(2.0));
    let other = filled(&mut s, "M10 60 L30 60 L30 80 L10 80 Z");
    let art = filled(&mut s, "M10 85 L20 85 L20 95");
    let instance = NodeId(run(&mut s, "symbol.new", json!({"name": "Mark", "ids": [art.0]}))["id"].as_u64().unwrap());
    own_effect(&mut s, instance, offset(1.0));
    let group = grouped(&mut s, &[path, other, instance]);
    s.edit("t", |d, _| {
        d.node_mut(other).unwrap().name = Some("\0open fills 1".into());
        // The instance is left as it is unless an effect of the group is baked.
        d.node_mut(group).unwrap().appearance.effects.push(offset(1.0));
        let own = d.symbol("Mark").unwrap().clone();
        for name in ["Mark\0true", "Mark\0false"] {
            d.symbols.push(vectorcraft_doc::Symbol { name: name.into(), ..own.clone() });
        }
        Ok(())
    })
    .unwrap();
    set(&mut s, true);
    on(&mut s, "effect.expandAppearance", &[group], json!({}));
    let mut names = vec![];
    doc(&s).walk(|n| names.extend(n.name.clone().filter(|name| name.starts_with('\0'))));
    assert_eq!(names, ["\0open fills 1"]);
    let symbols: Vec<_> = doc(&s).symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(symbols, ["Mark", "Mark\0true", "Mark\0false"]);
}

/// A Pathfinder effect joins the art of a symbol instance as it is drawn, and so does its expansion.
#[test]
fn expand_appearance_joins_a_symbol_without_its_hidden_fills() {
    let mut s = session();
    let art = filled(&mut s, BENT);
    let instance = NodeId(run(&mut s, "symbol.new", json!({"name": "Mark", "ids": [art.0]}))["id"].as_u64().unwrap());
    let square = filled(&mut s, "M10 60 L30 60 L30 80 L10 80 Z");
    let group = grouped(&mut s, &[instance, square]);
    own_effect(&mut s, group, effect("pathfinder.divide", json!({})));
    set(&mut s, true);
    let probes = [INSIDE, Point::new(20.0, 70.0)];
    let before = probes.map(|p| shows(&picture(&s), p));
    assert_eq!(before, [false, true], "as drawn");
    on(&mut s, "effect.expandAppearance", &[group], json!({}));
    assert_eq!(probes.map(|p| shows(&picture(&s), p)), before);
}

/// Offset Path of a group reshapes the art of a symbol instance in it. The blur in art that draws
/// nothing makes no image, and the instance is there again.
#[test]
fn expand_appearance_of_a_group_keeps_an_instance_that_draws_nothing() {
    let mut s = session();
    let art = filled(&mut s, BENT);
    own_effect(&mut s, art, effect("blur.gaussian", json!({"radius": 3})));
    let instance = NodeId(run(&mut s, "symbol.new", json!({"name": "Mark", "ids": [art.0]}))["id"].as_u64().unwrap());
    let square = filled(&mut s, "M10 60 L30 60 L30 80 L10 80 Z");
    let group = grouped(&mut s, &[instance, square]);
    own_effect(&mut s, group, offset(2.0));
    set(&mut s, true);
    let r = on(&mut s, "effect.expandAppearance", &[group], json!({}));
    assert_eq!(images(&s), 0);
    let mut places = 0;
    doc(&s).walk(|n| places += usize::from(matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Mark")));
    assert_eq!(places, 1, "the instance");
    assert!(shows(&picture(&s), Point::new(20.0, 70.0)), "the square");
    let ids = r["ids"].as_array().unwrap();
    assert!(!ids.is_empty() && ids.iter().all(|id| doc(&s).node(NodeId(id.as_u64().unwrap())).is_some()), "{r}");
}

/// An opacity mask in the art of a symbol stays live when an effect that closes paths is expanded with
/// an instance, so its open path keeps the fill.
#[test]
fn expand_appearance_of_an_instance_keeps_the_fills_in_an_opacity_mask() {
    let mut s = session();
    let ids = [BENT, "M10 60 L30 60 L30 80 L10 80 Z"].map(|d| filled(&mut s, d));
    s.edit("t", |d, _| {
        let art = Node { id: d.alloc_id(), ..d.node(ids[0]).unwrap().clone() };
        d.node_mut(ids[1]).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, false)));
        Ok(())
    })
    .unwrap();
    let instance = NodeId(run(&mut s, "symbol.new", json!({"name": "Mark", "ids": [ids[0].0, ids[1].0]}))["id"].as_u64().unwrap());
    own_effect(&mut s, instance, offset(2.0));
    set(&mut s, true);
    on(&mut s, "effect.expandAppearance", &[instance], json!({}));
    let mut masks = vec![];
    doc(&s).walk(|n| masks.extend(n.extras().mask.as_ref().map(|m| paints(&m.art, true))));
    assert!(!masks.is_empty() && masks.iter().all(|fill| *fill), "{masks:?}");
}

/// The Crop Marks around a path without its fill become art, and a blur of the path makes no image.
#[test]
fn expand_appearance_makes_the_crop_marks_of_a_blurred_path_and_keeps_its_fill() {
    let mut s = session();
    let bent = filled(&mut s, BENT);
    own_effect(&mut s, bent, effect("blur.gaussian", json!({"radius": 3})));
    own_effect(&mut s, bent, effect("cropMarks", json!({})));
    set(&mut s, true);
    on(&mut s, "effect.expandAppearance", &[bent], json!({}));
    let found = paths(doc(&s));
    assert_eq!(images(&s), 0);
    assert!(found.iter().any(|(.., stroke)| *stroke), "the marks: {found:?}");
    assert!(found.iter().any(|(p, fill, _)| *fill && !p.subpaths[0].closed), "the fill: {found:?}");
}

/// A stroke of a pattern whose tile shows only Crop Marks draws, so Expand Appearance expands its path.
#[test]
fn expand_appearance_expands_a_path_painted_with_the_crop_marks_of_a_pattern() {
    let mut s = session();
    let tile = filled(&mut s, BENT);
    own_effect(&mut s, tile, effect("cropMarks", json!({})));
    let bent = filled(&mut s, BENT);
    stroked(&mut s, bent);
    own_effect(&mut s, bent, offset(5.0));
    s.edit("t", |d, _| {
        let art = d.node(tile).unwrap().clone();
        d.patterns.push(vectorcraft_doc::PatternDef::new("Marks", vec![Arc::new(art)]));
        for i in &mut d.node_mut(bent).unwrap().appearance.items {
            if let AppearanceItem::Stroke(st) = i {
                st.paint = Paint::Pattern { pattern: "Marks".into(), xf: Affine::IDENTITY };
            }
        }
        Ok(())
    })
    .unwrap();
    set(&mut s, true);
    on(&mut s, "effect.expandAppearance", &[bent], json!({}));
    let mut offsets = 0;
    doc(&s).walk(|n| offsets += n.appearance.effects.iter().filter(|e| e.id == "path.offsetPath").count());
    assert_eq!(offsets, 0);
}

/// A pattern placed by a transform without an inverse draws no tiles, so the Crop Marks in it do not
/// make the path one that draws, and Expand Appearance leaves the path.
#[test]
fn expand_appearance_leaves_a_path_whose_pattern_cannot_be_placed() {
    let mut s = session();
    let tile = filled(&mut s, BENT);
    own_effect(&mut s, tile, effect("cropMarks", json!({})));
    let bent = filled(&mut s, BENT);
    stroked(&mut s, bent);
    own_effect(&mut s, bent, offset(5.0));
    s.edit("t", |d, _| {
        let art = d.node(tile).unwrap().clone();
        d.patterns.push(vectorcraft_doc::PatternDef::new("Marks", vec![Arc::new(art)]));
        for i in &mut d.node_mut(bent).unwrap().appearance.items {
            if let AppearanceItem::Stroke(st) = i {
                st.paint = Paint::Pattern { pattern: "Marks".into(), xf: Affine::scale(0.0) };
            }
        }
        Ok(())
    })
    .unwrap();
    set(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [bent.0]}));
    let (before, steps) = (doc(&s).node(bent).unwrap().clone(), undo_steps(&s));
    s.execute("effect.expandAppearance", &json!({})).ok();
    assert_eq!((doc(&s).node(bent).unwrap(), undo_steps(&s)), (&before, steps));
}

/// A plug-in that paints its own pieces does not run on a fill without paint, so a pattern whose tile
/// holds nothing else draws nothing, and Expand Appearance leaves the path it paints.
#[test]
fn expand_appearance_leaves_a_path_painted_by_a_pattern_whose_plug_in_does_not_run() {
    use vectorcraft_plugins::{registry, wat as tpl};
    let plugin = "test.engine.openfill.blank";
    let manifest = format!(r#"{{"id":"{plugin}","name":"Blank","version":"1","kind":"effect","api":2,"paintOutput":true,"params":{{}}}}"#);
    registry::install_bytes(&wat::parse_str(tpl::returning(&manifest, r#"{"objects":[]}"#)).unwrap()).unwrap();
    let mut s = session();
    let tile = filled(&mut s, "M10 10 L30 10 L30 30 L10 30 Z");
    fill_effect(&mut s, tile, effect(&format!("plugin.{plugin}"), json!({})));
    let bent = filled(&mut s, BENT);
    stroked(&mut s, bent);
    own_effect(&mut s, bent, offset(5.0));
    s.edit("t", |d, _| {
        let mut art = d.node(tile).unwrap().clone();
        *art.appearance.items[0].paint_mut() = Paint::None;
        d.patterns.push(vectorcraft_doc::PatternDef::new("Blank", vec![Arc::new(art)]));
        for i in &mut d.node_mut(bent).unwrap().appearance.items {
            if let AppearanceItem::Stroke(st) = i {
                st.paint = Paint::Pattern { pattern: "Blank".into(), xf: Affine::IDENTITY };
            }
        }
        Ok(())
    })
    .unwrap();
    set(&mut s, true);
    run(&mut s, "select.set", json!({"ids": [bent.0]}));
    let before = doc(&s).node(bent).unwrap().clone();
    s.execute("effect.expandAppearance", &json!({})).ok();
    registry::remove(plugin);
    assert_eq!(doc(&s).node(bent), Some(&before));
}

/// Object › Expand bakes the effects of a blend's keys with the setting on, as it does without it.
#[test]
fn expand_bakes_the_effects_of_closed_blend_keys() {
    for toggle in [false, true] {
        let mut s = session();
        let keys = ["M10 10 L30 10 L30 30 L10 30 Z", "M60 10 L80 10 L80 30 L60 30 Z"].map(|d| filled(&mut s, d));
        for id in keys {
            own_effect(&mut s, id, offset(2.0));
        }
        let blend = run(&mut s, "object.blend.make", json!({"ids": [keys[0].0, keys[1].0], "steps": 1}))["id"].as_u64().unwrap();
        set(&mut s, toggle);
        on(&mut s, "object.expand", &[NodeId(blend)], json!({}));
        let mut effects = 0;
        doc(&s).walk(|n| effects += n.appearance.effects.len());
        assert_eq!(effects, 0, "the setting is {toggle}");
    }
}

/// Crop Marks draw around a path without its fill, so Rasterize makes an image of them.
#[test]
fn rasterize_takes_the_crop_marks_of_a_path_without_its_fill() {
    let mut s = session();
    let bent = filled(&mut s, BENT);
    own_effect(&mut s, bent, effect("cropMarks", json!({})));
    set(&mut s, true);
    on(&mut s, "object.rasterize", &[bent], json!({"background": "transparent"}));
    assert_eq!((doc(&s).node(bent), images(&s)), (None, 1));
}

/// Rasterize leaves a path that draws nothing, whose image would be empty. With a background the
/// image is not, and with the setting off it holds the fill.
#[test]
fn rasterize_leaves_a_path_that_draws_nothing() {
    let mut s = session();
    let bent = filled(&mut s, BENT);
    let square = filled(&mut s, "M10 60 L30 60 L30 80 L10 80 Z");
    set(&mut s, true);
    let (before, steps) = (doc(&s).node(bent).unwrap().clone(), undo_steps(&s));
    run(&mut s, "select.set", json!({"ids": [bent.0]}));
    assert!(s.execute("object.rasterize", &json!({"background": "transparent"})).is_err());
    assert_eq!((doc(&s).node(bent).unwrap(), undo_steps(&s)), (&before, steps));
    on(&mut s, "object.rasterize", &[bent, square], json!({"background": "transparent"}));
    assert_eq!((doc(&s).node(bent), images(&s)), (Some(&before), 1), "the square alone");
    on(&mut s, "object.rasterize", &[bent], json!({"background": "white"}));
    assert_eq!((doc(&s).node(bent), images(&s)), (None, 2), "a white background");

    let mut s = session();
    let bent = filled(&mut s, BENT);
    on(&mut s, "object.rasterize", &[bent], json!({"background": "transparent"}));
    assert!(shows(&picture(&s), INSIDE), "the setting is off");
    assert_eq!((doc(&s).node(bent), images(&s)), (None, 1));
}

/// Document Info counts the gradients that draw.
#[test]
fn document_info_leaves_out_a_gradient_that_is_not_drawn() {
    let mut s = session();
    let id = filled(&mut s, BENT);
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": {"kind": "linear"}}));
    let count = |s: &mut Session, p: Value| run(s, "document.info", p)["gradientObjects"].as_array().unwrap().len();
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    for (setting, want) in [(false, 1), (true, 0)] {
        set(&mut s, setting);
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        assert_eq!([json!({}), json!({"selectionOnly": true})].map(|p| count(&mut s, p)), [want; 2], "setting {setting}");
    }
}

/// Nor does it count the gradient of a group's own fill where the group holds open paths alone.
#[test]
fn document_info_leaves_out_the_gradient_of_a_group_of_open_paths() {
    for (d, want) in [(BENT, 0), ("M10 60 L30 60 L30 80 L10 80 Z", 1)] {
        let mut s = session();
        let id = filled(&mut s, d);
        run(&mut s, "paint.setFill", json!({"none": true, "ids": [id.0]}));
        stroked(&mut s, id);
        let group = NodeId(on(&mut s, "object.group", &[id], json!({}))["id"].as_u64().unwrap());
        s.edit("t", |d, _| {
            let gradient = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default());
            let fill = FillLayer::new(Paint::Gradient(Box::new(gradient)));
            d.node_mut(group).unwrap().appearance.items.push(AppearanceItem::Fill(fill));
            Ok(())
        })
        .unwrap();
        for (setting, want) in [(false, 1), (true, want)] {
            set(&mut s, setting);
            let count = run(&mut s, "document.info", json!({}))["gradientObjects"].as_array().unwrap().len();
            assert_eq!(count, want, "{d}: setting {setting}");
        }
    }
}

/// Document Info leaves out the gradient fill of a group whose members, or the objects of a blend or
/// repeat in it, are all open paths, and counts it when one of them is closed.
#[test]
fn document_info_leaves_out_the_fill_of_a_group_of_open_paths() {
    let (open, closed) = ("M10 60 L30 60 L30 80", "M10 60 L30 60 L30 80 L10 80 Z");
    let (blend, repeat) = (("object.blend.make", json!({"steps": 1})), ("object.repeat.grid", json!({"rows": 2, "cols": 2})));
    let cases = [
        ("open members", open, None, 0),
        ("a closed member", closed, None, 1),
        ("open keys", open, Some(&blend), 0),
        ("a closed key", closed, Some(&blend), 1),
        ("a repeat of open paths", open, Some(&repeat), 0),
        ("a repeat with a closed path", closed, Some(&repeat), 1),
    ];
    for (what, member, live, want) in cases {
        let mut s = session();
        let ids = [BENT, member].map(|d| filled(&mut s, d));
        run(&mut s, "paint.setFill", json!({"ids": [ids[0].0], "gradient": {"kind": "linear"}}));
        let gradient = doc(&s).node(ids[0]).unwrap().appearance.items.iter().find(|i| matches!(i, AppearanceItem::Fill(_))).unwrap().clone();
        run(&mut s, "paint.setFill", json!({"none": true, "ids": [ids[0].0, ids[1].0]}));
        let group = match live {
            Some((command, params)) => {
                let id = on(&mut s, command, &ids, params.clone())["id"].as_u64().unwrap();
                grouped(&mut s, &[NodeId(id)])
            }
            None => grouped(&mut s, &ids),
        };
        s.edit("t", |d, _| {
            d.node_mut(group).unwrap().appearance.items.push(gradient);
            Ok(())
        })
        .unwrap();
        run(&mut s, "select.none", json!({}));
        let count = |s: &mut Session| run(s, "document.info", json!({}))["gradientObjects"].as_array().unwrap().len();
        assert_eq!(count(&mut s), 1, "{what}, the setting off");
        set(&mut s, true);
        assert_eq!(count(&mut s), want, "{what}, the setting on");
    }
}

/// A member's Offset Path makes a closed band of an open path. The fill of a group with an effect of
/// its own does not paint the band.
#[test]
fn the_fill_of_a_group_does_not_paint_an_open_path_that_an_effect_closes() {
    let mut s = session();
    let ids = [BENT, "M10 60 L30 60 L30 80 L10 80 Z"].map(|d| filled(&mut s, d));
    run(&mut s, "paint.setFill", json!({"none": true, "ids": [ids[0].0, ids[1].0]}));
    own_effect(&mut s, ids[0], offset(5.0));
    let group = NodeId(on(&mut s, "object.group", &ids, json!({}))["id"].as_u64().unwrap());
    own_effect(&mut s, group, Effect { id: "distort.transform".into(), params: json!({"moveH": 1}), visible: true });
    s.edit("t", |d, _| {
        let fill = FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        d.node_mut(group).unwrap().appearance.items.push(AppearanceItem::Fill(fill));
        Ok(())
    })
    .unwrap();
    // The band beside the right edge of the open path, and the closed square.
    let probes = [Point::new(78.0, 45.0), Point::new(20.0, 70.0)];
    assert_eq!(probes.map(|p| shows(&picture(&s), p)), [true, true]);
    set(&mut s, true);
    assert_eq!(probes.map(|p| shows(&picture(&s), p)), [false, true]);
}

/// Nor do the fills of the keys and steps of a blend whose keys have open and closed subpaths.
#[test]
fn a_blend_of_mixed_paths_does_not_fill_the_open_subpaths_that_an_effect_closes() {
    let mut s = session();
    let keys = [MIXED, "M10 60 L40 60 L40 90 L10 90 Z M60 60 L90 60 L90 90"].map(|d| filled(&mut s, d));
    for id in keys {
        own_effect(&mut s, id, offset(4.0));
    }
    run(&mut s, "object.blend.make", json!({"ids": [keys[0].0, keys[1].0], "steps": 1}));
    // The bands beside the right edges: the first key, the step, the last key. Then the first key's square.
    let probes = [(88.0, 25.0), (88.0, 50.0), (88.0, 75.0), (25.0, 25.0)].map(|(x, y)| Point::new(x, y));
    assert_eq!(probes.map(|p| shows(&picture(&s), p)), [true; 4]);
    set(&mut s, true);
    assert_eq!(probes.map(|p| shows(&picture(&s), p)), [false, false, false, true]);
}

fn transform(params: Value) -> Effect {
    effect("distort.transform", params)
}

/// Turned half around the middle of [`MIXED`], its square is here.
const TURNED_SQUARE: Point = Point::new(75.0, 25.0);
/// And its open corner covers this, as does the band that Offset Path makes of that corner.
const TURNED_CORNER: Point = Point::new(12.0, 25.0);

/// The effects of a path of open and closed subpaths reshape all of it, so its fill is where it is with
/// the setting off. Only the closed subpaths have it, also after an effect that closes the open ones.
#[test]
fn the_fill_of_the_closed_subpaths_stays_where_the_effects_of_the_whole_path_put_it() {
    let turn = || transform(json!({"rotate": 180}));
    // The effects of the path, and those of its fill.
    let cases = [
        (vec![], vec![turn()]),
        (vec![turn()], vec![]),
        (vec![offset(5.0), turn()], vec![]),
        (vec![offset(5.0)], vec![turn()]),
        (vec![], vec![offset(5.0), turn()]),
        (vec![offset(5.0)], vec![transform(json!({"rotate": 180, "strokes": true}))]),
        (vec![offset(5.0), transform(json!({"rotate": 180, "strokes": true}))], vec![]),
    ];
    for (own, row) in cases {
        let what = format!("{own:?}, fill {row:?}");
        let mut s = session();
        let id = filled(&mut s, MIXED);
        own.into_iter().for_each(|e| own_effect(&mut s, id, e));
        row.into_iter().for_each(|e| fill_effect(&mut s, id, e));
        let probes = |s: &Session| [TURNED_SQUARE, TURNED_CORNER].map(|p| shows(&picture(s), p));
        assert_eq!(probes(&s), [true, true], "{what}: the setting is off");
        set(&mut s, true);
        assert_eq!(probes(&s), [true, false], "{what}: as drawn");
        on(&mut s, "effect.expandAppearance", &[id], json!({}));
        assert_eq!(probes(&s), [true, false], "{what}: expanded");
    }
}

/// Convert to Shape makes one rectangle of the whole path, for its fill as for its stroke.
#[test]
fn the_fill_of_a_converted_shape_reaches_its_stroke() {
    let mut s = session();
    let id = filled(&mut s, MIXED);
    own_effect(&mut s, id, effect("convertToShape.rectangle", json!({"extraW": 0, "extraH": 0})));
    let at = Point::new(50.0, 25.0);
    assert!(shows(&picture(&s), at), "the setting is off");
    set(&mut s, true);
    assert!(shows(&picture(&s), at), "as drawn");
}

/// Each copy of a path with a gradient fill is an object of its own. The copies turn around the middle
/// of the whole path, and none has a fill in the band that Offset Path makes of the open corner.
#[test]
fn the_copies_of_a_gradient_filled_path_fill_only_its_closed_subpaths() {
    // The copies, and the point in one that the setting leaves out, if the copies do not cover it.
    for (copies, shown, hidden) in [
        (json!({"rotate": 180, "copies": 1}), TURNED_SQUARE, None),
        (json!({"moveV": 45, "copies": 1}), Point::new(25.0, 70.0), Some(Point::new(92.0, 70.0))),
    ] {
        let mut s = session();
        let id = filled(&mut s, MIXED);
        run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": {"kind": "linear"}}));
        own_effect(&mut s, id, offset(5.0));
        own_effect(&mut s, id, transform(copies.clone()));
        let r = picture(&s);
        assert!(shows(&r, shown) && hidden.is_none_or(|p| shows(&r, p)), "{copies}: the setting is off");
        set(&mut s, true);
        for what in ["as drawn", "expanded"] {
            let r = picture(&s);
            assert!(shows(&r, IN_SQUARE) && shows(&r, shown), "{copies}: {what}");
            assert!(hidden.is_none_or(|p| !shows(&r, p)), "{copies}: {what}");
            if what == "as drawn" {
                on(&mut s, "effect.expandAppearance", &[id], json!({}));
            }
        }
    }
}

/// Expand of a gradient fill alone takes the closed subpaths as they are before the path's effects.
#[test]
fn expand_of_a_gradient_fill_leaves_out_an_open_subpath_that_an_effect_closes() {
    let mut s = session();
    let id = filled(&mut s, MIXED);
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "gradient": {"kind": "linear"}}));
    own_effect(&mut s, id, offset(5.0));
    own_effect(&mut s, id, transform(json!({"rotate": 180})));
    set(&mut s, true);
    on(&mut s, "object.expand", &[id], json!({"object": false, "stroke": false}));
    assert_eq!([TURNED_SQUARE, TURNED_CORNER].map(|p| shows(&picture(&s), p)), [true, false]);
}

/// Expand leaves a gradient or pattern fill whose path has another fill with an effect that is not
/// available, as it does with the setting off: the other fill would lose the effect with its open subpaths.
#[test]
fn expand_keeps_a_path_whose_other_fill_has_an_effect_that_is_not_available() {
    for paint in ["gradient", "pattern"] {
        let mut s = session();
        let tile = filled(&mut s, "M0 0 L10 0 L10 10 L0 10 Z");
        run(&mut s, "object.pattern.make", json!({"ids": [tile.0], "name": "Tiles", "edit": false}));
        let id = filled(&mut s, MIXED);
        fill_effect(&mut s, id, Effect { id: "plugin.test.engine.openfillabsent".into(), params: json!({}), visible: true });
        let paint_of = |s: &mut Session, d: &str| {
            let other = filled(s, d);
            let p = if paint == "gradient" { json!({"gradient": {"kind": "linear"}}) } else { json!({"swatch": "Tiles"}) };
            let mut p = p.as_object().unwrap().clone();
            p.insert("ids".into(), json!([other.0]));
            run(s, "paint.setFill", Value::Object(p));
            doc(s).node(other).unwrap().appearance.items.iter().find(|i| i.is_fill()).unwrap().clone()
        };
        let expandable = paint_of(&mut s, "M50 50 L60 50 L60 60 Z");
        s.edit("t", |d, _| {
            d.node_mut(id).unwrap().appearance.items.push(expandable);
            Ok(())
        })
        .unwrap();
        set(&mut s, true);
        let before = doc(&s).node(id).unwrap().clone();
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        let e = s.execute("object.expand", &json!({"object": false, "stroke": false})).unwrap_err().to_string();
        assert!(e.contains("a geometry effect could not be applied in full"), "{paint}: {e}");
        assert_eq!(doc(&s).node(id).unwrap(), &before, "{paint}");
    }
}

/// An effect of a path in a symbol closes it, and one of the instance does not: Expand Appearance
/// fills nothing that was not drawn.
#[test]
fn expand_appearance_of_an_instance_fills_no_path_that_an_effect_in_its_symbol_closes() {
    let mut s = session();
    let path = filled(&mut s, BENT);
    stroked(&mut s, path);
    own_effect(&mut s, path, offset(5.0));
    let instance = NodeId(run(&mut s, "symbol.new", json!({"name": "Mark", "ids": [path.0]}))["id"].as_u64().unwrap());
    own_effect(&mut s, instance, transform(json!({"moveH": 1})));
    // In the band that Offset Path makes of the right edge of the path.
    let band = Point::new(80.0, 45.0);
    assert!(shows(&picture(&s), band), "the setting is off");
    set(&mut s, true);
    assert!(!shows(&picture(&s), band), "as drawn");
    on(&mut s, "effect.expandAppearance", &[instance], json!({}));
    assert!(!shows(&picture(&s), band), "expanded");
}

/// An effect of its fill shapes what a clipping path clips to, whether the fill shows or not.
#[test]
fn an_open_clipping_path_clips_to_what_an_effect_makes_of_its_hidden_fill() {
    // The effect, and a point outside the path that it adds to what the path clips to: below it, and
    // in the band around its right edge.
    for (e, added) in [(transform(json!({"moveV": 20})), Point::new(77.0, 80.0)), (offset(5.0), Point::new(83.0, 45.0))] {
        let what = e.id.clone();
        let mut s = session();
        let rect = filled(&mut s, "M0 0 L100 0 L100 100 L0 100 Z");
        let clip = bent_compound(&mut s);
        on(&mut s, "object.clippingMask.make", &[rect, clip], json!({}));
        run(&mut s, "paint.setFill", json!({"color": "#ff0000", "ids": [clip.0]}));
        let probes = |s: &Session| [added, Point::new(30.0, 80.0)].map(|p| shows(&picture(s), p));
        assert_eq!(probes(&s), [false, false], "{what}: the path alone");
        fill_effect(&mut s, clip, e);
        assert_eq!(probes(&s), [true, false], "{what}: the setting is off");
        set(&mut s, true);
        assert_eq!(probes(&s), [true, false], "{what}: as drawn");
        on(&mut s, "effect.expandAppearance", &[clip], json!({}));
        assert_eq!(probes(&s), [true, false], "{what}: expanded");
    }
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
