//! CMYK contrast retains sampled ink pixels until display conversion.

use serde_json::{Value, json};
use vectorcraft_engine::Session;

/// Normal compositing over several ink colors must convert each pixel before averaging, including
/// backdrops inside translucent groups. An invisible color leaves exactly the same background.
#[test]
fn cmyk_nonuniform_backdrops_composite_each_pixel_before_averaging() {
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    for (grouped, isolate) in [(false, false), (true, false), (true, true)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
        let mut backs = vec![];
        for (x, k) in [(20, 0), (100, 100)] {
            if isolate && k == 0 {
                continue;
            }
            let back = id(s.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": 80, "height": 160})).unwrap());
            s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 0, "y": 0, "k": k}})).unwrap();
            s.execute("paint.setStroke", &json!({"none": true})).unwrap();
            backs.push(back);
        }
        let front = id(s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap());
        s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 100, "y": 0, "k": 0}})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.fill_active = true;
        if grouped {
            let ids = backs.iter().chain([&front]).map(|id| id.0).collect::<Vec<_>>();
            s.execute("object.group", &json!({"ids": ids})).unwrap();
            s.execute("transparency.set", &json!({"opacity": 50, "isolate": isolate})).unwrap();
            s.execute("select.set", &json!({"ids": [front.0]})).unwrap();
        }
        for opacity in [0, 50, 100] {
            s.execute("transparency.set", &json!({"opacity": opacity})).unwrap();
            let r = s.execute("color.contrast", &json!({})).unwrap();
            let doc = &s.doc().unwrap().doc;
            let opts = vectorcraft_render::RenderOptions {
                background: Some([255; 4]),
                rich_black: s.prefs.black_on_screen == "rich",
                skip_templates: true,
                ..Default::default()
            };
            let region = craft_geom::Rect::new(99.5, 99.5, 100.5, 100.5);
            let mut renderer = vectorcraft_render::Renderer::new();
            let average = |pixels: &[u8]| {
                std::array::from_fn(|i| pixels.as_chunks::<4>().0.iter().map(|p| f32::from(p[i]) / 255.0).sum::<f32>() / (pixels.len() / 4) as f32)
            };
            let painted = renderer.render_region_with(doc, region, 4.0, &opts);
            let hidden = vectorcraft_render::RenderOptions { hidden: [front].into_iter().collect(), ..opts };
            let background = renderer.render_region_with(doc, region, 4.0, &hidden);
            let want = vectorcraft_color::wcag::contrast_ratio(average(&painted.pixels), average(&background.pixels));
            assert!(
                (r["ratio"].as_f64().unwrap() - want).abs() < 0.03,
                "grouped={grouped}, isolate={isolate}, opacity={opacity}: {r}, canvas={want}"
            );
            if opacity == 0 {
                assert!((r["ratio"].as_f64().unwrap() - 1.0).abs() < 1e-6, "invisible color: {r}");
                assert_eq!(r["normalText"], json!({"aa": false, "aaa": false}));
                assert_eq!(r["graphics"]["aa"], false);
            }
        }
        // An invisible row with no surviving lower paint also leaves the exact sampled background.
        s.execute("paint.setFill", &json!({"opacity": 0})).unwrap();
        let invisible_row = s.execute("color.contrast", &json!({})).unwrap();
        assert!((invisible_row["ratio"].as_f64().unwrap() - 1.0).abs() < 1e-6, "an empty row must leave its background unchanged: {invisible_row}");
        s.execute("paint.setFill", &json!({"opacity": 100})).unwrap();
        s.execute("transparency.set", &json!({"blend": "difference"})).unwrap();
        let error = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
        assert!(error.contains("not one color"), "{error}");
        assert!(s.execute("color.contrast", &json!({"against": "#ffffff"})).is_ok());
    }
}

