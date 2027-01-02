//! Whether an object shows art that no 3D effect builds faces from: an image or a missing symbol, at any
//! depth, in the art of its symbols and placed documents too.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::{Arc, Weak};

use super::{Affine, Node, NodeKind, Rect};
use crate::depth::MAX_DRAWN_DEPTH;
use crate::placed_document::ReadDocument;
use crate::symbol_variants::VariantLookup;
use crate::{AppearanceItem, Document, PlacedDocument, RepeatSpec, Symbol, SymbolNineSlice};

/// The most objects looked at for one object, the art of its symbols and placed documents counted at
/// each place. The 3D effects refuse art that takes more steps than this.
const MAX_OBJECTS: usize = 1 << 18;

/// What [`Node::shows_image_in`] found.
#[derive(Clone, Debug)]
pub(crate) struct ShownImage {
    /// Does the object show art that no 3D effect builds faces from?
    pub shows: bool,
    /// The art of symbols and placed documents that the answer depends on. It stays the same while the
    /// object and all of that art stay the same ([`Looked::is_current`]).
    pub looked: Vec<Looked>,
}

/// Art outside an object that a document has for it. The weak pointers keep other art from getting
/// the address of art that was dropped.
#[derive(Clone, Debug)]
pub(crate) enum Looked {
    /// The art and the 9-slice guides of the symbol called `name`.
    Symbol { name: String, art: Option<Weak<Node>>, guides: Option<SymbolNineSlice> },
    /// Symbols that a Template Repeater draws instances of without names of their own, each with the name that
    /// matches the instance to an area ([`crate::repeater_template::template_name_in`]).
    Sources(Vec<(String, String)>),
    /// What a placed document shows.
    File(Box<(PlacedDocument, FileArt)>),
}

/// What a placed document shows: the read of its file and the art that the document has in place of
/// that, or the crossed box of Outline mode.
#[derive(Clone, Debug)]
pub(crate) struct FileArt {
    read: Option<Weak<ReadDocument>>,
    baked: Option<Weak<Node>>,
    crossed: bool,
}

/// Do `a` and `b` point to the same thing, or both to none?
fn same<T>(a: Option<&Weak<T>>, b: Option<&Weak<T>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.ptr_eq(b),
        (None, None) => true,
        _ => false,
    }
}

impl FileArt {
    fn of(doc: &Document, p: &PlacedDocument) -> Self {
        if crate::placed_document::crossed() {
            return Self { read: None, baked: None, crossed: true };
        }
        let read = p.art_read(Some(doc)).0;
        Self { read: read.as_ref().map(Arc::downgrade), baked: doc.baked_placed_art(&p.key).map(Arc::downgrade), crossed: false }
    }
}

impl Looked {
    fn symbol(doc: &Document, name: &str) -> Self {
        let art = doc.symbol(name).map(|def| Arc::downgrade(&def.art));
        Self::Symbol { name: name.to_owned(), art, guides: doc.symbol_nine_slice(name) }
    }

    /// Does `doc` still have this art? `variants` looks up the symbols of `doc`.
    pub(crate) fn is_current(&self, doc: &Document, variants: &VariantLookup) -> bool {
        match self {
            Self::Symbol { name, art, guides } => {
                let now = doc.symbol(name).map(|def| Arc::downgrade(&def.art));
                same(art.as_ref(), now.as_ref()) && *guides == doc.symbol_nine_slice(name)
            }
            Self::Sources(names) => names.iter().all(|(symbol, base)| variants.base_symbol(doc, symbol) == base),
            Self::File(file) => {
                let (p, was) = &**file;
                let now = FileArt::of(doc, p);
                was.crossed == now.crossed && same(was.read.as_ref(), now.read.as_ref()) && same(was.baked.as_ref(), now.baked.as_ref())
            }
        }
    }
}

