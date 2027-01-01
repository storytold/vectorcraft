use std::io::Cursor;

use serde_json::{Value, json};
use vectorcraft_doc::MaterialMapRole as Role;
use vectorcraft_doc::NodeId;

use crate::Session;

include!("../../tests/support/cmd/materials/tests.rs");

/// An Offset Path on the object after its 3D effect refuses a rendered material. One on the group around
/// it does not: the object takes the material and has the warning that it draws shaded faces.
#[test]
fn an_effect_of_a_group_does_not_stop_a_material() {
    for grouped in [false, true] {
        let mut s = set_up();
        let name = import(&mut s);
        let id = NodeId(command(&mut s, "path.create", json!({"d":"M10 10 L90 10 L90 90 L10 90 Z"}))["id"].as_u64().unwrap());
        command(&mut s, "effect.apply", json!({"effect":"threeD.rotate","item":null,"params":{"shade":false}}));
        if grouped {
            command(&mut s, "object.group", json!({}));
        }
        command(&mut s, "effect.apply", json!({"effect":"path.offsetPath","item":null,"params":{"offset":5}}));
        let applied = s.execute("material.apply", &json!({"name": name, "ids":[id.0]}));
        assert_eq!(applied.is_ok(), grouped, "{applied:?}");
        let doc = &s.doc().unwrap().doc;
        let node = doc.node(id).unwrap();
        assert_eq!(vectorcraft_render::effects::rendered_warning(doc, node).is_some(), grouped);
    }
}

/// The picture of a material beside its maps, whose name starts like theirs, is no second texture set, in
/// the top folder of an archive and in one of its own. Two materials in one archive are refused, and so is
/// a map that is named only by its role beside the maps of a material.
#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
#[test]
fn a_picture_beside_the_maps_of_a_material_is_not_a_second_set() {
    let archive = |names: &[&str]| {
        let mut zip = craft_zip::Writer::new();
        for name in names {
            zip.add(name, &png(), craft_zip::Compression::Stored).unwrap();
        }
        zip.finish().unwrap()
    };
    let import = |names: &[&str]| super::formats::import("Material.zip", archive(names), |path| Err(format!("{path} is in the archive")));
    for names in [
        ["Metal001_1K-JPG_Color.png", "Metal001_1K-JPG_Roughness.png", "Metal001.png"],
        ["Metal001.png", "Metal001_1K-JPG_Color.png", "Metal001_1K-JPG_Roughness.png"],
        ["Steel/Metal001.png", "Steel/Metal001_1K-JPG_Color.png", "Steel/Metal001_1K-JPG_Roughness.png"],
    ] {
        let imported = import(&names).unwrap_or_else(|e| panic!("{names:?}: {e}"));
        let roles: Vec<Role> = imported.preset.surface.maps.keys().copied().collect();
        assert_eq!(roles, [Role::BaseColor, Role::Roughness], "{names:?}");
    }
    for names in [
        ["Metal001_1K-JPG_Color.png", "Metal002_1K-JPG_Color.png", "Metal001.png"],
        ["Metal001_1K-JPG_Color.png", "Metal001_1K-JPG_Roughness.png", "Metal0.png"],
        ["Steel/Metal001_1K-JPG_Color.png", "Steel/Metal001_1K-JPG_Roughness.png", "Metal001.png"],
        ["Old_Metal_Stone_Color.png", "Old_Metal_Stone_Roughness.png", "Old_Metal.png"],
        ["Metal128_Stone_Color.png", "Metal128_Stone_Roughness.png", "Metal128.png"],
        ["Old_Metal128_Stone_Color.png", "Old_Metal128_Stone_Roughness.png", "Old_Metal128.png"],
        ["Old9128_Metal128_Stone_Color.png", "Old9128_Metal128_Stone_Roughness.png", "Old9128_Metal128.png"],
        ["Old8_Metal128_Stone_Color.png", "Old8_Metal128_Stone_Roughness.png", "Old8_Metal128.png"],
    ] {
        assert_eq!(import(&names).err().as_deref(), Some(super::formats::ONE_TEXTURE_SET), "{names:?}");
    }
}

