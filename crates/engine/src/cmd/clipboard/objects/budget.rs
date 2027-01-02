//! The limits on the symbol art in one copy. Instances of symbols that hold several instances of
//! others multiply at each level, which the limit on nesting does not stop.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Rect};
use vectorcraft_color::Color;
use vectorcraft_doc::blend::{KeyPlacing, MAX_BLEND_STEPS, blend_steps_at, member_pairs_of, most_blend_steps_at, most_step_anchors_at};
use vectorcraft_doc::image_quad::max_stretch;
use vectorcraft_doc::intertwine::tier_areas;
use vectorcraft_doc::pattern::in_solid_colors;
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::symbol_overrides::{stain, tint_node};
use vectorcraft_doc::{
    BlendOrientation, BlendSpacing, BlendSpec, Document, MAX_SYMBOL_NODES, Node, NodeKind, RepeatKind, RepeatSpec, SymbolOverride, TextObject,
};
use vectorcraft_render::effects::SYMBOL_ART_MAX_NODES;
use vectorcraft_text::FontDb;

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
/// The most ways to stretch symbol art unevenly, and to recolor it, that count one by one in an object.
/// Symbols that show each other can have a way of their own at each instance.
pub(super) const MAX_WAYS: usize = 64;
/// The objects of recolored symbol art that are made to count the Blends in one object.
const RECOLORED_OBJECTS: usize = 1 << 18;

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
    /// The objects that the art of each symbol counted so far shows, by name and by how it is counted
    /// ([`Self::shown`]).
    arts: HashMap<(String, Counted), u64>,
    /// The symbols whose art is being counted.
    counting: HashSet<String>,
    /// What each Blend in the object being counted holds and makes, by address ([`Self::placed`]). A
    /// Blend that is a key of another one is counted again for the steps on both sides of it.
    blends: HashMap<(usize, Counted), u64>,
    /// Where each type object in the object being counted places its inline graphics, by run, by the address of
    /// the type ([`Self::inline_places`]). Type is counted again for each scale and for the steps of a Blend.
    inline_places: HashMap<usize, Arc<HashMap<usize, Affine>>>,
    /// How many copies each Repeat places per source and how they count, by address and by how the Repeat is
    /// stretched ([`Self::copies_placed`]).
    copies_placed: HashMap<(usize, Shear), Arc<Vec<CopyPlacement>>>,
    /// How many copies each Repeat in the object being counted makes, by address and by how the Repeat is
    /// stretched ([`Self::copies`]).
    copies: HashMap<(usize, Shear), u64>,
    /// The ways in which symbol art in the object being counted is stretched ([`Self::known_shear`]).
    shears: HashSet<Shear>,
    /// The symbol art that instances in the object being counted recolor ([`Self::recolor`]).
    recolored: Vec<Recolored>,
    /// The objects that [`Self::recolored`] may still hold.
    recolored_left: usize,
    /// How many objects the art of each symbol has, by address, once an instance recolors it. It holds the
    /// art, so that no other art takes its address meanwhile.
    symbol_objects: HashMap<usize, (Arc<Node>, usize)>,
    /// The objects that each [`Self::recolored`] art shows, by its index and by how it is counted.
    recolored_arts: HashMap<(usize, Counted), u64>,
    /// What the art of the symbols holds, once that is needed.
    in_symbols: Option<InSymbols>,
    /// How many times type was laid out to find its graphics, or a Repeater to find its copies.
    #[cfg(test)]
    pub(super) layouts: usize,
}

/// What the art of the symbols of a document holds, opacity masks included.
#[derive(Clone, Copy, Default)]
struct InSymbols {
    blends: bool,
    /// A Blend whose steps depend on the colors of its keys.
    smooth_blends: bool,
    repeaters: bool,
}

/// The art of a symbol as instances with one stain and the same overrides show it.
struct Recolored {
    symbol: String,
    stain: Option<(Color, f32)>,
    overrides: Vec<SymbolOverride>,
    art: Arc<Node>,
}

/// The art that an instance shows of its symbol.
#[derive(Clone, Copy)]
enum ShownArt {
    /// The symbol's own.
    Own,
    /// [`SymbolBudget::recolored`] art, by its index.
    Recolored(usize),
    /// The symbol's own in colors that are not known.
    AnyColors,
}

/// The uneven placements of a Repeater that are told apart: one of the symbol art, and one for each Repeater
/// around it. More of them count as one placement with the last, which can give a Repeater other cells than drawn.
const UNEVEN_PLACEMENTS: usize = 3;

/// How unevenly an object is stretched, by up to [`UNEVEN_PLACEMENTS`] placements in the order in which they apply,
/// with [`Self::EVEN`] after the last one. A Repeater keeps no skew: it lays its copies out along its own axes
/// after each placement, so two placements can give it other cells than the product of them. Each entry has the
/// bits of `k` and `s`, for a placement that takes the axes to (1, 0) and (`k`, `s`). It is the same for placements
/// that differ only by a turn, a reflection, a move or an even scale, since a Repeater lays its copies out alike in
/// all of them.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Shear([[u32; 2]; UNEVEN_PLACEMENTS]);

