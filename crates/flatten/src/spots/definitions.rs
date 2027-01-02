//! What the art of symbols shows at any depth. The objects of each symbol are looked at once.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use vectorcraft_doc::{Document, Node, NodeKind, symbol_overrides};

/// Visits the objects in `art`, including the art of enabled opacity masks.
pub(crate) fn walk_with_enabled_masks<'a>(art: &'a Node, visit: &mut impl FnMut(&'a Node)) {
    art.walk(&mut |n| {
        visit(n);
        if let Some(mask) = n.extras().mask.as_ref().filter(|m| !m.disabled) {
            walk_with_enabled_masks(&mask.art, visit);
        }
    });
}

/// The symbols that `n` itself shows, as an instance or in inline graphics.
pub(crate) fn own_symbols(n: &Node) -> impl Iterator<Item = &str> {
    let (instance, runs) = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => (Some(symbol.as_str()), &[][..]),
        NodeKind::Text(t) => (None, t.runs.as_slice()),
        _ => (None, &[][..]),
    };
    instance.into_iter().chain(runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.symbol.as_str()))
}

/// What to look for in the art of a symbol and of the symbols that it shows.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Question {
    /// A fill, stroke, character or image color that overprints.
    Overprints,
    /// Art whose plates depend on the paints that an instance gives it, in a job that shows overprints:
    /// [`Self::Overprints`], or any instance, as its art can overprint.
    OverprintsOrInstances,
    /// An instance whose stain or tint mixes with its art ([`symbol_overrides::mixes_paints`]), or a blend
    /// whose steps can be such instances ([`symbol_overrides::blends_a_stain`]).
    MixedPaints,
    /// An instance that repaints its symbol ([`symbol_overrides::repaints`]), or a blend whose steps can be
    /// such instances.
    Repaints,
    /// A placed document.
    PlacedDocuments,
}

/// The symbols of a document that were looked at.
pub(super) struct Definitions<'a> {
    d: &'a Document,
    found: BTreeMap<&'a str, Definition<'a>>,
    answers: BTreeMap<(Question, &'a str), bool>,
    /// How many times the objects of a symbol were looked at.
    #[cfg(test)]
    pub(super) scans: usize,
}

impl<'a> Definitions<'a> {
    pub(super) fn new(d: &'a Document) -> Self {
        Self {
            d,
            found: BTreeMap::new(),
            answers: BTreeMap::new(),
            #[cfg(test)]
            scans: 0,
        }
    }

    /// Whether the art of symbol `name`, or of a symbol that an instance or inline graphic in it shows at
    /// any depth, has what `question` asks for.
    pub(super) fn any(&mut self, name: &str, question: Question) -> bool {
        if let Some(&known) = self.answers.get(&(question, name)) {
            return known;
        }
        let d = self.d;
        let Some(symbol) = d.symbol(name) else { return false };
        let mut seen = BTreeSet::from([symbol.name.as_str()]);
        let mut pending = vec![symbol.name.as_str()];
        while let Some(next) = pending.pop() {
            let known = self.answers.get(&(question, next)).copied();
            if known == Some(false) {
                continue;
            }
            let Some(definition) = self.definition(next) else { continue };
            if known == Some(true) || definition.has(question) {
                self.answers.insert((question, symbol.name.as_str()), true);
                return true;
            }
            let masks = definition.mask_symbols.iter().filter(|_| question == Question::PlacedDocuments);
            pending.extend(definition.shown.iter().chain(masks).copied().filter(|name| seen.insert(*name)));
        }
        // None of the symbols it shows has it either.
        self.answers.extend(seen.into_iter().map(|name| ((question, name), false)));
        false
    }

    fn definition(&mut self, name: &'a str) -> Option<&Definition<'a>> {
        match self.found.entry(name) {
            Entry::Occupied(known) => Some(known.into_mut()),
            Entry::Vacant(place) => {
                let symbol = self.d.symbol(name)?;
                #[cfg(test)]
                {
                    self.scans += 1;
                }
                Some(place.insert(Definition::of(&symbol.art)))
            }
        }
    }
}

/// What the art of one symbol has, without the art of the symbols it shows.
#[derive(Default)]
struct Definition<'a> {
    overprints: bool,
    mixed_paints: bool,
    repaints: bool,
    has_instance: bool,
    has_placed: bool,
    /// The symbols that its instances and inline graphics show.
    shown: BTreeSet<&'a str>,
    /// The symbols shown in enabled opacity masks.
    mask_symbols: BTreeSet<&'a str>,
}

impl<'a> Definition<'a> {
    fn of(art: &'a Node) -> Self {
        let mut found = Self { overprints: art.has_overprint(), ..Self::default() };
        art.walk(&mut |n| {
            match &n.kind {
                NodeKind::Text(t) => {
                    for r in &t.runs {
                        found.overprints |= r.style.overprint_fill || r.style.overprint_stroke;
                        found.shown.extend(r.inline.as_ref().map(|inline| inline.symbol.as_str()));
                    }
                }
                NodeKind::SymbolInstance { symbol, .. } => {
                    found.has_instance = true;
                    found.mixed_paints |= symbol_overrides::mixes_paints(n);
                    found.repaints |= symbol_overrides::repaints(n);
                    found.shown.insert(symbol.as_str());
                }
                NodeKind::Blend { .. } if symbol_overrides::blends_a_stain(n) => {
                    (found.mixed_paints, found.repaints) = (true, true);
                }
                NodeKind::PlacedDocument(_) => found.has_placed = true,
                _ => {}
            }
            if let Some(mask) = n.extras().mask.as_ref().filter(|m| !m.disabled) {
                walk_with_enabled_masks(&mask.art, &mut |n| {
                    found.has_placed |= matches!(n.kind, NodeKind::PlacedDocument(_));
                    found.mask_symbols.extend(own_symbols(n));
                });
            }
        });
        found
    }

    fn has(&self, question: Question) -> bool {
        match question {
            Question::Overprints => self.overprints,
            Question::OverprintsOrInstances => self.overprints || self.has_instance,
            Question::MixedPaints => self.mixed_paints,
            Question::Repaints => self.repaints,
            Question::PlacedDocuments => self.has_placed,
        }
    }
}
