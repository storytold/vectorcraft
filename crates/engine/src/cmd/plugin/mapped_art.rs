//! The symbols that the 3D effects in a plug-in's output map onto their objects: whether the
//! document has them, and how much work checking their art takes over the whole output. Checking
//! such an effect reads its symbols' art and cuts it at the object's faces, and an output may hold
//! many objects that map the same large symbol.

use std::cell::{Cell, OnceCell};
use std::collections::HashSet;

use serde_json::Value;
use vectorcraft_doc::{Appearance, Document, Node, NodeId};
use vectorcraft_plugins::objects::OutObject;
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

/// The symbols that the 3D effects of the art a filter is given name, before its command calls.
#[derive(Default)]
pub(super) struct GivenSymbols {
    /// Every name, also of a symbol the document does not have.
    named: HashSet<String>,
    /// Those the document has, each with the id of its own art, which stays the same when the symbol
    /// is renamed (Redefine Symbol gives it another).
    symbols: Vec<(String, NodeId)>,
    /// The names of all the document's symbols, and the ids of their art.
    before: (HashSet<String>, HashSet<NodeId>),
}

/// The name of the one symbol of `doc` whose art is `art`.
fn symbol_of(doc: &Document, art: NodeId) -> Option<&str> {
    let mut found = doc.symbols.iter().filter(|s| s.art.id == art);
    found.next().filter(|_| found.next().is_none()).map(|s| s.name.as_str())
}

impl GivenSymbols {
    pub(super) fn of<'a>(doc: &Document, art: impl IntoIterator<Item = &'a Node>) -> Self {
        let named = named_in(art);
        if named.is_empty() {
            return Self::default();
        }
        let given = doc.symbols.iter().filter(|s| named.contains(&s.name) && symbol_of(doc, s.art.id).is_some());
        let symbols = given.map(|s| (s.name.clone(), s.art.id)).collect();
        let before = doc.symbols.iter().map(|s| (s.name.clone(), s.art.id)).unzip();
        Self { named, symbols, before }
    }

    /// For the filter's output, applied to `doc`, where the art it was given is `art` once its calls
    /// have run: a symbol that the art named before the calls may be named again when the document
    /// does not have it. One that only a call mapped onto that art may not, nor one that is gone while
    /// `art` names a symbol the calls made: a call that renames a symbol and one that redefines it
    /// leave that, and the output has to give the new name.
    pub(super) fn mapped_art<'a>(&self, doc: &Document, art: impl IntoIterator<Item = &'a Node>) -> MappedArt {
        let mut kept = self.named.clone();
        let gone = |(name, art): &&(String, NodeId)| !doc.symbols.iter().any(|s| s.name == *name || s.art.id == *art);
        let gone: Vec<&String> = self.symbols.iter().filter(gone).map(|(name, _)| name).collect();
        if !gone.is_empty() {
            let (names, arts) = &self.before;
            let named = named_in(art);
            let made = |s: &vectorcraft_doc::Symbol| !names.contains(&s.name) && !arts.contains(&s.art.id);
            if doc.symbols.iter().any(|s| named.contains(&s.name) && made(s)) {
                kept.retain(|name| !gone.contains(&name));
            }
        }
        MappedArt { kept, ..MappedArt::default() }
    }

    /// Makes the 3D effects of the output `objects` name each symbol that a command the filter
    /// called has renamed as `doc` names it now: the filter still gives the name it was given. A
    /// name that `doc` has a symbol for is left as it is.
    pub(super) fn follow_renames(&self, doc: &Document, objects: &mut [OutObject]) {
        for (given, art) in &self.symbols {
            if doc.symbols.iter().any(|s| s.name == *given) {
                continue;
            }
            let Some(now) = symbol_of(doc, *art) else { continue };
            for fx in objects.iter_mut().filter_map(|o| o.effects.as_mut()) {
                let mut own = Appearance { effects: std::mem::take(fx), ..Appearance::default() };
                effects::rename_appearance_graphic_symbol(&mut own, given, now);
                *fx = own.effects;
            }
        }
    }
}