/// Hiding the measured fill still leaves the object's lower fills visible, including inside groups.
#[test]
fn cmyk_invisible_row_preserves_lower_appearance_rows() {
    for grouped in [false, true] {
        for lower_opacity in [50, 100] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
            let front = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
            s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 0, "y": 0, "k": 100}, "opacity": lower_opacity})).unwrap();
            s.execute("paint.setStroke", &json!({"none": true})).unwrap();
            s.fill_active = true;
            // Capture the visible lower fill before adding the invisible row.
            let lower = s.execute("color.contrast", &json!({})).unwrap();
            assert!(lower["ratio"].as_f64().unwrap() > 1.5, "lower fill must contrast with the page: {lower}");
            s.execute("appearance.addFill", &json!({})).unwrap();
            let st = s.active().unwrap();
            let items = &st.doc.node(st.selection.objects[0]).unwrap().appearance.items;
            let top = items.iter().rposition(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
            s.execute("appearance.setItem", &json!({"index": top, "color": "#ffffff", "opacity": 0})).unwrap();
            s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
            if grouped {
                s.execute("object.group", &json!({"ids": [front]})).unwrap();
                s.execute("transparency.set", &json!({"opacity": 50, "isolate": true})).unwrap();
                s.execute("select.set", &json!({"ids": [front]})).unwrap();
            }
            let invisible = s.execute("color.contrast", &json!({})).unwrap();
            assert!(invisible["ratio"].as_f64().unwrap() > 1.5, "lower fill survives the invisible row: {invisible}");
            // Removing that row changes neither the composite nor its ratings.
            s.execute("appearance.removeItem", &json!({"index": top})).unwrap();
            s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
            let removed = s.execute("color.contrast", &json!({})).unwrap();
            assert!(
                (invisible["ratio"].as_f64().unwrap() - removed["ratio"].as_f64().unwrap()).abs() < 0.03,
                "grouped={grouped}, lower opacity={lower_opacity}: invisible={invisible}, removed={removed}"
            );
            assert_eq!(invisible["normalText"], removed["normalText"]);
            assert_eq!(invisible["graphics"], removed["graphics"]);
        }
    }
}

/// Empty fill and stroke rows disappear, also for picked symbol art; explicit backgrounds omit
/// lower paint, and an explicit opacity replaces the row's opacity.
#[test]
fn cmyk_invisible_rows_respect_scope_and_explicit_parameters() {
    for stroke in [false, true] {
        for picked in [false, true] {
            for lower in [false, true] {
                let mut s = Session::new();
                s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
                let part = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].clone();
                s.execute("paint.setStroke", &json!({"none": true})).unwrap();
                s.execute("paint.setFill", &json!({"none": !lower, "color": {"c": 0, "m": 0, "y": 0, "k": 100}})).unwrap();
                if !stroke && lower {
                    s.execute("appearance.addFill", &json!({})).unwrap();
                }
                let paint = if stroke { "paint.setStroke" } else { "paint.setFill" };
                s.execute(paint, &json!({"color": {"c": 0, "m": 0, "y": 0, "k": 100}, "opacity": 0})).unwrap();
                s.fill_active = !stroke;
                s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
                let object = if picked {
                    // Pick a child of the symbol's art, as Direct Selection does inside an instance.
                    let group = s.execute("object.group", &json!({"ids": [part]})).unwrap()["id"].clone();
                    s.execute("symbol.new", &json!({"name": "Contrast", "ids": [group], "type": "dynamic"})).unwrap()["id"].clone()
                } else {
                    part
                };
                s.execute("object.group", &json!({"ids": [object]})).unwrap();
                s.execute("transparency.set", &json!({"opacity": 50, "isolate": true})).unwrap();
                s.execute("select.set", &json!({"ids": [object]})).unwrap();
                if picked {
                    let art = &s.doc().unwrap().doc.symbols.iter().find(|x| x.name == "Contrast").unwrap().art;
                    let path = if art.children().is_some() { vec![0] } else { vec![] };
                    s.active_mut().unwrap().selection.symbol_part =
                        Some(vectorcraft_doc::SymbolPart { instance: vectorcraft_doc::NodeId(object.as_u64().unwrap()), path });
                }
                let sampled = s.execute("color.contrast", &json!({})).unwrap();
                let ratio = sampled["ratio"].as_f64().unwrap();
                if lower {
                    assert!(ratio > 1.5, "lower paint survives: stroke={stroke}, picked={picked}: {sampled}");
                } else {
                    assert!((ratio - 1.0).abs() < 1e-6, "empty row: stroke={stroke}, picked={picked}: {sampled}");
                }
                for params in [json!({"against": "#ffffff"}), json!({"opacity": 0}), json!({"against": "#ffffff", "opacity": 0})] {
                    let r = s.execute("color.contrast", &params).unwrap();
                    assert!((r["ratio"].as_f64().unwrap() - 1.0).abs() < 1e-6, "stroke={stroke}, picked={picked}, params={params}: {r}");
                }
                let opaque = s.execute("color.contrast", &json!({"against": "#ffffff", "opacity": 100})).unwrap();
                assert!(opaque["ratio"].as_f64().unwrap() > 1.5, "explicit opacity restores the measured paint: {opaque}");
            }
        }
    }
}

