//! Copies of the symbols whose art an instance repaints, with its own fills and strokes for objects
//! of a dynamic symbol or a stain. Whether art overprints on a plate depends on the paint it shows, and
//! a stain mixes with the art's own colors rather than with their amounts on a plate. An instance that
//! repaints such art therefore draws a copy that holds the paints it shows. So does an instance or an
//! inline graphic without paints of its own whose symbol shows such an instance. A blend that holds an
//! instance of either kind becomes the group of its keys and steps, whose instances draw such copies. The
//! symbols of the document stay as they are, for the instances that get no copy.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use vectorcraft_color::Paint;
use vectorcraft_doc::repeater_template::template_name_in;
use vectorcraft_doc::{Document, Node, NodeKind, Symbol, live, symbol_overrides};

use super::Spots;
use super::definitions::{Definitions, Question};
use super::mixes::Mixes;

/// How many objects all the copies hold at most, and how many all the keys and steps of the blends that
/// become groups. Instances past that keep the overprints of their symbol's art, and mix their stain with
/// its amounts on a plate.
const MAX_COPIED_OBJECTS: usize = 200_000;

#[cfg(feature = "test-access")]
std::thread_local! {
    /// The limit in place of [`MAX_COPIED_OBJECTS`] while [`with_copied_objects`] runs.
    static COPIED_OBJECTS: Cell<usize> = const { Cell::new(MAX_COPIED_OBJECTS) };
}

/// [`MAX_COPIED_OBJECTS`], or the limit that a test runs with.
fn max_copied_objects() -> usize {
    #[cfg(feature = "test-access")]
    return COPIED_OBJECTS.get();
    #[cfg(not(feature = "test-access"))]
    MAX_COPIED_OBJECTS
}

/// What `run` gives when the copies, and the steps of blends, hold at most `limit` objects, on this thread.
#[cfg(feature = "test-access")]
pub fn with_copied_objects<T>(limit: usize, run: impl FnOnce() -> T) -> T {
    struct Restore(usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            COPIED_OBJECTS.set(self.0);
        }
    }
    let _restore = Restore(COPIED_OBJECTS.replace(limit));
    run()
}

/// Give the instances in `art`, in the symbols it shows and in its patterns (those of `spots`) that
/// repaint art whose plates depend on the paints it shows copies of their symbols in `out`, a clone of
/// `d`. The copies have the paints that the instances show, and those that `art` draws are made first.
/// An instance with such a copy has no stain or paints for objects of its own left. A blend with such
/// instances is a group of its keys and steps then.
/// Returns the names of the copies.
pub(super) fn copy_symbols(d: &Document, spots: &Spots, out: &mut Document, art: &mut Node) -> BTreeSet<String> {
    let mut copies = Copies::new(d, spots.overprints());
    let mut made = BTreeSet::new();
    let mut add = |out: &mut Document, from: &str, symbol: Symbol| {
        out.copy_symbol_placement(d, from, &symbol.name);
        made.insert(symbol.name.clone());
        out.symbols.push(symbol);
    };
    copies.visit(art);
    copies.settle_pending(&mut |from, symbol| add(out, from, symbol));
    for n in out.patterns.iter_mut().filter(|p| spots.patterns.contains(&p.name)).flat_map(|p| &mut p.art) {
        copies.visit(Arc::make_mut(n));
    }
    copies.settle_pending(&mut |from, symbol| add(out, from, symbol));
    made
}

/// Whether [`copy_symbols`] leaves an instance in `art`, or in the symbols and patterns that it shows,
/// whose stain mixes the amounts of two inks on their plates ([`Mixes`]). The job prints the spot swatches
/// `converted` in process colors.
pub(super) fn leaves_mixes(d: &Document, spots: &Spots, art: &Node, converted: &BTreeSet<String>) -> bool {
    let mut copies = Copies::new(d, spots.overprints());
    copies.mixes = Some(Mixes::new(d, spots, converted));
    let mut art = art.clone();
    copies.visit(&mut art);
    copies.settle_pending(&mut |_, _| ());
    for n in d.patterns.iter().filter(|p| spots.patterns.contains(&p.name)).flat_map(|p| &p.art) {
        let mut n = Arc::clone(n);
        copies.visit(Arc::make_mut(&mut n));
    }
    copies.settle_pending(&mut |_, _| ());
    copies.found_mix()
}

