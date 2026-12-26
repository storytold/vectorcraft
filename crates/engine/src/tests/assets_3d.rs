//! 3D assets: Export 3D Object collects objects with a 3D effect as 3D assets, their Format picks
//! the mesh file (USDA by default, USDZ, glTF or OBJ), and `assets.export3D` writes them, apart from
//! the picture assets `assets.export` writes.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::cancel::{self, CancelToken};

use crate::cmd::MeshExport;
use crate::cmd::fileio::TextureBudget;
use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    // Unstroked art: each object is one solid.
    s.paint.stroke = Paint::None;
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// A rectangle with Extrude & Bevel, named `name`.
fn extruded(s: &mut Session, x: f64, name: &str) -> u64 {
    let id = run(s, "shape.rectangle", json!({"x": x, "y": 10.0, "width": 40.0, "height": 30.0}))["id"].as_u64().unwrap();
    run(s, "select.set", json!({"ids": [id]}));
    run(s, "effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20.0}}));
    run(s, "layer.setProps", json!({"id": id, "name": name}));
    id
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// `(name, bytes)` of each file an export returned.
fn files(r: &Value) -> Vec<(String, Vec<u8>)> {
    r["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["name"].as_str().unwrap().to_string(), vectorcraft_format::base64_decode(f["dataBase64"].as_str().unwrap()).unwrap()))
        .collect()
}

#[test]
fn export_3d_object_collects_each_3d_object_as_a_usda_asset() {
    let mut s = session();
    let a = extruded(&mut s, 10.0, "Box");
    let b = extruded(&mut s, 100.0, "Crate");
    run(&mut s, "select.set", json!({"ids": [a, b]}));
    let before = undo_len(&s);
    let r = run(&mut s, "assets.add3D", json!({}));
    assert_eq!(r["added"], 2);
    assert_eq!(undo_len(&s), before + 1, "one undo step for every object");
    let list = run(&mut s, "assets.list", json!({}))["assets"].as_array().unwrap().clone();
    assert_eq!(
        list.iter().map(|a| (a["name"].clone(), a["format3D"].clone())).collect::<Vec<_>>(),
        [(json!("Box"), json!("usda")), (json!("Crate"), json!("usda"))]
    );
    // Collected again: the same assets, and no undo step.
    let again = run(&mut s, "assets.add3D", json!({"ids": [a]}));
    assert_eq!((again["added"].clone(), again["assets"][0].clone()), (json!(0), r["assets"][0].clone()));
    assert_eq!(undo_len(&s), before + 1);
    // Collect for Export of the same object makes a picture asset beside it.
    assert_eq!(run(&mut s, "assets.add", json!({"ids": [a]}))["added"], 1);
    // Undo takes the 3D assets back out in one step.
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.assets.is_empty());
}

#[test]
fn export_3d_object_refuses_objects_without_a_3d_effect_and_bad_formats() {
    let mut s = session();
    let plain = run(&mut s, "shape.rectangle", json!({"x": 10.0, "y": 10.0, "width": 40.0, "height": 30.0}))["id"].as_u64().unwrap();
    let box3d = extruded(&mut s, 100.0, "Box");
    let before = undo_len(&s);
    assert!(s.execute("assets.add3D", &json!({"ids": [box3d, plain]})).is_err(), "one object without a 3D effect refuses them all");
    assert!(s.execute("assets.add3D", &json!({"ids": [box3d], "format": "fbx"})).is_err());
    assert!(s.execute("assets.add3D", &json!({"ids": [box3d], "format": 3})).is_err());
    assert!(s.execute("assets.add3D", &json!({"ids": [999_999]})).is_err());
    run(&mut s, "select.set", json!({"ids": []}));
    assert!(s.execute("assets.add3D", &json!({})).is_err(), "nothing selected");
    assert!(s.doc().unwrap().doc.assets.is_empty());
    assert_eq!(undo_len(&s), before);
    run(&mut s, "select.set", json!({"ids": [box3d]}));
    let r = run(&mut s, "assets.add3D", json!({"format": "gltf"}));
    assert_eq!(run(&mut s, "assets.list", json!({}))["assets"][0]["format3D"], "gltf");
    assert_eq!(r["added"], 1);
}

/// Without `ids`, the selected objects without a 3D effect, a group whose 3D effect is on its fill
/// (it draws nothing to export) and a 3D object inside another selected one are left out; a
/// selection with none left is refused.
#[test]
fn export_3d_object_leaves_flat_objects_in_the_selection_out() {
    let mut s = session();
    let plain = run(&mut s, "shape.rectangle", json!({"x": 10.0, "y": 100.0, "width": 40.0, "height": 30.0}))["id"].as_u64().unwrap();
    let filled = run(&mut s, "shape.rectangle", json!({"x": 10.0, "y": 200.0, "width": 40.0, "height": 30.0}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [filled]}));
    let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [group]}));
    run(&mut s, "appearance.addFill", json!({}));
    run(&mut s, "effect.apply", json!({"effect": "threeD.extrude"}));
    // `effect.apply` puts a group's 3D effect on the group itself; a file can hold one on its fill.
    s.edit("fill", |d, _| {
        let n = d.node_mut(vectorcraft_doc::NodeId(group)).unwrap();
        let fx = n.appearance.effects.remove(0);
        n.appearance.items[0].effects_mut().push(fx);
        Ok(())
    })
    .unwrap();
    run(&mut s, "select.set", json!({"ids": [plain, group]}));
    let before = undo_len(&s);
    assert!(s.execute("assets.add3D", &json!({})).is_err(), "no object with a 3D effect to export");
    assert_eq!(undo_len(&s), before);
    let inner = extruded(&mut s, 100.0, "Inner");
    let other = run(&mut s, "shape.rectangle", json!({"x": 200.0, "y": 10.0, "width": 40.0, "height": 30.0}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [inner, other]}));
    let outer = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [outer]}));
    run(&mut s, "effect.apply", json!({"effect": "threeD.extrude"}));
    run(&mut s, "select.set", json!({"ids": [plain, group, inner, outer]}));
    let r = run(&mut s, "assets.add3D", json!({}));
    assert_eq!(r["added"], 1, "{r}");
    let nodes: Vec<Value> = run(&mut s, "assets.list", json!({}))["assets"].as_array().unwrap().iter().map(|a| a["nodes"].clone()).collect();
    assert_eq!(nodes, [json!([outer])]);
    assert!(s.execute("assets.add3D", &json!({"ids": [plain, outer]})).is_err(), "ids are still refused");
}

#[test]
fn the_format_is_set_per_asset_and_only_a_change_is_an_undo_step() {
    let mut s = session();
    let a = extruded(&mut s, 10.0, "Box");
    let asset = run(&mut s, "assets.add3D", json!({"ids": [a]}))["assets"][0].as_u64().unwrap();
    let picture = run(&mut s, "assets.add", json!({"ids": [a]}))["assets"][0].as_u64().unwrap();
    let before = undo_len(&s);
    assert_eq!(run(&mut s, "assets.set3DFormat", json!({"assets": [asset], "format": "usda"}))["changed"], 0);
    assert_eq!(undo_len(&s), before, "no change, no undo step");
    assert!(s.execute("assets.set3DFormat", &json!({"assets": [asset], "format": "stl"})).is_err());
    assert!(s.execute("assets.set3DFormat", &json!({"assets": [asset]})).is_err(), "the format is required");
    assert!(s.execute("assets.set3DFormat", &json!({"assets": [picture], "format": "obj"})).is_err(), "a picture asset has no 3D format");
    assert!(s.execute("assets.set3DFormat", &json!({"assets": [12345], "format": "obj"})).is_err());
    assert_eq!(run(&mut s, "assets.set3DFormat", json!({"assets": [asset], "format": "obj"}))["changed"], 1);
    assert_eq!(undo_len(&s), before + 1);
    assert_eq!(s.doc().unwrap().doc.asset(asset).unwrap().format_3d.as_deref(), Some("obj"));
}

#[test]
fn export_3d_writes_each_format() {
    let mut s = session();
    let a = extruded(&mut s, 10.0, "Box");
    let asset = run(&mut s, "assets.add3D", json!({"ids": [a]}))["assets"][0].as_u64().unwrap();
    let cases = [("usda", vec!["Box.usda"]), ("usdz", vec!["Box.usdz"]), ("gltf", vec!["Box.gltf"]), ("obj", vec!["Box.obj", "Box.mtl"])];
    for (format, names) in cases {
        run(&mut s, "assets.set3DFormat", json!({"assets": [asset], "format": format}));
        let out = files(&run(&mut s, "assets.export3D", json!({})));
        assert_eq!(out.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), names, "{format}");
        assert!(out.iter().all(|(_, b)| !b.is_empty()), "{format}");
    }
    // The OBJ holds the box: a rectangle's front and back and four walls, two triangles each.
    let out = files(&run(&mut s, "assets.export3D", json!({})));
    let obj = String::from_utf8(out[0].1.clone()).unwrap();
    assert_eq!(obj.lines().filter(|l| l.starts_with("f ")).count(), 12);
}

