//! Pictures of art that can hold plug-in effects are made again when a plug-in is installed or removed, and pictures of
//! any art when the canvas shows pure CMYK black in another way.

use craft::ui::primitives::textures::{ThumbRender, ThumbRequest, ThumbSource as _};
use std::sync::Arc;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeId, Symbol};
use vectorcraft_plugins::{registry, steady::steady_plugins, wat as tpl};
use vectorcraft_ui_dialogs::caches::ArtboardThumbsCache;
use vectorcraft_ui_dialogs::export_for_screens::cached_artboard_thumb;
use vectorcraft_ui_dialogs::panels::symbols::{SymbolPictures, SymbolThumb};

use super::layers::{NodeThumb, NodeThumbs};
use super::symbols::document_symbols;
use crate::testing::{black_on_screen, in_own_process};

/// The Symbols panel's key of a symbol and the Layers and Links panels' revision of a row change with the set of plug-ins,
/// while the document stays as it is. The keys stay the same while the plug-ins do.
#[test]
fn a_plugin_installed_or_removed_makes_the_pictures_of_art_again() {
    let _steady = steady_plugins();
    let square = |id: u64| {
        let r = craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0);
        Node::path(NodeId(id), craft_geom::shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
    };
    let mut doc = Document::new(100.0, 100.0);
    doc.symbols.push(Symbol { name: "Badge".into(), art: Arc::new(square(900)), dynamic: false });
    let doc = Arc::new(doc);
    let row = Arc::new(square(901));
    let request = ThumbRequest::for_cell(24.0, 1.0);
    let keys = || {
        let rows = NodeThumbs::new(&doc, |_| Some(row.clone()));
        let symbol = document_symbols(&doc, 1).key("Badge").expect("the document has the symbol");
        (symbol, rows.revision(&NodeThumb { uid: 1, node: NodeId(901) }, &request))
    };
    let before = keys();
    assert_eq!(keys(), before, "the same plug-ins keep the pictures");
    let id = "test.ui.picture.key";
    let effect = tpl::module(&tpl::manifest(id, "effect", "{}"), tpl::ECHO, "", 1);
    registry::install_bytes(&wat::parse_str(effect).unwrap()).unwrap();
    let installed = keys();
    assert!(registry::remove(id));
    let removed = keys();
    for (when, a, b) in [("installed", &before, &installed), ("removed", &installed, &removed)] {
        assert_ne!(a.0, b.0, "the symbol's thumbnail, plug-in {when}");
        assert_ne!(a.1, b.1, "the row's thumbnail, plug-in {when}");
    }
}

/// The Symbols panel's pictures show pure CMYK black as the canvas does.
#[test]
fn a_symbols_picture_follows_the_black_on_screen() {
    if !in_own_process("panels::tests_picture_key::a_symbols_picture_follows_the_black_on_screen") {
        return;
    }
    let mut doc = black_on_screen::page();
    let art = doc.layers[0].children().unwrap()[0].clone();
    doc.symbols.push(Symbol { name: "Badge".into(), art, dynamic: false });
    let (doc, request) = (Arc::new(doc), ThumbRequest::for_cell(20.0, 1.0));
    black_on_screen::assert_followed(|| {
        let keys = document_symbols(&doc, 1);
        let symbol = SymbolThumb::Symbol { key: keys.key("Badge").expect("the document has the symbol") };
        let pictures = SymbolPictures { doc: &doc, keys: &keys, name: "Badge" };
        (pictures.revision(&symbol, &request), pictures.render(&symbol, &request))
    });
}

/// The rows of the Layers and Links panels show pure CMYK black as the canvas does, also a row of many objects, which
/// another thread draws.
#[test]
fn a_rows_picture_follows_the_black_on_screen() {
    if !in_own_process("panels::tests_picture_key::a_rows_picture_follows_the_black_on_screen") {
        return;
    }
    let (doc, request) = (Arc::new(black_on_screen::page()), ThumbRequest::for_cell(20.0, 1.0));
    let square = doc.layers[0].children().unwrap()[0].clone();
    let many = Arc::new(Node::group(NodeId(900), vec![square.clone(); 300]));
    for (row, later) in [(square, false), (many, true)] {
        let key = NodeThumb { uid: 1, node: row.id };
        black_on_screen::assert_followed(|| {
            let rows = NodeThumbs::new(&doc, |_| Some(row.clone()));
            let picture = rows.render(&key, &request);
            assert_eq!(matches!(picture, ThumbRender::Later(_)), later, "drawn on another thread");
            (rows.revision(&key, &request), picture)
        });
    }
}

/// The thumbnails of the artboards show pure CMYK black as the canvas does.
#[test]
fn an_artboards_picture_follows_the_black_on_screen() {
    if !in_own_process("panels::tests_picture_key::an_artboards_picture_follows_the_black_on_screen") {
        return;
    }
    let doc = black_on_screen::page();
    let ctx = egui::Context::default();
    let drawing = (1, 1);
    let mut cache: Option<ArtboardThumbsCache> = None;
    let [rich, accurate] = [true, false].map(|rich| {
        black_on_screen::choose(rich);
        let first = cached_artboard_thumb(&doc, drawing, &ctx, 0, &mut cache).unwrap();
        let second = cached_artboard_thumb(&doc, drawing, &ctx, 0, &mut cache).unwrap();
        assert_eq!(first.id(), second.id(), "the same choice keeps the texture");
        first
    });
    assert_ne!(rich.id(), accurate.id(), "the other choice creates a texture");
    let mut delta = ctx.tex_manager().write().take_delta();
    let [rich_pixel, accurate_pixel] = [rich.id(), accurate.id()].map(|id| {
        let upload = delta.set.get(&id).and_then(|uploads| uploads.last()).expect("the texture was uploaded");
        let egui::ImageData::Color(image) = &upload.image;
        let [w, h] = image.size;
        image.pixels[h / 2 * w + w / 2]
    });
    delta.clear();
    assert_eq!(rich_pixel, egui::Color32::BLACK, "RGB black");
    let ink = Color::cmyk(0.0, 0.0, 0.0, 1.0).to_rgba8(1.0);
    let off = accurate_pixel.to_array().into_iter().zip(ink).map(|(shown, ink)| shown.abs_diff(ink)).max();
    assert!(off.is_some_and(|off| off <= 1), "ink: {accurate_pixel:?}");
}
