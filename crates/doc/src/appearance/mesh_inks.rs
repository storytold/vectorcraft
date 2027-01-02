//! The inks that a piece of a gradient mesh mixes, kept for separations of art baked from the mesh.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use vectorcraft_color::{Color, Paint};

use super::{AppearanceItem, FillLayer, PaintSources};
use crate::live::{GradientMesh, MeshPoint};
use crate::{Document, Node, NodeId, NodeKind, symbol_overrides};

/// The color of a corner of a mesh patch, the swatch it is linked to, and its tint.
pub type MeshCorner = (Color, Option<String>, f32);

/// The inks of a mesh piece whose patch mixes a linked color with another one: the colors of the
/// patch's corners, and how much of each the piece shows. A solid paint has one swatch link, so the
/// paint of such a piece has none.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshInks {
    /// The color of the piece, as the mesh gave it.
    shown: Color,
    corners: Arc<[MeshCorner; 4]>,
    weights: [f32; 4],
}

impl MeshInks {
    /// The inks of a piece painted `paint`, taken at (u, v) of a patch with `corners`: its top left,
    /// top right, bottom left and bottom right points. `None` when `paint` has a swatch link, which
    /// holds the one ink of the piece.
    pub(crate) fn new(paint: &Paint, corners: &Arc<[MeshCorner; 4]>, (u, v): (f64, f64)) -> Option<Self> {
        let Paint::Solid { color, swatch: None, .. } = paint else { return None };
        let weights = [(1.0 - u) * (1.0 - v), u * (1.0 - v), (1.0 - u) * v, u * v].map(|w| w as f32);
        Some(Self { shown: *color, corners: Arc::clone(corners), weights })
    }

    /// The corners and how much of each a piece painted `paint` shows (0..1, 1 in all). `None` when
    /// `paint` is not the color that the mesh gave the piece, as after an effect that shades it.
    pub fn of(&self, paint: &Paint) -> Option<(&Arc<[MeshCorner; 4]>, [f32; 4])> {
        matches!(paint, Paint::Solid { color, swatch: None, .. } if *color == self.shown).then_some((&self.corners, self.weights))
    }

    /// Whether a corner that prints above a tint of 0 is linked to a swatch that `linked` accepts.
    pub fn links(&self, linked: impl Fn(&str) -> bool) -> bool {
        has_link(&self.corners[..], linked)
    }

    /// The colors of the corners that print above a tint of 0, with the swatches they are linked to,
    /// as [`crate::NodeExtras::mesh_ink_sources`] holds them.
    pub fn sources(&self) -> PaintSources {
        Some(Arc::new(self.corners.iter().map(|(color, swatch, tint)| (*color, swatch.clone().filter(|_| *tint > 0.0))).collect()))
    }
}

/// A gradient mesh that is cut into flat pieces, and the colors of the pieces that show.
#[derive(Debug)]
pub struct CutMesh {
    pub mesh: GradientMesh,
    colors: OnceLock<Vec<SourceInk>>,
}

/// A color and the swatch it is linked to.
type SourceInk = (Color, Option<String>);

impl CutMesh {
    /// The colors that the pieces above 0% opacity have, each at least once.
    pub fn colors(&self) -> &[SourceInk] {
        self.colors.get().map_or(&[], Vec::as_slice)
    }
}

/// The mesh that a piece is cut from, which stays with the piece inside other generated art.
#[derive(Clone, Debug)]
pub struct MeshSource {
    /// The color of the piece, as the mesh gave it.
    shown: Color,
    cut: Arc<CutMesh>,
}

impl MeshSource {
    /// The mesh of a piece painted `paint`. `None` when `paint` is not the color that the mesh gave the
    /// piece, as after an effect that shades it.
    pub fn of(&self, paint: &Paint) -> Option<&Arc<CutMesh>> {
        matches!(paint, Paint::Solid { color, .. } if *color == self.shown).then_some(&self.cut)
    }
}

impl PartialEq for MeshSource {
    fn eq(&self, other: &Self) -> bool {
        self.shown == other.shown && (Arc::ptr_eq(&self.cut, &other.cut) || self.cut.mesh == other.cut.mesh)
    }
}

/// What the pieces of one mesh share during [`with_mesh_sources`].
pub(crate) struct Cutting {
    cut: Option<Arc<CutMesh>>,
    colors: Vec<SourceInk>,
}

