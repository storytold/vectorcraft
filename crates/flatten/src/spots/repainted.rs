//! Copies of the symbols whose art an instance repaints, with its own fills and strokes for objects
//! of a dynamic symbol or a stain. Whether art overprints on a plate depends on the paint it shows,
//! so an instance that repaints overprinting art draws a copy whose overprints fit its own paints.

use std::collections::BTreeMap;
use std::sync::Arc;

use vectorcraft_color::Paint;
use vectorcraft_doc::repeater_template::template_name_in;
use vectorcraft_doc::{Document, Node, NodeKind, Symbol, symbol_overrides};

use super::Spots;

/// How many objects all the copies hold at most. Instances past that keep the overprints of their
/// symbol's art.
const MAX_COPIED_OBJECTS: usize = 200_000;

/// The color that an instance's fill mixes into the solid paints of its symbol's art
/// ([`symbol_overrides::stain`]).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Stain {
    /// The paints that make it: the instance's fill, with those of the stains around it.
    paints: Vec<Paint>,
    /// Whether it replaces the paints of the art.
    covers: bool,
}

impl Stain {
    /// The stain of instance `n` in art stained by `outer`.
    fn of(n: &Node, outer: Option<&Self>) -> Option<Self> {
        let (_, amount) = symbol_overrides::stain(n)?;
        Some(Self { paints: Self::mixed(outer, &n.appearance.fill_paint()), covers: amount >= 1.0 })
    }

    /// The paints that paint `p` of art stained by `stain` shows.
    pub fn mixed(stain: Option<&Self>, p: &Paint) -> Vec<Paint> {
        let Some(stain) = stain.filter(|_| matches!(p, Paint::Solid { .. })) else { return vec![p.clone()] };
        let mut paints = stain.paints.clone();
        if !stain.covers && !paints.contains(p) {
            paints.push(p.clone());
        }
        paints
    }
}

/// Give the instances in `art` and in the symbols and patterns it shows (those of `spots`) that
/// repaint overprinting art copies of their symbols in `out`, a clone of `d`. The copies have the
/// instances' own fills and strokes in place. Returns the stain of each copy, by name.
pub(super) fn copy_symbols(d: &Document, spots: &Spots, out: &mut Document, art: &mut Node) -> BTreeMap<String, Option<Stain>> {
    let mut copies = Copies { d, names: BTreeMap::new(), overprinting: BTreeMap::new(), pending: vec![], objects_left: MAX_COPIED_OBJECTS };
    copies.visit(art, None);
    for s in out.symbols.iter_mut().filter(|s| spots.symbols.contains(&s.name)) {
        copies.visit_shown(Arc::make_mut(&mut s.art), None);
    }
    for n in out.patterns.iter_mut().filter(|p| spots.patterns.contains(&p.name)).flat_map(|p| &mut p.art) {
        copies.visit(Arc::make_mut(n), None);
    }
    let mut stains = BTreeMap::new();
    while let Some(SymbolCopy { from, mut symbol, stain }) = copies.pending.pop() {
        copies.visit_shown(Arc::make_mut(&mut symbol.art), stain.as_ref());
        out.copy_symbol_placement(d, &from, &symbol.name);
        stains.insert(symbol.name.clone(), stain);
        out.symbols.push(symbol);
    }
    stains
}

struct SymbolCopy {
    /// The name of the symbol it is a copy of.
    from: String,
    symbol: Symbol,
    stain: Option<Stain>,
}

struct Copies<'a> {
    d: &'a Document,
    /// The copy for each symbol and what an instance does to it.
    names: BTreeMap<(String, String), String>,
    /// Whether each symbol's art overprints ([`overprints`]), by its name and whether it is stained.
    overprinting: BTreeMap<(String, bool), bool>,
    /// Copies whose own art is still to be visited.
    pending: Vec<SymbolCopy>,
    objects_left: usize,
}

impl Copies<'_> {
    /// Point the instances shown in `n`, art stained by `stain`, at copies of their symbols.
    fn visit(&mut self, n: &mut Node, stain: Option<&Stain>) {
        if n.visible {
            self.visit_shown(n, stain);
        }
    }

    /// [`Self::visit`] for `n` hidden or not, as an instance shows the root of its symbol's art.
    fn visit_shown(&mut self, n: &mut Node, stain: Option<&Stain>) {
        if symbol_overrides::repaints(n) && n.extras().repeater_color.is_none() {
            self.point_at_copy(n, stain);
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
            self.visit(Arc::make_mut(c), stain);
        }
    }

    fn point_at_copy(&mut self, n: &mut Node, outer: Option<&Stain>) {
        let NodeKind::SymbolInstance { symbol: from, .. } = &n.kind else { return };
        let Some(source) = self.d.symbol(from) else { return };
        let stain = Stain::of(n, outer);
        if !*self.overprinting.entry((from.clone(), stain.is_some())).or_insert_with(|| overprints(&source.art, stain.is_some())) {
            return;
        }
        let key = (from.clone(), format!("{:?}", (&n.extras().symbol_overrides, &stain)));
        let name = if let Some(name) = self.names.get(&key) {
            name.clone()
        } else {
            let Some(left) = self.objects_left.checked_sub(source.art.count_with_masks().max(1)) else { return };
            self.objects_left = left;
            let mut name = format!("{from}\u{0}{}", self.names.len());
            while self.d.symbol(&name).is_some() {
                name.push('+');
            }
            let mut symbol = Symbol { name: name.clone(), ..source.clone() };
            symbol_overrides::apply(Arc::make_mut(&mut symbol.art), &n.extras().symbol_overrides);
            self.pending.push(SymbolCopy { from: from.clone(), symbol, stain });
            self.names.insert(key, name.clone());
            name
        };
        // A Template Repeater finds the areas it fills by the names of the objects in it.
        let area = template_name_in(n, Some(self.d)).map(str::to_owned);
        n.name = area;
        if let NodeKind::SymbolInstance { symbol, .. } = &mut n.kind {
            *symbol = name;
        }
        n.extras_mut().symbol_overrides.clear();
    }
}

/// Whether symbol art `n` holds a color that overprints or, when it is `stained`, an instance whose
/// art the stain reaches.
fn overprints(n: &Node, stained: bool) -> bool {
    let mut found = n.has_overprint();
    n.walk(&mut |n| {
        found |= match &n.kind {
            NodeKind::Text(t) => t.runs.iter().any(|r| r.style.overprint_fill || r.style.overprint_stroke),
            NodeKind::SymbolInstance { .. } => stained && symbol_overrides::stain(n).is_some(),
            _ => false,
        };
    });
    found
}
