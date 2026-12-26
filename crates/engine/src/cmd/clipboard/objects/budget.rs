//! The limits on the symbol art in one copy. Instances of symbols that hold several instances of
//! others multiply at each level, which the limit on nesting does not stop.

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData};
use vectorcraft_doc::blend::blend_steps;
use vectorcraft_doc::{Document, MAX_SYMBOL_NODES, Node, NodeKind};
use vectorcraft_render::effects::SYMBOL_ART_MAX_NODES;

/// A path counts as one more object for each of this many anchor points, and an image for each of
/// this many bytes: every instance writes them again.
const ANCHORS_AN_OBJECT: usize = 32;
const IMAGE_BYTES_AN_OBJECT: usize = 1 << 16;
/// The objects that a fallback of an object in symbol art, or of one that shows some, counts as at
/// least.
const FALLBACK_OBJECTS: u64 = 512;
/// The objects that a placed document counts as in a PNG that draws it. Its file is not opened to
/// count them.
pub(super) const PLACED_FILE_OBJECTS: u64 = MAX_SYMBOL_NODES / 256;

/// The copy has no room left for the art of a symbol instance.
#[derive(Debug, PartialEq)]
pub(super) struct NoRoom;

/// What the symbol instances of one copy may still make.
pub(super) struct SymbolBudget {
    /// Objects of symbol art, in the objects written and in those that Object › Expand gives for a
    /// fallback, and of the art that the fills and strokes of groups make for a fallback.
    left: u64,
    /// Objects of symbol art that the PNGs of fallbacks draw, those made and then dropped for lack of
    /// room, and the cost of the fallbacks in symbol art.
    fallbacks_left: u64,
    /// How many times there was no room for art.
    refusals: u64,
    /// The objects that the art of each symbol counted so far shows, by name and by whether a PNG draws
    /// it ([`Self::shown`]).
    arts: HashMap<(String, bool), u64>,
}

impl Default for SymbolBudget {
    fn default() -> Self {
        Self::with_room(SYMBOL_ART_MAX_NODES)
    }
}

impl SymbolBudget {
    /// A budget with room for `left` objects of symbol art.
    pub(super) fn with_room(left: u64) -> Self {
        Self { left, fallbacks_left: MAX_SYMBOL_NODES, refusals: 0, arts: HashMap::new() }
    }

    /// How many times there was no room for art so far.
    pub(super) fn refusals(&self) -> u64 {
        self.refusals
    }

    /// Whether there is room for `objects` more. They are not counted yet.
    pub(super) fn has_room(&mut self, objects: u64) -> bool {
        let fits = objects <= self.left;
        self.refusals += u64::from(!fits);
        fits
    }

    /// Count the art of each symbol again, for a document whose symbols are not those counted so far.
    pub(super) fn forget_symbols(&mut self) {
        self.arts.clear();
    }

    /// The objects of symbol art that the copy may still make.
    pub(super) fn left(&self) -> u64 {
        self.left
    }

    /// Give back the room taken since there were `left` objects left, for art that is dropped. It
    /// counts with the fallbacks instead.
    pub(super) fn give_back(&mut self, left: u64) {
        self.fallbacks_left = self.fallbacks_left.saturating_sub(left.saturating_sub(self.left));
        self.left = left;
    }

    /// The art that `make` gives symbol instance `n` of `doc`, when there is room for all that `n`
    /// shows, the instances in its art included. That is counted before `make` runs. The art counts
    /// against the budget without that of the instances in it, which count when their own art is made.
    pub(super) fn instance(&mut self, doc: &Document, n: &Node, make: impl FnOnce() -> Option<Node>) -> Result<Option<Node>, NoRoom> {
        self.room_for(doc, n)?;
        let Some(art) = make() else { return Ok(None) };
        self.spend(weight(doc, &art))?;
        Ok(Some(art))
    }

    /// Type `n` of `doc` as `make` draws it, with the art of its inline graphics in groups marked
    /// [`vectorcraft_doc::NodeExtras::inline_art`], when there is room for all that the graphics show.
    /// That is counted before `make` runs ([`Self::take`]). The copies that effects in the graphics make
    /// are known only from the art, so what it holds beyond that count is counted after. Art that does
    /// not fit then is dropped.
    pub(super) fn graphics(&mut self, doc: &Document, n: &Node, make: impl FnOnce() -> Option<Node>) -> Result<Option<Node>, NoRoom> {
        let before = self.left;
        self.take(doc, n)?;
        let taken = before - self.left;
        let art = make();
        let more = art.as_ref().map_or(0, |art| graphics_weight(doc, art).saturating_sub(taken));
        let fits = self.spend(more);
        if art.is_none() || fits.is_err() {
            self.give_back(before);
        }
        fits.map(|()| art)
    }

