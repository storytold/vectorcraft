//! Copies of the symbols whose art an instance repaints, with its own fills and strokes for objects
//! of a dynamic symbol or a stain. Whether art overprints on a plate depends on the paint it shows, and
//! a stain mixes with the art's own colors rather than with their amounts on a plate. An instance that
//! repaints such art therefore draws a copy that holds the paints it shows. So does an instance or an
//! inline graphic without paints of its own whose symbol shows such an instance. A blend that holds an
//! instance of either kind becomes the group of its keys and steps, whose instances draw such copies. The
//! symbols of the document stay as they are, for the instances that get no copy.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::mem;
use std::sync::Arc;

use vectorcraft_color::Paint;
use vectorcraft_doc::repeater_template::template_name_in;
use vectorcraft_doc::{Document, Node, NodeKind, Symbol, VariantLookup, live, symbol_overrides};

use super::Spots;
use super::definitions::{Definitions, Question};
use super::mixes::Mixes;

/// How many objects all the copies hold at most, and how many all the keys and steps of the blends that
/// become groups. Instances past that keep the overprints of their symbol's art, and mix their stain with
/// its amounts on a plate.
const MAX_COPIED_OBJECTS: usize = 200_000;

/// How many times [`MAX_COPIED_OBJECTS`] the steps and copies hold at most that are made for blends that
/// then stay live. Blends after that stay live untried.
const MAX_FAILED_TRIES: usize = 10;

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
    copies.visit(art);
    copies.settle_pending();
    for n in out.patterns.iter_mut().filter(|p| spots.patterns.contains(&p.name)).flat_map(|p| &mut p.art) {
        copies.visit(Arc::make_mut(n));
    }
    copies.settle_pending();
    for SymbolCopy { key: (from, _), symbol, .. } in copies.made {
        out.copy_symbol_placement(d, &from, &symbol.name);
        made.insert(symbol.name.clone());
        out.symbols.push(symbol);
    }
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
    copies.settle_pending();
    for n in d.patterns.iter().filter(|p| spots.patterns.contains(&p.name)).flat_map(|p| &p.art) {
        let mut n = Arc::clone(n);
        copies.visit(Arc::make_mut(&mut n));
    }
    copies.settle_pending();
    copies.found_mix()
}

/// A copy of a symbol.
struct SymbolCopy {
    /// The name of the symbol, and what an instance does to it, empty for one that does not repaint it.
    key: (String, String),
    symbol: Symbol,
    /// Whether its own art is still to be visited.
    waiting: bool,
    /// Whether an instance or a blend in its own art did not fit, or the visit to that art is not over.
    short: bool,
    /// Whether neither it nor a copy that it shows at any depth is waiting or short.
    whole: bool,
    /// The copies that its own art shows, by their places in [`Copies::made`].
    shows: Vec<usize>,
}

struct Copies<'a> {
    d: &'a Document,
    /// The symbols and variants of [`Self::d`] by name.
    symbols: VariantLookup,
    /// What makes the plates of a symbol's art depend on the paints it shows. Nested stains can mix with
    /// paints from an enclosing instance. With overprints, any instance counts because its art can
    /// overprint.
    depends_on_paints: Question,
    /// The copies, in the order in which they were made.
    made: Vec<SymbolCopy>,
    /// The place in [`Self::made`] of the copy with each [`SymbolCopy::key`].
    places: BTreeMap<(String, String), usize>,
    definitions: Definitions<'a>,
    /// The copies whose own art is still to be visited, and those among them that a blend had visited.
    pending: Vec<usize>,
    /// The copies that the art visited now shows.
    uses: Vec<usize>,
    /// How many objects more copies can hold.
    objects_left: usize,
    /// How many objects more keys and steps of blends can hold.
    steps_left: usize,
    /// How many objects more can be made for blends that then stay live.
    tries_left: usize,
    /// Whether the steps of a blend and their copies are being made, to be kept only when all fit
    /// ([`Self::copies_fit`]).
    trying: bool,
    /// Whether an instance or a blend in the art visited now did not fit in what was left.
    refused: bool,
    /// Looks at the instances that get no copy ([`leaves_mixes`]). No more copies are made once it finds
    /// a mix.
    mixes: Option<Mixes<'a>>,
}

