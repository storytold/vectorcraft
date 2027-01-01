//! [`DefinitionsKey`]: the version of what the art of a document draws by name.

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Weak};

use vectorcraft_brush::serde_json::{Map, Value};
use vectorcraft_doc::{Document, Node, Shared};

/// The definitions and options of a document that its objects draw with without holding them: symbols, patterns,
/// brushes, images, global and spot swatches, the Spot Colors option and the raster effects resolution. A picture of an
/// object that did not change is current while this key and the object stay the same.
pub struct DefinitionsKey {
    key: u64,
    /// The art and the pixels that `key` counts by address, held weakly: no other value gets one of those addresses while
    /// the key is kept.
    _held: Held,
}

/// Art and pixels, held weakly.
type Held = (Vec<Weak<Node>>, Vec<Weak<Vec<u8>>>);

impl DefinitionsKey {
    /// The key of `doc`. It is worked out from every definition of the document, so keep it for a document version.
    pub fn of(doc: &Document) -> Self {
        let mut h = DefaultHasher::new();
        (DefinitionHashes::of(doc), crate::fx::paint_names(doc), doc.raster_ppi().to_bits(), stored_entries(doc)).hash(&mut h);
        Self { key: h.finish(), _held: held(doc) }
    }

    /// The key: the same for two versions of a document whose definitions are the same.
    pub fn key(&self) -> u64 {
        self.key
    }
}

/// The entries of [`Document::unknown`] that the art of the document does not draw with: the brush and the symbol picked
/// in their panels, which new art uses, and what plug-ins keep with the document, which only filters and exporters get.
const NOT_DRAWN: [&str; 3] = [vectorcraft_brush::CURRENT_KEY, "currentSymbol", vectorcraft_doc::plugin_data::PLUGIN_DATA];

/// The hash of the entries of [`Document::unknown`] that art can draw with, the brush library among them. A changed copy
/// of a document shares the map until it edits it, so the hash is worked out once for a version of the map.
fn stored_entries(doc: &Document) -> u64 {
    type Kept = RefCell<Vec<(Weak<Map<String, Value>>, u64)>>;
    /// How many versions are remembered. The oldest goes first.
    const VERSIONS: usize = 8;
    // Not carried: a cache, which costs only time where it is empty.
    thread_local! {
        static KEPT: Kept = const { RefCell::new(Vec::new()) };
    }
    KEPT.with(|kept| {
        let mut kept = kept.borrow_mut();
        // The weak reference moves an edited map to another address, so the address names the version.
        if let Some((_, hash)) = kept.iter().find(|(map, _)| std::ptr::eq(map.as_ptr(), &*doc.unknown)) {
            return *hash;
        }
        let mut h = DefaultHasher::new();
        for entry in doc.unknown.iter().filter(|(key, _)| !NOT_DRAWN.contains(&key.as_str())) {
            entry.hash(&mut h);
        }
        kept.retain(|(map, _)| map.strong_count() > 0);
        if kept.len() >= VERSIONS {
            kept.remove(0);
        }
        kept.push((Shared::downgrade(&doc.unknown), h.finish()));
        h.finish()
    })
}

/// Hashes of the definitions a document's art shows. Art and pixels are hashed by the addresses of their shared values.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct DefinitionHashes {
    /// The patterns' tilings ([`crate::pattern::hash_tiling`]).
    pub(crate) patterns: u64,
    /// The symbols' names, art, 9-slice guides and natural sizes.
    pub(crate) symbols: u64,
    /// The images' keys, pixels and previews.
    pub(crate) images: u64,
}

impl DefinitionHashes {
    pub(crate) fn of(doc: &Document) -> Self {
        let hash = |each: &mut dyn FnMut(&mut DefaultHasher)| {
            let mut h = DefaultHasher::new();
            each(&mut h);
            h.finish()
        };
        let patterns = hash(&mut |h| doc.patterns.iter().for_each(|p| crate::pattern::hash_tiling(p, h)));
        let symbols = hash(&mut |h| {
            for s in &doc.symbols {
                (&s.name, Arc::as_ptr(&s.art) as usize).hash(h);
                // The 9-slice guides and natural size that place the art.
                doc.symbol_nine_slice(&s.name).map(|g| [g.left, g.top, g.right, g.bottom].map(f64::to_bits)).hash(h);
                doc.symbol_natural_xf(&s.name).as_coeffs().map(f64::to_bits).hash(h);
            }
        });
        let images = hash(&mut |h| {
            for (key, blob) in &doc.images {
                (key, Arc::as_ptr(&blob.bytes) as usize, blob.proxy.as_ref().map(|p| Arc::as_ptr(p) as usize)).hash(h);
            }
        });
        Self { patterns, symbols, images }
    }
}