#[test]
fn export_3d_numbers_files_that_would_share_a_name_and_cleans_path_characters() {
    let mut s = session();
    let a = extruded(&mut s, 10.0, "Box");
    let b = extruded(&mut s, 100.0, "box");
    let c = extruded(&mut s, 200.0, "../a:b");
    run(&mut s, "assets.add3D", json!({"ids": [a, b, c]}));
    let out = files(&run(&mut s, "assets.export3D", json!({})));
    assert_eq!(out.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Box.usda", "box-2.usda", "..-a-b.usda"]);
}

#[test]
fn picture_and_3d_assets_export_apart() {
    let mut s = session();
    let a = extruded(&mut s, 10.0, "Box");
    let three_d = run(&mut s, "assets.add3D", json!({"ids": [a]}))["assets"][0].as_u64().unwrap();
    // assets.export leaves 3D assets to assets.export3D.
    let e = s.execute("assets.export", &json!({"formats": [{"format": "png", "scale": "1x"}]})).unwrap_err().to_string();
    assert!(e.contains("no assets yet"), "{e}");
    let e = s.execute("assets.export", &json!({"assets": [three_d]})).unwrap_err().to_string();
    assert!(e.contains("assets.export3D"), "{e}");
    let e = s.execute("document.exportForScreens", &json!({"assets": [three_d]})).unwrap_err().to_string();
    assert!(e.contains("assets.export3D"), "Export for Screens refuses it too: {e}");
    let picture = run(&mut s, "assets.add", json!({"ids": [a]}))["assets"][0].as_u64().unwrap();
    let pngs = files(&run(&mut s, "assets.export", json!({"formats": [{"format": "png", "scale": "1x"}]})));
    assert_eq!(pngs.len(), 1);
    assert!(s.execute("assets.export3D", &json!({"assets": [picture]})).is_err());
}

#[test]
fn export_3d_needs_3d_assets() {
    let mut s = session();
    assert!(s.execute("assets.export3D", &json!({})).is_err());
    assert!(s.execute("assets.export3D", &json!({"assets": [77]})).is_err());
    assert!(s.execute("assets.export3D", &json!({"assets": "all"})).is_err());
}

#[test]
fn bad_3d_params_are_refused() {
    let mut s = session();
    let a = extruded(&mut s, 10.0, "Box");
    assert!(s.execute("assets.add3D", &json!({"ids": [a], "format": null})).is_err(), "a given format must be a format");
    run(&mut s, "assets.add3D", json!({"ids": [a]}));
    assert!(s.execute("assets.export3D", &json!({"folder": 123})).is_err());
    assert!(s.execute("assets.export3D", &json!({"zip": "true"})).is_err());
}

#[test]
fn an_asset_whose_object_lost_its_effect_is_refused_at_export() {
    let mut s = session();
    let a = extruded(&mut s, 10.0, "Box");
    run(&mut s, "assets.add3D", json!({"ids": [a]}));
    run(&mut s, "select.set", json!({"ids": [a]}));
    run(&mut s, "effect.remove", json!({"index": 0}));
    let e = s.execute("assets.export3D", &json!({})).unwrap_err().to_string();
    assert!(e.contains("Box"), "{e}");
}

#[test]
fn export_3d_writes_into_a_folder_or_one_zip() {
    let dir = std::env::temp_dir().join(format!("vc-assets-3d-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let folder = dir.to_string_lossy().replace('\\', "/");
    let mut s = session();
    let a = extruded(&mut s, 10.0, "Box");
    let asset = run(&mut s, "assets.add3D", json!({"ids": [a], "format": "obj"}))["assets"][0].as_u64().unwrap();
    let r = run(&mut s, "assets.export3D", json!({"folder": folder}));
    assert_eq!(r["files"], json!([format!("{folder}/Box.obj"), format!("{folder}/Box.mtl")]));
    assert!(dir.join("Box.obj").is_file() && dir.join("Box.mtl").is_file());
    let zip = run(&mut s, "assets.export3D", json!({"assets": [asset], "zip": true}));
    assert_eq!(zip["files"], json!(["Box.obj", "Box.mtl"]));
    assert!(zip["name"].as_str().unwrap().ends_with("-3D.zip"), "{}", zip["name"]);
    // A picture ZIP and a 3D ZIP in one folder are two files.
    run(&mut s, "assets.add", json!({"ids": [a]}));
    let pictures = run(&mut s, "assets.export", json!({"formats": [{"format": "png", "scale": "1x"}], "folder": folder, "zip": true}));
    let meshes = run(&mut s, "assets.export3D", json!({"folder": folder, "zip": true}));
    let (p, m) = (pictures["path"].as_str().unwrap(), meshes["path"].as_str().unwrap());
    assert_ne!(p, m);
    assert!(std::path::Path::new(p).is_file() && std::path::Path::new(m).is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A blue 100 × 100 square extruded straight on, with a red 10 × 20 graphic "Mark" mapped onto its
/// front at its center and onto its back 30 pt to the right (as the back is seen from behind),
/// collected as a 3D asset in `format`.
fn mapped(format: &str) -> (Session, u64) {
    let mut s = session();
    let mark = run(&mut s, "path.create", json!({"d": "M300 300L310 300L310 320L300 320Z"}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "threeD.addGraphic", json!({"name": "Mark", "ids": [mark]}));
    let id = run(&mut s, "path.create", json!({"d": "M100 100L200 100L200 200L100 200Z"}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#0000ff"}));
    run(&mut s, "effect.apply", json!({"effect": "threeD.extrude", "params": {"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "depth": 20.0}}));
    run(&mut s, "threeD.mapGraphic", json!({"symbol": "Mark", "ids": [id]}));
    run(&mut s, "threeD.mapGraphic", json!({"symbol": "Mark", "face": "back", "x": 30.0, "ids": [id]}));
    run(&mut s, "layer.setProps", json!({"id": id, "name": "Box"}));
    let asset = run(&mut s, "assets.add3D", json!({"ids": [id], "format": format}))["assets"][0].as_u64().unwrap();
    (s, asset)
}

/// The color of pixel `(x, y)` of PNG `png`.
fn pixel(png: &[u8], x: u32, y: u32) -> [u8; 4] {
    image::load_from_memory(png).unwrap().to_rgba8().get_pixel(x, y).0
}

fn is_red(p: [u8; 4]) -> bool {
    p[0] > 200 && p[1] < 50 && p[2] < 50 && p[3] == 255
}

fn is_blue(p: [u8; 4]) -> bool {
    p[0] < 50 && p[1] < 50 && p[2] > 200 && p[3] == 255
}

#[test]
fn export_3d_paints_mapped_graphics_on_their_caps_in_every_format() {
    for (format, names) in [
        ("usda", vec!["Box.usda", "Box-texture-1.png", "Box-texture-2.png"]),
        ("usdz", vec!["Box.usdz"]),
        ("gltf", vec!["Box.gltf"]),
        ("obj", vec!["Box.obj", "Box.mtl", "Box-texture-1.png", "Box-texture-2.png"]),
    ] {
        let (mut s, _) = mapped(format);
        let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
        assert_eq!(out.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), names, "{format}");
    }
    // The front's picture: the cap's 100 pt across 128 pixels, blue with the red graphic at the
    // middle; the back's: the graphic 30 pt to the right as seen from behind, which is to the left
    // in the art's plane.
    let (mut s, _) = mapped("usda");
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    let (front, back) = (&out[1].1, &out[2].1);
    assert_eq!(image::load_from_memory(front).unwrap().to_rgba8().dimensions(), (128, 128));
    assert!(is_red(pixel(front, 64, 64)) && is_blue(pixel(front, 2, 2)) && is_blue(pixel(front, 64, 10)));
    let at = |pt: f64| (pt * 1.28) as u32;
    assert!(is_red(pixel(back, at(20.0), 64)) && is_blue(pixel(back, 64, 64)), "{:?}", pixel(back, 64, 64));
    // The USDA's front cap shows the front picture through st, up from the picture's bottom.
    let usda = String::from_utf8(out[0].1.clone()).unwrap();
    assert_eq!(usda.matches("UsdUVTexture").count(), 2);
    assert_eq!(usda.matches("def Mesh").count(), 3, "the walls, the front cap and the back cap");
    assert_eq!(usda.matches("texCoord2f[] primvars:st").count(), 3, "every mesh carries texture coordinates");
    // glTF holds both pictures, and a cap's coordinates stay inside its picture.
    let (mut s, _) = mapped("gltf");
    let out = files(&run(&mut s, "assets.export3D", json!({})));
    let g: Value = serde_json::from_slice(&out[0].1).unwrap();
    assert_eq!(g["images"].as_array().map(Vec::len), Some(2));
    let png = vectorcraft_format::base64_decode(g["images"][0]["uri"].as_str().unwrap().split(',').nth(1).unwrap()).unwrap();
    assert_eq!(image::load_from_memory(&png).unwrap().to_rgba8().dimensions(), (1024, 1024), "1024 pixels by default");
}

/// A blue 100 × 100 square revolved straight on about its left edge with `params`, with the red
/// 10 × 20 graphic "Mark" mapped onto its side `x` pt from the middle, collected as a 3D asset named
/// "Ball" in `format`.
fn revolved(format: &str, params: Value, x: f64) -> (Session, u64) {
    let mut s = session();
    let mark = run(&mut s, "path.create", json!({"d": "M300 300L310 300L310 320L300 320Z"}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "threeD.addGraphic", json!({"name": "Mark", "ids": [mark]}));
    let id = run(&mut s, "path.create", json!({"d": "M100 100L200 100L200 200L100 200Z"}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#0000ff"}));
    let mut p = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0});
    p.as_object_mut().unwrap().extend(params.as_object().unwrap().clone());
    run(&mut s, "effect.apply", json!({"effect": "threeD.revolve", "params": p}));
    run(&mut s, "threeD.mapGraphic", json!({"symbol": "Mark", "x": x, "ids": [id]}));
    run(&mut s, "layer.setProps", json!({"id": id, "name": "Ball"}));
    let asset = run(&mut s, "assets.add3D", json!({"ids": [id], "format": format}))["assets"][0].as_u64().unwrap();
    (s, asset)
}

#[test]
fn export_3d_paints_graphics_mapped_onto_a_revolves_side_in_every_format() {
    for (format, names) in [
        ("usda", vec!["Ball.usda", "Ball-texture-1.png"]),
        ("usdz", vec!["Ball.usdz"]),
        ("gltf", vec!["Ball.gltf"]),
        ("obj", vec!["Ball.obj", "Ball.mtl", "Ball-texture-1.png"]),
    ] {
        let (mut s, _) = revolved(format, json!({}), 0.0);
        let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
        assert_eq!(out.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), names, "{format}");
    }
    // The side unrolled is 200π around the axis (the square's far edge is 100 from it) by 300
    // along the profile (its edge on the axis sweeps nothing): 512 × 245 pixels, blue with the red
    // graphic at the middle.
    let (mut s, _) = revolved("usda", json!({}), 0.0);
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 512})));
    let picture = &out[1].1;
    let scale = 512.0 / (200.0 * std::f64::consts::PI);
    assert_eq!(image::load_from_memory(picture).unwrap().to_rgba8().dimensions(), (512, (300.0 * scale).ceil() as u32));
    let middle = (150.0 * scale) as u32;
    assert!(is_red(pixel(picture, 256, middle)) && is_blue(pixel(picture, 10, 10)), "{:?}", pixel(picture, 256, middle));
    let usda = String::from_utf8(out[0].1.clone()).unwrap();
    assert_eq!((usda.matches("def Mesh").count(), usda.matches("UsdUVTexture").count()), (1, 1), "the side is the only face");
    // Moved 50 pt around the axis, the graphic moves as far across the picture.
    let (mut s, _) = revolved("usda", json!({}), 50.0);
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 512})));
    let moved = (256.0 + 50.0 * scale).round() as u32;
    assert!(is_red(pixel(&out[1].1, moved, middle)) && is_blue(pixel(&out[1].1, 256, middle)));
    // An OBJ's texture coordinates stay inside the picture, as OBJ reads them (up from its bottom).
    let (mut s, _) = revolved("obj", json!({}), 0.0);
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    let obj = String::from_utf8(out[0].1.clone()).unwrap();
    let vt: Vec<f64> = obj.lines().filter_map(|l| l.strip_prefix("vt ")).flat_map(|l| l.split(' ').map(|v| v.parse::<f64>().unwrap())).collect();
    assert!(!vt.is_empty() && vt.iter().all(|v| (-1e-9..=1.0 + 1e-9).contains(v)), "{vt:?}");
    assert!(String::from_utf8(out[1].1.clone()).unwrap().contains("map_Kd -clamp on Ball-texture-1.png"));
    // glTF embeds the picture, and the side's coordinates are its TEXCOORD_0.
    let (mut s, _) = revolved("gltf", json!({}), 0.0);
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    let g: Value = serde_json::from_slice(&out[0].1).unwrap();
    assert_eq!(g["images"].as_array().map(Vec::len), Some(1));
    assert!(g["meshes"].as_array().unwrap().iter().any(|m| !m["primitives"][0]["attributes"]["TEXCOORD_0"].is_null()));
}

/// A blue 100 × 100 square extruded 40 pt straight on, with the red 10 × 20 graphic "Mark" mapped
/// onto its side `x` pt clockwise from its top's middle, collected as a 3D asset named "Box" in
/// `format`.
fn wrapped(format: &str, x: f64) -> (Session, u64) {
    let (mut s, asset) = mapped(format);
    let id = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0].0;
    run(&mut s, "select.set", json!({"ids": [id]}));
    let side = json!([{"symbol": "Mark", "face": "side", "x": x}]);
    run(&mut s, "effect.setParams", json!({"index": 0, "params": {"depth": 40.0, "graphics": side}}));
    (s, asset)
}

/// The meshes of the object of 3D asset `asset`.
fn meshes_of(s: &Session, asset: u64) -> Vec<vectorcraft_render::effects::SolidMesh> {
    let d = &s.doc().unwrap().doc;
    vectorcraft_render::effects::three_d_meshes_in(Some(d), d.node(d.asset(asset).unwrap().nodes[0]).unwrap()).unwrap()
}

#[test]
fn export_3d_paints_graphics_mapped_onto_an_extrudes_side_in_every_format() {
    for (format, names) in [
        ("usda", vec!["Box.usda", "Box-texture-1.png"]),
        ("usdz", vec!["Box.usdz"]),
        ("gltf", vec!["Box.gltf"]),
        ("obj", vec!["Box.obj", "Box.mtl", "Box-texture-1.png"]),
    ] {
        let (mut s, _) = wrapped(format, 0.0);
        let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
        assert_eq!(out.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), names, "{format}");
    }
    // The side unrolled is 400 pt around the outline by the 40 pt of the walls: 512 × 52 pixels,
    // blue with the red graphic at its place around the outline, half way across the walls.
    let scale: f64 = 512.0 / 400.0;
    let middle = (20.0 * scale) as u32;
    for x in [0.0, 100.0] {
        let (mut s, asset) = wrapped("usda", x);
        let parts = meshes_of(&s, asset);
        let frame = parts[1].graphics.as_ref().unwrap().art_bounds().unwrap();
        let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 512})));
        let picture = &out[1].1;
        assert_eq!(image::load_from_memory(picture).unwrap().to_rgba8().dimensions(), (512, (40.0 * scale).ceil() as u32));
        let at = |x: f64| pixel(picture, ((x - frame.x0) * scale) as u32, middle);
        assert!(is_red(at(x)) && is_blue(at(x - 20.0)) && is_blue(at(x + 20.0)), "{x}: {:?}", at(x));
        let usda = String::from_utf8(out[0].1.clone()).unwrap();
        assert_eq!((usda.matches("def Mesh").count(), usda.matches("UsdUVTexture").count()), (2, 1), "the caps and the side");
    }
    // An OBJ's texture coordinates stay inside the picture, and its material shows it.
    let (mut s, _) = wrapped("obj", 0.0);
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    let obj = String::from_utf8(out[0].1.clone()).unwrap();
    let vt: Vec<f64> = obj.lines().filter_map(|l| l.strip_prefix("vt ")).flat_map(|l| l.split(' ').map(|v| v.parse::<f64>().unwrap())).collect();
    assert!(!vt.is_empty());
    for v in &vt {
        assert!((-1e-9..=1.0 + 1e-9).contains(v), "{v}");
    }
    assert!(String::from_utf8(out[1].1.clone()).unwrap().contains("map_Kd -clamp on Box-texture-1.png"));
    // glTF embeds the picture, and USDZ stores it after the layer.
    let (mut s, _) = wrapped("gltf", 0.0);
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    let g: Value = serde_json::from_slice(&out[0].1).unwrap();
    let parts = &g["meshes"][0]["primitives"];
    assert_eq!((g["images"].as_array().map(Vec::len), parts.as_array().map(Vec::len)), (Some(1), Some(2)));
    let (mut s, _) = wrapped("usdz", 0.0);
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    assert!(out[0].1.windows(4).any(|w| w == b"\x89PNG"));
}

