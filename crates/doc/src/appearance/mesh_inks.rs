//! The inks that a piece of a gradient mesh mixes, kept for separations of art baked from the mesh.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use vectorcraft_color::{Color, Paint};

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

/// Whether one of `corners` has a tint above 0 of a swatch that `linked` accepts.
fn has_link(corners: &[MeshCorner], linked: impl Fn(&str) -> bool) -> bool {
    corners.iter().any(|(_, swatch, tint)| *tint > 0.0 && swatch.as_deref().is_some_and(&linked))
}

/// Whether the swatch of a name has a plate of its own.
type HasPlate = Rc<dyn Fn(&str) -> bool>;

thread_local! {
    static HAS_PLATE: RefCell<Option<HasPlate>> = const { RefCell::new(None) };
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