impl<'a> Copies<'a> {
    /// `overprints` is [`Spots::overprints`].
    fn new(d: &'a Document, overprints: bool) -> Self {
        Self {
            d,
            symbols: VariantLookup::default(),
            depends_on_paints: if overprints { Question::OverprintsOrInstances } else { Question::MixedPaints },
            made: vec![],
            places: BTreeMap::new(),
            definitions: Definitions::new(d),
            pending: vec![],
            uses: vec![],
            objects_left: max_copied_objects(),
            steps_left: max_copied_objects(),
            tries_left: max_copied_objects().saturating_mul(MAX_FAILED_TRIES),
            trying: false,
            refused: false,
            mixes: None,
        }
    }

    /// Visit the art of the copies that wait for it.
    fn settle_pending(&mut self) {
        while !self.found_mix()
            && let Some(place) = self.pending.pop()
        {
            if self.made[place].waiting {
                self.settle(place);
            }
        }
    }

    /// Visit the art of the copy at `place` in [`Self::made`], which waits for it.
    fn settle(&mut self, place: usize) {
        let copy = &mut self.made[place];
        (copy.waiting, copy.short) = (false, true);
        let mut art = Arc::clone(&copy.symbol.art);
        let (uses, refused) = (mem::take(&mut self.uses), mem::take(&mut self.refused));
        self.visit_shown(Arc::make_mut(&mut art));
        let shows = mem::replace(&mut self.uses, uses);
        let short = mem::replace(&mut self.refused, refused);
        let copy = &mut self.made[place];
        copy.symbol.art = art;
        (copy.short, copy.shows) = (short, shows);
    }

    /// Whether no more art is to be visited: a mix was found, or the blend that is tried does not fit.
    fn stops(&self) -> bool {
        self.found_mix() || self.try_failed()
    }

    /// Whether the steps of the blend that is tried, or the copies for them, do not fit.
    fn try_failed(&self) -> bool {
        self.trying && self.refused
    }

    /// Whether [`Self::mixes`] found a stain that mixes the amounts of two inks.
    fn found_mix(&self) -> bool {
        self.mixes.as_ref().is_some_and(|mixes| mixes.found)
    }

    /// Note whether `n`, whose instances keep their symbols, or art in those symbols mixes the amounts of
    /// two inks. A blend that does not fit is looked at whole, not the steps tried for it.
    fn note_left(&mut self, n: &Node) {
        if self.try_failed() {
            return;
        }
        if let Some(mixes) = &mut self.mixes {
            mixes.look_at(n);
        }
    }

    /// Point the instances and inline graphics shown in `n` at copies of their symbols.
    fn visit(&mut self, n: &mut Node) {
        if n.visible && !self.stops() {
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
            NodeKind::Blend { .. } => self.visit_blend(n),
            // The color each copy samples replaces the instance's own paints and what they mix.
            NodeKind::Repeat(spec) if spec.samples_colors() => {}
            // A compound path paints with its own fills and strokes, not with those of its members.
            NodeKind::Compound { .. } => {}
            _ => self.visit_children(n),
        }
    }

    fn visit_children(&mut self, n: &mut Node) {
        for c in n.children_mut().into_iter().flatten() {
            self.visit(Arc::make_mut(c));
        }
    }

    /// Make the blend `n` the group of its keys and steps, whose instances draw copies, when an instance
    /// in it can need one. The blend stays live when the group, or a copy that its instances or the art of
    /// their copies need at any depth, does not fit in what is left of [`MAX_COPIED_OBJECTS`]. All steps of
    /// a blend are then drawn alike. A blend that stays live leaves the room to later ones.
    fn visit_blend(&mut self, n: &mut Node) {
        if !symbol_overrides::blends_a_stain(n) && !self.shows_repainted(n) {
            return self.note_left(n);
        }
        let steps_left = self.steps_left;
        let Some(mut group) = self.steps_of(n) else { return self.note_left(n) };
        if self.trying {
            // A blend in the steps or copies of the one that is tried, which fits only as a whole.
            self.visit_children(&mut group);
            *n = group;
        } else if self.copies_fit(&mut group) {
            *n = group;
        } else {
            self.tries_left = self.tries_left.saturating_sub(steps_left - self.steps_left);
            self.steps_left = steps_left;
            self.note_left(n);
        }
    }

