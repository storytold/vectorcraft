//! Where text dropped on type goes: the type a click of the Type tool there edits, and the place
//! between its characters where that click puts the caret.

use craft_geom::Point;
use vectorcraft_doc::NodeId;
use vectorcraft_doc::hit::drawn_transform;

use super::{FrameLayouts, TypeTool};
use crate::ToolContext;

/// A place between the characters of a type object.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypePlace {
    /// The type object: in threaded text, the frame under the point.
    pub id: NodeId,
    /// The byte offset of the place in the object's plain text.
    pub byte: usize,
    /// The ends of the caret there in document points, where the canvas draws the type; `None` when
    /// its perspective does not show them.
    pub caret: Option<(Point, Point)>,
}

/// Finds the [`TypePlace`]s a drag passes over. It keeps the layout of the type under the last point,
/// so moving over long text lays it out once.
#[derive(Default)]
pub struct TypePlaces(FrameLayouts);

impl TypePlaces {
    /// The place at document point `p` in the type a click of the Type tool there edits. `None` over
    /// other art and empty canvas; locked and hidden type and type outside the isolated group are
    /// passed over, as the click passes over them.
    pub fn at(&mut self, cx: &ToolContext, p: Point) -> Option<TypePlace> {
        let mut was = std::mem::take(&mut self.0);
        let (id, t) = TypeTool::type_under(cx, p)?;
        let local = TypeTool::layout_point(cx, id, t, p)?;
        let layout = TypeTool::frame_layout(&mut self.0, &mut was, vectorcraft_text::layout_inputs(), id, t);
        let byte = vectorcraft_text::hit_byte_of(t, &layout, local);
        let (top, bottom) = vectorcraft_text::caret_position(&layout, byte);
        let (projection, drawn) = (TypeTool::point_type_projection(cx, id, t), drawn_transform(cx.doc, id));
        let page = |q| TypeTool::page_point(t, projection, q).map(|q| drawn * q);
        Some(TypePlace { id, byte, caret: page(top).zip(page(bottom)) })
    }
}
