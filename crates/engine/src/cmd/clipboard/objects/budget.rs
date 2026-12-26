//! The limits on the symbol art in one copy. Instances of symbols that hold several instances of
//! others multiply at each level, which the limit on nesting does not stop.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Rect};
use vectorcraft_doc::blend::{blend_steps_by_key, member_pairs_of};
use vectorcraft_doc::image_quad::max_stretch;
use vectorcraft_doc::intertwine::tier_areas;
use vectorcraft_doc::{BlendSpacing, BlendSpec, Document, MAX_SYMBOL_NODES, Node, NodeKind};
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
    /// The objects that the art of each symbol counted so far shows, by name ([`Self::shown`]).
    arts: HashMap<(String, Counted), u64>,
    /// Symbols whose art is being counted.
    active_arts: HashSet<String>,
    /// The objects that each blend in the object being counted shows, by address: a blend that is a key
    /// of another is counted with the steps on both sides of it.
    blends: HashMap<(usize, Counted), u64>,
}

/// How [`SymbolBudget::shown`] counts an object.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Counted {
    /// What a PNG of the object draws: placed documents count too ([`PLACED_FILE_OBJECTS`]), and
    /// disabled opacity masks do not.
    drawn: bool,
    /// Stored objects count as symbol art.
    inside: bool,
    /// The scale in quarter powers of two, from -80 to 80. `None` keeps the object's own size. It is an
    /// estimate, by the direction stretched most: the few scales it can take keep the memos small.
    scale: Option<i8>,
}

impl Counted {
    /// The placed scale, or 1 at the object's own size.
    fn scale(self) -> f64 {
        (f64::from(self.scale.unwrap_or(0)) / 4.0).exp2()
    }

    /// The placed scale after another resize. Retained art only needs to know whether it is resized.
    fn resized_by(self, stretch: f64) -> Self {
        let quarters = if self.drawn { (f64::from(self.scale.unwrap_or(0)) + 4.0 * stretch.log2()).round().clamp(-80.0, 80.0) } else { 0.0 };
        Self { scale: Some(quarters as i8), ..self }
    }

    /// The placed scale after an instance transform, including a translation at the same size.
    fn placed(self, xf: Affine) -> Self {
        if xf.as_coeffs()[..4] == [1.0, 0.0, 0.0, 1.0] { self } else { self.resized_by(max_stretch(xf)) }
    }
}

impl Default for SymbolBudget {
    fn default() -> Self {
        Self::with_room(SYMBOL_ART_MAX_NODES)
    }
}

