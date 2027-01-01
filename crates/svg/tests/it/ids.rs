//! Object IDs: names survive the round trip (Layer Names), Minimal writes only referenced ids,
//! Unique ids never collide, and other apps' label attributes become object names.

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::{Rect, shapes};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::repeater::BoundaryDistortion;
use vectorcraft_doc::{Appearance, Document, Effect, LayerColor, Node, NodeId, NodeKind, OpacityMask, RepeatKind, RepeatSpec};
use vectorcraft_svg::{ExportOptions, ObjectIds, Styling, export, import};

/// A document with a named rectangle, an unnamed gradient-filled one and a second layer.
fn doc(title: &str, shift: f64) -> Document {
    let mut d = Document::new(200.0, 200.0);
    d.title = title.into();
    let l = d.layers[0].id;
    let mut a = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0 + shift, 10.0, 60.0, 60.0)), Appearance::default_art());
    a.name = Some("Logo mark (v2)".into());
    d.insert(Some(l), usize::MAX, a).unwrap();
    let g = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let b = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(80.0, 10.0, 120.0, 60.0)), Appearance::basic(g, Paint::None, 0.0));
    d.insert(Some(l), usize::MAX, b).unwrap();
    d.add_layer(Some("Top & Front"));
    let top = d.layers[1].id;
    let c = Node::path(
        d.alloc_id(),
        shapes::ellipse(Rect::new(0.0, 100.0, 50.0, 150.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    d.insert(Some(top), usize::MAX, c).unwrap();
    d
}

/// Every `id="…"` value.
fn ids(svg: &str) -> Vec<String> {
    svg.split(" id=\"").skip(1).map(|s| s[..s.find('"').unwrap()].to_string()).collect()
}

fn names(d: &Document) -> Vec<String> {
    let mut v = vec![];
    d.walk(|n| v.extend(n.name.clone()));
    v
}

/// A clip group with a named, unpainted clipping path above the art it clips is written as the one
/// with the clipping path below that art, whatever ids it gives objects.
#[test]
fn a_named_clipping_path_above_its_art_is_written_the_same() {
    let mut above = Document::new(200.0, 200.0);
    let mut clip =
        Node::path(above.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    clip.name = Some("Window".into());
    let art = Node::path(above.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), Appearance::default_art());
    let mut group = Node::group(above.alloc_id(), vec![clip.into(), art.into()]);
    group.set_clips(true);
    above.insert(above.default_layer(), usize::MAX, group).unwrap();
    above.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    assert_eq!(above.layers[0].children().unwrap()[0].clipping_path_index(), Some(1));
    let mut below = above.clone();
    below.put_clipping_paths(vectorcraft_doc::ClippingPathAt::First);
    for object_ids in [ObjectIds::LayerNames, ObjectIds::Minimal, ObjectIds::Unique] {
        let opts = ExportOptions { object_ids, ..Default::default() };
        assert!(export(&below, &opts).contains("<clipPath"));
        assert_eq!(export(&above, &opts), export(&below, &opts), "{object_ids:?}");
    }
}

#[test]
fn layer_names_round_trip_exactly() {
    let d = doc("a", 0.0);
    let s = export(&d, &ExportOptions::default());
    assert!(s.contains("id=\"Layer_1\" data-name=\"Layer 1\""), "{s}");
    assert!(s.contains("data-name=\"Top &amp; Front\""), "{s}");
    let back = import(&s).unwrap();
    assert_eq!(back.layers.iter().map(|l| l.name.clone().unwrap()).collect::<Vec<_>>(), ["Layer 1", "Top & Front"]);
    assert!(names(&back).contains(&"Logo mark (v2)".to_string()), "{:?}", names(&back));
    // An id that is the name already gets no data-name.
    let mut d = Document::new(10.0, 10.0);
    std::sync::Arc::make_mut(&mut d.layers[0]).name = Some("Layer_1".into());
    let s = export(&d, &ExportOptions::default());
    assert!(s.contains("<g id=\"Layer_1\">"), "{s}");
}

#[test]
fn minimal_writes_only_referenced_ids() {
    let s = export(&doc("a", 0.0), &ExportOptions { object_ids: ObjectIds::Minimal, ..Default::default() });
    let ids = ids(&s);
    assert!(!ids.is_empty(), "the gradient keeps its id");
    for id in &ids {
        assert!(s.contains(&format!("#{id})")) || s.contains(&format!("\"#{id}\"")), "`{id}` is never referenced:\n{s}");
    }
    assert!(!s.contains("data-name"));
}

/// The layers (`L`), groups (`G`) and other objects (`o`) of `d`.
fn outline(d: &Document) -> String {
    fn of(n: &Node) -> String {
        let Some(children) = n.children() else { return "o".into() };
        let inside: Vec<String> = children.iter().map(|c| of(c)).collect();
        format!("{}[{}]", if n.is_layer() { "L" } else { "G" }, inside.join(" "))
    }
    d.layers.iter().map(|l| of(l)).collect::<Vec<_>>().join(" ")
}

/// Layers and sublayers come back as they were without ids too, also a sublayer that holds one object,
/// in a document of one layer or of several, and a group stays a group. Layers without a name in the
/// file are numbered.
#[test]
fn layers_and_sublayers_without_ids_come_back() {
    let square = |d: &mut Document, x: f64| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 10.0, x + 10.0, 20.0)), look)
    };
    for (several, want) in [(false, "L[o L[o L[o]] G[o o]]"), (true, "L[o L[o L[o]] G[o o]] L[L[o]]")] {
        let mut d = Document::new(200.0, 200.0);
        let sublayer = |d: &mut Document, parent, name: &str| {
            let layer = Node::layer(d.alloc_id(), name, LayerColor::Preset(0));
            d.insert(Some(parent), usize::MAX, layer).unwrap()
        };
        let bottom = d.layers[0].id;
        let art = square(&mut d, 10.0);
        d.insert(Some(bottom), usize::MAX, art).unwrap();
        let sub = sublayer(&mut d, bottom, "Sub");
        let art = square(&mut d, 30.0);
        d.insert(Some(sub), usize::MAX, art).unwrap();
        let deeper = sublayer(&mut d, sub, "Deeper");
        let art = square(&mut d, 50.0);
        d.insert(Some(deeper), usize::MAX, art).unwrap();
        let members = vec![Arc::new(square(&mut d, 70.0)), Arc::new(square(&mut d, 90.0))];
        let group = Node::group(d.alloc_id(), members);
        d.insert(Some(bottom), usize::MAX, group).unwrap();
        if several {
            d.add_layer(Some("Top"));
            let top = d.layers[1].id;
            let only = sublayer(&mut d, top, "Only");
            let art = square(&mut d, 110.0);
            d.insert(Some(only), usize::MAX, art).unwrap();
        }
        assert_eq!(outline(&d), want);

        let svg = export(&d, &ExportOptions { object_ids: ObjectIds::Minimal, ..Default::default() });
        assert_eq!(ids(&svg), [""; 0], "{svg}");
        let back = import(&svg).unwrap();
        assert_eq!(outline(&back), want, "{svg}");
        let named: Vec<Option<&str>> = back.layers.iter().map(|l| l.name.as_deref()).collect();
        assert_eq!(named, [Some("Layer 1"), Some("Layer 2")][..back.layers.len()], "{svg}");
    }
}