/// The picture of the side with graphics of the object of 3D asset `asset`, 128 pixels long.
fn side_picture(s: &Session, asset: u64) -> Vec<u8> {
    let parts = meshes_of(s, asset);
    let side = parts.iter().position(|p| p.graphics.as_ref().is_some_and(|g| g.unrolled)).unwrap();
    let (budget, reads) = (&mut TextureBudget::default(), &mut crate::cmd::fileio::TextureReads::default());
    let made = crate::cmd::fileio::textures(&s.doc().unwrap().doc, &parts, 128, budget, reads).unwrap();
    made[side].as_ref().unwrap().png.to_vec()
}

/// The size of PNG `png` in pixels.
fn size_of(png: &[u8]) -> (u32, u32) {
    image::load_from_memory(png).unwrap().to_rgba8().dimensions()
}

/// The colors at the two ends of the top of the side's picture ([`side_picture`]), away from the
/// graphic.
fn side_ends(s: &Session, asset: u64) -> [[u8; 4]; 2] {
    let picture = side_picture(s, asset);
    let (w, _) = size_of(&picture);
    [pixel(&picture, 2, 1), pixel(&picture, w - 3, 1)]
}

/// What the side with graphics of the object of 3D asset `asset` shows of its paint, next to the
/// same side exported without the graphics.
#[derive(Debug)]
struct Compared {
    /// The places compared, spread over every triangle of the side and beside the red graphic.
    places: usize,
    /// The most that a channel, premultiplied, differs at one of them.
    most: u8,
    /// The least and the most of the green channel at them.
    green: (u8, u8),
    /// The pixels in which the graphic shows.
    graphic: usize,
}

/// The values at `t`, the corners of a triangle, mixed by `weights`.
fn mixed<const N: usize>(values: &[[f64; N]], t: &[u32; 3], weights: [f64; 3]) -> [f64; N] {
    std::array::from_fn(|k| t.iter().zip(weights).map(|(i, w)| values[*i as usize][k] * w).sum())
}

/// The weights of the corners of the triangle with sides `u` and `v` from its first corner at the
/// point `p` from that corner, and how far `p` lies past its edges, as a share of them, or off its
/// plane, in points, whichever is more. `None` for a triangle without an area.
fn weights_at(u: [f64; 3], v: [f64; 3], p: [f64; 3]) -> Option<([f64; 3], f64)> {
    let dot = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let (uu, uv, vv, up, vp) = (dot(u, u), dot(u, v), dot(v, v), dot(u, p), dot(v, p));
    let size = uu * vv - uv * uv;
    if size < 1e-9 {
        return None;
    }
    let (b, c) = ((vv * up - uv * vp) / size, (uu * vp - uv * up) / size);
    let weights = [1.0 - b - c, b, c];
    let off: [f64; 3] = std::array::from_fn(|k| p[k] - b * u[k] - c * v[k]);
    let past = -weights.iter().copied().fold(0.0, f64::min);
    Some((weights, past.max(dot(off, off).sqrt())))
}

/// [`Compared`] for a side whose paint has no red. The meshes are those the files hold, with the
/// facets of a bevel under Map Art divided.
fn compared(s: &Session, asset: u64) -> Compared {
    let parts = meshes_of(s, asset);
    let side = parts.iter().position(|p| p.graphics.as_ref().is_some_and(|g| g.unrolled)).unwrap();
    let mut plain = parts.clone();
    plain[side].graphics = None;
    let written = |mut parts: Vec<vectorcraft_render::effects::SolidMesh>| {
        let (budget, reads) = (&mut TextureBudget::default(), &mut crate::cmd::fileio::TextureReads::default());
        let mut made = crate::cmd::fileio::textures(&s.doc().unwrap().doc, &parts, 512, budget, reads).unwrap();
        let mapped = made.iter_mut().map(|t| t.as_mut().filter(|t| t.map_art).map(|t| &mut t.uv));
        vectorcraft_render::effects::divide_mapped(&mut parts, mapped);
        let made = made[side].clone().unwrap();
        (image::load_from_memory(&made.png).unwrap().to_rgba8(), made.uv, parts.swap_remove(side).mesh)
    };
    let ((image, uv, mesh), (own_image, own_uv, own_mesh)) = (written(parts), written(plain));
    // The premultiplied color at a place of a picture.
    let at = |image: &image::RgbaImage, [u, v]: [f64; 2]| {
        let pixel = |v: f64, side: u32| ((v * f64::from(side)) as u32).min(side - 1);
        let [r, g, b, a] = image.get_pixel(pixel(u, image.width()), pixel(v, image.height())).0;
        [r, g, b, 255].map(|v| (u32::from(v) * u32::from(a) / 255) as u8)
    };
    // The triangle of the whole mesh at a position of a divided one, and the weights of its corners.
    let whole = |p: [f64; 3]| {
        let found = own_mesh.triangles.iter().filter_map(|t| {
            let [a, b, c] = t.map(|i| own_mesh.positions[i as usize]);
            let from = |q: [f64; 3]| [q[0] - a[0], q[1] - a[1], q[2] - a[2]];
            Some((weights_at(from(b), from(c), from(p))?, t))
        });
        let ((weights, past), t) = found.min_by(|((_, a), _), ((_, b), _)| a.total_cmp(b)).unwrap();
        assert!(past < 1e-3, "{p:?} is not on the side");
        (t, weights)
    };
    let divided = mesh.triangles.len() != own_mesh.triangles.len();
    let graphic = image.pixels().filter(|p| p.0[0] > 200 && p.0[1] < 50 && p.0[2] < 50).count();
    let mut out = Compared { places: 0, most: 0, green: (255, 0), graphic };
    for (k, t) in mesh.triangles.iter().enumerate() {
        for (i, j) in (1..8).flat_map(|i| (1..9 - i).map(move |j| (i, j))) {
            let (a, b) = (f64::from(i) / 9.0, f64::from(j) / 9.0);
            let weights = [a, b, 1.0 - a - b];
            let (own, own_weights) = if divided { whole(mixed(&mesh.positions, t, weights)) } else { (&own_mesh.triangles[k], weights) };
            let (found, own) = (at(&image, mixed(&uv, t, weights)), at(&own_image, mixed(&own_uv, own, own_weights)));
            if found[0] > 8 {
                continue;
            }
            out.places += 1;
            out.most = found.iter().zip(own).map(|(a, b)| a.abs_diff(b)).fold(out.most, u8::max);
            out.green = (out.green.0.min(found[1]), out.green.1.max(found[1]));
        }
    }
    out
}

/// The gradient of a side lies under its graphics where it lies without them: on the walls and the
/// bevels of an extrusion, on a twisted and tapered one, on Revolve's side and under Map Art, for
/// each kind of gradient, transparent stops included.
#[test]
fn the_gradient_under_a_sides_graphics_lies_as_it_does_without_them() {
    let across = json!({"kind": "linear", "angle": 45, "stops": [{"offset": 0, "color": "#00ff00"}, {"offset": 1, "color": "#0000ff"}]});
    let faded = json!({"kind": "linear", "angle": 45, "stops": [{"offset": 0, "color": "#00ff00"}, {"offset": 1, "color": "#0000ff", "opacity": 0}]});
    let radial = json!({"kind": "radial", "stops": [{"offset": 0, "color": "#0000ff"}, {"offset": 1, "color": "#00ff00"}]});
    // From one color to the other over 20 pt in the middle of the art.
    let steep = json!({"kind": "linear", "stops": [{"offset": 0.4, "color": "#00ff00"}, {"offset": 0.6, "color": "#0000ff"}]});
    let contour = contour_from("#00ff00");
    let extrude = |params: Value| {
        let (mut s, asset) = wrapped("usda", 0.0);
        run(&mut s, "effect.setParams", json!({"index": 0, "params": params}));
        (s, asset)
    };
    let bevel = json!({"bevel": "classic", "bevelWidth": 10, "bevelHeight": 10});
    let on = |surface: u32| json!({"bevel": "classic", "bevelHeight": 10, "mapArt": [{"surface": surface, "symbol": "Mark"}]});
    for (what, (mut s, asset)) in [
        ("walls", wrapped("usda", 0.0)),
        ("walls and bevels", extrude(bevel)),
        ("twisted and tapered", extrude(json!({"twist": 60, "taper": 50}))),
        ("revolved", revolved("usda", json!({}), 0.0)),
        ("mapped wall", classic("usda", on(3))),
        ("mapped bevel", classic("usda", on(7))),
    ] {
        for (kind, gradient) in [("across", &across), ("steep", &steep), ("faded", &faded), ("radial", &radial), ("contour", &contour)] {
            fill_with_gradient(&mut s, asset, gradient.clone());
            let found = compared(&s, asset);
            // The steep gradient changes by 13 levels a point.
            let most = if kind == "steep" { 40 } else { 24 };
            assert!(found.places >= 28 && found.most <= most, "{what} {kind}: {found:?}");
            // The graphic shows, and under a gradient across the art more than one color does.
            assert!(kind == "faded" || found.graphic > 50, "{what} {kind}: {found:?}");
            assert!(kind != "across" || found.green.1 > found.green.0.saturating_add(60), "{what} {kind}: {found:?}");
            let reply = run(&mut s, "assets.export3D", json!({"textureSize": 128}));
            assert!(reply["warnings"].is_null(), "{what} {kind}: {}", reply["warnings"]);
        }
    }
}

