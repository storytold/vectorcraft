use std::io::Cursor;

use serde_json::{Value, json};
#[cfg(not(target_arch = "wasm32"))]
use vectorcraft_doc::MaterialAlpha;
use vectorcraft_doc::MaterialMapRole as Role;
use vectorcraft_doc::{Appearance, Document, MaterialMap, NodeId, SurfaceMaterial};

use crate::Session;

include!("../../../../engine/src/tests/support/cmd/materials/tests.rs");

fn painted(doc: &Document) -> ([u8; 4], [u8; 4]) {
    let rendered = vectorcraft_render::Renderer::new().render_region_with(
        doc,
        craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0),
        1.0,
        &vectorcraft_render::RenderOptions::default(),
    );
    let pixel = |x, y| {
        let start = ((y * rendered.width + x) * 4) as usize;
        <[u8; 4]>::try_from(&rendered.pixels[start..start + 4]).unwrap()
    };
    (pixel(25, 50), pixel(75, 50))
}

#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
#[test]
fn imported_material_names_reserve_space_for_the_collision_suffix() {
    let mut s = set_up();
    let data = vectorcraft_format::base64_encode(&texture_zip());
    for (base, stem) in [("a".repeat(255), "a".repeat(254)), ("b".repeat(256), "b".repeat(254)), (format!("{}éz", "c".repeat(253)), "c".repeat(253))]
    {
        command(&mut s, "material.new", json!({"name": base}));
        for n in [2, 3] {
            let imported = command(&mut s, "material.import", json!({"name":"Sample.zip","dataBase64":data,"materialName":base}));
            let expected = format!("{stem} {n}");
            assert_eq!(imported["name"], expected);
            let doc = &s.doc().unwrap().doc;
            assert!(doc.material(&base).unwrap().surface.maps.is_empty());
            assert!(doc.material(&expected).is_some_and(|preset| preset.valid() && !preset.surface.maps.is_empty()));
        }
    }
}

/// Import, apply and save a live, textured plane through the same commands the panel runs.
/// The image map must actually draw two different colors and survive without its library entry.
#[test]
fn material_texture_renders_and_remains_applied_after_deleting_the_preset() {
    let mut s = set_up();
    let name = import(&mut s);
    let id = NodeId(command(&mut s, "path.create", json!({"d":"M10 10 L90 10 L90 90 L10 90 Z"}))["id"].as_u64().unwrap());
    command(&mut s, "effect.apply", json!({"effect":"threeD.rotate","item":null,"params":{"rotationX":0,"rotationY":0,"rotationZ":0,"shade":false}}));
    let before = s.doc().unwrap().history.undo.len();
    command(&mut s, "material.apply", json!({"name": name, "ids":[id.0]}));
    assert_eq!(s.doc().unwrap().history.undo.len(), before + 1);
    let doc = &s.doc().unwrap().doc;
    let fx = &doc.node(id).unwrap().appearance.effects[0];
    assert_eq!(fx.params["render"]["mode"], "rendered");
    let rendered = painted(doc);
    assert!(rendered.0[0] > rendered.0[2] && rendered.1[2] > rendered.1[0], "expected the two painted halves: {rendered:?}");
    command(&mut s, "material.delete", json!({"name": name}));
    let doc = &s.doc().unwrap().doc;
    assert!(doc.materials.is_empty());
    assert_eq!(painted(doc), rendered);
    let back = vectorcraft_format::load(&vectorcraft_format::save_file(doc)).unwrap();
    assert!(back.materials.is_empty());
    assert_eq!(painted(&back), rendered, "the applied texture resources survive native save");
    command(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.materials.len(), 1);
}

/// A graphic keeps the object it is mapped on from being drawn as an image. The faces have the average color of the
/// texture of its material, whether the graphic or the material is added last, and the reply of that command
/// says why there is no image. Clearing the material brings the color of the object back.
#[test]
fn an_object_with_a_mapped_graphic_has_the_color_of_its_material() {
    let mut colors = vec![];
    for material_last in [false, true] {
        let mut s = set_up();
        let name = import(&mut s);
        let mark = command(&mut s, "path.create", json!({"d":"M0 0 L8 0 L8 8 L0 8 Z"}))["id"].clone();
        command(&mut s, "threeD.addGraphic", json!({"name": "Mark", "ids": [mark]}));
        let id = command(&mut s, "path.create", json!({"d":"M10 10 L90 10 L90 90 L10 90 Z"}))["id"].clone();
        command(
            &mut s,
            "effect.apply",
            json!({"effect":"threeD.rotate","item":null,"params":{"rotationX":0,"rotationY":0,"rotationZ":0,"shade":false}}),
        );
        let own = painted(&s.doc().unwrap().doc);
        let mut steps = [("material.apply", json!({"name": name, "ids": [id]})), ("threeD.mapGraphic", json!({"symbol": "Mark", "ids": [id]}))];
        if material_last {
            steps.reverse();
        }
        let replies = steps.map(|(step, params)| {
            let before = s.doc().unwrap().history.undo.len();
            let warning = command(&mut s, step, params)["warning"].clone();
            (warning, s.doc().unwrap().history.undo.len() - before)
        });
        let why = json!(vectorcraft_render::effects::rendered::OPAQUE_ONLY);
        assert_eq!(replies, [(Value::Null, 1), (why, 1)], "material last: {material_last}");
        // One half of the texture is red and the other blue, with little green in both.
        let (left, right) = painted(&s.doc().unwrap().doc);
        let [red, green, blue, alpha] = left;
        assert!(left == right && red.abs_diff(blue) <= 1 && green < red / 2 && alpha == 255, "material last: {material_last}, {left:?}, {right:?}");
        colors.push(left);
        command(&mut s, "material.clear", json!({"ids": [id]}));
        assert_eq!(painted(&s.doc().unwrap().doc), own, "material last: {material_last}");
    }
    assert_eq!(colors[0], colors[1]);
}

