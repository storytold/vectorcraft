//! Stains that mix the amounts of each ink on a plate. The mix of two different inks prints in process
//! colors. An instance that keeps its symbol instead mixes what each plate shows of the two, which leaves
//! ink on the plate of a spot ink.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use vectorcraft_color::Paint;
use vectorcraft_doc::blend::member_pairs_of;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeKind, symbol_overrides};
use vectorcraft_render::effects;

use super::Spots;

/// How many objects the art of symbols holds at most that is copied to look at it in the paints that an
/// instance gives it. Art past that is not looked at.
const MAX_REPAINTED_OBJECTS: usize = 200_000;

/// The swatch of a solid paint that prints on a plate of its own, `None` for one in process colors.
type OwnInk = Option<String>;

/// Looks for such stains in the art whose instances keep their symbols.
pub(super) struct Mixes<'a> {
    d: &'a Document,
    spots: &'a Spots,
    /// The spot swatches that the job prints in process colors.
    converted: &'a BTreeSet<String>,
    /// The inks of the solid paints that a stain reaches in each symbol ([`Self::art_inks`]).
    inks: BTreeMap<&'a str, BTreeSet<OwnInk>>,
    /// The symbols whose art was looked at, each with the paints that an instance gives it.
    seen: BTreeSet<(&'a str, String)>,
    objects_left: usize,
    /// Whether there is such a stain.
    pub found: bool,
}

/// The top fill of a key, hidden or not, when it has a solid color.
struct KeyFill {
    visible: bool,
    opacity: f32,
    ink: OwnInk,
}

impl<'a> Mixes<'a> {
    pub(super) fn new(d: &'a Document, spots: &'a Spots, converted: &'a BTreeSet<String>) -> Self {
        Self { d, spots, converted, inks: BTreeMap::new(), seen: BTreeSet::new(), objects_left: MAX_REPAINTED_OBJECTS, found: false }
    }

    /// Look at `n`, art whose instances keep their symbols, and at the symbols that it shows. Its root
    /// draws, hidden or not.
    pub(super) fn look_at(&mut self, n: &Node) {
        let mut pending = vec![];
        self.look_at_art(n, &mut pending);
        while !self.found
            && let Some(art) = pending.pop()
        {
            self.look_at_art(&art, &mut pending);
        }
    }

    /// [`Self::look_at`] for the art of the symbol `name`.
    pub(super) fn look_at_symbol(&mut self, name: &str) {
        if let Some(art) = self.symbol_art(name) {
            self.look_at(&art);
        }
    }

    /// [`Self::look_at`] for `n` alone. The art of the symbols that it shows goes to `pending`.
    fn look_at_art(&mut self, n: &Node, pending: &mut Vec<Cow<'a, Node>>) {
        each_shown(n, false, &mut |n| match &n.kind {
            _ if self.found => {}
            NodeKind::Blend { children, .. } => {
                self.found = children.windows(2).any(|keys| self.steps_mix(&keys[0], &keys[1]));
            }
            NodeKind::Text(t) => {
                pending.extend(t.runs.iter().filter_map(|r| self.symbol_art(&r.inline.as_ref()?.symbol)));
            }
            // The color that a copy in a Repeater samples covers all that its symbol mixes.
            NodeKind::SymbolInstance { symbol, .. } if n.extras().repeater_color.is_none() => {
                self.found = self.instance_mixes(n, symbol);
                if !self.found {
                    pending.extend(self.instance_art(n, symbol));
                }
            }
            _ => {}
        });
    }

