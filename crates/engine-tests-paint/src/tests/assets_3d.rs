//! 3D assets: Export 3D Object collects objects with a 3D effect as 3D assets, their Format picks
//! the mesh file (USDA by default, USDZ, glTF or OBJ), and `assets.export3D` writes them, apart from
//! the picture assets `assets.export` writes.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::cancel::{self, CancelToken};

use crate::cmd::MeshExport;
use crate::*;

include!("../../../engine/src/tests/support/assets_3d.rs");

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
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

/// Export collects the 3D compound shape for normal selection and the member for Layers targeting.
#[test]
fn export_3d_object_collects_the_compound_shape_of_a_selected_member() {
    let mut s = session();
    let square =
        |s: &mut Session, x: f64| run(s, "shape.rectangle", json!({"x": x, "y": 10.0, "width": 40.0, "height": 30.0}))["id"].as_u64().unwrap();
    let (a, b) = (square(&mut s, 10.0), square(&mut s, 30.0));
    run(&mut s, "select.set", json!({"ids": [a, b]}));
    let shape = run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "effect.apply", json!({"ids": [shape], "effect": "threeD.extrude", "item": null}));
    run(&mut s, "layer.target", json!({"id": a}));
    let history = undo_len(&s);
    let before = s.doc().unwrap().doc.clone();
    let selection = s.doc().unwrap().selection.clone();
    let error = s.execute("assets.add3D", &json!({})).unwrap_err().to_string();
    assert!(error.contains("select an object with a 3D effect"), "{error}");
    assert_eq!(undo_len(&s), history);
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &before));
    assert_eq!(s.doc().unwrap().selection, selection);

    run(&mut s, "select.set", json!({"ids": [a]}));
    let asset = run(&mut s, "assets.add3D", json!({}));
    assert_eq!(asset["added"], 1);
    assert_eq!(run(&mut s, "assets.list", json!({}))["assets"][0]["nodes"], json!([shape]));

    run(&mut s, "effect.apply", json!({"ids": [b], "effect": "threeD.extrude", "item": null}));
    run(&mut s, "select.set", json!({"ids": [b]}));
    let collected = run(&mut s, "assets.add3D", json!({}));
    assert_eq!(collected["assets"], asset["assets"]);
    assert_eq!(collected["added"], 0);

    run(&mut s, "layer.target", json!({"id": b}));
    assert_eq!(run(&mut s, "assets.add3D", json!({}))["added"], 1);
    assert_eq!(run(&mut s, "assets.list", json!({}))["assets"][1]["nodes"], json!([b]));

    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "effect.remove", json!({"ids": [shape], "index": 0, "item": null}));
    run(&mut s, "select.set", json!({"ids": [b]}));
    assert_eq!(run(&mut s, "assets.add3D", json!({}))["added"], 1);
    assert_eq!(run(&mut s, "assets.list", json!({}))["assets"][1]["nodes"], json!([b]));
}

#[test]
fn export_3d_object_collects_a_member_when_the_compound_effect_is_on_a_fill() {
    let mut s = session();
    let member = run(&mut s, "shape.rectangle", json!({"x": 10.0, "y": 10.0, "width": 40.0, "height": 30.0}))["id"].as_u64().unwrap();
    let other = run(&mut s, "shape.rectangle", json!({"x": 30.0, "y": 10.0, "width": 40.0, "height": 30.0}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [member, other]}));
    let shape = run(&mut s, "object.compoundShape.make", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "appearance.addFill", json!({"ids": [shape]}));
    run(&mut s, "effect.apply", json!({"ids": [shape], "effect": "threeD.extrude", "item": null}));
    s.edit("fill", |d, _| {
        let n = d.node_mut(vectorcraft_doc::NodeId(shape)).unwrap();
        let fx = n.appearance.effects.remove(0);
        n.appearance.fill_mut().unwrap().effects.push(fx);
        Ok(())
    })
    .unwrap();
    run(&mut s, "effect.apply", json!({"ids": [member], "effect": "threeD.extrude", "item": null}));
    run(&mut s, "select.set", json!({"ids": [member]}));
    assert_eq!(run(&mut s, "assets.add3D", json!({}))["added"], 1);
    assert_eq!(run(&mut s, "assets.list", json!({}))["assets"][0]["nodes"], json!([member]));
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
    // One name with a composed accent, and the same name with a decomposed one.
    let d = extruded(&mut s, 300.0, "\u{e9}");
    let e = extruded(&mut s, 400.0, "e\u{301}");
    run(&mut s, "assets.add3D", json!({"ids": [a, b, c, d, e]}));
    let out = files(&run(&mut s, "assets.export3D", json!({})));
    let names = ["Box.usda", "box-2.usda", "..-a-b.usda", "\u{e9}.usda", "e\u{301}-2.usda"];
    assert_eq!(out.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), names);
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
    assert!(reply["warnings"].is_null(), "{}", reply["warnings"]);
    assert_eq!(files(&reply).len(), 2, "a turned freeform gradient has a picture");
    // The copies are one outline, whose box is not that of the art of one copy.
    transform_first(&mut s, asset, json!({"moveH": 150.0, "copies": 1}));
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

