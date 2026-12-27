//! File → Print to a PostScript file: `file.print {format: "postscript"}` writes the job the PDF
//! print lays out as DSC-conforming PostScript.

use serde_json::{Value, json};

use crate::*;

/// A document of `artboards` 300 × 200 artboards with a rectangle on the first.
fn session(artboards: usize) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": artboards})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    s
}

/// `file.print {format: "postscript", …p}` → (the PostScript, the answer).
fn print_ps(s: &mut Session, mut p: Value) -> (String, Value) {
    p["format"] = json!("postscript");
    let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
    let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    (String::from_utf8(bytes).unwrap(), v)
}

/// The values of DSC comment `key` (`%%Key:`), in order.
fn dsc(ps: &str, key: &str) -> Vec<String> {
    let prefix = format!("%%{key}:");
    ps.lines().filter_map(|l| l.strip_prefix(&prefix)).map(|v| v.trim().to_string()).collect()
}

#[test]
fn pages_equals_the_page_count() {
    let mut s = session(3);
    let (ps, v) = print_ps(&mut s, json!({}));
    assert_eq!((v["pages"].clone(), v["format"].clone()), (json!(3), json!("postscript")));
    assert!(ps.starts_with("%!PS-Adobe-3.0\n") && ps.ends_with("%%EOF\n"));
    assert_eq!(dsc(&ps, "Pages"), ["3"]);
    assert_eq!(dsc(&ps, "Page").len(), 3);
    assert_eq!(dsc(&ps, "LanguageLevel"), ["3"]);
    // Copies, a range of artboards, and the level.
    let (ps, v) = print_ps(&mut s, json!({"level": 2, "settings": {"copies": 2, "artboards": "range", "range": "1-2"}}));
    assert_eq!((v["pages"].clone(), dsc(&ps, "Pages")), (json!(4), vec!["4".to_string()]));
    assert_eq!(dsc(&ps, "Page").len(), 4);
    assert_eq!(dsc(&ps, "LanguageLevel"), ["2"]);
    // Letter paper, turned to the wide artboards.
    assert_eq!(dsc(&ps, "PageBoundingBox")[0], "0 0 792 612");
}

