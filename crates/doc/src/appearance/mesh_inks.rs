//! The inks that a piece of a gradient mesh mixes, kept for separations of art baked from the mesh.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use vectorcraft_color::{Color, Paint};

use super::{AppearanceItem, FillLayer};
use crate::live::GradientMesh;
use crate::node::{Node, NodeId, NodeKind};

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