impl Cutting {
    pub(crate) fn new(mesh: &GradientMesh) -> Self {
        let cut = KEEP_MESH_SOURCES.get().then(|| Arc::new(CutMesh { mesh: mesh.clone(), colors: OnceLock::new() }));
        Self { cut, colors: vec![] }
    }

    /// The source of a piece painted `paint` at `opacity`.
    pub(crate) fn piece(&mut self, paint: &Paint, opacity: f32) -> Option<Arc<MeshSource>> {
        let cut = self.cut.as_ref()?;
        let Paint::Solid { color, swatch, .. } = paint else { return None };
        if opacity > 0.0 && self.colors.last().is_none_or(|(last, link)| last != color || link != swatch) {
            self.colors.push((*color, swatch.clone()));
        }
        Some(Arc::new(MeshSource { shown: *color, cut: Arc::clone(cut) }))
    }

    /// Gives the mesh the colors of its pieces, once all are made.
    pub(crate) fn finish(self) {
        if let Some(cut) = self.cut {
            cut.colors.get_or_init(|| self.colors);
        }
    }
}

/// Recolor the art of `n` with `recolor`, which is also given the meshes that its pieces come from
/// ([`MeshSource`]): the pieces then name their mesh in its new colors.
pub fn recolor_with_mesh_sources(n: &mut Node, recolor: impl Fn(&mut Node)) {
    let mut kept = false;
    n.walk(&mut |c| kept |= c.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.mesh_source.is_some())));
    if !kept {
        return recolor(n);
    }
    visit_mesh_sources(n, &mut |fill, source| source.of(&fill.paint).is_some().then_some(source));
    recolor(n);
    // The meshes in their new colors, by the address of the old one, which is held so that no other gets it.
    let mut cuts: HashMap<usize, (Arc<CutMesh>, Cutting)> = HashMap::new();
    visit_mesh_sources(n, &mut |fill, source| {
        let (_, cutting) = cuts.entry(Arc::as_ptr(&source.cut).addr()).or_insert_with(|| {
            let mut art = Node::new(NodeId(0), NodeKind::Mesh(source.cut.mesh.clone()));
            recolor(&mut art);
            let cut = match art.kind {
                NodeKind::Mesh(mesh) => Some(Arc::new(CutMesh { mesh, colors: OnceLock::new() })),
                _ => None,
            };
            (Arc::clone(&source.cut), Cutting { cut, colors: vec![] })
        });
        cutting.piece(&fill.paint, fill.opacity)
    });
    cuts.into_values().for_each(|(_, cutting)| cutting.finish());
}

/// The source that a mesh piece with this fill gets in place of its own.
type ChangeSource<'a> = dyn FnMut(&FillLayer, Arc<MeshSource>) -> Option<Arc<MeshSource>> + 'a;

/// Give the source of each mesh piece in `n` to `change`, and keep the one it returns.
fn visit_mesh_sources(n: &mut Node, change: &mut ChangeSource<'_>) {
    for item in &mut n.appearance.items {
        if let AppearanceItem::Fill(fill) = item
            && let Some(source) = fill.mesh_source.take()
        {
            fill.mesh_source = change(fill, source);
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        visit_mesh_sources(Arc::make_mut(c), change);
    }
}

/// Whether one of `corners` has a tint above 0 of a swatch that `linked` accepts.
fn has_link(corners: &[MeshCorner], linked: impl Fn(&str) -> bool) -> bool {
    corners.iter().any(|(_, swatch, tint)| *tint > 0.0 && swatch.as_deref().is_some_and(&linked))
}

/// Whether the swatch of a name has a plate of its own.
type HasPlate = Rc<dyn Fn(&str) -> bool>;

thread_local! {
    static HAS_PLATE: RefCell<Option<HasPlate>> = const { RefCell::new(None) };
    static KEEP_MESH_SOURCES: Cell<bool> = const { Cell::new(false) };
}

/// Keep the source meshes of pieces made during `run` for PDF export.
/// Nested scopes and unwinding restore the caller's state.
pub fn with_mesh_sources<T>(run: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            KEEP_MESH_SOURCES.set(self.0);
        }
    }
    let _restore = Restore(KEEP_MESH_SOURCES.replace(true));
    run()
}