#[test]
fn marks_and_separations_are_written() {
    let mut s = session(1);
    let (ps, _) = print_ps(&mut s, json!({"settings": {"marks": {"trim": true, "registration": true}}}));
    // Marks print in Registration: on every ink.
    assert!(ps.contains("/All /DeviceCMYK"), "{ps}");
    let (none, _) = print_ps(&mut s, json!({}));
    assert!(!none.contains("/All /DeviceCMYK"));
    // Separations: a page per ink with its screen.
    let (ps, v) =
        print_ps(&mut s, json!({"settings": {"output": {"mode": "separations", "inks": [{"name": "Cyan", "frequency": 120, "angle": 30}]}}}));
    assert_eq!(v["pages"], 4);
    assert_eq!(dsc(&ps, "PlateColor"), ["Cyan", "Magenta", "Yellow", "Black"]);
    assert!(ps.contains("120 30 {dup mul exch dup mul add 1 exch sub} setscreen"));
    // PostScript writes the screens, so no warning says they are left to the device.
    assert!(!v["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("screens")), "{v}");
    // Negatives and a fixed flatness.
    let (ps, _) = print_ps(&mut s, json!({"settings": {"output": {"image": "negative"}, "graphics": {"autoFlatness": false, "flatness": 4}}}));
    assert!(ps.contains("{1 exch sub} settransfer") && ps.contains("4 setflat"));
}

#[test]
fn in_rip_separations_write_one_page_that_the_device_separates() {
    let mut s = session(1);
    let settings = json!({"output": {"mode": "inRipSeparations", "inks": [{"name": "Cyan", "frequency": 120, "angle": 30}]}});
    let (ps, v) = print_ps(&mut s, json!({"settings": settings}));
    assert_eq!(v["pages"], 1);
    assert!(dsc(&ps, "PlateColor").is_empty(), "{ps}");
    assert!(ps.contains("/Separations true") && ps.contains("/SeparationOrder [/Cyan\n/Magenta\n/Yellow\n/Black]"), "{ps}");
    assert!(ps.contains("/Cyan << /HalftoneType 1 /Frequency 120 /Angle 30 "), "{ps}");
    // The new document is RGB: its colors are written in CMYK.
    assert!(ps.lines().any(|l| l.ends_with(" k")) && !ps.lines().any(|l| l.ends_with(" rg") || l.ends_with(" g")), "{ps}");
    // The file reads back with the rectangle.
    let back = vectorcraft_eps::import(ps.as_bytes()).unwrap();
    assert!(!back.document.layers[0].children().unwrap().is_empty());
    // PDF output has no request to the device and says so.
    let v = s.execute("file.print", &json!({"settings": settings})).unwrap();
    assert_eq!((v["pages"].clone(), v["format"].clone()), (json!(1), json!("pdf")));
    assert!(v["warnings"].to_string().contains("only PostScript output asks"), "{v}");
    // A job with every ink off prints nothing.
    let off: Vec<Value> = ["Cyan", "Magenta", "Yellow", "Black"].iter().map(|n| json!({"name": n, "print": false})).collect();
    let none = json!({"format": "postscript", "settings": {"output": {"mode": "inRipSeparations", "inks": off}}});
    assert!(s.execute("file.print", &none).unwrap_err().to_string().contains("no ink is set to print"));
}

#[test]
fn the_inks_of_refused_settings_are_still_listed() {
    use crate::cmd::print::{PreviewArtCache, document_inks, preview_with_art};

    let s = session(1);
    let mut cache = PreviewArtCache::default();
    for mode in ["separations", "inRipSeparations"] {
        let bad = json!({"settings": {"output": {"mode": mode, "inks": [{"name": "Cyan", "print": false, "frequency": 0}]}}});
        assert!(preview_with_art(&s, &bad, &mut cache).unwrap_err().to_string().contains("output.inks[Cyan].frequency"), "{mode}");
        let inks = document_inks(&s, &bad, &mut cache).unwrap();
        let names: Vec<_> = inks.as_array().unwrap().iter().map(|ink| ink["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Cyan", "Magenta", "Yellow", "Black"], "{mode}");
        assert_eq!((inks[0]["print"].clone(), inks[0]["frequency"].clone()), (json!(false), json!(0.0)), "{mode}");
    }
    let composite = json!({"settings": {"output": {"mode": "composite"}}});
    assert_eq!(document_inks(&s, &composite, &mut cache).unwrap(), Value::Null);
}

#[test]
fn a_ps_path_prints_postscript_and_pdf_stays_the_default() {
    let mut s = session(1);
    let v = s.execute("file.print", &json!({})).unwrap();
    assert_eq!(v["format"], "pdf");
    let path = std::env::temp_dir().join(format!("vc-printps-{}.ps", std::process::id()));
    let v = s.execute("file.print", &json!({"path": path.to_string_lossy()})).unwrap();
    assert_eq!(v["format"], "postscript");
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"%!PS-Adobe-3.0"));
    let _ = std::fs::remove_file(&path);
    // The file reads back: the rectangle on the first page.
    let back = vectorcraft_eps::import(&bytes).unwrap();
    assert!(!back.document.layers[0].children().unwrap().is_empty());
    for bad in [json!({"format": "ps2"}), json!({"format": "postscript", "level": 1}), json!({"format": "postscript", "flattenerPreset": "nope"})] {
        assert!(matches!(s.execute("file.print", &bad), Err(EngineError::BadParams { .. })), "{bad}");
    }
    for preset in [json!("nope"), json!(5)] {
        for command in ["file.print", "print.preview"] {
            let bad = json!({"format": "postscript", "flattenerPreset": preset});
            assert!(matches!(s.execute(command, &bad), Err(EngineError::BadParams { .. })), "{command} {bad}");
        }
    }
}

