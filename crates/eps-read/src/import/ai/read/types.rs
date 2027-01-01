use super::document::slot_of;
use super::{
    Affine, Arc, BlendMode, ColorMode, Dash, FillRule, HAIRLINE, HashMap, HashSet, Knockout, LayerColor, LineCap, LineJoin, Named, Node, NodeId, Obj,
    PageBox, Paint, Rect, V,
};
use crate::import::ai::no_memory;
use vectorcraft_color::Color;
use vectorcraft_doc::source::{Chunks, Room};

#[cfg(test)]
thread_local! {
    /// The objects [`UnreadMarks::any_in`] has looked up on this thread: its work.
    static UNREAD_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// [`UNREAD_LOOKUPS`] of this thread.
#[cfg(test)]
pub(crate) fn unread_lookups() -> usize {
    UNREAD_LOOKUPS.get()
}

/// Deepest nesting of layers, groups and dictionaries.
pub(super) const MAX_DEPTH: usize = 256;

/// Most nested pattern and symbol readers on one call stack.
pub(super) const MAX_SUBREADERS: usize = 32;

/// Most operands on the stack.
pub(super) const MAX_STACK: usize = 1 << 20;

/// Most objects read for each chunk of the editing data ([`NodeRoom`]). The `.ai` editing data writer writes
/// no more in a file ([`crate::import::MAX_EDITING_OBJECTS`]).
pub const MAX_NODES: usize = 4_000_000;

/// About the memory an object takes with its path, in bytes.
const NODE_MEMORY: u64 = 1 << 10;

/// The room for the objects of the editing data.
#[derive(Clone, Copy, Debug)]
pub(super) struct NodeRoom {
    /// The chunks of the data ([`Chunks::of_art`]).
    pub(super) chunks: Chunks,
    /// The most objects read: [`MAX_NODES`] for each chunk.
    pub(super) most: usize,
    /// The memory for those past one chunk's.
    memory: Room,
}

impl NodeRoom {
    /// The room for `len` bytes of data.
    pub(super) fn of(len: usize) -> Self {
        let chunks = Chunks::of_art(len as u64);
        Self { chunks, most: chunks.count(MAX_NODES), memory: Room::new(MAX_NODES, NODE_MEMORY) }
    }

    /// Fails when `nodes` objects are too many, or when the memory for them ran out.
    pub(super) fn check(&mut self, nodes: usize) -> Result<(), String> {
        if nodes > self.most {
            return Err(format!("it has more than {} objects", self.most));
        }
        self.memory.check(nodes).map_err(|_| no_memory())
    }
}

/// How many times the parts that objects may hold are read, for the styles that their objects don't take.
pub(super) const STYLE_READS: usize = 16;

/// The room for the parts ([`crate::import::ai::style::ArtStyle::parts`]) of the graphic styles that the
/// objects of an import take: each object holds its own.
#[derive(Clone, Copy, Debug)]
pub(super) struct StyleRoom {
    /// The most parts the objects hold.
    most: usize,
    held: usize,
    /// The parts of the styles read for an object, whether it took them or not.
    read: usize,
}

impl StyleRoom {
    /// The room for `most` parts.
    pub(super) fn of(most: usize) -> Self {
        Self { most, held: 0, read: 0 }
    }

    /// Counts the reading of a style of `parts` for one more object. Without room for the object to hold
    /// them, or for reading them, it isn't counted and returns false.
    pub(super) fn read(&mut self, parts: usize) -> bool {
        let read = self.read.saturating_add(parts);
        let fits = self.held.saturating_add(parts) <= self.most && read <= self.most.saturating_mul(STYLE_READS);
        if fits {
            self.read = read;
        }
        fits
    }

    /// Counts what the reader of a definition, lent this room, read since: `after` is what it has left. What
    /// its objects hold counts once the definition is kept.
    pub(super) fn take_reads(&mut self, after: Self) {
        self.read = after.read;
    }

    /// An object took the style of `parts` that was read for it.
    pub(super) fn hold(&mut self, parts: usize) {
        self.held = self.held.saturating_add(parts);
    }

    /// The parts that the objects hold.
    #[cfg(test)]
    pub(super) fn held(&self) -> usize {
        self.held
    }
}

/// The most objects all the blends of one import may lay out to be checked (each twice) and made
/// live; past it, blends keep their drawn steps. In a blend of type an object counts as more than one
/// by the type, members and anchors in it, and in other blends by the members and anchors laid out past
/// those drawn.
pub const BLEND_BUDGET: usize = 50_000;

/// Most points in one path.
pub(super) const MAX_POINTS: usize = 4_000_000;

/// Largest placed file's preview read (pixels).
pub(super) const MAX_PIXELS: u64 = 1 << 25;
/// Most placed files whose other placement ([`super::Structure::placed_elsewhere`]) is kept.
pub(crate) const MAX_PLACED_ELSEWHERE: usize = 4096;

/// The note for an image past the hard limits ([`super::raster::Limits`]) in a file without page
/// art to replace it.
pub(super) const IMAGE_TOO_LARGE: &str = "an image too large to read from the editing data was left out";

/// The note for an image whose operands or samples can't be read.
pub(super) const IMAGE_UNREAD: &str = "an image VectorCraft can't read was left out";

/// What an image past the hard limits is, as the notes name it: with page art, its box becomes
/// that art (#1479).
pub(super) const LARGE_IMAGES: &str = "very large images";

/// Largest side of the document and its artboards, and the limit on pattern tile coordinates (points).
pub const MAX_SIDE: f64 = 1e6;

/// Art space (y up) → a pattern's space in the document's terms (y down).
pub(crate) const FLIP: Affine = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]);

/// Most patterns read (others can't fill art).
pub const MAX_PATTERNS: usize = 4096;

/// Most symbol definitions read (instances of others come in as the page draws them).
pub const MAX_SYMBOLS: usize = 4096;

/// Most names a symbol list orders.
pub(super) const MAX_LISTED: usize = 4 * MAX_SYMBOLS;

/// Most characters of a path's note read (the version 7 specification allows 254, §5.3.1).
pub(super) const MAX_NOTE: usize = 1024;

/// Most object tags (`XT`) kept in one object's data. SVG import keeps the same number of `data-*`
/// attributes per element.
pub(super) const MAX_TAGS: usize = 64;

/// The longest identifier or string an object tag (`XT`) may have, in bytes: SVG import keeps
/// another application's attribute values up to the same length.
pub(super) const MAX_TAG_TEXT: usize = 64 * 1024;

/// The object tag that holds the object's URL (version 7 specification §7).
pub(super) const URL_TAG: &str = "AdobeURL";

