//! Which incomplete effects in placed documents, symbols, pattern tiles, brushes and clip groups an export tells of.

use std::sync::Arc;

use craft_geom::{Affine, BezPath, PathData};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
use vectorcraft_doc::symbol_overrides::SymbolOverride;
use vectorcraft_doc::{Appearance, Document, Effect, LayerColor, Node, NodeKind, OpacityMask, Symbol};
use vectorcraft_render::effects::{EXTRUDE, INCOMPLETE_EFFECTS, new_effect};

use crate::tests_links::{Folder, open, save};
use crate::{NodeId, Session};

/// An effect that is not installed, which draws as nothing and is incomplete.
fn absent() -> Effect {
    Effect { id: "plugin.test.engine.exportabsent".into(), params: json!({}), visible: true }
}

fn new_document(width: f64) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": width, "height": 100})).unwrap();
    s
}

/// How often a PNG picture of the artboard tells of incomplete effects.
fn warnings(s: &mut Session) -> usize {
    warnings_of(s, "document.exportForWeb", &json!({"format": "png24"}))
}

/// How often the reply of `command` tells of incomplete effects.
fn warnings_of(s: &mut Session, command: &str, params: &Value) -> usize {
    let out = s.execute(command, params).unwrap();
    let told = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
    told.filter(|w| **w == INCOMPLETE_EFFECTS).count()
}

/// Places the center of the file at `path` at `x` across.
fn place(s: &mut Session, path: &str, x: f64) -> NodeId {
    NodeId(s.execute("file.place", &json!({"path": path, "at": [x, 50]})).unwrap()["ids"][0].as_u64().unwrap())
}

/// Saves a file of 100 by 100 pt at `path` with a square that has `effect` and a plain one at `beside`.
fn save_square(path: &str, effect: Effect, visible: bool, beside: f64) {
    let mut s = new_document(100.0);
    let square = super::rect(&mut s, 20.0, 20.0, 20.0, 20.0);
    super::rect(&mut s, beside, 20.0, 20.0, 20.0);
    s.edit("Set Up", |d, _| {
        let n = d.node_mut(square).unwrap();
        n.appearance.effects = vec![effect];
        n.visible = visible;
        Ok(())
    })
    .unwrap();
    s.execute("file.saveCopy", &json!({"path": path})).unwrap();
}

/// The art of a placed document counts in pictures, vector files and print jobs, also in a symbol and in another placed
/// document. A placed document whose file is gone shows its saved preview, which is an image without effects.
#[test]
fn an_export_tells_of_an_incomplete_effect_in_a_placed_document() {
    for (case, want) in [
        ("a complete effect", 0),
        ("an incomplete effect", 1),
        ("in a symbol", 1),
        ("in a placed document", 1),
        ("beside the artboard", 0),
        ("at 0% opacity", 0),
        ("of a hidden object", 0),
        ("in a file that is gone", 0),
    ] {
        let dir = Folder::new("picture-warning-placed");
        let file = dir.file("square.vectorcraft");
        let complete = new_effect("distort.transform", &json!({"moveH": 5})).unwrap();
        save_square(&file, if case == "a complete effect" { complete } else { absent() }, case != "of a hidden object", 60.0);
        let mut shown = file.clone();
        if case == "in a placed document" {
            let mut outer = new_document(100.0);
            place(&mut outer, &file, 50.0);
            shown = dir.file("outer.vectorcraft");
            outer.execute("file.saveCopy", &json!({"path": shown})).unwrap();
        }
        let mut s = new_document(200.0);
        // Every file holds this square, also where it holds nothing of the placed document.
        super::rect(&mut s, 170.0, 20.0, 20.0, 20.0);
        let placed = place(&mut s, &shown, if case == "beside the artboard" { 400.0 } else { 100.0 });
        match case {
            "in a symbol" => {
                s.execute("symbol.new", &json!({"ids": [placed.0], "name": "Card"})).unwrap();
            }
            "at 0% opacity" => {
                s.edit("Set Up", |d, _| {
                    d.node_mut(placed).unwrap().opacity = 0.0;
                    Ok(())
                })
                .unwrap();
            }
            "in a file that is gone" => {
                let parent = dir.file("parent.vectorcraft");
                save(&mut s, &parent);
                std::fs::remove_file(&file).unwrap();
                open(&mut s, &parent);
            }
            _ => {}
        }
        for (command, params) in [
            ("document.exportForWeb", json!({"format": "png24"})),
            ("document.export", json!({"format": "png", "artboard": 0})),
            ("document.export", json!({"format": "svg", "artboard": 0})),
            ("document.export", json!({"format": "eps", "useArtboards": true})),
            ("document.export", json!({"format": "dxf", "useArtboards": true})),
            ("document.export", json!({"format": "ai", "aiVersion": "7"})),
            ("document.exportPdf", json!({"compatibility": "1.7", "preserveEditing": false})),
            ("file.print", json!({"format": "pdf"})),
            ("file.print", json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}})),
            ("file.print", json!({"format": "postscript"})),
        ] {
            assert_eq!(warnings_of(&mut s, command, &params), want, "{case}, {command} {params}");
        }
    }
}

