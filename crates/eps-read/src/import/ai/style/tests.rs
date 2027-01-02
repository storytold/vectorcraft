use super::*;
use vectorcraft_color::Color;
use vectorcraft_doc::AppearanceItem;

fn paint_op(f: &mut Filter, op: &str, vals: &[V]) {
    super::paint_op(f, op, vals, &mut Names::default());
}

/// An effect of a document can have its numbers as text and its switches as numbers. Each is taken as the
/// effect draws it.
#[test]
fn a_path_row_takes_an_effect_as_it_draws() {
    for (id, params, taken) in [
        ("distort.transform", json!({"copies": 0, "random": false}), true),
        ("distort.transform", json!({"copies": "0", "random": 0}), true),
        ("distort.transform", json!({"copies": "2"}), false),
        ("distort.transform", json!({"copies": 0, "random": 1}), false),
        ("stylize.scribble", json!({"seed": "0"}), true),
        ("stylize.scribble", json!({"seed": "3"}), false),
        ("convertToShape.ellipse", json!({"relative": 0}), true),
        ("convertToShape.ellipse", json!({"relative": 1}), false),
    ] {
        assert_eq!(path_row_takes(id, &params), taken, "{id} {params}");
    }
    let fx = |id: &str, params: Value| Effect { id: id.into(), params, visible: true };
    for (random, taken) in [(0, true), (1, false)] {
        let row = [fx("path.offsetPath", json!({})), fx("distort.transform", json!({"copies": 2, "random": random}))];
        assert_eq!(row_takes(&row), taken, "{random}");
    }
    for (params, even) in
        [(json!({"scaleH": "200 %", "scaleV": 200.0}), true), (json!({"scaleH": "200 %"}), false), (json!({"scaleH": "200 %", "objects": 0}), true)]
    {
        assert_eq!(scales_evenly(&fx("distort.transform", params.clone())), even, "{params}");
    }
}

/// The style `Tapered`: a 30 pt stroke whose beautiful-strokes dictionary holds `arrays`.
fn width_style(arrays: &str) -> ArtStyle {
    let data = format!(
        "/KnownStyle :\n(Tapered) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
            /CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/BasicFilter :\n(Stroke Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
            2 /FillOrStroke ,\n/Dictionary : /NotRecorded ,\n/StrokeStyle : 0 R\n0 0 0 0 0 0 1 XA\n0 J 0 j 30 w 10 M []0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n\
            /Dictionary : /NotRecorded ,\n2 /Int (BSWidthSource) ,\n{arrays}; (kAIBeautifulStrokesParamsDictKey) ,\n; /Dict ;\n /Part ,\n\
            /BasicFilter :\n(Conduit Filter) 0 0 /Filter ,\n1 /Visible ,\n;\n /Part ,\n;\n"
    );
    art_styles(data.as_bytes()).remove("Tapered").unwrap_or_default()
}

/// A beautiful-strokes array `key` of `values`.
fn bs_array(key: &str, values: &[&str]) -> String {
    let items: String = values.iter().map(|v| format!("{v} /Real ,\n")).collect();
    format!("/Array :\n{items}; ({key}) ,\n")
}

#[test]
fn a_centered_width_array_reads_as_uneven_with_its_profile() {
    // GUARDS: the style counted as `simple`, and any object read with it dropped its drawn look.
    let t = |v: &[&str]| bs_array("BSVariableWidthTValuesArray", v);
    let w = |v: &[&str]| bs_array("BSCenteredWidthsArray", v);
    for (arrays, points) in [
        (t(&["0", "0.5", "1"]) + &w(&["0", "1", "0"]), vec![(0.0, 0.0, 0.0), (0.5, 1.0, 1.0), (1.0, 0.0, 0.0)]),
        (t(&["0", "1"]) + &w(&["1", "0.1"]), vec![(0.0, 1.0, 1.0), (1.0, 0.1, 0.1)]),
    ] {
        let style = width_style(&arrays);
        assert!(style.plain && !style.simple && !style.stacked && style.uneven && style.centered, "{arrays:?}: {style:?}");
        let [StyleItem::Stroke { width, profile, .. }] = style.items.as_slice() else { panic!("{:?}", style.items) };
        assert_eq!((*width, profile.as_ref().map(|p| p.points.clone())), (30.0, Some(points)), "{arrays:?}");
    }
}

#[test]
fn a_uniform_or_unreadable_width_profile_stays_a_live_stroke() {
    let t = |v: &[&str]| bs_array("BSVariableWidthTValuesArray", v);
    let w = |v: &[&str]| bs_array("BSCenteredWidthsArray", v);
    for arrays in [
        String::new(),
        t(&["0", "1"]) + &w(&["1", "1"]),
        // No widths, widths of another length, widths that aren't numbers.
        t(&["0", "0.5", "1"]),
        t(&["0", "0.5", "1"]) + &w(&["0", "1"]),
        t(&["0", "1"]) + "/Array :\n(x) /String ,\n(y) /String ,\n; (BSCenteredWidthsArray) ,\n",
        // Positions that aren't numbers.
        t(&["nan", "nan"]) + &w(&["0", "1"]),
    ] {
        let style = width_style(&arrays);
        assert!(style.plain && style.simple && !style.centered, "{arrays:?}: {style:?}");
        let [StyleItem::Stroke { width, profile, .. }] = style.items.as_slice() else { panic!("{arrays:?}: {:?}", style.items) };
        assert_eq!((*width, profile), (30.0, &None), "{arrays:?}");
    }
}

#[test]
fn dashes_aligned_to_corners_read_as_aligned_dashes() {
    // The look holds the fitted pattern, which the style's dash array doesn't: the reader takes the
    // stroke only where VectorCraft's own fitting draws as that look.
    let data = b"/KnownStyle :\n(Stitches) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
            /BasicFilter :\n(Stroke Style Filter) 0 0 /Filter ,\n1 /Visible ,\n2 /FillOrStroke ,\n/Dictionary : /NotRecorded ,\n\
            /Dictionary : /NotRecorded ,\n1 /Bool (BSDashAdj) ,\n; (kAIBeautifulStrokesParamsDictKey) ,\n\
            /StrokeStyle : 0 R\n0 0 0 0 0 0 1 XA\n1 J 0 j 2 w 10 M [5 10 ]0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n; /Dict ;\n /Part ,\n;\n";
    let style = &art_styles(data)["Stitches"];
    assert!(style.plain, "{style:?}");
    let [StyleItem::Stroke { dash: Some(dash), .. }] = style.items.as_slice() else { panic!("{:?}", style.items) };
    assert_eq!((dash.pattern.as_slice(), dash.align_corners), ([5.0, 10.0].as_slice(), true));
}

/// The style `Shade`: a Drop Shadow whose dictionary holds `keys`.
fn shadow_style(keys: &str) -> ArtStyle {
    effect_style("Adobe Drop Shadow", keys)
}

/// The style `Fx`: an effect `name` on the whole object, its dictionary holding `keys`.
fn effect_style(name: &str, keys: &str) -> ArtStyle {
    let data = format!(
        "/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
            /BasicFilter :\n({name}) 1 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{keys}; /Dict ;\n /Part ,\n;\n"
    );
    art_styles(data.as_bytes()).remove("Fx").unwrap_or_default()
}

/// A style counts its fills, strokes and effects, those on a fill or stroke too, and one at least.
#[test]
fn a_style_counts_its_fills_strokes_and_effects() {
    let shadow = format!(
        "/BasicFilter :\n(Adobe Drop Shadow) 1 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{}; /Dict ;\n /Part ,\n",
        shadow_keys("0 /Int (csrc) ,\n")
    );
    let stroke = "/BasicFilter :\n(Stroke Style Filter) 0 0 /Filter ,\n1 /Visible ,\n2 /FillOrStroke ,\n/Dictionary : /NotRecorded ,\n\
        /StrokeStyle : 0 R\n0 0 0 0 0 0 1 XA\n0 J 0 j 3 w 10 M []0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n; /Dict ;\n /Part ,\n";
    let row = compound("Chain Style Filter", &[shadow.clone(), stroke.to_string()]);
    let data = format!(
        "/KnownStyle :\n(Two) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
            /CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n{stroke}{row}\
            /BasicFilter :\n(Conduit Filter) 0 0 /Filter ,\n1 /Visible ,\n;\n /Part ,\n;\n /Part ,\n{shadow};\n"
    );
    let style = art_styles(data.as_bytes()).remove("Two").unwrap();
    let row_effects: usize = style.looks.iter().map(|row| row.effects.len()).sum();
    assert_eq!((style.items.len(), style.effects.len(), row_effects, style.parts()), (2, 1, 1, 4), "{style:?}");

    let one_paint =
        b"/KnownStyle :\n(One Paint) /Name ,\n/SimpleStyle :\n0 O\n0 0 1 0 k\n0 R\n0 1 1 0 K\n1 J 2 j 3 w 4 M [2 1]0 d\n1 1 Xd\n/Paint ;\n/Def ;\n";
    let style = art_styles(one_paint).remove("One Paint").unwrap();
    let Some(Ok(items)) = &style.one_paint else { panic!("expected readable paint") };
    assert_eq!((items.len(), style.parts()), (2, 2), "{style:?}");
    assert_eq!(ArtStyle::default().parts(), 1);
}

/// A colour entry `key`: a fill style in RGB `r g b`.
fn color_entry(key: &str, rgb: &str) -> String {
    format!("/FillStyle : 0 O\n0 0 0 0 {rgb} Xa\n0 1 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d\n0 XR\n0 1 Xd\n/Def ;\n ({key}) ,\n")
}

/// A Drop Shadow's dictionary: every setting, with Color or Darkness set by `shade`.
fn shadow_keys(shade: &str) -> String {
    format!(
        "2 /Int (blnd) ,\n0.43 /Real (opac) ,\n37 /Real (dark) ,\n-13 /Real (vert) ,\n11 /Real (horz) ,\n17 /Real (blur) ,\n{}{shade}",
        color_entry("sclr", "0 1 0")
    )
}

/// `style`'s one effect on the whole object.
fn only_effect(style: &ArtStyle) -> &Effect {
    assert!(style.plain, "{style:?}");
    let [e] = style.effects.as_slice() else { panic!("{style:?}") };
    e
}

/// `params[key]`, a number within rounding of `want`.
fn near(params: &serde_json::Value, key: &str, want: f64) {
    let got = params[key].as_f64();
    assert!(got.is_some_and(|v| (v - want).abs() < 1e-9), "{key}: {got:?}, not {want}: {params}");
}

#[test]
fn a_drop_shadow_reads_its_settings() {
    // GUARDS: `vert` read as an art-space y would flip a shadow offset down to up.
    let style = shadow_style(&shadow_keys("0 /Int (csrc) ,\n"));
    let shadow = only_effect(&style);
    let p = &shadow.params;
    assert_eq!(
        (shadow.id.as_str(), &p["mode"], &p["color"]),
        ("stylize.dropShadow", &json!("Screen"), &json!(vectorcraft_color::Color::rgb(0.0, 1.0, 0.0)))
    );
    for (key, want) in [("x", 11.0), ("y", -13.0), ("blur", 34.0), ("opacity", 43.0)] {
        near(p, key, want);
    }
    assert_eq!((p.get("shade"), p.get("darkness")), (None, None));
}

#[test]
fn a_drop_shadow_with_darkness_reads_its_darkness() {
    let shadow = only_effect(&shadow_style(&shadow_keys("1 /Int (csrc) ,\n"))).clone();
    assert_eq!((&shadow.params["shade"], &shadow.params["darkness"]), (&json!("darkness"), &json!(37.0)));
}

#[test]
fn a_drop_shadow_with_settings_not_read_keeps_the_drawn_look() {
    // GUARDS: an unknown `csrc` was read as Darkness, `blnd` was cast to a mode, a missing setting
    // took a default and an unknown key was skipped: each became an editable shadow the file doesn't draw.
    let full = shadow_keys("0 /Int (csrc) ,\n");
    let cases = [
        full.replace("0 /Int (csrc)", "99 /Int (csrc)"),
        full.replace("2 /Int (blnd)", "99 /Int (blnd)"),
        full.replace("2 /Int (blnd)", "2.5 /Int (blnd)"),
        full.replace("0 /Int (csrc)", "0.5 /Int (csrc)"),
        full.replace("11 /Real (horz)", "11 /Int (horz)"),
        full.replace("37 /Real (dark)", "37 /Int (dark)"),
        full.replace("2 /Int (blnd)", "2 /Real (blnd)"),
        full.replace("0.43 /Real (opac)", "1.5 /Real (opac)"),
        full.replace("11 /Real (horz) ,\n", ""),
        full.replace("0 1 0 0 0 Xy", "2 0.5 0 0 0 Xy"),
        format!("{full}1 /Real (spread) ,\n"),
        format!("{full}0 /Bool (pair) ,\n"),
        format!("{full}(x) /String (note) ,\n"),
        format!("{full}3 4 /RealPointRelToROrigin (spot) ,\n"),
        shadow_keys("1 /Int (csrc) ,\n").replace("37 /Real (dark)", "250 /Real (dark)"),
        shadow_keys("1 /Int (csrc) ,\n").replace("37 /Real (dark)", "(fifty) /Real (dark)"),
    ];
    for keys in cases {
        assert!(!shadow_style(&keys).plain, "{keys}");
    }
    let observed = format!("{full}1 /Bool (pair) ,\n1 /Bool (usePSLBlur) ,\n16 /Int (Adobe Effect Expand Before Version) ,\n");
    assert!(shadow_style(&observed).plain);
}

/// A shadow or outer glow whose dictionary has no color is black and an inner glow without one is
/// white; a color of another kind keeps the drawn look.
#[test]
fn a_shadow_or_glow_without_a_color_takes_the_effects_own() {
    // GUARDS: an effect applied with its color left out came in as its drawn look.
    let settings = "1 /Int (blnd) ,\n0.5 /Real (opac) ,\n5 /Real (blur) ,\n";
    let shadow = format!("{settings}7 /Real (horz) ,\n7 /Real (vert) ,\n0 /Int (csrc) ,\n");
    let inner = format!("{settings}1 /Int (gtyp) ,\n");
    for (name, keys, color_key, color) in [
        ("Adobe Drop Shadow", shadow.as_str(), "sclr", Color::BLACK), // brand-ok: the filter's name in the files
        ("Adobe Outer Glow", settings, "sclr", Color::BLACK),         // brand-ok: the filter's name in the files
        ("Adobe Inner Glow", inner.as_str(), "gclr", Color::WHITE),   // brand-ok: the filter's name in the files
    ] {
        assert_eq!(only_effect(&effect_style(name, keys)).params["color"], json!(color), "{name}");
        assert!(!effect_style(name, &format!("{keys}3 /Int ({color_key}) ,\n")).plain, "{name}: a number for the color");
        // A pattern after the color is the paint, one whose matrix can't be read too.
        let entry = color_entry(color_key, "0 1 0");
        assert!(effect_style(name, &format!("{keys}{entry}")).plain, "{name}: a color of its own");
        for matrix in ["[1 0 0 1 0 0]", "[1 0 0 1 (bad) 0 0]", "[1 0 0 1 0 0"] {
            let patterned = entry.replace(" Xa\n", &format!(" Xa\n(Dots) 0 0 1 1 0 0 0 0 0 {matrix} p\n"));
            assert!(!effect_style(name, &format!("{keys}{patterned}")).plain, "{name}: a pattern placed by {matrix}");
        }
    }
}

/// An inner glow without a color on a stroked object keeps the drawn look, where the glow covers the
/// stroke; on an object without a stroke, and with a color, it is read.
#[test]
fn an_inner_glow_without_a_color_on_a_stroke_keeps_the_drawn_look() {
    let settings = "1 /Int (blnd) ,\n0.5 /Real (opac) ,\n5 /Real (blur) ,\n1 /Int (gtyp) ,\n";
    let colored = format!("{settings}{}", color_entry("gclr", "1 0 0"));
    let stroke = |on: u8| format!("/StrokeStyle : 0 1 0 0 0 Xy\n0 J 0 j 2 w 10 M []0 d0 XR\n0 0 0 1 0 0 0 XA\n{on} 0 Xd\n/Def ;\n (StrokeStyle) ,\n");
    let read = |keys: &str, on: u8| {
        let rows = [basic("Stroke Style Filter", &stroke(on)), fill("0 0 0 0 1 0 0 Xa"), basic("Conduit Filter", "")];
        let glow = basic("Adobe Inner Glow", keys); // brand-ok: the filter's name in the files
        let root = compound("Chain Style Filter", &[glow, compound("Stack Style Filter", &rows)]);
        art_styles(format!("/KnownStyle :\n(S) /Name ,\n/ActiveStyle :\n{root}\n/Execution ;\n /Def ;\n").as_bytes()).remove("S").unwrap()
    };
    for (what, keys, on, plain) in
        [("a stroke", settings, 1, false), ("no stroke", settings, 0, true), ("a color of its own", colored.as_str(), 1, true)]
    {
        assert_eq!(read(keys, on).plain, plain, "{what}");
    }
}

#[test]
fn crop_marks_and_rasterize_are_read_as_an_objects_only_effect() {
    // GUARDS: both came in as the drawn look.
    let marks = "0 /Int (styl) ,\n";
    let raster = |anti_alias: u8, mask: u8| {
        format!("16 /Int (optn) ,\n36 /Real (padd) ,\n150 /Int (dpi.) ,\n4 /Int (colr) ,\n{anti_alias} /Bool (alis) ,\n{mask} /Bool (mask) ,\n")
    };
    let read = |name: &str, keys: &str| only_effect(&effect_style(name, keys)).clone();
    let (trim, rasterize) = ("Adobe Trim Marks", "Adobe Rasterize"); // brand-ok: the filters' names in the files
    let crop = read(trim, marks);
    assert_eq!((crop.id.as_str(), &crop.params), ("cropMarks", &json!({"style": "roman"})));
    for (anti_alias, mask, method) in [(1, 0, "art"), (0, 1, "none")] {
        let e = read(rasterize, &raster(anti_alias, mask));
        assert_eq!(e.id, "rasterize");
        assert_eq!((&e.params["antiAlias"], &e.params["clippingMask"]), (&json!(method), &json!(mask == 1)));
        assert_eq!((&e.params["background"], &e.params["useDocumentResolution"]), (&json!("transparent"), &json!(false)));
        near(&e.params, "resolution", 150.0);
        near(&e.params, "addAround", 36.0);
    }
    let full = raster(1, 0);
    for (name, keys) in [
        (trim, "1 /Int (styl) ,\n".to_string()),
        (trim, String::new()),
        (rasterize, full.replace("16 /Int (optn)", "17 /Int (optn)")),
        (rasterize, full.replace("4 /Int (colr)", "1 /Int (colr)")),
        (rasterize, full.replace("150 /Int (dpi.)", "0 /Int (dpi.)")),
        (rasterize, full.replace("150 /Int (dpi.)", "150 /Real (dpi.)")),
        (rasterize, full.replace("36 /Real (padd) ,\n", "")),
        (rasterize, format!("{full}1 /Int (spot) ,\n")),
    ] {
        assert!(!effect_style(name, &keys).plain, "{name}: {keys}");
    }
    // Beside another effect the look stays.
    let both = compound("Chain Style Filter", &[basic(trim, marks), basic("Adobe Round Corners", "4 /Real (radius) ,\n")]); // brand-ok: the filter's name in the files
    let st = art_styles(format!("/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n{both}").as_bytes()).remove("Fx").unwrap();
    assert_eq!((st.effects.len(), st.plain), (2, false));
}

#[test]
fn an_inner_glow_reads_its_settings() {
    let keys =
        |gtyp: &str| format!("10 /Int (blnd) ,\n0.41 /Real (opac) ,\n13 /Real (blur) ,\n{}{gtyp} /Int (gtyp) ,\n", color_entry("gclr", "1 0 0"));
    let style = effect_style("Adobe Inner Glow", &keys("0"));
    let glow = only_effect(&style);
    let p = &glow.params;
    assert_eq!(
        (glow.id.as_str(), &p["mode"], &p["source"], &p["color"]),
        ("stylize.innerGlow", &json!("Difference"), &json!("center"), &json!(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)))
    );
    near(p, "opacity", 41.0);
    near(p, "blur", 13.0);
    assert!(style.simple);
    assert_eq!(only_effect(&effect_style("Adobe Inner Glow", &keys("1"))).params["source"], json!("edge"));
    assert!(!effect_style("Adobe Inner Glow", &keys("2")).plain);
}

#[test]
fn an_outer_glow_reads_its_settings_and_keeps_the_drawn_look_for_others() {
    let keys = format!(
        "16 /Int (Adobe Effect Expand Before Version) ,\n10 /Int (blnd) ,\n0.42 /Real (opac) ,\n19 /Real (blur) ,\n{}1 /Bool (usePSLBlur) ,\n",
        color_entry("sclr", "0 0 1")
    );
    let glow = only_effect(&effect_style("Adobe Outer Glow", &keys)).clone();
    assert_eq!((glow.id.as_str(), &glow.params["mode"]), ("stylize.outerGlow", &json!("Difference")));
    near(&glow.params, "opacity", 42.0);
    near(&glow.params, "blur", 38.0);
    for other in [
        format!("{keys}1 /Real (spread) ,\n"),
        keys.replace("19 /Real (blur)", "19 /Int (blur)"),
        keys.replace("1 /Bool (usePSLBlur)", "0 /Bool (usePSLBlur)"),
    ] {
        assert!(!effect_style("Adobe Outer Glow", &other).plain, "{other}");
    }
}

#[test]
fn a_feather_reads_its_radius() {
    // GUARDS: Feather was looked for under another name and key, so the files' Feather kept the drawn look.
    let style = effect_style("Adobe Fuzzy Mask", "14 /Real (Radius) ,\n");
    let feather = only_effect(&style);
    // It fades as the drawn looks in the files do.
    assert_eq!((feather.id.as_str(), &feather.params), ("stylize.feather", &json!({"radius": 14.0, "wide": true})));
    assert!(style.simple);
    for other in ["14 /Real (radius) ,\n", "", "-1 /Real (Radius) ,\n"] {
        assert!(!effect_style("Adobe Fuzzy Mask", other).plain, "{other}");
    }
}

#[test]
fn a_gaussian_blur_reads_its_radius() {
    // GUARDS: a missing radius read as 5 pt, one out of range as the nearest limit, and the saved
    // standard deviation as the radius, which is twice as much.
    for (keys, radius) in [
        ("14 /Real (blur) ,\n", 28.0),
        ("0 /Real (blur) ,\n", 0.0),
        ("500 /Real (blur) ,\n", 1000.0),
        ("14 /Real (blur) ,\n1 /Real (PrevDocScale) ,\n300 /Int (PrevDres) ,\n", 28.0),
    ] {
        let style = effect_style("Adobe PSL Gaussian Blur", keys);
        let blur = only_effect(&style);
        assert_eq!((blur.id.as_str(), blur.params["radius"].as_f64()), ("blur.gaussian", Some(radius)), "{keys}");
        assert!(style.simple, "{keys}");
    }
    for other in
        ["", "14 /Real (Blur) ,\n", "14 /Int (blur) ,\n", "-1 /Real (blur) ,\n", "500.5 /Real (blur) ,\n", "14 /Real (blur) ,\n1 /Bool (other) ,\n"]
    {
        assert!(!effect_style("Adobe PSL Gaussian Blur", other).plain, "{other}");
    }
    // Type alone takes a blur of a document at another scale.
    let scaled = effect_style("Adobe PSL Gaussian Blur", "14 /Real (blur) ,\n10 /Real (PrevDocScale) ,\n");
    assert_eq!((scaled.plain, scaled.simple, scaled.stacked), (true, false, false));
}