/// The document would keep an AVIF map as it is, which only builds with the decoder could draw.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn avif_material_maps_are_refused() {
    let avif = include_bytes!("../../../tests/fixtures/avif/quadrants.avif");
    let mut s = set_up();
    let name = import(&mut s);
    let doc = s.doc().unwrap().doc.clone();
    let map = json!({"name": name, "role": "baseColor", "dataBase64": vectorcraft_format::base64_encode(avif)});
    let e = s.execute("material.setMap", &map).unwrap_err().to_string();
    assert!(e.contains("read AVIF images"), "{e}");
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &doc), "the map stays");
    // A material package whose map is an AVIF file.
    let exported = command(&mut s, "material.export", json!({"name": name, "format": "zip"}));
    let zip = vectorcraft_format::base64_decode(exported["dataBase64"].as_str().unwrap()).unwrap();
    let mut package = craft_zip::Archive::open(&zip, craft_zip::Limits { max_entries: 16, max_total_bytes: 1 << 20 }).unwrap();
    let manifest = package.read("vectorcraft-material.json", 1 << 20).unwrap().unwrap();
    let e = super::package::read_manifest(&manifest, |_| Ok(avif.to_vec())).err().unwrap();
    assert!(e.contains("read AVIF images"), "{e}");
}

/// The messages `source`, a script played with `actions`, logged.
#[cfg(not(target_arch = "wasm32"))]
fn script_log(s: &mut Session, source: &str, actions: &Value) -> Vec<Value> {
    command(s, "script.run", json!({"source": source, "name": "t.js", "actions": actions}))["log"].as_array().cloned().unwrap()
}

/// A script cannot save to the user's material library or remove from it, by itself, in a batch or
/// through an action, and no plug-in may run those commands; it lists the library and loads from
/// it. Outside a script the commands work.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_script_reads_the_user_material_library_but_does_not_change_it() {
    let directory = vectorcraft_testkit::TempDir::new("script-material-library");
    let mut s = set_up();
    s.material_library_dir = Some(directory.to_string_lossy().into_owned());
    let name = import(&mut s);
    let id = command(&mut s, "material.library.save", json!({"name": name}))["id"].as_str().unwrap().to_string();
    let package = directory.join(&id);
    let bytes = std::fs::read(&package).unwrap();
    command(&mut s, "material.new", json!({"name": "Plain"}));
    for (refused, params) in [("material.library.remove", json!({"id": id})), ("material.library.save", json!({"name": "Plain"}))] {
        let want = format!("a script cannot run `{refused}`");
        let step = json!({"command": refused, "params": params});
        let batch = json!({"commands": [step]});
        for call in [format!("vc.run('{refused}', {params})"), format!("vc.run('command.batch', {batch})")] {
            let log = script_log(&mut s, &format!("try {{ {call}; vc.log('ran'); }} catch (e) {{ vc.log(e.message); }}"), &json!([]));
            assert_eq!(log.len(), 1, "{call}: {log:?}");
            assert!(log[0].as_str().unwrap().contains(&want), "{call}: {log:?}");
        }
        let actions = json!([{"set": "Set", "name": "Library", "steps": [step]}]);
        let log = script_log(&mut s, "try { app.doScript('Library', 'Set'); vc.log('ran'); } catch (e) { vc.log(e.message); }", &actions);
        assert_eq!(log, [json!(format!("step 1 of “Library” runs `{refused}`, which a script cannot run"))]);
        assert!(crate::cmd::plugin_call::denied(crate::find_command(refused).unwrap()).is_some(), "{refused}");
    }
    assert_eq!(std::fs::read(&package).unwrap(), bytes, "the installed material is as it was");
    assert_eq!(std::fs::read_dir(directory.as_path()).unwrap().count(), 1, "nothing was added");
    command(&mut s, "material.delete", json!({"name": name}));
    let load = json!({"id": id});
    let source = format!("vc.run('material.library.load', {load}); vc.log(vc.run('material.library.list', {{}}).materials.length);");
    assert_eq!(script_log(&mut s, &source, &json!([])), [json!(1)]);
    assert_eq!(s.doc().unwrap().doc.materials.len(), 2, "the script loaded the material into the document");
    command(&mut s, "material.library.remove", json!({"id": id}));
    assert!(!package.exists());
}

/// Removing an installed material asks the write guard, as each other write does.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_write_guard_keeps_an_installed_material() {
    let directory = vectorcraft_testkit::TempDir::new("guarded-material-library");
    let mut s = set_up();
    s.material_library_dir = Some(directory.to_string_lossy().into_owned());
    let name = import(&mut s);
    let id = command(&mut s, "material.library.save", json!({"name": name}))["id"].as_str().unwrap().to_string();
    let package = directory.join(&id);
    let bytes = std::fs::read(&package).unwrap();
    let guard = std::rc::Rc::new(|_: &std::path::Path| Err("this file stays".to_owned()));
    let refused = crate::file_access::with_write_guard(guard, || s.execute("material.library.remove", &json!({"id": id})));
    let error = refused.unwrap_err().to_string();
    assert!(error.contains("this file stays"), "{error}");
    assert_eq!(std::fs::read(&package).unwrap(), bytes);
}