/// A texture that can't be read stops its material, even when the effect draws shaded faces or is hidden.
/// The object stays as it is.
#[test]
fn a_material_with_a_texture_that_is_no_image_is_refused() {
    let mut s = set_up();
    let name = import(&mut s);
    let mark = command(&mut s, "path.create", json!({"d":"M0 0 L8 0 L8 8 L0 8 Z"}))["id"].clone();
    command(&mut s, "threeD.addGraphic", json!({"name": "Mark", "ids": [mark]}));
    let id = command(&mut s, "path.create", json!({"d":"M10 10 L90 10 L90 90 L10 90 Z"}))["id"].clone();
    let key = s.doc().unwrap().doc.material(&name).unwrap().surface.maps[&Role::BaseColor].key.clone();
    let mut cut = png();
    cut.truncate(cut.len() - 20);
    assert_eq!(vectorcraft_doc::header_size(&cut), Some((8, 4)));
    for (state, step) in [
        ("a shape", None),
        ("an image", Some(("effect.apply", json!({"effect":"threeD.rotate","item":null,"params":{"shade":false}})))),
        ("a mapped graphic", Some(("threeD.mapGraphic", json!({"symbol": "Mark", "ids": [id]})))),
        ("a later effect too", Some(("effect.apply", json!({"effect":"path.offsetPath","item":null,"params":{"offset":5}})))),
        ("a hidden 3D effect", Some(("effect.setParams", json!({"ids": [id], "index": 0, "item": null, "visible": false})))),
    ] {
        if let Some((step, params)) = step {
            command(&mut s, step, params);
        }
        for (kind, bytes) in [("no image", b"no image".as_slice()), ("cut", cut.as_slice())] {
            s.edit("Set Up", |d, _| {
                d.images.insert(key.clone(), vectorcraft_doc::ImageBlob::png(bytes.to_vec()));
                Ok(())
            })
            .unwrap();
            let (original, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
            let error = s.execute("material.apply", &json!({"name": name, "ids": [id]})).unwrap_err().to_string();
            assert!(error.contains("texture"), "{state}, {kind}: {error}");
            assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &original), "{state}, {kind}");
            assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{state}, {kind}");
        }
    }
}