impl SymbolBudget {
    /// A budget with room for `left` objects of symbol art.
    pub(super) fn with_room(left: u64) -> Self {
        Self { left, fallbacks_left: MAX_SYMBOL_NODES, arts: HashMap::new(), active_arts: HashSet::new(), blends: HashMap::new() }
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
        let all = self.count(doc, n, false);
        if all > self.left { Err(NoRoom) } else { Ok(all) }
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
            self.fallbacks_left = self.fallbacks_left.saturating_sub(objects);
            return Err(NoRoom);
        };
        self.left = left;
        Ok(())
    }

    /// Count a fallback of `n`, an object of `doc`: the symbol art its PNG draws with `drawn`, as much
    /// as one PNG draws at most. One that draws such art, or of an object in it (`inside`), counts at
    /// least [`FALLBACK_OBJECTS`].
    pub(super) fn fallback(&mut self, doc: &Document, n: &Node, drawn: bool, inside: bool) -> Result<(), NoRoom> {
        let art = if drawn { self.count(doc, n, true).min(MAX_SYMBOL_NODES) } else { 0 };
        let cost = if inside || art > 0 { art.max(FALLBACK_OBJECTS) } else { 0 };
        self.fallbacks_left = self.fallbacks_left.checked_sub(cost).ok_or(NoRoom)?;
        Ok(())
    }

    /// [`Self::shown`] of an object that no other one is counted for.
    fn count(&mut self, doc: &Document, n: &Node, drawn: bool) -> u64 {
        // An address stands for its object only while that is counted.
        self.blends.clear();
        self.shown(doc, n, Counted { drawn, inside: false, scale: None })
    }

    /// The objects that the symbol instances and inline graphics in `n` show, each with the group that
    /// holds its art and with what the instances in that art show, all the way down. What a Repeat holds
    /// counts for each of its copies, what the keys of a blend hold also for each step that copies it,
    /// and a member of an Intertwine group also for each area where it is raised. Hidden members count,
    /// because the steps of a blend draw them.
    fn shown(&mut self, doc: &Document, n: &Node, how: Counted) -> u64 {
        let mut all = self.shown_unmasked(doc, n, how);
        if let Some(mask) = n.extras().mask.as_deref().filter(|mask| !how.drawn || !mask.disabled) {
            all = all.saturating_add(self.shown(doc, &mask.art, how));
        }
        all
    }

    /// [`Self::shown`] without the opacity mask of `n`.
    fn shown_unmasked(&mut self, doc: &Document, n: &Node, how: Counted) -> u64 {
        if let NodeKind::Blend { children, spec } = &n.kind {
            let key = (std::ptr::from_ref(n) as usize, how);
            if let Some(all) = self.blends.get(&key) {
                return *all;
            }
            let all = self.blend(doc, children, spec, how);
            self.blends.insert(key, all);
            return all;
        }
        let intertwined = matches!(n.kind, NodeKind::Intertwine { .. });
        let mut all = 0_u64;
        for c in n.children().into_iter().flatten() {
            let raised = if intertwined && c.visible { tier_areas(c).count() as u64 } else { 0 };
            all = all.saturating_add(self.shown(doc, c, how).saturating_mul(raised.saturating_add(1)));
        }
        match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } => {
                let art = self.art(doc, symbol, how.placed(*xf));
                // Placing art through 9-slice guides keeps an instance in it whole.
                all = art.saturating_add(cut_pieces(doc, n, symbol, *xf)).saturating_add(1);
            }
            NodeKind::PlacedDocument(_) if how.drawn => all = PLACED_FILE_OBJECTS,
            NodeKind::Text(t) => {
                for graphic in t.runs.iter().filter_map(|r| r.inline.as_ref()) {
                    // The type can be scaled.
                    all = all.saturating_add(self.art(doc, &graphic.symbol, how.resized_by(1.0))).saturating_add(1);
                }
            }
            NodeKind::Repeat(repeat) if all > 0 => all = all.saturating_mul(repeat.instances(Some(doc)) as u64),
            _ => {}
        }
        all
    }

    /// What a blend of `keys` shows: its keys, and the steps between them. The steps are counted
    /// at their placed size for a PNG. In retained art, a resized blend with size-dependent spacing
    /// counts its keys. [`Self::spend`] counts what Object › Expand makes.
    fn blend(&mut self, doc: &Document, keys: &[Arc<Node>], spec: &BlendSpec, how: Counted) -> u64 {
        let mut all = 0_u64;
        for key in keys {
            all = all.saturating_add(self.shown(doc, key, how));
        }
        let depends_on_size = how.scale.is_some() && !matches!(spec.spacing, BlendSpacing::Steps(_));
        if (all == 0 && !how.inside) || (depends_on_size && !how.drawn) {
            return all;
        }
        for (pair, [like_a, like_b]) in keys.windows(2).zip(blend_steps_by_key(keys, spec, how.scale())) {
            let [a, b] = pair else { continue };
            if like_a == 0 && like_b == 0 {
                continue;
            }
            let [near_a, near_b] = self.step(doc, a, b, how);
            all = all.saturating_add(near_a.saturating_mul(like_a as u64)).saturating_add(near_b.saturating_mul(like_b as u64));
        }
        all
    }

    /// What one step between keys `a` and `b` of a blend shows when it is nearer to `a`, and when it is
    /// nearer to `b`. Steps go without the opacity masks of the keys and of the members that pair up.
    fn step(&mut self, doc: &Document, a: &Node, b: &Node, how: Counted) -> [u64; 2] {
        if how.inside && matches!((&a.kind, &b.kind), (NodeKind::Path { .. }, NodeKind::Path { .. })) {
            // Each interpolated path has at least as many anchors as the more detailed key.
            return [weight_unmasked(doc, a, how.drawn).max(weight_unmasked(doc, b, how.drawn)); 2];
        }
        let Some(pairs) = member_pairs_of(a, b) else {
            // A copy of one key takes a size between those of both.
            let [a_how, b_how] = step_scales(a, b).map(|scale| scale.map_or(how, |s| how.resized_by(s)));
            return [self.step_copy(doc, a, a_how), self.step_copy(doc, b, b_how)];
        };
        // The paired members sit in one new group.
        let mut all = [u64::from(how.inside); 2];
        for pair in pairs {
            let of_pair = match pair {
                (Some(a), Some(b)) => self.step(doc, a, b, how),
                // It grows out of a point, or shrinks to one, in every step.
                (Some(alone), None) | (None, Some(alone)) => self.step(doc, alone, alone, how.resized_by(1.0)),
                (None, None) => continue,
            };
            all = [all[0].saturating_add(of_pair[0]), all[1].saturating_add(of_pair[1])];
        }
        all
    }

    /// The art a step copies from one key, without the key's mask.
    fn step_copy(&mut self, doc: &Document, key: &Node, how: Counted) -> u64 {
        let copied = if how.inside { weight_unmasked(doc, key, how.drawn) } else { 0 };
        copied.saturating_add(self.shown_unmasked(doc, key, how))
    }

    /// The objects in the art of the symbol of `doc` named `symbol`, with those that the instances in
    /// it show. An instance inside its own symbol shows nothing.
    fn art(&mut self, doc: &Document, symbol: &str, how: Counted) -> u64 {
        let how = Counted { inside: true, ..how };
        let key = (symbol.to_string(), how);
        if let Some(art) = self.arts.get(&key) {
            return *art;
        }
        let Some(found) = doc.symbols.iter().find(|s| s.name == symbol) else {
            self.arts.insert(key, 0);
            return 0;
        };
        if !self.active_arts.insert(key.0.clone()) {
            return 0;
        }
        let art = weight_for(doc, &found.art, how.drawn).saturating_add(self.shown(doc, &found.art, how));
        self.active_arts.remove(symbol);
        self.arts.insert(key, art);
        art
    }
}