impl Shear {
    /// A placement that does not stretch unevenly.
    const EVEN: [u32; 2] = [0.0_f32.to_bits(), 1.0_f32.to_bits()];
    /// Not stretched unevenly.
    const NONE: Self = Self([Self::EVEN; UNEVEN_PLACEMENTS]);
    /// Stretched in a way that is not known.
    const UNKNOWN: Self = Self([[u32::MAX; 2]; UNEVEN_PLACEMENTS]);

    /// How `xf` stretches. [`Self::EVEN`] when it flattens the art, which then draws nothing.
    fn stretch(xf: Affine) -> [u32; 2] {
        let [a, b, c, d, _, _] = xf.as_coeffs();
        let across = a * a + b * b;
        let near = |value: f64, whole: f64| if (value - whole).abs() <= 1e-9 { whole } else { value };
        let (k, s) = (near((a * c + b * d) / across, 0.0) as f32, near((a * d - b * c).abs() / across, 1.0) as f32);
        if k.is_finite() && s.is_finite() && s > 0.0 { [k.to_bits(), s.to_bits()] } else { Self::EVEN }
    }

    /// The placement of `entry` that keeps the direction and the length of the x axis.
    fn entry_placement(entry: [u32; 2]) -> Affine {
        let [k, s] = entry.map(|bits| f64::from(f32::from_bits(bits)));
        Affine::new([1.0, 0.0, k, s, 0.0, 0.0])
    }

    /// The shear of an object stretched so that `xf` then places. The last entry takes the product of all
    /// placements past [`UNEVEN_PLACEMENTS`].
    fn then(self, xf: Affine) -> Self {
        let stretch = Self::stretch(xf);
        if self == Self::UNKNOWN || stretch == Self::EVEN {
            return self;
        }
        let Self(mut entries) = self;
        if let Some(free) = entries.iter_mut().find(|entry| **entry == Self::EVEN) {
            *free = stretch;
        } else if let Some(last) = entries.last_mut() {
            *last = Self::stretch(xf * Self::entry_placement(*last));
        }
        Self(entries)
    }

    /// The uneven placements in order.
    fn placements(self) -> impl Iterator<Item = Affine> {
        self.0.into_iter().filter(|entry| *entry != Self::EVEN).map(Self::entry_placement)
    }

    /// The product of [`Self::placements`], or `None` when the shear is not known.
    fn placement(self) -> Option<Affine> {
        (self != Self::UNKNOWN).then(|| self.placements().fold(Affine::IDENTITY, |placed, next| next * placed))
    }

    /// The shear of art placed by `xf` in art stretched so. An instance or type takes the product of all
    /// placements before it places its art.
    fn around(self, xf: Affine) -> Self {
        self.placement().map_or(Self::UNKNOWN, |outer| Self::NONE.then(outer * xf))
    }

    /// `repeat` stretched so. A Repeater then fits its sources to its cells and fills its boundary again. Other
    /// Repeats make the same copies. With [`Self::UNKNOWN`] a Repeater counts the copies that it makes
    /// at its own proportions, an estimate that can be too low.
    fn stretched(self, repeat: &RepeatSpec) -> Cow<'_, RepeatSpec> {
        if self == Self::NONE || self == Self::UNKNOWN || !matches!(repeat.kind, RepeatKind::Repeater(_)) {
            return Cow::Borrowed(repeat);
        }
        let mut stretched = repeat.clone();
        self.placements().for_each(|xf| stretched.transform(xf, false));
        Cow::Owned(stretched)
    }
}

/// How the copies of one source count.
#[derive(Clone, Copy)]
struct CopyPlacement {
    how: Counted,
    /// The copies that draw this source, or `None` when all copies draw it.
    copies: Option<u64>,
}

/// How [`SymbolBudget`] counts an object.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Counted {
    /// Count what a PNG of the object draws: placed documents too ([`PLACED_FILE_OBJECTS`]), and no
    /// disabled opacity masks.
    drawn: bool,
    /// Count the objects themselves ([`SymbolBudget::drawn_weight`]), not the symbol art they show
    /// ([`SymbolBudget::shown`]).
    own: bool,
    /// The scale the object is placed at, in quarter powers of two from -80 to 80, or
    /// [`Self::PAST_SCALES`]. Each placement rounds it up, so the steps of a Blend that depend on its
    /// size are not counted short. The few values it can have keep [`SymbolBudget::arts`] small.
    scale: i8,
    /// The object can be smaller than [`Self::scale`], along one direction at least.
    smaller: bool,
    /// The object can have different scales along its axes.
    uneven: bool,
    /// The object can be turned by another angle than quarter turns, or slanted.
    turned: bool,
    /// The visible paints of the object can all have one color that a Repeater samples for a copy.
    one_color: bool,
    /// The visible paints of the object can have any colors: a symbol instance recolors it in a way that is
    /// not counted one by one ([`MAX_WAYS`]).
    any_colors: bool,
    /// How the object is stretched, for the Repeaters in it.
    shear: Shear,
}