/// An object that can be drawn neither as an image nor with its shaded faces is refused and stays as it is. The image
/// shows solid colors only, and the copies of this gradient in the faces pass their limit of 256 MiB. A base color
/// takes the place of the gradient in the faces, so a material that has one is accepted. An object without a fill or
/// stroke has nothing to draw, so it takes each material.
#[test]
fn a_material_whose_faces_can_not_be_drawn_either_is_refused() {
    use vectorcraft_doc::AppearanceItem;
    use vectorcraft_render::effects;

    let mut s = set_up();
    let id = large_gradient_shape(&mut s);
    command(&mut s, "material.new", json!({"name": "Unlit", "surface": {"unlit": true}}));
    command(&mut s, "material.new", json!({"name": "Blue", "surface": {"unlit": true, "baseColor": [0.0, 0.0, 1.0, 1.0]}}));
    for (name, drawn) in [("Unlit", false), ("Blue", true), ("Unlit", false)] {
        let (original, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        let reply = s.execute("material.apply", &json!({"name": name, "ids": [id.0]}));
        let now = s.doc().unwrap();
        if drawn {
            assert_eq!(reply.unwrap(), json!({"ids": [id.0], "warning": effects::rendered::OPAQUE_ONLY}));
            let mut faces = Vec::new();
            effects::solid_art_in(Some(&now.doc), now.doc.node(id).unwrap()).unwrap().walk(&mut |n| {
                if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first() {
                    faces.push(f.paint.color().map(|c| c.to_rgb().map(|v| (v * 255.0).round())));
                }
            });
            faces.dedup();
            assert_eq!(faces, [Some([0.0, 0.0, 255.0])], "each face has the base color of the material");
            assert_eq!(now.history.undo.len(), undo + 1);
        } else {
            let error = reply.unwrap_err().to_string();
            assert!(error.contains("complex"), "{error}");
            assert!(std::sync::Arc::ptr_eq(&now.doc, &original));
            assert_eq!(now.history.undo.len(), undo);
        }
    }
    s.edit("Set Up", |doc, _| {
        let look = &mut doc.node_mut(id).unwrap().appearance;
        look.items.clear();
        look.effects.push(effects::new_effect("path.offsetPath", &json!({"offset": 5})).unwrap());
        Ok(())
    })
    .unwrap();
    assert_eq!(command(&mut s, "material.apply", json!({"name": "Unlit", "ids": [id.0]})), json!({"ids": [id.0]}));
}

/// An object drawn in the base color of its material is not left without faces: when the faces can't be drawn with the
/// gradient of the object, clearing the material is refused, and so is a material that needs no Rendered mode. This holds
/// in each render mode. An object that is not drawn with its material either can have it cleared.
#[test]
fn a_change_that_gives_the_faces_a_gradient_they_can_not_be_drawn_with_is_refused() {
    use vectorcraft_render::effects;

    let mut s = set_up();
    let id = large_gradient_shape(&mut s);
    command(&mut s, "material.new", json!({"name": "Satin", "surface": {"roughness": 0.5}}));
    command(&mut s, "material.new", json!({"name": "Blue", "surface": {"unlit": true, "baseColor": [0.0, 0.0, 1.0, 1.0]}}));
    command(&mut s, "material.apply", json!({"name": "Blue", "ids": [id.0]}));
    for mode in ["rendered", "shaded"] {
        s.edit("Set Up", |doc, _| {
            doc.node_mut(id).unwrap().appearance.effects[0].params[effects::RENDER]["mode"] = json!(mode);
            Ok(())
        })
        .unwrap();
        for (step, params) in [("material.clear", json!({"ids": [id.0]})), ("material.apply", json!({"name": "Satin", "ids": [id.0]}))] {
            let (original, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
            let error = s.execute(step, &params).unwrap_err().to_string();
            let now = s.doc().unwrap();
            assert!(error.contains("complex"), "{mode}, {step}: {error}");
            assert!(std::sync::Arc::ptr_eq(&now.doc, &original), "{mode}, {step}");
            assert_eq!(now.history.undo.len(), undo, "{mode}, {step}");
        }
    }
    s.edit("Set Up", |doc, _| {
        doc.node_mut(id).unwrap().appearance.effects[0].params[effects::MATERIAL] =
            json!(SurfaceMaterial { unlit: true, ..SurfaceMaterial::default() });
        Ok(())
    })
    .unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    assert_eq!(command(&mut s, "material.clear", json!({"ids": [id.0]}))["ids"], json!([id.0]), "no faces are lost");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
}

/// A new shape with 200 corners, whose only paint is a gradient with so many stops that its copies in the faces of an
/// extruded solid pass their limit.
fn large_gradient_shape(s: &mut Session) -> NodeId {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{AppearanceItem, FillLayer};

    let corners = (0..200).map(|k| {
        let (y, x) = (f64::from(k) * std::f64::consts::TAU / 200.0).sin_cos();
        format!("{} {}", 50.0 + 40.0 * x, 50.0 + 40.0 * y)
    });
    let d = format!("M{} Z", corners.collect::<Vec<_>>().join(" L"));
    let id = NodeId(command(s, "path.create", json!({"d": d}))["id"].as_u64().unwrap());
    // One copy takes 4 MiB, and each face of the sides has two.
    let count = (4 << 20) / std::mem::size_of::<GradientStop>();
    let stops = (0..count).map(|i| GradientStop::new(i as f32 / count as f32, Color::rgb(1.0, 0.0, 0.0))).collect();
    let ramp = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    s.edit("Set Up", |doc, _| {
        doc.node_mut(id).unwrap().appearance.items = vec![AppearanceItem::Fill(FillLayer::new(ramp))];
        Ok(())
    })
    .unwrap();
    id
}

/// The fill's 3D effect takes a material although a texture of the stroke's own 3D effect can't be read. The reply
/// tells of that texture, and the stroke stays as it is.
#[test]
fn applying_a_material_warns_about_an_unread_texture_on_the_stroke() {
    use vectorcraft_render::effects;

    let mut s = set_up();
    let name = import(&mut s);
    let id = NodeId(command(&mut s, "path.create", json!({"d":"M10 10 L90 10 L90 90 L10 90 Z"}))["id"].as_u64().unwrap());
    let broken =
        SurfaceMaterial { maps: [(Role::BaseColor, MaterialMap { key: "Missing".into(), linear: false })].into(), ..SurfaceMaterial::default() };
    let fill = effects::new_effect(effects::ROTATE, &json!({"render":{"mode":"rendered"},"shade":false})).unwrap();
    let mut stroke = fill.clone();
    stroke.params[effects::MATERIAL] = json!(broken);
    s.edit("Set Up", |doc, _| {
        let node = doc.node_mut(id).unwrap();
        node.appearance = Appearance::default_art().into();
        node.appearance.items[0].effects_mut().push(fill);
        node.appearance.items[1].effects_mut().push(stroke.clone());
        Ok(())
    })
    .unwrap();
    let before = s.doc().unwrap();
    let warning = effects::rendered::unread_surface_texture(&before.doc, &broken).unwrap();
    let key = before.doc.material(&name).unwrap().surface.maps[&Role::BaseColor].key.clone();
    let undo = before.history.undo.len();

    let reply = command(&mut s, "material.apply", json!({"name": name, "ids": [id.0]}));
    assert_eq!(reply["ids"], json!([id.0]));
    assert_eq!(reply["warning"], json!(warning));
    let after = s.doc().unwrap();
    assert_eq!(after.history.undo.len(), undo + 1);
    let appearance = &after.doc.node(id).unwrap().appearance;
    assert_eq!(appearance.items[0].effects()[0].params[effects::MATERIAL]["maps"]["baseColor"]["key"], json!(key));
    assert_eq!(appearance.items[1].effects().as_slice(), &[stroke]);
}

#[test]
fn gltf_base_color_downsampling_is_linear_and_alpha_aware() {
    let mut s = set_up();
    for (i, alpha, transparent, expected) in [
        (0, "blend", true, [255, 255, 255, 128]),
        (1, "mask", true, [255, 255, 255, 128]),
        (2, "auto", true, [255, 255, 255, 128]),
        (3, "opaque", true, [188, 188, 188, 255]),
        (4, "opaque", false, [188, 188, 188, 255]),
    ] {
        let pixels = image::RgbaImage::from_fn(8192, 1, |x, _| {
            image::Rgba(if x.is_multiple_of(2) { [0, 0, 0, if transparent { 0 } else { 255 }] } else { [255; 4] })
        });
        let mut bytes = Cursor::new(Vec::new());
        pixels.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let name = format!("Color {i}");
        command(&mut s, "material.new", json!({"name":name,"surface":{"alpha":alpha}}));
        command(
            &mut s,
            "material.setMap",
            json!({"name":name,"role":"baseColor","linear":false,"dataBase64":vectorcraft_format::base64_encode(&bytes.into_inner())}),
        );
        let exported = command(&mut s, "material.export", json!({"name":name,"format":"gltf"}));
        let smaller = "The glTF material has pictures of at most 4096 pixels along a side; larger maps were made smaller.";
        assert_eq!(exported["warnings"], json!([smaller]));
        let imported = command(
            &mut s,
            "material.import",
            json!({"name":"Color.gltf","materialName":format!("Imported {i}"),"dataBase64":exported["dataBase64"]}),
        );
        let doc = &s.doc().unwrap().doc;
        let back = doc.material(imported["name"].as_str().unwrap()).unwrap();
        let map = &back.surface.maps[&Role::BaseColor];
        let (image, _) = vectorcraft_doc::decode::decode_within(&doc.images[&map.key].bytes, 1 << 20).unwrap().unwrap();
        let rgba = image.to_rgba8();
        assert_eq!(rgba.dimensions(), (4096, 1));
        assert_eq!(rgba.get_pixel(2048, 0).0, expected, "{alpha}, transparent={transparent}");
    }
}

#[test]
fn gltf_combines_crossed_map_aspects_in_base_and_metallic_roughness() {
    let mut s = set_up();
    command(&mut s, "material.new", json!({"name":"Crossed","surface":{"alpha":"blend"}}));
    for (role, w, h, sample) in
        [("baseColor", 128, 1, [255, 0, 0, 255]), ("opacity", 1, 128, [128; 4]), ("roughness", 128, 1, [64; 4]), ("metallic", 1, 128, [192; 4])]
    {
        let pixels = image::RgbaImage::from_pixel(w, h, image::Rgba(sample));
        let mut bytes = Cursor::new(Vec::new());
        pixels.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        command(&mut s, "material.setMap", json!({"name":"Crossed","role":role,"dataBase64":vectorcraft_format::base64_encode(&bytes.into_inner())}));
    }
    let exported = command(&mut s, "material.export", json!({"name":"Crossed","format":"gltf"}));
    let bytes = vectorcraft_format::base64_decode(exported["dataBase64"].as_str().unwrap()).unwrap();
    let scene = craft_mesh::gltf::read(&bytes, &craft_mesh::Limits::default(), &mut |_| None).unwrap();
    let material = &scene.materials[0];
    for (texture, expected) in [
        (material.base_color_texture.as_ref().unwrap(), [255, 0, 0, 128]),
        (material.metallic_roughness_texture.as_ref().unwrap(), [255, 64, 192, 255]),
    ] {
        let pixels = image::load_from_memory(scene.images[texture.image].data.as_ref().unwrap()).unwrap().to_rgba8();
        assert_eq!(pixels.dimensions(), (128, 128));
        for y in 0..128 {
            for x in 0..128 {
                assert_eq!(pixels.get_pixel(x, y).0, expected, "pixel ({x}, {y})");
            }
        }
    }
}

#[test]
fn gltf_height_conversion_respects_each_surface_wrap_axis() {
    let mut s = set_up();
    let heights = [63, 126, 63, 0];
    let image = image::RgbaImage::from_fn(4, 4, |x, y| {
        let h = (heights[x as usize] + heights[y as usize]) as u8;
        image::Rgba([h, h, h, 255])
    });
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let data = vectorcraft_format::base64_encode(&bytes.into_inner());
    for (i, wrap) in [["repeat", "clamp"], ["mirror", "repeat"], ["repeat", "repeat"], ["clamp", "mirror"]].into_iter().enumerate() {
        let name = format!("Height {i}");
        command(&mut s, "material.new", json!({"name":name,"surface":{"heightScale":1.0,"wrap":wrap}}));
        command(&mut s, "material.setMap", json!({"name":name,"role":"height","dataBase64":data,"linear":true}));
        let exported = command(&mut s, "material.export", json!({"name":name,"format":"gltf"}));
        let imported = command(
            &mut s,
            "material.import",
            json!({"name":"Height.gltf","materialName":format!("Normal {i}"),"dataBase64":exported["dataBase64"]}),
        );
        let doc = &s.doc().unwrap().doc;
        let back = doc.material(imported["name"].as_str().unwrap()).unwrap();
        let map = &back.surface.maps[&Role::Normal];
        let (normal, _) = vectorcraft_doc::decode::decode_within(&doc.images[&map.key].bytes, 1 << 20).unwrap().unwrap();
        let actual = normal.to_rgba8().get_pixel(0, 0).0;
        let [gx, gy] = wrap.map(|mode| if mode == "repeat" { 63.0 / 255.0 } else { 31.5 / 255.0 });
        let length = (gx * gx + gy * gy + 1.0_f32).sqrt();
        let expected = [0.5 - gx / length / 2.0, 0.5 + gy / length / 2.0, 0.5 + 1.0 / length / 2.0, 1.0].map(|v| (v * 255.0).round() as u8);
        assert_eq!(actual, expected, "exported normal sample for {wrap:?}");
    }
}

/// The open-format package keeps mapping parameters and original map bytes. Its MaterialX
/// document is valid XML, and the glTF formats can re-import their editable base-color map.
#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
#[test]
fn material_package_and_gltf_exchange_keep_the_surface() {
    let mut s = set_up();
    let name = import(&mut s);
    let original = s.doc().unwrap().doc.material(&name).unwrap().clone();
    for format in ["zip", "gltf", "glb"] {
        let exported = command(&mut s, "material.export", json!({"name": name, "format": format}));
        let file = format!("Exchange.{format}");
        let data = exported["dataBase64"].as_str().unwrap();
        let imported = command(&mut s, "material.import", json!({"name": file, "dataBase64": data, "materialName": format!("Reimport {format}")}));
        let doc = &s.doc().unwrap().doc;
        let back = doc.material(imported["name"].as_str().unwrap()).unwrap();
        assert_eq!(back.surface.base_color, original.surface.base_color);
        assert_eq!(back.surface.roughness, original.surface.roughness);
        assert_eq!(back.surface.metallic, original.surface.metallic);
        let map = &back.surface.maps[&Role::BaseColor];
        assert!(doc.images.contains_key(&map.key));
        if format == "zip" {
            assert_eq!(back.surface, original.surface);
            let bytes = vectorcraft_format::base64_decode(data).unwrap();
            let mut archived = craft_zip::Archive::open(&bytes, craft_zip::Limits { max_entries: 16, max_total_bytes: 1 << 20 }).unwrap();
            let mtlx = archived.read("material.mtlx", 1 << 20).unwrap().unwrap();
            assert!(craft_materialx::Document::parse(&mtlx).is_ok());
        }
    }
}

/// Bad textures and unknown resource keys do not create an entry or an undo step.
#[test]
fn invalid_material_input_is_transactional() {
    let mut s = set_up();
    let original = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    #[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
    {
        let mut zip = craft_zip::Writer::new();
        zip.add("Sample_BaseColor.png", b"invalid image", craft_zip::Compression::Stored).unwrap();
        assert!(
            s.execute(
                "material.import",
                &json!({
                    "name":"bad.zip","dataBase64":vectorcraft_format::base64_encode(&zip.finish().unwrap())
                })
            )
            .is_err()
        );
    }
    assert!(s.execute("material.import", &json!({"name":"bad.png","dataBase64":vectorcraft_format::base64_encode(b"invalid image")})).is_err());
    assert!(s.execute("material.new", &json!({"name":"Missing","surface":{"maps":{"baseColor":{"key":"missing"}}}})).is_err());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &original));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn user_material_library_files_are_separate_from_document_entries() {
    let directory = vectorcraft_testkit::TempDir::new("user-material-library");
    let mut s = set_up();
    s.material_library_dir = Some(directory.to_string_lossy().into_owned());
    let name = import(&mut s);
    let saved = command(&mut s, "material.library.save", json!({"name": name}));
    let id = saved["id"].as_str().unwrap();
    assert_eq!(command(&mut s, "material.library.list", json!({}))["materials"].as_array().unwrap().len(), 1);
    command(&mut s, "material.delete", json!({"name": name}));
    command(&mut s, "material.library.load", json!({"id": id}));
    command(&mut s, "material.library.remove", json!({"id": id}));
    assert_eq!(s.doc().unwrap().doc.materials.len(), 1);
    assert!(command(&mut s, "material.library.list", json!({}))["materials"].as_array().unwrap().is_empty());
}

/// An object with a library material and mapped graphics exports with the material's maps and
/// without the graphics, on every face, and the reply says so.
#[test]
fn graphics_on_a_library_material_are_left_out_of_the_export_with_a_warning() {
    let mut s = set_up();
    let name = import(&mut s);
    let mark = command(&mut s, "path.create", json!({"d":"M0 0 L10 0 L10 10 L0 10 Z"}))["id"].clone();
    command(&mut s, "threeD.addGraphic", json!({"name":"Mark","ids":[mark]}));
    let id = command(&mut s, "path.create", json!({"d":"M10 10 L90 10 L90 90 L10 90 Z"}))["id"].as_u64().unwrap();
    command(&mut s, "effect.apply", json!({"effect":"threeD.extrude","params":{"depth":20}}));
    command(&mut s, "material.apply", json!({"name":name,"ids":[id]}));
    let assets = command(&mut s, "assets.add3D", json!({"ids":[id]}))["assets"].clone();
    let plain = command(&mut s, "assets.export3D", json!({"assets":assets}));
    assert!(plain["files"].is_array() && plain["warnings"].is_null(), "{}", plain["warnings"]);
    // A graphic past the end of the side does not show, so nothing is left out.
    command(&mut s, "threeD.mapGraphic", json!({"symbol":"Mark","face":"side","y":5000,"ids":[id]}));
    let past = command(&mut s, "assets.export3D", json!({"assets":assets}));
    assert!(past["files"].is_array() && past["warnings"].is_null(), "{}", past["warnings"]);
    for face in ["side", "front"] {
        // The graphic of this face alone: `threeD.mapGraphic` would keep the one on the face before it.
        let graphics = json!([{"symbol":"Mark","face":face,"x":0,"y":0,"scale":100}]);
        command(&mut s, "select.set", json!({"ids":[id]}));
        command(&mut s, "effect.setParams", json!({"index":0,"params":{"graphics":graphics}}));
        for format in ["gltf", "usda", "usdz", "obj"] {
            command(&mut s, "assets.set3DFormat", json!({"assets":assets,"format":format}));
            let exported = command(&mut s, "assets.export3D", json!({"assets":assets}));
            assert!(!exported["files"].as_array().unwrap().is_empty());
            let warnings: Vec<&str> = exported["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
            assert!(warnings.iter().any(|w| w.contains("Graphics on a surface with a library material")), "{face} {format}: {warnings:?}");
        }
    }
}

/// A graphic in a hole of the front shows on nothing, so the export with a library material gives no
/// warning until the graphic reaches past the hole's edge.
#[test]
fn a_graphic_in_a_hole_of_a_library_material_surface_gives_no_warning() {
    let mut s = set_up();
    let name = import(&mut s);
    let mark = command(&mut s, "path.create", json!({"d":"M0 0 L10 0 L10 10 L0 10 Z"}))["id"].clone();
    command(&mut s, "threeD.addGraphic", json!({"name":"Mark","ids":[mark]}));
    let holed = "M0 0 L100 0 L100 100 L0 100 Z M40 40 L40 60 L60 60 L60 40 Z";
    let id = command(&mut s, "path.create", json!({"d":holed}))["id"].as_u64().unwrap();
    command(&mut s, "effect.apply", json!({"effect":"threeD.extrude","params":{"depth":20}}));
    command(&mut s, "material.apply", json!({"name":name,"ids":[id]}));
    let assets = command(&mut s, "assets.add3D", json!({"ids":[id]}))["assets"].clone();
    // The hole reaches 10 pt from the center of the front, and the graphic 5 pt from its own.
    for (x, shows) in [(0, false), (8, true)] {
        let graphics = json!([{"symbol":"Mark","face":"front","x":x,"y":0,"scale":100}]);
        command(&mut s, "select.set", json!({"ids":[id]}));
        command(&mut s, "effect.setParams", json!({"index":0,"params":{"graphics":graphics}}));
        let exported = command(&mut s, "assets.export3D", json!({"assets":assets}));
        assert!(!exported["files"].as_array().unwrap().is_empty());
        let warned = exported["warnings"].to_string().contains("Graphics on a surface with a library material");
        assert_eq!(warned, shows, "{x}: {}", exported["warnings"]);
    }
}

/// Asset Export carries the actual material and its transformed UV coordinates with the mesh.
#[test]
fn material_asset_export_keeps_textures_and_mapping() {
    let mut s = set_up();
    let name = import(&mut s);
    for role in ["normal", "roughness", "metallic"] {
        command(&mut s, "material.setMap", json!({"name":name,"role":role,"dataBase64":vectorcraft_format::base64_encode(&png())}));
    }
    let mut surface = s.doc().unwrap().doc.material(&name).unwrap().surface.clone();
    surface.repeat = [2.0, 3.0];
    surface.offset = [0.25, 0.5];
    surface.rotation = 90.0;
    command(&mut s, "material.set", json!({"name":name,"surface":surface}));
    let id = command(&mut s, "path.create", json!({"d":"M10 10 L90 10 L90 90 L10 90 Z"}))["id"].as_u64().unwrap();
    command(&mut s, "effect.apply", json!({"effect":"threeD.rotate","item":null,"params":{"rotationX":0,"rotationY":0,"rotationZ":0,"shade":false}}));
    command(&mut s, "material.apply", json!({"name":name,"ids":[id]}));
    let assets = command(&mut s, "assets.add3D", json!({"ids":[id]}))["assets"].clone();
    let exported = command(&mut s, "assets.export3D", json!({"assets":assets}));
    let file = &exported["files"][0];
    assert!(file["name"].as_str().unwrap().ends_with(".gltf"));
    let data = vectorcraft_format::base64_decode(file["dataBase64"].as_str().unwrap()).unwrap();
    let scene = craft_mesh::gltf::read(&data, &craft_mesh::Limits::default(), &mut |_| None).unwrap();
    assert!(!scene.meshes.is_empty());
    let material = &scene.materials[scene.meshes[0].parts[0].material.unwrap()];
    for texture in [&material.base_color_texture, &material.metallic_roughness_texture, &material.normal_texture] {
        let texture = texture.as_ref().unwrap();
        assert!(texture.transform.is_none());
        assert!(scene.images[texture.image].data.is_some());
    }
    let mesh = &scene.meshes[0];
    assert!(!mesh.tangents.is_empty());
    let uvs = &mesh.uv_sets[0];
    assert!(uvs.iter().any(|uv| (uv[0] + 2.75).abs() < 1e-5));
    assert!(uvs.iter().any(|uv| (uv[1] - 2.5).abs() < 1e-5));
    // The other formats name the material's pictures, and hold them or have them beside the file.
    let mut files_in = |format: &str| -> Vec<(String, Vec<u8>)> {
        command(&mut s, "assets.set3DFormat", json!({"assets":assets,"format":format}));
        let exported = command(&mut s, "assets.export3D", json!({"assets":assets}));
        let file =
            |f: &Value| (f["name"].as_str().unwrap().to_string(), vectorcraft_format::base64_decode(f["dataBase64"].as_str().unwrap()).unwrap());
        let files: Vec<_> = exported["files"].as_array().unwrap().iter().map(file).collect();
        let d = &s.doc().unwrap().doc;
        let asset = d.asset(assets[0].as_u64().unwrap()).unwrap();
        assert_eq!(crate::cmd::mesh_file_count(d, asset), Ok(files.len()), "{format}");
        files
    };
    let picture = |files: &[(String, Vec<u8>)], name: &str| {
        let (_, bytes) = files.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no {name}"));
        assert_eq!(image::load_from_memory(bytes).unwrap().to_rgba8().dimensions(), (8, 4), "{name}");
    };
    let near = |a: f64, b: f64| (a - b).abs() < 1e-5;

    let obj = files_in("obj");
    let coords: Vec<Vec<f64>> = String::from_utf8(obj[0].1.clone())
        .unwrap()
        .lines()
        .filter_map(|l| l.strip_prefix("vt "))
        .map(|l| l.split(' ').map(|v| v.parse().unwrap()).collect())
        .collect();
    // Up from the picture's bottom, so 2.5 down is -1.5.
    assert!(coords.iter().any(|uv| near(uv[0], -2.75)) && coords.iter().any(|uv| near(uv[1], -1.5)), "{coords:?}");
    let mtl = String::from_utf8(obj[1].1.clone()).unwrap();
    for statement in ["map_Kd ", "map_Pr ", "map_Pm ", "norm "] {
        picture(&obj, mtl.lines().find_map(|l| l.strip_prefix(statement)).unwrap_or_else(|| panic!("no {statement}in {mtl}")));
    }

    let usda = files_in("usda");
    let layer = String::from_utf8(usda[0].1.clone()).unwrap();
    let named: Vec<&str> = layer.lines().filter_map(|l| l.trim().strip_prefix("asset inputs:file = @")?.strip_suffix('@')).collect();
    assert_eq!(named.len(), 3, "base color, metallic with roughness, and normal: {layer}");
    for name in named {
        picture(&usda, name);
    }
    let usdz = files_in("usdz");
    assert_eq!(usdz.len(), 1);
    assert!(usdz[0].0.ends_with(".usdz"));
}

/// The standalone MaterialX file inside an exported package can be reopened with its images,
/// even when the exported shader uses multiply nodes to retain edited scalar and color factors.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn standalone_materialx_reopens_with_editable_texture_factors() {
    let mut s = set_up();
    let name = import(&mut s);
    for role in ["roughness", "metallic", "height", "ambientOcclusion"] {
        command(&mut s, "material.setMap", json!({"name":name,"role":role,"dataBase64":vectorcraft_format::base64_encode(&png())}));
    }
    let mut surface = s.doc().unwrap().doc.material(&name).unwrap().surface.clone();
    surface.base_color = Some([0.5, 0.25, 0.75, 0.5]);
    surface.metallic = 0.75;
    surface.roughness = 0.25;
    surface.occlusion_strength = 0.5;
    surface.alpha = MaterialAlpha::Mask;
    surface.alpha_cutoff = 0.375;
    surface.repeat = [2.0, 3.0];
    command(&mut s, "material.set", json!({"name":name,"surface":surface}));
    let exported = command(&mut s, "material.export", json!({"name":name,"format":"zip"}));
    let bytes = vectorcraft_format::base64_decode(exported["dataBase64"].as_str().unwrap()).unwrap();
    let mut archive = craft_zip::Archive::open(&bytes, craft_zip::Limits { max_entries: 16, max_total_bytes: 1 << 20 }).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("materialx-exchange");
    for index in 0..archive.len() {
        let name = archive.entry_name(index).unwrap().unwrap();
        if name == "material.mtlx" || name.starts_with("maps/") {
            assert!(!craft_zip::has_traversal_component(&name));
            let path = dir.join(&name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, archive.read(&name, 1 << 20).unwrap().unwrap()).unwrap();
        }
    }
    let result = command(&mut s, "material.import", json!({"path":dir.join("material.mtlx").to_string_lossy(),"materialName":"Standalone"}));
    let doc = &s.doc().unwrap().doc;
    let back = &doc.material(result["name"].as_str().unwrap()).unwrap().surface;
    assert_eq!(back.base_color, surface.base_color);
    assert_eq!(back.roughness, surface.roughness);
    assert_eq!(back.metallic, surface.metallic);
    assert_eq!(back.repeat, surface.repeat);
    assert_eq!(back.alpha, MaterialAlpha::Mask);
    assert_eq!(back.alpha_cutoff, surface.alpha_cutoff);
    assert_eq!(result["warnings"], json!([]));
    for role in [Role::BaseColor, Role::Metallic, Role::Roughness, Role::Height] {
        assert_eq!(back.maps[&role].key, surface.maps[&role].key);
    }
    // The exported MaterialX graph multiplies the AO image. The standalone importer bakes that
    // operation, instead of mistaking it for glTF's distinct occlusion-strength interpolation.
    assert_eq!(back.occlusion_strength, 1.0);
    let ao = &doc.images[&back.maps[&Role::AmbientOcclusion].key];
    let (image, _) = vectorcraft_doc::decode::decode_within(&ao.bytes, 1 << 20).unwrap().unwrap();
    assert_eq!(image.to_luma16().get_pixel(0, 0).0[0], 32768);
}

/// A color3 tint times a float image samples just the first channel as linear data.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn materialx_tints_float_images_without_treating_the_channels_as_color() {
    let directory = vectorcraft_testkit::TempDir::new("materialx-tinted-float");
    std::fs::write(directory.join("color.png"), png()).unwrap();
    let file = directory.join("tinted.mtlx");
    std::fs::write(
        &file,
        r#"<materialx version="1.38">
  <image name="Gray" type="float"><input name="file" type="filename" value="color.png" colorspace="srgb_texture"/></image>
  <multiply name="Tint" type="color3"><input name="in1" type="color3" value="0.5,0.25,0.75"/><input name="in2" type="float" nodename="Gray"/></multiply>
  <multiply name="Glow" type="color3"><input name="in1" type="color3" value="8,2,0.5"/><input name="in2" type="float" nodename="Gray"/></multiply>
  <standard_surface name="Surface" type="surfaceshader">
    <input name="base" type="float" value="0.5"/><input name="base_color" type="color3" nodename="Tint"/>
    <input name="emission" type="float" value="0.5"/><input name="emission_color" type="color3" nodename="Glow"/>
  </standard_surface>
  <surfacematerial name="Material" type="material"><input name="surfaceshader" type="surfaceshader" nodename="Surface"/></surfacematerial>
</materialx>"#,
    )
    .unwrap();
    let mut s = set_up();
    let result = command(&mut s, "material.import", json!({"path":file.to_string_lossy()}));
    let doc = &s.doc().unwrap().doc;
    let surface = &doc.material(result["name"].as_str().unwrap()).unwrap().surface;
    assert_eq!(surface.base_color, Some([0.25, 0.125, 0.375, 1.0]));
    assert_eq!(surface.emissive, [4.0, 1.0, 0.25]);
    let base = &surface.maps[&Role::BaseColor];
    let emissive = &surface.maps[&Role::Emissive];
    assert!(base.linear && emissive.linear);
    assert_eq!(base.key, emissive.key);
    let (image, _) = vectorcraft_doc::decode::decode_within(&doc.images[&base.key].bytes, 1 << 20).unwrap().unwrap();
    let rgba = image.to_rgba16();
    assert_eq!(rgba.get_pixel(0, 0).0, [65535; 4]);
    assert_eq!(rgba.get_pixel(7, 0).0, [5140, 5140, 5140, 65535]);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_uncreated_material_library_is_empty_but_an_invalid_library_path_reports_an_error() {
    let directory = vectorcraft_testkit::TempDir::new("material-library-path");
    let path = directory.join("materials");
    let mut s = set_up();
    s.material_library_dir = Some(path.to_string_lossy().into_owned());
    let empty = command(&mut s, "material.library.list", json!({}));
    assert_eq!(empty["available"], true);
    assert!(empty["materials"].as_array().unwrap().is_empty());
    std::fs::write(path, b"not a folder").unwrap();
    assert!(s.execute("material.library.list", &json!({})).is_err());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn material_library_saves_long_utf8_names_without_losing_the_presets() {
    let directory = vectorcraft_testkit::TempDir::new("long-material-library-name");
    let mut s = set_up();
    s.material_library_dir = Some(directory.to_string_lossy().into_owned());
    for name in ["a".repeat(241), format!("{}a", "é".repeat(127)), format!("{}b", "é".repeat(127))] {
        command(&mut s, "material.new", json!({"name": name}));
        let saved = command(&mut s, "material.library.save", json!({"name": name}));
        let id = saved["id"].as_str().unwrap();
        assert!(id.len() <= 255);
        command(&mut s, "material.delete", json!({"name": name}));
        let loaded = command(&mut s, "material.library.load", json!({"id": id}));
        assert_eq!(loaded["name"], name);
    }
    assert_eq!(command(&mut s, "material.library.list", json!({}))["materials"].as_array().unwrap().len(), 3);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn material_gltf_opens_adjacent_texture_images_but_refuses_traversal() {
    let directory = vectorcraft_testkit::TempDir::new("adjacent-gltf-material");
    let file = directory.join("material.gltf");
    std::fs::write(directory.join("color.png"), png()).unwrap();
    let document = |uri| json!({"asset":{"version":"2.0"},"images":[{"uri":uri}],"textures":[{"source":0}],"materials":[{"name":"Adjacent","pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}]});
    let mut s = set_up();
    std::fs::write(&file, document("color.png").to_string()).unwrap();
    let imported = command(&mut s, "material.import", json!({"path": file}));
    let doc = &s.doc().unwrap().doc;
    let map = &doc.material(imported["name"].as_str().unwrap()).unwrap().surface.maps[&Role::BaseColor];
    assert_eq!(doc.images[&map.key].bytes.as_slice(), png());
    let before = doc.materials.len();
    for uri in ["../color.png", "missing.png"] {
        std::fs::write(&file, document(uri).to_string()).unwrap();
        assert!(s.execute("material.import", &json!({"path": file})).is_err());
        assert_eq!(s.doc().unwrap().doc.materials.len(), before);
    }
}