/// Black eligibility hidden by colored inks must not reject a blend; a blend that removes
/// those inks still has to reject differing visible black coverage.
#[test]
fn cmyk_coverage_variation_only_rejects_visible_differences() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    s.prefs.black_on_screen = "rich".into();
    let inks = vectorcraft_doc::cmyk::Inks::new(200, 200, [0, 0, 0, 255].repeat(200 * 200)).unwrap();
    let blob = vectorcraft_doc::ImageBlob::cmyk_tiff(&inks).unwrap();
    let data = vectorcraft_format::base64_encode(&blob.bytes);
    s.execute("file.place", &json!({"name": "black.tif", "dataBase64": data, "at": [100, 100], "link": false})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 0, "width": 100, "height": 200})).unwrap();
    s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 0, "y": 0, "k": 100}})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let full = json!({"x": 50, "y": 50, "width": 100, "height": 100});
    s.execute("shape.rectangle", &full).unwrap();
    s.execute("paint.setFill", &json!({"color": {"c": 50, "m": 0, "y": 0, "k": 0}})).unwrap();
    s.execute("transparency.set", &json!({"blend": "multiply"})).unwrap();
    s.execute("shape.rectangle", &full).unwrap();
    s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 100, "y": 0, "k": 0}})).unwrap();
    s.execute("transparency.set", &json!({"blend": "multiply"})).unwrap();
    let colored = s.execute("color.contrast", &json!({})).unwrap();
    assert!(colored["ratio"].as_f64().unwrap() > 1.0, "colored ink still contrasts: {colored}");
    s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 0, "y": 0, "k": 100}})).unwrap();
    for opacity in [100.0, 99.9] {
        s.execute("transparency.set", &json!({"blend": "screen", "opacity": opacity})).unwrap();
        let err = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
        assert!(err.contains("not one color"), "visible pure-black differences at opacity={opacity}: {err}");
        let backdrop = vectorcraft_engine::cmd::contrast_pick_backdrop(&s, &json!({})).unwrap();
        let cms = vectorcraft_color::cms::active();
        let black = vectorcraft_color::Color::cmyk(0.0, 0.0, 0.0, 1.0);
        assert_eq!(backdrop.rated(backdrop.shown(&cms, &black)), 0.0, "invalid current paint stays excluded");
        let cyan = vectorcraft_color::Color::cmyk(1.0, 0.0, 0.0, 0.0);
        assert!(backdrop.rated(backdrop.shown(&cms, &cyan)) > 0.0, "valid candidates retain their backdrop");
    }
    assert!(s.execute("color.contrast", &json!({"against": "#ffffff"})).is_ok());
    let invisible = s.execute("color.contrast", &json!({"opacity": 0})).unwrap();
    assert!((invisible["ratio"].as_f64().unwrap() - 1.0).abs() < 1e-6);
}