/// The place of the art that is looked at.
#[derive(Clone, Copy)]
struct Place<'a> {
    /// The document that the object is in.
    host: &'a Document,
    /// The document that has the symbols of the art.
    symbols: &'a Document,
    /// The placed document whose file the art is in, where the art has the names of that file.
    file: Option<&'a PlacedDocument>,
    /// From the art to the object.
    xf: Affine,
}

#[derive(Default)]
struct Search {
    objects: usize,
    looked: Vec<Looked>,
    /// The names of the symbols in `looked`.
    symbols: HashSet<String>,
    /// The symbols named in [`Looked::Sources`].
    sources: HashSet<String>,
    /// The keys and paths of the placed documents in `looked`.
    files: HashSet<(String, String)>,
}

impl Node {
    /// Is this object an image that shows, or does it hold one at any depth? A clipping path around an
    /// image is compared by its box, so an image beside the path but inside its box counts. The art of
    /// symbols and placed documents counts as `doc` shows it, so a file that shows its saved preview is
    /// an image. Art past the limits, more objects than a 3D effect takes
    /// ([`Node::passes_solid_members`]) and a missing symbol count as one, inside a clipping path or not:
    /// the 3D effects refuse them too. A missing symbol also counts in a group whose Pathfinder effect an
    /// envelope with Distort Appearance runs first, and in such a compound shape, although that operation
    /// leaves the instance out. A file that is not read yet is left out, because an export can ask before
    /// it reads the files. Without `doc` all symbols and placed documents are left out.
    pub(crate) fn shows_image_in(&self, doc: Option<&Document>) -> ShownImage {
        let mut search = Search::default();
        let place = doc.map(|d| Place { host: d, symbols: d, file: None, xf: Affine::IDENTITY });
        let mut shows = search.shows(self, place, None, 0);
        if !shows {
            if let Some(place) = place {
                search.look_at_counted(self, place);
            }
            shows = self.passes_solid_members(doc);
        }
        ShownImage { shows, looked: search.looked }
    }
}

/// Is `n` a compound shape with paint of its own, which a 3D effect builds from the area of its members?
/// The members of one without paint count as those of a group.
pub(super) fn builds_area(n: &Node) -> bool {
    n.is_compound_shape() && n.appearance.items.iter().any(paints)
}

/// Does `i` paint: is it visible, with a paint, and a stroke of a weight above 0?
pub(super) fn paints(i: &AppearanceItem) -> bool {
    i.visible() && !i.paint().is_none() && !matches!(i, AppearanceItem::Stroke(s) if s.width <= 0.0)
}

pub(super) fn has_visible_effects(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible)
}

/// Is `n` an envelope around a Repeat, or does it hold one?
fn bends_repeat(n: &Node) -> bool {
    let bends = matches!(n.kind, NodeKind::Envelope { .. }) && crate::pattern::holds_repeat(n);
    bends || n.children().into_iter().flatten().any(|c| bends_repeat(c))
}

/// Can a Repeat in `n`, which holds no symbol instances, lay its copies out again at `place`, past the box of
/// `n`? One does when a copy in `n` or `place` turns, flips or stretches it.
fn lays_out_again(n: &Node, place: Option<Place<'_>>) -> bool {
    crate::pattern::holds_repeat(n)
        && (crate::pattern::turns_repeats(n, false) || place.is_some_and(|place| place.symbols.symbol_boxes().lays_out_repeats_again(n, place.xf)))
}

/// The box that `n`, which [`lays_out_again`] is true of, draws in at `place`, measured as it is placed. `None`
/// without `place`, and for an envelope around a Repeat, which can draw it past its own shape.
fn laid_out_box(n: &Node, place: Option<Place<'_>>) -> Option<Rect> {
    let place = place.filter(|_| !bends_repeat(n))?;
    let mut placed = n.clone();
    placed.transform(place.xf, true);
    placed.reach_bounds_with(&place.symbols.symbol_boxes())
}

