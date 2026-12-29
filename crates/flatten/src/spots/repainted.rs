//! Copies of the symbols whose art an instance repaints, with its own fills and strokes for objects
//! of a dynamic symbol or a stain. Whether art overprints on a plate depends on the paint it shows, and
//! a stain mixes with the art's own colors rather than with their amounts on a plate. An instance that
//! repaints such art therefore draws a copy that holds the paints it shows.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use vectorcraft_color::Paint;
use vectorcraft_doc::repeater_template::template_name_in;
use vectorcraft_doc::{Document, Node, NodeKind, Symbol, symbol_overrides};

use super::Spots;

/// How many objects all the copies hold at most. Instances past that keep the overprints of their
/// symbol's art, and mix their stain with its amounts on a plate.
const MAX_COPIED_OBJECTS: usize = 200_000;

/// Give the instances in `art` and in the symbols and patterns it shows (those of `spots`) that
/// repaint art whose plates depend on the paints it shows copies of their symbols in `out`, a clone of
/// `d`. The copies have the paints that the instances show. Returns the names of the copies.
pub(super) fn copy_symbols(d: &Document, spots: &Spots, out: &mut Document, art: &mut Node) -> BTreeSet<String> {
    let mut copies = Copies { d, names: BTreeMap::new(), depends_on_paints: BTreeMap::new(), pending: vec![], objects_left: MAX_COPIED_OBJECTS };
    copies.visit(art);
    for s in out.symbols.iter_mut().filter(|s| spots.symbols.contains(&s.name)) {
        copies.visit_shown(Arc::make_mut(&mut s.art));
    }
    for n in out.patterns.iter_mut().filter(|p| spots.patterns.contains(&p.name)).flat_map(|p| &mut p.art) {
        copies.visit(Arc::make_mut(n));
    }
    let mut made = BTreeSet::new();
    while let Some((from, mut symbol)) = copies.pending.pop() {
        copies.visit_shown(Arc::make_mut(&mut symbol.art));
        out.copy_symbol_placement(d, &from, &symbol.name);
        made.insert(symbol.name.clone());
        out.symbols.push(symbol);
    }
    made
}

struct Copies<'a> {
    d: &'a Document,
    /// The copy for each symbol and what an instance does to it.
    names: BTreeMap<(String, String), String>,
    /// Whether the plates of each symbol's art depend on the paints it shows ([`depends_on_paints`]).
    depends_on_paints: BTreeMap<String, bool>,
    /// Copies whose own art is still to be visited, each with the name of the symbol it is a copy of.
    pending: Vec<(String, Symbol)>,
    objects_left: usize,
}

impl Copies<'_> {
    /// Point the instances shown in `n` at copies of their symbols.
    fn visit(&mut self, n: &mut Node) {
        if n.visible {
            self.visit_shown(n);
        }
    }

    /// [`Self::visit`] for `n` hidden or not, as an instance shows the root of its symbol's art.
    fn visit_shown(&mut self, n: &mut Node) {
        if symbol_overrides::repaints(n) && n.extras().repeater_color.is_none() {
            self.point_at_copy(n);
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
        let Some(source) = self.d.symbol(from) else { return };
        let mixes = symbol_overrides::mixes_paints(n);
        if !mixes && !*self.depends_on_paints.entry(from.clone()).or_insert_with(|| depends_on_paints(&source.art)) {
            return;
        }
        let stain = symbol_overrides::stain(n).and_then(|(_, amount)| Some((amount, n.appearance.fill()?)));
        let stained_by = stain.map(|(amount, fill)| (&fill.paint, &fill.source_inks, amount));
        let key = (from.clone(), format!("{:?}", (&n.extras().symbol_overrides, stained_by)));
        let name = if let Some(name) = self.names.get(&key) {
            name.clone()
        } else {
            let Some(left) = self.objects_left.checked_sub(source.art.count_with_masks().max(1)) else { return };
            self.objects_left = left;
            let mut name = format!("{from}\u{0}{}", self.names.len());
            while self.d.symbol(&name).is_some() {
                name.push('+');
            }
            let symbol = Symbol { name: name.clone(), art: Arc::new(repainted(&source.art, n)), ..source.clone() };
            self.pending.push((from.clone(), symbol));
            self.names.insert(key, name.clone());
            name
        };
        // The copy holds the mix of a partial stain. A full one stays: it gives the copy the paint it has.
        if stain.is_some_and(|(amount, _)| amount < 1.0) {
            drop_stain(n);
        }
        // A Template Repeater finds the areas it fills by the names of the objects in it.
        let area = template_name_in(n, Some(self.d)).map(str::to_owned);
        n.name = area;
        if let NodeKind::SymbolInstance { symbol, .. } = &mut n.kind {
            *symbol = name;
        }
        n.extras_mut().symbol_overrides.clear();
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

/// Whether the plates of symbol art `n` depend on the paints that an instance gives it: it holds a color
/// that overprints, or an instance that mixes the paints it is given with those of its own symbol.
fn depends_on_paints(n: &Node) -> bool {
    let mut found = n.has_overprint();
    n.walk(&mut |n| {
        found |= match &n.kind {
            NodeKind::Text(t) => t.runs.iter().any(|r| r.style.overprint_fill || r.style.overprint_stroke),
            NodeKind::SymbolInstance { .. } => true,
            _ => false,
        };
    });
    found
}
