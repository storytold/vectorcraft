//! Overprinting brush strokes and pattern fills in the editing data: the art that each is drawn as.

use std::collections::BTreeSet;
use std::sync::Arc;

use craft_geom::{Affine, Rect, shapes};
use vectorcraft_brush::{Brush, BrushKind, Colorization, Scatter};
use vectorcraft_color::swatch::Swatch;
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::pattern::{PatternDef, TileType};
use vectorcraft_doc::{AppearanceItem, Document, FillLayer, ImageBlob, Node, NodeKind, OpacityMask, StrokeLayer, Symbol, TextObject};

use super::{
    as_tiles, colorized_image, export_ai_editing, group, image_node, instance, linked, opts, painted, program, put, read_back, rgb_png, square,
    style, text_node, writer,
};
use crate::brush_samples::{brushed, with_nibs};

const RED: Color = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
const BLUE: Color = Color::Rgb { r: 0.0, g: 0.0, b: 1.0 };

/// Which of red and blue some object of the editing data `program` fills with overprint on.
fn overprinting_fills(program: &str) -> BTreeSet<&'static str> {
    let lines: Vec<&str> = program.lines().map(|line| line.strip_prefix("%_").unwrap_or(line)).collect();
    let fills = lines.windows(2).filter(|pair| pair[1] == "1 O");
    fills
        .filter_map(|pair| match pair[0] {
            color if color.ends_with(" 1 0 0 Xa") => Some("red"),
            color if color.ends_with(" 0 0 1 Xa") => Some("blue"),
            _ => None,
        })
        .collect()
}

/// A document with one stroke of the brush `Stamps`, whose art is a red square beside an instance of a
/// symbol of a blue one, drawn as `kind` makes it of that art.
fn stamped(kind: impl Fn(Node) -> BrushKind, overprint: bool, blend: BlendMode) -> Document {
    let mut doc = with_nibs(&[]);
    let blue = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0), BLUE);
    doc.symbols.push(Symbol { dynamic: false, name: "Blue".into(), art: Arc::new(blue) });
    let red = square(&mut doc, Rect::new(20.0, 0.0, 30.0, 10.0), RED);
    let placed = instance(&mut doc, "Blue", Affine::IDENTITY);
    let art = group(&mut doc, vec![red, placed], false);
    put_stamp(&mut doc, kind(art), overprint, blend);
    doc
}

/// Adds a brushed stroke with the given overprint and blend mode.
fn put_stamp(doc: &mut Document, kind: BrushKind, overprint: bool, blend: BlendMode) {
    vectorcraft_brush::store(doc, &[Brush { name: "Stamps".into(), kind }]);
    let mut node = brushed(doc, "Stamps", 20.0);
    let stroke = node.appearance.stroke_mut().unwrap();
    (stroke.overprint, stroke.blend) = (overprint, blend);
    put(doc, node);
}

/// The Scatter brush of `art`.
fn scatter(art: Node) -> BrushKind {
    BrushKind::Scatter(Scatter { art, spacing: (50.0, 50.0), colorization: Colorization::None, ..Default::default() })
}

/// The art that the brush of an overprinting stroke in Normal mode draws overprints, that of the symbols in
/// it too. A stroke that knocks out, or in a blending mode, leaves the art as it is.
#[test]
fn brush_art_overprints_with_its_stroke() {
    for (overprint, blend, marked) in [(true, BlendMode::Normal, true), (false, BlendMode::Normal, false), (true, BlendMode::Multiply, false)] {
        let expected = if marked { BTreeSet::from(["blue", "red"]) } else { BTreeSet::new() };
        assert_eq!(overprinting_fills(&program(&stamped(scatter, overprint, blend))), expected, "overprint {overprint}, {blend:?}");
    }
}

/// The brush art of a stroke is read back with the overprint of the stroke.
#[test]
fn brush_art_is_read_back_with_the_overprint_of_its_stroke() {
    for overprint in [true, false] {
        let mut found = BTreeSet::new();
        read_back(&stamped(scatter, overprint, BlendMode::Normal)).walk(|n| {
            found.extend(n.appearance.items.iter().filter(|i| i.visible() && !i.paint().is_none()).map(AppearanceItem::overprint));
        });
        assert_eq!(found, BTreeSet::from([overprint]));
    }
}

/// Type in a scatter stamp takes the overprint of its stroke in Normal mode.
#[test]
fn type_in_a_scatter_stamp_takes_its_strokes_overprint_in_normal_mode() {
    for (overprint, blend, expected) in [(true, BlendMode::Normal, true), (false, BlendMode::Normal, false), (true, BlendMode::Multiply, false)] {
        let mut doc = with_nibs(&[]);
        let mut fill = style(24.0, RED);
        fill.overprint_fill = false;
        let text = TextObject::point((0.0, 24.0).into(), "A", fill);
        let art = text_node(&mut doc, text);
        put_stamp(&mut doc, scatter(art), overprint, blend);
        let mut found = BTreeSet::new();
        read_back(&doc).walk(|n| {
            if let NodeKind::Text(text) = &n.kind {
                found.extend(text.runs.iter().map(|run| run.style.overprint_fill));
            }
        });
        assert_eq!(found, BTreeSet::from([expected]), "overprint {overprint}, {blend:?}");
    }
}