/// Rounded ratings use the same off-grid ink conversion and sampled reference as the canvas.
#[test]
fn cmyk_rounded_rating_uses_canvas_conversion() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 20, "height": 20, "colorMode": "cmyk"})).unwrap();
    s.prefs.black_on_screen = "accurate".into();
    let back = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 0, "y": 0, "k": 17.254902}})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let front = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.fill_active = true;
    let (_, backdrop) = vectorcraft_engine::cmd::contrast_measure(&s, &json!({})).unwrap();
    let cms = vectorcraft_color::cms::active();
    let region = craft_geom::Rect::new(9.5, 9.5, 10.5, 10.5);
    let mut renderer = vectorcraft_render::Renderer::new();
    let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), skip_templates: true, ..Default::default() };
    let hidden = vectorcraft_render::RenderOptions { hidden: [vectorcraft_doc::NodeId(front)].into_iter().collect(), ..opts.clone() };
    let background = renderer.render_region_with(&s.doc().unwrap().doc, region, 4.0, &hidden).pixel(1, 1);
    let rgb = |p: [u8; 4]| [p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0);
    for k in 0..=255 {
        let color = vectorcraft_color::Color::cmyk(0.0, 0.0, 0.0, k as f32 / 255.0);
        s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 0, "y": 0, "k": f64::from(k) / 255.0}})).unwrap();
        let painted = renderer.render_region_with(&s.doc().unwrap().doc, region, 4.0, &opts).pixel(1, 1);
        let rounded = vectorcraft_color::wcag::contrast_ratio(rgb(painted), rgb(background));
        let shown = backdrop.shown(&cms, &color);
        let expected = backdrop.ratio(shown).min(rounded);
        assert!(
            (backdrop.rated(shown) - expected).abs() < 1e-6,
            "K={k}, rated={}, expected={expected}, background={background:?}, back={back}",
            backdrop.rated(shown)
        );
    }
}

/// A pin preview uses document ink conversion even when no selected paint can be measured.
#[test]
fn pinned_contrast_preview_follows_document_ink_mode() {
    let cms = vectorcraft_color::cms::active();
    let no_doc = Session::new();
    assert!(no_doc.active().is_none());
    let green = vectorcraft_color::Color::rgb(0.0, 1.0, 0.0);
    assert_eq!(vectorcraft_engine::cmd::contrast_shown(&no_doc, &cms, &green), cms.display_rgb(&green));
    for mode in ["rgb", "cmyk"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20, "colorMode": mode})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        let mut renderer = vectorcraft_render::Renderer::new();
        let region = craft_geom::Rect::new(9.5, 9.5, 10.5, 10.5);
        for rich in [false, true] {
            s.prefs.black_on_screen = if rich { "rich" } else { "accurate" }.into();
            let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), rich_black: rich, skip_templates: true, ..Default::default() };
            for (color, paint) in [
                (vectorcraft_color::Color::cmyk(0.0, 0.0, 0.0, 1.0), json!({"c": 0, "m": 0, "y": 0, "k": 100})),
                (vectorcraft_color::Color::cmyk(0.0, 0.0, 0.0, 0.5), json!({"c": 0, "m": 0, "y": 0, "k": 50})),
                (green, json!("#00ff00")),
                (vectorcraft_color::Color::rgb(0.2, 0.4, 0.6), json!("#336699")),
            ] {
                s.execute("paint.setFill", &json!({"color": paint})).unwrap();
                let pixel = renderer.render_region_with(&s.doc().unwrap().doc, region, 4.0, &opts).pixel(1, 1);
                let shown = vectorcraft_engine::cmd::contrast_shown(&s, &cms, &color);
                for (channel, value) in shown.iter().enumerate() {
                    assert!(
                        (value - f32::from(pixel[channel]) / 255.0).abs() <= 2.0 / 255.0,
                        "only channel rounding may differ: mode={mode}, rich={rich}, color={color:?}, preview={shown:?}, canvas={pixel:?}"
                    );
                }
            }
        }
    }
}