#[test]
fn a_gaussian_blur_with_a_setting_that_isnt_read_is_not_plain() {
    // GUARDS: a document scale that wasn't a number read as none, so the blur was taken as unscaled.
    for unread in [
        "(10) /String (PrevDocScale) ,\n",
        "1 /Real (PrevDocScale) ,\n(10) /String (PrevDocScale) ,\n",
        "/Real (PrevDocScale) ,\n",
        "1 /Bool (PrevDocScale) ,\n",
        "(300) /String (PrevDres) ,\n",
        "/Binary : /ASCII85Decode ,\n%zz~>\n; (data) ,\n",
        "/GObjRef : (Name) (Plug-in) /PluginObject ; (PrevDocScale) ,\n",
    ] {
        let style = effect_style("Adobe PSL Gaussian Blur", &format!("14 /Real (blur) ,\n{unread}"));
        assert_eq!((style.plain, style.simple, style.stacked), (false, false, false), "{unread}");
    }
}

#[test]
fn effect_settings_are_read_under_keys_written_in_hex() {
    // GUARDS: an entry whose key was in hex was dropped, so a document scale or a setting that isn't
    // read was missed.
    let blur = effect_style("Adobe PSL Gaussian Blur", "14 /Real <626c7572> ,\n");
    assert_eq!(only_effect(&blur).params["radius"].as_f64(), Some(28.0));
    // `PrevDocScale` at 10, then `other`, which isn't read, as a number and as an array.
    let with = |entry: &str| effect_style("Adobe PSL Gaussian Blur", &format!("14 /Real (blur) ,\n{entry}"));
    let scaled = with("10 /Real <50726576446f635363616c65> ,\n");
    assert_eq!((scaled.plain, scaled.simple, scaled.stacked), (true, false, false));
    for unread in ["1 /Bool <6f74686572> ,\n", "/Array :\n1 /Real ,\n; <6f74686572> ,\n"] {
        assert!(!with(unread).plain, "{unread}");
    }
}

#[test]
fn effect_settings_are_read_under_keys_written_as_names() {
    // GUARDS: an entry whose key was a name was dropped, so a document scale or a setting that isn't
    // read was missed.
    let blur = effect_style("Adobe PSL Gaussian Blur", "14 /Real /blur ,\n");
    assert_eq!(only_effect(&blur).params["radius"].as_f64(), Some(28.0));
    let with = |entry: &str| effect_style("Adobe PSL Gaussian Blur", &format!("14 /Real (blur) ,\n{entry}"));
    let scaled = with("10 /Real /PrevDocScale ,\n");
    assert_eq!((scaled.plain, scaled.simple, scaled.stacked), (true, false, false));
    for unread in [
        "1 /Bool /other ,\n",
        "/Array :\n1 /Real ,\n; /other ,\n",
        "(10) /String /PrevDocScale ,\n",
        "/String /blur (PrevDocScale) ,\n",
        "/GObjRef : (Name) /SymbolArt ; /PrevDocScale ,\n",
        // Names that mean something else outside an entry.
        "(x) /String /Visible ,\n",
        "(x) /String /Part ,\n",
        "(x) /String /Real ,\n",
        "(x) /String /FillStyle ,\n",
        "/FillStyle : 0 O\n0 0 0 1 0 0 0 Xa\n0 1 Xd\n/Def ;\n /PrevDocScale ,\n",
    ] {
        assert!(!with(unread).plain, "{unread}");
    }
}

#[test]
fn a_filter_ends_after_a_paint_style_whose_key_has_no_comma() {
    // GUARDS: the `/Part` after the dictionary was taken as the paint style's key, so the filter took
    // the entries after it.
    for key in ["/other", ""] {
        let paint = basic("Adobe Round Corners", &format!("5 /Real (radius) ,\n/FillStyle : 0 O\n0 0 0 1 0 0 0 Xa\n0 1 Xd\n/Def ;\n {key} "));
        let blur = basic("Adobe PSL Gaussian Blur", "3 /Real (blur) ,\n");
        let chain = compound("Chain Style Filter", &[compound("Stack Style Filter", &[paint]), blur]);
        let style = art_styles(format!("/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n{chain}").as_bytes()).remove("Fx").unwrap_or_default();
        let blur = style.effects.iter().find(|e| e.id == "blur.gaussian");
        assert_eq!(blur.map(|e| e.params["radius"].as_f64()), Some(Some(6.0)), "{key}: {:?}", style.effects);
    }
}

#[test]
fn a_blur_that_is_off_is_read_at_any_document_scale() {
    // GUARDS: a blur that draws nothing kept the object's drawn look for its document's scale.
    let blur = basic("Adobe PSL Gaussian Blur", "3 /Real (blur) ,\n10 /Real (PrevDocScale) ,\n");
    for (blur, on) in [(blur.replacen("1 /Visible", "0 /Visible", 1), false), (blur, true)] {
        let data = format!("/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", &[blur]));
        let style = art_styles(data.as_bytes()).remove("Fx").unwrap_or_default();
        assert_eq!((only_effect(&style).visible, style.plain), (on, true));
        assert_eq!((style.simple, style.stacked), (!on, !on), "on: {on}");
        // Nor does it need the file's resolution, NaN when it isn't read.
        let style = art_styles_in(data.as_bytes(), &mut Names::default(), f64::NAN, StyleWriter::default()).remove("Fx").unwrap_or_default();
        assert_eq!((style.plain, style.simple), (!on, !on), "on: {on}");
    }
}

#[test]
fn a_blur_that_would_draw_in_another_order_is_not_simple() {
    // GUARDS: the object was reshaped and then blurred, whichever the file listed first. A shadow or a
    // Feather draws in the listed order, before the blur and after it.
    let blur = || basic("Adobe PSL Gaussian Blur", "3 /Real (blur) ,\n");
    let round = || basic("Adobe Round Corners", "5 /Real (radius) ,\n");
    let feather = || basic("Adobe Fuzzy Mask", "2 /Real (Radius) ,\n");
    let chain = |effects: &[String]| {
        let data = format!("/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", effects));
        art_styles(data.as_bytes()).remove("Fx").unwrap_or_default()
    };
    let shadow = || basic("Adobe Drop Shadow", &shadow_keys("0 /Int (csrc) ,\n"));
    let hidden = |effect: String| effect.replacen("1 /Visible", "0 /Visible", 1);
    for (effects, simple) in [
        ([round(), blur()], true),
        ([blur(), round()], false),
        ([hidden(blur()), round()], true),
        ([feather(), blur()], true),
        ([blur(), feather()], true),
        ([blur(), shadow()], true),
        ([shadow(), blur()], true),
        ([shadow(), round()], true),
    ] {
        let style = chain(&effects);
        assert_eq!((style.effects.len(), style.plain), (2, true), "{effects:?}");
        assert_eq!((style.simple, style.stacked), (simple, simple), "{effects:?}");
    }
}

#[test]
fn round_corners_read_their_radius() {
    let style = effect_style("Adobe Round Corners", "21 /Real (radius) ,\n");
    let round = only_effect(&style);
    assert_eq!((round.id.as_str(), round.params["radius"].as_f64()), ("stylize.roundCorners", Some(21.0)));
    assert!(style.simple);
    for other in ["21 /Real (Radius) ,\n", "21 /Int (radius) ,\n", "-1 /Real (radius) ,\n"] {
        assert!(!effect_style("Adobe Round Corners", other).plain, "{other}");
    }
}

/// A Scribble's dictionary with every setting.
const SCRIBBLE_KEYS: &str = "0.8 /Real (SpacingVariation) ,\n0.23 /Real (ScribbleVariation) ,\n4 /Real (EdgeOverlapVariation) ,\n67 /Real (Angle) ,\n\
    2.3 /Real (StrokeWidth) ,\n-7 /Real (EdgeOverlap) ,\n0.17 /Real (Scribbliness) ,\n13 /Real (Spacing) ,\n";

#[test]
fn a_scribble_reads_its_settings() {
    let style = effect_style("Adobe Scribble Fill", SCRIBBLE_KEYS);
    let scribble = only_effect(&style);
    assert_eq!(scribble.id, "stylize.scribble");
    let want = [
        ("angle", 67.0),
        ("overlap", -7.0),
        ("overlapVariation", 4.0),
        ("strokeWidth", 2.3),
        ("curviness", 17.0),
        ("curvinessVariation", 23.0),
        ("spacing", 13.0),
        ("spacingVariation", 0.8),
    ];
    for (key, v) in want {
        near(&scribble.params, key, v);
    }
    assert!(style.simple);
    // Angles wrap into the stored range, which includes 180 and excludes -180.
    for (file, want) in [("0", "0.0"), ("180", "180.0"), ("-180", "180.0"), ("270", "-90.0")] {
        let keys = SCRIBBLE_KEYS.replace("67 /Real (Angle)", &format!("{file} /Real (Angle)"));
        let style = effect_style("Adobe Scribble Fill", &keys);
        assert_eq!(only_effect(&style).params["angle"].to_string(), want, "{file}");
    }
}

#[test]
fn a_scribble_with_a_colour_or_settings_not_read_keeps_the_drawn_look() {
    let cases = [
        format!("{SCRIBBLE_KEYS}{}", color_entry("sclr", "0 1 0")),
        format!("{SCRIBBLE_KEYS}0.5 /Real (MinDensity) ,\n"),
        SCRIBBLE_KEYS.replace("13 /Real (Spacing) ,\n", ""),
        SCRIBBLE_KEYS.replace("0.17 /Real (Scribbliness)", "17 /Real (Scribbliness)"),
    ];
    for keys in cases {
        assert!(!effect_style("Adobe Scribble Fill", &keys).plain, "{keys}");
    }
    // An angle that isn't there, isn't a real or is out of range, turned either way.
    for (angle, plain) in [("67 /Real (Angle) ,\n", true), ("", false), ("67 /Int (Angle) ,\n", false), ("361 /Real (Angle) ,\n", false)] {
        let keys = SCRIBBLE_KEYS.replace("67 /Real (Angle) ,\n", angle);
        let data = format!("/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", &[basic("Adobe Scribble Fill", &keys)]));
        for clockwise in [false, true] {
            let writer = StyleWriter { own: clockwise, clockwise_scribbles: clockwise };
            let style = art_styles_in(data.as_bytes(), &mut Names::default(), DEFAULT_PPI, writer).remove("Fx").unwrap_or_default();
            assert_eq!(style.plain, plain, "{angle:?}, clockwise: {clockwise}");
        }
    }
}