/// A script sends no request to the external material catalog, by itself, in a batch or through an
/// action, and no plug-in may run those commands. Adding an archive that is on the computer sends
/// none, so a script may. `consent` is false here, so no request is sent when a call gets through.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_script_sends_no_request_to_the_material_catalog() {
    let mut s = set_up();
    for (refused, params) in [
        ("material.source.search", json!({"query": "clay", "consent": false})),
        ("material.source.preview", json!({"assetId": "Clay005", "consent": false})),
        ("material.source.install", json!({"assetId": "Clay005", "variant": "1K-JPG", "consent": false})),
    ] {
        let want = format!("a script cannot run `{refused}`");
        let step = json!({"command": refused, "params": params});
        let batch = json!({"commands": [step]});
        for call in [format!("vc.run('{refused}', {params})"), format!("vc.run('command.batch', {batch})")] {
            let log = script_log(&mut s, &format!("try {{ {call}; vc.log('ran'); }} catch (e) {{ vc.log(e.message); }}"), &json!([]));
            assert_eq!(log.len(), 1, "{call}: {log:?}");
            assert!(log[0].as_str().unwrap().contains(&want), "{call}: {log:?}");
        }
        let actions = json!([{"set": "Set", "name": "Catalog", "steps": [step]}]);
        let log = script_log(&mut s, "try { app.doScript('Catalog', 'Set'); vc.log('ran'); } catch (e) { vc.log(e.message); }", &actions);
        assert_eq!(log, [json!(format!("step 1 of “Catalog” runs `{refused}`, which a script cannot run"))]);
        assert!(crate::cmd::plugin_call::denied(crate::find_command(refused).unwrap()).is_some(), "{refused}");
    }
    let own = "try { vc.run('material.source.import', {assetId: 'Clay005', title: 'Clay', dataBase64: 'AAAA'}); } catch (e) { vc.log(e.message); }";
    let log = script_log(&mut s, own, &json!([]));
    assert_eq!(log.len(), 1, "the bytes are not an archive: {log:?}");
    assert!(!log[0].as_str().unwrap().contains("a script cannot run"), "{log:?}");
}

#[cfg(unix)]
#[test]
fn a_material_reference_cannot_follow_a_link_outside_its_source_folder() {
    let directory = vectorcraft_testkit::TempDir::new("material-external-reference");
    let folder = directory.join("material");
    std::fs::create_dir(&folder).unwrap();
    let outside = directory.join("outside.png");
    std::fs::write(&outside, png()).unwrap();
    std::os::unix::fs::symlink(&outside, folder.join("linked.png")).unwrap();
    std::fs::write(folder.join("inside.png"), png()).unwrap();
    assert_eq!(super::relative(&folder, "inside.png").unwrap(), png());
    assert!(super::relative(&folder, "linked.png").is_err());
    assert!(super::relative(&folder, "../outside.png").is_err());
}

