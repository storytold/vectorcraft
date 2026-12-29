pub(crate) use vectorcraft_engine::cmd::rasterfx::*;

mod tests {
    use serde_json::json;
    use vectorcraft_doc::NodeKind;

    use crate::Session;

    include!("../../../engine/src/tests/support/cmd/rasterfx/tests.rs");

    #[test]
    fn raster_type_clip_ordinary_type_keeps_paint_order() {
        for stage in [false, true] {
            let mut doc = type_clip_fixture(false, false, stage, false);
            let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
            let group = std::sync::Arc::make_mut(&mut layer.children_mut().unwrap()[0]);
            group.children_mut().unwrap().truncate(1);
            let out = super::flatten_raster_effects(&doc).unwrap();
            assert_type_clip_art(&doc, &out);
            let mut characters = 0;
            for layer in &out.layers {
                layer.walk(&mut |n| characters += usize::from(matches!(n.kind, NodeKind::Text(_))));
            }
            assert!(characters > 0, "ordinary characters stay vector type");
        }
    }

    #[test]
    fn raster_type_clip_expand_preserves_glyphs_and_frame() {
        for layer in [false, true] {
            let doc = type_clip_fixture(layer, false, false, true);
            let id = if layer { doc.layers[0].id } else { doc.layers[0].children().unwrap()[0].id };
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
            s.edit("Set clipping fixture", |d, _| {
                *d = doc.clone();
                Ok(())
            })
            .unwrap();
            s.execute("layer.target", &json!({"id": id.0})).unwrap();
            s.execute("effect.expandAppearance", &json!({})).unwrap();
            assert_type_clip_art(&doc, &s.doc().unwrap().doc);
        }
    }

    #[test]
    fn settings_and_pdf_flattening() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
        assert_eq!(s.execute("document.rasterEffectsSettings", &json!({})).unwrap()["resolution"], json!(72.0));
        s.execute("document.rasterEffectsSettings", &json!({"resolution": "high"})).unwrap();
        assert!(s.execute("document.rasterEffectsSettings", &json!({"resolution": 0})).is_err());
        let r = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        let b = s.execute("shape.ellipse", &json!({"x": 180, "y": 50, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
        s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [r]})).unwrap();
        s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 4}, "ids": [b]})).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        let flat = super::flatten_raster_effects(&doc).unwrap();
        let kids = flat.layers[0].children().unwrap();
        // Shadow: an image (300 ppi) under the vector rectangle, which keeps no raster effect.
        let NodeKind::Group { children, .. } = &kids[0].kind else { panic!("shadow becomes a group: {:?}", kids[0].kind_label()) };
        let NodeKind::Image(im) = &children[0].kind else { panic!() };
        assert!(im.width as f64 > 100.0 * 300.0 / 72.0);
        assert!(children[1].path_data().is_some() && children[1].appearance.effects.is_empty());
        // Blur changes the object itself: an image alone.
        assert!(matches!(kids[1].kind, NodeKind::Image(_)));
        let pdf = super::export_pdf(&doc, &Default::default()).unwrap();
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/Image"), "the PDF embeds the effect images");
        // The source document is untouched.
        assert!(s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(r)).unwrap().appearance.effects.len() == 1);
    }
}