#[test]
fn effects_on_the_object_keep_their_order() {
    let data = format!(
        "/KnownStyle :\n(Two) /Name ,\n/ActiveStyle :\n{}",
        compound(
            "Chain Style Filter",
            &[basic("Adobe Round Corners", "10 /Real (radius) ,\n"), basic("Adobe Drop Shadow", &shadow_keys("0 /Int (csrc) ,\n"))]
        )
    );
    let st = &art_styles(data.as_bytes())["Two"];
    assert!(st.plain && st.simple, "{st:?}");
    assert_eq!(st.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.roundCorners", "stylize.dropShadow"]);
}

#[test]
fn a_glow_on_one_fill_stays_on_that_fill() {
    // An ordinary object keeps the drawn look (`simple` is false); type takes the fill's glow.
    let glow = basic(
        "Adobe Inner Glow",
        &format!("2 /Int (blnd) ,\n0.75 /Real (opac) ,\n5 /Real (blur) ,\n{}1 /Int (gtyp) ,\n", color_entry("gclr", "1 1 1")),
    );
    let item = compound("Chain Style Filter", &[fill("0 0 0 1 0 0 0 Xa"), glow]);
    let data =
        format!("/KnownStyle :\n(Lit) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", &[compound("Stack Style Filter", &[item])]));
    let st = &art_styles(data.as_bytes())["Lit"];
    assert!(st.plain && !st.simple, "{st:?}");
    assert!(st.effects.is_empty());
    assert_eq!(st.looks[0].effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.innerGlow"]);
}

#[test]
fn art_styles_clear_operands_beyond_the_cap() {
    let mut data = Vec::from(
        b"/KnownStyle :\n(Soft) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/BasicFilter :\n(Adobe Fuzzy Mask) 1 0 /Filter ,\n1 /Visible ,\n",
    );
    for _ in 0..80 {
        data.extend_from_slice(b"1 ");
    }
    data.extend_from_slice(b"/Dictionary : /NotRecorded ,\n5 /Real (Radius) ,\n; /Dict ;\n /Part ,\n;\n");
    let styles = art_styles(&data);
    let [feather] = styles["Soft"].effects.as_slice() else { panic!() };
    assert_eq!(feather.params["radius"].as_f64(), Some(5.0));
}

#[test]
fn art_styles_ignore_filters_beyond_the_cap() {
    const UNIT: &[u8] =
        b"/BasicFilter :\n(Adobe Fuzzy Mask) 1 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n1 /Real (Radius) ,\n; /Dict ;\n /Part ,\n";
    let mut data =
        Vec::from(b"/KnownStyle :\n(Capped) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n");
    for _ in 0..MAX_FILTERS + 16 {
        data.extend_from_slice(UNIT);
    }
    data.extend_from_slice(b";\n");
    let style = art_styles(&data).remove("Capped").unwrap_or_default();
    assert!(style.effects.len() <= MAX_FILTERS);
}

#[test]
fn a_style_list_keeps_its_strings_in_order() {
    let list = art_style_list(b"(A)\n(B\\)C)\n(D(E))\n/Name 3 x\n(Caf\\303\\251)\n(F");
    let want: [&[u8]; 4] = [b"A", b"B)C", b"D(E)", "Caf\u{e9}".as_bytes()];
    assert_eq!(list, want, "the string the data ends inside is left out");
    assert!(art_style_list(b"").is_empty());
    let unended: [&[u8]; 1] = [b"A"];
    assert_eq!(art_style_list(b"(A)\n(B\\)"), unended, "an escaped `)` doesn't end the string");
    assert_eq!(art_style_list(b"(A)\n(B(C)"), unended, "nor does one that closes a nested pair");
    assert_eq!(art_style_list(format!("({})", "x".repeat(MAX_LISTED_NAME + 1)).as_bytes()), Vec::<Vec<u8>>::new());
    assert_eq!(art_style_list("(x)\n".repeat(MAX_LISTED + 5).as_bytes()).len(), MAX_LISTED);
}

#[test]
fn hostile_dash_offsets_and_width_profiles_are_tamed() {
    let mut f = Filter::default();
    paint_op(&mut f, "d", &[V::Arr(vec![V::Num(5.0)]), V::Num(f64::NAN)]);
    assert_eq!(f.dash.as_ref().map(|d| d.offset), Some(0.0));
    // Positions outside 0..=1 and out of order, a negative width, a non-finite one.
    let arrays = HashMap::from([
        ("BSVariableWidthTValuesArray".to_string(), vec![1.5, -0.2, 0.5, 0.7]),
        ("BSCenteredWidthsArray".to_string(), vec![-1.0, 2.0, 0.5, f64::INFINITY]),
    ]);
    assert_eq!(width_profile(&arrays).map(|p| p.points), Some(vec![(0.0, 2.0, 2.0), (0.5, 0.5, 0.5), (1.0, 0.0, 0.0)]));
    let ok = (0..64).map(|_| V::Num(2.0)).collect::<Vec<_>>();
    paint_op(&mut f, "d", &[V::Arr(ok), V::Num(0.0)]);
    assert_eq!(f.dash.as_ref().map(|d| d.pattern.len()), Some(64));
    let huge = (0..65).map(|_| V::Num(1.0)).collect::<Vec<_>>();
    paint_op(&mut f, "d", &[V::Arr(huge), V::Num(0.0)]);
    assert_eq!(f.dash, None);
    let long = (0..1025).map(|i| i as f64 / 1024.0).collect::<Vec<_>>();
    let wide = vec![1.0; 1025];
    let huge = HashMap::from([("BSVariableWidthTValuesArray".to_string(), long), ("BSCenteredWidthsArray".to_string(), wide)]);
    assert_eq!(width_profile(&huge), None);
}

#[test]
fn hostile_stroke_widths_are_sanitized() {
    let mut f = Filter::default();
    paint_op(&mut f, "w", &[V::Num(12.0)]);
    assert_eq!(f.width, 12.0);
    paint_op(&mut f, "w", &[V::Num(-1.0)]);
    assert_eq!(f.width, 12.0);
    paint_op(&mut f, "w", &[V::Num(f64::INFINITY)]);
    assert_eq!(f.width, 12.0);
}

#[test]
fn hostile_stroke_paint_flags_ignore_short_operands() {
    let mut f = Filter { paints: (true, true), ..Filter::default() };
    paint_op(&mut f, "Xd", &[V::Num(1.0)]);
    assert_eq!(f.paints, (true, true));
    paint_op(&mut f, "Xd", &[V::Num(0.0), V::Num(1.0)]);
    assert_eq!(f.paints, (false, true));
    paint_op(&mut f, "Xd", &[V::Num(2.0), V::Num(0.0)]);
    assert_eq!(f.paints, (true, false));
}

#[test]
fn hostile_stroke_miter_limits_are_capped() {
    let mut f = Filter::default();
    paint_op(&mut f, "M", &[V::Num(900.0)]);
    assert_eq!(f.miter, 500.0);
    paint_op(&mut f, "M", &[V::Num(0.5)]);
    assert_eq!(f.miter, 500.0);
}

#[test]
fn hostile_stroke_caps_and_joins_ignore_invalid_values() {
    let mut f = Filter::default();
    paint_op(&mut f, "J", &[V::Num(99.0)]);
    assert_eq!(f.cap, LineCap::Butt);
    paint_op(&mut f, "J", &[V::Num(2.0)]);
    assert_eq!(f.cap, LineCap::Square);
    paint_op(&mut f, "j", &[V::Num(99.0)]);
    assert_eq!(f.join, LineJoin::Miter);
    paint_op(&mut f, "j", &[V::Num(1.0)]);
    assert_eq!(f.join, LineJoin::Round);
}

#[test]
fn hostile_blend_opacities_are_clamped() {
    let mut f = Filter::default();
    paint_op(&mut f, "Xy", &[V::Num(3.0), V::Num(1.5)]);
    assert_eq!(f.xy, Some((3, 1.0)));
    paint_op(&mut f, "Xy", &[V::Num(-1.0), V::Num(0.25)]);
    assert_eq!(f.xy, Some((0, 0.25)));
    paint_op(&mut f, "Xy", &[V::Num(0.0), V::Num(f64::NAN)]);
    assert_eq!(f.xy, Some((0, 0.25)));
}

/// A basic filter `name` whose dictionary holds `body`.
fn basic(name: &str, body: &str) -> String {
    format!("/BasicFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{body}; /Dict ;\n /Part ,\n")
}

/// A compound filter `name` holding `kids`.
fn compound(name: &str, kids: &[String]) -> String {
    format!("/CompoundFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n{};\n /Part ,\n", kids.concat())
}

fn fill(paint: &str) -> String {
    basic(
        "Fill Style Filter",
        &format!("0 /Bool (UseEvenOdd) ,\n/FillStyle : 0 O\n{paint}\n0 1 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d0 XR\n0 1 Xd\n/Def ;\n (FillStyle) ,\n"),
    )
}

fn blend(mode: u8, opacity: f64) -> String {
    basic("Blend Style Filter", &format!("/BlendStyle : {mode} {opacity} 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d0 XR\n/Def ;\n (BlendStyle) ,\n"))
}

/// The style whose object has the effects `on_object` and the fills and strokes `rows`, the top one
/// first, over its contents.
fn style_of(on_object: Vec<String>, rows: Vec<String>) -> ArtStyle {
    let stack = compound("Stack Style Filter", &rows.into_iter().chain([basic("Conduit Filter", "")]).collect::<Vec<_>>());
    let root = compound("Chain Style Filter", &on_object.into_iter().chain([stack]).collect::<Vec<_>>());
    art_styles(format!("/KnownStyle :\n(S) /Name ,\n/ActiveStyle :\n{root}\n/Execution ;\n /Def ;\n").as_bytes()).remove("S").unwrap()
}

/// The settings of a Free Distort that takes the corners of the object's box, y up, top left, top right,
/// bottom left and bottom right, to `to`.
fn distort(to: [[f64; 2]; 4]) -> String {
    let from = [[0.0, 1.0], [1.0, 1.0], [0.0, 0.0], [1.0, 0.0]];
    let mut out = String::new();
    for (which, corners) in [("src", from), ("dst", to)] {
        for (i, [h, v]) in corners.into_iter().enumerate() {
            out += &format!("{h} /Real ({which}{i}h) ,\n{v} /Real ({which}{i}v) ,\n");
        }
    }
    out
}

/// Effects that reshape a fill, shown or hidden, are ones a path takes, and so are a Transform's copies
/// beside Offset Path and other Transforms. Copies beside another effect, Convert to Shape among them, a
/// Free Distort to other than a parallelogram, Tweak and Roughen are not.
#[test]
fn a_path_takes_a_style_with_effects_that_reshape_its_fills() {
    // GUARDS: a path's style with an effect other than a Warp on a fill wasn't read.
    let on_fill = |filters: Vec<String>| {
        let chain = compound("Chain Style Filter", &filters.into_iter().chain([fill("0 0 0 0 1 0 0 Xa")]).collect::<Vec<_>>());
        style_of(vec![], vec![chain])
    };
    let (slanted, bent) = (distort([[0.25, 1.0], [1.25, 1.0], [0.0, 0.0], [1.0, 0.0]]), distort([[0.25, 1.0], [1.25, 0.5], [0.0, 0.0], [1.0, 0.0]]));
    let moved = |copies: u8| {
        let keys = format!("5 /Real (moveH_Pts) ,\n{copies} /Int (numCopies) ,\n0 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n");
        basic("Adobe Transform", &keys) // brand-ok: the filter's name in the files
    };
    let offset = || basic("Adobe Offset Path", "3.5 /Real (ofst) ,\n0 /Int (jntp) ,\n4 /Real (mlim) ,\n"); // brand-ok: the filter's name in the files
    let zig_zag = || basic("Adobe Zigzag", "3 /Real (amount) ,\n1 /Real (absoluteness) ,\n"); // brand-ok: the filter's name in the files
    let taken = [
        (vec![basic("Adobe Round Corners", "6 /Real (radius) ,\n")], vec!["stylize.roundCorners"]), // brand-ok: the filter's name in the files
        (vec![basic("Adobe Scribble Fill", SCRIBBLE_KEYS)], vec!["stylize.scribble"]),              // brand-ok: the filter's name in the files
        (vec![offset()], vec!["path.offsetPath"]),
        (vec![basic("Adobe Outline Type", "")], vec!["path.outlineObject"]), // brand-ok: the filter's name in the files
        (vec![basic("Adobe Outline Stroke", "")], vec!["path.outlineStroke"]), // brand-ok: the filter's name in the files
        (vec![basic("Adobe Punk and Bloat", "40 /Real (d_factor) ,\n")], vec!["distort.puckerBloat"]), // brand-ok: the filter's name in the files
        (vec![basic("Adobe Twirl", "45 /Real (angle) ,\n")], vec!["distort.twist"]), // brand-ok: the filter's name in the files
        (vec![basic("Adobe Free Distort", &slanted)], vec!["distort.freeDistort"]), // brand-ok: the filter's name in the files
        (vec![zig_zag(), moved(0)], vec!["distort.zigZag", "distort.transform"]),
        (vec![offset(), moved(2), moved(3)], vec!["path.offsetPath", "distort.transform", "distort.transform"]),
    ];
    for (filters, ids) in taken {
        for visible in [true, false] {
            let shown = |f: &String| if visible { f.clone() } else { f.replacen("1 /Visible", "0 /Visible", 1) };
            let st = on_fill(filters.iter().map(shown).collect());
            let on_rows: Vec<_> = st.looks.iter().flat_map(|l| &l.effects).map(|e| (e.id.as_str(), e.visible)).collect();
            assert_eq!(on_rows, ids.iter().map(|id| (*id, visible)).collect::<Vec<_>>());
            assert_eq!((st.path_warp, st.simple, st.stacked), (true, false, false), "{ids:?}, shown {visible}");
        }
    }
    let shape =
        "0 /Int (Shape) ,\n0 /Real (Absolute) ,\n30 /Real (AbsWidth) ,\n20 /Real (AbsHeight) ,\n4 /Real (RelWidth) ,\n3 /Real (RelHeight) ,\n";
    let left = [
        ("copies beside Zig Zag", vec![zig_zag(), moved(2)]),
        ("Free Distort to other than a parallelogram", vec![basic("Adobe Free Distort", &bent)]), // brand-ok: the filter's name in the files
        ("copies beside Convert to Shape", vec![basic("Adobe Shape Effects", shape), moved(2)]),  // brand-ok: the filter's name in the files
        ("Tweak", vec![basic("Adobe Scribble and Tweak", "0 /Real (horz) ,\n0 /Real (vert) ,\n")]), // brand-ok: the filter's name in the files
        ("Roughen", vec![basic("Adobe Roughen", "5 /Real (amount) ,\n")]),                        // brand-ok: the filter's name in the files
    ];
    for (what, filters) in left {
        let st = on_fill(filters);
        assert!(!st.path_warp, "{what}: {:?}", st.looks);
    }
    // The count takes in hidden effects.
    let hidden = || offset().replacen("1 /Visible", "0 /Visible", 1);
    for (many, reads) in [(MAX_PATH_WARPS, true), (MAX_PATH_WARPS + 1, false)] {
        let st = on_fill((0..many).map(|_| hidden()).collect());
        assert_eq!((st.looks[0].effects.len(), st.path_warp), (many, reads));
    }
}

/// Each geometry effect that an object is read with is read on a fill of a path too, shown or hidden:
/// Convert to Shape for a path or compound path only ([`ArtStyle::plain`]).
#[test]
fn a_path_takes_a_style_with_geometry_effects_on_its_fills() {
    // GUARDS: a path's style with an effect other than a Warp on a fill wasn't read.
    let red = || fill("0 0 0 0 1 0 0 Xa");
    let (slanted, bent) = (distort([[0.25, 1.0], [1.25, 1.0], [0.0, 0.0], [1.0, 0.0]]), distort([[0.25, 1.0], [1.25, 0.5], [0.0, 0.0], [1.0, 0.0]]));
    let sized = |shape: u8, absolute: u8| {
        format!(
            "{shape} /Int (Shape) ,\n{absolute} /Real (Absolute) ,\n30 /Real (AbsWidth) ,\n20 /Real (AbsHeight) ,\n4 /Real (RelWidth) ,\n3 /Real (RelHeight) ,\n"
        )
    };
    let moved = |copies: u8| {
        format!("5 /Real (moveH_Pts) ,\n{copies} /Int (numCopies) ,\n0 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n0 /Bool (randomize) ,\n")
    };
    let hatched = "30 /Real (Angle) ,\n0 /Real (EdgeOverlap) ,\n0.5 /Real (EdgeOverlapVariation) ,\n3 /Real (StrokeWidth) ,\n0.05 /Real (Scribbliness) ,\n0 /Real (ScribbleVariation) ,\n5 /Real (Spacing) ,\n0.5 /Real (SpacingVariation) ,\n";
    let taken = [
        (basic("Adobe Round Corners", "6 /Real (radius) ,\n"), "stylize.roundCorners"),
        (basic("Adobe Scribble Fill", hatched), "stylize.scribble"),
        (basic("Adobe Shape Effects", &sized(0, 0)), "convertToShape.rectangle"),
        (basic("Adobe Shape Effects", &sized(1, 0)), "convertToShape.roundedRectangle"),
        (basic("Adobe Shape Effects", &sized(2, 1)), "convertToShape.ellipse"),
        (basic("Adobe Offset Path", "3.5 /Real (ofst) ,\n0 /Int (jntp) ,\n4 /Real (mlim) ,\n"), "path.offsetPath"),
        (basic("Adobe Outline Type", ""), "path.outlineObject"),
        (basic("Adobe Outline Stroke", ""), "path.outlineStroke"),
        (basic("Adobe Punk and Bloat", "40 /Real (d_factor) ,\n"), "distort.puckerBloat"),
        (basic("Adobe Twirl", "45 /Real (angle) ,\n"), "distort.twist"),
        (basic("Adobe Zigzag", "3 /Real (amount) ,\n1 /Real (absoluteness) ,\n"), "distort.zigZag"),
        (basic("Adobe Transform", &moved(0)), "distort.transform"),
        (basic("Adobe Free Distort", &slanted), "distort.freeDistort"),
    ];
    for (filter, id) in taken {
        for visible in [true, false] {
            let filter = if visible { filter.clone() } else { filter.replacen("1 /Visible", "0 /Visible", 1) };
            let st = style_of(vec![], vec![compound("Chain Style Filter", &[filter, red()])]);
            let on_rows: Vec<_> = st.looks.iter().flat_map(|l| &l.effects).map(|e| (e.id.as_str(), e.visible)).collect();
            assert_eq!(on_rows, [(id, visible)], "{id}");
            // Type reads a plain style.
            let plain = !id.starts_with("convertToShape.");
            assert_eq!((st.path_warp, st.plain, st.simple, st.stacked), (true, plain, false, false), "{id}, shown {visible}");
        }
    }
    let left = [
        ("Transform with Random", basic("Adobe Transform", &moved(0).replace("0 /Bool (randomize)", "1 /Bool (randomize)"))),
        ("Free Distort to other than a parallelogram", basic("Adobe Free Distort", &bent)),
        ("an ellipse sized from the object", basic("Adobe Shape Effects", &sized(2, 0))),
        ("Tweak", basic("Adobe Scribble and Tweak", "0 /Real (horz) ,\n0 /Real (vert) ,\n")),
        ("Roughen", basic("Adobe Roughen", "5 /Real (amount) ,\n")),
    ];
    for (what, filter) in left {
        let st = style_of(vec![], vec![compound("Chain Style Filter", &[filter, red()])]);
        assert!(!st.path_warp, "{what}: {:?}", st.looks);
    }
    // The count takes in hidden effects.
    let offset = || basic("Adobe Offset Path", "3.5 /Real (ofst) ,\n0 /Int (jntp) ,\n4 /Real (mlim) ,\n").replacen("1 /Visible", "0 /Visible", 1);
    for (many, reads) in [(MAX_PATH_WARPS, true), (MAX_PATH_WARPS + 1, false)] {
        let st = style_of(vec![], vec![compound("Chain Style Filter", &(0..many).map(|_| offset()).chain([red()]).collect::<Vec<_>>())]);
        assert_eq!((st.looks[0].effects.len(), st.path_warp), (many, reads));
    }
}

/// A style with Warps on a fill, a stroke or the object, up to [`MAX_PATH_WARPS`] of them, is one a
/// path takes; one with more, with a Transform's copies beside a Warp on a fill, an effect on the object
/// that moves the outline, a blur that would draw otherwise than the file has it, a pattern or nothing
/// painted is not.
#[test]
fn a_path_takes_a_style_of_warps_within_the_limit() {
    let warp = || basic("Adobe Deform", "1 /Int (DeformStyle) ,\n0.4 /Real (DeformValue) ,\n"); // brand-ok: the filter's name in the files
    let offset = || basic("Adobe Offset Path", "3.5 /Real (ofst) ,\n0 /Int (jntp) ,\n4 /Real (mlim) ,\n"); // brand-ok: the filter's name in the files
    let twirl = || basic("Adobe Twirl", "45 /Real (angle) ,\n"); // brand-ok: the filter's name in the files
    // A blur saved in a document at the scale `at`.
    let blur = |at: &str| basic("Adobe PSL Gaussian Blur", &format!("3 /Real (blur) ,\n{at} /Real (PrevDocScale) ,\n")); // brand-ok: the filter's name in the files
    let red = || fill("0 0 0 0 1 0 0 Xa");
    let stroke = || {
        basic("Stroke Style Filter", "/StrokeStyle : 0 1 0 0 0 Xy\n0 J 0 j 2 w 10 M []0 d0 XR\n0 0 0 1 0 0 0 XA\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n")
    };
    let chain = |kids: Vec<String>| compound("Chain Style Filter", &kids);
    // Where each copy goes is the drawn look's.
    let copied = || basic("Adobe Transform", "5 /Real (moveH_Pts) ,\n2 /Int (numCopies) ,\n0 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n"); // brand-ok: the filter's name in the files
    let read = style_of;
    let most = MAX_PATH_WARPS;
    let taken = [
        ("on the fill", read(vec![], vec![chain(vec![warp(), red()])]), 1),
        ("on the stroke", read(vec![], vec![chain(vec![warp(), stroke()]), red()]), 1),
        ("on both and the object", read(vec![warp()], vec![chain(vec![warp(), stroke()]), chain(vec![warp(), red()])]), 3),
        ("beside Offset Path on the object", read(vec![offset(), warp()], vec![red()]), 1),
        ("before a blur", read(vec![warp(), blur("1")], vec![red()]), 1),
        ("after a blur that is off", read(vec![blur("10").replacen("1 /Visible", "0 /Visible", 1), warp()], vec![red()]), 1),
        ("as many as are read", read(vec![], (0..most).map(|_| chain(vec![warp(), red()])).collect()), most),
    ];
    for (what, st, want) in taken {
        let found = st.effects.iter().chain(st.looks.iter().flat_map(|l| &l.effects)).filter(|e| e.id == "warp.arc").count();
        assert_eq!((st.path_warp, st.simple, st.stacked, found), (true, false, false, want), "{what}: {:?} {:?}", st.effects, st.looks);
    }
    let raster = "16 /Int (optn) ,\n36 /Real (padd) ,\n150 /Int (dpi.) ,\n4 /Int (colr) ,\n1 /Bool (alis) ,\n0 /Bool (mask) ,\n";
    let left = [
        ("no Warp", read(vec![], vec![red()])),
        ("a Transform's copies on the fill", read(vec![], vec![chain(vec![warp(), copied(), red()])])),
        ("Twist on the object", read(vec![twirl()], vec![chain(vec![warp(), red()])])),
        ("a blur before the Warp", read(vec![blur("1"), warp()], vec![red()])),
        ("a blur at another document scale", read(vec![warp(), blur("10")], vec![red()])),
        ("a pattern fill", read(vec![], vec![chain(vec![warp(), fill("(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p")])])),
        ("nothing painted", read(vec![warp()], vec![])),
        ("Crop Marks on the object", read(vec![basic("Adobe Trim Marks", "0 /Int (styl) ,\n")], vec![chain(vec![warp(), red()])])), // brand-ok: the filter's name in the files
        ("Rasterize on the object", read(vec![basic("Adobe Rasterize", raster)], vec![chain(vec![warp(), red()])])), // brand-ok: the filter's name in the files
        ("one Warp too many", read(vec![], (0..=most).map(|_| chain(vec![warp(), red()])).collect())),
        ("Warps on 1,000 fills", read(vec![], (0..1000).map(|_| chain(vec![warp(), red()])).collect())),
        ("a stack of Warps on one fill", read(vec![], vec![chain((0..=most).map(|_| warp()).chain([red()]).collect())])),
    ];
    for (what, st) in left {
        assert!(!st.path_warp, "{what}: {:?} {:?}", st.effects, st.looks);
    }
}

/// A comic-lettering style: a warp over a stack of a textured fill, a gradient, a white rim
/// repeated by Transform, and the characters at the bottom.
fn lettering() -> String {
    let stack = compound(
        "Stack Style Filter",
        &[
            basic("Stroke Style Filter", "/StrokeStyle : 0 1 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d0 XR\n0 0 Xd\n/Def ;\n (StrokeStyle) ,\n"),
            compound(
                "Chain Style Filter",
                &[fill("(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p"), basic("PSAdapter_plugin_BsRl", "300 /Int (PrevDres) ,\n"), blend(5, 0.48)],
            ),
            fill("Bb\n0 0 0 0 Bh\n2 (Red ramp) 0 0 90 1 1 0 0 1 0 0 1 Bg\n0 BB"),
            compound(
                "Chain Style Filter",
                &[
                    basic("Adobe Offset Path", "3.5 /Real (ofst) ,\n0 /Int (jntp) ,\n4 /Real (mlim) ,\n"),
                    fill("0 0 0 0 1 1 1 Xa"),
                    basic(
                        "Adobe Transform",
                        "6 /Int (numCopies) ,\n0.75 /Real (moveH_Pts) ,\n-0.25 /Real (moveV_Pts) ,\n100 /Real (scaleH_Percent) ,\n100 /Real (scaleV_Percent) ,\n4 /Int (pinPoint) ,\n",
                    ),
                ],
            ),
            basic("Conduit Filter", ""),
        ],
    );
    let root = compound(
        "Chain Style Filter",
        &[
            basic(
                "Adobe Deform",
                "0 /Bool (Rotate) ,\n0.02 /Real (DeformVert) ,\n4 /Int (DeformStyle) ,\n0.05 /Real (DeformValue) ,\n0 /Real (DeformHoriz) ,\n",
            ),
            stack,
            blend(0, 1.0),
        ],
    );
    format!("/KnownStyle :\n(Lettering) /Name ,\n/ActiveStyle :\n{root}\n/Execution ;\n /Def ;\n")
}

/// A fill filter's last paint is its fill: a color, a gradient or a pattern replaces whichever of the
/// others came before it.
#[test]
fn a_fill_filter_paints_with_its_last_paint() {
    let gradient = "0 Bb\n2 (Sky) 0 0 30 1 1 0 0 1 0 0 1 Bg\n0 BB";
    let pattern = "(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p";
    let color = "0 0 0 0 1 0 0 Xa";
    let items = |paint: String| {
        let root = compound("Chain Style Filter", &[fill(&paint)]);
        let data = format!("/KnownStyle :\n(S) /Name ,\n/ActiveStyle :\n{root}\n/Execution ;\n /Def ;\n");
        art_styles(data.as_bytes()).remove("S").map(|s| s.items).unwrap_or_default()
    };
    for before in [gradient, pattern] {
        assert!(matches!(items(format!("{before}\n{color}")).as_slice(), [StyleItem::Fill(Paint::Solid { .. })]), "{before}");
    }
    for before in [color, pattern] {
        assert_eq!(items(format!("{before}\n{gradient}")), [StyleItem::Gradient { name: Some("Sky".into()), angle: 30.0 }], "{before}");
    }
    assert!(matches!(items(format!("{color}\n{pattern}")).as_slice(), [StyleItem::Pattern { .. }]));
    assert!(matches!(items(format!("{gradient}\n{pattern}")).as_slice(), [StyleItem::Pattern { .. }]));
}

#[test]
fn a_stack_of_fills_with_effects_of_their_own_is_read_as_itself() {
    // GUARDS: more than one fill, or an effect on a fill, made the style not plain, and type
    // with it came in as its drawn look (outlines) instead of type.
    let styles = art_styles(lettering().as_bytes());
    let st = &styles["Lettering"];
    assert!(st.plain, "{st:?}");
    // Bottom first: the rim, the gradient, the textured fill; the stroke paints nothing.
    let [StyleItem::Fill(rim), StyleItem::Gradient { name, angle }, StyleItem::Pattern { name: pattern, .. }] = st.items.as_slice() else {
        panic!("{:?}", st.items)
    };
    assert!(matches!(rim, Paint::Solid { .. }), "{rim:?}");
    assert_eq!((name.as_deref(), *angle, pattern.as_str()), (Some("Red ramp"), 90.0, "Dots"));
    let ids = |l: &ItemLook| l.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&st.looks[0]), ["path.offsetPath", "distort.transform"]);
    assert!(ids(&st.looks[1]).is_empty());
    assert_eq!(ids(&st.looks[2]), ["sketch.basRelief"]);
    assert_eq!((st.looks[2].blend, st.looks[2].opacity), (BlendMode::HardLight, 0.48));
    let transform = &st.looks[0].effects[1].params;
    assert_eq!((&transform["copies"], &transform["moveH"], &transform["moveV"]), (&json!(6), &json!(0.75), &json!(0.25)));
    assert_eq!(st.looks[0].effects[0].params["joins"], json!("round"));
    // The warp is the whole object's; the characters paint below every item.
    let [warp] = st.effects.as_slice() else { panic!("{:?}", st.effects) };
    assert_eq!((warp.id.as_str(), &warp.params["bend"], &warp.params["orientation"]), ("warp.arch", &json!(5.0), &json!("horizontal")));
    // A file's warp bends as its style's Bézier net.
    assert_eq!(warp.params["version"], json!(vectorcraft_doc::live::WARP_NET));
    assert_eq!(st.contents_index, None);
}

#[test]
fn contents_above_some_items_count_them() {
    let stack = compound("Stack Style Filter", &[fill("0 0 0 0 1 1 1 Xa"), basic("Conduit Filter", ""), fill("0 0 0 1 0 0 0 Xa")]);
    let data = format!("/KnownStyle :\n(Over) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", &[stack]));
    let st = &art_styles(data.as_bytes())["Over"];
    assert!(st.plain, "{st:?}");
    assert_eq!((st.items.len(), st.contents_index), (2, Some(1)));
}

#[test]
fn an_effect_not_read_here_keeps_the_drawn_look() {
    let item = compound("Chain Style Filter", &[fill("0 0 0 1 0 0 0 Xa"), basic("Adobe Zig Zag", "")]);
    let data =
        format!("/KnownStyle :\n(Odd) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", &[compound("Stack Style Filter", &[item])]));
    let st = &art_styles(data.as_bytes())["Odd"];
    assert_eq!((st.plain, st.without_unread.is_some()), (false, false), "a fill's own effect: {st:?}");
}

/// A style whose one unread part is an effect on the object also reads without that effect, with its
/// paint and its other effects.
#[test]
fn a_style_with_an_unread_effect_on_the_object_reads_without_it() {
    let stack = compound("Stack Style Filter", &[fill("0 0 0 1 0 0 0 Xa")]);
    let kids = [stack, basic("Unknown Effect", ""), offset(3.0, 2, 4.0)];
    let data = format!("/KnownStyle :\n(Odd) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", &kids));
    let st = &art_styles(data.as_bytes())["Odd"];
    assert!(!st.plain, "{st:?}");
    let rest = st.without_unread.as_deref().expect("the rest of the style");
    let ids: Vec<_> = rest.effects.iter().map(|e| e.id.as_str()).collect();
    assert_eq!((rest.plain, rest.items.len(), ids), (true, 1, vec!["path.offsetPath"]));
}

/// Filter `filter` with the title `title`.
fn titled(filter: &str, title: &str) -> String {
    filter.replacen("1 /Visible ,\n", &format!("1 /Visible ,\n({title}) /Title ,\n"), 1)
}

/// A style that isn't plain is also read without what isn't read, which is named: effects by their
/// title, a fill or stroke of its own, and effects that aren't read beside the others. The rest is as
/// it is in the style without them.
#[test]
fn a_style_that_is_not_plain_is_read_in_part() {
    let blue = || fill("0 0 0 0 0 0 1 Xa");
    let chain = |kids: &[String]| compound("Chain Style Filter", kids);
    let odd = |title: &str| titled(&basic("Unknown Effect", ""), title);
    let scaled = || basic("Adobe Transform", "2 /Real (scaleH_Factor) ,\n2 /Real (scaleV_Factor) ,\n"); // brand-ok: the filter's name in the files
    let brushed = titled(&basic("Unknown Brush", ""), "Spray");
    let stroke =
        basic("Stroke Style Filter", "/StrokeStyle : 0 1 0 0 0 Xy\n0 J 0 j 2 w 10 M []0 d0 XR\n0 0 0 1 0 0 0 XA\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n");
    let glow = titled(&basic("Adobe Inner Glow", "1 /Int (blnd) ,\n0.5 /Real (opac) ,\n5 /Real (blur) ,\n1 /Int (gtyp) ,\n"), "Inner Glow"); // brand-ok: the filter's name in the files
    let marks = titled(&basic("Adobe Trim Marks", "0 /Int (styl) ,\n"), "Marks"); // brand-ok: the filter's name in the files
    let add = titled(&pathfinder(&pathfinder_keys("0", "0.5")), "Add");
    let long = "Long".repeat(40);
    let cases = [
        ("on the object", vec![odd("Relief"), offset(3.0, 2, 4.0)], vec![blue()], vec!["Relief"], (vec![offset(3.0, 2, 4.0)], vec![blue()])),
        ("no title", vec![basic("Unknown Effect", "")], vec![blue()], vec!["an effect"], (vec![], vec![blue()])),
        ("a long title", vec![odd(&long)], vec![blue()], vec![&long[..MAX_TITLE]], (vec![], vec![blue()])),
        ("the same twice", vec![odd("Relief"), odd("Relief")], vec![blue()], vec!["Relief"], (vec![], vec![blue()])),
        ("on a fill", vec![], vec![chain(&[blue(), odd("Noise")])], vec!["Noise"], (vec![], vec![chain(&[blue()])])),
        // The Transform doesn't say whether it scales the distances of other effects, and has none left beside it.
        ("beside a scale", vec![], vec![chain(&[blue(), odd("Noise"), scaled()])], vec!["Noise"], (vec![], vec![chain(&[blue(), scaled()])])),
        ("an unread brush", vec![], vec![brushed, blue()], vec!["Spray"], (vec![], vec![blue()])),
        ("two paints in one row", vec![], vec![chain(&[blue(), blue()]), blue()], vec!["a fill or stroke"], (vec![], vec![blue()])),
        ("a glow over a stroke", vec![glow.clone()], vec![stroke.clone(), blue()], vec!["Inner Glow"], (vec![], vec![stroke.clone(), blue()])),
        ("marks beside an unread glow", vec![marks.clone(), glow], vec![stroke.clone()], vec!["Inner Glow"], (vec![marks.clone()], vec![stroke])),
        ("marks beside an effect", vec![marks, offset(3.0, 2, 4.0)], vec![blue()], vec!["Marks"], (vec![offset(3.0, 2, 4.0)], vec![blue()])),
        ("an outline after an effect", vec![offset(3.0, 2, 4.0), add], vec![blue()], vec!["Add"], (vec![offset(3.0, 2, 4.0)], vec![blue()])),
    ];
    for (what, on_object, rows, left_out, (rest_on_object, rest_rows)) in cases {
        let st = style_of(on_object, rows);
        assert!(!st.plain, "{what}: {st:?}");
        let part = st.partial.as_deref().unwrap_or_else(|| panic!("{what}: {st:?}"));
        assert_eq!(part.left_out, left_out, "{what}");
        let rest = style_of(rest_on_object, rest_rows);
        assert!(rest.plain && rest.partial.is_none(), "{what}: {rest:?}");
        let read = |st: &ArtStyle| (st.plain, st.items.clone(), st.looks.clone(), st.effects.clone(), st.contents_index);
        assert_eq!(read(&part.style), read(&rest), "{what}");
    }
}

/// A stroke with unread brush settings keeps its plain paint and geometry.
#[test]
fn a_stroke_is_read_in_part_without_its_unread_brush() {
    let paint = "/StrokeStyle : 0 1 0 0 0 Xy\n1 J 2 j 3 w 7 M\n0 0 0 1 0 0 0 XA\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n";
    let plain = style_of(vec![], vec![basic(STROKE, paint)]);
    let named = |filter| format!("/GObjRef : (Ink) ({filter}) /PluginObject ; (Brush) ,\n");
    for (filter, entries, title, left_out) in [
        (CALLIGRAPHIC, named(CALLIGRAPHIC) + "1 /Int (AngleRelativeTo) ,\n", "", "brush `Ink`"),
        (ART_BRUSH, named(ART_BRUSH) + "1 /Int (UnknownSetting) ,\n", "", "brush `Ink`"),
        (ART_BRUSH, String::new(), "Ink Brush", "Ink Brush"),
        (ART_BRUSH, String::new(), "", "a brush"),
    ] {
        let row = |paint: &str| titled(&basic(filter, &format!("{paint}{entries}")), title);
        let st = style_of(vec![], vec![row(paint)]);
        assert!(!st.plain && st.items.is_empty(), "{st:?}");
        let part = st.partial.as_deref().expect("the readable stroke");
        assert_eq!(part.style.items, plain.items);
        assert_eq!(part.left_out, [left_out]);
        assert!(!part.paint_left_out);

        let st = style_of(vec![], vec![row(&paint.replace("0 0 0 1 0 0 0 XA", "XA"))]);
        let part = st.partial.as_deref().expect("the readable part");
        assert!(part.style.items.is_empty() && part.paint_left_out, "{part:?}");
        assert_eq!(part.left_out, [A_STROKE]);
    }
}