/// A pattern with a CMYK image whose inks there isn't the memory for stops the export with an error,
/// where one color in the pattern's place would leave the image out. With the memory it is exported.
#[test]
fn a_pattern_without_the_memory_for_its_images_inks_stops_the_export() {
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    let (mut s, asset) = painted("usda");
    let id = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0];
    s.edit("Pattern", |d, _| {
        let inks = Inks::new(4, 4, [0, 181, 167, 33].repeat(16)).unwrap();
        d.images.insert("inks".into(), vectorcraft_doc::ImageBlob::cmyk_tiff(&inks).unwrap());
        let im = vectorcraft_doc::ImageObject {
            key: "inks".into(),
            width: 4,
            height: 4,
            xf: craft_geom::Affine::scale(10.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let image = vectorcraft_doc::Node::new(d.alloc_id(), vectorcraft_doc::NodeKind::Image(Box::new(im)));
        d.patterns.push(vectorcraft_doc::PatternDef {
            tile: craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0),
            ..vectorcraft_doc::PatternDef::new("Photo", vec![std::sync::Arc::new(image)])
        });
        d.node_mut(id).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Photo"));
        Ok(())
    })
    .unwrap();
    let mut export = || s.execute("assets.export3D", &json!({"textureSize": 128}));
    let e = with_image_room(1, &mut export).unwrap_err().to_string();
    assert!(e.contains("there isn't enough memory for the inks of a CMYK image in the art"), "{e}");
    let out = files(&export().unwrap());
    assert_eq!(out.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Box.usda", "Box-texture-1.png"]);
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

/// The count of a 3D asset's files is what `assets.export3D` writes: an OBJ's MTL, and the textures and opacity maps an
/// OBJ or a USDA keeps beside it.
#[test]
fn the_mesh_file_count_is_the_number_of_files_the_export_writes() {
    let count = |s: &Session, asset: u64| {
        let d = &s.doc().unwrap().doc;
        crate::cmd::mesh_file_count(d, d.asset(asset).unwrap())
    };
    for format in crate::cmd::fileio::FORMATS_3D {
        let (mut s, asset) = mapped(format);
        let object = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0].0;
        for opacity in [100, 50] {
            run(&mut s, "transparency.set", json!({"ids": [object], "opacity": opacity}));
            let written = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128}))).len();
            assert_eq!(count(&s, asset), Ok(written), "{format} at opacity {opacity}");
        }
        // Without its graphics the asset has no textures.
        run(&mut s, "symbol.delete", json!({"name": "Mark"}));
        let written = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128}))).len();
        assert_eq!(count(&s, asset), Ok(written), "{format} without graphics");
    }
    // The opacity map of a translucent face is a file of an OBJ alone.
    let (mut s, asset) = mapped("obj");
    let opaque = count(&s, asset).unwrap();
    let object = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0].0;
    run(&mut s, "transparency.set", json!({"ids": [object], "opacity": 50}));
    assert!(opaque > 2 && count(&s, asset).unwrap() > opaque, "{opaque}");
}