/// Can a Repeat that the live object `n` draws at `place` lay its copies out again into `clip`, past the box
/// of `n` ([`lays_out_again`])? It counts wherever `clip` is when those copies have no known box
/// ([`laid_out_box`]). `n` holds no symbol instances, and `clip` has an area.
fn lays_out_copies_into(n: &Node, place: Option<Place<'_>>, clip: Rect) -> bool {
    lays_out_again(n, place) && laid_out_box(n, place).is_none_or(|b| b.intersect(clip).area() > 0.0)
}

/// Does `clip`, the box that the clipping paths around an object show together, show nothing?
fn is_empty(clip: Rect) -> bool {
    clip.area() <= 0.0
}

/// Can the region that `n` clips to, as a clipping path or as a part of one, differ from its own box? That of
/// type, of a symbol instance and of an object with visible effects, its own or of a fill or stroke, can.
fn has_unmeasured_region(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. })
        || has_visible_effects(n)
        || n.appearance.items.iter().any(|i| i.effects().iter().any(|e| e.visible))
}

/// Does `n` hold a visible image or placed document under a clipping path that is or holds an object with an
/// unmeasured region ([`has_unmeasured_region`])? The box of `n` can then leave out where that image shows.
/// `unmeasured` tells whether `n` itself is under such a path.
fn holds_unmeasured_image(n: &Node, unmeasured: bool) -> bool {
    use std::ops::ControlFlow::{Break, Continue};
    if matches!(n.kind, NodeKind::Image(_) | NodeKind::PlacedDocument(_)) {
        return unmeasured;
    }
    let mut look = |c: &Node| if has_unmeasured_region(c) { Break(()) } else { Continue(()) };
    let unmeasured = unmeasured || n.clipping_path().is_some_and(|path| path.try_walk(&mut look).is_break());
    let path = n.clipping_path_index();
    n.children().into_iter().flatten().enumerate().any(|(i, c)| c.visible && path != Some(i) && holds_unmeasured_image(c, unmeasured))
}

/// Is `n` an envelope that maps from a box with a side inside its content
/// ([`crate::live::EnvelopeOptions::bounds_shift`]), and so draws content past its surface?
fn draws_past_surface(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Envelope { options, .. } if options.bounds_shift.iter().any(|shift| *shift < 0.0))
}

/// The box of `n` at its stored place with the steps of a blend and what an envelope draws past its surface.
/// Without `place`, the box of an envelope is that of its surface.
fn drawn_reach(n: &Node, place: Option<Place<'_>>) -> Option<Rect> {
    place.map_or_else(|| n.reach_bounds(), |place| n.reach_bounds_with(&place.symbols.symbol_boxes()))
}

/// Can a live object that `n` is or holds draw past the box of `n` and past its [`drawn_reach`]? In another
/// live object or in a clip group, an envelope that [`draws_past_surface`] can, and so can a blend that moves
/// its steps along a spine ([`crate::blend::moves_keys`]) or whose steps outgrow its keys, as those between
/// images that are turned differently do ([`crate::blend::steps_outgrow_keys`]). Without `place`, each such
/// envelope can. Hidden members count only in a clipping path. `inside` tells whether `n` itself is in a live
/// object or a clip group, and `in_path` whether it is a clipping path or in one.
fn draws_past_its_box(n: &Node, place: Option<Place<'_>>, inside: bool, in_path: bool) -> bool {
    let past = match &n.kind {
        NodeKind::Envelope { .. } => (inside || place.is_none()) && draws_past_surface(n),
        NodeKind::Blend { children, spec } => inside && (crate::blend::moves_keys(spec) || crate::blend::steps_outgrow_keys(children)),
        _ => false,
    };
    let path = n.clipping_path_index();
    let live = matches!(n.kind, NodeKind::Repeat(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. });
    let inside = inside || live || path.is_some();
    past || n.children().into_iter().flatten().enumerate().any(|(i, c)| {
        let in_path = in_path || path == Some(i);
        (c.visible || in_path) && draws_past_its_box(c, place, inside, in_path)
    })
}