/// A stroke gradient leaves a malformed pattern fill marked as a pattern.
#[test]
fn a_stroke_gradient_leaves_the_pattern_fill_marked() {
    let data = b"/KnownStyle :\n(S) /Name ,\n/SimpleStyle :\n\
        (Dots) 0 0 1 1 0 0 0 0 0 [1 0 0] p\n1 Bb\n2 (Fade) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB\n1 1 Xd\n/Paint ;\n/Def ;\n";
    let styles = art_styles(data);
    let part = styles["S"].partial.as_deref().expect("the readable stroke");
    assert_eq!(part.left_out, [A_FILL]);
    assert!(part.pattern_left_out);
}

/// A stroke with an arrowhead whose settings aren't read is read with the head of its other end, and
/// with neither beside an entry that may change how they draw.
#[test]
fn a_stroke_is_read_in_part_without_the_arrowheads_that_are_not_read() {
    let stroke = |entries: &str| {
        let style = "/StrokeStyle : 0 1 0 0 0 Xy\n0 J 0 j 2 w 10 M []0 d0 XR\n0 0 0 1 0 0 0 XA\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n";
        basic("Stroke Style Filter", &format!("{entries}{style}"))
    };
    let head = |end: &str, scale: f64| format!("{scale} /Real (BSArrow{end}Scale) ,\n/GObjRef : (Wedge) /SymbolArt ; (BSArrow{end}Symbol) ,\n");
    let kept = Some(("Wedge".to_string(), 50.0));
    let other = "1 /Int (BSArrowSomethingElse) ,\n";
    for (what, entries, start) in [
        ("a scale out of range", head("Begin", 50.0) + &head("End", 5000.0), kept),
        ("an entry of another name", head("Begin", 50.0) + &head("End", 50.0) + other, None),
    ] {
        let st = style_of(vec![], vec![stroke(&entries)]);
        assert!(!st.plain, "{what}: {st:?}");
        let part = st.partial.as_deref().unwrap_or_else(|| panic!("{what}: {st:?}"));
        assert_eq!((part.left_out.as_slice(), part.paint_left_out), ([AN_ARROWHEAD.to_string()].as_slice(), false), "{what}");
        let [StyleItem::Stroke { width, arrows, .. }] = part.style.items.as_slice() else { panic!("{what}: {part:?}") };
        let arrows = arrows.as_deref().cloned().unwrap_or_default();
        assert_eq!((*width, arrows.start, arrows.end), (2.0, start, None), "{what}");
    }
}

/// The title of an effect is read in the encoding the file's names are read in.
#[test]
fn a_title_is_read_in_the_encoding_of_the_names() {
    let mut data = b"/KnownStyle :\n(S) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n".to_vec();
    data.extend(titled(&basic("Unknown Effect", ""), "Caf#").bytes().map(|b| if b == b'#' { 0x8E } else { b }));
    data.extend(fill("0 0 0 1 0 0 0 Xa").bytes().chain(*b";\n"));
    let mut names = Names::new(obj::NameEncoding::Macintosh);
    let st = art_styles_in(&data, &mut names, DEFAULT_PPI, StyleWriter::default()).remove("S").expect("the style");
    let part = st.partial.expect("the readable part");
    assert_eq!(part.left_out, ["Caf\u{e9}"]);
}

/// Convert to Shape on a fill keeps the style from being plain, and nothing of its readable part is
/// missing.
#[test]
fn a_shape_on_a_fill_leaves_nothing_out_of_the_part() {
    let keys = "0 /Int (Shape) ,\n0 /Real (Absolute) ,\n30 /Real (AbsWidth) ,\n20 /Real (AbsHeight) ,\n4 /Real (RelWidth) ,\n3 /Real (RelHeight) ,\n";
    let shape = basic("Adobe Shape Effects", keys); // brand-ok: the filter's name in the files
    let st = style_of(vec![], vec![compound("Chain Style Filter", &[fill("0 0 0 0 0 0 1 Xa"), shape])]);
    assert!(!st.plain, "{st:?}");
    let part = st.partial.as_deref().expect("the readable part");
    assert_eq!((part.left_out.len(), part.paint_left_out), (0, false));
    assert_eq!(part.style.looks.iter().map(|l| ids(&l.effects)).collect::<Vec<_>>(), [["convertToShape.rectangle"]]);
}

/// The dictionary of an Effect › Pathfinder filter with `Command` `command` and `Mix` `mix`, and
/// the others at the values that most files hold.
fn pathfinder_keys(command: &str, mix: &str) -> String {
    format!(
        "0 /Bool (RemovePoints) ,\n{mix} /Real (Mix) ,\n1 /Bool (ConvertCustom) ,\n{command} /Int (Command) ,\n1 /Real (TrapMaxTint) ,\n\
         1 /Real (TrapAspect) ,\n0.4 /Real (TrapTint) ,\n0.25 /Real (TrapThickness) ,\n0 /Bool (TrapReverse) ,\n10 /Real (Precision) ,\n\
         (Op) /UnicodeString (DisplayString) ,\n0 /Bool (TrapConvertCustom) ,\n0.05 /Real (TrapTintTolerance) ,\n1 /Bool (ExtractUnpainted) ,\n"
    )
}

/// The style `Group`: the object's chain holding `effects`, a stack whose fill and stroke paint
/// nothing, and the object's transparency.
fn group_style(effects: &[String]) -> ArtStyle {
    let stack = compound(
        "Stack Style Filter",
        &[
            basic("Stroke Style Filter", "/StrokeStyle : 0 1 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d\n0 XR\n0 0 Xd\n/Def ;\n (StrokeStyle) ,\n"),
            basic("Conduit Filter", ""),
            basic(
                "Fill Style Filter",
                "/FillStyle : 0 1 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d\n0 XR\n0 0 Xd\n/Def ;\n (FillStyle) ,\n0 /Bool (UseEvenOdd) ,\n",
            ),
        ],
    );
    let mut kids = effects.to_vec();
    kids.extend([stack, blend(0, 1.0)]);
    let data = format!("/KnownStyle :\n(Group) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", &kids));
    art_styles(data.as_bytes()).remove("Group").unwrap_or_default()
}

fn pathfinder(keys: &str) -> String {
    basic("Adobe Pathfinder", keys)
}

#[test]
fn pathfinder_add_is_read_as_its_effect() {
    // GUARDS: an `Adobe Pathfinder` filter made the style not plain, so a group with it came in as its drawn look.
    let st = group_style(&[pathfinder(&pathfinder_keys("0", "0.5"))]);
    assert!(st.plain && st.simple && st.pathfinder, "{st:?}");
    assert!(st.items.is_empty(), "{st:?}");
    let [e] = st.effects.as_slice() else { panic!("{st:?}") };
    assert_eq!((e.id.as_str(), &e.params, e.visible), ("pathfinder.add", &json!({}), true));
}

#[test]
fn each_pathfinder_command_is_read_as_its_effect() {
    // GUARDS: only `Command` 0 (Add) was read; a group with any other operation came in as its drawn look.
    let ids = [
        (1, "pathfinder.intersect"),
        (2, "pathfinder.exclude"),
        (3, "pathfinder.subtract"),
        (4, "pathfinder.minusBack"),
        (5, "pathfinder.divide"),
        (6, "pathfinder.outline"),
        (7, "pathfinder.trim"),
        (8, "pathfinder.merge"),
        (9, "pathfinder.crop"),
        (10, "pathfinder.hardMix"),
    ];
    for (command, id) in ids {
        let st = group_style(&[pathfinder(&pathfinder_keys(&command.to_string(), "0.5"))]);
        assert!(st.plain && st.simple && st.pathfinder, "{command}: {st:?}");
        let [e] = st.effects.as_slice() else { panic!("{command}: {st:?}") };
        // `ExtractUnpainted` is on.
        let params = if matches!(command, 5 | 6) { json!({"removeUnpainted": true}) } else { json!({}) };
        assert_eq!((e.id.as_str(), &e.params, e.visible), (id, &params, true), "{command}");
    }
}

#[test]
fn pathfinder_options_are_read_with_the_effect() {
    // GUARDS: a group whose effect had an option at another value came in as its drawn look.
    let with = |command: &str, entries: &[(&str, &str)]| {
        entries.iter().fold(pathfinder_keys(command, "0.5"), |keys, (from, to)| keys.replace(&format!("{from} ,\n"), &format!("{to} ,\n")))
    };
    let (precision, points, unpainted) = ("10 /Real (Precision)", "0 /Bool (RemovePoints)", "1 /Bool (ExtractUnpainted)");
    let cases = [
        // Precision is in micrometers, and the effect's is in points.
        (with("0", &[(precision, "5 /Real (Precision)")]), json!({"precision": 0.014173})),
        (with("0", &[(precision, "352.7778 /Real (Precision)")]), json!({"precision": 1.0})),
        // The ends of the effect's range, 0.001 to 10 pt.
        (with("1", &[(precision, "0.3528 /Real (Precision)")]), json!({"precision": 0.001})),
        (with("1", &[(precision, "3527.7778 /Real (Precision)")]), json!({"precision": 10.0})),
        (with("8", &[(points, "1 /Bool (RemovePoints)")]), json!({"removeRedundantPoints": true})),
        (with("5", &[]), json!({"removeUnpainted": true})),
        (with("5", &[(unpainted, "0 /Bool (ExtractUnpainted)")]), json!({})),
        (with("6", &[(unpainted, "0 /Bool (ExtractUnpainted)")]), json!({})),
        // Trim doesn't use it.
        (with("7", &[(unpainted, "0 /Bool (ExtractUnpainted)")]), json!({})),
        (
            with("5", &[(precision, "705.5556 /Real (Precision)"), (points, "1 /Bool (RemovePoints)")]),
            json!({"precision": 2.0, "removeRedundantPoints": true, "removeUnpainted": true}),
        ),
        (
            with("11", &[(precision, "705.5556 /Real (Precision)"), (points, "1 /Bool (RemovePoints)")]),
            json!({"mixingRate": 50.0, "precision": 2.0, "removeRedundantPoints": true}),
        ),
    ];
    for (keys, params) in cases {
        let st = group_style(&[pathfinder(&keys)]);
        assert!(st.plain && st.simple && st.pathfinder, "{keys}: {st:?}");
        let [e] = st.effects.as_slice() else { panic!("{keys}: {st:?}") };
        assert_eq!(e.params, params, "{keys}");
    }
}

#[test]
fn soft_mix_is_read_with_its_mixing_rate() {
    for (mix, rate) in [("0.5", 50.0), ("0.3", 30.0), ("0.01", 1.0), ("1", 100.0)] {
        let st = group_style(&[pathfinder(&pathfinder_keys("11", mix))]);
        assert!(st.plain && st.simple && st.pathfinder, "{mix}: {st:?}");
        let [e] = st.effects.as_slice() else { panic!("{mix}: {st:?}") };
        assert_eq!((e.id.as_str(), &e.params), ("pathfinder.softMix", &json!({"mixingRate": rate})), "{mix}");
    }
    // A rate the effect doesn't take keeps the drawn look.
    for mix in ["0", "0.005", "1.5", "-0.5", "1e999"] {
        let st = group_style(&[pathfinder(&pathfinder_keys("11", mix))]);
        assert!(!st.plain && !st.pathfinder && st.effects.is_empty(), "{mix}: {st:?}");
    }
}

#[test]
fn trap_and_unknown_pathfinder_commands_keep_the_drawn_look() {
    for command in [12, 13, 40] {
        let st = group_style(&[pathfinder(&pathfinder_keys(&command.to_string(), "0.5"))]);
        assert!(!st.plain && !st.pathfinder && st.effects.is_empty(), "{command}: {st:?}");
    }
}

fn stroke(paint: &str) -> String {
    basic("Stroke Style Filter", &format!("/StrokeStyle : 0 1 0 0 0 Xy\n0 J 0 j 2 w 10 M []0 d0 XR\n{paint}\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n"))
}

fn offset(ofst: f64, jntp: i64, mlim: f64) -> String {
    basic("Adobe Offset Path", &format!("{ofst} /Real (ofst) ,\n{mlim} /Real (mlim) ,\n{jntp} /Int (jntp) ,\n"))
}

/// Style `Fx`: `effects` on the whole object over a stack of a fill (with `on_fill` before its
/// fill style, `after_fill` after it) and a stroke (with `on_stroke` and `after_stroke`).
fn path_style(effects: &[String], on_fill: &[String], after_fill: &[String], on_stroke: &[String], after_stroke: &[String]) -> ArtStyle {
    let item = |before: &[String], paint: String, after: &[String]| {
        if before.is_empty() && after.is_empty() {
            return paint;
        }
        compound("Chain Style Filter", &[before.concat(), paint, after.concat()])
    };
    let stack = compound(
        "Stack Style Filter",
        &[
            item(on_stroke, stroke("0 0 0 1 0 0 0 XA"), after_stroke),
            item(on_fill, fill("0 0 0 0 1 0 0 Xa"), after_fill),
            basic("Conduit Filter", ""),
        ],
    );
    let root = compound("Chain Style Filter", &[effects.concat(), stack]);
    let data = format!("/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n{root}");
    art_styles(data.as_bytes()).remove("Fx").unwrap()
}

fn ids(effects: &[Effect]) -> Vec<&str> {
    effects.iter().map(|e| e.id.as_str()).collect()
}

#[test]
fn a_path_takes_raster_effects_on_single_fills_and_strokes() {
    // GUARDS: a shadow, glow, feather or blur on one fill or stroke left the path its drawn look.
    let blur = |deviation: f64| basic("Adobe PSL Gaussian Blur", &format!("{deviation} /Real (blur) ,\n")); // brand-ok: the filter's name in the files
    let shadow = || basic("Adobe Drop Shadow", &shadow_keys("0 /Int (csrc) ,\n")); // brand-ok: the filter's name in the files
    let dark = || basic("Adobe Drop Shadow", &shadow_keys("1 /Int (csrc) ,\n")); // brand-ok: the filter's name in the files
    let feather = || basic("Adobe Fuzzy Mask", "2 /Real (Radius) ,\n"); // brand-ok: the filter's name in the files
    let round = || basic("Adobe Round Corners", "5 /Real (radius) ,\n"); // brand-ok: the filter's name in the files
    let glow_keys = |color: &str| format!("0 /Int (blnd) ,\n0.4 /Real (opac) ,\n17 /Real (blur) ,\n{}", color_entry(color, "0 0 1"));
    let outer = || basic("Adobe Outer Glow", &glow_keys("sclr")); // brand-ok: the filter's name in the files
    let inner = || basic("Adobe Inner Glow", &format!("{}1 /Int (gtyp) ,\n", glow_keys("gclr"))); // brand-ok: the filter's name in the files
    let hidden = |effect: String| effect.replacen("1 /Visible", "0 /Visible", 1);
    // The effects of one fill or stroke draw in the order they are listed in, so none keeps the look.
    let cases = [
        ("a shadow", vec![], vec![shadow()], vec![], true),
        ("a feather on the fill and a blur on the stroke", vec![], vec![feather()], vec![blur(3.0)], true),
        ("a blur and a shadow of the blurred art", vec![], vec![blur(4.5), shadow()], vec![], true),
        ("a shadow and a blur of both", vec![], vec![shadow(), blur(3.0)], vec![], true),
        ("a blur and an outer glow of the blurred art", vec![], vec![blur(1.0), outer()], vec![], true),
        ("a blur and a feather of the blurred art", vec![], vec![blur(3.0), feather()], vec![], true),
        ("a feather and a blur of the feathered art", vec![], vec![feather(), blur(3.0)], vec![], true),
        ("a blur and a shadow in the blurred art's colors", vec![], vec![blur(4.0), dark()], vec![], true),
        ("a shadow in the art's colors", vec![], vec![dark()], vec![], true),
        ("a shadow and an outer glow", vec![], vec![shadow(), outer()], vec![inner()], true),
        ("an inner glow and a shadow of both", vec![], vec![inner(), shadow()], vec![], true),
        ("a shadow and an inner glow of both", vec![], vec![shadow(), inner()], vec![], true),
        ("a shadow of the feathered art", vec![], vec![feather(), shadow()], vec![], true),
        ("an inner glow and a feather of both", vec![], vec![inner(), feather()], vec![], true),
        ("a shadow and a feather that is off", vec![], vec![hidden(feather()), shadow()], vec![], true),
        ("an effect that reshapes the fill", vec![], vec![round()], vec![], false),
        ("an effect on the object too", vec![round()], vec![shadow()], vec![], false),
        ("an effect on the object that is off", vec![hidden(round())], vec![shadow()], vec![], true),
    ];
    for (what, on_object, on_fill, on_stroke, taken) in cases {
        let st = path_style(&on_object, &[], &on_fill, &[], &on_stroke);
        assert_eq!((st.plain, st.simple, st.stacked), (true, false, taken), "{what}: {st:?}");
        // Bottom first: the fill, then the stroke.
        let read: Vec<usize> = st.looks.iter().map(|l| l.effects.len()).collect();
        assert_eq!(read, [on_fill.len(), on_stroke.len()], "{what}");
    }
    let dots = compound("Chain Style Filter", &[fill("(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p"), shadow()]);
    let stack = compound("Stack Style Filter", &[dots, basic("Conduit Filter", "")]);
    let data = format!("/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", &[stack]));
    let st = &art_styles(data.as_bytes())["Fx"];
    assert_eq!((st.plain, st.stacked), (true, false), "a pattern fill: {st:?}");
}

#[test]
fn offset_path_on_the_object_is_read_with_its_settings() {
    // GUARDS: an object with Offset Path kept its drawn look, and the effect was read only on type.
    let st = path_style(&[offset(4.0, 1, 6.0)], &[], &[], &[], &[]);
    assert!(st.plain && st.simple, "{st:?}");
    let [e] = st.effects.as_slice() else { panic!("{:?}", st.effects) };
    assert_eq!((e.id.as_str(), &e.params), ("path.offsetPath", &json!({"offset": 4.0, "joins": "bevel", "miterLimit": 6.0})));
    assert!(e.visible);
    for (jntp, joins) in [(0, "round"), (2, "miter")] {
        let st = path_style(&[offset(-5.0, jntp, 7.0)], &[], &[], &[], &[]);
        assert_eq!((&st.effects[0].params["joins"], &st.effects[0].params["offset"]), (&json!(joins), &json!(-5.0)));
    }
}

#[test]
fn a_hidden_pathfinder_effect_comes_in_hidden() {
    let st = group_style(&[pathfinder(&pathfinder_keys("0", "0.5")).replacen("1 /Visible", "0 /Visible", 1)]);
    assert!(st.simple, "{st:?}");
    let [e] = st.effects.as_slice() else { panic!("{st:?}") };
    assert_eq!((e.id.as_str(), e.visible), ("pathfinder.add", false));
}

#[test]
fn pathfinder_effects_keep_their_order_among_the_objects_effects() {
    let offset = basic("Adobe Offset Path", "3 /Real (ofst) ,\n0 /Int (jntp) ,\n4 /Real (mlim) ,\n");
    let st = group_style(&[pathfinder(&pathfinder_keys("0", "0.5")), offset.clone()]);
    assert!(st.plain, "{st:?}");
    assert_eq!(ids(&st.effects), ["pathfinder.add", "path.offsetPath"]);
    // GUARDS: an effect before the Pathfinder effect was read too, and the group drew the Pathfinder
    // effect first, which isn't what the file draws.
    let st = group_style(&[offset, pathfinder(&pathfinder_keys("0", "0.5"))]);
    assert!(!st.plain, "{st:?}");
}

#[test]
fn pathfinder_settings_this_does_not_read_keep_the_drawn_look() {
    let add = pathfinder_keys("0", "0.5");
    let cases = [
        ("no Command", add.replace("0 /Int (Command) ,\n", "")),
        ("Trap", add.replace("0 /Int (Command)", "12 /Int (Command)")),
        ("unknown Command", add.replace("0 /Int (Command)", "40 /Int (Command)")),
        ("negative Command", add.replace("0 /Int (Command)", "-1 /Int (Command)")),
        ("fractional Command", add.replace("0 /Int (Command)", "2.5 /Int (Command)")),
        ("huge Command", add.replace("0 /Int (Command)", "1e999 /Int (Command)")),
        ("Command as a real", add.replace("0 /Int (Command)", "0 /Real (Command)")),
        ("Command without a number", add.replace("0 /Int (Command)", "(zero) /Int (Command)")),
        // A number before the string isn't its value.
        ("Command with a string after a number", add.replace("0 /Int (Command)", "3 (zero) /Int (Command)")),
        ("Command twice", add.clone() + "1 /Int (Command) ,\n"),
        // GUARDS: the last of a repeated key was read, so a Trap command followed by Add was read as Add.
        ("Command twice, Add last", add.replace("0 /Int (Command)", "12 /Int (Command) ,\n0 /Int (Command)")),
        ("Command twice, both Add", add.replace("0 /Int (Command)", "0 /Int (Command) ,\n0 /Int (Command)")),
        ("an option twice, the read value last", add.replace("10 /Real (Precision)", "5 /Real (Precision) ,\n10 /Real (Precision)")),
        ("unknown key", add.clone() + "1 /Int (Extra) ,\n"),
        ("unknown string", add.clone() + "(x) /String (Extra) ,\n"),
        ("an array", add.clone() + "/Array :\n1 /Real ,\n; (Extra) ,\n"),
        ("many strings", add.clone() + &(0..40).map(|i| format!("(x) /String (DisplayString{i}) ,\n")).collect::<String>()),
        ("missing option", add.replace("0.25 /Real (TrapThickness) ,\n", "")),
        ("missing Mix", add.replace("0.5 /Real (Mix) ,\n", "")),
        ("option of the wrong type", add.replace("10 /Real (Precision)", "10 /Int (Precision)")),
        ("missing Precision", add.replace("10 /Real (Precision) ,\n", "")),
        ("missing RemovePoints", add.replace("0 /Bool (RemovePoints) ,\n", "")),
        ("missing ExtractUnpainted", add.replace("1 /Bool (ExtractUnpainted) ,\n", "")),
        ("no Precision", add.replace("10 /Real (Precision)", "0 /Real (Precision)")),
        ("negative Precision", add.replace("10 /Real (Precision)", "-5 /Real (Precision)")),
        // Under 0.001 pt, and over 10 pt.
        ("small Precision", add.replace("10 /Real (Precision)", "0.35 /Real (Precision)")),
        ("large Precision", add.replace("10 /Real (Precision)", "3528 /Real (Precision)")),
        ("huge Precision", add.replace("10 /Real (Precision)", "1e999 /Real (Precision)")),
        ("Precision without a number", add.replace("10 /Real (Precision)", "(ten) /Real (Precision)")),
        ("RemovePoints of 2", add.replace("0 /Bool (RemovePoints)", "2 /Bool (RemovePoints)")),
        ("RemovePoints without a number", add.replace("0 /Bool (RemovePoints)", "(on) /Bool (RemovePoints)")),
        ("RemovePoints as an int", add.replace("0 /Bool (RemovePoints)", "0 /Int (RemovePoints)")),
        ("ExtractUnpainted of 2", add.replace("1 /Bool (ExtractUnpainted)", "2 /Bool (ExtractUnpainted)")),
        ("ExtractUnpainted without a number", add.replace("1 /Bool (ExtractUnpainted)", "(on) /Bool (ExtractUnpainted)")),
        ("ExtractUnpainted as an int", add.replace("1 /Bool (ExtractUnpainted)", "1 /Int (ExtractUnpainted)")),
        ("ConvertCustom off", add.replace("1 /Bool (ConvertCustom)", "0 /Bool (ConvertCustom)")),
        ("other trap tint", add.replace("0.4 /Real (TrapTint)", "0.25 /Real (TrapTint)")),
        ("other trap thickness", add.replace("0.25 /Real (TrapThickness)", "1 /Real (TrapThickness)")),
        ("Mix on Add", add.replace("0.5 /Real (Mix)", "0.3 /Real (Mix)")),
        ("Mix on Intersect", pathfinder_keys("1", "0.3")),
        ("Mix on Hard Mix", pathfinder_keys("10", "0.3")),
        ("Mix as a bool", add.replace("0.5 /Real (Mix)", "1 /Bool (Mix)")),
        ("Soft Mix with Mix as an int", pathfinder_keys("11", "0.5").replace("0.5 /Real (Mix)", "1 /Int (Mix)")),
        ("Soft Mix without Mix", pathfinder_keys("11", "0.5").replace("0.5 /Real (Mix) ,\n", "")),
        ("Soft Mix with a large Precision", pathfinder_keys("11", "0.3").replace("10 /Real (Precision)", "3528 /Real (Precision)")),
        ("Intersect with a large Precision", pathfinder_keys("1", "0.5").replace("10 /Real (Precision)", "3528 /Real (Precision)")),
        ("Command twice, Intersect then Add", add.replace("0 /Int (Command)", "1 /Int (Command) ,\n0 /Int (Command)")),
    ];
    for (case, keys) in cases {
        let st = group_style(&[pathfinder(&keys)]);
        assert!(!st.plain && !st.pathfinder && st.effects.is_empty(), "{case}: {st:?}");
    }
}