/// Adds a symbol "Pair" of a square with an incomplete effect at `x`, at `opacity`, and a plain square beside it.
fn add_pair(d: &mut Document, square: NodeId, other: NodeId, opacity: f32) {
    let mut members = [square, other].map(|id| d.remove(id).unwrap());
    let first = Arc::make_mut(&mut members[0]);
    first.appearance.effects = vec![absent()];
    first.opacity = opacity;
    let art = Arc::new(Node::group(d.alloc_id(), members.into()));
    d.symbols.push(Symbol { name: "Pair".into(), art, dynamic: true });
}

/// An instance of "Pair" that gives the square with the incomplete effect the opacity `changed`.
fn pair(id: NodeId, changed: Option<f32>) -> Node {
    let mut n = Node::new(id, NodeKind::SymbolInstance { symbol: "Pair".into(), xf: Affine::IDENTITY });
    if changed.is_some() {
        n.extras_mut().symbol_overrides.push(SymbolOverride { path: vec![0], opacity: changed, ..Default::default() });
    }
    n
}

/// An object in the art of a symbol counts when an instance draws it above 0% opacity, as the symbol has it or as the
/// instance changes it.
#[test]
fn a_picture_tells_of_an_incomplete_effect_in_a_symbol_only_where_an_instance_shows_the_object() {
    for (opacity, instances, want) in [
        (1.0, vec![None], 1),
        (0.0, vec![None], 0),
        (0.001, vec![None], 1),
        (0.0, vec![Some(0.5)], 1),
        (1.0, vec![Some(0.0)], 0),
        (1.0, vec![Some(0.0), None], 1),
        (0.0, vec![Some(0.0), None], 0),
    ] {
        let mut s = new_document(200.0);
        let [square, other] = [20.0, 100.0].map(|x| super::rect(&mut s, x, 20.0, 20.0, 20.0));
        s.edit("Set Up", |d, _| {
            add_pair(d, square, other, opacity);
            for changed in &instances {
                let n = pair(d.alloc_id(), *changed);
                d.insert(Some(d.layers[0].id), 0, n).unwrap();
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(warnings(&mut s), want, "opacity {opacity} in the symbol, {instances:?} in its instances");
    }
}

/// An object at 0% opacity in a pattern tile or an opacity mask draws nothing there.
#[test]
fn a_picture_does_not_tell_of_an_incomplete_effect_at_0_opacity_in_a_tile_or_a_mask() {
    for place in ["a tile", "a mask"] {
        for (opacity, want) in [(1.0, 1), (0.0, 0)] {
            let mut s = new_document(200.0);
            let [square, other, shown] = [20.0, 50.0, 40.0].map(|x| super::rect(&mut s, x, 20.0, 20.0, 20.0));
            s.edit("Set Up", |d, _| {
                let mut members = [square, other].map(|id| d.remove(id).unwrap());
                let first = Arc::make_mut(&mut members[0]);
                first.appearance.effects = vec![absent()];
                first.opacity = opacity;
                let art = Node::group(d.alloc_id(), members.into());
                if place == "a tile" {
                    d.patterns.push(PatternDef::new("Tile", vec![Arc::new(art)]));
                    d.node_mut(shown).unwrap().appearance = Appearance::basic(pattern_paint("Tile"), Paint::None, 0.0).into();
                } else {
                    d.node_mut(shown).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
                }
                Ok(())
            })
            .unwrap();
            assert_eq!(warnings(&mut s), want, "{place}, opacity {opacity}");
        }
    }
}

/// The art of a symbol instance and of a placed document in a group with a Transform effect counts where the group draws
/// it. It does not at 0% opacity.
#[test]
fn a_picture_tells_of_an_instance_or_a_placed_document_in_a_group_where_its_effect_draws_it() {
    let dir = Folder::new("picture-warning-group");
    let file = dir.file("square.vectorcraft");
    save_square(&file, absent(), true, 65.0);
    for kind in ["an instance", "a placed document"] {
        // How far the member is moved aside first, its opacity and how far the group moves it.
        for (aside, opacity, move_h, want) in [(400.0, 1.0, 5, 0), (400.0, 1.0, -350, 1), (0.0, 1.0, 5, 1), (0.0, 0.0, 5, 0)] {
            let mut s = new_document(200.0);
            // The long object shows on the artboard wherever the effect moves it.
            let long = super::rect(&mut s, 10.0, 60.0, 560.0, 20.0);
            let member = if kind == "an instance" {
                let [square, other] = [20.0, 60.0].map(|x| super::rect(&mut s, x + aside, 20.0, 20.0, 20.0));
                let mut id = NodeId(0);
                s.edit("Set Up", |d, _| {
                    add_pair(d, square, other, 1.0);
                    id = d.alloc_id();
                    d.insert(Some(d.layers[0].id), 0, pair(id, None)).unwrap();
                    Ok(())
                })
                .unwrap();
                id
            } else {
                place(&mut s, &file, aside + 50.0)
            };
            let group = s.execute("object.group", &json!({"ids": [long.0, member.0]})).unwrap()["id"].as_u64().unwrap();
            s.edit("Set Up", |d, _| {
                d.node_mut(member).unwrap().opacity = opacity;
                d.node_mut(NodeId(group)).unwrap().appearance.effects = vec![new_effect("distort.transform", &json!({"moveH": move_h})).unwrap()];
                Ok(())
            })
            .unwrap();
            assert_eq!(warnings(&mut s), want, "{kind}, {aside} pt aside, opacity {opacity}, moved by {move_h}");
        }
    }
}

/// A picture draws no stroke at weight 0, so the art of its brush and the symbols in that art do not count. A page printed
/// as a bitmap is such a picture. An object at 0% opacity in the art of a brush does not count either.
#[test]
fn a_picture_does_not_tell_of_an_incomplete_brush_that_draws_nothing() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind};

    let bitmap = json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}});
    for (width, opacity, in_symbol, want) in [
        (1.0, 1.0, false, 1),
        (0.001, 1.0, false, 1),
        (0.0, 1.0, false, 0),
        (1.0, 0.0, false, 0),
        (1.0, 1.0, true, 1),
        (0.0, 1.0, true, 0),
        (1.0, 0.0, true, 0),
    ] {
        let mut s = new_document(200.0);
        let [square, other, shown] = [20.0, 50.0, 100.0].map(|x| super::rect(&mut s, x, 20.0, 20.0, 20.0));
        s.edit("Set Up", |d, _| {
            add_pair(d, square, other, opacity);
            let art = if in_symbol { pair(d.alloc_id(), None) } else { Arc::unwrap_or_clone(d.symbols.pop().unwrap().art) };
            vectorcraft_brush::store(d, &[Brush { name: "Mark".into(), kind: BrushKind::Art(ArtBrush { art, ..Default::default() }) }]);
            let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), width);
            look.stroke_mut().unwrap().brush = Some("Mark".into());
            d.node_mut(shown).unwrap().appearance = look.into();
            Ok(())
        })
        .unwrap();
        let case = format!("weight {width}, opacity {opacity} in the brush, in a symbol: {in_symbol}");
        assert_eq!(warnings(&mut s), want, "{case}");
        assert_eq!(warnings_of(&mut s, "file.print", &bitmap), want, "{case}, a page printed as a bitmap");
    }
}