fn masked_layer(d: &mut Document, x: f64, name: &str) -> Node {
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 10.0, x + 10.0, 20.0)), Appearance::default_art());
    let mask = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(x, 10.0, x + 5.0, 20.0)),
        Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
    );
    let mut layer = Node::layer(d.alloc_id(), name, LayerColor::Preset(0));
    layer.children_mut().unwrap().push(Arc::new(art));
    layer.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
    layer
}

/// Layers keep their masks, effects, opacity and blend modes with either kind of object id.
#[test]
fn layers_that_fade_or_blend_come_back_as_layers() {
    let mut d = Document::new(200.0, 200.0);
    for (name, x) in [("Layer 1", 10.0), ("Half", 30.0), ("Multiplied", 50.0), ("Shadow", 70.0)] {
        let layer = if name == "Layer 1" { d.layers[0].id } else { d.add_layer(Some(name)) };
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 10.0, x + 10.0, 20.0)), look);
        d.insert(Some(layer), usize::MAX, art).unwrap();
    }
    Arc::make_mut(&mut d.layers[1]).opacity = 0.5;
    Arc::make_mut(&mut d.layers[2]).blend = BlendMode::Multiply;
    Arc::make_mut(&mut d.layers[3]).appearance.effects.push(Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 2, "y": 0, "blur": 2, "mode": "normal"}),
        visible: true,
    });
    let sub = masked_layer(&mut d, 90.0, "Masked sublayer");
    d.insert(Some(d.layers[0].id), usize::MAX, sub).unwrap();
    let mut top = masked_layer(&mut d, 110.0, "Masked");
    top.blend = BlendMode::Multiply;
    Arc::make_mut(&mut top.children_mut().unwrap()[0]).blend = BlendMode::Screen;
    d.layers.push(Arc::new(top));
    let mut empty = Node::layer(d.alloc_id(), "Empty", LayerColor::Preset(0));
    empty.opacity = 0.25;
    empty.blend = BlendMode::Screen;
    d.layers.push(Arc::new(empty));
    let mut empty = masked_layer(&mut d, 130.0, "Empty masked");
    empty.children_mut().unwrap().clear();
    d.layers.push(Arc::new(empty));

    for (object_ids, expected_names) in [
        (ObjectIds::LayerNames, ["Layer 1", "Half", "Multiplied", "Shadow", "Masked", "Empty", "Empty masked"]),
        (ObjectIds::Minimal, ["Layer 1", "Layer 2", "Layer 3", "Layer 4", "Layer 5", "Layer 6", "Layer 7"]),
    ] {
        let svg = export(&d, &ExportOptions { object_ids, ..Default::default() });
        let back = import(&svg).unwrap();
        assert_eq!(outline(&back), "L[o L[o]] L[o] L[o] L[o] L[o] L[] L[]", "{svg}");
        assert_eq!((back.layers[5].opacity, back.layers[5].blend), (0.25, BlendMode::Screen), "{svg}");
        assert!(back.layers[6].extras().mask.is_some(), "{svg}");
        assert_eq!(back.layers.iter().map(|l| l.name.as_deref().unwrap()).collect::<Vec<_>>(), expected_names, "{svg}");
        assert_eq!(back.layers[1].opacity, 0.5);
        assert_eq!(back.layers[2].blend, BlendMode::Multiply);
        assert!(back.layers[3].appearance.effects.iter().any(|e| e.id == "stylize.dropShadow"), "{svg}");
        assert!(svg.lines().any(|line| line.contains("<g mask=") && line.contains("data-vc-blend-through")), "{svg}");
        assert_eq!(back.layers[4].blend, BlendMode::Multiply);
        assert_eq!(back.layers[4].children().unwrap()[0].blend, BlendMode::Screen);
        assert!(!back.layers[4].isolate);
        for layer in [&back.layers[0].children().unwrap()[1], &back.layers[4]] {
            assert!(layer.extras().mask.is_some(), "{svg}");
        }
    }
}

/// Export writes an unpainted rectangle beside a masked object that holds a shadow. It does not keep a
/// masked layer or sublayer from coming back.
#[test]
fn masked_layers_that_hold_a_shadow_come_back_as_layers() {
    let mut d = Document::new(200.0, 200.0);
    let shadowed = |d: &mut Document, x: f64, name: &str| {
        let mut layer = masked_layer(d, x, name);
        Arc::make_mut(&mut layer.children_mut().unwrap()[0]).appearance.effects.push(Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({"x": 2, "y": 0, "blur": 2, "mode": "normal"}),
            visible: true,
        });
        layer
    };
    let sub = shadowed(&mut d, 10.0, "Sub");
    d.insert(Some(d.layers[0].id), usize::MAX, sub).unwrap();
    let top = shadowed(&mut d, 60.0, "Top");
    d.layers.push(Arc::new(top));

    let svg = export(&d, &ExportOptions::default());
    assert_eq!(svg.matches("visibility=\"hidden\"").count(), 2, "{svg}");
    let back = import(&svg).unwrap();
    assert_eq!(outline(&back), "L[L[o]] L[o]", "{svg}");
    for layer in [&back.layers[0].children().unwrap()[0], &back.layers[1]] {
        assert!(layer.extras().mask.is_some(), "{svg}");
    }
}