/// The black of a paint the data gives no color for: a fill or stroke no color operator set, or an
/// image mask its `N` leaves uncolorized. Whether it is RGB or CMYK black depends on the document's
/// color mode, which can take every color of the data to tell ([`Reader::color_mode`]), so
/// [`settle_black`] replaces it once that is known: before the art when the header gives the mode
/// ([`Reader::set_color_model`]), so that it equals the same black set by the data. Data without
/// that header is read again in the mode found when any of its art has this black
/// ([`with_known_black`]). It draws as [`Color::BLACK`] and equals no color the data gives, which
/// are all from 0 to 1.
///
/// [`Reader::color_mode`]: super::Reader::color_mode
/// [`Reader::set_color_model`]: super::Reader::set_color_model
/// [`with_known_black`]: super::with_known_black
pub(super) const UNSET_BLACK: Color = Color::Rgb { r: -f32::MIN_POSITIVE, g: -f32::MIN_POSITIVE, b: -f32::MIN_POSITIVE };

/// The black a document of color mode `mode` paints with when nothing gives a color: black ink
/// alone in CMYK, RGB black in RGB.
pub(crate) fn default_black(mode: ColorMode) -> Color {
    match mode {
        ColorMode::Cmyk => Color::cmyk(0.0, 0.0, 0.0, 1.0),
        ColorMode::Rgb => Color::BLACK,
    }
}

/// `black` in place of `paint` when that is [`UNSET_BLACK`]; `None` for every other paint, an RGB
/// black the data gives included.
pub(super) fn settle_black(paint: &Paint, black: Color) -> Option<Paint> {
    (*paint == Paint::solid(UNSET_BLACK)).then(|| Paint::solid(black))
}

/// The color modes in which clipping paths too many to nest share a fill, some of them waiting for the
/// mode's black and the others setting it ([`super::Reader::clip_intersection`]).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct SharedIn {
    cmyk: bool,
    rgb: bool,
}

impl SharedIn {
    pub(super) fn add(&mut self, mode: ColorMode) {
        match mode {
            ColorMode::Cmyk => self.cmyk = true,
            ColorMode::Rgb => self.rgb = true,
        }
    }

    pub(super) fn merge(&mut self, other: Self) {
        self.cmyk |= other.cmyk;
        self.rgb |= other.rgb;
    }

    pub(super) fn has(self, mode: ColorMode) -> bool {
        match mode {
            ColorMode::Cmyk => self.cmyk,
            ColorMode::Rgb => self.rgb,
        }
    }

    /// Whether some share their fill only in the mode that isn't `mode`.
    pub(super) fn has_other(self, mode: ColorMode) -> bool {
        match mode {
            ColorMode::Cmyk => self.rgb,
            ColorMode::Rgb => self.cmyk,
        }
    }
}

/// What the color in force was set for ([`GState::fill_for`], [`GState::stroke_for`]): one set for a
/// clipping path stays after the end of its clipping group ([`super::Reader::end_container`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SetFor {
    /// The next path: none was painted since it was set, or one a gradient fills that `1 BB` can stroke.
    Next,
    /// A clipping path, which it paints.
    ClippingPath,
    /// Any other art.
    Art,
}

impl SetFor {
    /// After a path is painted: `clips` when it is a clipping path painted with this color.
    pub(super) fn painted(&mut self, clips: bool) {
        if *self == Self::Next {
            *self = if clips { Self::ClippingPath } else { Self::Art };
        }
    }
}

/// Consecutively created locked nodes that inherited the same directive, as inclusive ranges.
#[derive(Default)]
pub(super) struct LockOrigins {
    ranges: Vec<(NodeId, NodeId, u64)>,
    replacements: HashMap<NodeId, Option<u64>>,
}

impl LockOrigins {
    pub(super) fn insert(&mut self, id: NodeId, origin: u64) {
        if let Some((_, end, previous)) = self.ranges.last_mut()
            && *previous == origin
            && end.0.checked_add(1) == Some(id.0)
        {
            *end = id;
        } else {
            self.ranges.push((id, id, origin));
        }
    }

    pub(super) fn origin(&self, id: NodeId) -> Option<u64> {
        if let Some(origin) = self.replacements.get(&id) {
            return *origin;
        }
        let after = self.ranges.partition_point(|(start, _, _)| *start <= id);
        let (_, end, origin) = self.ranges.get(after.checked_sub(1)?)?;
        (id <= *end).then_some(*origin)
    }