/// A pattern lies under a side's graphics too, its gaps clear: bars from 120 to 140 pt and from 160
/// to 180 pt across the art, which the side's top wall shows from 100 to 200 pt.
#[test]
fn the_pattern_under_a_sides_graphics_keeps_its_bars_and_gaps() {
    let (mut s, asset) = wrapped("usda", 0.0);
    fill_with_bars(&mut s, asset);
    let picture = side_picture(&s, asset);
    assert_eq!(size_of(&picture), (128, 13));
    // The side is 400 pt around, from the middle of its bottom wall, so the top wall starts at 150 pt.
    let at = |art: f64| pixel(&picture, ((art + 50.0) * 0.32) as u32, 1);
    for (art, bar) in [(110.0, false), (130.0, true), (150.0, false), (170.0, true), (190.0, false)] {
        let found = at(art);
        assert!(if bar { is_red(found) } else { found[3] == 0 }, "{art}: {found:?}");
    }
    // The left wall is made of the art at 100 pt, where a bar ends, and the right wall of the art at
    // 200 pt, where one starts: each shows the gap inside the art, and nothing of the bar past it.
    let walls = [32, 96].map(|x| pixel(&picture, x, 1)[3]);
    assert!(walls[0] < 40 && walls[1] < 40, "{walls:?}");
    let graphic = pixel(&picture, 64, 6);
    assert!(is_red(graphic), "{graphic:?}");
    let reply = run(&mut s, "assets.export3D", json!({"textureSize": 128}));
    assert!(reply["warnings"].is_null(), "{}", reply["warnings"]);
}

/// The paint under a side's graphics counts toward the limits of gradients and patterns: past the
/// pixels or the steps, and in an export made again without them, the graphics lie over the side's
/// one color, and the budget tells that a gradient went without a picture.
#[test]
fn a_sides_gradient_past_the_limits_is_one_color_under_its_graphics() {
    let (mut s, asset) = wrapped("usda", 0.0);
    fill_with_gradient(&mut s, asset, red_to_blue());
    let d = &s.doc().unwrap().doc;
    // The side alone, without the caps' picture.
    let parts: Vec<_> = meshes_of(&s, asset).into_iter().filter(|p| p.graphics.as_ref().is_some_and(|g| g.unrolled)).collect();
    let make = |mut budget: TextureBudget| {
        let made = crate::cmd::fileio::textures(d, &parts, 128, &mut budget, &mut crate::cmd::fileio::TextureReads::default()).unwrap();
        let picture = made[0].as_ref().unwrap().png.clone();
        // Near the start and the end of the top wall, then on the graphic.
        ([50, 77, 64].map(|x| pixel(&picture, x, if x == 64 { 6 } else { 1 })), budget)
    };
    let ([start, end, graphic], budget) = make(TextureBudget::default());
    assert!(is_red(start) && is_blue(end) && is_red(graphic), "{start:?} {end:?} {graphic:?}");
    assert!(!budget.plain && !budget.averaged && budget.steps > 0);
    let side = 128 * 13;
    assert!(budget.painted.0 > side, "the side laid out and the flat paint: {:?}", budget.painted);
    assert_eq!(budget.pixels, side, "only the side's own picture is in a file");
    let half = crate::cmd::fileio::MAX_TEXTURE_PIXELS / 2;
    let fits = make(TextureBudget { painted: (half - budget.painted.0, 0), ..Default::default() }).1;
    assert_eq!((fits.plain, fits.painted.0), (false, half));
    let past = half - budget.painted.0 + 1;
    for (what, limits) in [
        ("pixels", TextureBudget { painted: (past, 0), ..Default::default() }),
        ("steps", TextureBudget { steps: u64::MAX, ..Default::default() }),
        ("made again", TextureBudget { colors_only: true, ..Default::default() }),
    ] {
        let ([start, end, graphic], budget) = make(limits);
        assert!(start == end && !is_red(start) && !is_blue(start) && is_red(graphic), "{what}: {start:?} {end:?} {graphic:?}");
        assert_eq!((budget.plain, budget.averaged, budget.pixels), (true, false, side), "{what}");
    }
}

/// Walls of one size with the same map show different parts of a gradient, so each has a picture of
/// its own. In one color, past the limits or in an export made again without gradients, they share one.
#[test]
fn equal_mapped_walls_in_a_gradient_have_their_own_pictures() {
    let walls = json!([{"surface": 3, "symbol": "Mark"}, {"surface": 5, "symbol": "Mark"}]);
    let (mut s, asset) = classic("usda", json!({"mapArt": walls}));
    let mut gradient = red_to_blue();
    gradient["angle"] = json!(45);
    fill_with_gradient(&mut s, asset, gradient);
    let parts = meshes_of(&s, asset);
    let make = |mut budget: TextureBudget| {
        let budget = &mut budget;
        let reads = &mut crate::cmd::fileio::TextureReads::default();
        let made = crate::cmd::fileio::textures(&s.doc().unwrap().doc, &parts, 128, budget, reads).unwrap();
        let walls: Vec<_> = made.iter().flatten().filter(|t| t.map_art).map(|t| t.png.clone()).collect();
        assert_eq!(walls.len(), 2);
        let size = size_of(&walls[0]);
        (walls[0] == walls[1], budget.plain, budget.pixels, u64::from(size.0) * u64::from(size.1))
    };
    let (equal, plain, ..) = make(TextureBudget::default());
    assert_eq!((equal, plain), (false, false));
    let (equal, plain, pixels, one) = make(TextureBudget { colors_only: true, ..Default::default() });
    assert_eq!((equal, plain, pixels), (true, true, one));
    // The caps' gradient has its picture; the walls' passes the limit.
    let (equal, plain, pixels, one) = make(TextureBudget { steps: u64::MAX, ..Default::default() });
    assert_eq!((equal, plain, pixels), (true, true, 128 * 128 + one));
}

/// The canvas draws a side's graphics within its surface, which takes the opacity of the fill as
/// one: the graphic and the side around it are equally clear.
#[test]
fn a_sides_picture_takes_the_opacity_of_the_fill_once() {
    for ((mut s, asset), name) in [(wrapped("usda", 0.0), "extrude"), (revolved("usda", json!({}), 0.0), "revolve")] {
        let d = &s.doc().unwrap().doc;
        let id = d.asset(asset).unwrap().nodes[0];
        let fill = d.node(id).unwrap().appearance.items.iter().position(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "transparency.set", json!({"item": fill, "opacity": 50}));
        let picture = image::load_from_memory(&side_picture(&s, asset)).unwrap().to_rgba8();
        let (mut red, mut blue) = (0, 0);
        for p in picture.pixels() {
            let [r, _, b, a] = p.0;
            assert!((120..=135).contains(&a), "{name}: {p:?}");
            red += usize::from(r > 200 && b < 50);
            blue += usize::from(b > 200 && r < 50);
        }
        assert!(red > 0 && blue > 0, "{name}: {red} {blue}");
    }
}

/// A graphic whose bounds overlap the side but whose filled area lies past its corner does not show
/// on it: the side has the picture of its gradient alone, 100 × 100 pt of art, and not the one of the
/// side laid out flat, 400 × 40 pt.
#[test]
fn a_side_keeps_its_gradient_beside_a_graphic_past_its_corner() {
    let (mut s, asset) = wrapped("usda", 0.0);
    let id = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0].0;
    // The half of a 10 × 10 square toward its bottom right corner.
    let half = run(&mut s, "path.create", json!({"d": "M310 300L310 310L300 310Z"}))["id"].clone();
    run(&mut s, "threeD.addGraphic", json!({"name": "Half", "ids": [half]}));
    fill_with_gradient(&mut s, asset, red_to_blue());
    let side = meshes_of(&s, asset).iter().find_map(|p| p.graphics.as_ref()?.art_bounds()).unwrap();
    // The side's bottom right corner is 3 pt into the square's bounds, then 7 pt.
    for (past, shows) in [(2.0, false), (-2.0, true)] {
        let graphic = json!([{"symbol": "Half", "face": "side", "x": side.x1 + past, "y": side.y1 + past}]);
        run(&mut s, "select.set", json!({"ids": [id]}));
        run(&mut s, "effect.setParams", json!({"index": 0, "params": {"graphics": graphic}}));
        assert_eq!(size_of(&side_picture(&s, asset)), if shows { (128, 13) } else { (128, 128) }, "{past}");
    }
}

/// The side of a solid with a gradient has a picture of its own, laid out flat, only under graphics
/// that it shows. It has the picture of the gradient alone when it shows none: each lies past the
/// side, or its symbol is gone. The ends of a side laid out flat meet, so their colors are close.
#[test]
fn a_side_is_laid_out_flat_only_under_graphics_that_show_on_it() {
    for ((mut s, asset), face) in [(wrapped("usda", 0.0), "side"), (revolved("usda", json!({}), 0.0), "front")] {
        fill_with_gradient(&mut s, asset, red_to_blue());
        let [a, b] = side_ends(&s, asset);
        let apart = a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max();
        assert!(apart.is_some_and(|apart| apart <= 60), "{face}: {a:?} {b:?}");
        let away = json!([{"symbol": "Mark", "face": face, "y": 5000.0}]);
        run(&mut s, "effect.setParams", json!({"index": 0, "params": {"graphics": away}}));
        let [a, b] = side_ends(&s, asset);
        assert!(is_red(a) && is_blue(b), "{face}: {a:?} {b:?}");
        let shown = json!([{"symbol": "Mark", "face": face}]);
        run(&mut s, "effect.setParams", json!({"index": 0, "params": {"graphics": shown}}));
        run(&mut s, "symbol.delete", json!({"name": "Mark"}));
        let [a, b] = side_ends(&s, asset);
        assert!(is_red(a) && is_blue(b), "{face}: {a:?} {b:?}");
    }
}

/// Art that draws nothing does not show on a side: a fill with no opacity and a gradient that is
/// clear all over leave the side its gradient, as a graphic and as Map Art, though they lie on it.
#[test]
fn a_side_keeps_its_gradient_under_art_that_draws_nothing() {
    let on_side = |symbol: &str| json!({"graphics": [{"symbol": symbol, "face": "side"}]});
    let on_wall = |symbol: &str| json!({"mapArt": [{"surface": 3, "symbol": symbol}]});
    for ((mut s, asset), wall) in [(wrapped("usda", 0.0), false), (classic("usda", json!({})), true)] {
        let clear = json!({"stops": [{"offset": 0, "color": "#ff0000", "opacity": 0}, {"offset": 1, "color": "#ff0000", "opacity": 0}]});
        for (name, fill) in [("Clear", json!({"gradient": clear})), ("Faint", json!({"color": "#ff0000"}))] {
            let art = run(&mut s, "path.create", json!({"d": "M300 300L310 300L310 310L300 310Z"}))["id"].as_u64().unwrap();
            run(&mut s, "paint.setFill", fill);
            if name == "Faint" {
                let node = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(art)).unwrap();
                let item = node.appearance.items.iter().position(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
                run(&mut s, "transparency.set", json!({"item": item, "opacity": 0}));
            }
            run(&mut s, "threeD.addGraphic", json!({"name": name, "ids": [art]}));
        }
        // It runs across the diagonal, so it changes along every wall.
        let mut gradient = red_to_blue();
        gradient["angle"] = json!(45);
        fill_with_gradient(&mut s, asset, gradient);
        for (symbol, shows) in [("Mark", true), ("Faint", false), ("Clear", false)] {
            let params = if wall { on_wall(symbol) } else { on_side(symbol) };
            run(&mut s, "effect.setParams", json!({"index": 0, "params": params}));
            // Under art that shows, the picture is the side laid out flat: all four walls, 400 × 40 pt,
            // or the one wall, 100 × 40 pt. The picture of the gradient alone is the square's, and a
            // wall's is one pixel high: the wall is a line in the art.
            let picture = side_picture(&s, asset);
            let want = match (shows, wall) {
                (true, false) => (128, 13),
                (true, true) => (128, 52),
                (false, false) => (128, 128),
                (false, true) => (128, 1),
            };
            assert_eq!(size_of(&picture), want, "{params}");
            let ends = [2, 125].map(|x| pixel(&picture, x, 0));
            assert!(shows && !wall || ends[0] != ends[1], "{params}: {ends:?}");
        }
    }
}

/// The picture of the side counts its pixels before it is drawn, and one pixel too many refuses the
/// export.
#[test]
fn the_texture_of_an_extrudes_side_counts_against_the_pixels_of_one_export() {
    let (s, asset) = wrapped("gltf", 0.0);
    let d = &s.doc().unwrap().doc;
    let parts = meshes_of(&s, asset);
    let make = |pixels: u64| {
        let mut budget = TextureBudget { pixels, ..Default::default() };
        let made = crate::cmd::fileio::textures(d, &parts, 512, &mut budget, &mut crate::cmd::fileio::TextureReads::default());
        (made.map(|made| made.iter().map(Option::is_some).collect::<Vec<_>>()), budget.pixels)
    };
    let max = crate::cmd::fileio::MAX_TEXTURE_PIXELS;
    let (made, picture) = make(0);
    assert!(made == Ok(vec![false, true]) && picture > 0, "the caps have no picture");
    assert_eq!(make(max - picture), (made, max));
    let (refused, _) = make(max - picture + 1);
    assert!(refused.unwrap_err().contains("textureSize"));
}