struct Copies<'a> {
    d: &'a Document,
    /// What makes the plates of a symbol's art depend on the paints it shows. Nested stains can mix with
    /// paints from an enclosing instance. With overprints, any instance counts because its art can
    /// overprint.
    depends_on_paints: Question,
    /// The copy for each symbol and what an instance does to it, empty for one that does not repaint it.
    names: BTreeMap<(String, String), String>,
    definitions: Definitions<'a>,
    /// Copies whose own art is still to be visited, each with the name of the symbol it is a copy of.
    pending: Vec<(String, Symbol)>,
    /// How many objects more copies can hold.
    objects_left: usize,
    /// How many objects more keys and steps of blends can hold.
    steps_left: usize,
    /// Looks at the instances that get no copy ([`leaves_mixes`]). No more copies are made once it finds
    /// a mix.
    mixes: Option<Mixes<'a>>,
}

impl<'a> Copies<'a> {
    /// `overprints` is [`Spots::overprints`].
    fn new(d: &'a Document, overprints: bool) -> Self {
        Self {
            d,
            depends_on_paints: if overprints { Question::OverprintsOrInstances } else { Question::MixedPaints },
            names: BTreeMap::new(),
            definitions: Definitions::new(d),
            pending: vec![],
            objects_left: max_copied_objects(),
            steps_left: max_copied_objects(),
            mixes: None,
        }
    }

    /// Visit the art of the copies that wait for it, and give each to `add` with the name of the symbol it
    /// is a copy of.
    fn settle_pending(&mut self, add: &mut dyn FnMut(&str, Symbol)) {
        while !self.found_mix()
            && let Some((from, mut symbol)) = self.pending.pop()
        {
            self.visit_shown(Arc::make_mut(&mut symbol.art));
            add(&from, symbol);
        }
    }

    /// Whether [`Self::mixes`] found a stain that mixes the amounts of two inks.
    fn found_mix(&self) -> bool {
        self.mixes.as_ref().is_some_and(|mixes| mixes.found)
    }

    /// Note whether `n`, whose instances keep their symbols, or art in those symbols mixes the amounts of
    /// two inks.
    fn note_left(&mut self, n: &Node) {
        if let Some(mixes) = &mut self.mixes {
            mixes.look_at(n);
        }
    }

    /// Point the instances and inline graphics shown in `n` at copies of their symbols.
    fn visit(&mut self, n: &mut Node) {
        if n.visible && !self.found_mix() {
            self.visit_shown(n);
        }
    }

    /// [`Self::visit`] for `n` hidden or not, as an instance shows the root of its symbol's art.
    fn visit_shown(&mut self, n: &mut Node) {
        if n.extras().repeater_color.is_none() {
            self.point_at_copy(n);
        }
        if let NodeKind::Text(t) = &mut n.kind {
            for inline in t.runs.iter_mut().filter_map(|r| r.inline.as_mut()) {
                if let Some(copy) = self.unpainted_copy(&inline.symbol) {
                    inline.symbol = copy;
                } else if let Some(mixes) = &mut self.mixes {
                    mixes.look_at_symbol(&inline.symbol);
                }
            }
        }
        match &n.kind {
            // The steps between two instances of one symbol differ from those between two symbols, so the
            // keys of a blend get no copies before its steps are made.
            NodeKind::Blend { .. } => {
                if !self.makes_steps(n) {
                    return self.note_left(n);
                }
            }
            // The color each copy samples replaces the instance's own paints and what they mix.
            NodeKind::Repeat(spec) if spec.samples_colors() => return,
            // A compound path paints with its own fills and strokes, not with those of its members.
            NodeKind::Compound { .. } => return,
            _ => {}
        }
        for c in n.children_mut().into_iter().flatten() {
            self.visit(Arc::make_mut(c));
        }
    }