#[test]
fn a_pathfinder_effect_outside_the_objects_chain_keeps_the_drawn_look() {
    let pf = pathfinder(&pathfinder_keys("0", "0.5"));
    // On a fill of its own.
    let item = compound("Chain Style Filter", &[pf.clone(), fill("0 0 0 1 0 0 0 Xa")]);
    let data =
        format!("/KnownStyle :\n(Item) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", &[compound("Stack Style Filter", &[item])]));
    let st = &art_styles(data.as_bytes())["Item"];
    assert!(!st.plain, "{st:?}");
    // In a style that isn't an object's chain.
    let data = format!("/KnownStyle :\n(Bare) /Name ,\n/ActiveStyle :\n{pf}");
    let st = &art_styles(data.as_bytes())["Bare"];
    assert!(!st.plain && st.effects.is_empty(), "{st:?}");
}

#[test]
fn a_pathfinder_effect_with_fills_of_its_own_keeps_the_drawn_look() {
    let stack = compound("Stack Style Filter", &[fill("0 0 0 1 0 0 0 Xa"), basic("Conduit Filter", "")]);
    let data = format!(
        "/KnownStyle :\n(Filled) /Name ,\n/ActiveStyle :\n{}",
        compound("Chain Style Filter", &[pathfinder(&pathfinder_keys("0", "0.5")), stack])
    );
    let st = &art_styles(data.as_bytes())["Filled"];
    assert!(st.pathfinder && !st.simple, "{st:?}");
}

#[test]
fn outline_object_and_outline_stroke_are_read_with_no_settings() {
    // GUARDS: `Adobe Outline Type` and `Adobe Outline Stroke` weren't read, so the style kept its drawn look.
    let outline = basic("Adobe Outline Type", "");
    let outline_stroke = basic("Adobe Outline Stroke", "");
    let st = path_style(&[outline.clone(), outline_stroke.clone()], &[], &[], &[], &[]);
    assert!(st.plain && st.simple, "{st:?}");
    assert_eq!(ids(&st.effects), ["path.outlineObject", "path.outlineStroke"]);
    // No `width`: the stroke gives it.
    // test-lint: allow all-unguarded the ids of the two effects are asserted above
    assert!(st.effects.iter().all(|e| e.params == json!({})), "{:?}", st.effects);
    // On a fill and on a stroke: Outline Object before the item's own style, Outline Stroke after it.
    let (before, after) = (std::slice::from_ref(&outline), std::slice::from_ref(&outline_stroke));
    let st = path_style(&[], before, after, before, after);
    assert!(st.plain && !st.simple, "{st:?}");
    // Bottom first: the fill, then the stroke.
    assert!(matches!(st.items.as_slice(), [StyleItem::Fill(_), StyleItem::Stroke { .. }]), "{:?}", st.items);
    for look in &st.looks {
        assert_eq!(ids(&look.effects), ["path.outlineObject", "path.outlineStroke"]);
    }
}

#[test]
fn path_effects_keep_their_order_and_visibility() {
    let hidden = offset(3.0, 0, 4.0).replacen("1 /Visible", "0 /Visible", 1);
    let st = path_style(&[hidden, offset(6.0, 1, 4.0)], &[], &[], &[], &[]);
    assert!(st.plain && st.simple, "{st:?}");
    let offsets: Vec<_> = st.effects.iter().map(|e| (e.params["offset"].as_f64(), e.visible)).collect();
    assert_eq!(offsets, [(Some(3.0), false), (Some(6.0), true)]);
    // On a fill and a stroke, with another effect after it.
    let transform = basic("Adobe Transform", "2 /Int (numCopies) ,\n");
    let after = std::slice::from_ref(&transform);
    let st = path_style(&[], &[offset(2.0, 2, 4.0)], after, &[offset(-1.0, 0, 4.0)], after);
    assert!(st.plain, "{st:?}");
    assert_eq!(ids(&st.looks[0].effects), ["path.offsetPath", "distort.transform"]);
    assert_eq!(ids(&st.looks[1].effects), ["path.offsetPath", "distort.transform"]);
    assert_eq!((st.looks[0].effects[0].params["offset"].as_f64(), st.looks[1].effects[0].params["offset"].as_f64()), (Some(2.0), Some(-1.0)));
}

#[test]
fn offset_path_with_settings_not_read_keeps_the_drawn_look() {
    // GUARDS: a missing setting was read as 10 pt, miter or 4, and an out-of-range one was clamped.
    let complete = "4 /Real (ofst) ,\n1 /Int (jntp) ,\n6 /Real (mlim) ,\n";
    let bodies = [
        String::new(),
        "4 /Real (ofst) ,\n".into(),
        "1 /Int (jntp) ,\n".into(),
        "4 /Real (ofst) ,\n1 /Int (jntp) ,\n".into(),
        format!("{complete}1 /Int (later) ,\n"),
        format!("{complete}(x) /UnicodeString (DisplayString) ,\n"),
        complete.replace("/Int (jntp)", "/Real (jntp)"),
        complete.replace("4 /Real (ofst)", "(4) /Real (ofst)"),
        complete.replace("4 /Real (ofst)", "1e999 /Real (ofst)"),
        complete.replace("4 /Real (ofst)", "100001 /Real (ofst)"),
        complete.replace("6 /Real (mlim)", "0.5 /Real (mlim)"),
        complete.replace("6 /Real (mlim)", "501 /Real (mlim)"),
        complete.replace("1 /Int (jntp)", "3 /Int (jntp)"),
        complete.replace("1 /Int (jntp)", "-1 /Int (jntp)"),
        complete.replace("1 /Int (jntp)", "0.5 /Int (jntp)"),
    ];
    for body in &bodies {
        let filter = basic("Adobe Offset Path", body);
        let one = std::slice::from_ref(&filter);
        for st in [path_style(one, &[], &[], &[], &[]), path_style(&[], one, &[], &[], &[])] {
            assert!(!st.plain, "{body:?}: {st:?}");
        }
    }
    assert!(path_style(&[basic("Adobe Offset Path", complete)], &[], &[], &[], &[]).plain);
    // The outline effects have no settings.
    for name in ["Adobe Outline Type", "Adobe Outline Stroke"] {
        assert!(!path_style(&[basic(name, "1 /Real (width) ,\n")], &[], &[], &[], &[]).plain, "{name}");
        assert!(!path_style(&[basic(name, "/Array : 1 /Real , ; (width) ,\n")], &[], &[], &[], &[]).plain, "{name}");
    }
}

/// The style `Fx`: effect `name` on the whole object, its dictionary holding `keys`.
fn distort_effect_style(name: &str, keys: &str) -> ArtStyle {
    let data = format!("/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", &[basic(name, keys)]));
    art_styles(data.as_bytes()).remove("Fx").unwrap_or_default()
}

/// The params of effect `name` with `keys`, `None` when the style keeps the drawn look.
fn read_effect(name: &str, keys: &str) -> Option<serde_json::Value> {
    let st = distort_effect_style(name, keys);
    if !st.plain {
        return None;
    }
    let [e] = st.effects.as_slice() else { panic!("{st:?}") };
    Some(e.params.clone())
}

/// A filter named `name` whose dictionary holds `entries`.
fn dict(name: &str, entries: &[(&str, Kind, f64)]) -> Filter {
    let kinds = entries.iter().map(|(k, kind, _)| (k.to_string(), *kind)).collect();
    let params = entries.iter().map(|(k, _, v)| (k.to_string(), *v)).collect();
    Filter { name: name.into(), kinds, params, ..Filter::default() }
}

fn close(a: &serde_json::Value, want: f64) -> bool {
    a.as_f64().is_some_and(|a| (a - want).abs() < 1e-6)
}

#[test]
fn a_warp_keeps_its_typed_settings_and_leaves_bad_settings_as_drawn() {
    let valid = "4 /Int (DeformStyle) ,\n0.4 /Real (DeformValue) ,\n-0.2 /Real (DeformHoriz) ,\n1 /Bool (Rotate) ,\n";
    let style = distort_effect_style(DEFORM, valid);
    assert!(style.plain, "{style:?}");
    let [effect] = style.effects.as_slice() else { panic!("{style:?}") };
    assert_eq!(effect.id, "warp.arch");
    assert_eq!(
        (&effect.params["bend"], &effect.params["horizontal"], &effect.params["orientation"]),
        (&json!(40.0), &json!(-20.0), &json!("vertical"))
    );

    for malformed in [
        valid.replace("4 /Int", "4.5 /Int"),
        valid.replace("4 /Int", "-1e30 /Int"),
        valid.replace("0.4 /Real", "2 /Real"),
        valid.replace("1 /Bool", "2 /Bool"),
    ] {
        assert!(!distort_effect_style(DEFORM, &malformed).plain, "{malformed}");
    }
}

/// Every switch of the Transform effect, as files write them.
const SWITCHES: &str = "0 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n";

#[test]
fn a_transform_reads_its_factors_and_radians() {
    // GUARDS: the percent and degree entries (what the dialog shows) were read, and the options were not.
    let p = read_effect(
        "Adobe Transform",
        "150 /Real (scaleH_Percent) ,\n1.4 /Real (scaleH_Factor) ,\n80 /Real (scaleV_Percent) ,\n1.2 /Real (scaleV_Factor) ,\n\
         30 /Real (rotate_Degrees) ,\n0.471238898 /Real (rotate_Radians) ,\n-8 /Real (moveV_Pts) ,\n3 /Real (moveH_Pts) ,\n\
         2 /Int (numCopies) ,\n0 /Int (pinPoint) ,\n1 /Bool (reflectX) ,\n0 /Bool (transformObjects) ,\n1 /Bool (transformPatterns) ,\n\
         1 /Bool (scaleLines) ,\n0 /Bool (randomize) ,\n",
    )
    .unwrap();
    assert!(close(&p["scaleH"], 140.0) && close(&p["scaleV"], 120.0) && close(&p["rotate"], 27.0), "{p}");
    assert_eq!((&p["moveH"], &p["moveV"], &p["copies"], &p["reference"]), (&json!(3.0), &json!(8.0), &json!(2), &json!(0)));
    assert_eq!((&p["reflectX"], &p["reflectY"]), (&json!(true), &json!(false)));
    assert_eq!((&p["objects"], &p["patterns"], &p["strokes"]), (&json!(false), &json!(true), &json!(true)));
}

#[test]
fn a_transforms_percent_and_degrees_alone_change_nothing() {
    let p = read_effect("Adobe Transform", &format!("150 /Real (scaleH_Percent) ,\n30 /Real (rotate_Degrees) ,\n{SWITCHES}")).unwrap();
    assert_eq!((&p["scaleH"], &p["scaleV"], &p["rotate"]), (&json!(100.0), &json!(100.0), &json!(0.0)));
}

#[test]
fn a_transforms_reference_point_and_move_up() {
    for pin in 0..9 {
        let p = read_effect("Adobe Transform", &format!("0.5 /Real (scaleH_Factor) ,\n{pin} /Int (pinPoint) ,\n{SWITCHES}")).unwrap();
        assert_eq!(p["reference"], json!(pin));
    }
    // A move up the page in the file is a move up in the document, whose y runs down.
    let p = read_effect("Adobe Transform", &format!("10 /Real (moveV_Pts) ,\n{SWITCHES}")).unwrap();
    assert_eq!(p["moveV"], json!(-10.0));
    let p = read_effect("Adobe Transform", &format!("4 /Int (pinPoint) ,\n{SWITCHES}")).unwrap();
    assert_eq!((&p["objects"], &p["copies"], &p["scaleH"]), (&json!(true), &json!(0), &json!(100.0)));
}

#[test]
fn a_transform_without_the_options_its_change_depends_on_keeps_the_drawn_look() {
    // Missing Scale Strokes & Effects or Transform Patterns are the app's settings, not the file's.
    let half = "0.5 /Real (scaleH_Factor) ,\n0.5 /Real (scaleV_Factor) ,\n";
    assert_eq!(read_effect("Adobe Transform", &format!("{half}0 /Bool (transformPatterns) ,\n")), None);
    assert_eq!(read_effect("Adobe Transform", &format!("{half}0 /Bool (scaleLines) ,\n")), None);
    // A move scales nothing; with Transform Patterns given, it reads.
    let p = read_effect("Adobe Transform", "5 /Real (moveH_Pts) ,\n0 /Bool (transformPatterns) ,\n").unwrap();
    assert_eq!(p["strokes"], json!(false));
    // On a fill's own Transform, only that fill's paint counts: a solid fill moves the same either way.
    let moved = basic("Adobe Transform", "5 /Real (moveH_Pts) ,\n");
    let item = |paint: &str| {
        let item = compound("Chain Style Filter", &[fill(paint), moved.clone()]);
        let data =
            format!("/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", &[compound("Stack Style Filter", &[item])]));
        art_styles(data.as_bytes()).remove("Fx").unwrap_or_default().plain
    };
    assert!(item("0 0 0 1 0 0 0 Xa"));
    assert!(!item("(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p"));
}

#[test]
fn a_random_transform_keeps_the_drawn_look() {
    // The file holds no seed for its random share.
    assert_eq!(read_effect("Adobe Transform", &format!("1 /Bool (randomize) ,\n{SWITCHES}")), None);
}

/// Free Distort's dictionary: the source corners `src` and the destination `dst`, top left, top
/// right, bottom left, bottom right, y up.
fn corners(src: [[f64; 2]; 4], dst: [[f64; 2]; 4]) -> String {
    let mut out = String::new();
    for (which, c) in [("src", src), ("dst", dst)] {
        for (i, [h, v]) in c.into_iter().enumerate() {
            out += &format!("{h} /Real ({which}{i}h) ,\n{v} /Real ({which}{i}v) ,\n");
        }
    }
    out
}

fn unit_corners(p: &serde_json::Value) -> Vec<[f64; 2]> {
    p["corners"].as_array().unwrap().iter().map(|c| [c[0].as_f64().unwrap(), c[1].as_f64().unwrap()]).collect()
}

fn corners_near(a: &[[f64; 2]], b: &[[f64; 2]]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9)
}

#[test]
fn free_distort_measures_its_corners_in_its_own_frame() {
    // GUARDS: Free Distort wasn't read, and type with it came in as its drawn look.
    let dst = [[180.0, 310.0], [320.0, 300.0], [210.0, 240.0], [250.0, 260.0]];
    // A frame wider than the object (its stroke's): the corners are fractions of that frame.
    let p = read_effect("Adobe Free Distort", &corners([[195.0, 305.0], [305.0, 305.0], [195.0, 245.0], [305.0, 245.0]], dst)).unwrap();
    let want = [[-15.0 / 110.0, -5.0 / 60.0], [125.0 / 110.0, 5.0 / 60.0], [0.5, 0.75], [15.0 / 110.0, 65.0 / 60.0]];
    assert!(corners_near(&unit_corners(&p), &want), "{p}");
    assert_eq!(p["version"], json!(1), "each anchor and handle moves by itself");
    // A unit frame: the same corners measured in it, far outside the unit box.
    let p = read_effect("Adobe Free Distort", &corners([[0.0, 0.0], [1.0, 0.0], [0.0, -1.0], [1.0, -1.0]], dst)).unwrap();
    assert!(corners_near(&unit_corners(&p), &[[180.0, -310.0], [320.0, -300.0], [250.0, -260.0], [210.0, -240.0]]), "{p}");
    // No corners: no change.
    let p = read_effect("Adobe Free Distort", "").unwrap();
    assert!(corners_near(&unit_corners(&p), &[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]), "{p}");
}

#[test]
fn free_distort_without_every_corner_or_an_upright_frame_keeps_the_drawn_look() {
    let src = [[0.0, 0.0], [1.0, 0.0], [0.0, -1.0], [1.0, -1.0]];
    let dst = [[0.1, 0.0], [1.0, 0.1], [0.0, -1.0], [1.0, -1.2]];
    let all = corners(src, dst);
    // The destination alone, one entry missing, a frame that is turned or of no height.
    let dst_only: String = all.lines().filter(|l| l.contains("(dst")).map(|l| format!("{l}\n")).collect();
    let short = all.replace("-1.2 /Real (dst3v) ,\n", "");
    for keys in [
        dst_only,
        short,
        corners([[0.0, 0.0], [1.0, 0.5], [0.0, -1.0], [1.0, -1.0]], dst),
        corners([[0.0, 0.0], [1.0, 0.0], [0.0, 0.0], [1.0, 0.0]], dst),
        // A frame too wide for a number.
        corners([[-1e308, 0.0], [1e308, 0.0], [-1e308, -1.0], [1e308, -1.0]], dst),
    ] {
        assert_eq!(read_effect("Adobe Free Distort", &keys), None, "{keys}");
    }
}

#[test]
fn pucker_and_twist_keep_their_sense() {
    // Negative is Pucker; a positive angle turns clockwise in the file and in the catalog.
    assert_eq!(read_effect("Adobe Punk and Bloat", "-35 /Real (d_factor) ,\n"), Some(json!({"amount": -35.0})));
    assert_eq!(read_effect("Adobe Punk and Bloat", ""), Some(json!({"amount": 0.0})));
    assert_eq!(read_effect("Adobe Twirl", "45 /Real (angle) ,\n"), Some(json!({"angle": 45.0})));
    assert_eq!(read_effect("Adobe Twirl", ""), Some(json!({"angle": 0.0})));
    assert_eq!(read_effect("Adobe Punk and Bloat", "250 /Real (d_factor) ,\n"), None);
    assert_eq!(read_effect("Adobe Twirl", "4000 /Real (angle) ,\n"), None);
}

#[test]
fn any_object_takes_the_distort_effects_that_draw_as_its_drawn_look() {
    // GUARDS: `simple` left out every Distort & Transform effect, so only type took them.
    let simple = |name: &str, keys: &str| {
        let st = distort_effect_style(name, keys);
        assert!(st.plain, "{name}: {st:?}");
        st.simple
    };
    assert!(simple("Adobe Twirl", "45 /Real (angle) ,\n"));
    assert!(simple("Adobe Transform", &format!("0.5 /Real (scaleH_Factor) ,\n{SWITCHES}")));
    assert!(simple("Adobe Scribble and Tweak", ""));
    assert!(simple("Adobe Punk and Bloat", ""));
    assert!(simple("Adobe Free Distort", ""));
    // A slant, and corners that make no parallelogram.
    let src = [[0.0, 0.0], [1.0, 0.0], [0.0, -1.0], [1.0, -1.0]];
    assert!(simple("Adobe Free Distort", &corners(src, [[0.2, 0.0], [1.2, 0.0], [0.0, -1.0], [1.0, -1.0]])));
    assert!(simple("Adobe Free Distort", &corners(src, [[0.2, 0.0], [1.2, 0.1], [0.0, -1.0], [1.0, -1.0]])));
    // Pucker & Bloat and Zig Zag: objects other than type check them against their drawn look (`read::ops`).
    assert!(simple("Adobe Punk and Bloat", "-35 /Real (d_factor) ,\n"));
    assert!(simple("Adobe Zigzag", ""));
    // Copies: the same check (`read::ops`).
    assert!(simple("Adobe Transform", &format!("1 /Int (numCopies) ,\n{SWITCHES}")));
    // With another effect, only type takes it.
    let chain = [basic("Adobe Twirl", "45 /Real (angle) ,\n"), basic("Adobe Offset Path", "4 /Real (ofst) ,\n0 /Int (jntp) ,\n4 /Real (mlim) ,\n")];
    let data = format!("/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", &chain));
    let st = art_styles(data.as_bytes()).remove("Fx").unwrap_or_default();
    assert!(st.plain && !st.simple, "{st:?}");
}

#[test]
fn affine_corners_are_a_parallelogram_however_far_they_reach() {
    assert!(affine(&json!({"corners": [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]})));
    assert!(affine(&json!({"corners": [[180.0, -310.0], [320.0, -300.0], [330.0, -250.0], [190.0, -260.0]]})));
    assert!(!affine(&json!({"corners": [[180.0, -310.0], [320.0, -300.0], [330.0, -250.01], [190.0, -260.0]]})));
    // Far from the box, a small shape is held to its own size.
    assert!(!affine(&json!({"corners": [[9999.0, 0.0], [10000.0, 0.0], [10000.05, 1.0], [9999.0, 1.0]]})));
    // GUARDS: a slant written in rounded decimals, in a frame of 33.333 pt, missed by a hair.
    let src = [[0.0, 0.0], [33.333, 0.0], [0.0, -33.333], [33.333, -33.333]];
    let slant = distort_effect_style("Adobe Free Distort", &corners(src, [[6.6667, 0.0], [40.0, 0.0], [0.0, -33.333], [33.333, -33.333]]));
    assert!(slant.plain && slant.simple && affine(&slant.effects[0].params), "{slant:?}");
    assert!(!affine(&json!({"corners": [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]]})));
    assert!(!affine(&json!({})));
}

#[test]
fn roughen_keeps_the_drawn_look() {
    // Its outline is random and the file holds no seed.
    assert_eq!(read_effect("Adobe Roughen", "30 /Real (size) ,\n"), None);
    assert_eq!(read_effect("Adobe Roughen", ""), None);
}

#[test]
fn tweak_picks_its_amounts_by_its_mode_and_moves_every_point_unless_told() {
    let amounts = [("horz", Kind::Real, 30.0), ("vert", Kind::Real, 20.0), ("ahor", Kind::Real, 2.0), ("aver", Kind::Real, 3.0)];
    let mut absolute = amounts.to_vec();
    absolute.push(("absoluteness", Kind::Real, 1.0));
    let want = |h: f64, v: f64, relative: bool| json!({"h": h, "v": v, "relative": relative, "anchors": true, "in": true, "out": true});
    assert_eq!(tweak(&dict("Adobe Scribble and Tweak", &amounts)), Some(want(30.0, 20.0, true)));
    assert_eq!(tweak(&dict("Adobe Scribble and Tweak", &absolute)), Some(want(2.0, 3.0, false)));
    let off = tweak(&dict("Adobe Scribble and Tweak", &[("in", Kind::Bool, 0.0)])).unwrap();
    assert_eq!((&off["anchors"], &off["in"], &off["out"]), (&json!(true), &json!(false), &json!(true)));
    // Random too: it reads only when it moves nothing.
    assert_eq!(read_effect("Adobe Scribble and Tweak", "30 /Real (horz) ,\n"), None);
    assert!(read_effect("Adobe Scribble and Tweak", "").is_some());
    let still = "30 /Real (horz) ,\n0 /Bool (anch) ,\n0 /Bool (in) ,\n0 /Bool (out) ,\n";
    assert!(read_effect("Adobe Scribble and Tweak", still).is_some());
}