/// A scatter brush draws no stamp on a stroke of 1 pt, so an incomplete effect in its art does not count, also when the
/// document places another one. It counts on a longer stroke and in a group whose effect makes the stroke longer.
#[test]
fn an_export_does_not_tell_of_a_brush_that_its_stroke_is_too_short_to_draw() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    let dir = Folder::new("vector-warning-short-stroke");
    let file = dir.file("square.vectorcraft");
    save_square(&file, new_effect("distort.transform", &json!({"moveH": 5})).unwrap(), true, 60.0);

    for (length, want) in [(1, 0), (60, 1)] {
        let mut s = new_document(200.0);
        place(&mut s, &file, 50.0);
        let line = s.execute("shape.line", &json!({"x1": 120, "y1": 50, "x2": 120 + length, "y2": 50})).unwrap();
        let line = NodeId(line["id"].as_u64().unwrap());
        s.edit("Set Up", |d, _| {
            let square = shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0));
            let mut art = Node::path(NodeId(0), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            art.appearance.effects.push(absent());
            let brush = Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
            vectorcraft_brush::store(d, &[brush]);
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            look.stroke_mut().unwrap().brush = Some("Stamps".into());
            d.node_mut(line).unwrap().appearance = look.into();
            Ok(())
        })
        .unwrap();
        for params in [
            json!({"format": "png", "artboard": 0}),
            json!({"format": "svg", "artboard": 0}),
            json!({"format": "eps", "useArtboards": true}),
            json!({"format": "dxf", "useArtboards": true}),
        ] {
            assert_eq!(warnings_of(&mut s, "document.export", &params), want, "{length} pt, {params}");
        }
        let printed = json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}});
        assert_eq!(warnings_of(&mut s, "file.print", &printed), want, "{length} pt, printed as a bitmap");

        let group = NodeId(s.execute("object.group", &json!({"ids": [line.0]})).unwrap()["id"].as_u64().unwrap());
        s.edit("Set Up", |d, _| {
            d.node_mut(group).unwrap().appearance.effects =
                vec![Effect { id: "distort.transform".into(), params: json!({"scaleH": 400}), visible: true }];
            Ok(())
        })
        .unwrap();
        assert_eq!(warnings(&mut s), 1, "{length} pt, in a group that scales it");
    }
}