/// The box that the clipping path of `n` shows at `place`. `None` without a clipping path, for one of type,
/// with a symbol instance or with effects, whose region is not its own box, for one with a live object that
/// draws past all its boxes ([`draws_past_its_box`]), and once `objects` passes [`MAX_OBJECTS`]. The box of a
/// path with a blend or an envelope takes in what they draw past their own boxes ([`drawn_reach`]), and that of
/// a path with a Repeat that is laid out again takes in those copies, or is `None` where they have no known box
/// ([`laid_out_box`]). Each object of the path adds to `objects` twice: for this look and for its box.
fn clip_box(n: &Node, place: Option<Place<'_>>, objects: &mut usize) -> Option<Rect> {
    use std::ops::ControlFlow::{Break, Continue};
    let path = n.clipping_path()?;
    let mut reaches_past = false;
    let mut look = |n: &Node| {
        *objects += 2;
        reaches_past |= matches!(n.kind, NodeKind::Blend { .. }) || draws_past_surface(n);
        if *objects > MAX_OBJECTS || has_unmeasured_region(n) { Break(()) } else { Continue(()) }
    };
    if path.try_walk(&mut look).is_break() || draws_past_its_box(path, place, false, true) {
        return None;
    }
    if lays_out_again(path, place) {
        return laid_out_box(path, place);
    }
    let xf = place.map_or(Affine::IDENTITY, |place| place.xf);
    let reach = if reaches_past { drawn_reach(path, place) } else { None };
    // An empty clipping path shows nothing.
    Some(craft_geom::union_opt(path.geometric_bounds(), reach).map_or(Rect::ZERO, |b| xf.transform_rect_bbox(b)))
}

impl Search {
    /// Does `n` show an image? `shown` is the box that the clipping paths around `n` show together, in
    /// the coordinates of the object. `None` for `place` leaves out symbols and placed documents.
    fn shows(&mut self, n: &Node, place: Option<Place<'_>>, shown: Option<Rect>, depth: usize) -> bool {
        self.objects += 1;
        if self.objects > MAX_OBJECTS || depth > MAX_DRAWN_DEPTH {
            return true;
        }
        // Perspective can move the art into a clip that shows something. The 3D effects refuse an image in an
        // object with effects wherever the clip is.
        let shown = shown.filter(|clip| !has_visible_effects(n) && (is_empty(*clip) || n.projection().is_none()));
        let xf = place.map_or(Affine::IDENTITY, |place| place.xf);
        // A live object draws its art elsewhere than the art is stored. Where all that it draws lies past
        // the clip, none of its images show. The place of symbol instances in it is not measured here, and
        // neither is the region of a clipping path of type or with effects, nor what a live object in another
        // one draws past its box.
        let shown = match (shown, &n.kind) {
            (Some(clip), _) if is_empty(clip) => shown,
            (Some(clip), NodeKind::Repeat(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. }) => {
                let past = |b: Rect| xf.transform_rect_bbox(b).intersect(clip).area() <= 0.0;
                // The steps of a blend can lie past its keys and its spine, and content past an envelope's surface.
                let reaches_past = matches!(n.kind, NodeKind::Blend { .. }) || draws_past_surface(n);
                let drawn = || if reaches_past { drawn_reach(n, place) } else { n.geometric_bounds() };
                let unmeasured = || holds_unmeasured_image(n, false) || draws_past_its_box(n, place, false, false);
                let measured = || !crate::inline::holds_instances(n) && !unmeasured();
                (measured() && drawn().is_some_and(past) && !lays_out_copies_into(n, place, clip)).then_some(Rect::ZERO)
            }
            (shown, _) => shown,
        };
        match &n.kind {
            NodeKind::Image(_) => {
                let inside = |clip: Rect| n.geometric_bounds().is_none_or(|b| xf.transform_rect_bbox(b).intersect(clip).area() > 0.0);
                n.appearance.items.iter().any(|i| i.visible()) || shown.is_none_or(inside)
            }
            NodeKind::SymbolInstance { symbol, xf } => place.is_some_and(|place| self.symbol_shows(n, (symbol.as_str(), *xf), place, shown, depth)),
            NodeKind::PlacedDocument(p) => place.is_some_and(|place| self.file_shows(p, place, shown, depth)),
            _ if builds_area(n) => place.is_some_and(|place| self.misses_symbol(n, place, depth)),
            _ => self.members_show(n, place, shown, depth),
        }
    }

