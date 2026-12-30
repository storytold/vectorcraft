//! Pictures of art that can hold plug-in effects are made again when a plug-in is installed or removed.

use craft::ui::primitives::textures::{ThumbRequest, ThumbSource as _};
use std::sync::Arc;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeId, Symbol};
use vectorcraft_plugins::{registry, steady::steady_plugins, wat as tpl};

use super::layers::{NodeThumb, NodeThumbs};
use super::symbols::document_symbols;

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