/// A plot and a drawing that writes strokes as lines hold no art of brushes, so an incomplete effect in that art does not
/// count, with a placed document and in one.
#[test]
fn an_export_of_plain_lines_does_not_tell_of_an_incomplete_brush() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind};

    let dir = Folder::new("picture-warning-lines");
    let [complete, brushed] = ["complete", "brushed"].map(|name| dir.file(&format!("{name}.vectorcraft")));
    save_square(&complete, new_effect("distort.transform", &json!({"moveH": 5})).unwrap(), true, 60.0);
    let mut source = new_document(200.0);
    let [square, other, shown] = [20.0, 50.0, 100.0].map(|x| super::rect(&mut source, x, 20.0, 20.0, 20.0));
    source
        .edit("Set Up", |d, _| {
            add_pair(d, square, other, 1.0);
            let art = Arc::unwrap_or_clone(d.symbols.pop().unwrap().art);
            vectorcraft_brush::store(d, &[Brush { name: "Mark".into(), kind: BrushKind::Art(ArtBrush { art, ..Default::default() }) }]);
            let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0);
            look.stroke_mut().unwrap().brush = Some("Mark".into());
            d.node_mut(shown).unwrap().appearance = look.into();
            Ok(())
        })
        .unwrap();
    source.execute("file.saveCopy", &json!({"path": brushed})).unwrap();
    let mut outer = new_document(200.0);
    place(&mut outer, &brushed, 100.0);
    place(&mut source, &complete, 150.0);
    for (case, s) in [("beside a placed document", &mut source), ("in a placed document", &mut outer)] {
        for (params, want) in [
            (json!({"format": "dxf", "useArtboards": true}), 1),
            (json!({"format": "dxf", "useArtboards": true, "preserve": "editability"}), 0),
            (json!({"format": "hpgl"}), 0),
        ] {
            assert_eq!(warnings_of(s, "document.export", &params), want, "{case}, {params}");
        }
    }
}