/// Keep the inks of the mesh pieces made during `run` ([`crate::FillLayer::mesh_inks`]), for a
/// separation of the art. `has_plate` tells whether links to the swatch of a name are kept: false
/// for one that prints as process inks. Nested scopes and unwinding restore the caller's.
pub fn with_mesh_inks<T>(has_plate: impl Fn(&str) -> bool + 'static, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<HasPlate>);
    impl Drop for Restore {
        fn drop(&mut self) {
            HAS_PLATE.replace(self.0.take());
        }
    }
    let _restore = Restore(HAS_PLATE.replace(Some(Rc::new(has_plate))));
    run()
}

/// What [`with_mesh_inks`] was given while it runs; `None` outside it.
pub(crate) fn kept_links() -> Option<HasPlate> {
    HAS_PLATE.with_borrow(Clone::clone)
}

/// `corners` to share among the pieces of their patch when one of them prints a swatch whose links
/// [`with_mesh_inks`] keeps.
pub(crate) fn kept_corners(corners: impl FnOnce() -> [MeshCorner; 4]) -> Option<Arc<[MeshCorner; 4]>> {
    let has_plate = kept_links()?;
    let corners = corners();
    has_link(&corners, |name| has_plate(name)).then(|| Arc::new(corners))
}

/// Note in `art`, which an effect made of `source` in colors of its own, the swatches that the
/// gradient meshes of `source` mix with other colors ([`crate::NodeExtras::mesh_ink_sources`]), so
/// that what writes or separates `art` can warn that it is without them. The first path of `art`
/// that paints takes the note, or `art` itself when it has none. `doc` has the symbols and patterns
/// that `source` shows. Does nothing outside [`with_mesh_inks`] and [`crate::symbol_overrides::with_source_inks`].
pub fn note_recolored_meshes(doc: Option<&Document>, source: &Node, art: &mut Node) {
    if !crate::symbol_overrides::tracks_source_inks() && kept_links().is_none() {
        return;
    }
    let sources = mesh_ink_notes(doc, source, true);
    if sources.is_some() && !note_in_first_path(art, &sources) {
        art.extras_mut().mesh_ink_sources = sources;
    }
}

/// The ink-loss notes in `source` and the art it draws, for a replacement that keeps separable inks.
pub fn existing_mesh_ink_losses(doc: &Document, source: &Node) -> PaintSources {
    mesh_ink_notes(Some(doc), source, false)
}

fn mesh_ink_notes(doc: Option<&Document>, source: &Node, include_kept: bool) -> PaintSources {
    let mut links = BTreeMap::new();
    let mut shown = ShownArt { waiting: vec![(source, Repaint::None)], followed: BTreeSet::new(), objects_left: MAX_COPIED_OBJECTS };
    while let Some((art, repaint)) = shown.waiting.pop() {
        let sampled = matches!(repaint, Repaint::Sampled);
        let repainted = if let Repaint::By(instance) = repaint { Some(symbol_overrides::instance_art(art, &instance)) } else { None };
        let mut open = vec![(repainted.as_ref().unwrap_or(art), Place { sampled, blended: false })];
        while let Some((n, place)) = open.pop() {
            for (color, name) in n.extras().mesh_ink_sources.iter().flat_map(|sources| sources.iter()) {
                if let Some(name) = name
                    && (include_kept || !keeps_mesh_ink(n, name))
                {
                    links.entry(name.clone()).or_insert(*color);
                }
            }
            if !place.sampled {
                mixed_links(n, &mut links, include_kept, place.blended);
            }
            let inside = place.inside(n);
            open.extend(drawn_members(n).map(|c| (c, inside)));
            if let Some(doc) = doc {
                shown.follow(doc, n, place);
            }
        }
    }
    (!links.is_empty()).then(|| Arc::new(links.into_iter().map(|(name, color)| (color, Some(name))).collect()))
}

/// What the objects around an object do to its paints.
#[derive(Clone, Copy)]
struct Place {
    /// It is in a Repeater whose copies take one sampled color in place of their paints.
    sampled: bool,
    /// It is a key of a blend, or a member of a group that is one, at any depth of groups. The steps of the
    /// blend can show its hidden fills and strokes and its strokes without weight.
    blended: bool,
}

impl Place {
    /// The place of the members of `n`, which is in this one. The steps of a blend copy a key such as a
    /// Repeat or an envelope whole, so what is hidden in it stays hidden.
    fn inside(self, n: &Node) -> Self {
        Self {
            sampled: self.sampled || matches!(&n.kind, NodeKind::Repeat(spec) if spec.samples_colors()),
            blended: matches!(n.kind, NodeKind::Blend { .. }) || (self.blended && matches!(n.kind, NodeKind::Group { .. })),
        }
    }
}

