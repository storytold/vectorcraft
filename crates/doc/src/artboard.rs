use super::{Arc, Deserialize, LayerColor, Node, NodeId, Rect, Serialize, SymbolBoxes, skip};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Artboard {
    pub id: u32,
    pub name: String,
    /// Artboard rectangle in document points.
    pub rect: Rect,
    /// Locked (the Artboards panel's lock column): the Artboard tool and the artboard commands
    /// don't move, resize or delete it, Rearrange leaves it where it is, and the art on it can't be
    /// selected or edited ([`Document::on_locked_artboard`]), except new art while it stays
    /// selected ([`Document::new_art`]).
    #[serde(default, skip_serializing_if = "skip::is_default")]
    pub locked: bool,
    /// Show Center Mark (Artboard Options): the canvas draws a mark at the artboard's center.
    /// Exports and print leave it out. Always written, as before it could be set.
    #[serde(default)]
    pub show_center_mark: bool,
    /// Show Cross Hairs (Artboard Options): the canvas draws a line from the middle of each side
    /// through the center. Exports and print leave them out. Always written, as before it could
    /// be set.
    #[serde(default)]
    pub show_cross_hairs: bool,
    /// Show Video Safe Areas (Artboard Options): the canvas draws the artboard's action-safe and
    /// title-safe areas ([`Artboard::video_safe_areas`]). Exports and print leave them out. Written
    /// only when on, so a document that never shows them saves as before.
    #[serde(default, skip_serializing_if = "skip::is_default")]
    pub show_video_safe_areas: bool,
    /// Video Ruler Pixel Aspect Ratio (Artboard Options): the width of one video pixel over its
    /// height, which View › Rulers › Show Video Rulers counts the artboard in: a pixel is this many
    /// points wide and one point tall. 1 (square pixels) unless set, and written only when it isn't
    /// 1; always within [`VIDEO_PIXEL_ASPECT_RANGE`]: the commands refuse others, and a file's is
    /// brought into it as it opens.
    #[serde(default = "square_pixels", deserialize_with = "pixel_aspect_within_range", skip_serializing_if = "is_square_pixels")]
    pub video_ruler_pixel_aspect_ratio: f64,
    /// Background color (Properties › Artboards › Fill, Artboard Options). The canvas draws the
    /// artboard's paper in it, multiplied with the Simulate Colored Paper color while that is on;
    /// without one the paper is white, or the Simulate Colored Paper color. Exports and print draw
    /// it behind the art ([`super::Document::with_artboard_fills`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<vectorcraft_color::Color>,
    /// Guide label (Artboard Options): the color the canvas draws the artboard's own ruler guides
    /// in (a guide whose [`super::Guide::artboard`] is this artboard's id), a [`LayerColor`] preset
    /// or a custom RGB. None (No label) draws them in the guide color preference, as canvas guides
    /// are. Only the canvas uses it: the paper, exports and print don't. Written only when set; a
    /// file's preset outside [`super::LAYER_COLORS`] reads as no label.
    #[serde(default, deserialize_with = "label_within_palette", skip_serializing_if = "Option::is_none")]
    pub guide_label: Option<LayerColor>,
}

impl Artboard {
    /// The sRGB paper the canvas displays, with this artboard's color multiplied into the base paper.
    pub fn canvas_paper_rgb(&self, paper: [u8; 3]) -> [u8; 3] {
        let Some(color) = self.color else { return paper };
        let [r, g, b, _] = color.to_rgba8(1.0);
        let [pr, pg, pb] = paper;
        let multiply = |a: u8, b: u8| ((u16::from(a) * u16::from(b) + 127) / 255) as u8;
        [multiply(r, pr), multiply(g, pg), multiply(b, pb)]
    }
}

/// A file's guide label: a preset index outside [`super::LAYER_COLORS`] reads as no label.
fn label_within_palette<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<LayerColor>, D::Error> {
    Ok(Option::<LayerColor>::deserialize(d)?.filter(|c| !matches!(c, LayerColor::Preset(i) if usize::from(*i) >= super::LAYER_COLORS.len())))
}