/// A standalone MaterialX color3 input cannot carry base-color image alpha. Export it as
/// a separate opacity map, multiplying it by any explicit opacity image exactly once.
#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
#[test]
fn standalone_materialx_preserves_base_color_alpha_and_opacity() {
    let mut s = set_up();
    let name = import(&mut s);
    let encode = |pixels: [[u8; 4]; 2]| {
        let image = image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba(pixels[x as usize]));
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    };
    let base = encode([[255, 20, 20, 128], [20, 20, 255, 255]]);
    let opacity = encode([[128, 128, 128, 255], [64, 64, 64, 255]]);
    for (role, bytes) in [("baseColor", base), ("opacity", opacity)] {
        command(&mut s, "material.setMap", json!({"name":name,"role":role,"dataBase64":vectorcraft_format::base64_encode(&bytes)}));
    }
    let mut surface = s.doc().unwrap().doc.material(&name).unwrap().surface.clone();
    surface.base_color = Some([1.0, 1.0, 1.0, 0.5]);
    command(&mut s, "material.set", json!({"name":name,"surface":surface}));
    let exported = command(&mut s, "material.export", json!({"name":name,"format":"zip"}));
    let bytes = vectorcraft_format::base64_decode(exported["dataBase64"].as_str().unwrap()).unwrap();
    let package = super::formats::import("Material.zip", bytes.clone(), |_| Err("Unexpected external map".into())).unwrap();
    assert_eq!(package.preset.surface, surface, "retain original alpha and opacity maps in the package");
    let mut archive = craft_zip::Archive::open(&bytes, craft_zip::Limits { max_entries: 16, max_total_bytes: 1 << 20 }).unwrap();
    let xml = archive.read("material.mtlx", 1 << 20).unwrap().unwrap();
    let standalone = super::formats::import("material.mtlx", xml, |path| {
        archive.read(path, 1 << 20).map_err(|e| e.to_string())?.ok_or_else(|| format!("Missing map {path}"))
    })
    .unwrap();
    assert_eq!(standalone.preset.surface.base_color, surface.base_color);
    assert!(standalone.warnings.is_empty(), "{:?}", standalone.warnings);
    let map = |role| {
        let blob = &standalone.images[&standalone.preset.surface.maps[&role].key];
        vectorcraft_doc::decode::decode_within(&blob.bytes, 1 << 20).unwrap().unwrap().0
    };
    let base = map(Role::BaseColor).to_rgba8();
    assert_eq!(base.get_pixel(0, 0).0, [255, 20, 20, 255]);
    assert_eq!(base.get_pixel(1, 0).0, [20, 20, 255, 255]);
    let opacity = map(Role::Opacity).to_luma16();
    assert_eq!(opacity.get_pixel(0, 0).0[0], 16513);
    assert_eq!(opacity.get_pixel(1, 0).0[0], 16448);

    // The data-map sample is the decoded red channel, including for non-RGB files.
    let cmyk = craft_image_codecs::Image::from_raw(
        2,
        1,
        craft_image_codecs::ChannelLayout::Cmyk,
        craft_image_codecs::SampleType::U8,
        vec![0, 0, 0, 0, 0, 0, 0, 255],
    )
    .unwrap();
    let cmyk = craft_image_codecs::encode(&cmyk, craft_image_codecs::Format::Tiff, &Default::default()).unwrap();
    command(&mut s, "material.setMap", json!({"name":name,"role":"opacity","dataBase64":vectorcraft_format::base64_encode(&cmyk)}));
    let exported = command(&mut s, "material.export", json!({"name":name,"format":"zip"}));
    let bytes = vectorcraft_format::base64_decode(exported["dataBase64"].as_str().unwrap()).unwrap();
    let mut archive = craft_zip::Archive::open(&bytes, craft_zip::Limits { max_entries: 16, max_total_bytes: 1 << 20 }).unwrap();
    let xml = archive.read("material.mtlx", 1 << 20).unwrap().unwrap();
    let imported = super::formats::import("material.mtlx", xml, |path| {
        archive.read(path, 1 << 20).map_err(|e| e.to_string())?.ok_or_else(|| format!("Missing map {path}"))
    })
    .unwrap();
    let opacity = &imported.images[&imported.preset.surface.maps[&Role::Opacity].key];
    let (opacity, _) = vectorcraft_doc::decode::decode_within(&opacity.bytes, 1 << 20).unwrap().unwrap();
    assert_eq!(opacity.to_luma16().get_pixel(0, 0).0[0], 32896);
    assert_eq!(opacity.to_luma16().get_pixel(1, 0).0[0], 0);
}

#[test]
fn material_glb_exchange_respects_archive_availability() {
    let mut s = set_up();
    let data = vectorcraft_format::base64_encode(&png());
    #[cfg(all(target_arch = "wasm32", not(feature = "material-archives")))]
    {
        let original = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        let error = s.execute("material.import", &json!({"name":"Sample.zip","dataBase64":data})).unwrap_err();
        assert!(error.to_string().contains(super::ARCHIVES_UNAVAILABLE));
        assert_eq!(s.doc().unwrap().history.undo.len(), undo);
        assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &original));
    }
    let imported = command(&mut s, "material.import", json!({"name":"Sample.png","dataBase64":data}));
    let name = imported["name"].as_str().unwrap();
    #[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
    {
        let original = s.doc().unwrap().doc.material(name).unwrap().surface.clone();
        let archive = command(&mut s, "material.export", json!({"name":name,"format":"zip"}));
        let imported = command(&mut s, "material.import", json!({"name":"Copy.zip","materialName":"ZIP Copy","dataBase64":archive["dataBase64"]}));
        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.material(imported["name"].as_str().unwrap()).unwrap().surface, original);
    }
    #[cfg(all(target_arch = "wasm32", not(feature = "material-archives")))]
    {
        let error = s.execute("material.export", &json!({"name":name,"format":"zip"})).unwrap_err();
        assert!(error.to_string().contains(super::ARCHIVES_UNAVAILABLE));
    }
    let exported = command(&mut s, "material.export", json!({"name":name,"format":"glb"}));
    let imported = command(&mut s, "material.import", json!({"name":"Copy.glb","dataBase64":exported["dataBase64"]}));
    let doc = &s.doc().unwrap().doc;
    let copied = doc.material(imported["name"].as_str().unwrap()).unwrap();
    assert!(copied.surface.maps.contains_key(&Role::BaseColor));
}
