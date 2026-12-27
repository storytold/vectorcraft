//! Dragging an edited symbol's 9-slice guides.

use craft_geom::Point;
use vectorcraft_engine::{Session, ViewInfo};
use vectorcraft_tools::{PointerEvent, PointerKind};

/// A press on the edited symbol's 9-slice guide at `from` dragged to `to`, run as the canvas's
/// selection widgets run it; the caller ends it with `finish` or `cancel`.
pub fn guide_drag(s: &mut Session, v: ViewInfo, from: Point, to: Point) -> vectorcraft_tools::nineslice::GuideDrag {
    let press = PointerEvent::new(PointerKind::Down, from.x, from.y);
    let mut d = s.with_tool_context(v, |cx| vectorcraft_tools::nineslice::GuideDrag::hit(cx, &press)).expect("a guide at the press");
    let acts = s.with_tool_context(v, |cx| d.drag(cx, to));
    s.apply_actions(acts).unwrap();
    d
}