/// A version 7 `.ai` file can leave out the hidden objects that are not on a hidden layer. An incomplete effect of such an
/// object in a symbol on a visible layer then does not count, also when the file has a hidden layer.
#[test]
fn a_version_7_file_does_not_tell_of_an_incomplete_effect_that_it_leaves_out_of_a_symbol() {
    let dir = Folder::new("picture-warning-hidden-layer");
    let file = dir.file("square.vectorcraft");
    save_square(&file, new_effect("distort.transform", &json!({"moveH": 5})).unwrap(), true, 60.0);
    let mut s = new_document(200.0);
    let [square, other, noted] = [20.0, 50.0, 80.0].map(|x| super::rect(&mut s, x, 20.0, 20.0, 20.0));
    place(&mut s, &file, 150.0);
    s.edit("Set Up", |d, _| {
        let id = d.alloc_id();
        d.node_mut(square).unwrap().visible = false;
        add_pair(d, square, other, 1.0);
        d.insert(Some(d.layers[0].id), 0, pair(id, None)).unwrap();
        let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
        notes.visible = false;
        notes.children_mut().unwrap().push(d.remove(noted).unwrap());
        d.layers.push(Arc::new(notes));
        Ok(())
    })
    .unwrap();
    for (hidden, want) in [("layer", 1), ("omit", 0)] {
        let params = json!({"format": "ai", "aiVersion": "7", "hiddenObjects": hidden});
        assert_eq!(warnings_of(&mut s, "document.export", &params), want, "{params}");
    }
}

/// An object at 0% opacity in the art of a symbol counts when an instance in the art of a brush shows it.
#[test]
fn a_picture_tells_of_an_incomplete_effect_that_an_instance_in_a_brush_shows() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind};

    for (changed, want) in [(None, 0), (Some(0.5), 1)] {
        let mut s = new_document(200.0);
        let [square, other, shown] = [20.0, 50.0, 100.0].map(|x| super::rect(&mut s, x, 20.0, 20.0, 20.0));
        s.edit("Set Up", |d, _| {
            add_pair(d, square, other, 0.0);
            let art = pair(d.alloc_id(), changed);
            vectorcraft_brush::store(d, &[Brush { name: "Mark".into(), kind: BrushKind::Art(ArtBrush { art, ..Default::default() }) }]);
            let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0);
            look.stroke_mut().unwrap().brush = Some("Mark".into());
            d.node_mut(shown).unwrap().appearance = look.into();
            Ok(())
        })
        .unwrap();
        assert_eq!(warnings(&mut s), want, "opacity {changed:?} from the instance in the brush");
    }
}