/// What changes the paints of the art of a symbol.
enum Repaint {
    None,
    /// One sampled color takes the place of them all.
    Sampled,
    /// This instance.
    By(Box<Node>),
}

/// The shown members of `n`, without the boundary of a Repeater, which draws nothing.
fn drawn_members(n: &Node) -> impl Iterator<Item = &Node> {
    let members = match &n.kind {
        NodeKind::Repeat(spec) => spec.repeated(),
        _ => n.children().map_or(&[][..], Vec::as_slice),
    };
    members.iter().filter(|c| c.visible).map(|c| &**c)
}

/// The maximum number of objects and mesh points [`mesh_ink_notes`] copies to repaint symbol art.
/// Instances past that limit use their symbol's paints.
const MAX_COPIED_OBJECTS: usize = 200_000;

/// The key of symbol art in one sampled color, which no [`repaint_key`] is equal to.
const SAMPLED_KEY: &str = "sampled";

/// The art of symbols and patterns that [`mesh_ink_notes`] still has to look at.
struct ShownArt<'a> {
    /// Each with what changes its paints.
    waiting: Vec<(&'a Node, Repaint)>,
    /// What has been added: true for a pattern, the name, and the [`repaint_key`] of the instance, or
    /// [`SAMPLED_KEY`].
    followed: BTreeSet<(bool, String, Option<String>)>,
    objects_left: usize,
}

impl<'a> ShownArt<'a> {
    /// Add the art of the symbols and the patterns that `n` itself shows, inline graphics included, once
    /// for each way that instances repaint it. A stain does not reach the art of an inline graphic. In a
    /// `place` with a sampled color, that color takes the place of the patterns of `n` and of the paints of
    /// its symbol's art.
    fn follow(&mut self, doc: &'a Document, n: &Node, place: Place) {
        if let NodeKind::Text(t) = &n.kind {
            for graphic in t.runs.iter().filter_map(|run| run.inline.as_ref()) {
                if self.followed.insert((false, graphic.symbol.clone(), None))
                    && let Some(symbol) = doc.symbol(&graphic.symbol)
                {
                    self.waiting.push((&*symbol.art, Repaint::None));
                }
            }
        }
        for name in drawn_patterns(n, place.blended).filter(|_| !place.sampled) {
            if self.followed.insert((true, name.to_owned(), None)) {
                let art = doc.pattern(name).into_iter().flat_map(|p| &p.art).filter(|n| n.visible);
                self.waiting.extend(art.map(|n| (&**n, Repaint::None)));
            }
        }
        let NodeKind::SymbolInstance { symbol: name, .. } = &n.kind else { return };
        if place.sampled {
            if self.followed.insert((false, name.clone(), Some(SAMPLED_KEY.to_owned())))
                && let Some(symbol) = doc.symbol(name)
            {
                self.waiting.push((&*symbol.art, Repaint::Sampled));
            }
            return;
        }
        let key = repaint_key(n);
        let repaints = key.is_some();
        if !self.followed.insert((false, name.clone(), key)) {
            return;
        }
        let Some(symbol) = doc.symbol(name) else { return };
        if !repaints {
            self.waiting.push((&*symbol.art, Repaint::None));
        } else if self.takes_copy(&symbol.art) {
            self.waiting.push((&*symbol.art, Repaint::By(Box::new(n.clone()))));
        } else if self.followed.insert((false, name.clone(), None)) {
            self.waiting.push((&*symbol.art, Repaint::None));
        }
    }

    /// Whether a copy of `art` fits in what is left of [`MAX_COPIED_OBJECTS`], which it then uses.
    /// After one that does not fit, no other one does, and no more art is counted.
    fn takes_copy(&mut self, art: &Node) -> bool {
        if self.objects_left == 0 {
            return false;
        }
        let mut cost = art.count_with_masks();
        art.walk(&mut |n| {
            if let NodeKind::Mesh(mesh) = &n.kind {
                cost = cost.saturating_add(mesh.points.len());
            }
        });
        let left = self.objects_left.checked_sub(cost);
        self.objects_left = left.unwrap_or(0);
        left.is_some()
    }
}