    /// The objects that the symbol instances and inline graphics in `n`, an object of `doc`, show, the
    /// instances in that art included, when there is room for all of them. They are not counted yet.
    pub(super) fn room_for(&mut self, doc: &Document, n: &Node) -> Result<u64, NoRoom> {
        let all = self.shown(doc, n, false);
        self.has_room(all).then_some(all).ok_or(NoRoom)
    }

    /// Count all that [`Self::room_for`] finds.
    pub(super) fn take(&mut self, doc: &Document, n: &Node) -> Result<(), NoRoom> {
        self.left -= self.room_for(doc, n)?;
        Ok(())
    }

    /// Count `objects` more of symbol art, made already. Those that do not fit are dropped, and count
    /// with the fallbacks.
    pub(super) fn spend(&mut self, objects: u64) -> Result<(), NoRoom> {
        let Some(left) = self.left.checked_sub(objects) else {
            self.refusals += 1;
            self.fallbacks_left = self.fallbacks_left.saturating_sub(objects);
            return Err(NoRoom);
        };
        self.left = left;
        Ok(())
    }

    /// Count a fallback of `n`, an object of `doc`: the symbol art its PNG draws with `drawn`, as much
    /// as one PNG draws at most. All that an object in such art (`inside`) draws is symbol art. A
    /// fallback that draws such art, or of an object in it, counts at least [`FALLBACK_OBJECTS`].
    pub(super) fn fallback(&mut self, doc: &Document, n: &Node, drawn: bool, inside: bool) -> Result<(), NoRoom> {
        let own = if drawn && inside { weight_for(doc, n, true) } else { 0 };
        let art = if drawn { self.shown(doc, n, true).saturating_add(own).min(MAX_SYMBOL_NODES) } else { 0 };
        let cost = if inside || art > 0 { art.max(FALLBACK_OBJECTS) } else { 0 };
        self.fallbacks_left = self.fallbacks_left.checked_sub(cost).ok_or(NoRoom)?;
        Ok(())
    }

    /// The objects that the symbol instances and inline graphics in `n` show, each with the group that
    /// holds its art and with what the instances in that art show, all the way down. What a Repeat holds
    /// counts for each of its copies. With `drawn`, what a PNG of `n` draws: the steps of a Blend and
    /// placed documents count too ([`PLACED_FILE_OBJECTS`]), and disabled opacity masks do not. Hidden
    /// members count, because the steps of a Blend draw them.
    fn shown(&mut self, doc: &Document, n: &Node, drawn: bool) -> u64 {
        let mut all = placed_members(doc, n, drawn, 0, |c| self.shown(doc, c, drawn));
        match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } => {
                // Placing art through 9-slice guides keeps an instance in it whole.
                all = self.art(doc, symbol, drawn).saturating_add(cut_pieces(doc, n, symbol, *xf)).saturating_add(1);
            }
            NodeKind::PlacedDocument(_) if drawn => all = PLACED_FILE_OBJECTS,
            NodeKind::Text(t) => {
                for graphic in t.runs.iter().filter_map(|r| r.inline.as_ref()) {
                    all = all.saturating_add(self.art(doc, &graphic.symbol, drawn)).saturating_add(1);
                }
            }
            _ => {}
        }
        if let Some(mask) = n.extras().mask.as_deref().filter(|mask| !drawn || !mask.disabled) {
            all = all.saturating_add(self.shown(doc, &mask.art, drawn));
        }
        all
    }

    /// The objects in the art of the symbol of `doc` named `symbol`, with those that the instances in
    /// it show. An instance inside its own symbol shows nothing.
    fn art(&mut self, doc: &Document, symbol: &str, drawn: bool) -> u64 {
        let key = (symbol.to_string(), drawn);
        if let Some(art) = self.arts.get(&key) {
            return *art;
        }
        self.arts.insert(key.clone(), 0);
        let Some(found) = doc.symbols.iter().find(|s| s.name == symbol) else { return 0 };
        let art = weight_for(doc, &found.art, drawn).saturating_add(self.shown(doc, &found.art, drawn));
        self.arts.insert(key, art);
        art
    }
}