/// The Video Ruler Pixel Aspect Ratios an artboard takes (Artboard Options): from a pixel ten times
/// as tall as it is wide to one ten times as wide as it is tall, which holds the anamorphic and
/// standard-definition ratios video uses (0.9, 1.2, 1.33, 2) with room to spare.
pub const VIDEO_PIXEL_ASPECT_RANGE: std::ops::RangeInclusive<f64> = 0.1..=10.0;

/// How far in from each edge of an artboard the video safe areas lie, as a share of its width
/// (left and right) and of its height (top and bottom): the action-safe area 3.5% and the
/// title-safe (graphics-safe) area 5%, as EBU R 95 sets them for 16:9 television
/// (https://tech.ebu.ch/docs/r/r095.pdf, note 5).
pub const VIDEO_SAFE_INSETS: [f64; 2] = [0.035, 0.05];

fn square_pixels() -> f64 {
    1.0
}

fn is_square_pixels(v: &f64) -> bool {
    *v == 1.0
}

/// A file's Video Ruler Pixel Aspect Ratio, brought into [`VIDEO_PIXEL_ASPECT_RANGE`]: one that
/// isn't a number (NaN, infinite) reads as square pixels.
fn pixel_aspect_within_range<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    let v = f64::deserialize(d)?;
    let (lo, hi) = (*VIDEO_PIXEL_ASPECT_RANGE.start(), *VIDEO_PIXEL_ASPECT_RANGE.end());
    Ok(if v.is_finite() { v.clamp(lo, hi) } else { 1.0 })
}

impl Artboard {
    /// The action-safe and the title-safe area of the artboard, in that order, each inset from its
    /// edges by the share of [`VIDEO_SAFE_INSETS`] (Show Video Safe Areas).
    pub fn video_safe_areas(&self) -> [Rect; 2] {
        let r = self.rect;
        VIDEO_SAFE_INSETS.map(|k| r.inflate(-k * r.width(), -k * r.height()))
    }
}

impl super::Document {
    /// The usual rectangle for a new artboard, to the right of the last one.
    /// Without artboards, the placement uses a US Letter artboard at the origin as its reference.
    pub fn default_new_artboard_rect(&self) -> Rect {
        let reference = self.artboards.last().map(|artboard| artboard.rect).unwrap_or(Rect::new(0., 0., 612., 792.));
        let x = reference.x1 + ARTBOARD_GAP;
        Rect::new(x, reference.y0, x + reference.width(), reference.y1)
    }

    /// A copy for output with the background colors ([`Artboard::color`]) of the artboards at
    /// `indices` drawn behind all the art: each a rectangle of its artboard filled with its color
    /// (in the color's own model), on a layer of their own (Artboard Fill) below the
    /// others. `None` when none of them has a color.
    pub fn with_artboard_fills(&self, indices: impl IntoIterator<Item = usize>) -> Option<Self> {
        let fills: Vec<(Rect, vectorcraft_color::Color)> = indices
            .into_iter()
            .filter_map(|i| {
                let a = self.artboards.get(i)?;
                Some((a.rect, a.color?))
            })
            .collect();
        if fills.is_empty() {
            return None;
        }
        let mut d = self.clone();
        let mut layer = Node::layer(d.alloc_id(), "Artboard Fill", super::LayerColor::Preset(0));
        let paths: Vec<Arc<Node>> = fills
            .into_iter()
            .map(|(r, c)| {
                let look = super::Appearance::basic(vectorcraft_color::Paint::solid(c), vectorcraft_color::Paint::None, 0.0);
                Arc::new(Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), look))
            })
            .collect();
        *layer.children_mut()? = paths;
        d.layers.insert(0, Arc::new(layer));
        Some(d)
    }

    /// Where an artboard the size of artboard `i` goes on `side` of it, [`ARTBOARD_GAP`] away,
    /// when there is room for it there: every side within [`Document::coord_limit`] of the origin
    /// and no other artboard overlapping it (touching edges don't overlap). `None` when there is no
    /// such artboard or no room.
    pub fn room_beside_artboard(&self, i: usize, side: ArtboardSide) -> Option<Rect> {
        let src = self.artboards.get(i)?.rect;
        let r = src + side.offset(src);
        let limit = self.coord_limit();
        let in_canvas = [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite() && v.abs() <= limit)
            && (!self.artboard_fits_drawing_area(src) || self.artboard_fits_drawing_area(r));
        let clear = self.artboards.iter().all(|a| !(r.x0 < a.rect.x1 && a.rect.x0 < r.x1 && r.y0 < a.rect.y1 && a.rect.y0 < r.y1));
        (in_canvas && clear).then_some(r)
    }
}