/// A colorized image in a scatter stamp takes the overprint of its stroke.
#[test]
fn a_colorized_image_in_a_scatter_stamp_takes_its_strokes_overprint() {
    for overprint in [true, false] {
        let mut doc = with_nibs(&[]);
        doc.swatches.push(Swatch { name: "Red Ink".into(), paint: Paint::solid(RED), global: true, spot: true });
        let art = colorized_image(&mut doc, &[(0, 255), (128, 255), (255, 255)], 3, linked("Red Ink", RED, 1.0), false);
        put_stamp(&mut doc, scatter(art), overprint, BlendMode::Normal);
        let warnings = export_ai_editing(&doc, &opts()).unwrap().warnings;
        assert!(!warnings.contains(&writer::BRUSH_ART_KNOCKS_OUT.to_owned()), "{warnings:?}");
        let mut found = BTreeSet::new();
        read_back(&doc).walk(|n| {
            if matches!(n.kind, NodeKind::Image(_))
                && let Some(Paint::Solid { swatch: Some(swatch), .. }) = n.extras().colorize.as_deref()
                && swatch == "Red Ink"
            {
                found.insert(n.extras().colorize_overprint);
            }
        });
        assert_eq!(found, BTreeSet::from([overprint]));
    }
}

/// An uncolorized scatter image warns when its stroke overprints.
#[test]
fn an_uncolorized_image_in_an_overprinting_scatter_stamp_warns() {
    for overprint in [true, false] {
        let mut doc = with_nibs(&[]);
        let art = image_node(&mut doc, ImageBlob::png(rgb_png()), (3, 2), Affine::scale(10.0), None);
        put_stamp(&mut doc, scatter(art), overprint, BlendMode::Normal);
        let warnings = export_ai_editing(&doc, &opts()).unwrap().warnings;
        assert_eq!(warnings.contains(&writer::BRUSH_ART_KNOCKS_OUT.to_owned()), overprint, "{warnings:?}");
    }
}

/// An opacity mask keeps its own overprint while the art around it takes the stroke's overprint.
#[test]
fn a_scatter_stamps_mask_keeps_its_own_overprint() {
    let mut doc = with_nibs(&[]);
    let before = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0), RED);
    let center = Rect::new(10.0, 0.0, 20.0, 10.0);
    let mut masked = square(&mut doc, center, Color::BLACK);
    let mask = square(&mut doc, center, RED);
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, false)));
    let after = square(&mut doc, Rect::new(20.0, 0.0, 30.0, 10.0), BLUE);
    let art = group(&mut doc, vec![before, masked, after], false);
    put_stamp(&mut doc, scatter(art), true, BlendMode::Normal);
    let mut fills = BTreeSet::new();
    let mut masks = BTreeSet::new();
    read_back(&doc).walk(|n| {
        if let Some(fill) = n.appearance.fill() {
            match fill.paint.color() {
                Some(color) if color == RED => {
                    fills.insert(("red", fill.overprint));
                }
                Some(color) if color == BLUE => {
                    fills.insert(("blue", fill.overprint));
                }
                _ => {}
            }
        }
        if let Some(mask) = &n.extras().mask {
            mask.art.walk(&mut |art| {
                if let Some(fill) = art.appearance.fill() {
                    masks.insert(fill.overprint);
                }
            });
        }
    });
    assert_eq!(fills, BTreeSet::from([("red", true), ("blue", true)]));
    assert_eq!(masks, BTreeSet::from([false]));
}

/// A document with one shape painted `item` with the pattern `Bricks`: a red square, and a blue one whose
/// corner is at (`at`, `at`) of the tile.
fn bricks(at: f64, item: impl Fn(Paint) -> AppearanceItem) -> Document {
    let mut doc = Document::new(200.0, 100.0);
    let red = square(&mut doc, Rect::new(2.0, 2.0, 12.0, 12.0), RED);
    let blue = square(&mut doc, Rect::new(at, at, at + 10.0, at + 10.0), BLUE);
    let mut def = PatternDef::new("Bricks", vec![Arc::new(red), Arc::new(blue)]);
    (def.tile, def.tile_type) = (Rect::new(0.0, 0.0, 40.0, 40.0), TileType::BrickByRow { offset: 0.5 });
    doc.patterns.push(def);
    let paint = item(Paint::Pattern { pattern: "Bricks".into(), xf: Affine::IDENTITY });
    let n = painted(&mut doc, shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 80.0)), vec![paint]);
    put(&mut doc, n);
    doc
}

/// The tiles of an overprinting pattern stroke in Normal mode overprint too, and those of one in a
/// blending mode keep their own settings.
#[test]
fn tiles_overprint_with_their_stroke_in_normal_mode() {
    for (blend, expected) in [(BlendMode::Normal, vec!["blue", "red"]), (BlendMode::Multiply, vec![])] {
        let doc = bricks(20.0, |paint| AppearanceItem::Stroke(StrokeLayer { overprint: true, blend, ..StrokeLayer::new(paint, 30.0) }));
        assert_eq!(as_tiles(|| overprinting_fills(&program(&doc))), BTreeSet::from_iter(expected), "{blend:?}");
    }
}

/// The tiles of an overprinting pattern fill written one by one overprint what is below the fill. An
/// object over another color of its tile knocks out, with a warning, so that the two don't mix.
#[test]
fn tiles_overprint_with_their_fill() {
    for (at, overprint, expected, warned) in [(20.0, true, vec!["blue", "red"], false), (20.0, false, vec![], false), (5.0, true, vec!["red"], true)]
    {
        let doc = bricks(at, |paint| AppearanceItem::Fill(FillLayer { overprint, ..FillLayer::new(paint) }));
        let (program, warnings) = as_tiles(|| (program(&doc), export_ai_editing(&doc, &opts()).unwrap().warnings));
        assert!(warnings.contains(&writer::PATTERNS.to_owned()), "{warnings:?}");
        assert_eq!(overprinting_fills(&program), BTreeSet::from_iter(expected), "blue at {at}, overprint {overprint}");
        assert_eq!(warnings.contains(&writer::TILES_KNOCK_OUT.to_owned()), warned, "blue at {at}: {warnings:?}");
    }
}