/// The patterns that `n` itself draws with. Hidden fills and strokes and strokes without weight draw nothing,
/// but those of a `blended` object count, because the steps of its blend can show them.
fn drawn_patterns(n: &Node, blended: bool) -> impl Iterator<Item = &str> {
    let (runs, type_path) = match &n.kind {
        NodeKind::Text(t) => (t.runs.as_slice(), t.type_path_paint.as_deref().map_or(&[][..], |a| a.items.as_slice())),
        _ => (&[][..], &[][..]),
    };
    let draws = move |item: &&AppearanceItem| blended || item.visible() && !matches!(item, AppearanceItem::Stroke(s) if s.width <= 0.0);
    let rows = n.appearance.items.iter().chain(type_path).filter(draws).map(AppearanceItem::paint);
    let characters = runs.iter().flat_map(move |r| [Some(&r.style.fill), (blended || r.style.has_stroke()).then_some(&r.style.stroke)]).flatten();
    let extras = [&n.extras().colorize, &n.extras().repeater_color].into_iter().filter_map(|paint| paint.as_deref());
    rows.chain(characters).chain(extras).filter_map(crate::depth::pattern_used).map(|(_, name)| name)
}

/// What symbol instance `n` changes in the paints of its symbol's art, as far as it decides which
/// swatches the art stays linked to: whether its fill stains the art and covers it, with the swatch of
/// that fill and whether it has a tint of it, whether a Repeater color replaces the paints and is a solid one, which mesh points take,
/// and its changes to objects of the art. `None` for nothing.
fn repaint_key(n: &Node) -> Option<String> {
    let extras = n.extras();
    let covers = symbol_overrides::stain(n).map(|(_, amount)| {
        let swatch = match n.appearance.fill_paint() {
            Paint::Solid { swatch: Some(swatch), tint, .. } => Some((swatch, tint > 0.0)),
            _ => None,
        };
        (amount >= 1.0, swatch)
    });
    let sampled = extras.repeater_color.as_deref().map(|paint| paint.color().is_some());
    let repaints = covers.is_some() || sampled.is_some() || !extras.symbol_overrides.is_empty();
    repaints.then(|| format!("{:?}", (covers, sampled, &extras.symbol_overrides)))
}

fn keeps_mesh_ink(n: &Node, name: &str) -> bool {
    n.appearance.items.iter().any(|item| {
        let AppearanceItem::Fill(fill) = item else { return false };
        fill.visible && fill.mesh_inks.as_ref().is_some_and(|inks| inks.of(&fill.paint).is_some() && inks.links(|linked| linked == name))
    })
}

/// Add to `links` the swatches, each with a color linked to it, that `n` itself, a gradient mesh or a
/// piece cut from one, mixes with other colors. Hidden fills add none, except those of a `blended` object,
/// because the steps of its blend can show them. With `include_kept` false, add only the inks that mesh
/// fills lost.
fn mixed_links(n: &Node, links: &mut BTreeMap<String, Color>, include_kept: bool, blended: bool) {
    for item in &n.appearance.items {
        let AppearanceItem::Fill(fill) = item else { continue };
        let Some(inks) = &fill.mesh_inks else { continue };
        if !(fill.visible || blended) || (!include_kept && inks.of(&fill.paint).is_some()) {
            continue;
        }
        for (color, name, tint) in inks.corners.iter() {
            if let Some(name) = name.as_ref().filter(|_| *tint > 0.0) {
                links.entry(name.clone()).or_insert(*color);
            }
        }
    }
    if include_kept && let NodeKind::Mesh(mesh) = &n.kind {
        fn link(p: &MeshPoint) -> Option<&str> {
            p.swatch.as_deref().filter(|_| p.tint > 0.0)
        }
        let first = mesh.points.first().and_then(link);
        if mesh.points.iter().any(|p| link(p) != first) {
            for p in &mesh.points {
                if let Some(name) = link(p) {
                    links.entry(name.to_owned()).or_insert(p.color);
                }
            }
        }
    }
}