    /// Point the instances and inline graphics in `group`, the keys and steps of a blend, at copies of their
    /// symbols, and visit the art of the copies that it shows at any depth. `false` when one of them does
    /// not fit, with [`Self::made`] and the room for copies as they were.
    fn copies_fit(&mut self, group: &mut Node) -> bool {
        let (made, pending, objects_left) = (self.made.len(), self.pending.len(), self.objects_left);
        let (uses, refused) = (mem::take(&mut self.uses), mem::take(&mut self.refused));
        self.trying = true;
        self.visit_children(group);
        let mut fits = !self.refused;
        let mut wanted = self.uses.clone();
        let mut reached = BTreeSet::new();
        // The copies that waited, with their art as it was.
        let mut settled = vec![];
        let mut work = 0_usize;
        while fits
            && !self.found_mix()
            && let Some(place) = wanted.pop()
        {
            if self.made[place].whole || !reached.insert(place) {
                continue;
            }
            if self.made[place].waiting {
                let art = Arc::clone(&self.made[place].symbol.art);
                work = work.saturating_add(art.count_with_masks());
                settled.push((place, art));
                self.settle(place);
            }
            let copy = &self.made[place];
            work = work.saturating_add(copy.shows.len() + 1);
            wanted.extend(&copy.shows);
            fits = !copy.short;
        }
        self.trying = false;
        let shown = mem::replace(&mut self.uses, uses);
        if fits {
            self.refused = refused;
            self.uses.extend(shown);
            for place in reached {
                self.made[place].whole = true;
            }
            return true;
        }
        for (place, art) in settled {
            let copy = &mut self.made[place];
            copy.symbol.art = art;
            (copy.waiting, copy.short) = (true, false);
            copy.shows.clear();
        }
        for copy in self.made.drain(made..) {
            self.places.remove(&copy.key);
        }
        self.pending.truncate(pending);
        self.tries_left = self.tries_left.saturating_sub(work.saturating_add(objects_left - self.objects_left));
        self.objects_left = objects_left;
        self.refused = true;
        false
    }

    /// The group of the keys and steps of the blend `n`, with its objects taken from [`Self::steps_left`].
    /// `None` when they do not fit, when too many objects were made for blends that stay live, or when the
    /// blend makes none.
    fn steps_of(&mut self, n: &Node) -> Option<Node> {
        if self.tries_left == 0 {
            self.refused = true;
            return None;
        }
        let left = Cell::new(Some(self.steps_left));
        let charge = |objects: usize| {
            left.set(left.get().and_then(|left| left.checked_sub(objects)));
            left.get().is_some()
        };
        let group = live::blend_as_group(n, &charge);
        let Some(left) = left.get() else {
            self.refused = true;
            return None;
        };
        let group = group?;
        self.steps_left = left;
        Some(group)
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
        let area = template_name_in(n, |symbol| self.symbols.base_symbol(self.d, symbol)).map(str::to_owned);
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
        let source = self.symbols.symbol(self.d, from)?;
        let key = self.repainted_key(n, from)?;
        if let Some(&place) = self.places.get(&key) {
            return Some(self.show_copy(place));
        }
        let Some(left) = self.objects_left.checked_sub(source.art.count_with_masks().max(1)) else {
            self.refused = true;
            return None;
        };
        self.objects_left = left;
        Some(self.add_copy(key, source, Arc::new(repainted(&source.art, n))))
    }