#[test]
fn transparency_is_flattened_for_postscript() {
    let mut s = session(1);
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let (ps, v) = print_ps(&mut s, json!({}));
    assert!(v["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("flattened")), "{v}");
    assert!(!v["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("opaque: EPS")), "{v}");
    assert_eq!(dsc(&ps, "Pages"), ["1"]);
}

/// The opacity, blend mode and opacity mask of a layer at the top of the document are flattened with
/// its art, and nothing is written opaque.
#[test]
fn the_transparency_of_a_top_layer_is_flattened_for_postscript() {
    use vectorcraft_doc::{LayerColor, Node, OpacityMask};
    let warned = |v: &Value, text: &str| v["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains(text));
    for (kind, flattened) in [("opacity", true), ("blend", true), ("mask", true), ("none", false)] {
        let mut s = session(1);
        s.execute("shape.rectangle", &json!({"x": 40, "y": 30, "width": 100, "height": 50})).unwrap();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut above = Node::layer(doc.alloc_id(), "Above", LayerColor::Preset(1));
        let art = std::sync::Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().pop().unwrap();
        match kind {
            "opacity" => above.opacity = 0.5,
            "blend" => above.blend = vectorcraft_color::BlendMode::Multiply,
            "mask" => above.extras_mut().mask = Some(Box::new(OpacityMask::new(doc.reid(&art), true))),
            _ => {}
        }
        above.children_mut().unwrap().push(art);
        doc.layers.push(std::sync::Arc::new(above));
        let (_, v) = print_ps(&mut s, json!({}));
        assert_eq!(warned(&v, "flattened"), flattened, "{kind}: {v}");
        assert!(!warned(&v, "opaque: EPS"), "{kind}: {v}");
    }
}

/// How many warnings of `v` say that transparency is flattened.
fn flattening_warnings(v: &Value) -> usize {
    v["warnings"].as_array().unwrap().iter().filter(|w| w.as_str().unwrap().contains("transparency is flattened")).count()
}

/// Adds a black rectangle at `x`, `y` with `object` opacity, alone in a new layer at the top of the
/// document with `layer` opacity.
fn rectangle_in_layer(s: &mut Session, [x, y]: [f64; 2], object: f32, layer: f32) {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, LayerColor, Node};
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, y, x + 40.0, y + 30.0));
    let mut art = Node::path(doc.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    art.opacity = object;
    let mut above = Node::layer(doc.alloc_id(), "Above", LayerColor::Preset(1));
    above.opacity = layer;
    above.children_mut().unwrap().push(std::sync::Arc::new(art));
    doc.layers.push(std::sync::Arc::new(above));
}

/// Art that draws nothing, a layer or an object at 0% opacity, gives no warning that transparency is
/// flattened. A half see-through object in another layer gives one.
#[test]
fn clear_art_gives_no_flattening_warning_in_postscript() {
    for (case, object, layer) in [("layer", 1.0, 0.0), ("object", 0.0, 1.0), ("half object in a clear layer", 0.5, 0.0)] {
        let mut s = session(1);
        rectangle_in_layer(&mut s, [150.0, 20.0], object, layer);
        let (_, v) = print_ps(&mut s, json!({}));
        assert_eq!(flattening_warnings(&v), 0, "{case}: {v}");
        rectangle_in_layer(&mut s, [150.0, 100.0], 0.5, 1.0);
        let (_, v) = print_ps(&mut s, json!({}));
        assert_eq!(flattening_warnings(&v), 1, "{case}, with a half see-through object: {v}");
    }
}

/// See-through art gives the flattening warning only in a job that prints its artboard.
#[test]
fn see_through_art_off_the_printed_artboards_gives_no_flattening_warning_in_postscript() {
    let mut s = session(2);
    let second = s.doc().unwrap().doc.artboards[1].rect;
    rectangle_in_layer(&mut s, [second.x0 + 50.0, second.y0 + 50.0], 0.5, 1.0);
    for (range, warnings) in [("1", 0), ("2", 1), ("1-2", 1)] {
        let (_, v) = print_ps(&mut s, json!({"settings": {"artboards": "range", "range": range}}));
        assert_eq!(flattening_warnings(&v), warnings, "artboards {range}: {v}");
    }
}

/// Flattening removes a gradient mesh at 0% opacity before laying out the print job. Skip Blank
/// Artboards skips the artboard that held the mesh, and ignoring artboards lays out one sheet for
/// the remaining art. The job reports one flattening warning after a half-transparent object is added.
#[test]
fn the_flattening_warning_follows_the_sheets_laid_out_after_flattening_in_postscript() {
    for settings in [json!({"skipBlank": true}), json!({"artboards": "ignore"})] {
        let mut s = session(2);
        let second = s.doc().unwrap().doc.artboards[1].rect;
        let rect = s.execute("shape.rectangle", &json!({"x": second.x0 + 50.0, "y": second.y0 + 50.0, "width": 40, "height": 30})).unwrap();
        let id = rect["id"].as_u64().unwrap();
        s.execute("object.mesh.create", &json!({"ids": [id], "rows": 2, "cols": 2})).unwrap();
        s.execute("transparency.set", &json!({"ids": [id], "opacity": 0})).unwrap();
        for (warnings, added) in [(0, false), (1, true)] {
            if added {
                rectangle_in_layer(&mut s, [150.0, 100.0], 0.5, 1.0);
            }
            let (_, v) = print_ps(&mut s, json!({ "settings": settings }));
            assert_eq!(flattening_warnings(&v), warnings, "{settings}: {v}");
            assert_eq!(v["pages"], 1, "{settings}: {v}");
        }
    }
}

/// A print job says that transparency is flattened when a blend draws a step between hidden keys at half
/// opacity, and does not when the hidden keys are opaque.
#[test]
fn a_step_between_hidden_see_through_keys_is_flattened_for_postscript() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Node, NodeKind};
    for (opacity, flattened) in [(0.5, true), (1.0, false)] {
        let mut s = session(1);
        s.execute("shape.rectangle", &json!({"x": 20, "y": 30, "width": 20, "height": 20})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 80, "y": 30, "width": 20, "height": 20})).unwrap();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let id = doc.alloc_id();
        let members = std::sync::Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap();
        let mut keys = members.split_off(members.len() - 2);
        for key in &mut keys {
            let key = std::sync::Arc::make_mut(key);
            (key.opacity, key.visible) = (opacity, false);
        }
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        members.push(std::sync::Arc::new(Node::new(id, NodeKind::Blend { children: keys, spec })));
        let (_, v) = print_ps(&mut s, json!({}));
        let warned = v["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("transparency is flattened"));
        assert_eq!(warned, flattened, "opacity {opacity}: {v}");
    }
}