/// The space between an artboard and one added or duplicated beside it (VectorCraft's own value,
/// the space New Artboard and Duplicate Artboards leave right of the last artboard).
pub const ARTBOARD_GAP: f64 = 20.0;

/// A side of an artboard, where an artboard added or duplicated beside it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArtboardSide {
    Left,
    Right,
    Top,
    Bottom,
}

impl ArtboardSide {
    pub const ALL: [Self; 4] = [Self::Top, Self::Right, Self::Bottom, Self::Left];

    /// The side a command's `side` param names: "left", "right", "top" or "bottom".
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Top => "top",
            Self::Bottom => "bottom",
        }
    }

    /// How far a copy of `r` moves to sit on this side of it, [`ARTBOARD_GAP`] away (y down).
    pub fn offset(self, r: Rect) -> craft_geom::Vec2 {
        let (w, h) = (r.width() + ARTBOARD_GAP, r.height() + ARTBOARD_GAP);
        match self {
            Self::Left => craft_geom::Vec2::new(-w, 0.0),
            Self::Right => craft_geom::Vec2::new(w, 0.0),
            Self::Top => craft_geom::Vec2::new(0.0, -h),
            Self::Bottom => craft_geom::Vec2::new(0.0, h),
        }
    }
}

#[cfg(any(test, feature = "locked-artboard-count"))]
thread_local! {
    /// How many objects [`LockedArtboards`] has measured on this thread.
    static LOCKED_ARTBOARD_MEASURES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many objects [`LockedArtboards`] has measured on this thread, for other crates'
/// tests that count how often art is measured to find what a locked artboard holds (the
/// `locked-artboard-count` feature, dev-dependencies only).
#[cfg(any(test, feature = "locked-artboard-count"))]
#[doc(hidden)]
pub fn locked_artboard_measures() -> usize {
    LOCKED_ARTBOARD_MEASURES.with(std::cell::Cell::get)
}

/// A document's locked artboards ([`Document::locked_artboards`]).
pub struct LockedArtboards<'a> {
    pub(crate) rects: Vec<Rect>,
    pub(crate) symbols: SymbolBoxes<'a>,
    /// The new art, which isn't on them ([`Document::new_art`]).
    pub(crate) new_art: Arc<std::collections::HashSet<NodeId>>,
    /// The objects of pattern editing mode's layer ([`Document::pattern_edit`]), which are on no
    /// artboard.
    pub(crate) pattern_art: std::collections::HashSet<NodeId>,
    /// What [`LockedArtboards::overlaps`] found for each object it measured: the members of a
    /// group are each answered with one measurement of the group.
    pub(crate) held: std::cell::RefCell<std::collections::HashMap<NodeId, bool>>,
}