/// The sum of `count` over the members of `n`, an object of `doc`, each counted once. What a Repeat copies
/// counts for each copy, with `group` more for the group that holds the copy, and a Repeater's boundary
/// counts once. With `steps`, each step of a Blend counts as the larger of the two keys it is between.
/// That is an estimate: a step can hold a member of one key several times, or none of them.
fn placed_members(doc: &Document, n: &Node, steps: bool, group: u64, mut count: impl FnMut(&Node) -> u64) -> u64 {
    let sum = |counts: &[u64]| counts.iter().fold(0_u64, |sum, c| sum.saturating_add(*c));
    let mut counts = |nodes: &[Arc<Node>]| nodes.iter().map(|c| count(c)).collect::<Vec<u64>>();
    match &n.kind {
        NodeKind::Repeat(repeat) => {
            let copy = sum(&counts(repeat.repeated())).saturating_add(group);
            let copies = if copy > 0 { repeat.instances(Some(doc)) as u64 } else { 0 };
            copy.saturating_mul(copies).saturating_add(repeat.boundary().map_or(0, |boundary| count(boundary)))
        }
        NodeKind::Blend { children, spec } if steps => {
            let keys = counts(children);
            let all = sum(&keys);
            if all == 0 {
                return 0;
            }
            let larger = keys.windows(2).map(|pair| pair.iter().copied().max().unwrap_or(0));
            blend_steps(children, spec).into_iter().zip(larger).fold(all, |all, (made, key)| all.saturating_add(key.saturating_mul(made as u64)))
        }
        _ => sum(&counts(n.children().map_or(&[], Vec::as_slice))),
    }
}

/// How many more objects than its art holds instance `n` of `symbol` shows when 9-slice guides cut
/// that art into pieces.
fn cut_pieces(doc: &Document, n: &Node, symbol: &str, xf: Affine) -> u64 {
    if doc.symbol_nine_slice(symbol).is_none() {
        return 0;
    }
    let Some(found) = doc.symbols.iter().find(|s| s.name == symbol) else { return 0 };
    let art = vectorcraft_render::instance_art(&found.art, n);
    doc.symbol_slice_map(symbol, xf).map_or(0, |m| m.most_placed(&art, doc).saturating_sub(art.count_with_masks() as u64))
}

/// The objects that the anchor points of `path` count as, besides the path itself.
fn anchor_objects(path: &PathData) -> usize {
    path.subpaths.iter().map(|s| s.anchors.len()).sum::<usize>() / ANCHORS_AN_OBJECT
}

/// The objects that `items` fills and strokes of a group's or layer's own make when each paints
/// `shapes`: a path for each shape, and a group of them.
pub(super) fn paint_weight(items: usize, shapes: &[(PathData, FillRule)]) -> u64 {
    let paths = shapes.iter().fold(0_u64, |sum, (path, _)| sum.saturating_add(anchor_objects(path) as u64).saturating_add(1));
    let group = u64::from(!shapes.is_empty());
    paths.saturating_add(group).saturating_mul(items as u64)
}

/// The [`weight`] of the art of inline graphics in `n`, type of `doc` as drawn: of its groups marked
/// [`vectorcraft_doc::NodeExtras::inline_art`]. The letters are not counted.
fn graphics_weight(doc: &Document, n: &Node) -> u64 {
    if n.extras().inline_art {
        return weight(doc, n);
    }
    n.children().into_iter().flatten().fold(0, |sum, c| sum.saturating_add(graphics_weight(doc, c)))
}

/// The objects in `n`, art of `doc`, its masks included, with those that long paths, type (one for
/// each byte of its text) and large images count as.
pub(super) fn weight(doc: &Document, n: &Node) -> u64 {
    weight_for(doc, n, false)
}

/// [`weight`], or with `drawn` that of what a PNG of `n` draws: each copy that a Repeat makes and each
/// step of a Blend counts ([`placed_members`]), and disabled opacity masks do not.
fn weight_for(doc: &Document, n: &Node, drawn: bool) -> u64 {
    let more = match &n.kind {
        NodeKind::Path { path, .. } => anchor_objects(path),
        NodeKind::Text(t) => t.runs.iter().map(|r| r.text.len()).sum(),
        NodeKind::Image(im) => im.pixels.as_deref().or_else(|| doc.images.get(&im.key)).map_or(0, |blob| blob.bytes.len()) / IMAGE_BYTES_AN_OBJECT,
        _ => 0,
    };
    let mut total = (more as u64).saturating_add(1);
    if drawn {
        total = total.saturating_add(placed_members(doc, n, true, 1, |c| weight_for(doc, c, true)));
    } else {
        for child in n.children().into_iter().flatten() {
            total = total.saturating_add(weight_for(doc, child, false));
        }
    }
    if let Some(mask) = n.extras().mask.as_deref().filter(|mask| !drawn || !mask.disabled) {
        total = total.saturating_add(weight_for(doc, &mask.art, drawn));
    }
    total
}