    /// The [`SymbolCopy::key`] of the copy of symbol `from` in the paints that instance `n` shows it in.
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
        let source = self.symbols.symbol(self.d, from)?;
        let key = (from.to_owned(), String::new());
        if let Some(&place) = self.places.get(&key) {
            return Some(self.show_copy(place));
        }
        let shows = self.definitions.any(from, Question::Repaints);
        shows.then(|| self.add_copy(key, source, source.art.clone()))
    }

    /// Add the copy of symbol `source` for `key`, with the art `art`, as one that the art visited now shows.
    /// Returns its name.
    fn add_copy(&mut self, key: (String, String), source: &Symbol, art: Arc<Node>) -> String {
        let place = self.made.len();
        let mut name = format!("{}\u{0}{place}", source.name);
        while self.symbols.place(self.d, &name).is_some() {
            name.push('+');
        }
        self.places.insert(key.clone(), place);
        let symbol = Symbol { name, art, ..source.clone() };
        self.made.push(SymbolCopy { key, symbol, waiting: true, short: false, whole: false, shows: vec![] });
        self.pending.push(place);
        self.show_copy(place)
    }

    /// Note that the art visited now shows the copy at `place` in [`Self::made`]. Returns its name.
    fn show_copy(&mut self, place: usize) -> String {
        self.uses.push(place);
        self.made[place].symbol.name.clone()
    }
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
    use craft_geom::{Affine, Point, Rect, shapes};
    use vectorcraft_color::Color;
    use vectorcraft_doc::{Appearance, AppearanceItem, BlendSpacing, BlendSpec, CharStyle, FillLayer, InlineArt, NodeId, TextObject, TextRun};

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
            assert_eq!((copies.definitions.scans, copies.made.len()), (scans, copies_made), "{stain:?}");
        }
    }

    /// Many stained instances that each draw a variant of one symbol get copies, and take the name of the symbol,
    /// with one read of the document's symbols.
    #[test]
    fn many_repainted_variants_are_named_with_one_read_of_the_symbols() {
        use vectorcraft_doc::{SymbolVariant, symbols_read};
        const COUNT: usize = 100;
        let mut d = Document::new(40.0, 40.0);
        let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
        let art = Arc::new(Node::path(NodeId(100), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), blue));
        let mut instances = vec![];
        for (i, id) in (0..COUNT).zip(200..) {
            let name = format!("Card {i}");
            d.symbols.push(Symbol { name: name.clone(), art: art.clone(), dynamic: true });
            d.set_symbol_variant(&name, Some(&SymbolVariant { of: "Card".into(), swaps: vec![] }));
            instances.push(Arc::new(instance(id, &name, Some(0.5))));
        }
        // The base symbol is the last one, so that a search for it passes all the others.
        d.symbols.push(Symbol { name: "Card".into(), art, dynamic: true });
        let mut group = Node::group(NodeId(1000), instances);
        let mut copies = Copies::new(&d, false);
        let before = symbols_read();
        copies.visit(&mut group);
        let (read, held) = (symbols_read() - before, d.symbols.len());
        assert!(read <= held, "{read} symbols read, {held} in the document");
        assert_eq!(copies.made.len(), COUNT);
        let names: Vec<Option<&str>> = group.children().into_iter().flatten().map(|n| n.name.as_deref()).collect();
        assert_eq!(names, vec![Some("Card"); COUNT]);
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
            assert_eq!((copies.found_mix(), copies.made.len()), (true, copies_made));
        }
    }

    /// A document with the blue `Mark`, and with `Card`, whose art is a `Mark` that has a red half stain.
    fn marks_and_cards() -> Document {
        let blue = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
        let mark = Node::path(NodeId(100), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), blue);
        let mut card = instance(101, "Mark", Some(0.5));
        card.appearance.fill_mut().unwrap().paint = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let mut d = Document::new(40.0, 40.0);
        d.symbols = [("Mark", mark), ("Card", card)].map(|(name, art)| Symbol { name: name.into(), art: Arc::new(art), dynamic: false }).to_vec();
        d
    }

    /// A blend of two keys with one step.
    fn blend(id: u64, keys: [Node; 2]) -> Node {
        let spec = BlendSpec { spacing: BlendSpacing::Steps(1), no_spine: true, ..Default::default() };
        Node::new(NodeId(id), NodeKind::Blend { children: keys.map(Arc::new).to_vec(), spec: Box::new(spec) })
    }

    fn blended_instances(id: u64, symbol: &str) -> Node {
        blend(id, [instance(id + 1, symbol, Some(0.2)), instance(id + 2, symbol, Some(0.8))])
    }

    fn is_live_blend(n: &Node) -> bool {
        matches!(n.kind, NodeKind::Blend { .. })
    }

    /// The keys and the step of a blend get copies only when there is room for all of them, for those that
    /// the art of the copies needs, also of the copies that other art shows. Their own objects take none of
    /// the room for copies. A blend that stays live leaves the room to a later one.
    #[test]
    fn a_blend_stays_live_unless_every_step_gets_its_copy() {
        let d = marks_and_cards();
        let (marks, cards) = (blended_instances(110, "Mark"), blended_instances(120, "Card"));
        // Each stained `Card` needs a copy of its own and one of the `Mark` in it.
        let (card, like_a_key) = (instance(130, "Card", Some(0.3)), instance(131, "Card", Some(0.2)));
        // The room for copies, the art, whether each object of it is a live blend then, and the copies made.
        for (room, art, live, copies_made) in [
            (2, vec![&marks], vec![true], 0),
            (3, vec![&marks], vec![false], 3),
            (5, vec![&cards], vec![true], 0),
            (6, vec![&cards], vec![false], 6),
            (6, vec![&card, &cards], vec![false, true], 2),
            (7, vec![&card, &cards], vec![false, false], 7),
            (5, vec![&like_a_key, &cards], vec![false, true], 2),
            (6, vec![&like_a_key, &cards], vec![false, false], 6),
            (5, vec![&cards, &marks], vec![true, false], 3),
            (9, vec![&cards, &marks], vec![false, false], 9),
        ] {
            let mut art: Vec<Node> = art.into_iter().cloned().collect();
            let mut copies = Copies::new(&d, false);
            copies.objects_left = room;
            for n in &mut art {
                copies.visit(n);
            }
            copies.settle_pending();
            let found: Vec<bool> = art.iter().map(is_live_blend).collect();
            assert_eq!(found, live, "room for {room}");
            let settled = copies.made.iter().filter(|copy| !copy.waiting).count();
            let made = (copies.made.len(), settled, copies.objects_left);
            assert_eq!(made, (copies_made, copies_made, room - copies_made), "room for {room}");
        }
    }

    /// A blend stays live when one of its keys shows a copy whose art was visited when there was no room
    /// for a copy in it, however much room is left now. Other blends get their copies.
    #[test]
    fn a_blend_that_would_show_an_incomplete_copy_stays_live() {
        let d = marks_and_cards();
        let mut copies = Copies::new(&d, false);
        copies.objects_left = 1;
        copies.visit(&mut instance(130, "Card", Some(0.2)));
        copies.settle_pending();
        assert_eq!((copies.made.len(), copies.objects_left), (1, 0));
        copies.objects_left = 100;
        for (symbol, live, copies_made) in [("Card", true, 1), ("Mark", false, 4)] {
            let mut art = blended_instances(110, symbol);
            copies.visit(&mut art);
            assert_eq!((is_live_blend(&art), copies.made.len()), (live, copies_made), "{symbol}");
        }
        assert_eq!(copies.objects_left, 97);
    }

    /// Blends stay live untried once too many objects were made for blends that did not fit.
    #[test]
    fn blends_stay_live_after_too_many_failed_tries() {
        let d = marks_and_cards();
        for (tries, live) in [(1, [true, true]), (1000, [true, false])] {
            let mut copies = Copies::new(&d, false);
            (copies.objects_left, copies.tries_left) = (5, tries);
            let found = [blended_instances(110, "Card"), blended_instances(120, "Mark")].map(|mut n| {
                copies.visit(&mut n);
                is_live_blend(&n)
            });
            assert_eq!(found, live, "{tries} objects");
        }
    }

    /// The keys and steps of all blends share one limit.
    #[test]
    fn a_blend_stays_live_when_the_steps_before_it_take_the_room() {
        let d = marks_and_cards();
        let blends = [blended_instances(110, "Mark"), blended_instances(120, "Mark")];
        let mut copies = Copies::new(&d, false);
        let room = copies.steps_left;
        copies.visit(&mut blends[0].clone());
        let steps = room - copies.steps_left;
        for (room, live) in [(steps, [false, true]), (2 * steps, [false, false])] {
            let mut copies = Copies::new(&d, false);
            copies.steps_left = room;
            let found = blends.clone().map(|mut n| {
                copies.visit(&mut n);
                is_live_blend(&n)
            });
            assert_eq!(found, live, "room for {room}");
        }
    }

    /// Type in a blend whose inline graphic shows a stained instance draws a copy of its symbol in the keys
    /// and the step when the copy of the stained symbol fits.
    #[test]
    fn a_blend_of_type_shows_copies_in_its_inline_graphics() {
        let d = marks_and_cards();
        let text = |id, x: f64| {
            let mut t = TextObject::point(Point::new(x, 0.0), "A", CharStyle::default());
            t.runs.push(TextRun::inline(InlineArt::new("Card"), CharStyle::default()));
            Node::new(NodeId(id), NodeKind::Text(Box::new(t)))
        };
        for (room, live, copies_made) in [(0, true, 0), (1, false, 2)] {
            let mut art = blend(110, [text(111, 0.0), text(112, 60.0)]);
            let mut copies = Copies::new(&d, false);
            copies.objects_left = room;
            copies.visit(&mut art);
            assert_eq!((is_live_blend(&art), copies.made.len()), (live, copies_made), "room for {room}");
            let mut shown = BTreeSet::new();
            art.walk(&mut |n| {
                if let NodeKind::Text(t) = &n.kind {
                    shown.extend(t.runs.iter().filter_map(|r| Some(r.inline.as_ref()?.symbol.clone())));
                }
            });
            assert_eq!((shown.len(), shown.contains("Card")), (1, live), "room for {room}: {shown:?}");
        }
    }
}
