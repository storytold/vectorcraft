//! [`DefinitionsKey`]: the version of what the art of a document draws by name.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Weak};

use vectorcraft_brush::serde_json::{Map, Value};
use vectorcraft_doc::{Document, Node, Shared};

/// The definitions and options of a document that its objects draw with without holding them: symbols, patterns,
/// brushes, images, global and spot swatches, the Spot Colors option and the raster effects resolution. A picture of an
/// object that did not change is current while this key and the object stay the same.
pub struct DefinitionsKey {
    key: u64,
    /// The art, the pixels and the map with the brush library that `key` counts by address, held weakly: no other value
    /// gets one of those addresses while the key is kept.
    _held: (Held, Weak<Map<String, Value>>),
}

/// Art and pixels, held weakly.
type Held = (Vec<Weak<Node>>, Vec<Weak<Vec<u8>>>);

impl DefinitionsKey {
    /// The key of `doc`. It is worked out from every definition of the document, so keep it for a document version.
    pub fn of(doc: &Document) -> Self {
        let mut h = DefaultHasher::new();
        (DefinitionHashes::of(doc), crate::fx::paint_names(doc), doc.raster_ppi().to_bits()).hash(&mut h);
        // The brush library is an entry of this map, which a changed copy of the document shares until it edits the map.
        (std::ptr::from_ref(&*doc.unknown) as usize).hash(&mut h);
        Self { key: h.finish(), _held: (held(doc), Shared::downgrade(&doc.unknown)) }
    }

    /// The key: the same for two versions of a document whose definitions are the same.
    pub fn key(&self) -> u64 {
        self.key
    }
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
    let art = doc.patterns.iter().flat_map(|p| &p.art).chain(doc.symbols.iter().map(|s| &s.art));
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

    fn square(id: u64, side: f64) -> Arc<Node> {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), look))
    }

    /// Each definition or option a symbol, a pattern, a brush, an ink or an effect draws with changes the key; a copy of
    /// the document and the document's title do not.
    #[test]
    fn the_key_changes_with_each_definition_that_art_draws_by_name() {
        let mut doc = Document::new(100.0, 100.0);
        doc.symbols.push(Symbol { dynamic: false, name: "Badge".into(), art: square(1, 10.0) });
        doc.patterns.push(PatternDef::new("Checks", vec![square(2, 10.0)]));
        let ink = Swatch { name: "Ink One".into(), paint: Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), global: true, spot: false };
        doc.swatches.push(ink);
        let first = DefinitionsKey::of(&doc);
        let edits: [(&str, fn(&mut Document)); _] = [
            ("symbol art", |d| d.symbols[0].art = square(1, 20.0)),
            ("pattern art", |d| d.patterns[0].art = vec![square(2, 20.0)]),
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
    }
}