/// The largest stretch a copy of either key can take in a step between the keys.
fn step_scales(a: &Node, b: &Node) -> [Option<f64>; 2] {
    let (Some(a), Some(b)) = (a.geometric_bounds(), b.geometric_bounds()) else { return [None; 2] };
    if (a.width() - b.width()).abs() < 1e-6 && (a.height() - b.height()).abs() < 1e-6 {
        return [None; 2];
    }
    let ratio = |own: f64, other: f64| if own > 1e-9 { other / own } else { 1.0 };
    let stretch = |own: Rect, other: Rect| ratio(own.width(), other.width()).max(ratio(own.height(), other.height())).max(1.0);
    [Some(stretch(a, b)), Some(stretch(b, a))]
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

/// [`weight`], without the disabled opacity masks when `drawn`.
fn weight_for(doc: &Document, n: &Node, drawn: bool) -> u64 {
    let mut total = weight_unmasked(doc, n, drawn);
    if let Some(mask) = n.extras().mask.as_deref().filter(|mask| !drawn || !mask.disabled) {
        total = total.saturating_add(weight_for(doc, &mask.art, drawn));
    }
    total
}

/// [`weight_for`] without the object's own opacity mask.
fn weight_unmasked(doc: &Document, n: &Node, drawn: bool) -> u64 {
    let more = match &n.kind {
        NodeKind::Path { path, .. } => anchor_objects(path),
        NodeKind::Text(t) => t.runs.iter().map(|r| r.text.len()).sum(),
        NodeKind::Image(im) => {
            im.pixels.as_deref().or_else(|| doc.images.get(&im.key)).map_or(0, |blob| blob.bytes.len()) / IMAGE_BYTES_AN_OBJECT
        }
        _ => 0,
    };
    let mut total = (more as u64).saturating_add(1);
    for child in n.children().into_iter().flatten() {
        total = total.saturating_add(weight_for(doc, child, drawn));
    }
    total
}