/// Two graphics that look the same at 128 pixels and differ at the default texture size are two files, and the count says
/// so. One graphic on both caps is one file at every size.
#[test]
fn the_mesh_file_count_tells_graphics_apart_that_only_differ_at_the_export_size() {
    let mut s = session();
    let mark = |s: &mut Session, name: &str, dot: bool| {
        let red = run(s, "path.create", json!({"d": "M300 300L310 300L310 320L300 320Z"}))["id"].clone();
        run(s, "paint.setFill", json!({"color": "#ff0000"}));
        let mut ids = json!([red]);
        if dot {
            // 0.05 pt wide in the middle: a few hundredths of a 128-pixel texture's pixel, half a pixel at 1024.
            let green = run(s, "path.create", json!({"d": "M304.975 309.975L305.025 309.975L305.025 310.025L304.975 310.025Z"}))["id"].clone();
            run(s, "paint.setFill", json!({"color": "#00ff00"}));
            ids = json!([red, green]);
        }
        run(s, "threeD.addGraphic", json!({"name": name, "ids": ids}));
    };
    mark(&mut s, "Plain", false);
    mark(&mut s, "Dotted", true);
    let id = run(&mut s, "path.create", json!({"d": "M100 100L200 100L200 200L100 200Z"}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#0000ff"}));
    run(&mut s, "effect.apply", json!({"effect": "threeD.extrude", "params": {"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "depth": 20.0}}));
    let asset = run(&mut s, "assets.add3D", json!({"ids": [id], "format": "usda"}))["assets"][0].as_u64().unwrap();
    for (back, small, full) in [("Plain", 2, 2), ("Dotted", 2, 3)] {
        let graphics = json!([{"symbol": "Plain"}, {"symbol": back, "face": "back"}]);
        run(&mut s, "effect.setParams", json!({"ids": [id], "index": 0, "params": {"graphics": graphics}}));
        assert_eq!(files(&run(&mut s, "assets.export3D", json!({"textureSize": 128}))).len(), small, "{back} at 128");
        assert_eq!(files(&run(&mut s, "assets.export3D", json!({}))).len(), full, "{back} at the default size");
        let d = &s.doc().unwrap().doc;
        assert_eq!(crate::cmd::mesh_file_count(d, d.asset(asset).unwrap()), Ok(full), "{back}");
    }
}

/// The count has the pictures of a gradient, one that follows the outline included, and a pattern, and the opacity map of a
/// pattern's gaps in an OBJ.
#[test]
fn the_mesh_file_count_has_the_pictures_of_gradients_and_patterns() {
    let counted = |s: &Session, asset: u64| {
        let d = &s.doc().unwrap().doc;
        crate::cmd::mesh_file_count(d, d.asset(asset).unwrap())
    };
    for (format, gradient, pattern) in [("usda", 2, 2), ("usdz", 1, 1), ("gltf", 1, 1), ("obj", 3, 4)] {
        let (mut s, asset) = painted(format);
        for (kind, params) in [("linear", red_to_blue()), ("contour", contour_from("#00ff00"))] {
            fill_with_gradient(&mut s, asset, params);
            assert_eq!(files(&run(&mut s, "assets.export3D", json!({}))).len(), gradient, "{format} {kind} gradient");
            assert_eq!(counted(&s, asset), Ok(gradient), "{format} {kind} gradient");
        }
        fill_with_bars(&mut s, asset);
        assert_eq!(files(&run(&mut s, "assets.export3D", json!({}))).len(), pattern, "{format} pattern");
        assert_eq!(counted(&s, asset), Ok(pattern), "{format} pattern");
    }
}

/// Two halves that meet inside a pixel at 128 pixels, and between two pixels at the default texture size, let the face show
/// through at 128 alone. The count then has neither the second picture nor the opacity map that only 128 pixels would need.
#[test]
fn the_mesh_file_count_leaves_out_files_that_only_a_small_texture_needs() {
    let mut s = session();
    let red = |s: &mut Session, d: &str| {
        let id = run(s, "path.create", json!({"d": d}))["id"].clone();
        run(s, "paint.setFill", json!({"color": "#ff0000"}));
        id
    };
    let whole = red(&mut s, "M400 100L656 100L656 356L400 356Z");
    run(&mut s, "threeD.addGraphic", json!({"name": "Whole", "ids": [whole]}));
    // The face is 256 pt wide: 101 pt from its side is pixel 50.5 of 128, and 404 of 1024.
    let halves = [red(&mut s, "M400 100L501 100L501 356L400 356Z"), red(&mut s, "M501 100L656 100L656 356L501 356Z")];
    run(&mut s, "threeD.addGraphic", json!({"name": "Halves", "ids": halves}));
    let id = run(&mut s, "path.create", json!({"d": "M100 100L356 100L356 356L100 356Z"}))["id"].as_u64().unwrap();
    run(&mut s, "effect.apply", json!({"effect": "threeD.extrude", "params": {"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "depth": 20.0}}));
    let asset = run(&mut s, "assets.add3D", json!({"ids": [id], "format": "usda"}))["assets"][0].as_u64().unwrap();
    let clear = json!({"stops": [{"offset": 0, "color": "#0000ff", "opacity": 0}, {"offset": 1, "color": "#0000ff", "opacity": 0}]});
    let both = json!([{"symbol": "Whole"}, {"symbol": "Halves", "face": "back"}]);
    for (format, fill, graphics, small, full) in
        [("usda", json!({"color": "#0000ff"}), both, 3, 2), ("obj", json!({"gradient": clear}), json!([{"symbol": "Halves"}]), 6, 5)]
    {
        run(&mut s, "select.set", json!({"ids": [id]}));
        run(&mut s, "paint.setFill", fill);
        run(&mut s, "effect.setParams", json!({"ids": [id], "index": 0, "params": {"graphics": graphics}}));
        run(&mut s, "assets.set3DFormat", json!({"assets": [asset], "format": format}));
        assert_eq!(files(&run(&mut s, "assets.export3D", json!({"textureSize": 128}))).len(), small, "{format} at 128");
        assert_eq!(files(&run(&mut s, "assets.export3D", json!({}))).len(), full, "{format} at the default size");
        let d = &s.doc().unwrap().doc;
        assert_eq!(crate::cmd::mesh_file_count(d, d.asset(asset).unwrap()), Ok(full), "{format}");
    }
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