    /// Make the blend `n` the group of its keys and steps when an instance in it can need a copy of its
    /// symbol. `false`, with `n` as it was, when none can or when the group or the copies for its instances
    /// do not fit in what is left of [`MAX_COPIED_OBJECTS`]. All steps of a blend then look alike.
    fn makes_steps(&mut self, n: &mut Node) -> bool {
        if !symbol_overrides::blends_a_stain(n) && !self.shows_repainted(n) {
            return false;
        }
        let left = Cell::new(self.steps_left);
        let charge = |objects: usize| {
            let rest = left.get().checked_sub(objects);
            left.set(rest.unwrap_or(left.get()));
            rest.is_some()
        };
        let Some(group) = live::blend_as_group(n, &charge) else { return false };
        self.steps_left = left.get();
        let fits = self.copies_fit(&group);
        if fits {
            *n = group;
        }
        fits
    }

    /// Whether the copies that the instances in `n` need fit in what is left of [`MAX_COPIED_OBJECTS`].
    fn copies_fit(&mut self, n: &Node) -> bool {
        let mut needed = BTreeSet::new();
        let mut objects = 0_usize;
        n.walk(&mut |c| {
            let NodeKind::SymbolInstance { symbol: from, .. } = &c.kind else { return };
            if !symbol_overrides::repaints(c) {
                return;
            }
            let Some(source) = self.d.symbol(from) else { return };
            if let Some(key) = self.repainted_key(c, from)
                && !self.names.contains_key(&key)
                && needed.insert(key)
            {
                objects = objects.saturating_add(copied_objects(source));
            }
        });
        objects <= self.objects_left
    }

