//! The warning of a raster export about a pattern fill that lacks repeats of its art. Art that an
//! effect, a symbol or a brush draws outside the tile shows from many instances of a small tile, and
//! past a limit the renderer places only those of the art's own box
//! ([`PatternDef::leaves_out_painted`]).

use craft_geom::Rect;
use vectorcraft_doc::{Document, Node, NodeKind, PatternDef};

use crate::cmd::fonts::tiled_patterns;

/// A raster export drew a pattern fill without some repeats of the art outside its tile.
pub(crate) const PATTERN_REPEATS_LEFT_OUT: &str = "a pattern fill is drawn without some repeats of its art: effects, symbols or brushes draw that art so far outside the small tile that all of its repeats would exceed the limit; move the art closer to the tile or make the tile larger";

/// [`PATTERN_REPEATS_LEFT_OUT`] when the art of `doc` that shows in `areas` (document space; `None`:
/// all of it) has such a fill. A symbol instance in an area counts with all of its art. Nothing is drawn
/// to tell.
pub(crate) fn repeats_left_out_warning(doc: &Document, areas: Option<&[Rect]>) -> Option<&'static str> {
    let doc = doc.without_edit_modes();
    let doc = doc.without_template_sublayers();
    let doc = doc.with_open_fills_hidden();
    let _reads = doc.nest_placed_reads();
    let brushed = vectorcraft_brush::with_placed_brushes(&doc);
    let (mounted, _) = brushed.with_bitmap_placed_art();
    let paints_outside = |def: &&PatternDef| def.art.iter().any(|a| a.visible && !paints_in_its_box(a));
    let suspects: Vec<&PatternDef> = mounted.patterns.iter().filter(paints_outside).collect();
    if suspects.is_empty() {
        return None;
    }
    let tiled = tiled_patterns(&mounted, areas);
    let symbols = mounted.symbol_boxes();
    let leaves_out = |def: &&PatternDef| {
        let shown: Vec<&Node> = def.art.iter().map(|a| &**a).filter(|a| a.visible).collect();
        def.leaves_out_painted(&vectorcraft_render::painted_art_boxes(&symbols, &shown))
    };
    let mut shown = suspects.into_iter().filter(|def| tiled.contains(&def.name));
    shown.find(leaves_out).map(|_| PATTERN_REPEATS_LEFT_OUT)
}

/// Whether `n` is made of paths alone, without an effect or a brush, so that it paints nothing outside
/// the box its pattern is tiled by.
fn paints_in_its_box(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. } | NodeKind::Layer { .. })
        && !vectorcraft_brush::has_brush(n)
        && !n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|item| item.effects())).any(|effect| effect.visible)
        && n.children().into_iter().flatten().all(|c| paints_in_its_box(c))
}