/// The object of [`mapped`] with Extrude & Bevel (Classic) 40 pt deep in place of its effect, seen
/// straight on, with `params` over it.
fn classic(format: &str, params: Value) -> (Session, u64) {
    let (mut s, asset) = mapped(format);
    let id = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0].0;
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "effect.remove", json!({"index": 0}));
    let mut p = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "depth": 40.0});
    p.as_object_mut().unwrap().extend(params.as_object().unwrap().clone());
    run(&mut s, "effect.apply", json!({"effect": "threeD.classicExtrude", "params": p}));
    (s, asset)
}

/// Map Art on the front, the back and a wall is a picture on a mesh of each surface, in every format.
#[test]
fn export_3d_paints_map_art_on_the_surfaces_of_a_classic_solid_in_every_format() {
    let maps = json!({"mapArt": [{"surface": 1, "symbol": "Mark"}, {"surface": 2, "symbol": "Mark", "x": 30}, {"surface": 3, "symbol": "Mark"}]});
    for (format, names) in [
        ("usda", vec!["Box.usda", "Box-texture-1.png", "Box-texture-2.png", "Box-texture-3.png"]),
        ("usdz", vec!["Box.usdz"]),
        ("gltf", vec!["Box.gltf"]),
        ("obj", vec!["Box.obj", "Box.mtl", "Box-texture-1.png", "Box-texture-2.png", "Box-texture-3.png"]),
    ] {
        let (mut s, _) = classic(format, maps.clone());
        let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
        assert_eq!(out.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), names, "{format}");
        let text = String::from_utf8_lossy(&out[0].1);
        match format {
            "usda" => assert_eq!((text.matches("def Mesh").count(), text.matches("UsdUVTexture").count()), (4, 3)),
            "usdz" => assert_eq!(out[0].1.windows(4).filter(|w| *w == b"\x89PNG").count(), 3),
            "gltf" => {
                let g: Value = serde_json::from_str(&text).unwrap();
                let parts = &g["meshes"][0]["primitives"];
                assert_eq!((g["images"].as_array().map(Vec::len), parts.as_array().map(Vec::len)), (Some(3), Some(4)));
            }
            _ => assert_eq!(String::from_utf8_lossy(&out[1].1).matches("map_Kd").count(), 3),
        }
    }
    let (mut s, _) = classic("usda", maps);
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    let (front, back, wall) = (&out[1].1, &out[2].1, &out[3].1);
    let at = |pt: f64| (pt * 1.28) as u32;
    assert!(is_red(pixel(front, 64, 64)) && is_blue(pixel(front, 2, 2)), "{:?}", pixel(front, 64, 64));
    // 30 pt to the right as seen from behind is to the left in the art's plane.
    assert!(is_red(pixel(back, at(20.0), 64)) && is_blue(pixel(back, 64, 64)), "{:?}", pixel(back, at(20.0), 64));
    // The wall is 100 pt along the outline and 40 pt deep.
    assert_eq!(image::load_from_memory(wall).unwrap().to_rgba8().dimensions(), (128, 52));
    assert!(is_red(pixel(wall, 64, at(20.0))) && is_blue(pixel(wall, 2, 2)), "{:?}", pixel(wall, 64, at(20.0)));
}

/// Invisible Geometry leaves the mapped surfaces alone, clear around their art; with no art on any
/// surface there is nothing to export.
#[test]
fn invisible_geometry_exports_the_mapped_art_on_clear_faces() {
    let maps = json!([{"surface": 1, "symbol": "Mark"}, {"surface": 3, "symbol": "Mark"}]);
    let gradient = json!({"stops": [{"offset": 0, "color": "#0000ff"}, {"offset": 1, "color": "#0000ff"}]});
    for fill in [json!({"color": "#0000ff"}), json!({"gradient": gradient})] {
        let (mut s, _) = classic("usda", json!({"mapInvisible": true, "mapArt": maps}));
        run(&mut s, "paint.setFill", fill.clone());
        let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
        assert_eq!(out.len(), 3, "{fill}");
        for (picture, y) in [(&out[1].1, 64), (&out[2].1, 25)] {
            assert!(is_red(pixel(picture, 64, y)), "{fill}: {:?}", pixel(picture, 64, y));
            assert_eq!(pixel(picture, 2, 2)[3], 0, "{fill}");
        }
        let usda = String::from_utf8(out[0].1.clone()).unwrap();
        assert_eq!((usda.matches("def Mesh").count(), usda.matches("opacity.connect").count()), (2, 2), "{fill}");
    }
    let (mut s, _) = classic("usda", json!({"mapInvisible": true, "mapArt": [{"surface": 40, "symbol": "Mark"}]}));
    let e = s.execute("assets.export3D", &json!({})).unwrap_err().to_string();
    assert!(e.contains("Invisible Geometry"), "{e}");
}

/// Give symbol "Mark" more straight sides than the Map Art of one object may draw.
fn crowd(s: &mut Session) {
    use vectorcraft_doc::{Appearance, Node, NodeId};
    let mut path = craft_geom::BezPath::new();
    path.move_to((0.0, 0.0));
    for i in 1..=400_000 {
        path.line_to((f64::from(i) * 0.0001, f64::from(i % 2)));
    }
    let red = Appearance::basic(Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let art = Node::path(NodeId(0), craft_geom::PathData::from_bezpath(&path), red);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.symbols.iter_mut().find(|m| m.name == "Mark").unwrap().art = std::sync::Arc::new(art);
}

/// Map Art that an export leaves out past its drawing limits is one warning of the export, however
/// many objects lose theirs. A canceled export gives none, and neither does a missing symbol.
#[test]
fn map_art_past_its_limits_is_one_warning_of_the_export() {
    let maps = json!({"mapArt": [{"surface": 3, "symbol": "Mark"}]});
    let (mut s, _) = classic("usda", maps.clone());
    let other = run(&mut s, "path.create", json!({"d": "M250 100L300 100L300 150L250 150Z"}))["id"].clone();
    run(&mut s, "effect.apply", json!({"effect": "threeD.classicExtrude", "params": maps}));
    run(&mut s, "layer.setProps", json!({"id": other, "name": "Lid"}));
    run(&mut s, "assets.add3D", json!({"ids": [other], "format": "usda"}));
    let made = |s: &mut Session| {
        let r = run(s, "assets.export3D", json!({"textureSize": 128}));
        (files(&r).into_iter().map(|(name, _)| name).collect::<Vec<_>>(), r["warnings"].clone())
    };
    let (names, warnings) = made(&mut s);
    assert_eq!((names.len(), warnings), (4, Value::Null), "{names:?}");
    crowd(&mut s);
    let (names, warnings) = made(&mut s);
    assert_eq!(names, ["Box.usda", "Lid.usda"]);
    assert_eq!(warnings, json!(["Map Art past an object's drawing limits is left out: simplify the symbols' art or map fewer surfaces"]));
    // Canceled once the first object's art is left out.
    let export = s.prepare_mesh_export(&json!({})).unwrap();
    let token = CancelToken::new();
    let canceled = token.clone();
    let sink: cancel::ProgressSink = Rc::new(move |done, _, _| {
        if done == 1 {
            canceled.cancel();
        }
    });
    let r = cancel::scope(&token, Some(sink), || write_prepared(&export));
    assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).symbols.clear();
    assert_eq!(made(&mut s), (vec!["Box.usda".to_string(), "Lid.usda".to_string()], Value::Null));
}

/// With Invisible Geometry, an object whose Map Art is past its drawing limits is refused: the solid
/// it hides is not written in the art's place.
#[test]
fn invisible_geometry_with_map_art_past_its_limits_is_refused() {
    let (mut s, _) = classic("usda", json!({"mapInvisible": true, "mapArt": [{"surface": 1, "symbol": "Mark"}]}));
    crowd(&mut s);
    let e = s.execute("assets.export3D", &json!({})).unwrap_err().to_string();
    assert!(e.contains("Box can't be exported in 3D") && e.contains("its mapped art is past the drawing limits"), "{e}");
}

/// The transparent stops of a gradient apply to a face and the art mapped onto it together, as on
/// the canvas.
#[test]
fn a_transparent_gradient_covers_the_map_art_on_its_face() {
    let (mut s, _) = classic("usda", json!({"mapArt": [{"surface": 1, "symbol": "Mark"}, {"surface": 3, "symbol": "Mark"}]}));
    let half = json!({"stops": [{"offset": 0, "color": "#0000ff", "opacity": 50}, {"offset": 1, "color": "#0000ff", "opacity": 50}]});
    run(&mut s, "paint.setFill", json!({"gradient": half}));
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    // The gradient's picture on the other surfaces comes first, then the front's and the wall's.
    assert_eq!(out.len(), 4);
    for (picture, y) in [(&out[2].1, 64), (&out[3].1, 25)] {
        let (on, around) = (pixel(picture, 64, y), pixel(picture, 2, 2));
        assert!(on[0] > 200 && on[2] < 50 && (120..=135).contains(&on[3]), "{on:?}");
        assert!(around[2] > 200 && around[0] < 50 && (120..=135).contains(&around[3]), "{around:?}");
    }
}

/// The facet of a bevel with Map Art is written in more than its two triangles, each corner with a
/// place in the picture. It keeps them with art on a wall alone, and with a map past its end, where
/// the picture is the one of its gradient.
#[test]
fn export_3d_divides_a_bevel_with_map_art() {
    let lines = |surface: u32, y: f64| {
        let map = json!([{"surface": surface, "symbol": "Mark", "y": y}]);
        let (mut s, asset) = classic("obj", json!({"bevel": "classic", "bevelHeight": 10, "mapArt": map}));
        fill_with_gradient(&mut s, asset, red_to_blue());
        let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
        let text = String::from_utf8_lossy(&out[0].1).into_owned();
        ["f ", "v ", "vt "].map(|start| text.lines().filter(|l| l.starts_with(start)).count())
    };
    let (wall, bevel, past) = (lines(3, 0.0), lines(7, 0.0), lines(7, 5000.0));
    assert!(bevel[0] > wall[0], "{} and {} triangles", bevel[0], wall[0]);
    assert_eq!(past[0], wall[0]);
    for [triangles, corners, places] in [wall, bevel, past] {
        assert_eq!((corners, places), (triangles * 3, triangles * 3));
    }
}