    /// Whether an instance or inline graphic in `n` shows a symbol that holds an instance with paints of
    /// its own.
    fn shows_repainted(&mut self, n: &Node) -> bool {
        let mut shown = BTreeSet::new();
        n.walk(&mut |c| match &c.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                shown.insert(symbol.as_str());
            }
            NodeKind::Text(t) => shown.extend(t.runs.iter().filter_map(|r| Some(r.inline.as_ref()?.symbol.as_str()))),
            _ => {}
        });
        shown.into_iter().any(|symbol| self.definitions.any(symbol, Question::Repaints))
    }

    fn point_at_copy(&mut self, n: &mut Node) {
        let NodeKind::SymbolInstance { symbol: from, .. } = &n.kind else { return };
        let repaints = symbol_overrides::repaints(n);
        let copy = if repaints { self.repainted_copy(n, from) } else { self.unpainted_copy(from) };
        let Some(name) = copy else { return self.note_left(n) };
        // A Template Repeater finds the areas it fills by the names of the objects in it.
        let area = template_name_in(n, Some(self.d)).map(str::to_owned);
        n.name = area;
        if let NodeKind::SymbolInstance { symbol, .. } = &mut n.kind {
            *symbol = name;
        }
        if repaints {
            // The copy has the stain, on each object that overprints and on each that knocks out.
            if symbol_overrides::stain(n).is_some() {
                drop_stain(n);
            }
            n.extras_mut().symbol_overrides.clear();
        }
    }

    /// The copy of symbol `from` in the paints that instance `n` shows it in. `None` when its plates do
    /// not depend on them, and when the copies would hold more than [`MAX_COPIED_OBJECTS`].
    fn repainted_copy(&mut self, n: &Node, from: &str) -> Option<String> {
        let d = self.d;
        let source = d.symbol(from)?;
        let key = self.repainted_key(n, from)?;
        if let Some(name) = self.names.get(&key) {
            return Some(name.clone());
        }
        self.objects_left = self.objects_left.checked_sub(copied_objects(source))?;
        Some(self.add_copy(key, source, Arc::new(repainted(&source.art, n))))
    }

    /// The key in [`Self::names`] of the copy of symbol `from` in the paints that instance `n` shows it in.
    /// `None` when its plates do not depend on them.
    fn repainted_key(&mut self, n: &Node, from: &str) -> Option<(String, String)> {
        if !symbol_overrides::mixes_paints(n) && !self.definitions.any(from, self.depends_on_paints) {
            return None;
        }
        let stain = symbol_overrides::stain(n).and_then(|(_, amount)| Some((amount, n.appearance.fill()?)));
        let stained_by = stain.map(|(amount, fill)| (&fill.paint, &fill.source_inks, amount));
        Some((from.to_owned(), format!("{:?}", (&n.extras().symbol_overrides, stained_by))))
    }

    /// The copy of symbol `from` in its own paints, whose instances are given copies in turn. There is
    /// one for each symbol at most, so the copies' limit does not count it. `None` for a symbol that
    /// shows no instance that repaints its art.
    fn unpainted_copy(&mut self, from: &str) -> Option<String> {
        let d = self.d;
        let source = d.symbol(from)?;
        let key = (from.to_owned(), String::new());
        if let Some(name) = self.names.get(&key) {
            return Some(name.clone());
        }
        let shows = self.definitions.any(from, Question::Repaints);
        shows.then(|| self.add_copy(key, source, source.art.clone()))
    }

    /// Add the copy of symbol `source` that `key` names in [`Self::names`], with the art `art`. Returns
    /// its name.
    fn add_copy(&mut self, key: (String, String), source: &Symbol, art: Arc<Node>) -> String {
        let mut name = format!("{}\u{0}{}", source.name, self.names.len());
        while self.d.symbol(&name).is_some() {
            name.push('+');
        }
        self.pending.push((source.name.clone(), Symbol { name: name.clone(), art, ..source.clone() }));
        self.names.insert(key, name.clone());
        name
    }
}

/// How many objects of [`MAX_COPIED_OBJECTS`] a copy of symbol `source` takes.
fn copied_objects(source: &Symbol) -> usize {
    source.art.count_with_masks().max(1)
}

/// Symbol art `art` in the paints that instance `n` shows it in. The instance still scales the strokes
/// of the copy and counts its images.
fn repainted(art: &Node, n: &Node) -> Node {
    let mut paints = Node::new(n.id, n.kind.clone());
    paints.appearance = n.appearance.clone();
    paints.extras_mut().symbol_overrides.clone_from(&n.extras().symbol_overrides);
    symbol_overrides::instance_art(art, &paints)
}

