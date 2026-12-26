//! The symbols that the 3D effects in a plug-in's output map onto their objects: whether the
//! document has them, and how much work checking their art takes over the whole output. Checking
//! such an effect reads its symbols' art and cuts it at the object's faces, and an output may hold
//! many objects that map the same large symbol.

use std::cell::{Cell, OnceCell};
use std::collections::{HashMap, HashSet};

use serde_json::Value;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, Symbol};
use vectorcraft_plugins::host::CallFailure;
use vectorcraft_plugins::objects::OutObject;
use vectorcraft_render::effects;

use crate::Session;
use crate::cmd::plugin_call;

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
    /// Those the document has.
    symbols: Vec<GivenSymbol>,
}

/// A symbol of the document that the art a filter is given names.
struct GivenSymbol {
    /// The name the filter was given.
    given: String,
    /// The name it has after the calls so far. `None` when one of them deleted it.
    now: Option<String>,
    /// The id of its art, which stays the same when the symbol is renamed (Redefine Symbol gives it
    /// another).
    art: NodeId,
}

impl GivenSymbol {
    /// The name that the calls gave it, when they renamed it and it was not deleted.
    fn new_name(&self) -> Option<&str> {
        self.now.as_deref().filter(|now| *now != self.given)
    }
}

impl GivenSymbols {
    pub(super) fn of<'a>(doc: &Document, art: impl IntoIterator<Item = &'a Node>) -> Self {
        let named = named_in(art);
        if named.is_empty() {
            return Self::default();
        }
        let given = doc.symbols.iter().filter(|s| named.contains(&s.name));
        let symbols = given.map(|s| GivenSymbol { given: s.name.clone(), now: Some(s.name.clone()), art: s.art.id }).collect();
        Self { named, symbols }
    }

    /// Makes command call `id` of the filter with `args` in `s` ([`plugin_call::call`]), and notes
    /// which symbols it renamed or deleted.
    pub(super) fn call(&mut self, s: &mut Session, run: &plugin_call::Calls, id: &str, args: &Value) -> Result<Value, CallFailure> {
        let before = s.active().map(|d| d.doc.clone());
        let r = plugin_call::call(s, run, id, args);
        if let (Some(before), Some(now)) = (before, s.active()) {
            self.note_call(&before, &now.doc);
        }
        r
    }

    /// Notes which symbols were renamed or deleted by one call, given the document `before` the call
    /// and as it is `now`. A renamed symbol has a name that no symbol had before, and keeps its art, or
    /// its place in the list when the call redefined it too: a call can also add and drop variants of
    /// other symbols. A name that several symbols have means the first of them, as it does in commands.
    fn note_call(&mut self, before: &Document, now: &Document) {
        let same = before.symbols.iter().map(|s| &s.name).eq(now.symbols.iter().map(|s| &s.name));
        if self.symbols.is_empty() || same {
            return;
        }
        // The place of the first symbol of each name.
        let had: HashMap<&str, usize> = before.symbols.iter().enumerate().rev().map(|(i, s)| (s.name.as_str(), i)).collect();
        let new = |s: &&Symbol| !had.contains_key(s.name.as_str());
        // The first symbol of a new name with each art, and what the names and arts now are.
        let by_art: HashMap<NodeId, &Symbol> = now.symbols.iter().rev().filter(new).map(|s| (s.art.id, s)).collect();
        let has: HashSet<(&str, NodeId)> = now.symbols.iter().map(|s| (s.name.as_str(), s.art.id)).collect();
        let names: HashSet<&str> = has.iter().map(|(name, _)| *name).collect();
        for symbol in &mut self.symbols {
            let Some((name, place)) = symbol.now.as_deref().and_then(|name| Some((name, *had.get(name)?))) else { continue };
            let art = before.symbols[place].art.id;
            if has.contains(&(name, art)) {
                continue;
            }
            let redefined = || now.symbols.get(place).filter(new).filter(|_| !names.contains(name));
            let renamed = by_art.get(&art).copied().or_else(redefined);
            if renamed.is_some() || !names.contains(name) {
                symbol.now = renamed.map(|s| s.name.clone());
            }
        }
    }

    /// For the filter's output: a symbol that the art it was given named before its calls may be
    /// named again when the document does not have it, as after a call that deletes it. One that a
    /// call renamed may not: the output has to give the new name where
    /// [`GivenSymbols::follow_renames`] did not, because a call redefined the symbol too.
    pub(super) fn mapped_art(&self) -> MappedArt {
        let mut kept = self.named.clone();
        for symbol in self.symbols.iter().filter(|s| s.new_name().is_some()) {
            kept.remove(&symbol.given);
        }
        MappedArt { kept, ..MappedArt::default() }
    }

    /// Makes the 3D effects of the output `objects` name each symbol that a command the filter
    /// called has renamed as `doc` names it now: the filter still gives the name it was given. A
    /// name that `doc` has a symbol for is left as it is, and so is one whose symbol was redefined.
    pub(super) fn follow_renames(&self, doc: &Document, objects: &mut [OutObject]) {
        for symbol in &self.symbols {
            let (given, Some(now)) = (&symbol.given, symbol.new_name()) else { continue };
            let same = |s: &Symbol| s.name == now && s.art.id == symbol.art;
            if doc.symbols.iter().any(|s| s.name == *given) || !doc.symbols.iter().any(same) {
                continue;
            }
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
    use vectorcraft_doc::Effect;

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

    /// The symbols of `art`, given to a filter in the first of `docs`, whose calls made each of the
    /// others from the one before it.
    fn after_calls(docs: &[&Document], art: &[&Node]) -> GivenSymbols {
        let mut given = GivenSymbols::of(docs[0], art.iter().copied());
        for call in docs.windows(2) {
            given.note_call(call[0], call[1]);
        }
        given
    }

    /// `d` with symbol `i` named `to`.
    fn renamed(d: &Document, i: usize, to: &str) -> Document {
        let mut d = d.clone();
        d.symbols[i].name = to.into();
        d
    }

    /// `d` with symbol `i` redefined: its art is another object.
    fn redefined(d: &Document, i: usize) -> Document {
        let mut d = d.clone();
        d.symbols[i].art = Arc::new(path(&mut d));
        d
    }

    /// `d` without symbol `i`.
    fn deleted(d: &Document, i: usize) -> Document {
        let mut d = d.clone();
        d.symbols.remove(i);
        d
    }

    /// A name the art was given is followed to the symbol's new name only when the symbol was
    /// renamed: not when it was deleted or redefined, or when another symbol has the name now.
    #[test]
    fn a_name_the_filter_was_given_follows_the_symbol_only_when_it_was_renamed() {
        let mut d = Document::new(100.0, 100.0);
        for name in ["Mark", "Star"] {
            let art = Arc::new(path(&mut d));
            d.symbols.push(Symbol { name: name.into(), art, dynamic: false });
        }
        let mut solid = path(&mut d);
        solid.appearance.effects.push(Effect { id: "threeD.extrude".into(), params: mapping(&["Mark"]), visible: true });
        let named = |docs: &[&Document]| {
            let mut out = [OutObject::default()];
            out[0].effects = Some(solid.appearance.effects.clone());
            after_calls(docs, &[&solid]).follow_renames(docs[docs.len() - 1], &mut out);
            names(&out[0].effects.as_ref().unwrap()[0].params)
        };
        assert_eq!(named(&[&d]), ["Mark"], "nothing was renamed");
        let logo = renamed(&d, 0, "Logo");
        assert_eq!(named(&[&d, &logo]), ["Logo"]);
        assert_eq!(named(&[&d, &logo, &renamed(&logo, 0, "Seal")]), ["Seal"], "renamed twice");
        assert_eq!(named(&[&d, &logo, &renamed(&logo, 1, "Mark")]), ["Mark"], "another symbol has the name now");
        assert_eq!(named(&[&d, &logo, &redefined(&logo, 0)]), ["Mark"], "redefined too");
        assert_eq!(named(&[&d, &deleted(&d, 0)]), ["Mark"], "the symbol was deleted");
        // Two symbols whose art has one id: only a rename is followed.
        d.symbols[1].art = Arc::clone(&d.symbols[0].art);
        assert_eq!(named(&[&d, &deleted(&d, 0)]), ["Mark"]);
        assert_eq!(named(&[&d, &renamed(&d, 0, "Logo")]), ["Logo"]);
        // Two symbols of one name, which means the first.
        let twins = renamed(&redefined(&d, 1), 1, "Mark");
        let logo = renamed(&twins, 0, "Logo");
        assert_eq!(named(&[&twins, &logo, &renamed(&logo, 1, "Sun")]), ["Logo"]);
        assert_eq!(named(&[&twins, &logo, &deleted(&logo, 1)]), ["Logo"]);
    }

    /// One call can rename a symbol and drop its variants, or drop a variant of another symbol and add
    /// one, which moves the symbols after it in the list.
    #[test]
    fn a_symbol_is_followed_while_a_call_adds_and_drops_variants() {
        let mut d = Document::new(100.0, 100.0);
        for name in ["Card", "Card [0: Star]", "Mark", "Mark [0: Star]"] {
            let art = Arc::new(path(&mut d));
            d.symbols.push(Symbol { name: name.into(), art, dynamic: false });
        }
        let mut solid = path(&mut d);
        solid.appearance.effects.push(Effect { id: "threeD.extrude".into(), params: mapping(&["Mark"]), visible: true });
        let now = |docs: &[&Document]| after_calls(docs, &[&solid]).symbols[0].now.clone();
        let logo = deleted(&renamed(&d, 2, "Logo"), 3);
        assert_eq!(now(&[&d, &logo]).as_deref(), Some("Logo"), "renamed, with its variant dropped");
        assert_eq!(now(&[&d, &redefined(&logo, 2)]).as_deref(), Some("Logo"), "redefined by that call too");
        // The new variant of Card takes the place that Mark had.
        let mut moved = deleted(&deleted(&d, 3), 1);
        let art = Arc::new(path(&mut moved));
        moved.symbols.push(Symbol { name: "Card [0: Moon]".into(), art, dynamic: false });
        assert_eq!(moved.symbols[2].name, "Card [0: Moon]");
        assert_eq!(now(&[&d, &moved]).as_deref(), Some("Mark"), "moved in the list");
        assert_eq!(now(&[&d, &redefined(&moved, 1)]).as_deref(), Some("Mark"), "moved and redefined");
        assert_eq!(now(&[&d, &moved, &renamed(&moved, 1, "Logo")]).as_deref(), Some("Logo"), "renamed after that");
        assert_eq!(now(&[&d, &moved, &deleted(&moved, 1)]), None, "deleted after that");
    }

    /// A symbol that a call deleted may be named again, whatever the calls did to other symbols. One
    /// that the calls renamed and redefined may not: the document has it by its new name.
    #[test]
    fn a_symbol_the_calls_renamed_and_redefined_may_not_be_named_as_before() {
        let mut d = Document::new(100.0, 100.0);
        for name in ["Mark", "Star"] {
            let art = Arc::new(path(&mut d));
            d.symbols.push(Symbol { name: name.into(), art, dynamic: false });
        }
        // One object maps each symbol.
        let mut solids = [path(&mut d), path(&mut d)];
        for (solid, name) in solids.iter_mut().zip(["Mark", "Star"]) {
            solid.appearance.effects.push(Effect { id: "threeD.extrude".into(), params: mapping(&[name]), visible: true });
        }
        let missing = |docs: &[&Document], name: &str| {
            let now = docs[docs.len() - 1];
            let art = after_calls(docs, &[&solids[0], &solids[1]]).mapped_art();
            art.missing(now, &names(&mapping(&[name]))).map(str::to_string)
        };
        let logo = renamed(&d, 0, "Logo");
        let new_logo = redefined(&logo, 0);
        assert_eq!(missing(&[&d, &logo, &new_logo], "Mark").as_deref(), Some("Mark"), "renamed and redefined");
        assert_eq!(missing(&[&d, &logo, &new_logo], "Logo"), None, "the new name");
        assert_eq!(missing(&[&d, &logo, &new_logo, &deleted(&new_logo, 0)], "Mark"), None, "deleted after that");
        assert_eq!(missing(&[&d, &redefined(&logo, 0)], "Mark").as_deref(), Some("Mark"), "renamed and redefined by one call");
        // Renamed to the name of a symbol that a call deleted, and redefined.
        let alone = deleted(&d, 1);
        let mark_as_star = renamed(&alone, 0, "Star");
        let new_star = redefined(&mark_as_star, 0);
        assert_eq!(missing(&[&d, &alone, &mark_as_star, &new_star], "Mark").as_deref(), Some("Mark"), "renamed to a deleted symbol's name");
        assert_eq!(missing(&[&d, &alone, &new_star], "Mark").as_deref(), Some("Mark"), "the same by one call");
        // The other symbol is deleted, renamed and redefined.
        let without = deleted(&d, 0);
        let sun = renamed(&without, 0, "Sun");
        let new_sun = redefined(&sun, 0);
        assert_eq!(missing(&[&d, &without], "Mark"), None, "deleted");
        assert_eq!(missing(&[&d, &without, &sun], "Mark"), None, "deleted, with another symbol renamed");
        assert_eq!(missing(&[&d, &without, &sun, &new_sun], "Mark"), None, "deleted, with another symbol renamed and redefined");
        assert_eq!(missing(&[&d, &without, &sun, &new_sun], "Star").as_deref(), Some("Star"), "that other symbol");
        // Another symbol had the deleted one's name for a while.
        let star_as_mark = renamed(&without, 0, "Mark");
        let star_as_logo = renamed(&star_as_mark, 0, "Logo");
        assert_eq!(missing(&[&d, &without, &star_as_mark, &star_as_logo], "Mark"), None, "deleted, and its name given and taken again");
        // Deleted, with a new symbol in the document.
        let mut added = without.clone();
        let art = Arc::new(path(&mut added));
        added.symbols.push(Symbol { name: "Moon".into(), art, dynamic: false });
        assert_eq!(missing(&[&d, &without, &added], "Mark"), None, "deleted, with a symbol made after that");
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