#[test]
fn zig_zag_is_absolute_with_four_ridges_and_corners_unless_told() {
    let p = read_effect("Adobe Zigzag", "30 /Real (relAmount) ,\n2 /Real (amount) ,\n").unwrap();
    assert_eq!(p, json!({"size": 2.0, "relative": false, "ridges": 4, "points": "corner"}));
    let p = read_effect(
        "Adobe Zigzag",
        "30 /Real (relAmount) ,\n2 /Real (amount) ,\n0 /Real (absoluteness) ,\n6 /Real (ridges) ,\n1 /Real (roundness) ,\n",
    )
    .unwrap();
    assert_eq!(p, json!({"size": 30.0, "relative": true, "ridges": 6, "points": "smooth"}));
    assert_eq!(read_effect("Adobe Zigzag", "2.5 /Real (ridges) ,\n"), None);
}

#[test]
fn a_distort_entry_this_cant_read_keeps_the_drawn_look_and_unknown_ones_are_ignored() {
    // Not a number, the wrong kind, a switch other than 0 or 1, a whole number that isn't.
    for (name, keys) in [
        ("Adobe Twirl", "NaN /Real (angle) ,\n"),
        ("Adobe Twirl", "45 /Int (angle) ,\n"),
        ("Adobe Zigzag", "2 /Real (absoluteness) ,\n"),
        ("Adobe Transform", "4 /Real (pinPoint) ,\n0 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n"),
        ("Adobe Transform", "2 /Bool (reflectX) ,\n0 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n"),
        ("Adobe Transform", "1e999 /Real (scaleH_Percent) ,\n0 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n"),
        ("Adobe Transform", "1001 /Int (numCopies) ,\n0 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n"),
        // In degrees, too large for a number.
        ("Adobe Transform", "1e308 /Real (rotate_Radians) ,\n0 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n"),
        ("Adobe Free Distort", "(x) /Real (src0h) ,\n"),
    ] {
        assert_eq!(read_effect(name, keys), None, "{name}: {keys}");
    }
    assert_eq!(read_effect("Adobe Twirl", "37 /Real (angle) ,\n9 /Real (futureKey) ,\n"), Some(json!({"angle": 37.0})));
}

#[test]
fn an_effect_with_a_setting_written_twice_keeps_the_drawn_look() {
    // GUARDS: the last of the two entries was read as the setting.
    let glow = format!("1 /Int (blnd) ,\n0.5 /Real (opac) ,\n5 /Real (blur) ,\n{}", color_entry("sclr", "1 0 0"));
    let (shadow, blue) = (shadow_keys("0 /Int (csrc) ,\n"), color_entry("sclr", "0 0 1"));
    for (name, keys, again) in [
        (FEATHER, "3 /Real (Radius) ,\n", "3 /Real (Radius) ,\n"),
        (FEATHER, "3 /Real (Radius) ,\n", "-1 /Real (Radius) ,\n"),
        (GAUSSIAN, "14 /Real (blur) ,\n", "10 /Real (blur) ,\n"),
        (SHADOW, shadow.as_str(), "7 /Real (horz) ,\n"),
        (GLOW, glow.as_str(), blue.as_str()),
        (ROUND_CORNERS, "9 /Real (radius) ,\n", "12 /Real (radius) ,\n"),
        (TWIST, "37 /Real (angle) ,\n", "12 /Real (angle) ,\n"),
        // As a number and as an array.
        (TWIST, "37 /Real (angle) ,\n", "/Array :\n12 /Real ,\n; (angle) ,\n"),
    ] {
        let once = effect_style(name, keys);
        assert_eq!((once.plain, once.effects.len()), (true, 1), "{name}: {keys}");
        for twice in [format!("{again}{keys}"), format!("{keys}{again}")] {
            let style = effect_style(name, &twice);
            assert_eq!((style.plain, style.effects.len()), (false, 0), "{name}: {twice}");
        }
    }
    // A key that Twist doesn't read, once and twice as an array.
    let other = "/Array :\n12 /Real ,\n; (other) ,\n";
    for (keys, read) in [(other.to_string(), true), (other.repeat(2), false)] {
        assert_eq!(effect_style(TWIST, &format!("37 /Real (angle) ,\n{keys}")).plain, read, "{keys}");
    }
    // The settings block's key, for a number too.
    let data = descriptor(&relief_fields(8, 1, b"LDBt"));
    let whole = format!("{}{} /Int (dataSize) ,\n", block(&data), data.len());
    assert!(relief_style(&whole).plain);
    for twice in [format!("1 /Int (data) ,\n{whole}"), format!("{whole}1 /Int (data) ,\n")] {
        assert!(!relief_style(&twice).plain, "{twice}");
    }
}

#[test]
fn an_effect_setting_written_as_an_array_keeps_the_drawn_look() {
    // GUARDS: the setting read as missing, so the Twist came in with no angle.
    assert!(effect_style(TWIST, "").plain);
    assert!(!effect_style(TWIST, "/Array :\n12 /Real ,\n; (angle) ,\n").plain);
}

#[test]
fn a_fill_or_stroke_with_a_setting_written_twice_keeps_the_drawn_look() {
    // GUARDS: the last of the two colors was read as the fill's, and of the two profiles as the stroke's.
    let (red, blue) = (color_entry("FillStyle", "1 0 0"), color_entry("FillStyle", "0 0 1"));
    assert!(chain_style(&[basic(FILL, &red)]).plain);
    assert!(!chain_style(&[basic(FILL, &(red + &blue))]).plain);
    let at = bs_array("BSVariableWidthTValuesArray", &["0", "1"]);
    let widths = |v: &[&str]| bs_array("BSCenteredWidthsArray", v);
    let once = at + &widths(&["1", "0.1"]);
    assert!(width_style(&once).plain);
    assert!(!width_style(&(once + &widths(&["1", "0.5"]))).plain);
}

#[test]
fn a_hidden_fill_comes_in_hidden() {
    let hidden = fill("0 0 0 1 0 0 0 Xa").replacen("1 /Visible", "0 /Visible", 1);
    let data = format!(
        "/KnownStyle :\n(Hidden) /Name ,\n/ActiveStyle :\n{}",
        compound("Chain Style Filter", &[compound("Stack Style Filter", &[fill("0 0 0 0 1 1 1 Xa"), hidden])])
    );
    let st = &art_styles(data.as_bytes())["Hidden"];
    assert!(st.plain, "{st:?}");
    assert_eq!(st.looks.iter().map(|l| l.visible).collect::<Vec<_>>(), [false, true]);
}

/// A descriptor (version 1) of `fields`.
fn descriptor(fields: &[Vec<u8>]) -> Vec<u8> {
    [vec![0, 0, 0, 1], fields.concat()].concat()
}

fn long_field(key: &[u8; 4], v: i32) -> Vec<u8> {
    [&key[..], &[0; 4], b"long", &v.to_be_bytes()].concat()
}

fn enum_field(key: &[u8; 4], kind: &[u8; 4], v: &[u8; 4]) -> Vec<u8> {
    [&key[..], &0x2000u32.to_be_bytes(), kind, v].concat()
}

/// Bas Relief's fields: the filter-gallery code, `detail`, `smoothness` and the light direction `light`.
fn relief_fields(detail: i32, smoothness: i32, light: &[u8; 4]) -> Vec<Vec<u8>> {
    vec![enum_field(b"GEfk", b"GEft", b"BsRl"), long_field(b"Dtl ", detail), long_field(b"Smth", smoothness), enum_field(b"LghD", b"LghD", light)]
}

/// A settings block of `data`: the ASCII85 on comment lines, then `; (data) ,`.
fn block(data: &[u8]) -> String {
    let lines: String = crate::ps::ascii85(data).lines().map(|l| format!("%{l}\n")).collect();
    format!("/Binary : /ASCII85Decode ,\n{lines}; (data) ,\n")
}

/// The style `name`: a black fill and Bas Relief on the object, whose dictionary holds `body`.
fn relief_text(name: &str, body: &str) -> String {
    let stack = compound("Stack Style Filter", &[fill("0 0 0 1 0 0 0 Xa"), basic("Conduit Filter", "")]);
    let relief = basic("PSAdapter_plugin_BsRl", body);
    format!("/KnownStyle :\n({name}) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", &[stack, relief]))
}

/// The style of [`relief_text`].
fn relief_style(body: &str) -> ArtStyle {
    art_styles(relief_text("Relief", body).as_bytes()).remove("Relief").unwrap_or_default()
}

#[test]
fn a_settings_block_without_its_end_leaves_the_next_style_alone() {
    // GUARDS: the block's `~>` was looked for past its own lines, in the next style's block, which was skipped.
    let data = descriptor(&relief_fields(8, 1, b"LDBt"));
    let cut = format!("{}{} /Int (dataSize) ,\n", block(&data).replace("~>", ""), data.len());
    let whole = format!("{}{} /Int (dataSize) ,\n", block(&data), data.len());
    let styles = art_styles(format!("{}{}", relief_text("Cut", &cut), relief_text("Whole", &whole)).as_bytes());
    assert!(styles["Cut"].effects.is_empty(), "{:?}", styles["Cut"]);
    assert!(styles["Whole"].simple, "{:?}", styles["Whole"]);
    assert_eq!(styles["Whole"].effects[0].params["detail"], json!(8.0));
}

#[test]
fn a_settings_block_without_its_data_key_leaves_the_next_style_alone() {
    // GUARDS: the tokens after the block's `;` were taken as its `(data)` key, the closing of its
    // dictionary or the next style's `/KnownStyle` among them, and the next style was lost.
    let data = descriptor(&relief_fields(8, 1, b"LDBt"));
    let whole = format!("{}{} /Int (dataSize) ,\n", block(&data), data.len());
    let keyless = block(&data).replace("(data) ,\n", "");
    let next = relief_text("Whole", &whole);
    // A style cut short right after its block's `;`, the next style's `/KnownStyle` following.
    let short = relief_text("Cut", &keyless);
    let short = short.get(..short.find("~>\n;").unwrap_or_default() + 4).unwrap_or_default();
    for text in [
        format!("{short}\n{next}"),
        format!("{}{next}", relief_text("Cut", &keyless)),
        format!("{}{next}", relief_text("Cut", &format!("{keyless}{} /Int (dataSize) ,\n", data.len()))),
    ] {
        let styles = art_styles(text.as_bytes());
        assert!(styles.get("Whole").is_some_and(|s| s.simple), "{styles:?}");
        assert_eq!(styles["Whole"].effects[0].params["detail"], json!(8.0));
        assert!(!styles.get("Cut").is_some_and(|s| s.simple), "{styles:?}");
    }
}

/// [`relief_style`] with the settings block of `data` and a `dataSize` of its length.
fn relief_with(data: &[u8]) -> ArtStyle {
    relief_style(&format!("{}300 /Int (PrevDres) ,\n{} /Int (dataSize) ,\n1 /Bool (go) ,\n", block(data), data.len()))
}

#[test]
fn bas_relief_reads_its_settings_block() {
    // GUARDS: the effect's defaults stood in for the settings, and an object other than type with it
    // came in as its drawn look.
    for (code, light) in [
        (b"LDBt", "bottom"),
        (b"LDBL", "bottomLeft"),
        (b"LDLf", "left"),
        (b"LDTL", "topLeft"),
        (b"LDTp", "top"),
        (b"LDTR", "topRight"),
        (b"LDRg", "right"),
        (b"LDBR", "bottomRight"),
    ] {
        let st = relief_with(&descriptor(&relief_fields(8, 1, code)));
        assert!(st.plain && st.simple, "{st:?}");
        let [e] = st.effects.as_slice() else { panic!("{st:?}") };
        assert_eq!((e.id.as_str(), &e.params), ("sketch.basRelief", &json!({"detail": 8.0, "smoothness": 1.0, "lightDirection": light})));
    }
    // Without the filter-gallery code, and with the fields in another order.
    let [_, detail, smoothness, light] = <[Vec<u8>; 4]>::try_from(relief_fields(15, 15, b"LDTp")).unwrap();
    let st = relief_with(&descriptor(&[light, smoothness, detail]));
    assert!(st.simple, "{st:?}");
    assert_eq!(st.effects[0].params, json!({"detail": 15.0, "smoothness": 15.0, "lightDirection": "top"}));
}

#[test]
fn bas_relief_without_a_settings_block_keeps_the_effects_defaults_on_type_only() {
    let st = relief_style("300 /Int (PrevDres) ,\n");
    assert!(st.plain && !st.simple, "{st:?}");
    assert_eq!(st.effects[0].params, json!({"detail": 13.0, "smoothness": 3.0, "lightDirection": "bottom"}));
}

#[test]
fn bas_relief_with_settings_not_read_here_keeps_the_drawn_look() {
    let good = || relief_fields(8, 1, b"LDBt");
    let with = |i: usize, field: Vec<u8>| {
        let mut f = good();
        f[i] = field;
        descriptor(&f)
    };
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("detail 0", with(1, long_field(b"Dtl ", 0))),
        ("detail 16", with(1, long_field(b"Dtl ", 16))),
        ("smoothness -1", with(2, long_field(b"Smth", -1))),
        ("an unknown direction", with(3, enum_field(b"LghD", b"LghD", b"LDXx"))),
        ("a direction of another type", with(3, enum_field(b"LghD", b"Dirc", b"LDBt"))),
        ("a detail that isn't a whole number", with(1, [&b"Dtl "[..], &[0; 4], b"doub", &8.0f64.to_be_bytes()].concat())),
        ("another effect's code", with(0, enum_field(b"GEfk", b"GEft", b"Crst"))),
        ("an unknown key", [descriptor(&good()), long_field(b"Xtra", 1)].concat()),
        ("a key twice", [descriptor(&good()), long_field(b"Dtl ", 8)].concat()),
        ("a missing key", descriptor(&good()[..3])),
        ("a byte after the last field", [descriptor(&good()), vec![0]].concat()),
        ("a cut field", descriptor(&good()).split_last().unwrap().1.to_vec()),
        ("version 2", [vec![0, 0, 0, 2], good().concat()].concat()),
    ];
    for (what, data) in cases {
        let st = relief_with(&data);
        assert!(!st.plain && !st.simple && st.effects.is_empty(), "{what}: {st:?}");
    }
    let data = descriptor(&good());
    let encoded = block(&data);
    for (what, body) in [
        ("a wrong dataSize", format!("{encoded}{} /Int (dataSize) ,\n", data.len() + 1)),
        ("no dataSize", encoded.clone()),
        ("a dataSize of another kind", format!("{encoded}{} /Real (dataSize) ,\n", data.len())),
        ("no ~>", format!("{}{} /Int (dataSize) ,\n", encoded.replace("~>", ""), data.len())),
        ("a digit past u", format!("{}{} /Int (dataSize) ,\n", encoded.replacen("%", "%v", 2), data.len())),
        ("a line without %", format!("{}{} /Int (dataSize) ,\n", encoded.replacen("\n%", "\n", 1), data.len())),
        ("no (data) key", format!("{}{} /Int (dataSize) ,\n", encoded.replace("(data)", "(other)"), data.len())),
        ("two blocks", format!("{encoded}{encoded}{} /Int (dataSize) ,\n", data.len())),
    ] {
        let st = relief_style(&body);
        assert!(!st.plain && st.effects.is_empty(), "{what}: {st:?}");
    }
}

#[test]
fn settings_blocks_are_bounded() {
    // More than the decoded limit, though its text is short (`z` is four zero bytes).
    let zeros = format!("/Binary : /ASCII85Decode ,\n%{}~>\n; (data) ,\n4100 /Int (dataSize) ,\n", "z".repeat(1025));
    assert!(relief_style(&zeros).effects.is_empty());
    // An end further than the encoded limit.
    let far = format!("/Binary : /ASCII85Decode ,\n{}%~>\n; (data) ,\n0 /Int (dataSize) ,\n", "%!!!!!\n".repeat(1000));
    assert!(relief_style(&far).effects.is_empty());
    // Objects nest two deep at most, and a descriptor holds 32 fields at most.
    let object = |inner: Vec<u8>| [&b"Objc"[..], &0x8000_0000u32.to_be_bytes(), b"Clss", &(inner.len() as u32).to_be_bytes(), &inner].concat();
    let two = descriptor(&[object(descriptor(&[object(descriptor(&[long_field(b"Valu", 1)]))]))]);
    assert!(adapter::decode(&two).is_some());
    let three = descriptor(&[object(descriptor(&[object(descriptor(&[object(descriptor(&[]))]))]))]);
    assert!(adapter::decode(&three).is_none());
    assert!(adapter::decode(&descriptor(&vec![long_field(b"Valu", 1); 32])).is_some());
    assert!(adapter::decode(&descriptor(&vec![long_field(b"Valu", 1); 33])).is_none());
    let long_object = [&b"Objc"[..], &0x8000_0000u32.to_be_bytes(), b"Clss", &u32::MAX.to_be_bytes()].concat();
    assert!(adapter::decode(&descriptor(&[long_object])).is_none());
    let nan = [&b"Valu"[..], &[0; 4], b"doub", &f64::NAN.to_be_bytes()].concat();
    assert!(adapter::decode(&descriptor(&[nan])).is_none());
    let flag = |b: u8| [&b"Valu"[..], &[0; 4], b"bool", &[b]].concat();
    assert!(adapter::decode(&descriptor(&[flag(1)])).is_some());
    assert!(adapter::decode(&descriptor(&[flag(2)])).is_none());
}

/// A Convert to Shape filter whose dictionary holds `keys`.
fn shape(keys: &str) -> String {
    basic("Adobe Shape Effects", &format!("(Shape) /UnicodeString (DisplayString) ,\n{keys}"))
}

/// The style `Boxed`: a fill and a stroke, and `effects` on the whole object after them.
fn shape_style(effects: &[String]) -> ArtStyle {
    let stack = compound(
        "Stack Style Filter",
        &[
            basic("Stroke Style Filter", "/StrokeStyle : 0 R\n0 0 0 1 0 0 0 XA\n0 J 0 j 2 w 10 M []0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n"),
            fill("0 0 0 0 1 1 1 Xa"),
        ],
    );
    let mut kids = vec![stack];
    kids.extend_from_slice(effects);
    let data = format!("/KnownStyle :\n(Boxed) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", &kids));
    art_styles(data.as_bytes()).remove("Boxed").unwrap_or_default()
}

/// Every setting of a Relative or Absolute size, with a corner radius.
const SIZES: &str = "150 /Real (AbsWidth) ,\n40 /Real (AbsHeight) ,\n20 /Real (RelWidth) ,\n6 /Real (RelHeight) ,\n15 /Real (CornerRadius) ,\n";

#[test]
fn convert_to_shape_comes_in_live_with_its_settings() {
    // GUARDS: `Adobe Shape Effects` wasn't read, so an object with it kept its drawn look.
    for (keys, id, want) in [
        (
            format!("0 /Int (Shape) ,\n0 /Real (Absolute) ,\n{SIZES}"),
            "convertToShape.rectangle",
            json!({"relative": true, "extraW": 40.0, "extraH": 12.0, "width": 150.0, "height": 40.0}),
        ),
        (
            format!("1 /Int (Shape) ,\n0 /Real (Absolute) ,\n{SIZES}"),
            "convertToShape.roundedRectangle",
            json!({"relative": true, "extraW": 40.0, "extraH": 12.0, "width": 150.0, "height": 40.0, "radius": 15.0}),
        ),
        (
            format!("2 /Int (Shape) ,\n1 /Real (Absolute) ,\n{SIZES}"),
            "convertToShape.ellipse",
            json!({"relative": false, "extraW": 40.0, "extraH": 12.0, "width": 150.0, "height": 40.0}),
        ),
        (
            format!("0 /Int (Shape) ,\n1 /Real (Absolute) ,\n{SIZES}"),
            "convertToShape.rectangle",
            json!({"relative": false, "extraW": 40.0, "extraH": 12.0, "width": 150.0, "height": 40.0}),
        ),
        // A relative size alone, and one that shrinks the shape: each is added to every side.
        (
            "0 /Int (Shape) ,\n0 /Real (Absolute) ,\n20 /Real (RelWidth) ,\n6 /Real (RelHeight) ,\n".to_string(),
            "convertToShape.rectangle",
            json!({"relative": true, "extraW": 40.0, "extraH": 12.0, "width": 36.0, "height": 36.0}),
        ),
        (
            "0 /Int (Shape) ,\n0 /Real (Absolute) ,\n-10 /Real (RelWidth) ,\n-4 /Real (RelHeight) ,\n".to_string(),
            "convertToShape.rectangle",
            json!({"relative": true, "extraW": -20.0, "extraH": -8.0, "width": 36.0, "height": 36.0}),
        ),
        // Missing sizes: 18 pt a side, 36 pt, and a 9 pt radius.
        (
            "0 /Int (Shape) ,\n0 /Real (Absolute) ,\n20 /Real (RelWidth) ,\n".to_string(),
            "convertToShape.rectangle",
            json!({"relative": true, "extraW": 40.0, "extraH": 36.0, "width": 36.0, "height": 36.0}),
        ),
        (
            "1 /Int (Shape) ,\n1 /Real (Absolute) ,\n".to_string(),
            "convertToShape.roundedRectangle",
            json!({"relative": false, "extraW": 36.0, "extraH": 36.0, "width": 36.0, "height": 36.0, "radius": 9.0}),
        ),
    ] {
        let st = shape_style(&[shape(&keys)]);
        assert!(st.plain && st.simple, "{keys}: {st:?}");
        let [e] = st.effects.as_slice() else { panic!("{keys}: {:?}", st.effects) };
        assert_eq!((e.id.as_str(), &e.params, e.visible), (id, &want, true), "{keys}");
        assert_eq!(st.items.len(), 2, "{keys}");
    }
}

#[test]
fn convert_to_shape_keeps_its_place_among_effects_and_its_visibility() {
    let offset = basic("Adobe Offset Path", "2 /Int (jntp) ,\n4 /Real (mlim) ,\n4 /Real (ofst) ,\n");
    let st = shape_style(&[shape(&format!("0 /Int (Shape) ,\n0 /Real (Absolute) ,\n{SIZES}")), offset.clone()]);
    assert!(st.plain, "{st:?}");
    let ids: Vec<_> = st.effects.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["convertToShape.rectangle", "path.offsetPath"]);
    // Offset Path is read on any object too.
    assert!(st.simple);
    // A hidden one stays, hidden, with its settings.
    let hidden = shape(&format!("1 /Int (Shape) ,\n0 /Real (Absolute) ,\n{SIZES}")).replacen("1 /Visible", "0 /Visible", 1);
    let st = shape_style(&[hidden]);
    assert!(st.plain && st.simple, "{st:?}");
    let [e] = st.effects.as_slice() else { panic!("{:?}", st.effects) };
    assert_eq!(
        (e.id.as_str(), e.visible, &e.params["radius"], &e.params["extraW"]),
        ("convertToShape.roundedRectangle", false, &json!(15.0), &json!(40.0))
    );
}

#[test]
fn convert_to_shape_settings_that_arent_read_keep_the_drawn_look() {
    let valid = format!("0 /Int (Shape) ,\n0 /Real (Absolute) ,\n{SIZES}");
    assert!(shape_style(&[shape(&valid)]).plain);
    for keys in [
        // Another shape, a shape that isn't a whole number or an /Int, and a missing one.
        valid.replace("0 /Int (Shape)", "3 /Int (Shape)"),
        valid.replace("0 /Int (Shape)", "0.5 /Int (Shape)"),
        valid.replace("0 /Int (Shape)", "0 /Real (Shape)"),
        valid.replace("0 /Int (Shape) ,\n", ""),
        // A mode other than 0 and 1, or a missing one.
        valid.replace("0 /Real (Absolute)", "2 /Real (Absolute)"),
        valid.replace("0 /Real (Absolute) ,\n", ""),
        valid.replace("0 /Real (Absolute)", "0 /Int (Absolute)"),
        // Sizes that aren't finite numbers, negative absolute sizes and radii, and huge ones.
        valid.replace("20 /Real (RelWidth)", "NaN /Real (RelWidth)"),
        valid.replace("6 /Real (RelHeight)", "1e999 /Real (RelHeight)"),
        valid.replace("6 /Real (RelHeight)", "(x) /Real (RelHeight)"),
        valid.replace("150 /Real (AbsWidth)", "-150 /Real (AbsWidth)"),
        valid.replace("15 /Real (CornerRadius)", "-1 /Real (CornerRadius)"),
        valid.replace("20 /Real (RelWidth)", "1e6 /Real (RelWidth)"),
        valid.replace("40 /Real (AbsHeight)", "40 /Int (AbsHeight)"),
        // A key that isn't read.
        format!("{valid}1 /Real (Future) ,\n"),
        format!("{valid}(x) /String (Future) ,\n"),
        // A relative Ellipse.
        valid.replace("0 /Int (Shape)", "2 /Int (Shape)"),
    ] {
        let st = shape_style(&[shape(&keys)]);
        assert!(!st.plain, "{keys}: {st:?}");
    }
    // On one fill: the drawn look, for type too.
    let item = compound("Chain Style Filter", &[fill("0 0 0 1 0 0 0 Xa"), shape(&valid)]);
    let data =
        format!("/KnownStyle :\n(Odd) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", &[compound("Stack Style Filter", &[item])]));
    assert!(!art_styles(data.as_bytes())["Odd"].plain);
}