/// The opacity of the fill applies once to a face and the art mapped onto it, as on the canvas: the
/// art and the face around it are equally clear.
#[test]
fn a_mapped_surfaces_picture_takes_the_opacity_of_the_fill_once() {
    let (mut s, asset) = classic("usda", json!({"mapArt": [{"surface": 1, "symbol": "Mark"}, {"surface": 3, "symbol": "Mark"}]}));
    let d = &s.doc().unwrap().doc;
    let object = d.node(d.asset(asset).unwrap().nodes[0]).unwrap();
    let fill = object.appearance.items.iter().position(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
    run(&mut s, "transparency.set", json!({"item": fill, "opacity": 50}));
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    assert_eq!(out.len(), 3, "the front's picture and the wall's");
    for (picture, y) in [(&out[1].1, 64), (&out[2].1, 25)] {
        let (on, around) = (pixel(picture, 64, y), pixel(picture, 2, 2));
        assert!(on[0] > 200 && on[2] < 50 && (120..=135).contains(&on[3]), "{on:?}");
        assert!(around[2] > 200 && around[0] < 50 && (120..=135).contains(&around[3]), "{around:?}");
    }
}

/// Walls of one size with the same map share one picture, whose pixels count against the limit of
/// one export before it is drawn.
#[test]
fn equal_mapped_walls_share_a_picture_counted_before_it_is_drawn() {
    let walls = json!([{"surface": 3, "symbol": "Mark"}, {"surface": 5, "symbol": "Mark"}, {"surface": 6, "symbol": "Mark", "x": 20}]);
    let (s, asset) = classic("usda", json!({"mapArt": walls}));
    let d = &s.doc().unwrap().doc;
    let parts = meshes_of(&s, asset);
    let make = |pixels: u64| {
        let mut budget = TextureBudget { pixels, ..Default::default() };
        let made = crate::cmd::fileio::textures(d, &parts, 128, &mut budget, &mut crate::cmd::fileio::TextureReads::default());
        (made.map(|made| made.iter().map(|t| t.as_ref().map(|t| t.png.clone())).collect::<Vec<_>>()), budget.pixels)
    };
    let (made, pixels) = make(0);
    let made = made.unwrap();
    assert_eq!(made.iter().map(Option::is_some).collect::<Vec<_>>(), [false, true, true, true]);
    assert_eq!(made[1], made[2]);
    assert!(made[1] != made[3], "the third wall's art lies elsewhere");
    assert_eq!(pixels, 2 * 128 * 52);
    let max = crate::cmd::fileio::MAX_TEXTURE_PIXELS;
    assert!(make(max - pixels).0.is_ok());
    assert!(make(max - pixels + 1).0.unwrap_err().contains("textureSize"));
}

#[test]
fn a_partial_revolve_keeps_its_cut_sides_plain_beside_its_textured_side() {
    let (mut s, asset) = revolved("usda", json!({"angle": 270.0}), 0.0);
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    assert_eq!(out.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Ball.usda", "Ball-texture-1.png"]);
    let usda = String::from_utf8(out[0].1.clone()).unwrap();
    assert_eq!((usda.matches("def Mesh").count(), usda.matches("UsdUVTexture").count()), (2, 1), "the cut sides and the side");
    assert_eq!(usda.matches("texCoord2f[] primvars:st").count(), 2, "the plain cut sides keep their own texture coordinates");
    let d = &s.doc().unwrap().doc;
    let id = d.asset(asset).unwrap().nodes[0].0;
    // Without its graphics the surface is one plain mesh, as before.
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "effect.setParams", json!({"index": 0, "params": {"graphics": []}}));
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    assert_eq!(out.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Ball.usda"]);
    assert_eq!(String::from_utf8(out[0].1.clone()).unwrap().matches("def Mesh").count(), 1);
}

#[test]
fn a_revolved_groups_graphics_export_on_its_longest_members_side_only() {
    let mut s = session();
    let mark = run(&mut s, "path.create", json!({"d": "M300 300L310 300L310 320L300 320Z"}))["id"].clone();
    run(&mut s, "threeD.addGraphic", json!({"name": "Mark", "ids": [mark]}));
    let a = run(&mut s, "path.create", json!({"d": "M100 100L140 100L140 200L100 200Z"}))["id"].as_u64().unwrap();
    let b = run(&mut s, "path.create", json!({"d": "M100 120L160 120L160 130L100 130Z"}))["id"].as_u64().unwrap();
    let g = run(&mut s, "object.group", json!({"ids": [a, b]}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [g]}));
    run(&mut s, "effect.apply", json!({"effect": "threeD.revolve", "params": {"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0}}));
    run(&mut s, "threeD.mapGraphic", json!({"symbol": "Mark", "ids": [g]}));
    let d = &s.doc().unwrap().doc;
    let parts = vectorcraft_render::effects::three_d_meshes_in(Some(d), d.node(vectorcraft_doc::NodeId(g)).unwrap()).unwrap();
    assert_eq!(parts.len(), 2);
    let textured: Vec<usize> = parts.iter().enumerate().filter(|(_, p)| p.graphics.is_some()).map(|(k, _)| k).collect();
    assert_eq!(textured, [0], "the taller member's side");
    // A half-opaque member: as on the canvas, its opacity applies to its side and the graphics
    // together, with that of the fill.
    run(&mut s, "transparency.set", json!({"ids": [a], "opacity": 50}));
    let d = &s.doc().unwrap().doc;
    let parts = vectorcraft_render::effects::three_d_meshes_in(Some(d), d.node(vectorcraft_doc::NodeId(g)).unwrap()).unwrap();
    let graphics = parts[0].graphics.as_ref().unwrap();
    assert_eq!((graphics.opacity, graphics.object), (1.0, 0.5));
    assert!((parts[0].color[3] - 0.5).abs() < 1e-6, "{:?}", parts[0].color);
}

#[test]
fn a_texture_takes_the_opacity_of_the_fill_and_of_the_object_as_the_canvas_draws_them() {
    let half = |a: u8| (120..=135).contains(&a);
    // A half-opaque fill: the face and the graphic over it are each drawn at half opacity, so the
    // graphic covers three quarters.
    let (mut s, asset) = mapped("usda");
    let doc = &s.active().unwrap().doc;
    let id = doc.asset(asset).unwrap().nodes[0];
    let fill = doc.node(id).unwrap().appearance.items.iter().position(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "transparency.set", json!({"item": fill, "opacity": 50}));
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    let (on, around) = (pixel(&out[1].1, 64, 64), pixel(&out[1].1, 2, 2));
    assert!(on[0] > on[2] && (185..=197).contains(&on[3]), "{on:?}");
    assert!(around[2] > 200 && half(around[3]), "{around:?}");
    let usda = String::from_utf8(out[0].1.clone()).unwrap();
    assert!(usda.contains("float inputs:opacity.connect"), "the texture's alpha is the opacity");
    // An OBJ's opacity map has the alpha as gray levels.
    run(&mut s, "assets.set3DFormat", json!({"assets": [asset], "format": "obj"}));
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    assert_eq!(out[3].0, "Box-texture-1-opacity.png");
    let gray = image::load_from_memory(&out[3].1).unwrap().to_luma8();
    let (g_on, g_around) = (gray.get_pixel(64, 64).0[0], gray.get_pixel(2, 2).0[0]);
    assert!((185..=197).contains(&g_on) && half(g_around), "{g_on} {g_around}");
    // A half-opaque object: the face and the graphic are drawn opaque, and the whole picture at
    // half opacity.
    let (mut s, asset) = mapped("usda");
    let id = s.active().unwrap().doc.asset(asset).unwrap().nodes[0];
    run(&mut s, "transparency.set", json!({"ids": [id.0], "opacity": 50}));
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    let (on, around) = (pixel(&out[1].1, 64, 64), pixel(&out[1].1, 2, 2));
    assert!(on[0] > 200 && on[2] < 50 && half(on[3]), "{on:?}");
    assert!(around[2] > 200 && around[0] < 50 && half(around[3]), "{around:?}");
    // A gradient whose stops are clear: the face is clear, and the graphic keeps its opacity. The
    // gradient's picture of the sides comes first, then the front's and the back's.
    let (mut s, asset) = mapped("usda");
    let id = s.active().unwrap().doc.asset(asset).unwrap().nodes[0];
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    let clear = json!({"stops": [{"offset": 0, "color": "#0000ff", "opacity": 0}, {"offset": 1, "color": "#0000ff", "opacity": 0}]});
    run(&mut s, "paint.setFill", json!({"gradient": clear}));
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    let names = ["Box.usda", "Box-texture-1.png", "Box-texture-2.png", "Box-texture-3.png"];
    assert_eq!(out.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), names);
    assert_eq!(pixel(&out[1].1, 64, 64)[3], 0, "the sides");
    let (on, around) = (pixel(&out[2].1, 64, 64), pixel(&out[2].1, 2, 2));
    assert!(is_red(on), "{on:?}");
    assert_eq!(around[3], 0, "{around:?}");
}

#[test]
fn export_3d_keeps_flat_colors_without_graphics_and_refuses_bad_texture_sizes() {
    let (mut s, asset) = mapped("obj");
    for bad in [json!(64), json!(5000), json!(512.5), json!("512"), json!(-1)] {
        assert!(s.execute("assets.export3D", &json!({"textureSize": bad})).is_err(), "{bad}");
    }
    // Without its graphics the box is one plain mesh, as before.
    let id = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0].0;
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "effect.setParams", json!({"index": 0, "params": {"graphics": []}}));
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    assert_eq!(out.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Box.obj", "Box.mtl"]);
    let obj = String::from_utf8(out[0].1.clone()).unwrap();
    assert!(!out[1].1.windows(6).any(|w| w == b"map_Kd") && obj.lines().filter(|l| l.starts_with("g ")).count() == 1);
    // The plain mesh still carries a texture coordinate, 0 to 1, for every corner.
    let count = |p: &str| obj.lines().filter(|l| l.starts_with(p)).count();
    assert!(count("vt ") > 0 && count("vt ") == count("v "));
    assert!(obj.lines().filter_map(|l| l.strip_prefix("vt ")).flat_map(|l| l.split(' ')).all(|v| (0.0..=1.0).contains(&v.parse::<f64>().unwrap())));
}

#[test]
fn texture_pixels_are_counted_across_one_export() {
    let (s, asset) = mapped("gltf");
    let d = &s.doc().unwrap().doc;
    let node = d.node(d.asset(asset).unwrap().nodes[0]).unwrap();
    let parts = vectorcraft_render::effects::three_d_meshes_in(Some(d), node).unwrap();
    let mut budget = TextureBudget::default();
    let reads = &mut crate::cmd::fileio::TextureReads::default();
    let made = crate::cmd::fileio::textures(d, &parts, 128, &mut budget, reads).unwrap();
    let bytes: usize = made.iter().flatten().map(|t| t.png.len() + t.opacity.as_ref().map_or(0, |o| o.len())).sum();
    assert_eq!((made.iter().flatten().count(), budget.pixels, budget.bytes), (2, 2 * 128 * 128, bytes));
    // Past the pixels, and past the bytes of the encoded pictures, the export is refused.
    let pixels = TextureBudget { pixels: crate::cmd::fileio::MAX_TEXTURE_PIXELS - 128 * 128, ..Default::default() };
    let bytes = TextureBudget { bytes: (128 << 20) - 1, ..Default::default() };
    for mut budget in [pixels, bytes] {
        let e = crate::cmd::fileio::textures(d, &parts, 128, &mut budget, reads).unwrap_err();
        assert!(e.contains("textureSize"), "{e}");
    }
}

/// Fill the object of 3D asset `asset` with the gradient `params` describes, and return its id.
fn fill_with_gradient(s: &mut Session, asset: u64, params: Value) -> u64 {
    let id = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0].0;
    run(s, "select.set", json!({"ids": [id]}));
    run(s, "paint.setFill", json!({"gradient": params}));
    id
}

/// Red at the left to blue at the right.
fn red_to_blue() -> Value {
    json!({"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]})
}

/// The 100 × 100 square of [`mapped`] without its graphics.
fn painted(format: &str) -> (Session, u64) {
    let (mut s, asset) = mapped(format);
    let id = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0].0;
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "effect.setParams", json!({"index": 0, "params": {"graphics": []}}));
    (s, asset)
}

#[test]
fn a_gradient_is_exported_as_a_picture_of_the_art_in_every_format() {
    for (format, names) in [
        ("usda", vec!["Box.usda", "Box-texture-1.png"]),
        ("usdz", vec!["Box.usdz"]),
        ("gltf", vec!["Box.gltf"]),
        ("obj", vec!["Box.obj", "Box.mtl", "Box-texture-1.png"]),
    ] {
        let (mut s, asset) = painted(format);
        fill_with_gradient(&mut s, asset, red_to_blue());
        let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
        assert_eq!(out.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), names, "{format}");
        let text = |k: usize| String::from_utf8_lossy(&out[k].1).into_owned();
        match format {
            "usda" => {
                let picture = &out[1].1;
                assert_eq!(image::load_from_memory(picture).unwrap().to_rgba8().dimensions(), (128, 128));
                assert!(is_red(pixel(picture, 2, 64)) && is_blue(pixel(picture, 125, 64)), "{:?}", pixel(picture, 2, 64));
                assert_eq!((text(0).matches("def Mesh").count(), text(0).matches("UsdUVTexture").count()), (1, 1));
            }
            "usdz" => assert!(text(0).contains("UsdUVTexture") && out[0].1.windows(4).any(|w| w == b"\x89PNG")),
            "gltf" => {
                let g: Value = serde_json::from_slice(&out[0].1).unwrap();
                assert_eq!(g["images"].as_array().map(Vec::len), Some(1));
                assert!(g["materials"][0]["alphaMode"].is_null() && !g["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"].is_null());
            }
            _ => {
                assert!(text(1).contains("map_Kd -clamp on Box-texture-1.png"));
                let vt: Vec<f64> = text(0)
                    .lines()
                    .filter_map(|l| l.strip_prefix("vt "))
                    .flat_map(|l| l.split(' ').map(|v| v.parse().unwrap()).collect::<Vec<f64>>())
                    .collect();
                assert!(!vt.is_empty());
                for v in &vt {
                    assert!((-1e-9..=1.0 + 1e-9).contains(v), "{v}");
                }
                // The solid reaches both ends of the gradient.
                assert!(vt.iter().any(|v| *v < 1e-6) && vt.iter().any(|v| *v > 1.0 - 1e-6));
            }
        }
    }
}

/// A contour gradient from `edge` at the outline to blue 20 pt inside it.
fn contour_from(edge: &str) -> Value {
    json!({"kind": "contour", "contour": {"distance": 20.0}, "stops": [{"offset": 0, "color": edge}, {"offset": 1, "color": "#0000ff"}]})
}

/// Every format writes a contour gradient as one picture of the art: red along the four edges of the
/// square, and blue from 20 pt inside them.
#[test]
fn a_contour_gradient_is_exported_as_a_picture_of_the_art_in_every_format() {
    for (format, names) in [
        ("usda", vec!["Box.usda", "Box-texture-1.png"]),
        ("usdz", vec!["Box.usdz"]),
        ("gltf", vec!["Box.gltf"]),
        ("obj", vec!["Box.obj", "Box.mtl", "Box-texture-1.png"]),
    ] {
        let (mut s, asset) = painted(format);
        fill_with_gradient(&mut s, asset, contour_from("#ff0000"));
        let reply = run(&mut s, "assets.export3D", json!({"textureSize": 128}));
        assert!(reply["warnings"].is_null(), "{format}: {}", reply["warnings"]);
        let out = files(&reply);
        assert_eq!(out.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), names, "{format}");
        let picture = match format {
            "gltf" => {
                let g: Value = serde_json::from_slice(&out[0].1).unwrap();
                assert_eq!(g["images"].as_array().map(Vec::len), Some(1));
                continue;
            }
            "usdz" => {
                let start = out[0].1.windows(4).position(|w| w == b"\x89PNG").unwrap();
                &out[0].1[start..]
            }
            _ => &out[out.len() - 1].1[..],
        };
        for (what, (x, y)) in [("left", (0, 64)), ("top", (64, 0)), ("right", (127, 64)), ("bottom", (64, 127))] {
            let edge = pixel(picture, x, y);
            assert!(is_red(edge), "{format} {what}: {edge:?}");
        }
        for (x, y) in [(64, 64), (32, 64), (64, 96)] {
            let inside = pixel(picture, x, y);
            assert!(is_blue(inside), "{format} {x} {y}: {inside:?}");
        }
    }
}

