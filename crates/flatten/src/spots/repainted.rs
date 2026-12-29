//! Copies of the symbols whose art an instance repaints, with its own fills and strokes for objects
//! of a dynamic symbol or a stain. Whether art overprints on a plate depends on the paint it shows, and
//! a stain mixes with the art's own colors rather than with their amounts on a plate. An instance that
//! repaints such art therefore draws a copy that holds the paints it shows. So does an instance or an
//! inline graphic without paints of its own whose symbol shows such an instance. The symbols of the
//! document stay as they are, for the instances that get no copy.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use vectorcraft_color::Paint;
use vectorcraft_doc::repeater_template::template_name_in;
use vectorcraft_doc::{Document, Node, NodeKind, Symbol, symbol_overrides};

use super::Spots;

/// How many objects all the copies hold at most. Instances past that keep the overprints of their
/// symbol's art, and mix their stain with its amounts on a plate.
const MAX_COPIED_OBJECTS: usize = 200_000;

/// Give the instances in `art`, in the symbols it shows and in its patterns (those of `spots`) that
/// repaint art whose plates depend on the paints it shows copies of their symbols in `out`, a clone of
/// `d`. The copies have the paints that the instances show, and those that `art` draws are made first.
/// Returns the names of the copies.
pub(super) fn copy_symbols(d: &Document, spots: &Spots, out: &mut Document, art: &mut Node) -> BTreeSet<String> {
    let mut copies = Copies {
        d,
        overprints: spots.overprints(),
        names: BTreeMap::new(),
        depends_on_paints: BTreeMap::new(),
        shows_repaints: BTreeMap::new(),
        pending: vec![],
        objects_left: MAX_COPIED_OBJECTS,
    };
    let mut made = BTreeSet::new();
    let mut settle_pending = |copies: &mut Copies<'_>, out: &mut Document| {
        while let Some((from, mut symbol)) = copies.pending.pop() {
            copies.visit_shown(Arc::make_mut(&mut symbol.art));
            out.copy_symbol_placement(d, &from, &symbol.name);
            made.insert(symbol.name.clone());
            out.symbols.push(symbol);
        }
    };
    copies.visit(art);
    settle_pending(&mut copies, out);
    for n in out.patterns.iter_mut().filter(|p| spots.patterns.contains(&p.name)).flat_map(|p| &mut p.art) {
        copies.visit(Arc::make_mut(n));
    }
    settle_pending(&mut copies, out);
    made
}

struct Copies<'a> {
    d: &'a Document,
    /// [`Spots::overprints`].
    overprints: bool,
    /// The copy for each symbol and what an instance does to it, empty for one that does not repaint it.
    names: BTreeMap<(String, String), String>,
    /// Whether the plates of each symbol's art depend on the paints it shows ([`depends_on_paints`]).
    depends_on_paints: BTreeMap<String, bool>,
    /// Whether each symbol shows an instance that repaints its art ([`shows_repaints`]).
    shows_repaints: BTreeMap<String, bool>,
    /// Copies whose own art is still to be visited, each with the name of the symbol it is a copy of.
    pending: Vec<(String, Symbol)>,
    objects_left: usize,
}

impl Copies<'_> {
    /// Point the instances and inline graphics shown in `n` at copies of their symbols.
    fn visit(&mut self, n: &mut Node) {
        if n.visible {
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
                }
            }
        }
        let left = match &n.kind {
            // The steps between two instances of one symbol differ from those between two symbols.
            NodeKind::Blend { .. } => true,
            // The color each copy samples replaces the instance's own paints.
            NodeKind::Repeat(spec) => spec.samples_colors(),
            _ => false,
        };
        if left {
            return;
        }
        for c in n.children_mut().into_iter().flatten() {
            self.visit(Arc::make_mut(c));
        }
    }

    fn point_at_copy(&mut self, n: &mut Node) {
        let NodeKind::SymbolInstance { symbol: from, .. } = &n.kind else { return };
        let repaints = symbol_overrides::repaints(n);
        let copy = if repaints { self.repainted_copy(n, from) } else { self.unpainted_copy(from) };
        let Some(name) = copy else { return };
        // A Template Repeater finds the areas it fills by the names of the objects in it.
        let area = template_name_in(n, Some(self.d)).map(str::to_owned);
        n.name = area;
        if let NodeKind::SymbolInstance { symbol, .. } = &mut n.kind {
            *symbol = name;
        }
        if repaints {
            // The copy holds the mix of a partial stain. A full one stays: it gives the copy the paint it has.
            if symbol_overrides::stain(n).is_some_and(|(_, amount)| amount < 1.0) {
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
        let overprints = self.overprints;
        let mixes = symbol_overrides::mixes_paints(n);
        if !mixes && !*self.depends_on_paints.entry(from.to_owned()).or_insert_with(|| depends_on_paints(d, source, overprints)) {
            return None;
        }
        let stain = symbol_overrides::stain(n).and_then(|(_, amount)| Some((amount, n.appearance.fill()?)));
        let stained_by = stain.map(|(amount, fill)| (&fill.paint, &fill.source_inks, amount));
        let key = (from.to_owned(), format!("{:?}", (&n.extras().symbol_overrides, stained_by)));
        if let Some(name) = self.names.get(&key) {
            return Some(name.clone());
        }
        self.objects_left = self.objects_left.checked_sub(source.art.count_with_masks().max(1))?;
        Some(self.add_copy(key, source, Arc::new(repainted(&source.art, n))))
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
        let shows = *self.shows_repaints.entry(from.to_owned()).or_insert_with(|| shows_repaints(d, source));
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

/// Nested stains can mix with paints from an enclosing instance. With overprints, any instance
/// counts because its art can overprint.
fn depends_on_paints(d: &Document, source: &Symbol, overprints: bool) -> bool {
    let depends = |n: &Node| match &n.kind {
        NodeKind::Text(t) => overprints && t.runs.iter().any(|r| r.style.overprint_fill || r.style.overprint_stroke),
        NodeKind::SymbolInstance { .. } => overprints || symbol_overrides::mixes_paints(n),
        _ => false,
    };
    any_symbol(d, source, &|s| (overprints && s.art.has_overprint()) || any_object(&s.art, &depends))
}

/// Whether the art of `source` shows, at any depth, an instance that repaints its symbol.
fn shows_repaints(d: &Document, source: &Symbol) -> bool {
    any_symbol(d, source, &|s| any_object(&s.art, &symbol_overrides::repaints))
}

/// Whether `found` is true of `source` or of a symbol that an instance or inline graphic in it shows, at
/// any depth.
fn any_symbol<'a>(d: &'a Document, source: &'a Symbol, found: &dyn Fn(&Symbol) -> bool) -> bool {
    let mut seen = BTreeSet::from([source.name.as_str()]);
    let mut pending = vec![source];
    while let Some(source) = pending.pop() {
        if found(source) {
            return true;
        }
        let mut names: Vec<&'a str> = vec![];
        source.art.walk(&mut |n| match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => names.push(symbol),
            NodeKind::Text(t) => names.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|inline| inline.symbol.as_str())),
            _ => {}
        });
        pending.extend(names.into_iter().filter(|name| seen.insert(*name)).filter_map(|name| d.symbol(name)));
    }
    false
}

/// Whether `found` is true of an object in `art`.
fn any_object(art: &Node, found: &dyn Fn(&Node) -> bool) -> bool {
    art.try_walk(&mut |n| if found(n) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }).is_break()
}