impl Counted {
    /// A scale past the largest one counted. What is in it stays past it, however small it is placed.
    const PAST_SCALES: i8 = i8::MAX;

    /// An object where the copy has it, with the symbol art in it, and with `drawn` as a PNG draws it.
    fn object(drawn: bool) -> Self {
        Self { drawn, own: false, scale: 0, smaller: false, uneven: false, turned: false, one_color: false, any_colors: false, shear: Shear::NONE }
    }

    /// The same for art placed by `xf`.
    fn through(self, xf: Affine) -> Self {
        let [a, b, c, d, _, _] = xf.as_coeffs();
        let stretch = max_stretch(xf);
        let none = |length: f64| length.abs() <= 1e-9 * stretch;
        let keeps_axes = (none(b) && none(c)) || (none(a) && none(d));
        let even = none(a.hypot(b) - c.hypot(d)) && (a * c + b * d).abs() <= 1e-9 * stretch * stretch;
        let sized = self.resized(stretch);
        Self {
            smaller: sized.smaller || !even,
            uneven: self.uneven || !even,
            turned: self.turned || !keeps_axes,
            shear: self.shear.around(xf),
            ..sized
        }
    }

    /// A copy that a Repeat stretched by [`Self::shear`] places by `xf`, next to the Repeat itself. The Repeat
    /// is stretched first, and `xf` then places the stretched source ([`Shear::then`]). `self` has a scale of 1.
    fn copy(self, xf: Affine) -> Self {
        let Some(first) = self.shear.placement() else {
            // The cells can give the copies any size.
            return Self { scale: Self::PAST_SCALES, smaller: true, uneven: true, turned: true, ..self };
        };
        let sized = self.resized(max_stretch(xf * first) / max_stretch(first));
        let placed = self.through(xf);
        Self { scale: sized.scale, smaller: sized.smaller || placed.smaller, shear: self.shear.then(xf), ..placed }
    }

    /// The scale, or one that gives a Blend spaced by distance the most steps past the largest.
    fn scale(self) -> f64 {
        if self.scale == Self::PAST_SCALES { 200_f64.exp2() } else { (f64::from(self.scale) / 4.0).exp2() }
    }

    /// The same for art stretched up to `stretch` times more.
    fn resized(self, stretch: f64) -> Self {
        if self.scale == Self::PAST_SCALES {
            return self;
        }
        // A rotation can stretch by a rounding error more than 1.
        let exact = f64::from(self.scale) + 4.0 * stretch.log2();
        let quarters = (exact - 1e-6).ceil();
        let scale = if quarters <= 80.0 { quarters.max(-80.0) as i8 } else { Self::PAST_SCALES };
        let smaller = self.smaller || scale == Self::PAST_SCALES || f64::from(scale) - exact > 1e-6;
        Self { scale, smaller, ..self }
    }

    /// The same for art placed as either of two that differ only in how they are placed.
    fn or(self, other: Self) -> Self {
        Self {
            scale: self.scale.max(other.scale),
            smaller: self.smaller || other.smaller || self.scale != other.scale,
            uneven: self.uneven || other.uneven,
            turned: self.turned || other.turned,
            one_color: self.one_color || other.one_color,
            shear: if self.shear == other.shear { self.shear } else { Shear::UNKNOWN },
            ..self
        }
    }

    /// The same for copies placed as `copies` where the object is, with the shear of `copies`.
    fn copied(self, copies: Self) -> Self {
        let sum = i16::from(self.scale) + i16::from(copies.scale);
        let past = self.scale == Self::PAST_SCALES || copies.scale == Self::PAST_SCALES || sum > 80;
        Self {
            scale: if past { Self::PAST_SCALES } else { sum.max(-80) as i8 },
            smaller: self.smaller || copies.smaller || past || sum < -80,
            uneven: self.uneven || copies.uneven,
            turned: self.turned || copies.turned,
            one_color: self.one_color || copies.one_color,
            shear: copies.shear,
            ..self
        }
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
        Self {
            left,
            fallbacks_left: MAX_SYMBOL_NODES,
            arts: HashMap::new(),
            counting: HashSet::new(),
            blends: HashMap::new(),
            inline_places: HashMap::new(),
            copies_placed: HashMap::new(),
            copies: HashMap::new(),
            shears: HashSet::new(),
            recolored: vec![],
            recolored_left: RECOLORED_OBJECTS,
            symbol_objects: HashMap::new(),
            recolored_arts: HashMap::new(),
            in_symbols: None,
            #[cfg(test)]
            layouts: 0,
        }
    }