impl LockedArtboards<'_> {
    /// Use the new-art exemptions of the selection a command will run on.
    pub fn with_new_art(mut self, selection: &crate::Selection) -> Self {
        self.new_art.clone_from(&selection.new_art);
        self
    }

    /// No artboard is locked.
    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }
    /// Is `n`, an object of a layer or sublayer, on a locked artboard: shown, not a guide, and its
    /// visual bounds (with its strokes, a symbol instance by its art) overlapping the artboard? An
    /// object counts for every artboard it overlaps, as Fit to Artwork Bounds counts it. A layer or
    /// sublayer is on none, nor is the art of pattern editing mode ([`Document::pattern_edit`]) or
    /// new art while it stays selected ([`Document::new_art`]).
    pub fn holds(&self, n: &Node) -> bool {
        !self.new_art.contains(&n.id) && self.overlaps(n)
    }
    /// [`LockedArtboards::holds`] for new art too: is `n` on a locked artboard, whether or not it
    /// is new art?
    pub fn overlaps(&self, n: &Node) -> bool {
        n.visible && self.covers(n)
    }
    /// [`LockedArtboards::overlaps`] whether `n` is shown or hidden: a hidden object is measured as
    /// it is when shown.
    fn covers(&self, n: &Node) -> bool {
        if self.rects.is_empty() || n.is_layer() || n.is_guide() || self.pattern_art.contains(&n.id) {
            return false;
        }
        if let Some(held) = self.held.borrow().get(&n.id) {
            return *held;
        }
        #[cfg(any(test, feature = "locked-artboard-count"))]
        LOCKED_ARTBOARD_MEASURES.with(|c| c.set(c.get() + 1));
        let held =
            n.visual_bounds_with(&self.symbols).is_some_and(|b| self.rects.iter().any(|r| b.x0 < r.x1 && b.x1 > r.x0 && b.y0 < r.y1 && b.y1 > r.y0));
        self.held.borrow_mut().insert(n.id, held);
        held
    }
    /// Is node `id` on a locked artboard: is the object of a layer or sublayer that holds it (`id`
    /// itself when it is one, a group counting as one object) on one ([`LockedArtboards::holds`])?
    pub fn holds_id(&self, id: NodeId) -> bool {
        !self.rects.is_empty() && self.symbols.document().layer_object(id).is_some_and(|n| self.holds(n))
    }
    /// The first `most` objects on a locked artboard among `rows` and, at any depth, in the layers
    /// and sublayers among them, as [`LockedArtboards::holds_id`] finds them. Hidden objects count
    /// too, where they are when shown.
    pub fn held_in(&self, rows: &[NodeId], most: usize) -> Vec<NodeId> {
        let on = |n: &Node| !self.new_art.contains(&n.id) && self.covers(n);
        let mut held = vec![];
        if self.is_empty() {
            return held;
        }
        for id in rows {
            let Some(row) = self.symbols.document().node(*id) else { continue };
            let mut left = vec![row];
            while let Some(n) = left.pop() {
                if held.len() >= most {
                    return held;
                }
                if n.is_layer() {
                    left.extend(n.children().into_iter().flatten().rev().map(|c| &**c));
                    continue;
                }
                // A row inside a group is on the artboards its group is on.
                let object = if n.id == *id { self.symbols.document().layer_object(*id) } else { Some(n) };
                if object.is_some_and(on) {
                    held.push(n.id);
                }
            }
        }
        held
    }
}

/// [`Document::retired_artboard_id`]: not document content, so two documents are equal whatever it
/// holds. A clone shares the value with the document it was cloned from.
#[derive(Clone, Debug, Default)]
pub struct RetiredArtboardId(pub(crate) Arc<std::sync::atomic::AtomicU32>);

impl RetiredArtboardId {
    pub fn get(&self) -> u32 {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
    /// Raise the value to `id` when `id` is higher.
    pub fn raise(&self, id: u32) {
        self.0.fetch_max(id, std::sync::atomic::Ordering::Relaxed);
    }
    /// The same value, which this one no longer shares, for a copy that is a document of its own.
    pub fn detached(&self) -> Self {
        Self(Arc::new(std::sync::atomic::AtomicU32::new(self.get())))
    }
    /// Whether raising one of the two raises the other.
    pub fn is_shared_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl PartialEq for RetiredArtboardId {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