/// A clip path whose shape is clipped away shows nothing of a layer. The layer stays, empty, with its
/// opacity and blend mode.
#[test]
fn a_layer_clipped_to_nothing_keeps_its_opacity() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <defs>
            <clipPath id="Far"><rect x="50" width="5" height="5"/></clipPath>
            <clipPath id="Nothing"><rect width="5" height="5" clip-path="url(#Far)"/></clipPath>
        </defs>
        <g id="First"><rect width="10" height="10"/></g>
        <g id="Half" data-vc-layer="layer" opacity="0.5" clip-path="url(#Nothing)"><rect width="10" height="10"/></g>
    </svg>"##;
    let back = import(svg).unwrap();
    assert_eq!(outline(&back), "L[o] L[]");
    let half = &back.layers[1];
    assert_eq!((half.name.as_deref(), half.opacity, half.clips()), (Some("Half"), 0.5, false));
}

/// A layer without an id takes no name that another layer has in the file, so a saved guide goes to
/// the layer it names.
#[test]
fn numbered_layers_skip_the_names_in_the_file() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">
            <vc:guide orientation="vertical" position="12" layer="Layer 1"/>
        </vc:settings></metadata>
        <g data-vc-layer="layer"><rect width="10" height="10"/></g>
        <g id="a" data-name="Layer 1"><rect x="15" width="10" height="10"/></g>
        <g data-vc-layer="layer"><rect x="30" width="10" height="10"/></g>
    </svg>"#;
    let back = import(svg).unwrap();
    let named: Vec<Option<&str>> = back.layers.iter().map(|l| l.name.as_deref()).collect();
    assert_eq!(named, [Some("Layer 2"), Some("Layer 1"), Some("Layer 3")]);
    assert_eq!(back.ruler_guides()[0].layer, Some(back.layers[1].id));
}

#[test]
fn guides_use_the_position_name_of_a_layer_without_an_id() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">
            <vc:guide orientation="vertical" position="12" layer="Layer 2"/>
        </vc:settings></metadata>
        <g id="First"><rect width="10" height="10"/></g>
        <g data-vc-layer="layer"><rect x="15" width="10" height="10"/></g>
        <g id="Last"><rect x="30" width="10" height="10"/>
            <g id="Unused" data-name="Layer 2" data-vc-layer="sublayer"/>
        </g>
    </svg>"#;
    let back = import(svg).unwrap();
    assert_eq!(outline(&back), "L[o] L[o o] L[o]");
    assert_eq!(back.layers[1].name.as_deref(), Some("Layer 2"));
    assert_eq!(back.ruler_guides()[0].layer, Some(back.layers[1].id));
}

/// Text beside a layer with opacity joins no layer, so it doesn't fade with one.
#[test]
fn text_beside_a_layer_that_fades_keeps_its_opacity() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><g id="Half" data-vc-layer="layer" opacity="0.5"><rect width="9" height="9"/></g><text y="50">Beside</text></svg>"#;
    let back = import(svg).unwrap();
    let art: Vec<_> = back.layers.iter().map(|l| (l.opacity, l.children().unwrap().iter().map(|n| n.opacity).collect::<Vec<_>>())).collect();
    assert_eq!(art, [(1.0, vec![0.5, 1.0])], "the layer holds the faded art and the text");
}

#[test]
fn text_beside_a_masked_layer_stays_outside_the_mask() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <defs><mask id="Mask"><rect width="8" height="8" fill="white"/></mask></defs>
        <g mask="url(#Mask)"><g data-vc-layer="layer"><rect width="10" height="10"/></g></g>
        <text y="50">Beside</text>
    </svg>"##;
    let back = import(svg).unwrap();
    assert_eq!(back.layers.len(), 1);
    assert!(back.layers[0].extras().mask.is_none());
    let [masked, text] = back.layers[0].children().unwrap().as_slice() else { panic!("masked art and loose text") };
    assert!(masked.extras().mask.is_some());
    assert!(text.extras().mask.is_none());
}

/// A layer whose filter region cuts what it paints is a layer clipped to the region, which holds the
/// filtered layer. The other layers stay as they are.
#[test]
fn a_filter_region_clips_only_its_own_layer() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <defs><filter id="Blur" filterUnits="userSpaceOnUse" x="0" y="0" width="20" height="20">
            <feGaussianBlur stdDeviation="2"/>
        </filter></defs>
        <g id="First"><rect width="10" height="10"/></g>
        <g filter="url(#Blur)"><g id="Blurred" data-vc-layer="layer"><rect x="10" width="20" height="20"/></g></g>
        <g id="Last"><rect x="40" width="10" height="10"/></g>
    </svg>"##;
    let back = import(svg).unwrap();
    assert_eq!(outline(&back), "L[o] L[o L[o]] L[o]");
    let named: Vec<Option<&str>> = back.layers.iter().map(|l| l.name.as_deref()).collect();
    assert_eq!(named, [Some("First"), Some("Blurred"), Some("Last")]);
    let clips: Vec<bool> = back.layers.iter().map(|l| l.clips()).collect();
    assert_eq!(clips, [false, true, false]);
    let filtered = &back.layers[1].children().unwrap()[1];
    assert_eq!((filtered.name.as_deref(), filtered.appearance.effects.len()), (Some("Blurred"), 1));
}