    /// Count the art of each symbol again, for a document whose symbols are not those counted so far.
    pub(super) fn forget_symbols(&mut self) {
        self.arts.clear();
        self.in_symbols = None;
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
        let all = self.count_all(doc, n, Counted::object(false));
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

    /// Count a fallback of `n`, an object of `doc`: the symbol art its PNG draws with `drawn`
    /// ([`Self::pictured`]). All that an object in such art (`inside`) draws is symbol art. A
    /// fallback that draws such art, or of an object in it, counts at least [`FALLBACK_OBJECTS`].
    pub(super) fn fallback(&mut self, doc: &Document, n: &Node, drawn: bool, inside: bool) -> Result<(), NoRoom> {
        let art = if drawn { self.pictured(doc, n, inside)? } else { 0 };
        let cost = if inside || art > 0 { art.max(FALLBACK_OBJECTS) } else { 0 };
        self.fallbacks_left = self.fallbacks_left.checked_sub(cost).ok_or(NoRoom)?;
        Ok(())
    }

    /// The symbol art that a PNG of `n` draws, or [`NoRoom`] when that is more than one PNG draws
    /// ([`MAX_SYMBOL_NODES`]), which would leave some of it out. The count is an estimate that can be too
    /// high, so it is too much only when [`least_drawn`] is.
    fn pictured(&mut self, doc: &Document, n: &Node, inside: bool) -> Result<u64, NoRoom> {
        let shown = Counted::object(true);
        let own = if inside { self.count_all(doc, n, Counted { own: true, ..shown }) } else { 0 };
        let all = self.count_all(doc, n, shown).saturating_add(own);
        if all > MAX_SYMBOL_NODES && least_drawn(doc, n, &mut HashMap::new()) > MAX_SYMBOL_NODES {
            return Err(NoRoom);
        }
        Ok(all.min(MAX_SYMBOL_NODES))
    }

    /// [`Self::count`] of an object that is not counted for another one.
    fn count_all(&mut self, doc: &Document, n: &Node, how: Counted) -> u64 {
        // An address stands for its object only while that is counted.
        self.blends.clear();
        self.inline_places.clear();
        self.copies_placed.clear();
        self.copies.clear();
        self.shears.clear();
        self.recolored.clear();
        self.recolored_left = RECOLORED_OBJECTS;
        self.recolored_arts.clear();
        self.count(doc, n, how)
    }

    fn count(&mut self, doc: &Document, n: &Node, how: Counted) -> u64 {
        if how.own { self.drawn_weight(doc, n, how) } else { self.shown(doc, n, how) }
    }

    /// The objects that the symbol instances and inline graphics in `n` show, each with the group that
    /// holds its art and with what the instances in that art show, all the way down. The copies of a
    /// Repeat, the steps of a Blend and the raised parts of intertwined objects count too
    /// ([`Self::placed`]). Hidden members count, because the steps of a Blend draw them.
    fn shown(&mut self, doc: &Document, n: &Node, how: Counted) -> u64 {
        let mut all = self.placed(doc, n, how);
        match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } => {
                let one_color = how.one_color || n.extras().repeater_color.is_some();
                let shown = self.recolor(doc, n, symbol);
                let art = self.art(doc, symbol, shown, Counted { one_color, ..how.through(*xf) });
                // Placing art through 9-slice guides keeps an instance in it whole.
                all = art.saturating_add(cut_pieces(doc, n, symbol, *xf)).saturating_add(1);
            }
            NodeKind::PlacedDocument(_) if how.drawn => all = PLACED_FILE_OBJECTS,
            NodeKind::Text(t) => all = all.saturating_add(self.inline_art(doc, t, how)),
            _ => {}
        }
        if let Some(mask) = n.extras().mask.as_deref().filter(|mask| !how.drawn || !mask.disabled) {
            all = all.saturating_add(self.shown(doc, &mask.art, how));
        }
        all
    }

    /// The objects that the inline graphics of `t` show, each with the group that holds its art, at the size
    /// the type gives them.
    fn inline_art(&mut self, doc: &Document, t: &TextObject, how: Counted) -> u64 {
        if t.runs.iter().all(|r| r.inline.is_none()) {
            return 0;
        }
        let placed = self.inline_places(doc, t);
        let graphics = t.runs.iter().enumerate().filter_map(|(run, r)| Some((run, r.inline.as_ref()?)));
        graphics.fold(0_u64, |all, (run, graphic)| {
            // Keep the enclosing placement when layout gives the graphic no transform.
            let how = placed.get(&run).map_or(how, |xf| how.through(doc.inline_placement(&graphic.symbol, t.xf * *xf).xf));
            all.saturating_add(self.art(doc, &graphic.symbol, ShownArt::Own, how)).saturating_add(1)
        })
    }

    /// Where `t` places the inline graphic of each run in text space. The type is laid out for that only when a
    /// symbol holds a Blend or a Repeater, since nothing else counts by how it is placed, and once while an
    /// object is counted.
    fn inline_places(&mut self, doc: &Document, t: &TextObject) -> Arc<HashMap<usize, Affine>> {
        let placed = self.in_symbols(doc);
        if !placed.blends && !placed.repeaters {
            return Arc::default();
        }
        let address = std::ptr::from_ref(t) as usize;
        if let Some(places) = self.inline_places.get(&address) {
            return places.clone();
        }
        #[cfg(test)]
        {
            self.layouts += 1;
        }
        let layout = vectorcraft_text::layout(FontDb::global(), &doc.inline_resolved(t));
        let places: Arc<HashMap<usize, Affine>> = Arc::new(layout.inlines.iter().map(|g| (g.run, g.xf)).collect());
        self.inline_places.insert(address, places.clone());
        places
    }

    /// How `repeat` places the copies of each object that it repeats, at the largest size that it gives one,
    /// found once for each way that it is stretched while an object is counted. Only a Repeater makes copies of
    /// another size than the source, which changes only the steps of Blends, copies stretched unevenly, which
    /// changes only the Repeaters in them, or copies that draw one of its sources.
    fn copies_placed(&mut self, doc: &Document, repeat: &RepeatSpec, how: Counted) -> Arc<Vec<CopyPlacement>> {
        let key = (std::ptr::from_ref(repeat) as usize, how.shear);
        if let Some(placed) = self.copies_placed.get(&key) {
            return placed.clone();
        }
        let art = repeat.repeated();
        let source = Counted { turned: repeat.turns_copies(), one_color: repeat.samples_colors(), shear: how.shear, ..Counted::object(false) };
        let default_placement = CopyPlacement { how: source, copies: None };
        let repeater = matches!(repeat.kind, RepeatKind::Repeater(_));
        let shows_art = repeater && shows_counted_art(art);
        if repeater && !how.own && !shows_art {
            // Leave the cache open for a count of the objects themselves.
            return Arc::new(vec![default_placement; art.len()]);
        }
        let resizes = repeater && (holds(art, is_blend) || (shows_art && self.in_symbols(doc).blends));
        // Copies that turn in a grid stretched unevenly are sheared too.
        let shears = (repeat.shears_copies() || (repeater && how.shear != Shear::NONE && repeat.turns_copies()))
            && (holds(art, is_repeater) || (shows_art && self.in_symbols(doc).repeaters));
        let placed = if resizes || shears || repeat.draws_sources_apart() {
            self.layout_copies(doc, repeat, source)
        } else {
            vec![default_placement; art.len()]
        };
        let placed = Arc::new(placed);
        self.copies_placed.insert(key, placed.clone());
        placed
    }

    /// Count the placements that draw each source and keep its largest scale. `source` has the shear of `repeat`.
    fn layout_copies(&mut self, doc: &Document, repeat: &RepeatSpec, source: Counted) -> Vec<CopyPlacement> {
        #[cfg(test)]
        {
            self.layouts += 1;
        }
        let places = source.shear.stretched(repeat).transforms_by_source(Some(doc));
        self.copies.insert((std::ptr::from_ref(repeat) as usize, source.shear), places.len() as u64);
        let (mut whole, mut single) = ((None, 0_u64), vec![(None, 0_u64); repeat.repeated().len()]);
        for (xf, index) in places {
            let placement = match index {
                Some(index) => single.get_mut(index),
                None => Some(&mut whole),
            };
            if let Some((largest, copies)) = placement {
                let copy = source.copy(xf);
                *largest = Some(largest.map_or(copy, |other: Counted| other.or(copy)));
                *copies = copies.saturating_add(1);
            }
        }
        single
            .into_iter()
            .map(|(largest, copies)| CopyPlacement {
                how: whole.0.into_iter().chain(largest).reduce(Counted::or).unwrap_or(source),
                copies: Some(whole.1.saturating_add(copies)),
            })
            .collect()
    }

    /// How many copies `repeat` makes when it is stretched by `shear`, found once while an object is counted.
    fn copies(&mut self, doc: &Document, repeat: &RepeatSpec, shear: Shear) -> u64 {
        let key = (std::ptr::from_ref(repeat) as usize, shear);
        *self.copies.entry(key).or_insert_with(|| shear.stretched(repeat).instances(Some(doc)) as u64)
    }

    fn in_symbols(&mut self, doc: &Document) -> InSymbols {
        *self.in_symbols.get_or_insert_with(|| {
            let mut found = InSymbols::default();
            for symbol in &doc.symbols {
                walk_with_masks(&symbol.art, &mut |n| {
                    found.blends |= is_blend(n);
                    found.smooth_blends |= matches!(&n.kind, NodeKind::Blend { spec, .. } if matches!(spec.spacing, BlendSpacing::SmoothColor));
                    found.repeaters |= is_repeater(n);
                });
            }
            found
        })
    }

    /// The shear to count symbol art of `doc` with: `shear` for one of the first [`MAX_WAYS`] in the object being
    /// counted, and [`Shear::NONE`] when no symbol holds a Repeater.
    fn known_shear(&mut self, doc: &Document, shear: Shear) -> Shear {
        if shear == Shear::NONE || !self.in_symbols(doc).repeaters {
            return Shear::NONE;
        }
        if self.shears.len() < MAX_WAYS {
            self.shears.insert(shear);
        }
        if self.shears.contains(&shear) { shear } else { Shear::UNKNOWN }
    }

    /// The art of `symbol` that instance `n` shows. Its stain and tints change the colors that the steps of Smooth
    /// Color Blends depend on, so without such a Blend in a symbol the art counts as it is. The other overrides
    /// reach only the members of groups and layers, not the keys of a Blend.
    fn recolor(&mut self, doc: &Document, n: &Node, symbol: &str) -> ShownArt {
        let (stain, overrides) = (stain(n), &n.extras().symbol_overrides);
        if (stain.is_none() && overrides.is_empty()) || !self.in_symbols(doc).smooth_blends {
            return ShownArt::Own;
        }
        let same = |r: &Recolored| r.symbol == symbol && r.stain == stain && r.overrides == *overrides;
        if let Some(index) = self.recolored.iter().position(same) {
            return ShownArt::Recolored(index);
        }
        if self.recolored.len() >= MAX_WAYS {
            return ShownArt::AnyColors;
        }
        let Some(found) = doc.symbols.iter().find(|s| s.name == symbol) else { return ShownArt::Own };
        let address = std::ptr::from_ref(&*found.art) as usize;
        let (_, objects) = *self.symbol_objects.entry(address).or_insert_with(|| (found.art.clone(), found.art.count_with_masks()));
        let Some(left) = self.recolored_left.checked_sub(objects) else { return ShownArt::AnyColors };
        self.recolored_left = left;
        // Only what the art is looked up by. A color sampled by a Repeater counts apart ([`Counted::one_color`]).
        let mut instance = Node::new(n.id, NodeKind::SymbolInstance { symbol: symbol.to_string(), xf: Affine::IDENTITY });
        instance.appearance = n.appearance.clone();
        instance.extras_mut().symbol_overrides.clone_from(overrides);
        let art = Arc::new(vectorcraft_render::instance_art(&found.art, &instance));
        self.recolored.push(Recolored { symbol: symbol.to_string(), stain, overrides: overrides.clone(), art });
        ShownArt::Recolored(self.recolored.len() - 1)
    }

    /// The [`weight`] of what a PNG of `n` draws: the copies of a Repeat, the steps of a Blend and the
    /// raised parts of intertwined objects count too ([`Self::placed`]), and disabled opacity masks do
    /// not.
    fn drawn_weight(&mut self, doc: &Document, n: &Node, how: Counted) -> u64 {
        let mut all = own_weight(doc, n).saturating_add(self.placed(doc, n, how));
        if let Some(mask) = n.extras().mask.as_deref().filter(|mask| !mask.disabled) {
            all = all.saturating_add(self.drawn_weight(doc, &mask.art, how));
        }
        all
    }

    /// What the members of `n` count as where `n` draws them: once for each copy that a Repeat makes, a
    /// Repeater's boundary once, the keys of a Blend with the steps between them, and a member of an
    /// Intertwine group once more for each area where it is raised.
    fn placed(&mut self, doc: &Document, n: &Node, how: Counted) -> u64 {
        // A copy of a Repeat is a group.
        let group = u64::from(how.own);
        match &n.kind {
            NodeKind::Repeat(repeat) => self.placed_repeat(doc, repeat, how, group),
            NodeKind::Blend { children, spec } => {
                let key = (std::ptr::from_ref(n) as usize, how);
                if let Some(all) = self.blends.get(&key) {
                    return *all;
                }
                let all = self.blend(doc, children, spec, how);
                self.blends.insert(key, all);
                all
            }
            NodeKind::Intertwine { children } => children.iter().fold(0_u64, |all, c| {
                let once = self.count(doc, c, how);
                // A raised part is a group of its area and a copy of the member.
                tier_areas(c).filter(|_| c.visible).fold(all.saturating_add(once), |all, (_, area)| {
                    let clip = group * (2 + anchor_objects(area) as u64);
                    all.saturating_add(once).saturating_add(clip)
                })
            }),
            _ => self.sum(doc, n.children().map_or(&[], Vec::as_slice), how),
        }
    }

    fn placed_repeat(&mut self, doc: &Document, repeat: &RepeatSpec, how: Counted, group: u64) -> u64 {
        let placed = self.copies_placed(doc, repeat, how);
        let groups = if group > 0 { group.saturating_mul(self.copies(doc, repeat, how.shear)) } else { 0 };
        let sources = repeat.repeated().iter().zip(placed.iter());
        let copies = sources.fold(groups, |all, (n, placed)| {
            let count = self.count(doc, n, how.copied(placed.how));
            if count == 0 {
                return all;
            }
            let copies = placed.copies.unwrap_or_else(|| self.copies(doc, repeat, how.shear));
            all.saturating_add(count.saturating_mul(copies))
        });
        let boundary = repeat.boundary().map_or(0, |boundary| self.count(doc, boundary, how));
        copies.saturating_add(boundary)
    }

    /// What the keys of a Blend count as, with the steps between them. The steps are the most that the Blend
    /// can make where `how` places it, and [`MAX_BLEND_STEPS`] at most in all.
    fn blend(&mut self, doc: &Document, keys: &[Arc<Node>], spec: &BlendSpec, how: Counted) -> u64 {
        // Align to Path turns the keys and the steps.
        let inside = Counted { turned: how.turned || spec.orientation == BlendOrientation::AlignToPath, ..how };
        let all = self.sum(doc, keys, inside);
        if all == 0 {
            return 0;
        }
        let mut steps = steps_as_placed(keys, spec, how);
        if matches!(spec.spacing, BlendSpacing::SmoothColor) {
            // Keys of one color space their steps by distance, which can give more of them than two colors. Of
            // two colors, black and white give the most.
            let one: Option<&[Color]> = (how.one_color || how.any_colors).then_some(&[Color::BLACK]);
            let two: Option<&[Color]> = how.any_colors.then_some(&[Color::BLACK, Color::WHITE]);
            for colors in one.into_iter().chain(two) {
                let mut painted = in_solid_colors(keys, colors);
                if how.any_colors {
                    // The fills of symbol instances, which the steps are counted from too.
                    for (key, color) in painted.iter_mut().zip(colors.iter().cycle()) {
                        tint_node(Arc::make_mut(key), color, 1.0);
                    }
                }
                for (made, other) in steps.iter_mut().zip(steps_as_placed(&painted, spec, how)) {
                    *made = other.max(*made);
                }
            }
        }
        // A step can be smaller than the key it copies, and have other proportions.
        let copied = Counted { smaller: true, uneven: true, ..inside };
        let (mut between, mut heaviest) = (0_u64, 0);
        for (pair, made) in keys.windows(2).zip(steps) {
            if let [a, b] = pair
                && made > 0
            {
                let step = self.step(doc, a, b, copied, how.uneven);
                between = between.saturating_add(step.saturating_mul(made as u64));
                heaviest = step.max(heaviest);
            }
        }
        all.saturating_add(between.min(heaviest.saturating_mul(MAX_BLEND_STEPS as u64)))
    }

    fn sum(&mut self, doc: &Document, nodes: &[Arc<Node>], how: Counted) -> u64 {
        nodes.iter().fold(0_u64, |all, n| all.saturating_add(self.count(doc, n, how)))
    }

    /// What a step between keys `a` and `b` of a Blend counts as at most: the members that pair up, in a
    /// group, or else the larger of the two keys. The opacity masks that a step leaves out count too. `how`
    /// is for what the step copies, and `uneven` is whether the keys themselves can be stretched unevenly.
    fn step(&mut self, doc: &Document, a: &Node, b: &Node, how: Counted, uneven: bool) -> u64 {
        if let Some(pairs) = member_pairs_of(a, b) {
            return pairs.into_iter().fold(u64::from(how.own), |all, pair| {
                all.saturating_add(match pair {
                    (Some(a), Some(b)) => self.step(doc, a, b, how, uneven),
                    // It grows out of a point, or shrinks to one.
                    (Some(alone), None) | (None, Some(alone)) => self.count(doc, alone, how),
                    (None, None) => 0,
                })
            });
        }
        let ([a_stretch, b_stretch], even) = step_stretches(a, b);
        // Each step has other proportions.
        let how = if even { how } else { Counted { shear: Shear::UNKNOWN, ..how } };
        let key = self.count(doc, a, how.resized(a_stretch)).max(self.count(doc, b, how.resized(b_stretch)));
        // The contours of a step can have the anchor points of both keys.
        let anchors = if how.own { most_step_anchors_at(a, b, uneven) } else { 0 };
        if anchors == 0 {
            return key;
        }
        let members = |n: &Node| n.children().map_or(0, Vec::len);
        key.max((1 + members(a).max(members(b)) + anchors / ANCHORS_AN_OBJECT) as u64)
    }

    /// The objects in the art of the symbol of `doc` named `symbol`, as `shown` recolors it, with those that the
    /// instances in it show. An instance inside its own symbol shows nothing.
    fn art(&mut self, doc: &Document, symbol: &str, shown: ShownArt, how: Counted) -> u64 {
        let any_colors = how.any_colors || matches!(shown, ShownArt::AnyColors);
        let how = Counted { any_colors, shear: self.known_shear(doc, how.shear), ..how };
        let recolored = if let ShownArt::Recolored(index) = shown { Some(index) } else { None };
        let key = (symbol.to_string(), how);
        let counted = recolored.map_or_else(|| self.arts.get(&key), |index| self.recolored_arts.get(&(index, how)));
        if let Some(count) = counted {
            return *count;
        }
        let Some(found) = doc.symbols.iter().find(|s| s.name == symbol) else { return 0 };
        if !self.counting.insert(found.name.clone()) {
            return 0;
        }
        let art = recolored.and_then(|index| self.recolored.get(index)).map_or_else(|| found.art.clone(), |r| r.art.clone());
        let own = if how.drawn { self.drawn_weight(doc, &art, Counted { own: true, ..how }) } else { weight(doc, &art) };
        let count = own.saturating_add(self.shown(doc, &art, how));
        self.counting.remove(symbol);
        if let Some(index) = recolored {
            self.recolored_arts.insert((index, how), count);
        } else {
            self.arts.insert(key, count);
        }
        count
    }
}