/// Put a Transform effect with `params` before the 3D effect of the object of 3D asset `asset`.
fn transform_first(s: &mut Session, asset: u64, params: Value) {
    let id = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0];
    s.edit("Transform", |d, _| {
        let effect = vectorcraft_render::effects::new_effect("distort.transform", &params).unwrap();
        d.node_mut(id).unwrap().appearance.effects.insert(0, effect);
        Ok(())
    })
    .unwrap();
}

/// A quarter turn before the 3D effect turns the picture of a gradient and, with Transform Patterns
/// on, of a pattern, and nothing is said to be one color. A gradient without a place on the solid is
/// one color, and the reply says so.
#[test]
fn a_paint_turned_before_the_3d_effect_is_exported_turned() {
    let export = |s: &mut Session| run(s, "assets.export3D", json!({"textureSize": 128}));
    let (mut s, asset) = painted("usda");
    let id = vectorcraft_doc::NodeId(fill_with_gradient(&mut s, asset, red_to_blue()));
    transform_first(&mut s, asset, json!({"rotate": 90.0}));
    let reply = export(&mut s);
    assert!(reply["warnings"].is_null(), "{}", reply["warnings"]);
    // Red at the left turns counterclockwise to the bottom.
    let picture = &files(&reply)[1].1;
    assert!(is_red(pixel(picture, 64, 125)) && is_blue(pixel(picture, 64, 2)), "{:?}", pixel(picture, 64, 125));
    s.edit("Freeform", |d, _| {
        for item in &mut d.node_mut(id).unwrap().appearance.items {
            if let Paint::Gradient(g) = item.paint_mut() {
                g.gradient.kind = vectorcraft_doc::color::GradientKind::Freeform;
            }
        }
        Ok(())
    })
    .unwrap();
    let reply = export(&mut s);
    assert_eq!(files(&reply).len(), 1, "no picture");
    assert_eq!(
        reply["warnings"],
        json!(["Some gradients and patterns are exported as one color: their kind or place has no picture on a 3D surface"])
    );
    // The bars, 20 pt of every 40 pt, stand with Transform Patterns off and lie down with it on.
    for (patterns, gap, bar) in [(false, (12, 64), (38, 64)), (true, (64, 12), (64, 38))] {
        let (mut s, asset) = painted("usda");
        fill_with_bars(&mut s, asset);
        transform_first(&mut s, asset, json!({"rotate": 90.0, "patterns": patterns}));
        let reply = export(&mut s);
        assert!(reply["warnings"].is_null(), "{}", reply["warnings"]);
        let picture = &files(&reply)[1].1;
        assert_eq!(pixel(picture, gap.0, gap.1)[3], 0, "{patterns}");
        assert!(is_red(pixel(picture, bar.0, bar.1)), "{patterns}: {:?}", pixel(picture, bar.0, bar.1));
    }
}