/// A rectangle with an opacity mask made of a smaller gray rectangle, on the first artboard.
fn masked_rectangle(s: &mut Session) -> Vec<u64> {
    let id = |v: Value| v["id"].as_u64().unwrap();
    let art = id(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 90, "height": 70})).unwrap());
    let mask = id(s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 40, "height": 30})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#808080"})).unwrap();
    s.execute("select.set", &json!({"ids": [art, mask]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    vec![art]
}

#[test]
fn an_opacity_mask_in_a_symbol_instance_is_flattened_for_postscript() {
    let opaque = |v: &Value| v["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("opaque: EPS"));
    let flattened = |v: &Value| v["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("flattened"));
    // The masked art on its own is flattened.
    let mut s = session(1);
    masked_rectangle(&mut s);
    let (_, v) = print_ps(&mut s, json!({}));
    assert!(flattened(&v) && !opaque(&v), "{v}");
    // The same art as a symbol instance is flattened too, and nothing reaches the writer opaque.
    let mut s = session(1);
    let ids = masked_rectangle(&mut s);
    s.execute("select.set", &json!({ "ids": ids })).unwrap();
    s.execute("symbol.new", &json!({"name": "Masked", "keepArt": false})).unwrap();
    let (_, v) = print_ps(&mut s, json!({}));
    assert!(flattened(&v), "the instance's mask is flattened: {v}");
    assert!(!opaque(&v), "the instance's mask is not written opaque: {v}");
}

/// A dynamic symbol of one rectangle at `opacity`, placed as an instance that changes the
/// rectangle's opacity to `changed`.
fn instance_changing_opacity(opacity: f64, changed: f32) -> Session {
    let mut s = session(1);
    s.execute("transparency.set", &json!({ "opacity": opacity })).unwrap();
    let ids = s.doc().unwrap().selection.objects.iter().map(|i| i.0).collect::<Vec<_>>();
    let v = s.execute("symbol.new", &json!({"name": "Box", "ids": ids, "type": "dynamic", "keepArt": false})).unwrap();
    let inst = vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    let art = &s.doc().unwrap().doc.symbols.iter().find(|x| x.name == "Box").unwrap().art;
    let path = if vectorcraft_doc::symbol_overrides::part(art, &[0]).is_some() { vec![0] } else { vec![] };
    let st = s.active_mut().unwrap();
    let n = std::sync::Arc::make_mut(&mut st.doc).node_mut(inst).unwrap();
    n.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { path, opacity: Some(changed), ..Default::default() }];
    s
}

#[test]
fn an_instance_is_flattened_by_the_opacity_it_draws_its_art_at() {
    let warned = |v: &Value, text: &str| v["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains(text));
    // Opaque art that the instance draws at 50% is flattened.
    let (_, v) = print_ps(&mut instance_changing_opacity(100.0, 0.5), json!({}));
    assert!(warned(&v, "flattened") && !warned(&v, "opaque: EPS"), "the instance's opacity is flattened: {v}");
    // Art at 50% that the instance draws opaque has nothing to flatten.
    let (_, v) = print_ps(&mut instance_changing_opacity(50.0, 1.0), json!({}));
    assert!(!warned(&v, "flattened") && !warned(&v, "opaque: EPS"), "the instance draws its art opaque: {v}");
}

#[test]
fn type_in_a_missing_family_is_named_when_its_artboard_prints() {
    let mut s = session(2);
    let r = s.doc().unwrap().doc.artboards[1].rect;
    s.execute("text.create", &json!({"x": r.x0 + 10.0, "y": r.y0 + 50.0, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap();
    let fallback = |v: &Value| v["warnings"].as_array().unwrap().iter().filter(|w| w.as_str().unwrap().contains("fallback font")).count();
    let (_, v) = print_ps(&mut s, json!({}));
    assert_eq!(fallback(&v), 1, "{v}");
    assert!(v["warnings"].to_string().contains("Nonexistent Sans Probe"), "{v}");
    let (_, v) = print_ps(&mut s, json!({"settings": {"artboards": "range", "range": "1"}}));
    assert_eq!(fallback(&v), 0, "{v}");
    // Off the paper: 100 pt wide paper at 100% shows the middle of the 300 pt wide artboard.
    let paper = json!({"artboards": "range", "range": "2", "media": "custom", "width": 100, "height": 300, "autoRotate": false});
    let (_, v) = print_ps(&mut s, json!({ "settings": paper }));
    assert_eq!(fallback(&v), 0, "{v}");
}

#[test]
fn type_that_does_not_fit_its_frame_is_named_when_its_artboard_prints() {
    let mut s = session(2);
    let r = s.doc().unwrap().doc.artboards[1].rect;
    let p = json!({"x": r.x0 + 10.0, "y": r.y0 + 10.0, "text": "Ab\nCd\nEf\nGh", "size": 12, "area": {"width": 100, "height": 20}});
    let id = s.execute("text.create", &p).unwrap()["id"].clone();
    let over = |v: &Value| v["warnings"].as_array().unwrap().iter().filter(|w| w.as_str().unwrap().contains("fit its frame")).count();
    let (_, v) = print_ps(&mut s, json!({}));
    assert_eq!(over(&v), 1, "{v}");
    assert!(v["warnings"].to_string().contains(&format!("(id {id})")), "{v}");
    let (_, v) = print_ps(&mut s, json!({"settings": {"artboards": "range", "range": "1"}}));
    assert_eq!(over(&v), 0, "{v}");
}

/// Graphics › Fonts reaches the PostScript output: Subset (the default) sends each page the
/// glyphs it shows, None names the printer's font and sends none, Complete sends every glyph once
/// before the first page. PDF output notes that it embeds subsets.
#[test]
fn the_fonts_setting_chooses_how_type_is_sent() {
    let mut s = session(1);
    s.execute("text.create", &json!({"x": 20, "y": 100, "text": "Ab", "size": 24})).unwrap();
    assert_eq!(s.execute("print.setup", &json!({})).unwrap()["settings"]["graphics"]["fonts"], "subset");
    let fonts = |s: &mut Session, f: &str| print_ps(s, json!({"settings": {"graphics": {"fonts": f}}}));
    let (ps, _) = print_ps(&mut s, json!({}));
    let page = ps.split("%%Page: ").nth(1).unwrap();
    assert_eq!(page.matches("/FontType 3 def").count(), 1, "{ps}");
    assert_eq!(page.matches("> show").count(), 2, "{page}");
    assert_eq!(dsc(&ps, "DocumentSuppliedResources"), ["font VCft0.0"]);
    let (ps, v) = fonts(&mut s, "none");
    assert!(!ps.contains("FontType") && !ps.contains("%%BeginResource"), "{ps}");
    assert_eq!(dsc(&ps, "DocumentNeededResources").len(), 1, "{ps}");
    assert!(v["warnings"].to_string().contains("the printer needs the font"), "{v}");
    let (ps, _) = fonts(&mut s, "complete");
    let (head, pages) = ps.split_once("%%EndSetup").unwrap();
    assert!(head.contains("/FontType 3 def") && !pages.contains("FontType") && pages.contains("> show"), "{ps}");
    let (ps, _) = fonts(&mut s, "subset");
    assert_eq!(ps.split("%%Page: ").nth(1).unwrap().matches("/FontType 3 def").count(), 1);
    // PDF output embeds subsets whatever the setting, and says so.
    for (f, noted) in [("none", true), ("subset", false), ("complete", true)] {
        let v = s.execute("file.print", &json!({"settings": {"graphics": {"fonts": f}}})).unwrap();
        assert_eq!(v["warnings"].to_string().contains("PDF print embeds subsets"), noted, "{f}: {v}");
    }
}