/// The most steps that a Blend of `keys` makes between each pair of them where `how` places it.
fn steps_as_placed(keys: &[Arc<Node>], spec: &BlendSpec, how: Counted) -> Vec<usize> {
    let scale = how.scale();
    if scale < 1.0 || how.smaller || how.turned || (scale > 1.0 && matches!(spec.spacing, BlendSpacing::SmoothColor)) {
        let placing = match how {
            Counted { turned: true, .. } => KeyPlacing::Turned,
            Counted { uneven: true, .. } => KeyPlacing::Uneven,
            _ => KeyPlacing::Even,
        };
        most_blend_steps_at(keys, spec, scale, placing)
    } else {
        blend_steps_at(keys, spec, scale)
    }
}

/// The objects of symbol art that drawing `n`, an object of `doc`, places at least, as the renderer counts
/// them for its limit: the objects in the art of each instance. PNGs skip template layers. Hidden and clipped
/// objects, opacity masks, inline graphics, placed documents and Repeaters are left out. Only the keys of
/// a Blend count, because its placement can change how it shares the step limit with blends inside the keys.
/// `arts` holds each symbol's count, 0 while its art is being counted.
fn least_drawn(doc: &Document, n: &Node, arts: &mut HashMap<String, u64>) -> u64 {
    if n.is_template() {
        return 0;
    }
    let mut sum = |nodes: &[Arc<Node>]| {
        let shown = nodes.iter().filter(|c| c.visible && c.opacity > 0.0);
        shown.fold(0_u64, |all, c| all.saturating_add(least_drawn(doc, c, arts)))
    };
    match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => {
            if let Some(placed) = arts.get(symbol) {
                return *placed;
            }
            let Some(found) = doc.symbols.iter().find(|s| s.name == *symbol) else { return 0 };
            arts.insert(symbol.clone(), 0);
            let placed = least_drawn(doc, &found.art, arts).saturating_add(found.art.count() as u64);
            arts.insert(symbol.clone(), placed);
            placed
        }
        // Each copy of a Repeater can show only one of its sources, inside its boundary.
        NodeKind::Repeat(repeat) if matches!(repeat.kind, RepeatKind::Repeater(_)) => 0,
        NodeKind::Repeat(repeat) => {
            let copy = sum(repeat.repeated());
            if copy > 0 { copy.saturating_mul(repeat.instances(Some(doc)) as u64) } else { 0 }
        }
        NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. } | NodeKind::PlacedDocument(_) => 0,
        _ => sum(n.children().map_or(&[], Vec::as_slice)),
    }
}