/// A page with an object at (10, 10) to (40, 40) that a pattern fills. The tile is 1 pt wide, and its art
/// has a shadow `offset` pt to the right of it and below it.
#[cfg(test)]
pub(crate) fn shadowed_tile_fill(offset: f64) -> (Document, vectorcraft_doc::NodeId) {
    use craft_geom::shapes;
    use std::sync::Arc;
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, NodeId};

    let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let tile = Rect::new(0.0, 0.0, 1.0, 1.0);
    let mut art = Node::path(NodeId(0), shapes::rectangle(tile), black.clone());
    let params = serde_json::json!({"x": offset, "y": offset, "blur": 0});
    art.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible: true });
    let mut def = PatternDef::new("Shadowed", vec![Arc::new(art)]);
    def.tile = tile;
    let mut doc = Document::new(50.0, 50.0);
    doc.patterns.push(def);
    let id = doc.alloc_id();
    let mut filled = Node::path(id, shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), black);
    filled.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Shadowed"));
    doc.insert(Some(doc.layers[0].id), 0, filled).unwrap();
    (doc, id)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::Affine;
    use serde_json::json;
    use vectorcraft_doc::color::Paint;
    use vectorcraft_doc::pattern::{MAX_TILE_DEPTH, pattern_paint};
    use vectorcraft_doc::{AppearanceItem, LayerColor, NodeId, Symbol};

    use super::*;

    /// A shadow this far from the 1 pt tile takes more than the 250,000 positions a period may have.
    const FAR: f64 = 1_000.0;

    /// The warning is for a fill that shows in the areas and whose art paints too far outside its tile.
    #[test]
    fn a_fill_warns_where_it_shows_and_lacks_repeats() {
        type Change<'a> = &'a dyn Fn(&mut Document, NodeId);
        let layer = |d: &mut Document, change: fn(&mut Node)| change(Arc::make_mut(&mut d.layers[0]));
        let nest = |d: &mut Document, id: NodeId, depth: u32| {
            let mut name = d.patterns[0].name.clone();
            let mut art = Node::clone(&d.patterns[0].art[0]);
            art.appearance.effects.clear();
            for level in 0..depth {
                art.id = d.alloc_id();
                art.appearance.set_fill(pattern_paint(&name));
                name = format!("Outer {level}");
                d.patterns.push(PatternDef::new(&name, vec![Arc::new(art.clone())]));
            }
            d.node_mut(id).unwrap().appearance.set_fill(pattern_paint(&name));
        };
        let rows: [(&str, f64, Change<'_>, bool); _] = [
            ("a far shadow", FAR, &|_, _| (), true),
            (
                "a fill scaled to zero on one axis",
                FAR,
                &|d, id| {
                    let pattern = d.patterns[0].name.clone();
                    d.node_mut(id).unwrap().appearance.set_fill(Paint::Pattern { pattern, xf: Affine::scale_non_uniform(0.0, 1.0) });
                },
                false,
            ),
            ("a far shadow at the stand-in depth", FAR, &|d, id| nest(d, id, MAX_TILE_DEPTH), false),
            ("a far shadow in the deepest drawn tile", FAR, &|d, id| nest(d, id, MAX_TILE_DEPTH - 1), true),
            ("a near shadow", 2.0, &|_, _| (), false),
            ("no shadow", FAR, &|d, _| Arc::make_mut(&mut d.patterns[0].art[0]).appearance.effects.clear(), false),
            ("a shadow that is switched off", FAR, &|d, _| Arc::make_mut(&mut d.patterns[0].art[0]).appearance.effects[0].visible = false, false),
            ("hidden art in the tile", FAR, &|d, _| Arc::make_mut(&mut d.patterns[0].art[0]).visible = false, false),
            (
                "a far shadow on a template sublayer in the tile",
                FAR,
                &|d, _| {
                    let shadowed = d.patterns[0].art[0].clone();
                    let mut plain = Node::clone(&shadowed);
                    plain.id = NodeId(1);
                    plain.appearance.effects.clear();
                    let mut shadow = shadowed.appearance.effects[0].clone();
                    shadow.params = json!({"x": 2, "y": 2, "blur": 0});
                    let mut sublayer = Node::layer(NodeId(2), "Template", LayerColor::Preset(0));
                    if let NodeKind::Layer { template, children, .. } = &mut sublayer.kind {
                        *template = true;
                        children.push(shadowed);
                    }
                    let mut art = Node::layer(NodeId(3), "Tile", LayerColor::Preset(0));
                    art.children_mut().unwrap().extend([Arc::new(plain), Arc::new(sublayer)]);
                    art.appearance.effects.push(shadow);
                    d.patterns[0].art = vec![Arc::new(art)];
                },
                false,
            ),
            (
                "a far shadow in a symbol in the tile",
                FAR,
                &|d, _| {
                    let art = d.patterns[0].art[0].clone();
                    d.symbols.push(Symbol { name: "Mark".into(), art, dynamic: false });
                    let instance = NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY };
                    d.patterns[0].art = vec![Arc::new(Node::new(NodeId(0), instance))];
                },
                true,
            ),
            ("a hidden object", FAR, &|d, id| d.node_mut(id).unwrap().visible = false, false),
            (
                "a guide",
                FAR,
                &|d, id| {
                    if let NodeKind::Path { guide, .. } = &mut d.node_mut(id).unwrap().kind {
                        *guide = true;
                    }
                },
                false,
            ),
            ("a hidden layer", FAR, &|d, _| layer(d, |l| l.visible = false), false),
            ("an object at 0% opacity", FAR, &|d, id| d.node_mut(id).unwrap().opacity = 0.0, false),
            (
                "a fill at 0% opacity",
                FAR,
                &|d, id| {
                    for item in &mut d.node_mut(id).unwrap().appearance.items {
                        if let AppearanceItem::Fill(fill) = item {
                            fill.opacity = 0.0;
                        }
                    }
                },
                false,
            ),
            (
                "a template layer",
                FAR,
                &|d, _| {
                    layer(d, |l| {
                        if let NodeKind::Layer { template, .. } = &mut l.kind {
                            *template = true;
                        }
                    });
                },
                false,
            ),
            ("a pattern that fills nothing", FAR, &|d, id| drop(d.remove(id).unwrap()), false),
        ];
        let page = Rect::new(0.0, 0.0, 50.0, 50.0);
        for (what, offset, change, warns) in rows {
            let (mut doc, id) = shadowed_tile_fill(offset);
            change(&mut doc, id);
            let expected = warns.then_some(PATTERN_REPEATS_LEFT_OUT);
            assert_eq!(repeats_left_out_warning(&doc, Some(&[page])), expected, "{what}");
            assert_eq!(repeats_left_out_warning(&doc, None), expected, "{what}, the whole document");
        }
        let (doc, _) = shadowed_tile_fill(FAR);
        assert_eq!(repeats_left_out_warning(&doc, Some(&[Rect::new(0.0, 0.0, 8.0, 50.0)])), None, "beside the object");
        assert_eq!(repeats_left_out_warning(&doc, Some(&[Rect::new(0.0, 0.0, 15.0, 50.0)])), Some(PATTERN_REPEATS_LEFT_OUT), "over its edge");

        let (mut doc, id) = shadowed_tile_fill(FAR);
        let mut outside = doc.node(id).unwrap().clone();
        outside.id = doc.alloc_id();
        outside.transform(Affine::translate((25.0, 0.0)), false);
        doc.insert(Some(doc.layers[0].id), 1, outside).unwrap();
        nest(&mut doc, id, MAX_TILE_DEPTH);
        let area = Rect::new(0.0, 0.0, 30.0, 50.0);
        assert_eq!(repeats_left_out_warning(&doc, Some(&[area])), None, "only the stand-in shows in the area");
        assert_eq!(repeats_left_out_warning(&doc, None), Some(PATTERN_REPEATS_LEFT_OUT), "the direct fill shows in the whole document");
    }

    #[test]
    fn a_fill_in_a_placed_document_warns() {
        use crate::tests_links::{Folder, place, session, write};

        let dir = Folder::new("placed-pattern-repeats");
        let path = dir.file("tile.vectorcraft");
        let (file, _) = shadowed_tile_fill(FAR);
        write(&path, &vectorcraft_format::save_file(&file));
        let mut s = session();
        place(&mut s, &path);
        let doc = &s.doc().unwrap().doc;
        let page = Rect::new(0.0, 0.0, 400.0, 300.0);
        assert_eq!(repeats_left_out_warning(doc, Some(&[page])), Some(PATTERN_REPEATS_LEFT_OUT));
    }

    /// Each raster file gives the warning once. A fill with all of its repeats, and one on a hidden
    /// object, give none.
    #[test]
    fn raster_exports_tell_once_that_a_pattern_fill_lacks_repeats() {
        let (far, id) = shadowed_tile_fill(FAR);
        let (near, _) = shadowed_tile_fill(2.0);
        let mut hidden = far.clone();
        hidden.node_mut(id).unwrap().visible = false;
        for format in ["png", "jpg", "tiff", "webp", "psd"] {
            let told = [&far, &near, &hidden].map(|doc| {
                let encoded = super::super::encode_all(doc, format, &json!({})).unwrap();
                encoded.warnings.iter().filter(|w| *w == PATTERN_REPEATS_LEFT_OUT).count()
            });
            assert_eq!(told, [1, 0, 0], "{format}");
        }
    }

    /// An artboard of 50.6 pt gives a picture of 51 pixels at 72 ppi, and one of 50.4 pt gives 50. A fill
    /// counts when it starts before the last pixel ends, in a file and in a picture drawn as a PNG export.
    #[test]
    fn a_raster_export_counts_the_fills_up_to_its_last_whole_pixel() {
        let count_of = |warnings: &[String]| warnings.iter().filter(|w| *w == PATTERN_REPEATS_LEFT_OUT).count();
        for (width, left, count) in [(50.6, 50.8, 1), (50.6, 51.2, 0), (50.4, 49.8, 1), (50.4, 50.2, 0)] {
            let (mut doc, id) = shadowed_tile_fill(FAR);
            doc.artboards[0].rect = Rect::new(0.0, 0.0, width, 50.0);
            doc.node_mut(id).unwrap().transform(Affine::translate((left - 10.0, 0.0)), false);
            for format in ["png", "psd"] {
                let encoded = super::super::encode_all(&doc, format, &json!({"ppi": 72})).unwrap();
                assert_eq!(count_of(&encoded.warnings), count, "{format}, {width} pt wide, a fill from {left} pt");
            }
            let (_, warnings) = crate::cmd::rasterfx::with_png_export_warnings(&doc, Default::default(), 0, 1.0, None, |_| ());
            assert_eq!(count_of(&warnings), count, "a picture, {width} pt wide, a fill from {left} pt");
        }
    }
}