/// Take the stain off instance `n`. Its fill stays without a paint, for the effects of the fill, which
/// reshape the art.
fn drop_stain(n: &mut Node) {
    if let Some(fill) = n.appearance.fill_mut() {
        fill.paint = Paint::None;
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::Color;
    use vectorcraft_doc::{Appearance, AppearanceItem, BlendSpacing, BlendSpec, FillLayer, NodeId};

    use super::*;

    fn instance(id: u64, symbol: &str, stain: Option<f32>) -> Node {
        let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        if let Some(opacity) = stain {
            n.appearance.items.push(AppearanceItem::Fill(FillLayer { opacity, ..FillLayer::new(Paint::solid(Color::BLACK)) }));
        }
        n
    }

    /// The objects of a symbol are looked at once, however many symbols show it, with and without a stain.
    #[test]
    fn a_symbol_that_many_symbols_show_is_scanned_once() {
        // The stain of the instance in `Shared`, then the symbols scanned and the copies made.
        for (stain, scans, copies_made) in [(None, 6, 0), (Some(0.5), 5, 8)] {
            let mut d = Document::new(40.0, 40.0);
            let mark = Node::path(
                NodeId(100),
                shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)),
                Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
            );
            let mut symbols = vec![("Mark".to_owned(), mark), ("Shared".to_owned(), instance(101, "Mark", stain))];
            symbols.extend((0..4).map(|i| (format!("Card {i}"), instance(110 + i, "Shared", None))));
            d.symbols = symbols.into_iter().map(|(name, art)| Symbol { name, art: Arc::new(art), dynamic: false }).collect();
            let shown = (0..4).flat_map(|i| {
                let card = format!("Card {i}");
                [instance(120 + i, &card, Some(1.0)), instance(130 + i, &card, None)]
            });
            let mut art = Node::group(NodeId(140), shown.map(Arc::new).collect());
            let mut copies = Copies::new(&d, false);
            copies.visit(&mut art);
            assert_eq!((copies.definitions.scans, copies.names.len()), (scans, copies_made), "{stain:?}");
        }
    }

    /// The search for a stain that mixes the amounts of two inks copies no symbol after it found one, here
    /// in a blend whose keys do not fit in what is left of the limit.
    #[test]
    fn the_search_for_mixed_amounts_stops_at_the_first() {
        let ink = Paint::Solid { color: Color::rgb(0.8, 0.0, 0.4), swatch: Some("Ink".into()), tint: 1.0 };
        let mark = Node::path(NodeId(100), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::basic(ink, Paint::None, 0.0));
        let mut d = Document::new(40.0, 40.0);
        let paint = Paint::solid(Color::rgb(0.8, 0.0, 0.4));
        d.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint, global: true, spot: true });
        d.symbols = vec![Symbol { name: "Mark".into(), art: Arc::new(mark), dynamic: false }];
        let keys = [101, 102].map(|id| Arc::new(instance(id, "Mark", Some(0.5)))).to_vec();
        let blend = Node::new(NodeId(103), NodeKind::Blend { children: keys, spec: Box::default() });
        let single = instance(104, "Mark", Some(0.5));
        let (separate, converted) = (BTreeSet::from(["Ink".to_owned()]), BTreeSet::new());
        for (members, copies_made) in [([&blend, &single], 0), ([&single, &blend], 1)] {
            let mut art = Node::group(NodeId(105), members.map(|n| Arc::new(n.clone())).to_vec());
            let spots = Spots::for_plates(&d, &art, Some(&separate)).unwrap();
            let mut copies = Copies::new(&d, false);
            copies.steps_left = 1;
            copies.mixes = Some(Mixes::new(&d, &spots, &converted));
            copies.visit(&mut art);
            assert_eq!((copies.found_mix(), copies.names.len()), (true, copies_made));
        }
    }

    /// The keys and the step of a blend get copies only when there is room for all of them, and their own
    /// objects take none of the room for copies.
    #[test]
    fn a_blend_stays_live_unless_every_step_gets_its_copy() {
        let paint = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let mark = Node::path(NodeId(100), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::basic(paint, Paint::None, 0.0));
        let mut d = Document::new(40.0, 40.0);
        d.symbols = vec![Symbol { name: "Mark".into(), art: Arc::new(mark), dynamic: false }];
        let keys = vec![Arc::new(instance(101, "Mark", Some(0.2))), Arc::new(instance(102, "Mark", Some(0.8)))];
        let spec = BlendSpec { spacing: BlendSpacing::Steps(1), no_spine: true, ..Default::default() };
        let blend = Node::new(NodeId(103), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        for (room, copies_made, stays_live) in [(2, 0, true), (3, 3, false)] {
            let mut art = blend.clone();
            let mut copies = Copies::new(&d, false);
            copies.objects_left = room;
            copies.visit(&mut art);
            let live = matches!(art.kind, NodeKind::Blend { .. });
            assert_eq!((copies.names.len(), live, copies.objects_left), (copies_made, stays_live, room - copies_made), "room for {room}");
        }
    }
}