/// An offered correction must still be measurable when it reveals previously dormant coverage.
#[test]
fn cmyk_suggested_fixes_respect_black_coverage_uniformity() {
    let mut corrected_cases = vec![];
    let mut impossible_cases = 0;
    for k in (112u8..=168).step_by(4) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
        s.prefs.black_on_screen = "rich".into();
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 200, "height": 200})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        let inks = vectorcraft_doc::cmyk::Inks::new(100, 200, [0, 0, 0, k].repeat(100 * 200)).unwrap();
        let blob = vectorcraft_doc::ImageBlob::cmyk_tiff(&inks).unwrap();
        let data = vectorcraft_format::base64_encode(&blob.bytes);
        s.execute("file.place", &json!({"name": "gray.tif", "dataBase64": data, "at": [50, 100], "link": false})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 100, "y": 0, "width": 100, "height": 200})).unwrap();
        s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 0, "y": 0, "k": 1}})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("transparency.set", &json!({"opacity": f64::from(k) * 100.0 / 255.0})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
        s.execute("paint.setFill", &json!({"color": {"model": "gray", "k": 0.5}})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.fill_active = true;
        s.execute("transparency.set", &json!({"opacity": 100, "blend": "overlay"})).unwrap();
        let answer = s.execute("color.contrast", &json!({})).unwrap();
        assert_eq!(answer["normalText"]["aa"], false, "the initial gray does not contrast: {answer}");
        let fix = answer["fix"]["aa"].clone();
        if fix.is_null() {
            impossible_cases += 1;
            continue;
        }
        corrected_cases.push(k);
        s.execute("paint.setFill", &json!({"color": fix})).unwrap();
        s.fill_active = true;
        let corrected = s.execute("color.contrast", &json!({}));
        assert!(corrected.is_ok(), "K={k}: offered {fix}, but applying it failed: {corrected:?}");
        assert_eq!(corrected.unwrap()["normalText"]["aa"], true, "K={k}: {fix}");
    }
    assert!(corrected_cases.contains(&124), "the K=124 fixture must offer a correction: {corrected_cases:?}");
    assert!(impossible_cases > 0, "retain fixtures with no possible correction: {corrected_cases:?}");
}

/// A zero-opacity container hides blends before mixed-ink qualification, while visible blends
/// still reject a nonuniform ink backdrop. Explicit opacity replaces container opacity.
#[test]
fn cmyk_invisible_containers_hide_mixed_ink_blends() {
    for isolate in [false, true] {
        for nested in [false, true] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
            s.prefs.black_on_screen = "rich".into();
            for (x, c) in [(0, 0), (100, 100)] {
                s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 100, "height": 200})).unwrap();
                s.execute("paint.setFill", &json!({"color": {"c": c, "m": 0, "y": 0, "k": 100}})).unwrap();
                s.execute("paint.setStroke", &json!({"none": true})).unwrap();
            }
            let front = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].clone();
            s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 100, "y": 0, "k": 0}})).unwrap();
            s.execute("paint.setStroke", &json!({"none": true})).unwrap();
            s.execute("transparency.set", &json!({"blend": "multiply"})).unwrap();
            if nested {
                s.execute("object.group", &json!({})).unwrap();
            }
            let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
            s.execute("transparency.set", &json!({"opacity": 0, "isolate": isolate})).unwrap();
            s.execute("select.set", &json!({"ids": [front]})).unwrap();
            s.fill_active = true;
            let invisible = s.execute("color.contrast", &json!({})).unwrap();
            assert!((invisible["ratio"].as_f64().unwrap() - 1.0).abs() < 1e-6, "{invisible}");
            assert_eq!(invisible["normalText"]["aa"], false);
            // An explicit background remains a valid measurement regardless of sampled inks.
            assert!(s.execute("color.contrast", &json!({"against": "#ffffff"})).is_ok());
            if !isolate {
                let err = s.execute("color.contrast", &json!({"opacity": 100})).unwrap_err().to_string();
                assert!(err.contains("not one color"), "{err}");
            }
            s.execute("select.set", &json!({"ids": [group]})).unwrap();
            s.execute("transparency.set", &json!({"opacity": 100, "isolate": false})).unwrap();
            s.execute("select.set", &json!({"ids": [front]})).unwrap();
            let err = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
            assert!(err.contains("not one color"), "visible blend: {err}");
        }
    }
}