/// Give `sources` to the first path of `n` that paints a fill. Whether there is one. What writes the plates of
/// In-RIP Separations reads the note of a path with its fills, so one that only has strokes, as in a wireframe,
/// does not take it.
fn note_in_first_path(n: &mut Node, sources: &PaintSources) -> bool {
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        let paints = n.appearance.items.iter().any(|item| item.is_fill() && item.visible() && !item.paint().is_none());
        if paints {
            n.extras_mut().mesh_ink_sources = sources.clone();
        }
        return paints;
    }
    n.children_mut().into_iter().flatten().any(|child| note_in_first_path(Arc::make_mut(child), sources))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_mesh_losses_include_only_visible_recolored_fills() {
        let fill = |name: &str, recolored: bool, visible: bool| {
            let corners = Arc::new([
                (Color::BLACK, Some(name.to_owned()), 1.0),
                (Color::WHITE, None, 1.0),
                (Color::WHITE, None, 1.0),
                (Color::WHITE, None, 1.0),
            ]);
            let mut fill = FillLayer::new(Paint::solid(Color::rgb(0.5, 0.5, 0.5)));
            fill.mesh_inks = MeshInks::new(&fill.paint, &corners, (0.5, 0.5)).map(Arc::new);
            if recolored {
                fill.paint = Paint::solid(Color::BLACK);
            }
            fill.visible = visible;
            AppearanceItem::Fill(fill)
        };
        let mut art = Node::group(NodeId(1), vec![]);
        art.appearance.items = vec![fill("Lost", true, true), fill("Kept", false, true), fill("Hidden", true, false)];

        for (include_kept, noted) in [(false, vec!["Lost"]), (true, vec!["Kept", "Lost"])] {
            let notes = mesh_ink_notes(None, &art, include_kept).unwrap();
            let names: Vec<_> = notes.iter().filter_map(|(_, name)| name.as_deref()).collect();
            assert_eq!(names, noted, "with kept inks: {include_kept}");
        }

        let art = Arc::new(art);
        let boundary = Arc::new(Node::group(NodeId(2), vec![]));
        let repeat = Node::new(NodeId(3), NodeKind::Repeat(crate::RepeatSpec::repeater(vec![art.clone()], boundary)));
        for (what, key, noted) in [
            ("a key", (*art).clone(), vec!["Hidden", "Lost"]),
            ("a member of a group", Node::group(NodeId(4), vec![art.clone()]), vec!["Hidden", "Lost"]),
            ("the source of a Repeater", repeat, vec!["Lost"]),
        ] {
            let blend = Node::new(NodeId(5), NodeKind::Blend { children: vec![Arc::new(key)], spec: Default::default() });
            let notes = mesh_ink_notes(None, &blend, false).unwrap();
            let names: Vec<_> = notes.iter().filter_map(|(_, name)| name.as_deref()).collect();
            assert_eq!(names, noted, "{what} in a blend");
        }
    }

    /// Only what draws counts: not the pattern of a hidden fill or of a stroke without weight, not the
    /// boundary of a Repeater, and not the colors of sources whose copies take a sampled color.
    #[test]
    fn art_that_does_not_draw_leaves_its_mesh_inks_out() {
        use craft_geom::{Affine, Rect, shapes};

        use crate::live::{GradientMesh, MeshAppearance};
        use crate::repeater::BackdropMode;
        use crate::{Appearance, PatternDef, RepeatKind, RepeatSpec, Symbol};

        let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut mesh = GradientMesh::for_path(&square, 1, 1, Color::WHITE, MeshAppearance::Flat, 0.0).unwrap();
        mesh.points[0].set_paint(&Paint::Solid { color: Color::rgb(1.0, 0.5, 0.0), swatch: Some("Gold".into()), tint: 1.0 });
        let mesh = Arc::new(Node::new(NodeId(2), NodeKind::Mesh(mesh)));
        let mut d = Document::new(20.0, 20.0);
        d.symbols.push(Symbol { name: "Mark".into(), art: mesh.clone(), dynamic: false });
        d.patterns.push(PatternDef::new("Tile", vec![mesh.clone()]));

        let plain = Arc::new(Node::path(NodeId(3), square.clone(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        let instance = Arc::new(Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY }));
        let tiles = || Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
        let filled = |visible: bool| {
            let mut n = Node::path(NodeId(5), square.clone(), Appearance::basic(tiles(), Paint::None, 0.0));
            n.appearance.fill_mut().unwrap().visible = visible;
            n
        };
        let stroked = |width: f64| Node::path(NodeId(6), square.clone(), Appearance::basic(Paint::None, tiles(), width));
        let repeated = |source: &Arc<Node>, boundary: &Arc<Node>, sampled: bool| {
            let mut spec = RepeatSpec::repeater(vec![source.clone()], boundary.clone());
            if let RepeatKind::Repeater(grid) = &mut spec.kind
                && sampled
            {
                grid.backdrop.colorizer = BackdropMode::BackdropContent;
            }
            Node::new(NodeId(7), NodeKind::Repeat(spec))
        };
        let blend = |key: Node| Node::new(NodeId(8), NodeKind::Blend { children: vec![Arc::new(key), plain.clone()], spec: Default::default() });
        for (what, source, noted) in [
            ("a pattern fill", filled(true), true),
            ("a hidden pattern fill", filled(false), false),
            ("a pattern stroke", stroked(1.0), true),
            ("a pattern stroke without weight", stroked(0.0), false),
            ("a pattern stroke without weight, whose blend has steps with more", blend(stroked(0.0)), true),
            ("a hidden pattern fill in a Repeater that is a key of a blend", blend(repeated(&Arc::new(filled(false)), &plain, false)), false),
            ("a hidden pattern fill in a blend in a Repeater", repeated(&Arc::new(blend(filled(false))), &plain, false), true),
            ("the source of a Repeater", repeated(&mesh, &plain, false), true),
            ("the boundary of a Repeater", repeated(&plain, &mesh, false), false),
            ("a source whose copies take a sampled color", repeated(&mesh, &plain, true), false),
            ("an instance whose copies take a sampled color", repeated(&instance, &plain, true), false),
            ("a pattern whose copies take a sampled color", repeated(&Arc::new(filled(true)), &plain, true), false),
            ("an instance in a Repeater", repeated(&instance, &plain, false), true),
        ] {
            let notes = mesh_ink_notes(Some(&d), &source, true);
            let names: Vec<_> = notes.iter().flat_map(|notes| notes.iter()).filter_map(|(_, name)| name.as_deref()).collect();
            assert_eq!(names, if noted { vec!["Gold"] } else { vec![] }, "{what}");
        }

        let mut shown = ShownArt { waiting: vec![], followed: BTreeSet::new(), objects_left: 1 };
        shown.follow(&d, &instance, Place { sampled: true, blended: false });
        assert_eq!((shown.waiting.len(), shown.objects_left), (1, 1), "symbol art in a sampled color is not copied");
    }

    /// Art in strokes only, as that of a wireframe, keeps the note itself. A fill among its paths takes it.
    #[test]
    fn a_note_goes_to_a_path_with_a_fill() {
        let path = |id, fill, stroke| Arc::new(Node::path(NodeId(id), Default::default(), crate::Appearance::basic(fill, stroke, 1.0)));
        let black = || Paint::solid(Color::BLACK);
        let (line, face) = (path(2, Paint::None, black()), path(3, black(), Paint::None));
        let sources: PaintSources = Some(Arc::new(vec![(Color::BLACK, Some("Gold".into()))]));
        for (members, noted) in [(vec![line.clone()], None), (vec![line, face], Some(1))] {
            let mut art = Node::group(NodeId(1), members);
            assert_eq!(note_in_first_path(&mut art, &sources), noted.is_some());
            let notes: Vec<_> = art.children().unwrap().iter().map(|c| c.extras().mesh_ink_sources.is_some()).collect();
            assert_eq!(notes.iter().position(|noted| *noted), noted);
        }
    }

    /// A stain in a tint of the swatch of a mesh gives a corner without that swatch a tint of it, and one in
    /// a zero tint does not. The mesh then has the swatch at every corner or not, in any order of the instances.
    #[test]
    fn stains_in_different_tints_of_a_swatch_are_different_repaints() {
        use craft_geom::{Affine, Rect, shapes};

        use crate::live::{GradientMesh, MeshAppearance};
        use crate::{Appearance, Symbol};

        let gold = |tint: f32| Paint::Solid { color: Color::rgb(1.0, 0.5, 0.0), swatch: Some("Gold".into()), tint };
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut mesh = GradientMesh::for_path(&square, 1, 1, Color::WHITE, MeshAppearance::Flat, 0.0).unwrap();
        mesh.points.iter_mut().enumerate().for_each(|(i, p)| p.set_paint(&gold(if i == 0 { 0.0 } else { 1.0 })));
        let mut d = Document::new(20.0, 20.0);
        d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(Node::new(NodeId(2), NodeKind::Mesh(mesh))), dynamic: false });
        let stained = |tint: f32| {
            let mut n = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
            n.appearance = Appearance::basic(gold(tint), Paint::None, 0.0).into();
            n.appearance.fill_mut().unwrap().opacity = 0.5;
            Arc::new(n)
        };
        let noted = |tints: &[f32]| mesh_ink_notes(Some(&d), &Node::group(NodeId(3), tints.iter().map(|t| stained(*t)).collect()), true).is_some();
        assert_eq!([noted(&[0.0]), noted(&[1.0])], [true, false], "one zero tint corner is left or none");
        assert_eq!([noted(&[0.0, 1.0]), noted(&[1.0, 0.0])], [true, true]);
    }

    /// The meshes of a symbol count with the paints that each instance gives them. A stain does not
    /// reach the art of an instance inside the symbol that has no fill of its own.
    #[test]
    fn instances_that_repaint_a_mesh_leave_its_inks_out() {
        use craft_geom::{Affine, Rect, shapes};

        use crate::live::{GradientMesh, MeshAppearance};
        use crate::{CharStyle, InlineArt, Symbol, SymbolOverride, TextObject, TextRun};

        let black = || Paint::solid(Color::BLACK);
        let mut mesh =
            GradientMesh::for_path(&shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), 1, 1, Color::WHITE, MeshAppearance::Flat, 0.0).unwrap();
        mesh.points[0].set_paint(&Paint::Solid { color: Color::rgb(1.0, 0.5, 0.0), swatch: Some("Gold".into()), tint: 1.0 });
        let instance = |symbol: &str| Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let stained = |symbol: &str, amount: f32| {
            let mut n = instance(symbol);
            let mut fill = FillLayer::new(black());
            fill.opacity = amount;
            n.appearance.items = vec![AppearanceItem::Fill(fill)];
            n
        };
        let mut tinted = instance("Mark");
        tinted.extras_mut().symbol_overrides = vec![SymbolOverride { fill: Some(black()), tint: Some(0.5), ..Default::default() }];
        let sampled = |paint: Paint| {
            let mut n = instance("Mark");
            n.extras_mut().repeater_color = Some(Box::new(paint));
            n
        };
        let samples = Node::group(NodeId(4), vec![Arc::new(sampled(Paint::None)), Arc::new(sampled(black()))]);

        let mut d = Document::new(20.0, 20.0);
        for (name, art) in
            [("Mark", Node::new(NodeId(2), NodeKind::Mesh(mesh))), ("Holder", instance("Mark")), ("Stained holder", stained("Mark", 1.0))]
        {
            d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: true });
        }
        let pair = Node::group(NodeId(3), vec![Arc::new(stained("Mark", 1.0)), Arc::new(instance("Mark"))]);
        let mut gold = stained("Mark", 0.5);
        gold.appearance.set_fill(Paint::Solid { color: Color::rgb(1.0, 0.8, 0.5), swatch: Some("Gold".into()), tint: 0.5 });
        gold.appearance.fill_mut().unwrap().opacity = 0.5;
        let half_stains = Node::group(NodeId(5), vec![Arc::new(gold), Arc::new(stained("Mark", 0.5))]);
        let type_with = |symbol: &str| {
            let mut t = TextObject::point(craft_geom::Point::new(0.0, 10.0), "A", CharStyle::default());
            t.runs.push(TextRun::inline(InlineArt::new(symbol), CharStyle::default()));
            Node::new(NodeId(6), NodeKind::Text(Box::new(t)))
        };
        for (what, source, noted) in [
            ("an instance", instance("Mark"), true),
            ("an inline graphic", type_with("Mark"), true),
            ("an inline graphic whose symbol holds a stained instance", type_with("Stained holder"), false),
            ("a half stain in the swatch of the mesh beside one in black", half_stains, true),
            ("a stain at 0%", stained("Mark", 0.0), true),
            ("a half stain", stained("Mark", 0.5), false),
            ("a full stain", stained("Mark", 1.0), false),
            ("a tint of the mesh", tinted, false),
            ("a sampled color", sampled(black()), false),
            ("a sampled color and a sample without one", samples, true),
            ("a stained and an unstained instance", pair, true),
            ("a stain around an unstained instance", stained("Holder", 1.0), true),
            ("an instance around a stained one", instance("Stained holder"), false),
        ] {
            let notes = mesh_ink_notes(Some(&d), &source, true);
            let names: Vec<_> = notes.iter().flat_map(|notes| notes.iter()).filter_map(|(_, name)| name.as_deref()).collect();
            assert_eq!(names, if noted { vec!["Gold"] } else { vec![] }, "{what}");
        }
    }
}