/// The art and pixels that [`DefinitionHashes::of`] hashes by address, held weakly.
pub(crate) fn held(doc: &Document) -> Held {
    let art = doc.patterns.iter().flat_map(|p| p.color_roots()).chain(doc.symbols.iter().map(|s| &s.art));
    let pixels = doc.images.values().flat_map(|b| std::iter::once(&b.bytes).chain(&b.proxy));
    (art.map(Arc::downgrade).collect(), pixels.map(Arc::downgrade).collect())
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint, Swatch};
    use vectorcraft_doc::pattern::PatternDef;
    use vectorcraft_doc::{Appearance, NodeId, Symbol};

    use super::*;

    /// What an edit changes, and the edit.
    type Edit = (&'static str, fn(&mut Document));

    fn square(id: u64, side: f64) -> Arc<Node> {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), look))
    }

    /// Each definition or option a symbol, a pattern, a brush, an ink or an effect draws with changes the key. The
    /// document's title, the brush or symbol picked in a panel and the data of a plug-in do not.
    #[test]
    fn the_key_changes_with_each_definition_that_art_draws_by_name() {
        let mut doc = Document::new(100.0, 100.0);
        doc.symbols.push(Symbol { dynamic: false, name: "Badge".into(), art: square(1, 10.0) });
        doc.patterns.push(PatternDef::new("Checks", vec![square(2, 10.0)]));
        let ink = Swatch { name: "Ink One".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), global: true, spot: false };
        doc.swatches.push(ink);
        let first = DefinitionsKey::of(&doc);
        let edits: [Edit; _] = [
            ("symbol art", |d| d.symbols[0].art = square(1, 20.0)),
            ("pattern art", |d| d.patterns[0].art = vec![square(2, 20.0)]),
            ("art of a pattern's stand-in paint", |d| d.patterns[0].stand_in_art = Some(square(3, 10.0))),
            ("spot flag", |d| d.swatch_mut("Ink One").unwrap().spot = true),
            ("Spot Colors option", |d| d.spot_use_lab = !d.spot_use_lab),
            ("brushes", |d| {
                d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), vectorcraft_brush::serde_json::json!([]));
            }),
            ("raster effects resolution", |d| d.raster_effects_ppi = d.raster_ppi() * 2.0),
        ];
        for (what, edit) in edits {
            let mut edited = doc.clone();
            edit(&mut edited);
            assert_ne!(DefinitionsKey::of(&edited).key(), first.key(), "{what}");
        }
        let mut renamed = doc.clone();
        renamed.title = "Another".into();
        assert_eq!(DefinitionsKey::of(&renamed).key(), first.key(), "a title is no definition");
        for picked in ["currentBrush", "currentSymbol"] {
            let mut edited = doc.clone();
            edited.unknown.insert(picked.into(), vectorcraft_brush::serde_json::json!("Badge"));
            assert_eq!(DefinitionsKey::of(&edited).key(), first.key(), "{picked} is no definition");
        }
        let mut kept = doc.clone();
        kept.set_plugin_data("org.example.pens", Some(vectorcraft_brush::serde_json::json!({"pens": 2})));
        assert!(kept.plugin_data("org.example.pens").is_some_and(|data| data["pens"] == 2));
        assert_eq!(DefinitionsKey::of(&kept).key(), first.key(), "what a plug-in keeps with the document is no definition");

        doc.patterns[0].art.push(square(3, 10.0));
        let mut stand_in = doc.clone();
        let pattern = &mut stand_in.patterns[0];
        pattern.stand_in_art = pattern.art.pop();
        assert_ne!(DefinitionsKey::of(&stand_in).key(), DefinitionsKey::of(&doc).key(), "tile art moved to the stand-in");
    }
}