    pub(super) fn replace(&mut self, retained: NodeId, object: &Node) {
        let source = object.locked.then(|| self.origin(object.id)).flatten();
        if source != self.origin(retained) {
            self.replacements.insert(retained, source);
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct GState {
    pub(crate) fill: Paint,
    pub(crate) stroke: Paint,
    /// What the fill and the stroke color in force were set for.
    pub(super) fill_for: SetFor,
    pub(super) stroke_for: SetFor,
    pub(crate) width: f64,
    pub(crate) cap: LineCap,
    pub(crate) join: LineJoin,
    pub(crate) miter: f64,
    pub(crate) dash: Option<Dash>,
    pub(super) rule: FillRule,
    pub(super) opacity: f32,
    pub(super) blend: BlendMode,
    pub(super) isolate: bool,
    pub(super) knockout: Knockout,
    pub(super) knockout_shape: bool,
    /// How many texts that were never updated the art was in where the transparency (`Xy`) was set last: in the art of
    /// more of them, it is carried over from before the innermost one ([`Reader::note_carried_look`]).
    pub(super) set_in: usize,
    pub(crate) overprint_fill: bool,
    pub(crate) overprint_stroke: bool,
    pub(super) locked: bool,
    /// The lock directive that set this state, shared by art that inherits that lock.
    pub(super) lock_origin: Option<u64>,
    pub(super) hidden: bool,
    /// The note (`%AI3_Note:`) the paths that follow get, until another replaces it (`None`: no
    /// note comment yet; empty: none).
    pub(super) note: Option<String>,
    /// Show Center (`1 Ap`) for the paths that follow (`None`: the path's default).
    pub(super) show_center: Option<bool>,
}

impl GState {
    /// Take the fill, the stroke, its attributes and the fill rule of `from`.
    pub(super) fn take_paint(&mut self, from: &Self) {
        (self.fill, self.stroke, self.dash) = (from.fill.clone(), from.stroke.clone(), from.dash.clone());
        (self.fill_for, self.stroke_for) = (from.fill_for, from.stroke_for);
        (self.width, self.cap, self.join, self.miter, self.rule) = (from.width, from.cap, from.join, from.miter, from.rule);
        (self.overprint_fill, self.overprint_stroke) = (from.overprint_fill, from.overprint_stroke);
    }

    /// After art that isn't painted as a path of its own (type and its type path, an image mask, a
    /// clipping group, an opacity mask): the colors set before it weren't set for the clipping path
    /// that follows. As after a path ([`SetFor::painted`]), that is both, also one the art doesn't use.
    pub(crate) fn used_by_art(&mut self) {
        self.fill_for.painted(false);
        self.stroke_for.painted(false);
    }
}

impl Default for GState {
    fn default() -> Self {
        let black = Paint::solid(UNSET_BLACK);
        Self {
            fill: black.clone(),
            stroke: black,
            fill_for: SetFor::Art,
            stroke_for: SetFor::Art,
            width: 1.0,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter: 10.0,
            dash: None,
            rule: FillRule::NonZero,
            opacity: 1.0,
            blend: BlendMode::Normal,
            isolate: false,
            knockout: Knockout::Off,
            knockout_shape: false,
            set_in: 0,
            overprint_fill: false,
            overprint_stroke: false,
            locked: false,
            lock_origin: None,
            hidden: false,
            note: None,
            show_center: None,
        }
    }
}

impl GState {
    /// [`settle_black`] in the fill and the stroke color.
    pub(super) fn settle_black(&mut self, black: Color) {
        for paint in [&mut self.fill, &mut self.stroke] {
            if let Some(settled) = settle_black(paint, black) {
                *paint = settled;
            }
        }
    }

    /// The width its stroke draws at (see [`line_width`]).
    pub(crate) fn line_width(&self) -> f64 {
        line_width(self.width)
    }
}

/// The width a stroke of `w w` draws at: `0 w` is the thinnest line a device draws, a [`HAIRLINE`].
pub(super) fn line_width(w: f64) -> f64 {
    if w > 0.0 { w } else { HAIRLINE }
}

/// The blend modes by their number in `Xy`.
pub(super) const BLENDS: [BlendMode; 16] = [
    BlendMode::Normal,
    BlendMode::Multiply,
    BlendMode::Screen,
    BlendMode::Overlay,
    BlendMode::SoftLight,
    BlendMode::HardLight,
    BlendMode::ColorDodge,
    BlendMode::ColorBurn,
    BlendMode::Darken,
    BlendMode::Lighten,
    BlendMode::Difference,
    BlendMode::Exclusion,
    BlendMode::Hue,
    BlendMode::Saturation,
    BlendMode::Color,
    BlendMode::Luminosity,
];

/// The name effects take for blend mode `n` of `Xy` (and of effects' `blnd`).
pub(in super::super) fn blend_name(n: usize) -> String {
    format!("{:?}", blend_mode(n))
}

/// Blend mode `n` of `Xy` (Normal when it is out of range).
pub(in super::super) fn blend_mode(n: usize) -> BlendMode {
    BLENDS.get(n).copied().unwrap_or(BlendMode::Normal)
}

#[derive(Debug, Default)]
pub(super) struct LayerAttrs {
    pub(super) name: String,
    pub(super) visible: bool,
    pub(super) preview: bool,
    pub(super) locked: bool,
    pub(super) printable: bool,
    pub(super) template: bool,
    pub(super) dim: Option<u8>,
    pub(super) dim_all_art: bool,
    pub(super) color: Option<LayerColor>,
    /// The layer's name (`Ln`) was read and nothing else started since: a dictionary that comes
    /// next is the layer's.
    pub(super) named: bool,
    /// The XML id (`AI10_ArtUID`) in the layer's dictionary.
    pub(super) uid: Option<String>,
}

#[derive(Debug)]
pub(super) enum Kind {
    Layer(Box<LayerAttrs>),
    Group,
    /// Wraparound text (`*w` … `*W`, version 7 specification §15.4.2): a group whose objects other
    /// than its type are wrap objects. Type masks move out of a visible group and stay inside a
    /// hidden one ([`Reader::end_wraparound`]).
    Wrap,
    Compound,
    Clip,
    Mask,
    /// The art that stands for text that was never updated ([`super::legacy_object`]).
    LegacyText,
    Obj(Box<Obj>),
}

/// An object's transparency (`Xy`): opacity, blending mode, isolation, knockout and knockout shape.
pub(super) type ObjectState = (f32, BlendMode, bool, Knockout, bool);

/// The transparency that the parts of an object have from it: opacity, blending mode, isolation and knockout shape.
pub(super) type PartState = (f32, BlendMode, bool, bool);

/// The objects of a container that became those of the compound path around it ([`Reader::add_parts`]).
#[derive(Debug)]
pub(super) struct AddedParts {
    /// The last one.
    pub(super) last: NodeId,
    /// The transparency that each has without the container's.
    pub(super) own: Vec<PartState>,
    /// Where they were all painted with one transparency, which what is written after the container takes the place of: how
    /// many objects are looked at to give them another.
    pub(super) painted: Option<usize>,
    /// The entry that each had in [`Reader::type_looks`].
    pub(super) looks: Vec<Option<PartState>>,
    /// Do they have the container's transparency?
    pub(super) set: bool,
    /// Does any have an opacity mask without the container's?
    pub(super) own_mask: bool,
    /// Are they the frames of one linked text object used as a mask?
    pub(super) one_story: bool,
    /// Is the container's opacity mask kept for them ([`Reader::parts_take_mask`])?
    pub(super) masked: bool,
    /// Are they clipping paths alone, with no fills read apart? The last path then takes the container's opacity mask, until
    /// the compound path around several ends ([`Reader::paths_masks`]).
    pub(super) only_paths: bool,
}

/// The opacity masks of groups in a compound path that hold several clipping paths alone, for the last of those paths
/// ([`Reader::paths_masks`]).
#[derive(Debug)]
pub(super) struct PathsMasks {
    /// The path's own opacity mask, which those of the groups took the place of on it.
    pub(super) own: Option<Box<vectorcraft_doc::OpacityMask>>,
    /// The masks from the innermost group out, each with the number of its paths.
    pub(super) masks: Vec<(usize, vectorcraft_doc::OpacityMask)>,
}

#[derive(Debug)]
pub(super) struct Frame {
    pub(super) kind: Kind,
    pub(super) children: Vec<Node>,
    /// Opened on a `%_` line.
    pub(super) hidden: bool,
    /// [`Reader::after_object`] when it opened.
    pub(super) after: bool,
    /// [`Reader::after_unread_object`] when it opened.
    pub(super) after_unread_object: bool,
    /// [`Reader::plugin_ended`] when it opened.
    pub(super) plugin_ended: Option<(NodeId, PluginEnded)>,
    /// [`Reader::group_ended`] when it opened.
    pub(super) group_ended: bool,
    /// [`Reader::look_ended`] when it opened.
    pub(super) look_ended: Option<NodeId>,
    /// [`Reader::plugin_group`] when it opened.
    pub(super) plugin_group: Option<NodeId>,
    /// [`Reader::group_tags`] when it opened.
    pub(super) group_tags: Option<(NodeId, usize)>,
    /// [`Reader::legacy_apart`] when it opened.
    pub(super) legacy_apart: Option<(NodeId, bool)>,
    /// [`Reader::legacy_clip`] when it opened.
    pub(super) legacy_clip: Option<NodeId>,
    /// [`Reader::mesh_ended`] when it opened.
    pub(super) mesh_ended: bool,
    /// The state when it opened (a container's lock and visibility; a dictionary's state to go
    /// back to).
    pub(super) gs: GState,
    /// Unresolved pattern paint saved by `q`, which restores graphics state at `Q`.
    pub(super) pending_unread_fill: bool,
    pub(super) pending_unread_stroke: bool,
    /// The operand stack's height when it opened.
    pub(super) base: usize,
    /// Where what it holds starts in the data.
    pub(super) start: usize,
    /// Whether a child with an incomplete opacity mask was removed.
    pub(super) mask_owner_left_out: bool,
    /// The clipping paths' indexes among the children.
    pub(super) clips: Vec<usize>,
    /// Its wrap objects, those of wraparound text that ended in it included ([`Reader::end_wraparound`]).
    pub(super) wraps: WrapPlaces,
    /// The objects that the last container in it added to this one.
    pub(super) parts: Option<AddedParts>,
    /// A compound member group explicitly declares its subpaths' winding with `D`.
    pub(super) compound_members: bool,
    /// Unread kinds belonging to this top-level object.
    pub(super) unread: Vec<String>,
    /// [`Reader::type_in_layer`] when it opened.
    pub(super) type_in_layer: bool,
    /// [`Reader::skipped`] when it opened.
    pub(super) skipped: usize,
    /// [`Reader::left_out`] when it opened.
    pub(super) left_out: usize,
    /// [`Reader::missing`] when it opened.
    pub(super) missing: Missing,
    /// An opacity mask's art: the warnings about it ([`Reader::warn_once_shown`]).
    pub(super) notes: Vec<&'static str>,
    /// A dictionary in the art: the transparency (`Xy`) its art set last, which stays after it.
    pub(super) state: Option<ObjectState>,
    /// The last envelope whose dictionary was read in it, when it doesn't wait for its drawn art.
    pub(super) drawn_envelope: Option<DrawnEnvelope>,
}

/// What copies ([`Reader::reads_copies`]) lack of what their drawn looks show ([`Reader::missing`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Missing {
    /// Objects that weren't read, with nothing in their place.
    pub(super) objects: usize,
    /// Objects with a fill or stroke whose pattern wasn't read.
    pub(super) patterns: usize,
    /// Paths with a fill or stroke whose gradient the file doesn't define.
    pub(super) gradients: usize,
}

impl Missing {
    /// Is nothing missing from the object or its paint?
    pub(super) fn is_none(self) -> bool {
        self == Self::default()
    }

    /// What is missing without `other`, which is part of it.
    pub(super) fn without(self, other: Self) -> Self {
        Self {
            objects: self.objects.saturating_sub(other.objects),
            patterns: self.patterns.saturating_sub(other.patterns),
            gradients: self.gradients.saturating_sub(other.gradients),
        }
    }
}

/// What one copy lacks ([`Reader::missing_in`]).
#[derive(Debug, Clone, Copy)]
pub(super) struct MissingIn {
    /// All that the object, or something in it, lacks, `counted` or not.
    pub(super) missing: Missing,
    /// It counts in [`Reader::missing`], for what the object is in: the object shows with that.
    pub(super) counted: bool,
}

/// An envelope that stays its drawn art, from its dictionary to its plugin's `XP`.
#[derive(Debug, Clone, Copy)]
pub(super) struct DrawnEnvelope {
    /// How many children the innermost frame had: its drawn art is the one child after them.
    pub(super) siblings: usize,
    /// Its contents hold type.
    pub(super) typed: bool,
    /// How many of its text slots, hidden, are the children right before its drawn art.
    pub(super) slots: usize,
}

/// What a plugin's `XP` just ended, for the style marker that may follow it.
#[derive(Debug, Clone, Copy)]
pub(super) enum PluginEnded {
    /// An envelope, the last child of the innermost frame, live or as its drawn art, with this many
    /// of its text slots right before it.
    Envelope(usize),
    /// A blend that wasn't made live: what the file draws of it is the last child of the innermost
    /// frame. Its own art (its key objects and spine) was taken out, or may still be there.
    Blend { own_art_out: bool },
}

/// The places, among a container's objects, of those that are or hold wrap objects. One that leaves the container takes its
/// place along, so type after it no longer counts as after a wrap object.
#[derive(Debug, Default)]
pub(super) struct WrapPlaces {
    /// Lowest first, each once.
    places: Vec<usize>,
    /// Is there one whose place isn't known? It stays, whatever leaves.
    unplaced: bool,
}

impl WrapPlaces {
    /// Does the container hold wrap objects?
    pub(super) fn any(&self) -> bool {
        self.unplaced || !self.places.is_empty()
    }

    /// Does it hold any below place `at`?
    pub(super) fn any_below(&self, at: usize) -> bool {
        self.unplaced || self.places.first().is_some_and(|&p| p < at)
    }

    /// The object at place `at`, the last one or the next one added, is or holds a wrap object.
    pub(super) fn note(&mut self, at: usize) {
        self.unplace(at.saturating_add(1));
        if self.places.last() != Some(&at) {
            self.places.push(at);
        }
    }

    /// The objects from place `from` on take other places: theirs aren't known.
    pub(super) fn unplace(&mut self, from: usize) {
        let kept = self.places.len();
        self.forget_from(from);
        self.unplaced |= self.places.len() < kept;
    }

    /// The objects from place `from` on hold no wrap objects of the container.
    pub(super) fn forget_from(&mut self, from: usize) {
        self.places.truncate(self.places.partition_point(|&p| p < from));
    }

    /// The object at place `at` no longer is or holds a wrap object there. Whether it did.
    pub(super) fn forget(&mut self, at: usize) -> bool {
        self.places.binary_search(&at).map(|i| self.places.remove(i)).is_ok()
    }

    /// `count` objects that hold no wrap objects go in at place `at`, and those from there on move up.
    pub(super) fn insert(&mut self, at: usize, count: usize) {
        let from = self.places.partition_point(|&p| p < at);
        for p in self.places.iter_mut().skip(from) {
            *p += count;
        }
    }

    /// The objects at places `start` to `end` leave, `end` included, and those after them move down.
    pub(super) fn remove(&mut self, start: usize, end: usize) {
        let first = self.places.partition_point(|&p| p < start);
        let after = self.places.partition_point(|&p| p <= end);
        self.places.drain(first..after);
        for p in self.places.iter_mut().skip(first) {
            *p -= end - start + 1;
        }
    }

    /// Objects at `removed`, in ascending order, leave and those after them move down.
    pub(super) fn remove_many(&mut self, removed: &[usize]) {
        let Some(&start) = removed.first() else { return };
        let first = self.places.partition_point(|&p| p < start);
        let mut kept = first;
        let mut shift = 0;
        for i in first..self.places.len() {
            let place = self.places[i];
            while removed.get(shift).is_some_and(|&at| at < place) {
                shift += 1;
            }
            if removed.get(shift) != Some(&place) {
                self.places[kept] = place - shift;
                kept += 1;
            }
        }
        self.places.truncate(kept);
    }
}

/// What VectorCraft's own entries in a group's dictionary say that it stands for.
#[derive(Clone, Debug)]
pub(super) enum LayerMark {
    /// All the art of a layer, whose opacity mask the group has ([`crate::ai_editing::LAYER_MASK_KEY`]).
    Art,
    /// A sublayer in such a group ([`crate::ai_editing::SUBLAYER_KEY`]): its color, whether it is a
    /// template, prints and shows in Preview, the percentage its images are dimmed to, and whether
    /// Dim All Art is enabled for a template layer.
    Sublayer((LayerColor, bool, bool, bool, Option<u8>, bool)),
}

/// The marks of the objects that hold something unread, in reading order, each object marked once,
/// and the objects' ids: art is looked up in those, not in each mark of the file.
#[derive(Debug, Default)]
pub(super) struct UnreadMarks {
    marks: Vec<(NodeId, Vec<String>)>,
    ids: HashSet<NodeId>,
    /// Whether an object in a container is marked, for the containers [`Self::any_in`] went through. What
    /// is in one stays as it is once it is read, but for what a style takes out ([`Self::forget`]).
    within: HashMap<NodeId, bool>,
}

impl UnreadMarks {
    /// Mark object `id`, which holds the unread `kinds`.
    pub(super) fn push(&mut self, id: NodeId, kinds: Vec<String>) {
        self.marks.push((id, kinds));
        self.ids.insert(id);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }

    /// Is the last mark that of `id`?
    pub(super) fn last_is(&self, id: NodeId) -> bool {
        self.marks.last().is_some_and(|(last, _)| *last == id)
    }

    /// Is object `id` itself marked?
    pub(super) fn is_marked(&self, id: NodeId) -> bool {
        self.ids.contains(&id)
    }

    /// Take the last mark off when it is that of one of `ids`: its kinds.
    pub(super) fn pop_of(&mut self, ids: &HashSet<NodeId>) -> Option<Vec<String>> {
        let (id, kinds) = self.marks.pop_if(|(id, _)| ids.contains(id))?;
        self.ids.remove(&id);
        Some(kinds)
    }

    /// Take the mark of `id` off: its kinds, none when it has no mark.
    pub(super) fn take_off(&mut self, id: NodeId) -> Vec<String> {
        if !self.ids.remove(&id) {
            return vec![];
        }
        let at = self.marks.iter().rposition(|(marked, _)| *marked == id);
        at.map(|at| self.marks.remove(at).1).unwrap_or_default()
    }

    /// The last mark, when it is that of `from`, becomes that of `to`.
    pub(super) fn move_last(&mut self, from: NodeId, to: NodeId) {
        if let Some((id, _)) = self.marks.last_mut().filter(|(id, _)| *id == from) {
            *id = to;
            self.ids.remove(&from);
            self.ids.insert(to);
        }
    }

    /// Is `n`, or an object in it, marked?
    pub(super) fn any_in(&mut self, n: &Node) -> bool {
        if self.ids.is_empty() {
            return false;
        }
        #[cfg(test)]
        UNREAD_LOOKUPS.with(|c| c.set(c.get() + 1));
        if self.ids.contains(&n.id) {
            return true;
        }
        let Some(children) = n.children() else { return false };
        if let Some(known) = self.within.get(&n.id) {
            return *known;
        }
        let found = children.iter().any(|c| self.any_in(c));
        self.within.insert(n.id, found);
        found
    }

    /// Objects were taken out of `n`, or of the containers in it: [`Self::any_in`] goes through them again.
    pub(super) fn forget(&mut self, n: &Node) {
        if !self.within.is_empty() {
            n.walk(&mut |n| {
                self.within.remove(&n.id);
            });
        }
    }

    /// What the marked objects hold that isn't read, in reading order.
    pub(super) fn kinds(&self) -> impl Iterator<Item = &String> {
        self.marks.iter().flat_map(|(_, kinds)| kinds)
    }

    /// The marks, in reading order.
    pub(super) fn into_marks(self) -> Vec<(NodeId, Vec<String>)> {
        self.marks
    }
}

/// What was found out about the art that blends' records follow. What is in a container stays as it is
/// once it is read, but for what a style takes out ([`Self::forget`]), so each is gone through once,
/// however many records follow it and however deep it is in the steps of blends.
#[derive(Debug, Default)]
pub(super) struct BlendArt {
    /// Whether a child of a container is a part of a blend's own art.
    parts: HashMap<NodeId, bool>,
    /// Whether a container holds the slot of type that the file's art holds.
    typed: HashMap<NodeId, bool>,
    /// The drawn steps of the blends that wait for their type, with the blends' own art.
    pub(super) waits: HashMap<NodeId, NodeId>,
    /// The containers with no waiting blend in them.
    clear: HashSet<NodeId>,
}

impl BlendArt {
    /// Is a child of `n` a key object or the spine of a blend (`roles`)?
    pub(super) fn holds_parts<T>(&mut self, n: &Node, roles: &HashMap<NodeId, T>) -> bool {
        let part = |k: &Arc<Node>| {
            #[cfg(test)]
            note_blend_look();
            roles.contains_key(&k.id)
        };
        n.children().is_some_and(|c| *self.parts.entry(n.id).or_insert_with(|| c.iter().any(part)))
    }

    /// Is `n` the slot of type, or does it hold one? Not of type that a look draws.
    pub(super) fn holds_type(&mut self, n: &Node) -> bool {
        #[cfg(test)]
        note_blend_look();
        let name = n.name.as_deref();
        if slot_of(name).is_some() {
            return !super::is_look_slot(name);
        }
        let Some(children) = n.children() else { return false };
        if let Some(known) = self.typed.get(&n.id) {
            return *known;
        }
        let found = children.iter().any(|c| self.holds_type(c));
        self.typed.insert(n.id, found);
        found
    }

    /// Objects were taken out of `n`, or of the containers in it: they are gone through again for the
    /// parts of blends and for type.
    pub(super) fn forget(&mut self, n: &Node) {
        if !self.parts.is_empty() || !self.typed.is_empty() {
            n.walk(&mut |n| {
                self.parts.remove(&n.id);
                self.typed.remove(&n.id);
            });
        }
    }

    /// The blends in `n` that wait no longer do: their own art into `gone`, and the containers round
    /// their steps into `holders`.
    pub(super) fn take_waiting(&mut self, n: &Node, gone: &mut HashSet<NodeId>, holders: &mut HashSet<NodeId>) {
        if self.waits.is_empty() {
            return;
        }
        #[cfg(test)]
        note_blend_look();
        gone.extend(self.waits.remove(&n.id));
        let Some(children) = n.children() else { return };
        if !self.clear.insert(n.id) {
            return;
        }
        let before = gone.len();
        for c in children {
            self.take_waiting(c, gone, holders);
        }
        if gone.len() > before {
            holders.insert(n.id);
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many objects this thread has looked at to find out what [`BlendArt`] keeps, and to find the
    /// own art of a blend that a style's marker follows.
    static BLEND_LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// [`BLEND_LOOKS`] of this thread.
#[cfg(test)]
pub(crate) fn blend_looks() -> usize {
    BLEND_LOOKS.get()
}

/// Adds one to [`BLEND_LOOKS`].
#[cfg(test)]
pub(super) fn note_blend_look() {
    BLEND_LOOKS.set(BLEND_LOOKS.get() + 1);
}

/// An envelope whose dictionary was read, waiting for its drawn art and its plugin's `XP` (see
/// [`super::super::envelope`]).
#[derive(Debug)]
pub(super) struct PendingEnvelope {
    pub(super) obj: Obj,
    /// The group on `%_` lines before the dictionary.
    pub(super) before: Option<Node>,
    /// The art in the dictionary's `AIDeformArtKey` block.
    pub(super) inner: Vec<Node>,
    /// Both lack nothing that isn't read ([`Reader::missing_in`]).
    pub(super) whole: bool,
    /// How many frames were open when the dictionary closed, and how many children the innermost
    /// had: its drawn art is the one child after them.
    pub(super) depth: usize,
    pub(super) siblings: usize,
    /// Where the innermost of them starts in the data ([`Frame::start`]): a later one can be as deep.
    pub(super) start: usize,
    /// Its contents hold type: it is settled once the type is laid out
    /// ([`super::super::envelope::TypedEnvelope`]).
    pub(super) typed: bool,
    /// How many of its text slots, hidden, are the children right before its drawn art.
    pub(super) slots: usize,
}

/// What a reader of a pattern's definition has of its head, `(name) llx lly urx ury`: the operands
/// before its first operator.
#[derive(Debug, Default)]
pub(super) struct PatternHead {
    pub(super) taken: bool,
    pub(super) name: String,
    /// The tile in the pattern's space (y up).
    pub(super) tile: Option<Rect>,
}

/// What a reader of a symbol's definition has read of the symbol besides its art.
#[derive(Debug, Default)]
pub(super) struct SymbolHead {
    /// Its art is written in art space (y up), as `%AI10_BeginSymbol` starts it, not in the
    /// symbol's own space ([`super::Reader::space`]).
    pub(super) art_space: bool,
    /// `AI13PatternRegistrationType` in the dictionary after the art.
    pub(super) registration: Option<f64>,
    /// Its export type is Graphic ([`crate::symbol_guides`]).
    pub(super) graphic: bool,
    /// Its 9-slice guides are on: their grid, when the dictionary has a whole one.
    pub(super) guides: Option<Option<crate::symbol_guides::Grid>>,
    pub(super) dynamic: bool,
    /// The base symbol and the replacements that make it a variant, by their names in the file.
    pub(super) variant: Option<vectorcraft_doc::SymbolVariant>,
    /// The objects of its art that have an id for the instances' changes, with that id
    /// ([`super::dynamic`]).
    pub(super) parts: Vec<(NodeId, String)>,
    /// The writer declares its pattern matrices to be in symbol-art coordinates (version 1).
    pub(super) pattern_space: bool,
    /// Art the reader left out (type it can't place, a placed file, non-native art, an image it
    /// can't read or place, a gradient it can't read): the symbol isn't kept, and its instances come
    /// in as the page draws them, within the box of the rest.
    pub(super) left_out: bool,
    /// A gradient instance the reader can't make a paint of (a gradient the file doesn't define,
    /// or one it can't place) is the next path's fill or stroke: the art is left out when that
    /// path paints it.
    pub(super) missing_fill: bool,
    pub(super) missing_stroke: bool,
}

/// The colors a brush's art uses, counted as the page's are once a brush that is kept uses the art.
#[derive(Debug, Default)]
pub(super) struct BrushArtColors {
    /// The named colors defined by its color operators and image separation inks.
    pub(super) spots: Vec<Named>,
    /// The named colors used by its mesh corners.
    pub(super) mesh_spots: Vec<Named>,
    /// The colors its gradient stops name.
    pub(super) stop_spots: Vec<Named>,
    /// Its colors set in each model.
    pub(super) cmyk: usize,
    pub(super) rgb: usize,
    /// It lost inks that its colors mix ([`super::Structure::mixed_inks`]).
    pub(super) mixed_inks: bool,
}

impl BrushArtColors {
    /// Keep at most `limit` names, using the first definition in color operator and image ink,
    /// mesh corner, then gradient stop order. A name that is both a spot ink's and a process color's
    /// keeps the first definition of each kind, and counts twice. The first use at each other tint is kept
    /// too ([`FirstColors`]).
    pub(super) fn keep_first(&mut self, limit: usize) {
        let mut first = FirstColors::new(limit);
        self.spots.retain(|n| first.keep(n));
        self.mesh_spots.retain(|n| first.keep(n));
        self.stop_spots.retain(|n| first.keep(n));
    }
}

/// Picks the first definition of each name and kind out of the named colors of brush art, up to a number
/// of them. The first use of a kept one at each other tint is picked too, which the warnings about links at such
/// tints need (`Reader::file_swatches`): up to the same number in all, and apart from that the first one at a tint
/// that shows none of it ([`Named::is_blank`]). Past that number the warning on alike tints can be missing.
#[derive(Debug)]
pub(super) struct FirstColors {
    limit: usize,
    /// The names and kinds kept, each with the bits of the tints that a use of it was kept for. All tints that show
    /// none of it are one.
    kept: HashMap<(String, bool), HashSet<u32>>,
    /// How many uses were kept for another tint than the first one of their name and kind, without those that show none
    /// of the color.
    more_tints: usize,
}

impl FirstColors {
    pub(super) fn new(limit: usize) -> Self {
        Self { limit, kept: HashMap::new(), more_tints: 0 }
    }

    /// Whether `n`, the next color in order, is kept.
    pub(super) fn keep(&mut self, n: &Named) -> bool {
        let blank = n.is_blank();
        let tint = if blank { 0.0_f32 } else { n.tint }.to_bits();
        let key = (n.name.clone(), n.spot);
        if let Some(tints) = self.kept.get_mut(&key) {
            let new = (blank || self.more_tints < self.limit) && tints.insert(tint);
            self.more_tints += usize::from(new && !blank);
            return new;
        }
        let room = self.kept.len() < self.limit;
        if room {
            self.kept.insert(key, HashSet::from([tint]));
        }
        room
    }
}

/// An image's operands, from `XN` and before `XI`.
#[derive(Debug, Default)]
pub(super) struct Raster {
    pub(super) space: Option<String>,
    /// The ink of an image in a Separation space (`XC`): its paint at 100 % and the named colour
    /// for its swatch (`paint::separation_ink`).
    pub(super) ink: Option<(Paint, Option<Named>)>,
    /// `XI`'s operands when its samples follow as hex in comment lines (`%FF00…`) up to
    /// `%AI5_EndRaster`, the form the version 7 specification documents (§8).
    pub(super) operands: Option<Vec<V>>,
    /// A binary `XI` or linked `XF` header was read directly, without pending hex samples.
    pub(super) header_read: bool,
    /// The bytes of those hex digits, up to `max`.
    pub(super) samples: Vec<u8>,
    /// The bytes of samples the image reads (0 when it isn't read).
    pub(super) max: usize,
    /// A digit waiting for its pair.
    pub(super) half: Option<u8>,
    /// Its image doesn't show (`1 Xw`, outside a compound path).
    pub(super) hidden: bool,
    /// It is on `%_` lines.
    pub(super) on_hidden_lines: bool,
    /// Its image has counted as one that isn't read ([`Reader::count_open_image`]).
    pub(super) counted: bool,
}

impl Raster {
    /// No image was read from the raster object so far: it has none, or `%AI5_EndRaster` has yet to
    /// end the samples of the one it has.
    pub(super) fn unread(&self) -> bool {
        self.operands.is_some() || !self.header_read
    }
}

/// A placed file's operands, from `` ` `` and its preview, until `~`.
#[derive(Debug, Default)]
pub(super) struct Place {
    /// The canvas, where the file's pixels are → art space.
    pub(super) matrix: Option<Affine>,
    /// The file's box (`llx lly urx ury`): its size is the file's, in pixels.
    pub(super) bounds: Option<Rect>,
    pub(super) path: String,
    /// The preview as a PNG, and its size in pixels.
    pub(super) preview: Option<(Vec<u8>, u32, u32)>,
    /// The file's folder relative to the document's (`src/`), from the string between
    /// `%AI28_BeginPlacedRelativePath` and its end.
    pub(super) folder: Option<String>,
    /// The operand stack's height at `%AI28_BeginPlacedRelativePath`, until its end.
    pub(super) folder_at: Option<usize>,
    /// The file's bytes, when the data includes them between `%%BeginDocument:` and
    /// `%%EndDocument` (at most [`MAX_PLACED_DOCUMENT`]).
    pub(super) document: Option<Vec<u8>>,
    /// The data includes the file's bytes, also when they are too many for `document`.
    pub(super) included: bool,
    /// The data names the file for its page to include (`%%IncludeFile:`).
    pub(super) named: bool,
    /// No `~` came before its `%AI5_EndPlace`.
    pub(super) unterminated: bool,
    /// It is a raster file (`%%FileType: 1`), whose matrix takes its rows from a space with y down.
    pub(super) raster: bool,
    /// Its `` ` `` was read.
    pub(super) ticked: bool,
    /// It began on a `%_` line, hidden, or in a layer or a group that doesn't show.
    pub(super) hidden: bool,
    /// What it holds can't be read: operands of another shape, a second `` ` ``, a second nonempty
    /// included document body, or an included document that doesn't end.
    pub(super) broken: bool,
}

/// The longest relative folder of a placed file read (bytes).
pub(super) const MAX_PLACED_FOLDER: usize = 4096;

/// The dictionary entry after a placed PDF or `.ai` file that holds the page shown (1-based).
pub(super) const PLACED_PAGE: &str = "AI11 PlacedPDFPageIndex";
/// The dictionary entry after a placed PDF or `.ai` file that holds the box it is cropped to.
pub(super) const PLACED_CROP: &str = "AI11 PlacedPDFCropTo";

/// The placed file just read, until the dictionary after it: it may say the file is a page of a
/// PDF or `.ai` file.
#[derive(Debug)]
pub(super) struct PlacedTail {
    /// Its linked image.
    pub(super) id: NodeId,
    /// Its image's key in the document's images.
    pub(super) key: String,
    /// The key before the page suffix, when the stored key already has one.
    pub(super) preview_key: Option<String>,
    /// The size of its box.
    pub(super) size: (f64, f64),
    /// Its image's blob was stored for it, not shared with an earlier image.
    pub(super) fresh: bool,
    /// The frames open when it was read: its dictionary closes at the same depth.
    pub(super) depth: usize,
}

/// Type whose art style wasn't taken as its appearance and whose drawn look was copies of the type,
/// which are gone. The importer notes it ([`TYPE_STYLE_UNREAD`]) when the type comes in, unless
/// type in `beside` does too.
#[derive(Clone, Debug, PartialEq)]
pub struct TypeLeftPlain {
    /// The type's text slot.
    pub slot: NodeId,
    /// The text slots its look showed beside a single copy: with one of them filled, that copy was
    /// the characters themselves, not the style's drawing. Empty when the look had several copies,
    /// which are noted whatever is beside them, and past the reader's budget for these lists.
    pub beside: Vec<NodeId>,
}

/// A placed file the dictionary after it says is a page of a PDF or `.ai` file. Its linked image
/// becomes a placed document once the layers have been compared with the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedPage {
    /// The linked image.
    pub id: NodeId,
    /// The page shown (1-based).
    pub page: u32,
    /// The art's bounds are shown, not `page_box`.
    pub bounding: bool,
    /// The box of the page shown.
    pub page_box: PageBox,
    /// The size of the placed file's box.
    pub size: (f64, f64),
}

/// An included EPS whose linked preview becomes a placed document once it is settled where placed files go.
#[derive(Debug)]
pub struct PlacedEps {
    /// The linked image.
    pub id: NodeId,
    /// The document that replaces the image.
    pub placed: vectorcraft_doc::PlacedDocument,
    /// The EPS bytes stored under the placed document's key when it replaces the image.
    pub blob: vectorcraft_doc::ImageBlob,
}

/// A placed raster file that the data keeps no preview of: a linked image, once the page has a picture of it to show.
#[derive(Clone, Debug)]
pub struct UnreadLink {
    /// The box in its place.
    pub id: NodeId,
    /// The path of the file, and that from the document's folder where the data has one.
    pub link: vectorcraft_doc::LinkInfo,
    /// Where its pixels can be: each takes a square of side 1, their first row along its top, to the document. They start
    /// at the canvas point of art space's origin in the first, and at the corner of the file's box in the second.
    pub places: [Affine; 2],
    /// The opacity that the data gives it, from 0 to 1. Its box has none of its transparency.
    pub opacity: f32,
    /// The blending mode that the data gives it.
    pub blend: BlendMode,
    /// Whether its opacity and opacity mask define its knockout shape ([`Node::knockout_shape`]).
    pub knockout_shape: bool,
}

/// The kind of the placed files that aren't read.
pub(crate) const PLACED_FILES: &str = "placed files";

/// The largest placed file kept from the bytes the data includes (the largest file File › Place
/// reads).
pub(super) const MAX_PLACED_DOCUMENT: usize = 256 << 20;

/// The type a placed EPS file's bytes are stored with.
pub(super) const EPS_MIME: &str = "application/postscript";

/// What the open result says of placed files: they show the preview the file keeps of them.
pub const LINKED_PREVIEWS: &str =
    "linked pictures show the low-resolution preview saved in the file until their files are found: relink them in the Links panel";

/// What the open result says of placed files whose bytes the data includes and that come in as linked
/// previews or placeholders without them. The note stays when the linked files are found.
pub const PLACED_COPIES_LEFT_OUT: &str = "copies of placed files saved in the file are left out: only links to those files are kept";

/// What the open result says of placed files the file's page has the pixels of: they show those.
pub const LINKED_PAGE_PICTURES: &str =
    "linked pictures show the copy in the file's PDF part until their files are found: relink them in the Links panel";

/// What the open result says of linked images the data keeps no pixels of (`XF`): they show a
/// placeholder.
pub const LINKED_PLACEHOLDERS: &str =
    "linked pictures with no preview in the file show a placeholder until their files are found: relink them in the Links panel";

/// Operators that change nothing the reader keeps.
pub(super) const IGNORED: &[&str] = &[
    "Ae",
    "AE",
    "As",
    "Xd",
    "Xr",
    "Xh",
    "XH",
    "Bc",
    "XP",
    "Np",
    // Flatness (`i`): how finely curves print.
    "i",
    // Path resolution (`Ar`, §12): how finely curves print.
    "Ar",
    "Xs",
    // The samples of the pen that `XD` notes on the object before them (`Reader::pen_samples`).
    "Xt",
    "Xi",
    "XI",
    "LB2",
    "Lc",
    "Xv",
    "XV",
    "Xq",
    "XQ",
    "Xg",
    "Xn",
    "Bn",
    "gsave",
    "grestore",
    "showpage",
    "annotatepage",
];

/// Sections skipped whole, by their markers without the `AI<version>_` prefix: begin → end.
/// Patterns, symbols and the symbol list are read before this list is looked at; their markers
/// stay here for sections of the same kind nested in them to be skipped.
pub(super) const SKIPPED: &[(&str, &str)] = &[
    ("BeginPattern", "EndPattern"),
    ("BeginBrushPattern", "EndBrushPattern"),
    ("BeginSVGFilter", "EndSVGFilter"),
    ("BeginSymbol", "EndSymbol"),
    ("BeginPluginObject", "EndPluginObject"),
    ("BeginArtStyles", "EndArtStyles"),
    ("BeginArtStyleList", "EndArtStyleList"),
    ("BeginSymbolList", "EndSymbolList"),
    ("BeginTextDocument", "EndTextDocument"),
    ("BeginEncoding", "EndEncoding"),
    // The printer's crop marks, drawn after the layers (`userdict /AI3_noCropMarks known not {
    // … } if`); the crop area they mark is `%AI3_Cropmarks`.
    ("BeginCrops", "EndCrops"),
];

/// The note for versioned content whose `%AI17_End_Versioned_Content` is missing: every
/// alternative after the first is read too, so some art may come in twice.
pub const VERSIONED_UNENDED: &str = "versioned content that doesn't end was read whole: some art may come in twice";

/// The note for a style list (`%AI9_BeginArtStyleList`) that lists something but yields no graphic
/// style: the art styles it names are missing or can't be read, so the default graphic styles stay.
pub const STYLES_UNREAD: &str = "the graphic styles its style list names couldn't be read: the default graphic styles stay in their place";

/// The note for type whose art style isn't taken as its appearance when its drawn look is copies of
/// the type, which the import doesn't keep: the type comes in with its characters' own paint alone.
pub(crate) const TYPE_STYLE_UNREAD: &str = "type whose appearance couldn't be kept came in with only its characters' own fill and stroke: its other fills, strokes and effects were left out";

/// The note for an object with no drawn look in the file whose style isn't read whole: it comes in without
/// the effects that aren't read, or without the style where more of it isn't.
pub(crate) const APPEARANCE_LEFT_OUT: &str =
    "effects, fills or strokes that VectorCraft can't read and the file has no drawing of were left out of their objects";

/// The note when an object has no [`StyleRoom`] for its style. It keeps its drawn look if it has one.
/// Otherwise it keeps what it was written with and takes the style's transparency where the style applies.
pub(crate) const STYLES_PAST_LIMIT: &str =
    "objects whose graphic styles have more fills, strokes and effects together than VectorCraft reads came in without their live appearance";

/// The note for definitions of symbols, patterns and brush art left out because the file has more of them
/// ([`MAX_SYMBOLS`], [`MAX_PATTERNS`], [`crate::import::ai::brush::MAX_BRUSH_ART`]) or more objects
/// ([`NodeRoom`]) than are read.
pub(crate) const DEFINITIONS_LEFT_OUT: &str = "symbols, patterns and brush art past VectorCraft's limits were left out";

/// The note for an instance of a dynamic symbol with a change of its own that isn't read
/// ([`super::dynamic`]).
pub(crate) const INSTANCE_CHANGES_LEFT_OUT: &str = "changes to instances of dynamic symbols that VectorCraft can't read were left out";

/// The note for a `/ForeignObject` (non-native art, the content of a placed PDF, which the editor
/// shows but doesn't edit) whose PDF can't be read.
pub const NON_NATIVE_ART_UNREAD: &str = "non-native art (a placed PDF's content) that VectorCraft can't read is left out";

/// The name of the group a `/ForeignObject`'s art comes in as.
pub const NON_NATIVE_ART: &str = "Non-native art";

/// The note for a file with a graph (`%_Gs` … `%_GS`) whose data and settings can't be kept: its
/// drawn art comes in as plain art.
pub const GRAPH_PLAIN: &str = "graphs come in as plain art, without their data or settings";

/// The note for an editable graph that keeps its drawn paint where a pattern customization cannot be read.
pub const GRAPH_PATTERN_UNREAD: &str = "graphs stay editable, but some pattern customizations could not be read";

/// The note for a graph that starts inside another or doesn't end before its layer does: the art
/// read so far is kept, and what follows the layer is read as usual.
pub const GRAPH_UNENDED: &str = "a graph's records don't end where they should: its art was read as it is";

/// A graph's records (the version 7 specification's chapter 17 and appendix A): two-letter
/// operators starting with `G`, read with their operands.
pub(super) const GRAPH_OPS: &[&str] = &[
    "G1", "G+", "Ga", "GA", "Gb", "Gc", "GC", "Gd", "GD", "Ge", "Gf", "Gg", "Gi", "Gj", "Gl", "Gm", "Go", "Gp", "Gr", "Gs", "GS", "Gt", "GT", "Gv",
    "Gw", "GX", "Gx", "Gy", "Gz",
];