fn is_blend(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Blend { .. })
}

fn is_repeater(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Repeat(repeat) if matches!(repeat.kind, RepeatKind::Repeater(_)))
}

/// Whether `kind` finds one of `nodes` or an object in them, in their opacity masks too.
fn holds(nodes: &[Arc<Node>], kind: fn(&Node) -> bool) -> bool {
    let mut found = false;
    for n in nodes {
        walk_with_masks(n, &mut |n| found |= kind(n));
    }
    found
}

/// Whether `nodes` contain a symbol instance, inline graphic, or placed document.
fn shows_counted_art(nodes: &[Arc<Node>]) -> bool {
    let mut found = false;
    for n in nodes {
        walk_with_masks(n, &mut |n| {
            found |= match &n.kind {
                NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_) => true,
                NodeKind::Text(t) => t.runs.iter().any(|r| r.inline.is_some()),
                _ => false,
            };
        });
    }
    found
}

/// How much a step between keys `a` and `b` of a Blend stretches a copy of each at most: a copy takes a
/// size between those of both. Also whether it stretches both evenly.
fn step_stretches(a: &Node, b: &Node) -> ([f64; 2], bool) {
    let (Some(a), Some(b)) = (a.geometric_bounds(), b.geometric_bounds()) else { return ([1.0; 2], true) };
    let ratio = |own: f64, other: f64| if own > 1e-9 { other / own } else { 1.0 };
    let ratios = |own: Rect, other: Rect| [ratio(own.width(), other.width()), ratio(own.height(), other.height())];
    let stretches = [ratios(a, b), ratios(b, a)];
    let even = stretches.iter().all(|[across, down]| (across - down).abs() <= 1e-9 * across.max(*down));
    (stretches.map(|[across, down]| across.max(down).max(1.0)), even)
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
    let mut total = own_weight(doc, n);
    for child in n.children().into_iter().flatten() {
        total = total.saturating_add(weight(doc, child));
    }
    if let Some(mask) = n.extras().mask.as_deref() {
        total = total.saturating_add(weight(doc, &mask.art));
    }
    total
}

/// [`weight`] without the members and the mask of `n`.
fn own_weight(doc: &Document, n: &Node) -> u64 {
    let more = match &n.kind {
        NodeKind::Path { path, .. } => anchor_objects(path),
        NodeKind::Text(t) => t.runs.iter().map(|r| r.text.len()).sum(),
        NodeKind::Image(im) => im.pixels.as_deref().or_else(|| doc.images.get(&im.key)).map_or(0, |blob| blob.bytes.len()) / IMAGE_BYTES_AN_OBJECT,
        _ => 0,
    };
    (more as u64).saturating_add(1)
}