    /// The art of the symbol `name` in its own paints, the first time that it is asked for.
    fn symbol_art(&mut self, name: &str) -> Option<Cow<'a, Node>> {
        let symbol = self.d.symbol(name)?;
        let art: &'a Node = &symbol.art;
        self.seen.insert((symbol.name.as_str(), String::new())).then_some(Cow::Borrowed(art))
    }

    /// The art of `symbol` in the paints that instance `n` gives it, the first time that it is asked for.
    /// A full stain, too, leaves the opacities of the fills with which instances in the art stain theirs.
    fn instance_art(&mut self, n: &Node, symbol: &str) -> Option<Cow<'a, Node>> {
        let source = self.d.symbol(symbol)?;
        let mut holds_instance = false;
        source.art.walk(&mut |c| holds_instance |= matches!(c.kind, NodeKind::SymbolInstance { .. }));
        if !holds_instance || !symbol_overrides::repaints(n) {
            return self.symbol_art(symbol);
        }
        let stain = n.appearance.fill().map(|f| (f.visible, f.opacity, &f.paint));
        if !self.seen.insert((source.name.as_str(), format!("{:?}", (&n.extras().symbol_overrides, stain)))) {
            return None;
        }
        let Some(left) = self.objects_left.checked_sub(source.art.count_with_masks().max(1)) else {
            // Art that is not looked at can mix them.
            self.found = true;
            return None;
        };
        self.objects_left = left;
        Some(Cow::Owned(symbol_overrides::instance_art(&source.art, n)))
    }

    /// Whether the stain of instance `n` of `symbol`, or the tint that it gives an object of its symbol,
    /// is partial and in another ink than a paint it mixes with.
    fn instance_mixes(&mut self, n: &Node, symbol: &str) -> bool {
        if !symbol_overrides::mixes_paints(n) {
            return false;
        }
        let partly = |amount: f32| amount > 0.0 && amount < 1.0;
        let Some(source) = self.d.symbol(symbol) else { return false };
        // A full stain covers the solid paints that a tint mixes. Those of an instance in the art are looked
        // at with the art that it shows.
        if self.key_fill(n).is_some_and(|f| f.visible && f.opacity >= 1.0) {
            return false;
        }
        let mut mixed = false;
        symbol_overrides::each_tint(&source.art, &n.extras().symbol_overrides, &mut |o, below| {
            let tint = o.fill.as_ref().filter(|_| !mixed && o.tint.is_some_and(partly)).and_then(|p| self.ink(p));
            mixed |= tint.is_some_and(|tint| mixes(&tint, &self.art_inks(below)));
        });
        if mixed {
            return true;
        }
        let Some(stain) = self.key_fill(n).filter(|f| f.visible && partly(f.opacity)) else { return false };
        mixes(&stain.ink, &self.instance_inks(n, symbol))
    }

    /// Whether a step between the keys `a` and `b` of a blend, or between two members of them that blend,
    /// can be such an instance. A step that is a copy of an instance takes the fills of the keys as its
    /// stain, with an opacity between theirs.
    fn steps_mix(&mut self, a: &Node, b: &Node) -> bool {
        if let Some(pairs) = member_pairs_of(a, b) {
            return pairs.into_iter().any(|pair| matches!(pair, (Some(a), Some(b)) if self.steps_mix(a, b)));
        }
        let mut below = BTreeSet::new();
        for key in [a, b] {
            if let NodeKind::SymbolInstance { symbol, .. } = &key.kind {
                below.append(&mut self.instance_inks(key, symbol));
            }
        }
        let fills: Vec<KeyFill> = [a, b].into_iter().filter_map(|key| self.key_fill(key)).collect();
        let partial = fills.iter().any(|f| f.opacity < 1.0) && fills.iter().any(|f| f.opacity > 0.0);
        partial && fills.iter().any(|f| f.visible) && fills.iter().any(|f| mixes(&f.ink, &below))
    }

    fn key_fill(&self, n: &Node) -> Option<KeyFill> {
        let fill = n.appearance.fill()?;
        Some(KeyFill { visible: fill.visible, opacity: fill.opacity, ink: self.ink(&fill.paint)? })
    }

    /// The inks that the stain of instance `n` reaches in the art of `symbol`.
    fn instance_inks(&mut self, n: &Node, symbol: &str) -> BTreeSet<OwnInk> {
        let Some(source) = self.d.symbol(symbol) else { return BTreeSet::new() };
        if !n.extras().symbol_overrides.is_empty() {
            return self.art_inks(&symbol_overrides::dynamic_art(&source.art, n));
        }
        if let Some(known) = self.inks.get(source.name.as_str()) {
            return known.clone();
        }
        let found = self.art_inks(&source.art);
        self.inks.insert(source.name.as_str(), found.clone());
        found
    }

    /// The inks of the solid paints that a stain reaches in `art`: those that it shows, without those of
    /// the symbols in it. Of an instance in it, a stain reaches the fill that stains the instance.
    fn art_inks(&self, art: &Node) -> BTreeSet<OwnInk> {
        let mut found = BTreeSet::new();
        each_shown(art, false, &mut |n| {
            let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
            let rows = n.appearance.items.iter().filter(|item| draws(item) && (!instance || item.is_fill()));
            found.extend(rows.filter_map(|item| self.ink(item.paint())));
            match &n.kind {
                NodeKind::Text(t) => {
                    let frame = t.type_path_paint.iter().flat_map(|look| &look.items).filter(|item| draws(item)).map(AppearanceItem::paint);
                    let strokes = t.runs.iter().filter(|r| r.style.stroke_width > 0.0).map(|r| &r.style.stroke);
                    let characters = t.runs.iter().map(|r| &r.style.fill).chain(strokes);
                    found.extend(characters.chain(frame).filter_map(|p| self.ink(p)));
                }
                NodeKind::Mesh(mesh) => found.extend(mesh.points.iter().map(|p| self.own_ink(p.swatch.as_deref()))),
                _ => {}
            }
        });
        found
    }

    /// The ink of `p`, `None` for a paint that is no solid color.
    fn ink(&self, p: &Paint) -> Option<OwnInk> {
        let Paint::Solid { swatch, .. } = p else { return None };
        Some(self.own_ink(swatch.as_deref()))
    }

    fn own_ink(&self, swatch: Option<&str>) -> OwnInk {
        let name = swatch.filter(|name| !self.converted.contains(*name))?;
        let printed = self.spots.ink_name(Some(name))?;
        let own = self.spots.on_process_plates(printed) || self.spots.inks().any(|ink| ink == printed);
        own.then(|| name.to_owned())
    }
}

/// Whether a stain in the ink `stain` over solid paints in the inks `below` mixes two inks. The mix of two
/// tints of one swatch, or of two process colors, stays in their ink.
fn mixes(stain: &OwnInk, below: &BTreeSet<OwnInk>) -> bool {
    below.iter().any(|ink| ink != stain)
}

fn draws(item: &AppearanceItem) -> bool {
    effects::paints(item) && item.opacity() > 0.0
}

/// Run `look` on `n` and the objects in it that draw, or on all of them in a blend (`steps`), whose steps
/// also show hidden keys. The members of a compound path and the sources of a Repeater that samples its
/// colors draw none of their paints.
fn each_shown(n: &Node, steps: bool, look: &mut dyn FnMut(&Node)) {
    look(n);
    if matches!(n.kind, NodeKind::Compound { .. }) || matches!(&n.kind, NodeKind::Repeat(spec) if spec.samples_colors()) {
        return;
    }
    let steps = steps || matches!(n.kind, NodeKind::Blend { .. });
    for c in n.children().into_iter().flatten().filter(|c| steps || c.visible) {
        each_shown(c, steps, look);
    }
}