#[test]
fn warp_numbers_are_the_dialogs_order() {
    for n in 1..=15 {
        let style = warp_style(n).unwrap();
        assert_eq!(warp_number(style), Some(n), "{style}");
    }
    assert_eq!((warp_style(0), warp_style(16), warp_number("arcs"), warp_number("")), (None, None, None, None));
}

/// A stroke filter's gradient instance on the stroke (`1 Bb`) is its paint, naming its swatch at its
/// angle; the stroke's last paint counts. Type, graphic styles and a path's stack are read with one:
/// the style is plain and stacked, and no simple one.
#[test]
fn a_stroke_filter_paints_with_its_gradient() {
    let ramp = "1 Bb\n2 (Ramp) 0 0 30 1 1 0 0 1 0 0 1 Bg\n0 BB";
    let dots = "(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] P";
    let color = "0 0 0 0 1 0 0 XA";
    let read = |paint: &str, under: &[String]| {
        let kids = [&[stroke(paint)][..], under].concat();
        let root = compound("Chain Style Filter", &[compound("Stack Style Filter", &kids)]);
        art_styles(format!("/KnownStyle :\n(S) /Name ,\n/ActiveStyle :\n{root}").as_bytes()).remove("S").unwrap()
    };
    let under = [fill("0 0 0 0 1 0 0 Xa"), fill("0 0 0 0 0 1 0 Xa")];
    for (paint, under) in [(ramp.to_string(), &under[..0]), (format!("{color}\n{ramp}"), &under[..1]), (format!("{dots}\n{ramp}"), &under[..])] {
        let st = read(&paint, under);
        let Some(StyleItem::Stroke { paint: Paint::Gradient(g), pattern: None, width, .. }) = st.items.last() else { panic!("{paint}: {st:?}") };
        assert_eq!((g.swatch.as_deref(), g.angle, g.geom, *width), (Some("Ramp"), 30.0, None, 2.0), "{paint}");
        assert_eq!(st.items.len(), 1 + under.len(), "{paint}");
        assert!(st.plain && !st.simple && st.stacked, "{paint}: {st:?}");
    }
    let unnamed = "1 Bb\n2 0 0 30 1 1 0 0 1 0 0 1 Bg\n0 BB";
    let no_angle = "1 Bb\n2 (Ramp) 0 0 Bg\n0 BB";
    // A color or a pattern after the gradient, one without a name or an angle included, is the paint.
    for gradient in [ramp, unnamed, no_angle] {
        let solid = read(&format!("{gradient}\n{color}"), &[]);
        let [StyleItem::Stroke { paint: Paint::Solid { color: got, .. }, pattern: None, width, .. }] = solid.items.as_slice() else {
            panic!("{gradient}: {solid:?}")
        };
        assert_eq!((*got, *width, solid.plain), (vectorcraft_color::Color::rgb(1.0, 0.0, 0.0), 2.0, true), "{gradient}");
        let patterned = read(&format!("{gradient}\n{dots}"), &[]);
        let [StyleItem::Stroke { paint: Paint::Pattern { pattern, .. }, pattern: Some(_), width, .. }] = patterned.items.as_slice() else {
            panic!("{gradient}: {patterned:?}")
        };
        assert_eq!((pattern.as_str(), *width, patterned.plain), ("Dots", 2.0, true), "{gradient}");
    }
    // Without a paint after it, a gradient without a name or an angle isn't read. Neither is a stroke filter
    // that has a gradient on its fill, or one whose last color isn't read, whatever paints come before it.
    let on_fill = format!("Bb\n{}\n{color}", ramp.trim_start_matches("1 Bb\n"));
    let unread = [unnamed.to_string(), no_angle.to_string(), on_fill, format!("{ramp}\nXA"), format!("{ramp}\n{color}\nXA"), format!("{dots}\nXA")];
    for paint in unread {
        let st = read(&paint, &[]);
        assert!(!st.plain, "{paint}: {st:?}");
    }
}

/// The layout of a stroke's gradient is a number of the stroke's dictionary, which counts for a gradient
/// alone. Under an effect that reshapes the object, a path isn't read with the stroke.
#[test]
fn a_stroke_filter_says_how_its_gradient_is_laid_out() {
    let ramp = "1 Bb\n2 (Ramp) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB";
    let laid = |paint: &str, entry: &str| {
        let dictionary = format!("(StrokeStyle) ,\n/Dictionary : /NotRecorded ,\n{entry}; (kAIBeautifulStrokesParamsDictKey) ,\n");
        stroke(paint).replace("(StrokeStyle) ,\n", &dictionary)
    };
    let read = |stroke: String, effects: &[String]| chain_style(&[effects.concat(), compound("Stack Style Filter", &[stroke])]);
    let modes =
        [("", StrokeGradientMode::Within), ("0", StrokeGradientMode::Within), ("1", StrokeGradientMode::Along), ("2", StrokeGradientMode::Across)];
    for (value, mode) in modes {
        let entry = if value.is_empty() { String::new() } else { format!("{value} /Int (BSGradStrokeType) ,\n") };
        let st = read(laid(ramp, &entry), &[]);
        let [StyleItem::Stroke { gradient_mode, .. }] = st.items.as_slice() else { panic!("{value}: {st:?}") };
        assert_eq!((*gradient_mode, st.plain, st.stacked), (mode, true, true), "{value}");
    }
    // Beside a fill with the gradient, the look has places for the fill and for one within the stroke alone.
    for (value, places) in [(0, 2), (1, 1), (2, 1)] {
        let rows = [laid(ramp, &format!("{value} /Int (BSGradStrokeType) ,\n")), fill("Bb\n2 (Ramp) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB")];
        let st = read(rows.concat(), &[]);
        let placed: Vec<&str> = st.items.iter().filter_map(StyleItem::placed_gradient).collect();
        assert_eq!((st.items.len(), placed, st.unplaced_gradient_stroke()), (2, vec!["Ramp"; places], false), "{value}: {st:?}");
    }
    let array = "/Array :\n1 /Int ,\n; (BSGradStrokeType) ,\n";
    for entry in ["3 /Int (BSGradStrokeType) ,\n", "-1 /Int (BSGradStrokeType) ,\n", "1 /Real (BSGradStrokeType) ,\n", array] {
        assert!(!read(laid(ramp, entry), &[]).plain, "{entry}");
        let solid = read(laid("0 0 0 0 1 0 0 XA", entry), &[]);
        let [StyleItem::Stroke { gradient_mode: StrokeGradientMode::Within, .. }] = solid.items.as_slice() else { panic!("{entry}: {solid:?}") };
        assert!(solid.plain, "{entry}: {solid:?}");
    }
    let round = basic("Adobe Round Corners", "5 /Real (radius) ,\n"); // brand-ok: the filter's name in the files
    for (effect, stacked) in [(round.replacen("1 /Visible", "0 /Visible", 1), true), (round, false)] {
        let st = read(laid(ramp, "1 /Int (BSGradStrokeType) ,\n"), &[effect]);
        assert_eq!((st.plain, st.stacked, st.effects.len()), (true, stacked, 1), "{st:?}");
    }
}

/// Several gradient fills of a style as a writer checks them: the object's own gradients, bottom
/// first, among its other fills, when each has a name of its own; nothing when two share a name,
/// when one has no name or when the object has fewer. Type is read with two of one name.
#[test]
fn a_style_of_several_gradients_is_read_as_a_writer_checks_it() {
    let read_on = |rows: &[&str], own: &[&Paint], on_type: bool| {
        let rows: Vec<String> = rows.iter().map(|r| fill(r)).collect();
        let data = format!(
            "/KnownStyle :\n(Odd) /Name ,\n/ActiveStyle :\n{}",
            compound("Chain Style Filter", &[compound("Stack Style Filter", &rows), blend(0, 1.0)])
        );
        crate::import::parse_art_style(data.as_bytes(), "Odd", DEFAULT_PPI).and_then(|st| crate::import::read_parsed_style(&st, own, on_type, None))
    };
    let read = |rows: &[&str], own: &[&Paint]| read_on(rows, own, false);
    let (g, h) = ("Bb\n1 (G) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB", "Bb\n1 (H) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB");
    let (white, black) = (Paint::solid(vectorcraft_color::Color::WHITE), Paint::solid(vectorcraft_color::Color::BLACK));
    // The rows of a style are written top first.
    let got = read(&[h, "0 1 1 0 k", g], &[&white, &black]).expect("two names");
    assert!(got.stacked && !got.simple);
    assert_eq!(got.appearance.items.len(), 3);
    assert_eq!((got.appearance.items[0].paint(), got.appearance.items[2].paint()), (&white, &black));
    assert!(read(&[g, h, g], &[&white, &black, &white]).is_none());
    assert!(read(&[g, g], &[&white, &black]).is_none());
    assert!(read(&[g, h], &[&white]).is_none());
    assert!(read(&[g, h], &[]).is_none());
    assert!(read(&[g, "Bb\n1 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB"], &[&white, &black]).is_none());
    let on_type = read_on(&[g, g], &[&white, &black], true).expect("one name on type");
    assert_eq!(on_type.appearance.items.iter().map(AppearanceItem::paint).collect::<Vec<_>>(), [&white, &black]);
    assert!(read_on(&[g, g], &[&white], true).is_none());
}

/// A style as a writer checks it: the reader's appearance, with its gradients as the object's own,
/// and nothing for styles it doesn't read.
#[test]
fn a_style_is_read_as_a_writer_checks_it() {
    let parse = |data: &str, name: &str| crate::import::parse_art_style(data.as_bytes(), name, DEFAULT_PPI);
    let read = |data: &str, own: &[&Paint]| parse(data, "Odd").and_then(|st| crate::import::read_parsed_style(&st, own, true, None));
    let style = |kids: &[String]| format!("/KnownStyle :\n(Odd) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", kids));
    let gradient = fill("Bb\n1 (G) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB");
    let stack = compound("Stack Style Filter", std::slice::from_ref(&gradient));
    let data = style(&[stack, blend(1, 0.5)]);
    let own = Paint::solid(vectorcraft_color::Color::WHITE);
    let got = read(&data, &[&own]).unwrap();
    assert_eq!(got.appearance.items.len(), 1);
    assert_eq!(got.appearance.items[0].paint(), &own);
    assert!(got.simple && !got.pathfinder);
    // As a graphic style: the file's gradient of the name, and the style's transparency; nothing when
    // the file has no such gradient.
    let panel = |known: &str| {
        let gradient = |name: &str| (name == known).then(vectorcraft_color::Gradient::default);
        crate::import::read_panel_style(&parse(&data, "Odd").unwrap(), gradient, &HashMap::new(), craft_geom::Affine::IDENTITY)
    };
    let (appearance, transparency) = panel("G").unwrap();
    assert!(matches!(appearance.items[0].paint(), Paint::Gradient(g) if g.geom.is_none()));
    assert_eq!(transparency.map(|t| (t.0, t.1)), Some((0.5, BlendMode::Multiply)));
    assert!(panel("Other").is_none());
    // One parse read on two objects: each takes its own gradient, and the parse is left as it was.
    let parsed = parse(&data, "Odd").unwrap();
    let black = Paint::solid(vectorcraft_color::Color::BLACK);
    let first = crate::import::read_parsed_style(&parsed, &[&own], false, None).unwrap();
    let second = crate::import::read_parsed_style(&parsed, &[&black], false, None).unwrap();
    assert_eq!((first.appearance.items[0].paint(), second.appearance.items[0].paint()), (&own, &black));
    assert_eq!(parsed.style, parse(&data, "Odd").unwrap().style);
    // A gradient that isn't the object's own, a pattern, another name, more or fewer gradients than
    // the object has: nothing.
    assert!(read(&data, &[]).is_none());
    assert!(read(&data, &[&own, &black]).is_none());
    let pattern = style(&[compound("Stack Style Filter", &[fill("(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p")])]);
    assert!(read(&pattern, &[]).is_none());
    // With the tiles of the file's patterns, a pattern among them comes in where the style places it.
    let with_tiles = |name: &str| {
        let tiles = std::collections::HashMap::from([(name.to_owned(), craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0))]);
        crate::import::read_parsed_style(&parse(&pattern, "Odd").unwrap(), &[], true, Some((&tiles, craft_geom::Affine::FLIP_Y)))
    };
    let placed = Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::translate((0.0, -10.0)) };
    assert_eq!(with_tiles("Dots").unwrap().appearance.items[0].paint(), &placed);
    assert!(with_tiles("Checks").is_none());
    assert!(parse(&data, "Even").is_none());
    // Two gradient fills under a gradient stroke, the top one first: each takes the object's own,
    // bottom first.
    let line = stroke("1 Bb\n1 (G) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB");
    let several = style(&[compound("Stack Style Filter", &[line, gradient.clone(), gradient])]);
    assert!(read(&several, &[&own]).is_none());
    let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
    let got = read(&several, &[&own, &black, &red]).unwrap();
    let [AppearanceItem::Fill(bottom), AppearanceItem::Fill(top), AppearanceItem::Stroke(line)] = got.appearance.items.as_slice() else {
        panic!("{:?}", got.appearance.items)
    };
    assert_eq!((&bottom.paint, &top.paint, &line.paint, line.width), (&own, &black, &red, 2.0));
    // Damaged text: every cut of the style, and stray bytes, without a panic.
    for cut in 0..data.len() {
        let _ = read(data.get(..cut).unwrap_or_default(), &[&own]);
    }
    for cut in 0..several.len() {
        let _ = read(several.get(..cut).unwrap_or_default(), &[&own, &black, &red]);
    }
    for junk in ["(", ")", ";", "/KnownStyle :\n(Odd) /Name ,\n;;;;", "/KnownStyle :\n(Odd) /Name ,\n/Array : 1 /Real , ; (x) ,"] {
        let _ = read(junk, &[&own]);
    }
}

#[test]
fn art_styles_read_registration_and_named_colors() {
    let reg_0 = fill("1 1 1 1 ([Registration]) 1 Xs");
    let reg_100 = fill("1 1 1 1 ([Registration]) 0 Xs");
    let reg_name = fill("1 1 1 1 /All 1 Xs");
    let named_spot = fill("0 0.5 1 0 (Shemen) 0 0 Xx");
    let stroke_reg = basic(
        "Stroke Style Filter",
        "/StrokeStyle : 0 R\n1 1 1 1 ([Registration]) 1 XS\n0 1 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n",
    );
    let data = format!(
        "/KnownStyle :\n(Reg0) /Name ,\n/ActiveStyle :\n{}\n\
         /KnownStyle :\n(Reg100) /Name ,\n/ActiveStyle :\n{}\n\
         /KnownStyle :\n(RegName) /Name ,\n/ActiveStyle :\n{}\n\
         /KnownStyle :\n(Shemen) /Name ,\n/ActiveStyle :\n{}\n\
         /KnownStyle :\n(StrokeReg) /Name ,\n/ActiveStyle :\n{}\n",
        compound("Chain Style Filter", &[compound("Stack Style Filter", &[reg_0])]),
        compound("Chain Style Filter", &[compound("Stack Style Filter", &[reg_100])]),
        compound("Chain Style Filter", &[compound("Stack Style Filter", &[reg_name])]),
        compound("Chain Style Filter", &[compound("Stack Style Filter", &[named_spot])]),
        compound("Chain Style Filter", &[compound("Stack Style Filter", &[stroke_reg])]),
    );
    let styles = art_styles(data.as_bytes());
    let st0 = &styles["Reg0"];
    assert!(st0.plain);
    let [StyleItem::Fill(Paint::Solid { swatch, tint, color })] = st0.items.as_slice() else { panic!("{st0:?}") };
    assert_eq!((swatch.as_deref(), *tint, *color), (Some(vectorcraft_color::swatch::REGISTRATION), 0.0, Color::cmyk(1.0, 1.0, 1.0, 1.0).tinted(0.0)));

    let st100 = &styles["Reg100"];
    assert!(st100.plain);
    let [StyleItem::Fill(Paint::Solid { swatch, tint, color })] = st100.items.as_slice() else { panic!("{st100:?}") };
    assert_eq!((swatch.as_deref(), *tint, *color), (Some(vectorcraft_color::swatch::REGISTRATION), 1.0, Color::cmyk(1.0, 1.0, 1.0, 1.0)));

    let st_name = &styles["RegName"];
    assert!(st_name.plain);
    let [StyleItem::Fill(Paint::Solid { swatch, tint, .. })] = st_name.items.as_slice() else { panic!("{st_name:?}") };
    assert_eq!((swatch.as_deref(), *tint), (Some(vectorcraft_color::swatch::REGISTRATION), 0.0));

    let st_spot = &styles["Shemen"];
    assert!(st_spot.plain);
    let [StyleItem::Fill(Paint::Solid { swatch, tint, color })] = st_spot.items.as_slice() else { panic!("{st_spot:?}") };
    assert_eq!((swatch.as_deref(), *tint, *color), (Some("Shemen"), 1.0, Color::cmyk(0.0, 0.5, 1.0, 0.0)));

    let st_stroke = &styles["StrokeReg"];
    assert!(st_stroke.plain);
    let [StyleItem::Stroke { paint: Paint::Solid { swatch, tint, .. }, .. }] = st_stroke.items.as_slice() else { panic!("{st_stroke:?}") };
    assert_eq!((swatch.as_deref(), *tint), (Some(vectorcraft_color::swatch::REGISTRATION), 0.0));
}

/// Only a style that is one paint holds a pattern for type: the same pattern paint in a style that
/// also has filters gives none, whichever comes first.
#[test]
fn only_a_style_of_one_pattern_paint_holds_a_pattern_for_type() {
    let simple = "/SimpleStyle :\n0 O\n(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n0 1 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d\n0 XR\n0 1 Xd\n/Paint ;\n";
    let active = "/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
        /BasicFilter :\n(Fill Style Filter) 0 0 /Filter ,\n1 /Visible ,\n1 /FillOrStroke ,\n/Dictionary : /NotRecorded ,\n\
        /FillStyle : 0 O\n1 0 0 0 k\n/Def ;\n (FillStyle) ,\n; /Dict ;\n /Part ,\n;\n";
    let styles = |body: &str| art_styles(format!("/KnownStyle :\n(S) /Name ,\n{body} /Def ;\n").as_bytes());
    assert!(styles(simple).get("S").is_some_and(|s| s.simple_pattern.is_some()));
    for body in [format!("{simple}{active}"), format!("{active}{simple}")] {
        assert!(styles(&body).get("S").is_none_or(|s| s.simple_pattern.is_none()), "{body}");
    }
}

/// A style that is one paint holds a swatch colour for type when its paint is a fill colour with a
/// swatch: the paint at its tint and the named colour that makes the swatch. A process colour,
/// another paint after the colour, a stroke's colour before it, a fill that is off, or filters
/// beside it give none.
#[test]
fn only_a_style_of_one_swatch_colour_holds_it_for_type() {
    let painted = |paint: &str, xd: &str| format!("/SimpleStyle :\n0 O\n{paint}\n0 1 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d\n0 XR\n{xd}/Paint ;\n");
    let simple = |paint: &str| painted(paint, "0 1 Xd\n");
    let active = "/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
        /BasicFilter :\n(Fill Style Filter) 0 0 /Filter ,\n1 /Visible ,\n1 /FillOrStroke ,\n/Dictionary : /NotRecorded ,\n\
        /FillStyle : 0 O\n1 0 0 0 k\n/Def ;\n (FillStyle) ,\n; /Dict ;\n /Part ,\n;\n";
    let color = |body: &str| {
        let styles = art_styles(format!("/KnownStyle :\n(S) /Name ,\n{body} /Def ;\n").as_bytes());
        styles.get("S").and_then(|s| s.simple_color.clone())
    };
    let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
    let ink = "0 1 1 0 (Red Ink) 0.25 x";
    let linked = Paint::Solid { color: red.tinted(0.75), swatch: Some("Red Ink".into()), tint: 0.75 };
    let named = |spot: bool| paint::Named { name: "Red Ink".into(), color: red, rgb: None, tint: 0.75, spot };
    assert_eq!(color(&simple(ink)), Some((linked.clone(), Some(named(true)))));
    // A global process colour is no ink of its own.
    assert_eq!(color(&simple("0 1 1 0 (Red Ink) 0.25 0 Xk")), Some((linked, Some(named(false)))));
    // Registration has the built-in swatch.
    let registration = color(&simple("1 1 1 1 ([Registration]) 0 Xs"));
    assert!(matches!(&registration, Some((p, None)) if p.is_registration()), "{registration:?}");
    let dots = "(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p";
    for body in [
        simple("0 1 1 0 k"),
        simple(&format!("{ink}\n{dots}")),
        simple(&format!("{ink}\n0 0 0 1 K")),
        simple(&format!("{ink}\n0 1 1 0 k")),
        // The order of the paints doesn't matter: a stroke's colour before the fill's.
        simple(&format!("0 0 0 1 K\n{ink}")),
        simple(&format!("(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] P\n{ink}")),
        // The fill is off, both are off, the stroke is on too, or nothing says which is on.
        painted(ink, "1 0 Xd\n"),
        painted(ink, "0 0 Xd\n"),
        painted(ink, "1 1 Xd\n"),
        painted(ink, ""),
        format!("{}{active}", simple(ink)),
        format!("{active}{}", simple(ink)),
    ] {
        assert_eq!(color(&body), None, "{body}");
    }
    // The last fill colour is the style's.
    assert!(color(&simple(&format!("{dots}\n{ink}"))).is_some());
}