/// A layer whose clip path has no shape in it stays, empty, in its place: one named by its id alone,
/// also inside a group that only moves the layers, and a marked one without an id.
#[test]
fn a_layer_with_an_empty_clip_path_stays() {
    let layers = r##"<g id="First"><rect width="10" height="10"/></g>
        <g id="Named" clip-path="url(#Open)"><rect width="10" height="10"/></g>
        <g data-vc-layer="layer" style="clip-path:url(#Closed)" opacity="0.5"><rect width="10" height="10"/></g>
        <g id="Last"><rect width="10" height="10"/><g id="Group" clip-path="url(#Open)"><rect width="5" height="5"/></g></g>"##;
    for (open, close) in [("", ""), (r#"<g transform="translate(5 5)">"#, "</g>")] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><clipPath id="Open"></clipPath><clipPath id="Closed"/></defs>{open}{layers}{close}</svg>"#
        );
        let back = import(&svg).unwrap();
        assert_eq!(outline(&back), "L[o] L[] L[] L[o]", "{svg}");
        let named: Vec<Option<&str>> = back.layers.iter().map(|l| l.name.as_deref()).collect();
        assert_eq!(named, [Some("First"), Some("Named"), Some("Layer 3"), Some("Last")], "{svg}");
        assert_eq!((back.layers[2].opacity, back.layers[2].clips()), (0.5, false), "{svg}");
    }
}

#[test]
fn a_layer_with_a_degenerate_clip_shape_stays_empty() {
    for shape in [
        r#"<path d="M1 1z"/>"#,
        r#"<rect width="0px" height="10px"/>"#,
        r#"<rect width="10" height="-1"/>"#,
        r#"<rect height="10"/>"#,
        r#"<circle r="0"/>"#,
        r#"<circle cx="5"/>"#,
        r#"<ellipse rx="0" ry="5"/>"#,
        r#"<polygon points="1 1"/>"#,
        r#"<line x2="9" y2="9"/>"#,
        r#"<g><rect width="10" height="10"/></g>"#,
        r#"<rect width="10" height="10" style="display:none"/>"#,
    ] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
                <defs><clipPath id="Empty">{shape}</clipPath></defs>
                <g id="Clipped" clip-path="url(#Empty)"><rect width="10" height="10"/></g>
            </svg>"##
        );
        let doc = import(&svg).unwrap();
        assert_eq!(outline(&doc), "L[]", "{shape}");
        assert_eq!(doc.layers[0].name.as_deref(), Some("Clipped"), "{shape}");
    }
}

