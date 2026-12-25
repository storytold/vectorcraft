//! The symbols that the 3D effects in a plug-in's output map onto their objects: whether the
//! document has them, and how much work checking their art takes over the whole output. Checking
//! such an effect reads its symbols' art and cuts it at the object's faces, and an output may hold
//! many objects that map the same large symbol.

use std::cell::{Cell, OnceCell};
use std::collections::HashSet;

use serde_json::Value;
use vectorcraft_doc::{Document, Node};
use vectorcraft_render::effects;

/// The most work the 3D effects of one output take together to check the art they map, in points
/// cut ([`effects::graphics_work`]): as many as the graphics of one effect may cut. The first effect
/// that maps any is let through whatever it takes: on its own it has the limits of one 3D effect.
const MAX_WORK: u64 = 64_000_000;

/// The symbols the 3D effects of one output map. The checks are all for one document, whose
/// symbols stay as they are while the output is applied.
#[derive(Default)]
pub(crate) struct MappedArt {
    /// The symbols named by the 3D effects of the art that the plug-in was given.
    kept: HashSet<String>,
    /// Whether any symbol may be named that the document does not have ([`MappedArt::drawn_again`]).
    any: bool,
    /// The names of the document's symbols, read when an effect first names one.
    symbols: OnceCell<HashSet<String>>,
    work: Cell<u64>,
}

/// The symbols that the graphics and Map Art in 3D effect parameters `params` name.
pub(super) fn names(params: &Value) -> Vec<String> {
    let graphics = effects::mapped_graphics(params).into_iter().map(|g| g.symbol);
    graphics.chain(effects::surface_maps(params).into_iter().map(|m| m.symbol)).collect()
}

impl MappedArt {
    /// For the output of a plug-in that was given the art `had`: a symbol that a 3D effect in it
    /// names may be named again when the document does not have it.
    pub(crate) fn from_art<'a>(had: impl IntoIterator<Item = &'a Node>) -> Self {
        let mut kept = HashSet::new();
        for n in had {
            n.walk(&mut |n| {
                let items = n.appearance.items.iter().flat_map(|i| i.effects());
                for e in n.appearance.effects.iter().chain(items).filter(|e| effects::is_three_d(&e.id)) {
                    kept.extend(names(&e.params));
                }
            });
        }
        Self { kept, ..Self::default() }
    }

    /// For a generator's output drawn in place of its art `had`. When a 3D effect in that art names a
    /// symbol, the output may name one that the document does not have: renaming a symbol changes its
    /// name in the art, and the generator still gives the name it had.
    pub(crate) fn drawn_again<'a>(had: impl IntoIterator<Item = &'a Node>) -> Self {
        let art = Self::from_art(had);
        Self { any: !art.kept.is_empty(), ..art }
    }

    /// Counts the `work` ([`effects::graphics_work`]) that checking one effect took. An error when
    /// the output takes more than [`MAX_WORK`] with it.
    pub(super) fn charge(&self, work: u64) -> Result<(), String> {
        let before = self.work.get();
        let total = before.saturating_add(work);
        self.work.set(total);
        if before > 0 && work > 0 && total > MAX_WORK {
            return Err("the plug-in maps too much symbol art onto its objects: map it onto fewer objects, or use simpler symbols".into());
        }
        Ok(())
    }

    /// The first of the symbols `named` that `doc` does not have and that may not be named without it
    /// ([`MappedArt::from_art`], [`MappedArt::drawn_again`]).
    pub(super) fn missing<'n>(&self, doc: &Document, named: &'n [String]) -> Option<&'n str> {
        if self.any || named.is_empty() {
            return None;
        }
        let symbols = self.symbols.get_or_init(|| doc.symbols.iter().map(|s| s.name.clone()).collect());
        named.iter().find(|name| !symbols.contains(*name) && !self.kept.contains(*name)).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{PathData, Point, SubPath};
    use serde_json::json;
    use vectorcraft_doc::{Appearance, Effect, Symbol};

    use super::*;

    fn path(d: &mut Document) -> Node {
        let points = [Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0)];
        Node::path(d.alloc_id(), PathData::single(SubPath::polyline(&points, true)), Appearance::default())
    }

    fn mapping(names: &[&str]) -> Value {
        json!({"graphics": names.iter().map(|n| json!({"symbol": n})).collect::<Vec<_>>()})
    }

    #[test]
    fn an_output_past_the_limit_is_refused_but_its_first_effect_is_not() {
        let art = MappedArt::default();
        assert_eq!(art.charge(0), Ok(()), "an effect that maps nothing");
        assert_eq!(art.charge(2 * MAX_WORK), Ok(()), "one effect has the limits of one effect");
        assert_eq!(art.charge(0), Ok(()));
        let e = art.charge(1).unwrap_err();
        assert!(e.contains("too much symbol art"), "{e}");
        // Effects within the limit together are taken, up to the limit itself.
        let art = MappedArt::default();
        assert_eq!(art.charge(MAX_WORK / 2), Ok(()));
        assert_eq!(art.charge(MAX_WORK / 2), Ok(()));
        assert!(art.charge(1).is_err());
        // The count does not wrap around.
        assert!(art.charge(u64::MAX).is_err());
        assert!(art.charge(1).is_err());
    }

    #[test]
    fn a_missing_symbol_may_be_named_again_where_the_given_art_names_it() {
        let mut d = Document::new(100.0, 100.0);
        let mark = path(&mut d);
        d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(mark), dynamic: false });
        let art = MappedArt::default();
        assert_eq!(art.missing(&d, &names(&json!({}))), None);
        assert_eq!(art.missing(&d, &names(&mapping(&["Mark"]))), None);
        assert_eq!(art.missing(&d, &names(&mapping(&["Mark", "Gone", "Lost"]))), Some("Gone"));
        assert_eq!(art.missing(&d, &names(&json!({"mapArt": [{"surface": 1, "symbol": "Lost"}]}))), Some("Lost"));
        // Named by a 3D effect of an object in a group.
        let mut solid = path(&mut d);
        solid.appearance.effects.push(Effect { id: "threeD.extrude".into(), params: mapping(&["Gone"]), visible: true });
        let group = Node::group(d.alloc_id(), vec![Arc::new(solid)]);
        let art = MappedArt::from_art([&group]);
        assert_eq!(art.missing(&d, &names(&mapping(&["Gone"]))), None);
        assert_eq!(art.missing(&d, &names(&mapping(&["Gone", "Lost"]))), Some("Lost"));
        // Art drawn again may name any symbol where it named one before.
        assert_eq!(MappedArt::drawn_again([&group]).missing(&d, &names(&mapping(&["Lost"]))), None);
        let plain = path(&mut d);
        assert_eq!(MappedArt::drawn_again([&plain]).missing(&d, &names(&mapping(&["Lost"]))), Some("Lost"));
    }
}