/// A style that is one paint holds a gradient for type when its paint is a fill's gradient instance
/// that names its gradient and has a matrix of its own. A stroke's instance, one without a matrix or
/// a name, a paint after it, a stroke's colour before it, a fill that is off, or filters beside it
/// give none.
#[test]
fn only_a_style_of_one_gradient_paint_holds_a_gradient_for_type() {
    let painted = |paint: &str, xd: &str| format!("/SimpleStyle :\n0 O\n0 1 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d\n0 XR\n{xd}{paint}\n/Paint ;\n");
    let simple = |paint: &str| painted(paint, "0 1 Xd\n");
    let active = "/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
        /BasicFilter :\n(Fill Style Filter) 0 0 /Filter ,\n1 /Visible ,\n1 /FillOrStroke ,\n/Dictionary : /NotRecorded ,\n\
        /FillStyle : 0 O\n1 0 0 0 k\n/Def ;\n (FillStyle) ,\n; /Dict ;\n /Part ,\n;\n";
    let gradient = |body: &str| {
        let styles = art_styles(format!("/KnownStyle :\n(S) /Name ,\n{body} /Def ;\n").as_bytes());
        styles.get("S").and_then(|s| s.simple_gradient.clone())
    };
    let linear = "Bb\n2 (Rainbow) 0 0 0 100 1 0 0 1 0 0 1 Bg\n100 0 0 100 0 0 Xm\n0 BB";
    let radial = "Bb\n0 0 0 0 Bh\n2 (Rainbow) 0 0 0 100 1 0 0 1 0 0 1 Bg\n100 0 0 100 0 0 Bm\n0 BB";
    for paint in [linear, radial] {
        let i = gradient(&simple(paint)).unwrap_or_else(|| panic!("no gradient: {paint}"));
        assert_eq!((i.name.as_deref(), i.stroke, i.has_matrix()), (Some("Rainbow"), false, true), "{paint}");
    }
    let dots = "(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p";
    // A fill's colour or pattern before the gradient is replaced, and an instance with nothing in it
    // replaces nothing.
    assert!(gradient(&simple(&format!("0 0 0 1 k\n{dots}\n{linear}"))).is_some());
    assert!(gradient(&simple(&format!("{linear}\nBb\n0 BB"))).is_some());
    for body in [
        simple(&linear.replacen("Bb", "1 Bb", 1)),
        simple(&linear.replacen("100 0 0 100 0 0 Xm\n", "", 1)),
        simple("Bb\n100 0 0 100 0 0 Xm\n0 BB"),
        simple(&format!("{linear}\n0 0 0 1 k")),
        simple(&format!("{linear}\n{dots}")),
        simple(&format!("{linear}\n0 0 0 1 K")),
        simple(&format!("0 0 0 1 K\n{linear}")),
        // The fill is off, both are off, the stroke is on too, or nothing says which is on.
        painted(linear, "1 0 Xd\n"),
        painted(linear, "0 0 Xd\n"),
        painted(linear, "1 1 Xd\n"),
        painted(linear, ""),
        format!("{}{active}", simple(linear)),
        format!("{active}{}", simple(linear)),
    ] {
        assert_eq!(gradient(&body), None, "{body}");
    }
}

fn simple_style_paint(paint: &str) -> Option<Result<Vec<StyleItem>, ()>> {
    let data = format!("/KnownStyle :\n(S) /Name ,\n/SimpleStyle :\n{paint}/Paint ;\n/Def ;\n");
    art_styles(data.as_bytes()).remove("S").and_then(|s| s.one_paint)
}

/// A style that is one paint reads as the fill and stroke its `Xd` turns on, in the paint's colors
/// and the stroke's style; one that turns on a paint not read here, or has no `Xd`, isn't read.
#[test]
fn a_style_of_one_paint_reads_as_the_fill_and_stroke_its_xd_turns_on() {
    let one = simple_style_paint;
    let stroke = "0 R\n0 1 1 0 K\n1 J 2 j 3 w 4 M [2 1]0 d\n";
    let Some(Ok(items)) = one(&format!("0 O\n0 0 1 0 k\n{stroke}1 1 Xd\n")) else { panic!("{:?}", one(stroke)) };
    let [
        StyleItem::Fill(fill),
        StyleItem::Stroke {
            paint,
            width,
            cap,
            join,
            miter,
            dash,
            profile: None,
            align: StrokeAlign::Center,
            gradient_mode: StrokeGradientMode::Within,
            brush: None,
            arrows: _,
            pattern: None,
        },
    ] = items.as_slice()
    else {
        panic!("{items:?}")
    };
    assert_eq!((fill.color(), paint.color()), (Some(Color::cmyk(0.0, 0.0, 1.0, 0.0)), Some(Color::cmyk(0.0, 1.0, 1.0, 0.0))));
    assert_eq!((*width, *cap, *join, *miter), (3.0, LineCap::Round, LineJoin::Bevel, 4.0));
    assert_eq!(dash.as_ref().map(|d| d.pattern.clone()), Some(vec![2.0, 1.0]));
    // Only what `Xd` turns on; nothing when it turns on neither.
    assert!(matches!(one(&format!("0 0 1 0 k\n{stroke}1 0 Xd\n")), Some(Ok(i)) if matches!(i.as_slice(), [StyleItem::Stroke { .. }])));
    assert_eq!(one(&format!("0 0 1 0 k\n{stroke}0 0 Xd\n")), Some(Ok(vec![])));
    // The last paint of each one counts: a solid color after a pattern or a gradient replaces it.
    let solid_fill = |before: &str| one(&format!("{before}\n0 0 1 0 k\n0 1 Xd\n"));
    for before in ["(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p", "0 Bb\n2 (Sky) 0 0 0 100 1 0 0 1 0 0 Bg\n0 BB"] {
        assert!(matches!(solid_fill(before), Some(Ok(i)) if matches!(i.as_slice(), [StyleItem::Fill(_)])), "{before}");
    }
    let solid_stroke = one("(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] P\n0 1 1 0 K\n1 0 Xd\n");
    assert!(matches!(solid_stroke, Some(Ok(i)) if matches!(i.as_slice(), [StyleItem::Stroke { .. }])));
    // A gradient instance's flag says which one it paints: a stroke gradient leaves a solid fill read.
    let fill_and_stroke_gradient = one("0 0 1 0 k\n1 Bb\n2 (Ramp) 0 0 90 1 1 0 0 1 0 0 1 Bg\n0 BB\n0 1 Xd\n");
    assert!(matches!(fill_and_stroke_gradient, Some(Ok(i)) if matches!(i.as_slice(), [StyleItem::Fill(_)])));
    // A gradient instance's fill is its swatch at its angle; its stroke, after a solid one too, is a
    // gradient naming its swatch at its angle, at the stroke's weight.
    let gradient = "0 Bb\n2 (Sky) 0 0 30 100 1 0 0 1 0 0 Bg\n0 BB";
    let gradient_fill = Some(Ok(vec![StyleItem::Gradient { name: Some("Sky".into()), angle: 30.0 }]));
    assert_eq!(one(&format!("{gradient}\n0 1 Xd\n")), gradient_fill);
    let gradient_stroke = one("0 R\n0 1 1 0 K\n1 Bb\n0 0 0 0 Bh\n2 (Ramp) 0 0 90 1 1 0 0 1 0 0 1 Bg\n0 BB\n2 w\n1 0 Xd\n");
    let Some(Ok(items)) = &gradient_stroke else { panic!("{gradient_stroke:?}") };
    let [StyleItem::Stroke { paint: Paint::Gradient(g), width, .. }] = items.as_slice() else { panic!("{items:?}") };
    assert_eq!((g.swatch.as_deref(), g.angle, g.geom, *width), (Some("Ramp"), 90.0, None, 2.0));
    // A pattern stroke names its swatch, as a stroke filter's does; the stroke's last paint counts.
    let dots = "(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] P";
    let ramp = "1 Bb\n2 (Ramp) 0 0 90 1 1 0 0 1 0 0 1 Bg\n0 BB";
    for (paint, patterned) in [(dots.to_string(), true), (format!("{ramp}\n{dots}"), true), (format!("{dots}\n{ramp}"), false)] {
        let stroke = one(&format!("{paint}\n1 0 Xd\n"));
        let Some(Ok(items)) = &stroke else { panic!("{paint}: {stroke:?}") };
        let [StyleItem::Stroke { paint: p, pattern, .. }] = items.as_slice() else { panic!("{paint}: {items:?}") };
        assert_eq!(pattern.as_ref().map(|(name, ..)| name.as_str()), patterned.then_some("Dots"), "{paint}");
        assert_eq!(matches!(p, Paint::Pattern { .. }), patterned, "{paint}");
    }
    // Reject incomplete or unsupported paint operations.
    for paint in [
        format!("0 0 1 0 k\n{stroke}"),
        "0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n0 1 Xd\n".to_string(),
        "0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] P\n1 0 Xd\n".to_string(),
        "(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0 p\n0 1 Xd\n".to_string(),
        "(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0 P\n1 0 Xd\n".to_string(),
        "2 (Sky) 0 0 0 100 1 0 0 1 0 0 Bg\n0 1 Xd\n".to_string(),
        "0 0 1 0 k\n1 1 Xd\n".to_string(),
    ] {
        assert_eq!(one(&paint), Some(Err(())), "{paint}");
    }
}

#[test]
fn a_simple_style_uses_its_last_named_fill_and_keeps_the_pattern_placement() {
    let gradient = "0 Bb\n2 (Sky) 0 0 30 100 1 0 0 1 0 0 Bg\n0 BB";
    let dots = "(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p";
    for paint in [format!("{dots}\n0 1 Xd\n"), format!("{gradient}\n{dots}\n0 1 Xd\n")] {
        let Some(Ok(items)) = simple_style_paint(&paint) else { panic!("the pattern should be read: {paint}") };
        assert!(
            matches!(items.as_slice(), [StyleItem::Pattern { name, matrix: Some(matrix), .. }]
                if name == "Dots" && *matrix == [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
            "{paint}"
        );
    }
    let gradient_fill = Some(Ok(vec![StyleItem::Gradient { name: Some("Sky".into()), angle: 30.0 }]));
    assert_eq!(simple_style_paint(&format!("{dots}\n{gradient}\n0 1 Xd\n")), gradient_fill);
}

/// A `/SymbolArt` entry cut short (no `; (key)` after it) leaves what follows to be read: here the
/// next style.
#[test]
fn a_symbol_entry_cut_short_leaves_the_next_style_read() {
    let stroke = "/BasicFilter :\n(Stroke Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n\
                  /StrokeStyle : 0 R\n0 0 0 1 0 0 0 XA\n0 J 0 j 1 w 10 M []0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n";
    let text = format!(
        "/KnownStyle :\n(Cut) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n{stroke}/GObjRef : (W) /SymbolArt\n\
         /KnownStyle :\n(Next) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n{stroke}; /Dict ;\n /Part ,\n;\n"
    );
    let styles = art_styles(text.as_bytes());
    assert!(styles.contains_key("Cut") && styles.contains_key("Next"), "{:?}", styles.keys().collect::<Vec<_>>());
    assert!(matches!(styles["Next"].items.as_slice(), [StyleItem::Stroke { arrows: None, .. }]), "{:?}", styles["Next"].items);
}

/// A comment line inside a `/SymbolArt` entry is skipped: the entry is still read.
#[test]
fn a_comment_inside_a_symbol_entry_is_skipped() {
    let text = "/KnownStyle :\n(Arrowed) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
                /BasicFilter :\n(Stroke Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n\
                /GObjRef : (W) /SymbolArt\n%a comment\n; (BSArrowEndSymbol) ,\n\
                /StrokeStyle : 0 R\n0 0 0 1 0 0 0 XA\n0 J 0 j 1 w 10 M []0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n; /Dict ;\n /Part ,\n;\n";
    let styles = art_styles(text.as_bytes());
    let [StyleItem::Stroke { arrows: Some(arrows), .. }] = styles["Arrowed"].items.as_slice() else { panic!("{:?}", styles["Arrowed"].items) };
    assert_eq!(arrows.end, Some(("W".to_string(), 100.0)));
}

const RED: &str = "0 O\n0 1 1 0 1 0 0 Xa\n";
const BLUE: &str = "0 O\n1 1 0 0 0 0 1 Xa\n";

/// A freeform gradient fill whose entry holds `body` between its opening and its closing `;`.
fn freeform_fill(body: &str) -> String {
    basic(
        "Smooth Shading Style Filter",
        &format!("0 /Bool (UseEvenOdd) ,\n/SmoothShadingStyle : (S) {body}0 /InterpolationType ,\n;\n (SmoothShadingStyle) ,\n"),
    )
}

/// A color point: its color's lines, then its numbers.
fn color_point(color: &str, numbers: &str) -> String {
    format!("{color}{numbers}\n/ColorPoint ,\n")
}

/// The style `Fx` of `filters`, in order, on the whole object.
fn chain_style(filters: &[String]) -> ArtStyle {
    let data = format!("/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", filters));
    art_styles(data.as_bytes()).remove("Fx").unwrap_or_default()
}

/// The one freeform gradient `st` paints with.
fn only_freeform(st: &ArtStyle) -> &vectorcraft_color::Freeform {
    let [StyleItem::Freeform(fill)] = st.items.as_slice() else { panic!("{st:?}") };
    &fill.gradient
}

/// The points of a freeform gradient come in with their color, opacity, spread and place; one that
/// isn't on paints nothing and is left out. A point without a color line has the one before it.
#[test]
fn a_freeform_gradients_points_are_read() {
    let points = [
        color_point(RED, "1 1 0.25 0.25 0.5"),
        color_point("", "1 0.5 0 -0.5 1.5"),
        color_point(BLUE, "0 1 0 0.1 0.1"),
        color_point("0 0.5 1 0 (Shemen) 0.5 0 Xx\n", "1 1 1 1 0"),
    ];
    let st = chain_style(&[freeform_fill(&format!("4 /ColorPoints ,\n{}0 /ColorCurves ,\n", points.concat()))]);
    assert!(st.plain && st.simple, "{st:?}");
    let read = only_freeform(&st);
    let ink = Color::cmyk(0.0, 0.5, 1.0, 0.0);
    let point = |x: f64, y: f64, color: Color, opacity: f32, spread: f32| vectorcraft_color::FreeformPoint {
        at: kurbo::Point::new(x, y),
        color,
        opacity,
        spread,
        selection_tag: 0,
    };
    let red = Color::rgb(1.0, 0.0, 0.0);
    assert_eq!(read.points, [point(0.25, 0.5, red, 1.0, 0.25), point(-0.5, 1.5, red, 0.5, 0.0), point(1.0, 0.0, ink.tinted(0.5), 1.0, 1.0)]);
    assert!(read.lines.is_empty() && read.mode == vectorcraft_color::FreeformMode::Points, "{read:?}");
    // The spot ink of a point becomes a swatch, as a fill's does.
    let [named] = st.named.as_slice() else { panic!("{:?}", st.named) };
    assert_eq!((named.name.as_str(), named.color, named.spot), ("Shemen", ink, true));
}

/// A first point without a color line has the fill color the section wrote last, of whichever
/// filter; after a pattern or a gradient there is none to take, so the gradient isn't read.
#[test]
fn a_freeform_gradient_takes_up_the_fill_color_before_it() {
    let bare = freeform_fill(&format!("1 /ColorPoints ,\n{}0 /ColorCurves ,\n", color_point("", "1 1 0 0.5 0.5")));
    let over = |below: String| chain_style(&[compound("Stack Style Filter", &[below, bare.clone(), basic("Conduit Filter", "")])]);
    // A stroke's color is no fill color.
    let st = over([fill("0 1 1 0 1 0 0 Xa"), stroke("0 0 0 1 0 0 0 XA")].concat());
    assert!(st.stacked, "{st:?}");
    let read = st.items.iter().find_map(|i| if let StyleItem::Freeform(f) = i { Some(&f.gradient) } else { None });
    assert_eq!(read.map(|f| f.points[0].color), Some(Color::rgb(1.0, 0.0, 0.0)));
    for other in ["(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p", "0 0 0 1 0 0 0 XA", "1 Bb\n1 (Fade) 0 0 0 1 1 0 0 1 0 0 Bg\n0 BB"] {
        let st = over(fill(&format!("0 1 1 0 1 0 0 Xa\n{other}")));
        let colored = st.items.iter().any(|i| matches!(i, StyleItem::Freeform(_)));
        assert_eq!(colored, other.ends_with("XA"), "{other}: {st:?}");
        assert_eq!(st.plain, colored, "{other}: {st:?}");
    }
}

/// A curve through several points is a line through them, a closed one back to its first; a curve
/// through one point is a point.
#[test]
fn a_freeform_gradients_curves_are_lines_through_their_points() {
    let segment = |color: &str, x: f64| format!("{color}0.5 0 0 0 0 0 {x} 0.5\n/ColorSegment ,\n");
    let curves = [
        format!("0 2 /ColorSegments ,\n{}{}/ColorCurve ,\n", segment(BLUE, 0.1), segment(RED, 0.2)),
        format!("1 3 /ColorSegments ,\n{}{}{}/ColorCurve ,\n", segment("", 0.3), segment("", 0.4), segment(BLUE, 0.5)),
        format!("0 1 /ColorSegments ,\n{}/ColorCurve ,\n", segment("", 0.6)),
    ];
    let st = chain_style(&[freeform_fill(&format!("1 /ColorPoints ,\n{}3 /ColorCurves ,\n{}", color_point(RED, "1 1 0.5 0 0"), curves.concat()))]);
    let read = only_freeform(&st);
    assert_eq!(read.lines, [vec![1, 2], vec![3, 4, 5, 3]]);
    assert_eq!(read.mode, vectorcraft_color::FreeformMode::Lines);
    let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
    assert_eq!(read.points.iter().map(|p| p.color).collect::<Vec<_>>(), [red, blue, red, red, red, blue, blue]);
    assert_eq!(read.points.iter().map(|p| p.at.x).collect::<Vec<_>>(), [0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6]);
    // Points on curves have an opacity and no spread.
    assert_eq!(read.points[1..].iter().map(|p| (p.opacity, p.spread)).collect::<Vec<_>>(), [(0.5, 0.0); 6]);
}

/// A freeform gradient that isn't read whole leaves its style unread, and the next style is read.
#[test]
fn a_freeform_gradient_that_isnt_read_whole_leaves_the_style_unread() {
    let one = |numbers: &str| format!("1 /ColorPoints ,\n{}0 /ColorCurves ,\n", color_point(RED, numbers));
    let good = one("1 1 0 0.5 0.5");
    let curve = |head: &str, segments: usize| {
        let segment = "0 O\n0 1 1 0 1 0 0 Xa\n1 0 0 0 0 0 0.5 0.5\n/ColorSegment ,\n";
        format!("0 /ColorPoints ,\n1 /ColorCurves ,\n{head} /ColorSegments ,\n{}/ColorCurve ,\n", segment.repeat(segments))
    };
    assert!(chain_style(&[freeform_fill(&good)]).plain);
    assert!(chain_style(&[freeform_fill(&curve("0 2", 2))]).plain);
    let many = |n: usize| format!("{n} /ColorPoints ,\n{}0 /ColorCurves ,\n", color_point(RED, "1 1 0 0.5 0.5").repeat(n));
    assert!(chain_style(&[freeform_fill(&many(freeform::MAX_POINTS))]).plain);
    let bad = [
        ("too many points", many(freeform::MAX_POINTS + 1)),
        ("no points", "0 /ColorPoints ,\n0 /ColorCurves ,\n".into()),
        ("no point on", one("0 1 0 0.5 0.5")),
        ("a flag of 2", one("2 1 0 0.5 0.5")),
        ("an opacity past 1", one("1 1.5 0 0.5 0.5")),
        ("a spread below 0", one("1 1 -0.5 0.5 0.5")),
        ("a point far away", one("1 1 0 1e9 0.5")),
        ("a number short", one("1 1 0 0.5")),
        ("a point missing", good.replace("1 /ColorPoints", "2 /ColorPoints")),
        ("a point too many", good.replace("1 /ColorPoints", "0 /ColorPoints")),
        ("half a count", good.replace("1 /ColorPoints", "1.5 /ColorPoints")),
        ("no color yet", good.replace(RED, "")),
        ("no curve count", good.replace("0 /ColorCurves ,\n", "")),
        ("curves missing", good.replace("0 /ColorCurves", "1 /ColorCurves")),
        ("a segment missing", curve("0 2", 1)),
        ("a segment too many", curve("0 1", 2)),
        ("another way to mix", format!("{good}1 /InterpolationType ,\n")),
        ("an unknown line", format!("{good}1 /Other ,\n")),
        ("an unknown operator", format!("{good}1 Zz\n")),
    ];
    let next = format!("/KnownStyle :\n(Next) /Name ,\n/ActiveStyle :\n{}", compound("Chain Style Filter", &[fill("0 1 1 0 1 0 0 Xa")]));
    for (what, body) in bad {
        let first = compound("Chain Style Filter", &[freeform_fill(&body)]);
        let styles = art_styles(format!("/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n{first}{next}").as_bytes());
        assert!(!styles["Fx"].plain, "{what}: {:?}", styles["Fx"]);
        assert!(styles["Next"].simple, "{what}: {:?}", styles["Next"]);
    }
    // Two entries in one filter: which one paints isn't known.
    let entry = |body: &str| format!("/SmoothShadingStyle : (S) {body}0 /InterpolationType ,\n;\n (SmoothShadingStyle) ,\n");
    assert!(chain_style(&[basic("Smooth Shading Style Filter", &entry(&good))]).plain);
    assert!(!chain_style(&[basic("Smooth Shading Style Filter", &entry(&good).repeat(2))]).plain);
    assert!(!chain_style(&[basic("Smooth Shading Style Filter", "")]).plain);
    // Another setting given twice leaves the fill unread as well, before or after the gradient.
    let even_odd = "0 /Bool (UseEvenOdd) ,\n";
    let gradient = entry(&good);
    for (what, body, plain) in [
        ("one setting", format!("{even_odd}{gradient}"), true),
        ("twice before", format!("{even_odd}{even_odd}{gradient}"), false),
        ("twice around", format!("{even_odd}{gradient}{even_odd}"), false),
    ] {
        assert_eq!(chain_style(&[basic("Smooth Shading Style Filter", &body)]).plain, plain, "{what}");
    }
    // One that says it paints the stroke is no fill.
    let side = |n: u8| freeform_fill(&good).replacen("1 /Visible ,\n", &format!("1 /Visible ,\n{n} /FillOrStroke ,\n"), 1);
    assert!(chain_style(&[side(1)]).plain && !chain_style(&[side(2)]).plain);
    // Cut short inside the entry, the section still gives the style its name.
    let cut = compound("Chain Style Filter", &[freeform_fill(&good)]);
    let cut = &cut[..cut.find("/ColorPoint ,").unwrap()];
    let styles = art_styles(format!("/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n{cut}{next}").as_bytes());
    assert!(!styles["Fx"].plain && styles["Next"].simple, "{styles:?}");
}

/// The entry's last line, the way its colors mix, may be missing: the gradient is then a classic one.
#[test]
fn a_freeform_gradient_without_a_way_to_mix_is_read() {
    let body = freeform_fill(&format!("1 /ColorPoints ,\n{}0 /ColorCurves ,\n", color_point(RED, "1 1 0 0.5 0.5")));
    let st = chain_style(&[body.replace("0 /InterpolationType ,\n", "")]);
    assert_eq!(only_freeform(&st).points.len(), 1);
}

/// A freeform gradient's points are placed on the outline's box, their discs as large as the file
/// has them. It has no place with a disc larger than the paint can have there, without an outline or
/// by an angle that isn't a number.
#[test]
fn a_freeform_gradient_is_placed_on_the_outlines_box() {
    use kurbo::{Point, Rect};
    let outline = craft_geom::shapes::rectangle(Rect::new(100.0, 200.0, 500.0, 300.0));
    let point = |spread: &str, outline: &craft_geom::PathData, turn: f64| {
        let body = format!("1 /ColorPoints ,\n{}0 /ColorCurves ,\n", color_point(RED, &format!("1 1 {spread} 0.25 0.5")));
        let st = chain_style(&[freeform_fill(&body)]);
        let [StyleItem::Freeform(fill)] = st.items.as_slice() else { panic!("{st:?}") };
        match fill.placed(outline, turn) {
            Some(Paint::Gradient(paint)) => paint.freeform.as_ref().map(|f| f.points[0]),
            _ => None,
        }
    };
    let upright = point("1", &outline, 0.0).unwrap();
    assert!(upright.at.distance(Point::new(200.0, 250.0)) < 1e-6 && upright.spread == 1.0, "{upright:?}");
    // Turned an eighth, its own box is 400 long and the page's 500/√2: the same disc is 0.8 · √2 as
    // much of the page's.
    let eighth = std::f64::consts::FRAC_PI_4;
    let slanted = craft_geom::PathData::from_bezpath(&(kurbo::Affine::rotate(-eighth) * outline.to_bezpath()));
    let half = point("0.5", &slanted, eighth).unwrap();
    assert!((half.spread - 0.4 * std::f32::consts::SQRT_2).abs() < 1e-5, "{half:?}");
    // A disc of the file's whole length would need more than all of the page's.
    assert_eq!(point("1", &slanted, eighth), None);
    assert_eq!(point("1", &outline, f64::NAN), None);
    assert_eq!(point("1", &craft_geom::PathData::new(vec![]), 0.0), None);
}