/// An instance that paints a stroke without paint or weight gives it a weight of 1 pt, so the art of its brush counts.
#[test]
fn a_picture_tells_of_an_incomplete_brush_on_a_stroke_that_an_instance_paints() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind};

    for (stroke, want) in [(None, 0), (Some(Paint::solid(Color::BLACK)), 1)] {
        let mut s = new_document(200.0);
        let [square, painted] = [20.0, 100.0].map(|x| super::rect(&mut s, x, 20.0, 20.0, 20.0));
        s.edit("Set Up", |d, _| {
            let mut art = Arc::unwrap_or_clone(d.remove(square).unwrap());
            art.appearance.effects = vec![absent()];
            vectorcraft_brush::store(d, &[Brush { name: "Mark".into(), kind: BrushKind::Art(ArtBrush { art, ..Default::default() }) }]);
            let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            look.stroke_mut().unwrap().brush = Some("Mark".into());
            let mut art = d.remove(painted).unwrap();
            Arc::make_mut(&mut art).appearance = look.into();
            d.symbols.push(Symbol { name: "Pair".into(), art, dynamic: true });
            let mut n = pair(d.alloc_id(), None);
            if stroke.is_some() {
                n.extras_mut().symbol_overrides.push(SymbolOverride { stroke: stroke.clone(), ..Default::default() });
            }
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(warnings(&mut s), want, "the stroke of the instance: {stroke:?}");
    }
}

/// An effect on the fill of an open path does not count when the document setup leaves that fill out.
#[test]
fn a_picture_does_not_tell_of_an_incomplete_effect_on_an_open_fill_that_is_left_out() {
    for (left_out, want) in [(false, 1), (true, 0)] {
        let mut s = new_document(200.0);
        s.edit("Set Up", |d, _| {
            d.setup.dont_fill_open_paths = left_out;
            let corner = PathData::from_bezpath(&BezPath::from_svg("M20 20 L60 20 L60 60").unwrap());
            let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 2.0);
            look.fill_mut().unwrap().effects = vec![absent()];
            let n = Node::path(d.alloc_id(), corner, look);
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(warnings(&mut s), want, "open fills left out: {left_out}");
    }
}

/// A 3D object in the base color of its library material shows none of its pattern, so the pattern does not count.
#[test]
fn a_picture_does_not_tell_of_an_incomplete_pattern_under_the_base_color_of_a_3d_object() {
    let plain = json!({"roughness": 0.6, "metallic": 0.2});
    let base = json!({"roughness": 0.6, "metallic": 0.2, "baseColor": [0.5, 0.2, 0.1, 1.0]});
    for (material, want) in [(plain, 1), (base, 0)] {
        let mut s = new_document(200.0);
        let [tile, solid] = [20.0, 100.0].map(|x| super::rect(&mut s, x, 20.0, 20.0, 20.0));
        s.edit("Set Up", |d, _| {
            let mut art = d.remove(tile).unwrap();
            Arc::make_mut(&mut art).appearance.effects = vec![absent()];
            d.patterns.push(PatternDef::new("Tile", vec![art]));
            let n = d.node_mut(solid).unwrap();
            n.appearance = Appearance::basic(pattern_paint("Tile"), Paint::None, 0.0).into();
            let params: Value = json!({"depth": 5, "render": {"mode": "rendered", "quality": "low"}, "material": material});
            n.appearance.effects = vec![new_effect(EXTRUDE, &params).unwrap()];
            Ok(())
        })
        .unwrap();
        assert_eq!(warnings(&mut s), want, "{material}");
    }
}

/// A member of a clip group counts where it touches the shape of the clipping path. The bounds of the path alone do not
/// show it. That is so with an effect on the group, too.
#[test]
fn a_picture_tells_of_an_incomplete_effect_inside_the_shape_of_a_clipping_path() {
    for moves in [false, true] {
        for (at, want) in [(15.0, 1), (40.0, 1), (75.0, 0)] {
            let mut s = new_document(200.0);
            let [shown, object] = [5.0, at].map(|at| super::rect(&mut s, at, at, 20.0, 20.0));
            s.edit("Set Up", |d, _| {
                d.node_mut(object).unwrap().appearance.effects = vec![absent()];
                let triangle = PathData::from_bezpath(&BezPath::from_svg("M0 0 L100 0 L0 100 Z").unwrap());
                let mut outline = Node::path(d.alloc_id(), triangle, Appearance::default());
                outline.set_clipping_path(true);
                let members = vec![Arc::new(outline), d.remove(shown).unwrap(), d.remove(object).unwrap()];
                let mut group = Node::group(d.alloc_id(), members);
                group.set_clips(true);
                if moves {
                    group.appearance.effects = vec![new_effect("distort.transform", &json!({"moveH": 5})).unwrap()];
                }
                d.insert(Some(d.layers[0].id), 0, group).unwrap();
                Ok(())
            })
            .unwrap();
            assert_eq!(warnings(&mut s), want, "a square at {at}, {at}, the group moves: {moves}");
        }
    }
}