/// A clip path that an empty one clips shows nothing either, and of the clip paths with one id the last
/// one outside metadata counts.
#[test]
fn a_layer_is_empty_when_the_clip_path_it_links_to_shows_nothing() {
    let shape = r#"<rect width="50" height="50"/>"#;
    for (defs, expected) in [
        (format!(r##"<clipPath id="Clip" clip-path="url(#Outer)">{shape}</clipPath><clipPath id="Outer"/>"##), "L[]"),
        (format!(r#"<clipPath id="Clip">{shape}</clipPath><clipPath id="Clip"/>"#), "L[]"),
        (format!(r#"<clipPath id="Clip"/><clipPath id="Clip">{shape}</clipPath>"#), "L[o o]"),
        (format!(r#"<clipPath id="Clip">{shape}</clipPath><metadata><clipPath id="Clip"/></metadata>"#), "L[o o]"),
    ] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{defs}</defs>
                <g id="Art" clip-path="url(#Clip)"><rect width="90" height="90"/></g></svg>"##
        );
        let doc = import(&svg).unwrap();
        assert_eq!(outline(&doc), expected, "{defs}");
        assert_eq!(doc.layers[0].name.as_deref(), Some("Art"), "{defs}");
    }
}

/// A clip path shows nothing where an empty clip path with a clip path of its own clips it, where each of
/// its shapes is clipped away, where it or each of its shapes is scaled to nothing, and where its `<use>`s
/// show no shape. One shape is enough to show the art. An empty clip path in a circle of links is empty as
/// well. A shape clipped by a circle of shapes shows the art, as usvg cuts the link of that shape. One
/// clipped by a clip path that uses a group shows nothing, as a clip path holds no groups, and so the
/// links in that group make no circle.
#[test]
fn a_layer_is_empty_when_nothing_shows_through_chains_of_clip_paths_and_uses() {
    let shape = r#"<rect width="50" height="50"/>"#;
    let away = r##"<rect width="50" height="50" clip-path="url(#Mid)"/>"##;
    let both = format!("{away}{shape}");
    let art = format!(
        r##"<clipPath id="Mid" clip-path="url(#End)"/><clipPath id="End">{shape}</clipPath><rect id="Shape" width="50" height="50"/>
            <g id="Group">{shape}</g><symbol id="Symbol">{shape}</symbol><use id="Again" href="#Group"/>
            <clipPath id="Loop"><use href="#Ring"/></clipPath><g id="Ring"><rect width="50" height="50" clip-path="url(#Clip)"/></g>
            <clipPath id="Round"><rect width="50" height="50" clip-path="url(#Clip)"/></clipPath>"##
    );
    for (attributes, inside, expected) in [
        (r##"clip-path="url(#Mid)""##, shape, "L[]"),
        ("", away, "L[]"),
        ("", r##"<use href="#Gone"/>"##, "L[]"),
        ("", r##"<use href="#Group"/>"##, "L[]"),
        ("", r##"<use href="#Symbol"/>"##, "L[]"),
        ("", r##"<use href="#Again"/>"##, "L[]"),
        ("", r##"<use href="#Shape" clip-path="url(#Mid)"/>"##, "L[]"),
        ("", r#"<rect width="50" height="50" requiredExtensions="urn:none"/>"#, "L[]"),
        (r#"transform="scale(0)""#, shape, "L[]"),
        ("", r#"<rect width="50" height="50" transform="scale(0 1)"/>"#, "L[]"),
        ("", r#"<rect width="50" height="50" style="transform:scale(0)"/>"#, "L[]"),
        ("", r#"<rect width="50" height="50" style="transform:scaleX(0)"/>"#, "L[]"),
        ("", r#"<rect width="50" height="50" style="transform:rotate(45deg) scale(0)"/>"#, "L[]"),
        (r#"transform="scale(2)""#, shape, "L[o o]"),
        ("", r##"<rect width="50" height="50" clip-path="url(#Loop)"/>"##, "L[]"),
        ("", r##"<rect width="50" height="50" clip-path="url(#Round)"/>"##, "L[o o]"),
        (r##"clip-path="url(#Clip)""##, "", "L[]"),
        (r##"clip-path="url(#End)""##, r##"<rect clip-path="url(#Clip)"/>"##, "L[]"),
        ("", r##"<use href="#Shape"/>"##, "L[o o]"),
        ("", both.as_str(), "L[o o]"),
    ] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{art}<clipPath id="Clip" {attributes}>{inside}</clipPath></defs>
                <g id="Art" clip-path="url(#Clip)"><rect width="90" height="90"/></g></svg>"##
        );
        let doc = import(&svg).unwrap();
        assert_eq!(outline(&doc), expected, "{attributes} {inside}");
        assert_eq!(doc.layers[0].name.as_deref(), Some("Art"), "{attributes} {inside}");
    }
}

/// Art that isn't drawn beside a layer that shows nothing leaves the layer in its place: another child of
/// a `<switch>`, art whose conditions don't hold, a `<use>` that links to nothing and art clipped or scaled
/// to nothing.
#[test]
fn a_layer_that_shows_nothing_stays_beside_art_that_is_not_drawn() {
    let layers = r##"<g id="First"><rect width="10" height="10"/></g><g id="Art" clip-path="url(#Open)"><rect width="10" height="10"/></g>"##;
    let shape = r#"<rect x="50" width="10" height="10"/>"#;
    for body in [
        format!("<switch><g>{layers}</g>{shape}</switch>"),
        format!(r#"<switch><g requiredExtensions="urn:none">{shape}</g><g>{layers}</g><g>{shape}</g></switch>"#),
        format!(r#"{layers}<rect width="10" height="10" requiredExtensions="urn:none"/>"#),
        format!(r##"{layers}<use href="#Gone"/>"##),
        format!(r#"{layers}<rect width="10" height="10" transform="scale(0)"/>"#),
        format!(r#"{layers}<rect width="10" height="10" style="transform:scaleX(0)"/>"#),
        format!(
            r##"{layers}<clipPath id="Flat"><path d="" transform="translate(0 0)"/></clipPath><rect width="10" height="10" clip-path="url(#Flat)"/>"##
        ),
    ] {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><clipPath id="Open"/></defs>{body}</svg>"#);
        let doc = import(&svg).unwrap();
        assert_eq!(outline(&doc), "L[o] L[]", "{body}");
        let named: Vec<Option<&str>> = doc.layers.iter().map(|l| l.name.as_deref()).collect();
        assert_eq!(named, [Some("First"), Some("Art")], "{body}");
    }
}

/// An undisplayed `<switch>` clipped or scaled to nothing is loose art, and so is text clipped by a path
/// without a size: a layer with opacity that is clipped to nothing is left out beside them, and the others
/// stay layers.
#[test]
fn a_faded_layer_clipped_to_nothing_is_left_out_beside_loose_art_that_shows_nothing() {
    for loose in [
        r##"<switch style="display:none" clip-path="url(#Open)"><rect width="9" height="9"/></switch>"##,
        r#"<switch style="display:none" transform="scale(0)"><rect width="9" height="9"/></switch>"#,
        r##"<text x="10" y="50" clip-path="url(#Dot)">Label</text>"##,
    ] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><clipPath id="Open"/>
                <clipPath id="Dot"><path d="M0 0Z"/></clipPath></defs><g id="First"><rect width="10" height="10"/></g>
                <g id="Faded" data-vc-layer="layer" opacity="0.5" clip-path="url(#Open)"><rect width="10" height="10"/></g>
                <g id="Last"><rect width="10" height="10"/></g>{loose}</svg>"##
        );
        let doc = import(&svg).unwrap();
        let named: Vec<Option<&str>> = doc.layers.iter().map(|l| l.name.as_deref()).collect();
        assert_eq!(named, [Some("First"), Some("Last")], "{loose}");
    }
}

/// A layer in a filter stays, empty, when none of the art in it is drawn.
#[test]
fn a_filtered_layer_stays_when_its_art_is_not_drawn() {
    for art in [
        r##"<rect width="10" height="10" clip-path="url(#Open)"/>"##,
        r#"<rect width="10" height="10" requiredExtensions="urn:none"/>"#,
        r#"<rect width="10" height="10" transform="scale(0)"/>"#,
        r##"<use href="#Gone"/>"##,
        r#"<switch><path d=""/><rect width="10" height="10"/></switch>"#,
    ] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><clipPath id="Open"/>
                <filter id="Blur"><feGaussianBlur stdDeviation="2"/></filter></defs><g id="First"><rect width="10" height="10"/></g>
                <g filter="url(#Blur)"><g id="Empty" data-vc-layer="layer">{art}</g></g></svg>"##
        );
        let doc = import(&svg).unwrap();
        assert_eq!(outline(&doc), "L[o] L[]", "{art}");
        assert_eq!(doc.layers[1].name.as_deref(), Some("Empty"), "{art}");
    }
}

/// Beside a group that only wraps the layers, or in such a group beside a layer, a layer that shows
/// nothing is left out: with it, import would find no layers there. The others stay layers.
#[test]
fn a_layer_that_shows_nothing_leaves_wrapped_layers_apart() {
    let clipped = r##"<g id="Clip" clip-path="url(#Open)"><rect width="10" height="10"/></g>"##;
    let filtered = r##"<g filter="url(#Blur)"><g id="Empty" data-vc-layer="layer"/></g>"##;
    let layers = r#"<g id="A"><rect width="10" height="10"/></g><g id="B"><rect x="20" width="10" height="10"/></g>"#;
    for beside in [clipped, filtered] {
        for open in ["<g>", r#"<g transform="translate(5 5)">"#] {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><clipPath id="Open"/>
                    <filter id="Blur"><feGaussianBlur stdDeviation="2"/></filter></defs>{beside}{open}{layers}</g></svg>"##
            );
            let doc = import(&svg).unwrap();
            assert_eq!(outline(&doc), "L[o] L[o]", "{svg}");
            let named: Vec<Option<&str>> = doc.layers.iter().map(|l| l.name.as_deref()).collect();
            assert_eq!(named, [Some("A"), Some("B")], "{svg}");
        }
    }
}

#[test]
fn art_clipped_to_nothing_uses_no_node_budget() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <defs><clipPath id="Empty"/></defs>
        <g id="Clipped" clip-path="url(#Empty)"><rect width="10" height="10"/><rect x="20" width="10" height="10"/></g>
    </svg>"##;
    let (doc, _) = vectorcraft_svg::import_within(svg, &Default::default(), 2).unwrap();
    assert_eq!(outline(&doc), "L[]");
    assert_eq!(doc.layers[0].name.as_deref(), Some("Clipped"));
}

#[test]
fn definitions_do_not_supply_bounds_to_a_filtered_layer() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <defs><filter id="Blur"><feGaussianBlur stdDeviation="2"/></filter></defs>
        <g id="First"><rect width="10" height="10"/></g>
        <g filter="url(#Blur)"><title>Wrapper</title><defs><rect width="10" height="10"/></defs><g id="Empty" data-vc-layer="layer"><path d=""/>
            <defs><rect width="10" height="10"/></defs>
            <symbol id="Unused"><rect width="10" height="10"/></symbol>
            <clipPath id="UnusedClip"><rect width="10" height="10"/></clipPath>
        </g></g>
    </svg>"##;
    let doc = import(svg).unwrap();
    assert_eq!(outline(&doc), "L[o] L[]");
    assert_eq!(doc.layers[1].name.as_deref(), Some("Empty"));
}

/// Art clipped to nothing that would be no layer stays left out, and the layers beside it stay layers.
/// An empty sublayer in a filter leaves the box that a clip path around it is measured against as it is.
#[test]
fn left_out_art_that_is_no_layer_changes_nothing_around_it() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><clipPath id="Open"/>
            <clipPath id="Half" clipPathUnits="objectBoundingBox"><rect width="0.5" height="1"/></clipPath>
            <filter id="Blur"><feGaussianBlur stdDeviation="2"/></filter></defs>
        <g id="First"><rect width="10" height="10"/></g>
        <g id="Faded" opacity="0.5" clip-path="url(#Open)"><rect width="10" height="10"/></g>
        <g id="Last"><g clip-path="url(#Half)"><rect x="50" width="10" height="10"/><g filter="url(#Blur)"><g id="Sub" data-vc-layer="layer"/></g></g></g>
    </svg>"##;
    let back = import(svg).unwrap();
    let named: Vec<Option<&str>> = back.layers.iter().map(|l| l.name.as_deref()).collect();
    assert_eq!(named, [Some("First"), Some("Last")]);
    let clipped = &back.layers[1].children().unwrap()[0];
    let region = clipped.children().unwrap()[0].geometric_bounds().unwrap();
    assert_eq!((region.x0, region.x1), (50.0, 55.0));
}

/// Beside loose text, a layer clipped to nothing stays only if it has no opacity: text joins a layer
/// that has none, and one with opacity would make one layer of all art. A `<use>` that shows a text joins
/// a layer too, as the text, or as a group around it when it has an id.
#[test]
fn a_layer_clipped_to_nothing_leaves_the_layers_beside_loose_text_apart() {
    let shown = r#"<defs><text id="Label" y="50">Label</text></defs>"#;
    for (text, object) in [
        (r#"<text x="10" y="50">Label</text>"#.to_string(), "o"),
        (format!(r##"{shown}<use href="#Label" x="10"/>"##), "o"),
        (format!(r##"{shown}<use id="Shown" href="#Label" x="10" font-size="9"/>"##), "G[o]"),
    ] {
        for (look, expected) in [("", "L[o] L[] L[o"), (r#"opacity="0.5""#, "L[o] L[o")] {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><clipPath id="Open"/></defs>
                    <g id="First"><rect width="10" height="10"/></g>
                    <g data-vc-layer="layer" clip-path="url(#Open)" {look}><rect width="10" height="10"/></g>
                    <g id="Last"><rect width="10" height="10"/></g>{text}</svg>"##
            );
            assert_eq!(outline(&import(&svg).unwrap()), format!("{expected} {object}]"), "{svg}");
        }
    }
}

/// Style rules, also with `!important`, paint nothing in an empty layer in a filter, and a layer in an
/// XML entity leaves the file readable.
#[test]
fn empty_layers_open_beside_style_rules_and_in_entities() {
    for rule in ["marker-end: url(#Arrow)", "fill: red !important; stroke: red !important"] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><style>path {{ {rule} }}</style><defs>
                <marker id="Arrow" markerWidth="4" markerHeight="4"><rect width="4" height="4"/></marker>
                <filter id="Blur"><feGaussianBlur stdDeviation="2"/></filter></defs>
                <g id="First"><rect width="10" height="10"/></g><g filter="url(#Blur)"><g id="Empty" data-vc-layer="layer"/></g></svg>"##
        );
        assert_eq!(outline(&import(&svg).unwrap()), "L[o] L[]", "{svg}");
    }
    let entity = r##"<!DOCTYPE svg [<!ENTITY layer "<g id='Clipped' clip-path='url(#Open)'><g data-vc-guide-layer='1'><rect width='9' height='9'/></g></g>">]>
        <svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><clipPath id="Open"/></defs>
        <g id="First"><rect width="10" height="10"/></g>&layer;<g id="Last"><rect width="10" height="10"/></g></svg>"##;
    assert_eq!(outline(&import(entity).unwrap()), "L[o] L[o]");
    let sublayer = r##"<!DOCTYPE svg [<!ENTITY layer "<g id='Holder'><g data-vc-layer='sublayer'><rect width='9' height='9'/></g></g>">]>
        <svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <g id="First"><rect width="10" height="10"/></g>&layer;<g id="Last"><rect width="10" height="10"/></g></svg>"##;
    let back = import(sublayer).unwrap();
    let named: Vec<Option<&str>> = back.layers.iter().map(|l| l.name.as_deref()).collect();
    assert_eq!(named, [Some("First"), Some("Holder"), Some("Last")]);
}

/// An empty layer with a raster effect, and a clipping layer whose clipping path has no outline, come
/// back from an export with either kind of object id.
#[test]
fn empty_layers_with_effects_and_layers_clipped_to_nothing_come_back() {
    let look = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut d = Document::new(200.0, 200.0);
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), look());
    d.insert(Some(d.layers[0].id), usize::MAX, art).unwrap();
    let mut shadow = Node::layer(d.alloc_id(), "Shadow", LayerColor::Preset(0));
    shadow.opacity = 0.5;
    shadow.appearance.effects.push(Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 2, "y": 0, "blur": 2, "mode": "normal"}),
        visible: true,
    });
    d.layers.push(Arc::new(shadow));
    let mut clipped = Node::layer(d.alloc_id(), "Clipped", LayerColor::Preset(0));
    let clip = Node::path(d.alloc_id(), craft_geom::PathData::default(), Appearance::basic(Paint::None, Paint::None, 0.0));
    let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(30.0, 10.0, 40.0, 20.0)), look());
    clipped.children_mut().unwrap().extend([Arc::new(clip), Arc::new(art)]);
    clipped.set_clips(true);
    d.layers.push(Arc::new(clipped));

    for (object_ids, expected_names) in
        [(ObjectIds::LayerNames, ["Layer 1", "Shadow", "Clipped"]), (ObjectIds::Minimal, ["Layer 1", "Layer 2", "Layer 3"])]
    {
        let svg = export(&d, &ExportOptions { object_ids, ..Default::default() });
        let back = import(&svg).unwrap();
        assert_eq!(outline(&back), "L[o] L[] L[]", "{svg}");
        assert_eq!(back.layers.iter().map(|l| l.name.as_deref().unwrap()).collect::<Vec<_>>(), expected_names, "{svg}");
        let shadow = &back.layers[1];
        assert_eq!(shadow.opacity, 0.5, "{svg}");
        assert_eq!(shadow.appearance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["stylize.dropShadow"], "{svg}");
    }
}

#[test]
fn unique_ids_never_collide() {
    let opts = ExportOptions { object_ids: ObjectIds::Unique, styling: Styling::InternalCss, ..Default::default() };
    let a = export(&doc("a", 0.0), &opts);
    let b = export(&doc("b", 5.0), &opts);
    let (ia, ib) = (ids(&a), ids(&b));
    assert_eq!(ia.len(), ia.iter().collect::<HashSet<_>>().len(), "unique within a document");
    assert!(ia.iter().all(|i| !ib.contains(i)), "{ia:?} vs {ib:?}");
    // CSS class names are page-global too.
    let classes = |s: &str| s.split("class=\"").skip(1).map(|s| s[..s.find('"').unwrap()].to_string()).collect::<HashSet<_>>();
    assert!(classes(&a).is_disjoint(&classes(&b)));
    // The same document gets the same ids, and the names still come back.
    assert_eq!(a, export(&doc("a", 0.0), &opts));
    let back = import(&a).unwrap();
    assert_eq!(back.layers[0].name.as_deref(), Some("Layer 1"));
    assert!(names(&back).contains(&"Logo mark (v2)".to_string()));
}

/// The copies of a named object with an effect, in a repeat, each get an id made from the name.
#[test]
fn copies_of_a_repeated_object_with_effects_have_ids_of_their_own() {
    let offset = Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 3}), visible: true };
    let mut tile = Node::path(NodeId(100), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), Appearance::default_art());
    tile.name = Some("Tile".into());
    tile.appearance.effects.push(offset.clone());
    let tile = std::sync::Arc::new(tile);
    let boundary = Node::path(NodeId(101), shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0)), Appearance::default_art());
    let mut distorted = RepeatSpec::repeater(vec![tile.clone()], std::sync::Arc::new(boundary));
    let RepeatKind::Repeater(spec) = &mut distorted.kind else { panic!("a Repeater") };
    spec.distorted = true;
    spec.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects: vec![offset] }));
    let cases = [
        ("grid", RepeatSpec::grid(vec![tile.clone()], 5.0, 5.0)),
        ("radial", RepeatSpec::radial(vec![tile], 5, Some(60.0))),
        ("Repeater", distorted),
    ];
    for (what, spec) in cases {
        let mut d = Document::new(200.0, 200.0);
        let l = d.layers[0].id;
        d.insert(Some(l), 0, Node::new(NodeId(102), NodeKind::Repeat(spec))).unwrap();
        let s = export(&d, &ExportOptions::default());
        let ids = ids(&s);
        assert_eq!(ids.len(), ids.iter().collect::<HashSet<_>>().len(), "{what}: {ids:?}");
        assert!(ids.contains(&"Tile".to_string()) && ids.contains(&"Tile-2".to_string()), "{what}: {ids:?}");
    }
}

/// Generated def ids count up from 1 and step over numbers an object name already took, also
/// when thousands of them are written.
#[test]
fn generated_ids_count_up_past_taken_names() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    for name in ["linear-gradient-2", "linear-gradient-4"] {
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art());
        n.name = Some(name.into());
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    let count = 3000;
    for i in 0..count {
        let stops = vec![
            GradientStop::new(0.0, Color::rgb((i % 50) as f32 / 255.0, (i / 50) as f32 / 255.0, 0.0)),
            GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0)),
        ];
        let g = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), Appearance::basic(g, Paint::None, 0.0));
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    for object_ids in [ObjectIds::LayerNames, ObjectIds::Unique] {
        let s = export(&d, &ExportOptions { object_ids, ..Default::default() });
        let all = ids(&s);
        assert_eq!(all.len(), all.iter().collect::<HashSet<_>>().len(), "unique ids");
        let prefix = all.iter().find_map(|i| i.find("Layer_1").map(|at| i[..at].to_string())).unwrap();
        let numbers: Vec<usize> =
            all.iter().filter_map(|i| i.strip_prefix(&format!("{prefix}linear-gradient-"))).map(|n| n.parse().unwrap()).collect();
        assert_eq!(numbers.len(), count + 2, "the two named objects and every gradient");
        let mut gradients: Vec<usize> = numbers.into_iter().filter(|n| *n != 2 && *n != 4).collect();
        gradients.sort_unstable();
        let want: Vec<usize> = [1, 3].into_iter().chain(5..count + 3).collect();
        assert_eq!(gradients, want);
    }
}

#[test]
fn label_attributes_name_objects() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" xmlns:serif="http://www.serif.com/" width="100" height="100">
        <g id="layer1" inkscape:label="Background">
            <rect id="r1" data-name="Sky box" x="0" y="0" width="10" height="10"/>
            <rect id="r2" serif:id="Sun disc" x="20" y="0" width="10" height="10"/>
            <rect id="r3" aria-label="Badge" x="40" y="0" width="10" height="10"/>
            <rect id="plain" x="60" y="0" width="10" height="10"/>
        </g>
    </svg>"##;
    let d = import(svg).unwrap();
    assert_eq!(d.layers[0].name.as_deref(), Some("Background"));
    assert_eq!(names(&d), ["Background", "Sky box", "Sun disc", "Badge", "plain"]);
}

#[test]
fn unique_ids_differ_when_only_gradient_stops_differ() {
    let make_doc = |stop_color: Color| {
        let mut d = Document::new(200.0, 200.0);
        d.title = "Identical Structure".into();
        let l = d.layers[0].id;
        let stops = vec![GradientStop::new(0.0, stop_color), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
        let g = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), Appearance::basic(g, Paint::None, 0.0));
        d.insert(Some(l), usize::MAX, n).unwrap();
        d
    };

    let opts = ExportOptions { object_ids: ObjectIds::Unique, ..Default::default() };
    let svg1 = export(&make_doc(Color::rgb(1.0, 0.0, 0.0)), &opts);
    let svg2 = export(&make_doc(Color::rgb(0.0, 1.0, 0.0)), &opts);

    let ids1 = ids(&svg1);
    let ids2 = ids(&svg2);
    assert!(!ids1.is_empty() && !ids2.is_empty());
    assert!(ids1.iter().all(|id| !ids2.contains(id)), "IDs must not collide: {ids1:?} vs {ids2:?}");
}