/// The symbols that the 3D effects in `art` name.
fn named_in<'a>(art: impl IntoIterator<Item = &'a Node>) -> HashSet<String> {
    let mut named = HashSet::new();
    for n in art {
        n.walk(&mut |n| {
            let items = n.appearance.items.iter().flat_map(|i| i.effects());
            for e in n.appearance.effects.iter().chain(items).filter(|e| effects::is_three_d(&e.id)) {
                named.extend(names(&e.params));
            }
        });
    }
    named
}

impl MappedArt {
    /// For the output of a plug-in that was given the art `had`: a symbol that a 3D effect in it
    /// names may be named again when the document does not have it.
    pub(crate) fn from_art<'a>(had: impl IntoIterator<Item = &'a Node>) -> Self {
        Self { kept: named_in(had), ..Self::default() }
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
    use vectorcraft_doc::{Effect, Symbol};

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

    /// A name the art was given is followed to the symbol's new name only when the symbol was
    /// renamed: not when it was deleted, when another symbol has the name now, or when its art can't
    /// be told from another symbol's.
    #[test]
    fn a_name_the_filter_was_given_follows_the_symbol_only_when_it_was_renamed() {
        let mut d = Document::new(100.0, 100.0);
        for name in ["Mark", "Star"] {
            let art = Arc::new(path(&mut d));
            d.symbols.push(Symbol { name: name.into(), art, dynamic: false });
        }
        let mut solid = path(&mut d);
        solid.appearance.effects.push(Effect { id: "threeD.extrude".into(), params: mapping(&["Mark"]), visible: true });
        let given = GivenSymbols::of(&d, [&solid]);
        let named = |given: &GivenSymbols, d: &Document| {
            let mut out = [OutObject::default()];
            out[0].effects = Some(solid.appearance.effects.clone());
            given.follow_renames(d, &mut out);
            names(&out[0].effects.as_ref().unwrap()[0].params)
        };
        assert_eq!(named(&given, &d), ["Mark"], "nothing was renamed");
        let mut renamed = d.clone();
        renamed.symbols[0].name = "Logo".into();
        assert_eq!(named(&given, &renamed), ["Logo"]);
        renamed.symbols[1].name = "Mark".into();
        assert_eq!(named(&given, &renamed), ["Mark"], "another symbol has the name now");
        let mut deleted = d.clone();
        deleted.symbols.remove(0);
        assert_eq!(named(&given, &deleted), ["Mark"], "the symbol was deleted");
        // Two symbols whose art has one id.
        d.symbols[1].art = Arc::clone(&d.symbols[0].art);
        let given = GivenSymbols::of(&d, [&solid]);
        d.symbols.remove(0);
        assert_eq!(named(&given, &d), ["Mark"]);
    }

    /// A symbol that a call deleted may be named again. One that the calls renamed and redefined may
    /// not: its art and its name are gone, and the object maps a symbol that was not there before.
    #[test]
    fn a_symbol_the_calls_renamed_and_redefined_may_not_be_named_as_before() {
        let mut d = Document::new(100.0, 100.0);
        for name in ["Mark", "Star"] {
            let art = Arc::new(path(&mut d));
            d.symbols.push(Symbol { name: name.into(), art, dynamic: false });
        }
        let mut solid = path(&mut d);
        let maps = |names: &[&str]| vec![Effect { id: "threeD.extrude".into(), params: mapping(names), visible: true }];
        solid.appearance.effects = maps(&["Mark"]);
        let given = GivenSymbols::of(&d, [&solid]);
        let missing = |d: &Document, solid: &Node| given.mapped_art(d, [solid]).missing(d, &names(&mapping(&["Mark"]))).map(str::to_string);
        let mut deleted = d.clone();
        deleted.symbols.remove(0);
        assert_eq!(missing(&deleted, &solid), None, "deleted");
        // Another symbol renamed and mapped in its place was there before.
        deleted.symbols[0].name = "Sun".into();
        solid.appearance.effects = maps(&["Sun"]);
        assert_eq!(missing(&deleted, &solid), None, "deleted, with another symbol renamed");
        let art = Arc::new(path(&mut d));
        d.symbols[0] = Symbol { name: "Logo".into(), art, dynamic: false };
        solid.appearance.effects = maps(&["Logo"]);
        assert_eq!(missing(&d, &solid).as_deref(), Some("Mark"), "renamed and redefined");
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