    /// The symbol `name` of the art at `place`.
    fn symbol<'a>(&mut self, name: &str, place: Place<'a>) -> Option<&'a Symbol> {
        // The symbols of a file stay the same as long as its read does.
        if std::ptr::eq(place.symbols, place.host) && !self.symbols.contains(name) {
            self.symbols.insert(name.to_owned());
            self.looked.push(Looked::symbol(place.host, name));
        }
        place.symbols.symbol(name)
    }

    /// The members of `n` that it draws: of a Repeat the art that it repeats, without the boundary of a Repeater,
    /// which only clips the copies. Which sources a Template draws depends on the names of their symbols, those
    /// it leaves out included.
    fn shown_members<'a>(&mut self, n: &'a Node, place: Option<Place<'_>>) -> Cow<'a, [Arc<Node>]> {
        let NodeKind::Repeat(repeat) = &n.kind else { return Cow::Borrowed(n.editing_children()) };
        if let Some(place) = place {
            self.look_at_sources(repeat, place);
        }
        repeat.drawn_art(place.map(|place| place.symbols))
    }

    /// Adds the names of the symbols that decide which sources `repeat` draws, when it is a Template, to
    /// `looked`.
    fn look_at_sources(&mut self, repeat: &RepeatSpec, place: Place<'_>) {
        if !repeat.template_layout() || !std::ptr::eq(place.symbols, place.host) {
            return;
        }
        let mut names = vec![];
        let variants = VariantLookup::default();
        for source in repeat.repeated() {
            if let NodeKind::SymbolInstance { symbol, .. } = &source.kind
                && source.name.as_deref().is_none_or(str::is_empty)
                && self.sources.insert(symbol.clone())
            {
                names.push((symbol.clone(), variants.base_symbol(place.host, symbol).to_owned()));
            }
        }
        if !names.is_empty() {
            self.looked.push(Looked::Sources(names));
        }
    }

    /// Adds the symbols that decide how many copies the Repeats in `n` make ([`RepeatSpec::instances`]) to
    /// `looked`: those in what each Repeat holds, in the enabled opacity masks in it too, and in the art of
    /// those symbols. [`Self::shows`] leaves the masks and the hidden objects out.
    fn look_at_counted<'a>(&mut self, n: &'a Node, place: Place<'a>) {
        let mut seen: HashSet<&'a str> = HashSet::new();
        // Each object, and whether it is in a Repeat.
        let mut left: Vec<(&'a Node, bool)> = vec![(n, false)];
        while let Some((n, repeated)) = left.pop() {
            match &n.kind {
                NodeKind::SymbolInstance { symbol, .. } if repeated && seen.insert(symbol.as_str()) => {
                    left.extend(self.symbol(symbol, place).map(|def| (&*def.art, true)));
                }
                NodeKind::Repeat(repeat) => self.look_at_sources(repeat, place),
                _ => {}
            }
            if repeated && let Some(mask) = n.extras().mask.as_deref().filter(|mask| !mask.disabled) {
                left.push((&*mask.art, true));
            }
            let repeated = repeated || matches!(n.kind, NodeKind::Repeat(_));
            left.extend(n.children().into_iter().flatten().map(|c| (&**c, repeated)));
        }
    }

    /// Is the symbol of a visible instance in `n` missing? `n` is a compound shape at `place` that
    /// [`builds_area`] is true of, or part of one. With a missing symbol no area is built from it. The
    /// images in it add nothing to that area.
    fn misses_symbol(&mut self, n: &Node, place: Place<'_>, depth: usize) -> bool {
        self.objects += 1;
        if self.objects > MAX_OBJECTS || depth > MAX_DRAWN_DEPTH {
            return true;
        }
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => self.symbol(symbol, place).is_none(),
            _ => self
                .shown_members(n, Some(place))
                .iter()
                .any(|c| if c.visible { self.misses_symbol(c, place, depth + 1) } else { self.passes_limit() }),
        }
    }

    /// Counts an object that shows nothing, and is true once the search has looked at [`MAX_OBJECTS`].
    fn passes_limit(&mut self) -> bool {
        self.objects += 1;
        self.objects > MAX_OBJECTS
    }

    /// [`Self::shows`] of `n`, the instance with matrix `xf` of the symbol `name`, at `place`. Its own paints
    /// decide which compound shapes in the art are built from their area ([`builds_area`]). The copy that
    /// has them counts toward the limit.
    fn symbol_shows(&mut self, n: &Node, (name, xf): (&str, Affine), place: Place<'_>, shown: Option<Rect>, depth: usize) -> bool {
        let Some(def) = self.symbol(name, place) else { return true };
        // 9-slice guides place the parts of the art apart, where a clip that shows something can show them.
        let shown = shown.filter(|clip| is_empty(*clip) || place.symbols.symbol_nine_slice(name).is_none());
        let own = if crate::symbol_overrides::repaints(n) {
            self.objects = self.objects.saturating_add(def.art.count());
            if self.objects > MAX_OBJECTS {
                return true;
            }
            Some(crate::symbol_overrides::instance_art(&def.art, n))
        } else {
            None
        };
        // An instance draws the root of the art even when that is hidden.
        self.shows(own.as_ref().unwrap_or(&*def.art), Some(Place { xf: place.xf * xf, ..place }), shown, depth + 1)
    }

    /// [`Self::shows`] of the art of `p`, a placed document at `place`.
    fn file_shows(&mut self, p: &PlacedDocument, place: Place<'_>, shown: Option<Rect>, depth: usize) -> bool {
        let nested = place.file.map(|outer| p.within(outer, Some(place.host)));
        let p = nested.as_ref().unwrap_or(p);
        if self.files.insert((p.key.clone(), p.link.path.clone())) {
            self.looked.push(Looked::File(Box::new((p.clone(), FileArt::of(place.host, p)))));
        }
        // Outline mode shows a crossed box in place of the art.
        if crate::placed_document::crossed() {
            return false;
        }
        let Some(read) = p.art_read(Some(place.host)).0 else { return false };
        if read.is_preview() {
            return true;
        }
        let Some(art_xf) = p.art_xf(read.frame) else { return false };
        let xf = place.xf * art_xf;
        // Art given in place of the file's has the names of the host's resources.
        match place.host.baked_placed_art(&p.key).or_else(|| read.replaced_art()) {
            Some(art) => art.visible && self.shows(art, Some(Place { symbols: place.host, file: None, xf, ..place }), shown, depth + 1),
            None => {
                let art = read.shown_art();
                art.visible && self.shows(art, Some(Place { symbols: &read.doc, file: Some(p), xf, ..place }), shown, depth + 1)
            }
        }
    }

    /// Does a visible member of `n` show an image? Its clipping path does not, but the objects in it count
    /// toward the limit.
    fn members_show(&mut self, n: &Node, place: Option<Place<'_>>, shown: Option<Rect>, depth: usize) -> bool {
        let index = n.clipping_path_index();
        let shown = clip_box(n, place, &mut self.objects).map(|inner| shown.map_or(inner, |outer| inner.intersect(outer))).or(shown);
        if self.objects > MAX_OBJECTS {
            return true;
        }
        self.shown_members(n, place)
            .iter()
            .enumerate()
            .any(|(i, c)| if c.visible && !c.is_guide() && index != Some(i) { self.shows(c, place, shown, depth + 1) } else { self.passes_limit() })
    }
}