/// Ruler guides on each layer, named as a layer and an object above them are, with a URL, are not
/// written: the SVG is the same as without them, with every kind of object id.
#[test]
fn ruler_guides_are_not_written_and_take_no_id() {
    let plain = doc("a", 0.0);
    let mut guided = plain.clone();
    for (i, (l, name)) in [(guided.layers[0].id, "Top & Front"), (guided.layers[1].id, "Logo mark (v2)")].into_iter().enumerate() {
        let mut g = Node::new(guided.alloc_id(), vectorcraft_doc::NodeKind::RulerGuide { vertical: i == 0, pos: 30.0, angle: 0.0, artboard: None });
        g.name = Some(name.into());
        g.edit_attrs(|a| a.url = "https://example.com/".into());
        guided.insert(Some(l), usize::MAX, g).unwrap();
    }
    for object_ids in [ObjectIds::LayerNames, ObjectIds::Minimal, ObjectIds::Unique] {
        let opts = ExportOptions { object_ids, ..Default::default() };
        assert_eq!(export(&guided, &opts), export(&plain, &opts), "{object_ids:?}");
    }
}

/// Some objects are written as several elements with the same object behind them: the pieces of a
/// bent image, the parts an effect makes. An id must be unique in a document, so the first element
/// has it. One of the others that has the name itself gets an id of its own, so it keeps the name.
#[test]
fn an_object_written_in_several_elements_has_its_id_once() {
    use craft_geom::Affine;
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};
    let white =
        craft_image_codecs::Image::from_raw(1, 1, craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, vec![255]).unwrap();
    let png = craft_image_codecs::encode(&white, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    for masked in [false, true] {
        let mut d = doc("a", 0.0);
        d.images.insert("pic".into(), ImageBlob::png(png.clone()));
        let im =
            ImageObject { key: "pic".into(), width: 1, height: 1, xf: Affine::scale(50.0), link: None, placement: Default::default(), pixels: None };
        let mut photo = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im.clone())));
        photo.name = Some("Photo".into());
        let bent = vectorcraft_doc::live::mesh_warp_image(&photo, &im, &|p| p, 3, false, masked);
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, bent).unwrap();
        let s = export(&d, &ExportOptions::default());
        let found = ids(&s);
        assert_eq!(found.iter().filter(|id| *id == "Photo").count(), 1, "masked {masked}: {s}");
        assert_eq!(found.len(), found.iter().collect::<HashSet<_>>().len(), "masked {masked}: {found:?}");
        assert_eq!(names(&import(&s).unwrap()).iter().filter(|n| *n == "Photo").count(), 1, "masked {masked}: the image, not each piece");
    }

    // Parts that are copies of the object, name included.
    let mut d = doc("a", 0.0);
    let mark = d.layers[0].children().unwrap()[0].clone();
    let layer = d.layers[0].id;
    let pair = Node::group(d.alloc_id(), vec![mark.clone(), mark]);
    d.insert(Some(layer), 0, pair).unwrap();
    let s = export(&d, &ExportOptions::default());
    let found = ids(&s);
    assert_eq!(found.len(), found.iter().collect::<HashSet<_>>().len(), "{found:?}");
    assert_eq!(names(&import(&s).unwrap()).iter().filter(|n| *n == "Logo mark (v2)").count(), 3, "{s}");
}