#[test]
fn a_revolved_gradient_runs_along_its_profile() {
    let (mut s, asset) = revolved("usda", json!({}), 0.0);
    let vertical = json!({"kind": "linear", "angle": 90, "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]});
    let id = fill_with_gradient(&mut s, asset, vertical);
    run(&mut s, "effect.setParams", json!({"index": 0, "params": {"graphics": []}}));
    let node = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let parts = vectorcraft_render::effects::three_d_meshes(&node).unwrap();
    assert_eq!(parts.len(), 1);
    // The picture covers the profile from its top to its bottom.
    let art = parts[0].paint.as_ref().unwrap().art_bounds().unwrap();
    assert!((art.height() - 100.0).abs() < 1e-6, "{art:?}");
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    let picture = &out[1].1;
    let (w, h) = image::load_from_memory(picture).unwrap().to_rgba8().dimensions();
    let ends = [pixel(picture, w / 2, 1), pixel(picture, w / 2, h - 2)];
    assert!(is_red(ends[0]) && is_blue(ends[1]) || is_blue(ends[0]) && is_red(ends[1]), "{ends:?}");
}

/// Fill the object of 3D asset `asset` with a pattern of tiles 40 pt wide, red in their left half.
fn fill_with_bars(s: &mut Session, asset: u64) {
    let id = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0];
    s.edit("Pattern", |d, _| {
        let bar = vectorcraft_doc::Node::path(
            d.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20.0, 40.0)),
            vectorcraft_doc::Appearance::basic(Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
        );
        d.patterns.push(vectorcraft_doc::PatternDef {
            tile: craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0),
            ..vectorcraft_doc::PatternDef::new("Bars", vec![std::sync::Arc::new(bar)])
        });
        d.node_mut(id).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Bars"));
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_patterns_gaps_are_clear_in_the_picture_of_every_format() {
    for format in ["usda", "gltf", "obj"] {
        let (mut s, asset) = painted(format);
        fill_with_bars(&mut s, asset);
        let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
        let text = |k: usize| String::from_utf8_lossy(&out[k].1).into_owned();
        // 110 pt lies between two bars and 130 pt on one.
        let (gap, bar) = (12, 38);
        match format {
            "usda" => {
                assert!(text(0).contains("float inputs:opacity.connect") && text(0).contains("float outputs:a"));
                assert_eq!(pixel(&out[1].1, gap, 64)[3], 0);
                assert!(is_red(pixel(&out[1].1, bar, 64)), "{:?}", pixel(&out[1].1, bar, 64));
            }
            "gltf" => {
                let g: Value = serde_json::from_slice(&out[0].1).unwrap();
                assert_eq!(g["materials"][0]["alphaMode"], "BLEND");
            }
            _ => {
                assert_eq!(out[3].0, "Box-texture-1-opacity.png");
                let gray = image::load_from_memory(&out[3].1).unwrap().to_luma8();
                assert_eq!((gray.get_pixel(gap, 64).0[0], gray.get_pixel(bar, 64).0[0]), (0, 255));
            }
        }
        // With the pattern gone from the document the solid is one gray material.
        s.edit("No pattern", |d, _| {
            d.patterns.clear();
            Ok(())
        })
        .unwrap();
        let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
        assert!(out.iter().all(|(n, _)| !n.ends_with(".png")), "{format}");
        assert!(!String::from_utf8_lossy(&out[0].1).contains("data:image/png"), "{format}");
    }
}

#[test]
fn graphics_are_drawn_over_the_gradient_of_their_face() {
    let (mut s, asset) = mapped("usda");
    let green_to_blue = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#00ff00"}, {"offset": 1, "color": "#0000ff"}]});
    fill_with_gradient(&mut s, asset, green_to_blue);
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    // The sides, then the front and the back with their graphics.
    assert_eq!(out.iter().filter(|(n, _)| n.ends_with(".png")).count(), 3);
    let d = &s.doc().unwrap().doc;
    let parts = vectorcraft_render::effects::three_d_meshes_in(Some(d), d.node(d.asset(asset).unwrap().nodes[0]).unwrap()).unwrap();
    let front = parts.iter().position(|p| p.graphics.as_ref().is_some_and(|g| g.face == vectorcraft_render::effects::PlanarFace::Front)).unwrap();
    let mut budget = TextureBudget::default();
    let made = crate::cmd::fileio::textures(d, &parts, 128, &mut budget, &mut crate::cmd::fileio::TextureReads::default()).unwrap();
    let picture = &made[front].as_ref().unwrap().png;
    let (left, middle, right) = (pixel(picture, 2, 64), pixel(picture, 64, 64), pixel(picture, 125, 64));
    assert!(left[1] > 200 && left[2] < 50 && is_red(middle) && is_blue(right), "{left:?} {middle:?} {right:?}");
    // A contour gradient runs inward from every edge under the graphic.
    fill_with_gradient(&mut s, asset, contour_from("#00ff00"));
    let d = &s.doc().unwrap().doc;
    let parts = vectorcraft_render::effects::three_d_meshes_in(Some(d), d.node(d.asset(asset).unwrap().nodes[0]).unwrap()).unwrap();
    let made = crate::cmd::fileio::textures(d, &parts, 128, &mut budget, &mut crate::cmd::fileio::TextureReads::default()).unwrap();
    let picture = &made[front].as_ref().unwrap().png;
    let [left, right] = [0, 127].map(|x| pixel(picture, x, 64));
    let [inside, middle] = [32, 64].map(|x| pixel(picture, x, 64));
    assert!(left[1] > 200 && left[2] < 60 && right[1] > 200 && right[2] < 60, "{left:?} {right:?}");
    assert!(is_blue(inside) && is_red(middle), "{inside:?} {middle:?}");
}

#[test]
fn a_gradients_picture_past_the_limits_leaves_its_one_color() {
    let (mut s, asset) = painted("gltf");
    fill_with_gradient(&mut s, asset, red_to_blue());
    let d = &s.doc().unwrap().doc;
    let parts = vectorcraft_render::effects::three_d_meshes_in(Some(d), d.node(d.asset(asset).unwrap().nodes[0]).unwrap()).unwrap();
    let make = |budget: &mut TextureBudget| {
        let made = crate::cmd::fileio::textures(d, &parts, 128, budget, &mut crate::cmd::fileio::TextureReads::default()).unwrap();
        made.iter().flatten().count()
    };
    let mut budget = TextureBudget::default();
    assert_eq!((make(&mut budget), budget.plain, budget.pixels), (1, false, 128 * 128));
    assert!(budget.bytes > 0 && budget.painted == (budget.pixels, budget.bytes));
    // Each limit in turn: every picture's pixels and bytes, and the half gradients may take of each.
    let max = crate::cmd::fileio::MAX_TEXTURE_PIXELS;
    for (pixels, bytes, painted) in [(max, 0, (0, 0)), (0, 128 << 20, (0, 0)), (0, 0, (max / 2, 0)), (0, 0, (0, 64 << 20))] {
        let mut budget = TextureBudget { pixels, bytes, painted, ..Default::default() };
        assert_eq!((make(&mut budget), budget.plain, budget.bytes), (0, true, bytes), "{pixels} {bytes} {painted:?}");
    }
    // An export that fails after the gradient's picture is made again in one color; one that fails
    // without such a picture is not made again.
    let mut runs = 0;
    let (made, again) = TextureBudget::export(|budget| {
        runs += 1;
        match make(budget) {
            0 => Ok(runs),
            _ => Err("no room for the graphics"),
        }
    })
    .unwrap();
    assert_eq!((made, again.plain, again.pixels), (2, true, 0));
    let mut tries = 0;
    let refused = TextureBudget::export(|_| {
        tries += 1;
        Err::<(), _>("no solid")
    });
    assert_eq!((refused.err(), tries), (Some("no solid"), 1));
    // Nor is one that was canceled, and it keeps no picture.
    let token = CancelToken::new();
    let mut tries = 0;
    let stopped = cancel::scope(&token, None, || {
        TextureBudget::export(|budget| {
            tries += 1;
            assert_eq!(make(budget), 1);
            token.cancel();
            Err::<(), _>("cancelled")
        })
    });
    assert_eq!((stopped.err(), tries), (Some("cancelled"), 1));
    let none = cancel::scope(&token, None, || {
        crate::cmd::fileio::textures(d, &parts, 128, &mut TextureBudget::default(), &mut crate::cmd::fileio::TextureReads::default()).err()
    });
    assert_eq!(none.as_deref(), Some("cancelled"));
}

/// `(path, bytes)` of each file an export makes.
type Made = Vec<(String, Vec<u8>)>;

/// What a prepared export replies, and the files it makes.
fn write_prepared(export: &MeshExport) -> Result<(Value, Made)> {
    let mut made = vec![];
    let reply = export.write(&mut |path, bytes| {
        made.push((path.to_string(), bytes.to_vec()));
        Ok(())
    })?;
    Ok((reply, made))
}

/// A prepared export gives the reply and the files of the command without writing any, and holds the
/// document as it was when it was prepared.
#[test]
fn a_prepared_3d_export_holds_the_document_as_it_was() {
    let dir = vectorcraft_testkit::TempDir::new("prepared-3d-export");
    for zip in [false, true] {
        let mut s = session();
        let a = extruded(&mut s, 10.0, "Box");
        run(&mut s, "assets.add3D", json!({"ids": [a], "format": "obj"}));
        let out = dir.join(if zip { "zipped" } else { "loose" });
        let p = json!({"folder": out.to_string_lossy().replace('\\', "/"), "zip": zip});
        let prepared = s.prepare_mesh_export(&p).unwrap();
        assert!(s.mesh_hand_off.is_none());
        let (reply, made) = write_prepared(&prepared).unwrap();
        assert_eq!(made.len(), if zip { 1 } else { 2 });
        assert!(!out.exists(), "the caller writes the files");
        assert_eq!(run(&mut s, "assets.export3D", p.clone()), reply);
        for (path, bytes) in &made {
            assert_eq!(&std::fs::read(path).unwrap(), bytes, "{path}");
        }
        run(&mut s, "select.set", json!({"ids": [a]}));
        run(&mut s, "object.move", json!({"dx": 5, "dy": 0}));
        run(&mut s, "effect.setParams", json!({"index": 0, "params": {"depth": 60}}));
        assert_ne!(write_prepared(&s.prepare_mesh_export(&p).unwrap()).unwrap().1, made, "the edit changes the files");
        assert_eq!(write_prepared(&prepared).unwrap(), (reply, made));
        // A refused one leaves commands writing as before.
        assert!(s.prepare_mesh_export(&json!({"assets": [999]})).is_err());
        assert!(s.mesh_hand_off.is_none());
    }
}

/// A prepared export keeps its document's profiles and composite fonts when another document's are
/// in use by the time it is written.
#[test]
fn a_prepared_3d_export_keeps_its_colors_and_composite_fonts() {
    use vectorcraft_color::cms;
    use vectorcraft_doc::text::{CharStyle, TextObject};
    use vectorcraft_doc::{CompositeFont, CompositePart, CompositeParts, Node, NodeKind};
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session();
    let a = extruded(&mut s, 10.0, "Box");
    run(&mut s, "paint.setFill", json!({"color": "#336699"}));
    run(&mut s, "assets.add3D", json!({"ids": [a]}));
    let wide = cms::ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() };
    let wide = std::sync::Arc::new(cms::Cms::new(&wide).unwrap());
    let (want, prepared) = cms::with_active(wide, || {
        let want = write_prepared(&s.prepare_mesh_export(&json!({})).unwrap()).unwrap();
        (want, s.prepare_mesh_export(&json!({})).unwrap())
    });
    let plain = cms::Cms::new(&cms::ColorSettings::default()).unwrap();
    cms::with_active(std::sync::Arc::new(plain), || {
        assert_ne!(write_prepared(&s.prepare_mesh_export(&json!({})).unwrap()).unwrap(), want, "the profiles change the files");
        assert_eq!(write_prepared(&prepared).unwrap(), want);
    });

    let mut s = session();
    let mut part = CompositePart::new(vectorcraft_text::FALLBACK_FAMILY, "Regular");
    part.size = 50.0;
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.composite_fonts.push(CompositeFont { name: "Half size".into(), parts: CompositeParts::all(part), custom: Vec::new() });
    let style = CharStyle { font_family: "Half size".into(), size: 36.0, ..Default::default() };
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(10.0, 60.0), "HH", style))));
    let (layer, id) = (d.layers[0].id, text.id.0);
    d.insert(Some(layer), 0, text).unwrap();
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20.0}}));
    run(&mut s, "assets.add3D", json!({"ids": [id]}));
    let half = write_prepared(&s.prepare_mesh_export(&json!({})).unwrap()).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).composite_fonts.clear();
    let missing = write_prepared(&s.prepare_mesh_export(&json!({})).unwrap()).unwrap();
    assert_ne!(half, missing, "the document's own composite font sets the type");
}

/// A cancel stops an export of 3D assets before its next asset, with none of its files given.
#[test]
fn a_canceled_3d_export_gives_no_file() {
    let mut s = session();
    let ids = [10.0, 100.0].map(|x| extruded(&mut s, x, "Box"));
    run(&mut s, "assets.add3D", json!({"ids": ids}));
    let export = s.prepare_mesh_export(&json!({})).unwrap();
    assert_eq!(write_prepared(&export).unwrap().1.len(), 2);
    for stop in [0, 1] {
        let token = CancelToken::new();
        let steps = Rc::new(RefCell::new(vec![]));
        let (canceled, seen) = (token.clone(), steps.clone());
        let sink: cancel::ProgressSink = Rc::new(move |done, total, what| {
            seen.borrow_mut().push((done, total, what.to_string()));
            if done == stop {
                canceled.cancel();
            }
        });
        let mut given = 0;
        let r = cancel::scope(&token, Some(sink), || {
            export.write(&mut |_, _| {
                given += 1;
                Ok(())
            })
        });
        assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
        assert_eq!(given, 0);
        let want: Vec<_> = (0..=stop).map(|done| (done, 2, crate::cmd::ASSET_STEP.to_string())).collect();
        assert_eq!(*steps.borrow(), want);
    }
}

/// A cancel that comes once the meshes are made, while the command looks for files to replace,
/// leaves no file and no folder.
#[test]
fn a_3d_export_canceled_before_its_first_write_leaves_no_file() {
    let mut s = session();
    let ids = [10.0, 100.0].map(|x| extruded(&mut s, x, "Box"));
    run(&mut s, "assets.add3D", json!({"ids": ids}));
    let dir = vectorcraft_testkit::TempDir::new("mesh-late-cancel");
    let out = dir.join("new");
    let token = CancelToken::new();
    let canceled = token.clone();
    s.replace_check = Some(std::sync::Arc::new(move |_| {
        canceled.cancel();
        false
    }));
    let r = cancel::scope(&token, None, || s.execute("assets.export3D", &json!({"folder": out.to_str().unwrap()})));
    assert!(token.is_cancelled(), "the files are looked for once their names are known");
    assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
    assert!(!out.exists(), "a canceled export makes no folder");
}

/// A cancel that comes while the first file is written, here when the command asks once more whether
/// to replace the one at its path, keeps every file that is there.
#[test]
fn a_3d_export_canceled_during_its_first_write_keeps_the_files_there() {
    let mut s = session();
    let ids = [10.0, 100.0].map(|x| extruded(&mut s, x, "Box"));
    run(&mut s, "assets.add3D", json!({"ids": ids}));
    let dir = vectorcraft_testkit::TempDir::new("mesh-write-cancel");
    let params = json!({"folder": dir.to_str().unwrap()});
    let r = run(&mut s, "assets.export3D", params.clone());
    let paths: Vec<_> = r["files"].as_array().unwrap().iter().map(|p| p.as_str().unwrap().to_string()).collect();
    assert!(paths.len() > 1, "{paths:?}");
    for path in &paths {
        std::fs::write(path, b"before").unwrap();
    }
    let token = CancelToken::new();
    let (canceled, asked) = (token.clone(), std::sync::Mutex::new(vec![]));
    s.replace_check = Some(std::sync::Arc::new(move |path| {
        let mut asked = asked.lock().unwrap();
        if asked.iter().any(|p| p == path) {
            canceled.cancel();
        }
        asked.push(path.to_string());
        false
    }));
    let r = cancel::scope(&token, None, || s.execute("assets.export3D", &params));
    assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
    for path in &paths {
        assert_eq!(std::fs::read(path).unwrap(), b"before", "{path}");
    }
}

#[test]
fn only_graphics_that_draw_count_as_textures() {
    let parts_of = |s: &Session, asset: u64| {
        let d = &s.doc().unwrap().doc;
        let node = d.node(d.asset(asset).unwrap().nodes[0]).unwrap();
        vectorcraft_render::effects::three_d_meshes_in(Some(d), node).unwrap()
    };
    let (mut s, asset) = mapped("obj");
    assert!(crate::cmd::fileio::draws_textures(&s.doc().unwrap().doc, &parts_of(&s, asset)));
    // With its symbol gone the graphic draws nothing, so the export writes no texture.
    run(&mut s, "symbol.delete", json!({"name": "Mark"}));
    assert!(!crate::cmd::fileio::draws_textures(&s.doc().unwrap().doc, &parts_of(&s, asset)));
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    assert_eq!(out.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Box.obj", "Box.mtl"]);
}

#[test]
fn three_d_assets_round_trip_through_the_native_format() {
    let mut s = session();
    let a = extruded(&mut s, 10.0, "Box");
    run(&mut s, "assets.add3D", json!({"ids": [a], "format": "usdz"}));
    let saved = s.doc().unwrap().doc.assets.clone();
    let b64 = run(&mut s, "document.serialize", json!({"format": "vectorcraft"}))["dataBase64"].as_str().unwrap().to_string();
    run(&mut s, "document.open", json!({"name": "assets3d.vectorcraft", "dataBase64": b64}));
    assert_eq!(s.doc().unwrap().doc.assets, saved);
    assert_eq!(saved[0].format_3d.as_deref(), Some("usdz"));
}
