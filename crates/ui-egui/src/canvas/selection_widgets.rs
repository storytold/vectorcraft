//! The Selection tool's on-canvas widgets as one canvas control: the symbol 9-slice guides, the Shaper mode widget,
//! the live mirror axis, the Image Trace split divider, the grid and radial repeat handles and the Repeater's spacing
//! and shift handles; and, with the selection and Smart Connector tools, the handles of selected smart connectors.
//!
//! Each widget is a set of parts in the canvas's press arena, so a press on one stays with the control and one
//! elsewhere reaches the tool. Bounding-box handles and shown center points keep their own drags: widget parts
//! exclude those discs from new presses. Repeater parts remain registered when a preview moves them into a disc,
//! and a press with Cmd, Ctrl or Alt held belongs to the tool's own gestures. The control paints, declares and
//! reports presses; [`show`] runs the modules' drag values with the presses and sends their actions to the session,
//! where one `Begin`..`Commit` is one undo step.
//!
//! PLAN: `mod selection_widgets;` in `canvas.rs` is canvas-w10's. The `craft::ui::{contract, canvas, primitives,
//! style}` and `craft::behavior` paths are assumed to be the framework crates' public paths for the items used.

use craft::behavior::{
    CanvasView, Cursor, Granularity, HitLevel, HitPriority, HitShape, Metrics, PartKey, PointerButton, PressPhase, PressState, Sense,
};
use craft::ui::canvas::CanvasSpace;
use craft::ui::contract::{Common, Component, Cx, Focus as _, MeasureCx, Outcome, PaintUi, PartsCx, Pointer as _, Props as _, Role, Show as _};
use craft::ui::primitives::{PaintShape, StrokeWidth};
use craft::ui::runtime::keys::Intent;
use craft::ui::style::{ComponentStyle, DataColor, StyleColor, StyleCx};
use craft_geom::{Point, Vec2 as DocVec};
use egui::{Color32, CornerRadius, Pos2, Rect, Response, Vec2};
use vectorcraft_tools::{Action, Mods, PointerEvent, PointerKind, ToolContext};
use vectorcraft_tools::{connector_edit, mirror, repeat_grid, repeat_radial, repeater, select, shaperwidget, trace_split};

use super::BodyKind;
use crate::VectorcraftApp;
use crate::cursors::tool_cursor;

#[cfg(test)]
mod tests;

/// Which widgets the app's state shows, before the document says which exist.
#[derive(Clone, Copy, Debug)]
pub(super) struct Show {
    /// The 9-slice guides: with any tool while a symbol is edited.
    pub nine: bool,
    /// The Selection tool with selection edges shown: the repeat widgets.
    pub selecting: bool,
    /// The Shaper mode widget: the Shaper and Selection tools.
    pub shaper: bool,
    /// The trace divider: `selecting`, and not in outline view.
    pub trace: bool,
}

/// One widget of the control; its parts share a [`PartKey`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Widget {
    Nine,
    Shaper,
    Mirror,
    Grid,
    Radial,
    Repeater,
    Trace,
    Connector,
}

impl Widget {
    const fn key(self) -> PartKey {
        match self {
            Widget::Nine => PartKey::new("nine_slice"),
            Widget::Shaper => PartKey::new("shaper"),
            Widget::Mirror => PartKey::new("mirror"),
            Widget::Grid => PartKey::new("grid_repeat"),
            Widget::Radial => PartKey::new("radial_repeat"),
            Widget::Repeater => PartKey::new("repeater"),
            Widget::Trace => PartKey::new("trace_split"),
            Widget::Connector => PartKey::new("smart_connector"),
        }
    }

    /// Whether a press with Cmd, Ctrl or Alt held still takes the widget; the modules refuse those for the others.
    const fn takes_modified(self) -> bool {
        matches!(self, Widget::Nine | Widget::Shaper | Widget::Connector)
    }

    /// What the widget's parts sense. A press held long follows a movement smaller than the click's slop, except on the
    /// Shaper widget, whose click changes the group's mode.
    fn sense(self) -> Sense {
        let press = Sense::DRAG | Sense::CLICK;
        if self == Widget::Shaper { press } else { press | Sense::HOLD_DRAGS }
    }
}

/// A part to declare: where it is hit, and the cursor over it.
#[derive(Clone, Debug)]
struct Item {
    widget: Widget,
    index: u64,
    hit: HitShape,
    cursor: Cursor,
    priority: u8,
    /// The part takes a press only while Cmd or Ctrl is held.
    with_cmd: bool,
    /// The name of the part's own entry in the accessibility tree.
    name: Option<String>,
    /// The centre of a part that is a focus stop: a handle of a smart connector, which the keys move as a drag does.
    stop: Option<Pos2>,
    /// What the part's entry says after its name, as its description: whether an end of a smart connector is attached.
    state: Option<String>,
}

/// A key on the focused handle of a smart connector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum HandleKey {
    /// An arrow: its direction on screen, with Shift and with Cmd or Ctrl.
    Nudge(Vec2, bool, bool),
    /// Enter or Space.
    Activate,
    /// Delete or Backspace.
    Delete,
}

/// A grid control as drawn: its centre, and the bar a spacing slider is.
#[derive(Clone, Debug)]
struct GridMark {
    at: Pos2,
    bar: Option<[Pos2; 2]>,
}

/// A radial repeat as drawn: the circle the instances sit on, and its handles, the splitter with its line across.
#[derive(Clone, Debug)]
struct RadialMark {
    circle: Option<(Pos2, f32)>,
    handles: Vec<(Pos2, Option<[Pos2; 2]>)>,
}

/// The Shaper widget as drawn.
#[derive(Clone, Debug)]
struct ShaperMark {
    at: Pos2,
    construction: bool,
    color: DataColor,
}

/// The handles of selected smart connectors as drawn, and what a dragged end shows.
#[derive(Clone, Debug)]
struct ConnectorMarks {
    color: DataColor,
    ends: Vec<Pos2>,
    waypoints: Vec<Pos2>,
    /// The corner widget of a rounded elbow, which sets its corner radius, in its object's layer colour as a shape's
    /// corner widgets are.
    corners: Vec<(Pos2, DataColor)>,
    /// The middles of an elbow's legs, and where another route offers a new waypoint.
    middles: Vec<Pos2>,
    /// Lines of the route a dragged end would give and of the signs where it would attach.
    lines: Vec<Vec<Pos2>>,
    dots: Vec<Pos2>,
}

/// Everything the control draws and declares in one pass, in screen points.
#[derive(Clone, Debug, Default)]
pub(super) struct Layout {
    nine: Vec<[Pos2; 2]>,
    shaper: Option<ShaperMark>,
    mirror: Option<([Pos2; 2], Pos2)>,
    trace: Option<[Pos2; 2]>,
    grid: Vec<GridMark>,
    radial: Option<RadialMark>,
    connector: Option<ConnectorMarks>,
    items: Vec<Item>,
}

fn doc_rgb(rgb: [u8; 3]) -> DataColor {
    DataColor::new(Color32::from_rgb(rgb[0], rgb[1], rgb[2]))
}

fn radial_index(part: repeat_radial::RadialPart) -> u64 {
    use repeat_radial::RadialPart;
    match part {
        RadialPart::Instances => 0,
        RadialPart::Radius => 1,
        RadialPart::Splitter => 2,
        RadialPart::Center => 3,
    }
}

impl Layout {
    fn item(&mut self, widget: Widget, hit: HitShape, cursor: Cursor, priority: u8) {
        self.indexed_item(widget, self.items.len() as u64, hit, cursor, priority);
    }

    fn indexed_item(&mut self, widget: Widget, index: u64, hit: HitShape, cursor: Cursor, priority: u8) {
        self.items.push(Item { widget, index, hit, cursor, priority, with_cmd: false, name: None, stop: None, state: None });
    }

    /// Whether `widget` has a part to press.
    fn shows(&self, widget: Widget) -> bool {
        self.items.iter().any(|item| item.widget == widget)
    }

    /// The widgets `show` allows, placed through `view`, with the parts the tool would let take a press. `radial_drag`
    /// is the drag that holds a radial control. Until release, every available radial control is declared with its
    /// stable key even where it would refuse a new press, and the center handle stays as the press found it when its
    /// preference changes.
    pub(super) fn of(
        cx: &ToolContext,
        view: &CanvasView,
        show: Show,
        repeater_drag: Option<&repeater::RepeaterDrag>,
        radial_drag: Option<&repeat_radial::RadialDrag>,
    ) -> Self {
        let mut l = Layout::default();
        let at = |p: Point| view.to_screen(p);
        if show.nine
            && let Some(e) = cx.doc.edited_nine_slice()
        {
            let move_cursor = tool_cursor(vectorcraft_tools::Cursor::Move);
            for (_, a, b) in e.lines() {
                let ends = [at(a), at(b)];
                if ends.iter().all(|p| p.is_finite()) {
                    l.nine.push(ends);
                    l.item(Widget::Nine, HitShape::polyline(ends.to_vec(), false), move_cursor.clone(), 0);
                }
            }
        }
        if show.shaper
            && let Some(w) = shaperwidget::ShaperWidget::of(cx.doc, cx.selection, cx.isolation, cx.zoom)
            && at(w.at).is_finite()
        {
            let c = at(w.at);
            l.shaper = Some(ShaperMark { at: c, construction: w.construction, color: doc_rgb(cx.doc.layer_color(w.group)) });
            let arrow = tool_cursor(vectorcraft_tools::Cursor::Arrow);
            l.item(Widget::Shaper, HitShape::circle(c, shaperwidget::RADIUS_PX + 1.0), arrow, 0);
        }
        if show.selecting && cx.show_bbox {
            // Where a press on a bounding-box handle still counts: the circle around the handle that holds its square reach.
            let box_reach = (select::bbox_handle_reach(cx) * std::f64::consts::SQRT_2) as f32;
            let boxes: Vec<(Pos2, f32)> = select::bbox_handle_points(cx).into_iter().map(|p| (at(p), box_reach)).collect();
            let centre_reach = (cx.point_tol() * cx.zoom) as f32;
            let centres: Vec<(Pos2, f32)> = select::shown_centers(cx).into_iter().map(|(_, p)| (at(p), centre_reach)).collect();
            l.repeat_widgets(cx, view, &boxes, &centres, repeater_drag, radial_drag);
            if show.trace && !cx.outline {
                l.trace_divider(cx, view, boxes.iter().copied().chain(centres).collect());
            }
        }
        l
    }

    fn repeat_widgets(
        &mut self,
        cx: &ToolContext,
        view: &CanvasView,
        boxes: &[(Pos2, f32)],
        centres: &[(Pos2, f32)],
        repeater_drag: Option<&repeater::RepeaterDrag>,
        radial_drag: Option<&repeat_radial::RadialDrag>,
    ) {
        let at = |p: Point| view.to_screen(p);
        if let Some(axis) = mirror::MirrorAxis::of(cx.doc, cx.selection, cx.zoom) {
            let (ends, centre) = (axis.ends.map(at), at(axis.center));
            if centre.is_finite() && ends.iter().all(|p| p.is_finite()) {
                self.mirror = Some((ends, centre));
                let line = HitShape::polyline_within(ends.to_vec(), false, mirror::REACH);
                self.item(Widget::Mirror, HitShape::excluding(line, boxes.to_vec()), tool_cursor(vectorcraft_tools::Cursor::Move), 0);
                for (end, doc_end) in ends.iter().zip(axis.ends) {
                    if let Some(c) = axis.cursor_at(cx, doc_end) {
                        self.item(Widget::Mirror, HitShape::circle(*end, mirror::END_REACH), tool_cursor(c), 1);
                    }
                }
                self.item(Widget::Mirror, HitShape::circle(centre, mirror::REACH), tool_cursor(vectorcraft_tools::Cursor::Move), 1);
            }
        }
        if let Some(g) = repeat_grid::GridHandles::of(cx.doc, cx.selection, select::stored_selection_box(cx), cx.zoom) {
            let half = f64::from(repeat_grid::SLIDER_HALF) / cx.zoom;
            for (part, p) in g.parts_iter() {
                let c = at(p);
                if !c.is_finite() {
                    continue;
                }
                let bar = part.is_slider().then(|| {
                    let along = if part == repeat_grid::GridPart::HSpacing { DocVec::new(0.0, half) } else { DocVec::new(half, 0.0) };
                    [at(p - along), at(p + along)]
                });
                self.grid.push(GridMark { at: c, bar });
                if let Some(cursor) = g.cursor_at(cx, p) {
                    let disc = HitShape::circle(c, repeat_grid::REACH as f32);
                    self.item(Widget::Grid, HitShape::excluding(disc, boxes.to_vec()), tool_cursor(cursor), 1);
                }
            }
        }
        if let Some(h) = repeater::RepeaterHandles::with_drag(cx.doc, cx.selection, repeater_drag) {
            // A shown center point keeps its press as the tool's hit test does.
            let taken: Vec<(Pos2, f32)> = boxes.iter().chain(centres).copied().collect();
            for (_, p) in h.parts() {
                let c = at(p);
                if !c.is_finite() {
                    continue;
                }
                self.grid.push(GridMark { at: c, bar: None });
                {
                    let cursor = vectorcraft_tools::Cursor::Move;
                    let disc = HitShape::circle(c, repeater::REACH as f32);
                    self.item(Widget::Repeater, HitShape::excluding(disc, taken.clone()), tool_cursor(cursor), 1);
                }
            }
        }
        if let Some(h) = repeat_radial::RadialHandles::of(cx.doc, cx.selection, select::stored_selection_box(cx), cx.zoom)
            .map(|h| h.with_center(radial_drag.map_or(cx.radial_repeat_center, repeat_radial::RadialDrag::center_handle)))
        {
            let centre = at(h.center);
            let r = (h.radius * cx.zoom) as f32;
            let circle = (centre.is_finite() && r.is_finite() && r > 0.5 && r < 20_000.0).then_some((centre, r));
            let mut mark = RadialMark { circle, handles: vec![] };
            for (part, p) in h.parts_iter(radial_drag.is_some()) {
                let c = at(p);
                if !c.is_finite() {
                    continue;
                }
                let across = (c - centre).normalized() * (repeat_radial::HANDLE_RADIUS + 4.0);
                let bar = (part == repeat_radial::RadialPart::Splitter && across.is_finite()).then_some([c - across, c + across]);
                mark.handles.push((c, bar));
                let disc = HitShape::circle(c, repeat_radial::REACH as f32);
                let (hit, cursor) = if radial_drag.is_some() {
                    // The held control can receive its release under the same key even if it now overlaps a box handle.
                    (disc, repeat_radial::part_cursor(cx, &h, part))
                } else if part == repeat_radial::RadialPart::Center {
                    // The center handle takes a press anywhere in its reach except on a bounding-box handle or a shown
                    // center point, as the tool's hit test does.
                    let holes = boxes.iter().chain(centres).copied().collect();
                    (HitShape::excluding(disc, holes), repeat_radial::part_cursor(cx, &h, part))
                } else if let Some(cursor) = h.cursor_at(cx, p) {
                    (HitShape::excluding(disc, boxes.to_vec()), cursor)
                } else {
                    continue;
                };
                self.indexed_item(Widget::Radial, radial_index(part), hit, tool_cursor(cursor), 1);
            }
            self.radial = Some(mark);
        }
    }

    /// The handles of the selected smart connectors. While `drag` holds one, only the part it took is declared, under
    /// the key the press found, so the press keeps it as the route changes under the pointer.
    /// With `own_tool`, the Smart Connector tool, an end that is attached takes a press only with Cmd: a plain press
    /// there is the tool's, and starts another connector from that port.
    pub(super) fn connectors(&mut self, cx: &ToolContext, view: &CanvasView, drag: Option<&connector_edit::ConnectorDrag>, own_tool: bool) {
        let at = |p: Point| view.to_screen(p);
        let all = connector_edit::Handles::of(cx);
        if all.is_empty() {
            return;
        }
        let mut marks = ConnectorMarks {
            color: doc_rgb(cx.smart_guide_color),
            ends: vec![],
            waypoints: vec![],
            corners: vec![],
            middles: vec![],
            lines: vec![],
            dots: vec![],
        };
        let (grab, cross) = (tool_cursor(vectorcraft_tools::Cursor::Move), tool_cursor(vectorcraft_tools::Cursor::Crosshair));
        let flat = |path: &craft_geom::BezPath| {
            let mut lines: Vec<Vec<Pos2>> = vec![];
            craft_geom::kurbo::flatten(path.iter(), 0.25 / cx.zoom.max(1e-6), |el| match el {
                craft_geom::PathEl::MoveTo(p) => lines.push(vec![at(p)]),
                craft_geom::PathEl::LineTo(p) => {
                    if let Some(line) = lines.last_mut() {
                        line.push(at(p));
                    }
                }
                craft_geom::PathEl::ClosePath => {
                    if let Some(line) = lines.last_mut()
                        && let Some(first) = line.first().copied()
                    {
                        line.push(first);
                    }
                }
                _ => {}
            });
            lines.retain(|line| line.len() > 1 && line.iter().all(|p| p.is_finite()));
            lines
        };
        for (ordinal, handles) in all.iter().enumerate() {
            // An elbow's legs carry its handles: its line takes no waypoint.
            if drag.is_none() && handles.legs.is_none() {
                for line in flat(&handles.path) {
                    // The line takes a press only with Cmd, which adds a waypoint there: a plain press on it is the tool's.
                    let hit = HitShape::polyline_within(line, false, connector_edit::LEG_REACH as f32);
                    self.indexed_item(Widget::Connector, connector_edit::part_key(ordinal, connector_edit::Part::Leg), hit, cross.clone(), 0);
                    if let Some(item) = self.items.last_mut() {
                        item.with_cmd = true;
                    }
                }
            }
            for (part, p) in handles.parts() {
                let c = at(p);
                if !c.is_finite() {
                    continue;
                }
                match part {
                    connector_edit::Part::End(_) => marks.ends.push(c),
                    connector_edit::Part::Waypoint(_) => marks.waypoints.push(c),
                    connector_edit::Part::Corner(_) => marks.corners.push((c, doc_rgb(cx.doc.layer_color(handles.id)))),
                    _ => marks.middles.push(c),
                }
                if drag.is_none() {
                    let priority = if matches!(part, connector_edit::Part::Middle(_)) { 1 } else { 2 };
                    let disc = HitShape::circle(c, connector_edit::REACH as f32);
                    self.indexed_item(Widget::Connector, connector_edit::part_key(ordinal, part), disc, grab.clone(), priority);
                    let name = match part {
                        connector_edit::Part::End(false) => tl!("Smart Connector Start").to_string(),
                        connector_edit::Part::End(true) => tl!("Smart Connector End").to_string(),
                        connector_edit::Part::Waypoint(i) => format!("{} {}", tl!("Smart Connector Waypoint"), i + 1),
                        connector_edit::Part::Corner(_) => format!("{} {}", tl!("Smart Connector Corner Radius"), marks.corners.len()),
                        _ if handles.legs.is_some() => format!("{} {}", tl!("Smart Connector Segment"), marks.middles.len()),
                        _ => format!("{} {}", tl!("Add Smart Connector Waypoint"), marks.middles.len()),
                    };
                    if let Some(item) = self.items.last_mut() {
                        item.name = Some(name);
                        item.stop = Some(c);
                        item.with_cmd = own_tool && matches!(part, connector_edit::Part::End(end) if handles.attached[usize::from(end)]);
                        item.state = match part {
                            connector_edit::Part::End(end) if handles.attached[usize::from(end)] => Some(tl!("Attached to a shape").to_string()),
                            connector_edit::Part::End(_) => Some(tl!("Not attached").to_string()),
                            _ => None,
                        };
                    }
                }
            }
        }
        if let Some(drag) = drag {
            let c = at(drag.at());
            if c.is_finite() {
                self.indexed_item(Widget::Connector, drag.key(), HitShape::circle(c, 4.0 * connector_edit::REACH as f32), grab, 2);
            }
            for overlay in drag.overlays(cx) {
                match overlay {
                    vectorcraft_tools::Overlay::Path { path, .. } => marks.lines.extend(flat(&path)),
                    vectorcraft_tools::Overlay::Line { a, b, .. } => marks.lines.push(vec![at(a), at(b)]),
                    vectorcraft_tools::Overlay::CurvePoint { p, .. } => marks.dots.push(at(p)),
                    _ => {}
                }
            }
        }
        self.connector = Some(marks);
    }

    fn trace_divider(&mut self, cx: &ToolContext, view: &CanvasView, holes: Vec<(Pos2, f32)>) {
        let Some(d) = trace_split::TraceDivider::of(cx.doc, cx.selection, cx.zoom) else { return };
        let ends = d.ends.map(|p| view.to_screen(p));
        if ends.iter().all(|p| p.is_finite()) {
            self.trace = Some(ends);
            let line = HitShape::polyline_within(ends.to_vec(), false, trace_split::HIT_PX as f32);
            self.item(Widget::Trace, HitShape::excluding(line, holes), tool_cursor(trace_split::resize_cursor(&d, cx)), 0);
        }
    }
}

/// The style of the widgets: a halo under the accent, and the size of a handle.
#[derive(Clone, Debug, PartialEq, ComponentStyle)]
#[non_exhaustive]
pub(super) struct WidgetStyle {
    #[style(metrics)]
    metrics: Metrics,
    halo: StyleColor,
    /// The outline of a smart connector's handles and the inside of its rings: `overlay.handle_fill`.
    fill: StyleColor,
    accent: StyleColor,
    handle: f32,
}

/// The selection widgets of a canvas.
#[derive(craft::ui::contract::Component, craft::ui::contract::Props)]
#[component(canvas_control)]
pub(super) struct SelectionWidgets {
    #[common]
    common: Common,
    layout: Layout,
    presses: Vec<(Widget, PressState)>,
    /// The keys pressed on the focused connector handle this pass, by the handle's number.
    keys: Vec<(u64, HandleKey)>,
    /// The connector handle to give the keyboard to, while the control holds it: the handle a key made of the one
    /// it was pressed on.
    refocus: Option<u64>,
}

impl SelectionWidgets {
    fn new(layout: Layout) -> Self {
        SelectionWidgets { common: Common::new(), layout, presses: vec![], keys: vec![], refocus: None }.label(tl!("Selection widgets"))
    }

    /// The connector handle that holds the keyboard, among the ones declared.
    fn focused_handle(&self, part: Option<craft::behavior::PartRef>) -> Option<&Item> {
        let part = part.filter(|part| part.key == Widget::Connector.key())?;
        self.layout.items.iter().find(|item| item.widget == Widget::Connector && item.stop.is_some() && Some(item.index) == part.index)
    }
}

/// What the control reports: the presses on its parts this pass.
pub(super) struct WidgetsOutput {
    response: Response,
    presses: Vec<(Widget, PressState)>,
    keys: Vec<(u64, HandleKey)>,
}

impl Outcome for WidgetsOutput {
    type Value = ();

    fn response(&self) -> &Response {
        &self.response
    }
}

impl Component for SelectionWidgets {
    const ROLE: Role = Role::GROUP;
    const OVERLAYS: bool = false;
    type Style = WidgetStyle;
    type Output = WidgetsOutput;

    fn style(cx: &StyleCx<'_>, _: SelectionWidgetsStyleKey) -> WidgetStyle {
        let tokens = cx.tokens;
        WidgetStyle {
            metrics: Metrics::new(),
            halo: cx.color(tokens.color.overlay.halo),
            fill: cx.color(tokens.color.overlay.handle_fill),
            accent: cx.color(tokens.color.accent.indicator),
            handle: tokens.size.handle.md,
        }
    }

    fn measure(&mut self, _: &MeasureCx<'_, Self>) -> Vec2 {
        Vec2::ZERO
    }

    /// The parts of the widgets. The modules' drags refuse Cmd, Ctrl and Alt, so with one held (and no gesture of
    /// the control running) their parts are not declared and the press reaches the tool.
    fn parts(&mut self, _rect: Rect, cx: &mut PartsCx<'_, Self>) {
        let mods = craft::ui::runtime::pointer::frame(cx.ui.ctx()).mods;
        let modified = (mods.cmd || mods.ctrl || mods.alt) && !cx.gesture_running();
        let cmd = mods.cmd || mods.ctrl || cx.gesture_running();
        // A handle that takes a press only with Cmd is still a focus stop without it: the keys reach it, the pointer
        // does not.
        let declared = |item: &&Item| (item.widget.takes_modified() || !modified) && (!item.with_cmd || cmd || item.stop.is_some());
        for item in self.layout.items.iter().filter(declared) {
            // A connector's handle is a focus stop: a press gives it the keyboard, and the keys move it as a drag does.
            let sense = match item.stop {
                Some(_) if item.with_cmd && !cmd => Sense::FOCUS,
                Some(_) => item.widget.sense() | Sense::TAKE_FOCUS,
                None => item.widget.sense(),
            };
            let part = cx
                .part(item.widget.key().at(item.index), item.hit.clone())
                .sense(sense)
                .priority(HitPriority::new(HitLevel::Edge, item.priority))
                .cursor(item.cursor.clone());
            match (&item.name, item.stop) {
                (Some(name), Some(_)) => {
                    part.node(Role::BUTTON, name.clone()).focusable().nudges().deletes().button_keys();
                }
                (Some(name), None) => {
                    part.node(Role::BUTTON, name.clone()).pointer_only("connector.set moves an end and sets the waypoints");
                }
                _ => {}
            }
        }
    }

    fn access(&self, access: &mut craft::ui::contract::Access, cx: &Cx<'_, Self>) {
        // An end handle says whether its end is attached before a key moves it.
        for item in &self.layout.items {
            let (Some(name), Some(state)) = (&item.name, &item.state) else { continue };
            let key = item.widget.key().at(item.index);
            if cx.part_if_declared(key).is_some() {
                let node = access.node(key, Role::BUTTON);
                node.name = craft::ui::contract::Name::Text(name.clone());
                node.description = Some(state.clone());
            }
        }
    }

    fn update(&mut self, cx: &mut Cx<'_, Self>) {
        for item in &self.layout.items {
            if let Some(result) = cx.part_if_declared(item.widget.key().at(item.index))
                && result.press.phase.is_press()
            {
                self.presses.push((item.widget, result.press));
            }
        }
        let active = cx.active_part();
        if let Some(index) = self.focused_handle(active).map(|item| item.index)
            && let Some(part) = active
        {
            if let Some((direction, mods)) = cx.intents().take_nudge() {
                self.keys.push((index, HandleKey::Nudge(direction, mods.shift, mods.cmd || mods.ctrl)));
            }
            let forward = cx.intents().take_exact(&Intent::delete(true, Granularity::Unit));
            if forward | cx.intents().take_exact(&Intent::delete(false, Granularity::Unit)) {
                self.keys.push((index, HandleKey::Delete));
            }
            if cx.take_part_key_activation(part).is_some() {
                self.keys.push((index, HandleKey::Activate));
            }
        }
        // The handle a key made of the focused one takes the keyboard from it; the control never takes it from elsewhere.
        if let Some(index) = self.refocus.filter(|_| cx.is_focused())
            && self.layout.items.iter().any(|item| item.widget == Widget::Connector && item.stop.is_some() && item.index == index)
        {
            cx.focus_part(Widget::Connector.key().at(index));
        }
    }

    fn paint(&mut self, ui: &mut PaintUi<'_>, cx: &Cx<'_, Self>) {
        let (style, l) = (&cx.style, &self.layout);
        let r = style.handle / 2.0;
        let draw = ui.draw();
        draw.clipped(cx.rect, |draw| {
            for ends in &l.nine {
                draw.dashed(ends, draw.dashes(), StrokeWidth::Thin, style.accent);
            }
            if let Some(w) = &l.shaper {
                let circle = PaintShape::Circle(w.at, r);
                draw.fill(&circle, style.halo);
                draw.stroke(&circle, StrokeWidth::Thin, w.color);
                let d = if w.construction { -1.0 } else { 1.0 };
                let tip = w.at + Vec2::new(0.5 * r * d, 0.0);
                let back = [w.at + Vec2::new(-0.33 * r * d, -0.5 * r), w.at + Vec2::new(-0.33 * r * d, 0.5 * r)];
                draw.data_fill(&PaintShape::Polygon(vec![tip, back[0], back[1]]), w.color);
            }
            if let Some((ends, centre)) = &l.mirror {
                let line = PaintShape::Path(ends.to_vec());
                draw.stroke(&line, StrokeWidth::Thick, style.halo);
                draw.stroke(&line, StrokeWidth::Medium, style.accent);
                for end in ends {
                    let disc = PaintShape::Circle(*end, r);
                    draw.fill(&disc, style.halo);
                    draw.stroke(&disc, StrokeWidth::Medium, style.accent);
                }
                let square = PaintShape::Rect(Rect::from_center_size(*centre, Vec2::splat(style.handle)), CornerRadius::same(2));
                draw.fill(&square, style.accent);
                draw.stroke(&square, StrokeWidth::Medium, style.halo);
            }
            if let Some(ends) = &l.trace {
                let line = PaintShape::Path(ends.to_vec());
                draw.stroke(&line, StrokeWidth::Thick, style.halo);
                draw.stroke(&line, StrokeWidth::Thin, style.accent);
                let (mid, along) = (ends[0] + (ends[1] - ends[0]) * 0.5, ends[1] - ends[0]);
                let length = along.length();
                if length > 1.0 {
                    let half = along / length * trace_split::GRIP_HALF.min(length * 0.5);
                    let grip = PaintShape::Path(vec![mid - half, mid + half]);
                    draw.stroke(&grip, StrokeWidth::Heavy, style.halo);
                    draw.stroke(&grip, StrokeWidth::Thick, style.accent);
                }
            }
            for g in &l.grid {
                match g.bar {
                    Some(bar) => {
                        let bar = PaintShape::Path(bar.to_vec());
                        draw.stroke(&bar, StrokeWidth::Heavy, style.halo);
                        draw.stroke(&bar, StrokeWidth::Medium, style.accent);
                    }
                    None => handle(draw, g.at, r, style),
                }
            }
            if let Some(m) = &l.radial {
                if let Some((centre, radius)) = m.circle {
                    let ring = PaintShape::Circle(centre, radius);
                    draw.stroke(&ring, StrokeWidth::Thick, style.halo);
                    draw.stroke(&ring, StrokeWidth::Thin, style.accent);
                }
                for (at, bar) in &m.handles {
                    if let Some(bar) = bar {
                        let bar = PaintShape::Path(bar.to_vec());
                        draw.stroke(&bar, StrokeWidth::Thick, style.halo);
                        draw.stroke(&bar, StrokeWidth::Medium, style.accent);
                    }
                    handle(draw, *at, r, style);
                }
            }
            if let Some(m) = &l.connector {
                for line in &m.lines {
                    draw.stroke(&PaintShape::Path(line.clone()), StrokeWidth::Thin, m.color);
                }
                for at in &m.dots {
                    draw.data_fill(&PaintShape::Circle(*at, r * 0.6), m.color);
                }
                // An end is a filled square, a waypoint a ring, and the middle of a leg or of a piece a filled dot.
                for at in &m.ends {
                    let square = PaintShape::Rect(Rect::from_center_size(*at, Vec2::splat(style.handle)), CornerRadius::same(1));
                    draw.data_fill(&square, m.color);
                    draw.stroke(&square, StrokeWidth::Thin, style.fill);
                }
                for at in &m.waypoints {
                    let ring = PaintShape::Circle(*at, r);
                    draw.fill(&ring, style.fill);
                    draw.stroke(&ring, StrokeWidth::Medium, m.color);
                }
                // The handle that holds the keyboard is ringed, over a halo that keeps the ring apart from the art.
                if let Some(at) = self.focused_handle(cx.active_part()).and_then(|item| item.stop) {
                    let ring = PaintShape::Circle(at, r * 1.8);
                    draw.stroke(&ring, StrokeWidth::Heavy, style.halo);
                    draw.stroke(&ring, StrokeWidth::Medium, style.accent);
                }
                // A corner widget is a ring around a dot, as a shape's corner widgets are.
                for (at, color) in &m.corners {
                    let ring = PaintShape::Circle(*at, r);
                    draw.fill(&ring, style.fill);
                    draw.stroke(&ring, StrokeWidth::Medium, *color);
                    draw.data_fill(&PaintShape::Circle(*at, r * 0.4), *color);
                }
                for at in &m.middles {
                    let dot = PaintShape::Circle(*at, r * 0.8);
                    draw.data_fill(&dot, m.color);
                    draw.stroke(&dot, StrokeWidth::Thin, style.fill);
                }
            }
        });
    }

    fn finish(self, cx: Cx<'_, Self>) -> WidgetsOutput {
        WidgetsOutput { response: cx.response.clone(), presses: self.presses, keys: self.keys }
    }
}

fn handle(draw: &craft::ui::primitives::Draw<'_>, at: Pos2, radius: f32, style: &WidgetStyle) {
    let disc = PaintShape::Circle(at, radius);
    draw.fill(&disc, style.halo);
    draw.stroke(&disc, StrokeWidth::Medium, style.accent);
}

/// The drag a press on a widget runs: the module's own value, which previews through the engine's grouping.
#[derive(Clone, Debug)]
pub(super) enum Drag {
    Mirror(mirror::MirrorDrag),
    Grid(repeat_grid::GridDrag),
    Radial(repeat_radial::RadialDrag),
    Repeater(repeater::RepeaterDrag),
    Trace(trace_split::SplitDrag),
    Nine(vectorcraft_tools::nineslice::GuideDrag),
    Connector(connector_edit::ConnectorDrag),
}

impl Drag {
    /// The drag a press at `p` begins on `widget`, none where the module refuses it (modifiers, a bounding-box
    /// handle) or the widget is the Shaper's, which only clicks.
    /// `own_tool`: the Smart Connector tool is chosen, which takes a plain press on an attached end itself.
    /// `whole_shapes`: a dragged end of a connector attaches to a whole shape it is dropped inside.
    fn hit(widget: Widget, cx: &ToolContext, p: Point, mods: Mods, own_tool: bool, whole_shapes: bool) -> Option<Self> {
        match widget {
            Widget::Mirror => mirror::MirrorDrag::hit(cx, p, mods).map(Drag::Mirror),
            Widget::Grid => repeat_grid::GridDrag::hit(cx, p, mods).map(Drag::Grid),
            Widget::Radial => repeat_radial::RadialDrag::hit(cx, p, mods).map(Drag::Radial),
            Widget::Repeater => repeater::RepeaterDrag::hit(cx, p, mods).map(Drag::Repeater),
            Widget::Trace => trace_split::SplitDrag::hit(cx, p, mods).map(Drag::Trace),
            Widget::Nine => vectorcraft_tools::nineslice::GuideDrag::hit(cx, &PointerEvent::new(PointerKind::Down, p.x, p.y)).map(Drag::Nine),
            Widget::Shaper => None,
            Widget::Connector => {
                connector_edit::ConnectorDrag::hit_with(cx, p, mods, own_tool).map(|drag| Drag::Connector(drag.whole_shapes(whole_shapes)))
            }
        }
    }

    fn drag(&mut self, cx: &ToolContext, p: Point, mods: Mods) -> Vec<Action> {
        match self {
            Drag::Mirror(d) => d.drag(cx, p, mods),
            Drag::Grid(d) => d.drag(p),
            Drag::Radial(d) => d.drag(p),
            Drag::Repeater(d) => d.drag(p, mods),
            Drag::Trace(d) => d.drag(cx, p),
            Drag::Nine(d) => d.drag(cx, p),
            Drag::Connector(d) => d.drag(cx, p, mods),
        }
    }

    fn finish(self) -> Vec<Action> {
        match self {
            Drag::Mirror(d) => d.finish(),
            Drag::Grid(d) => d.finish(),
            Drag::Radial(d) => d.finish(),
            Drag::Repeater(d) => d.finish(),
            Drag::Trace(d) => d.finish(),
            Drag::Nine(d) => d.finish(),
            Drag::Connector(d) => d.finish(),
        }
    }

    fn cancel(self) -> Vec<Action> {
        match self {
            Drag::Mirror(d) => d.cancel(),
            Drag::Grid(d) => d.cancel(),
            Drag::Radial(d) => d.cancel(),
            Drag::Repeater(d) => d.cancel(),
            Drag::Trace(d) => d.cancel(),
            Drag::Nine(d) => d.cancel(),
            Drag::Connector(d) => d.cancel(),
        }
    }
}

/// A press that took a widget: the widget, the module's drag, and where the press last held the pointer.
#[derive(Clone, Debug)]
pub(super) struct Held {
    widget: Widget,
    drag: Drag,
    at: Point,
}

/// One step of a press on a widget, in document points.
#[derive(Clone, Copy, Debug)]
pub(super) enum Gesture {
    /// The button went down at the point.
    Press(Point),
    /// The pointer moved past the slop.
    Move(Point),
    /// The button went up at the point after a drag or a hold.
    Release(Point),
    /// The button went up where it went down: the Shaper widget's click.
    Click(Point),
    /// The press ended without a release (Escape, a lost pointer).
    Cancel,
}

/// Whether an end of a connector that is moved into a shape, away from its outline and ports, attaches to the whole
/// shape: the Smart Connector tool's Attach to Whole Shapes option while that tool is chosen, and on with any other.
fn attaches_to_whole_shapes(app: &VectorcraftApp) -> bool {
    app.session.tool_id() != vectorcraft_tools::connector::ID
        || app.session.tool_options().get("float").and_then(serde_json::Value::as_bool) != Some(false)
}

/// The actions `g` gives for the press on `widget` that `held` holds, which this updates.
pub(super) fn plan(app: &mut VectorcraftApp, held: &mut Option<Held>, widget: Widget, g: Gesture, mods: Mods) -> Vec<Action> {
    let view = app.view_info();
    let own_tool = app.session.tool_id() == vectorcraft_tools::connector::ID;
    let whole_shapes = attaches_to_whole_shapes(app);
    app.session.with_tool_context(view, |cx| match g {
        Gesture::Press(p) => {
            *held = Drag::hit(widget, cx, p, mods, own_tool, whole_shapes).map(|drag| Held { widget, drag, at: p });
            vec![]
        }
        Gesture::Move(p) => held
            .as_mut()
            .map(|h| {
                h.at = p;
                h.drag.drag(cx, p, mods)
            })
            .unwrap_or_default(),
        // Released away from where the press last held the pointer, the drag goes there first: the release keeps
        // what a drag to that point shows. A Repeater's handle also takes the release's Shift where the pointer
        // did not move; its drag gives no action when the options stay the same.
        Gesture::Release(p) => held
            .take()
            .map(|mut h| {
                let shown = h.at == p && !matches!(h.drag, Drag::Repeater(_));
                let mut out = if shown { vec![] } else { h.drag.drag(cx, p, mods) };
                out.extend(h.drag.finish());
                out
            })
            .unwrap_or_default(),
        Gesture::Cancel => held.take().map(|h| h.drag.cancel()).unwrap_or_default(),
        Gesture::Click(p) => shaperwidget::click(cx, p).into_iter().collect(),
    })
}

/// [`plan`], with the actions applied to the session.
pub(super) fn advance(app: &mut VectorcraftApp, held: &mut Option<Held>, widget: Widget, g: Gesture, mods: Mods) {
    let actions = plan(app, held, widget, g, mods);
    if !actions.is_empty() {
        let result = app.session.apply_actions(actions);
        super::apply_requests(app, result);
    }
}

/// Ends the drag `held` holds, as Escape does, when `layout` no longer shows its widget (another tool chosen, Edges or
/// the bounding box hidden): its value goes back.
pub(super) fn end_hidden(app: &mut VectorcraftApp, held: &mut Option<Held>, layout: &Layout) {
    if let Some(widget) = held.as_ref().map(|h| h.widget)
        && !layout.shows(widget)
    {
        advance(app, held, widget, Gesture::Cancel, Mods::default());
    }
}

/// Runs `key`, pressed on the connector handle numbered `index` while it holds the keyboard: an arrow moves the handle
/// as a drag of it does, Enter or Space makes a waypoint of a plus sign, and Delete removes a waypoint, each as one
/// undo step. Delete on a handle that is not a waypoint deletes the selection, as it does on the canvas. The status
/// bar, a live region, says what an end is attached to once a key has moved it.
pub(super) fn handle_key(app: &mut VectorcraftApp, view: &CanvasView, index: u64, key: HandleKey) {
    use connector_edit::Part;
    let info = app.view_info();
    let whole_shapes = attaches_to_whole_shapes(app);
    let keyed = app.session.with_tool_context(info, |cx| match key {
        HandleKey::Nudge(direction, shift, cmd) => {
            let by = view.unmap_vec(direction);
            let length = by.hypot();
            // Right and Up as the screen shows them, however the view is turned.
            let larger = direction.x - direction.y > 0.0;
            (length > 0.0).then(|| connector_edit::nudge_with(cx, index, by / length, larger, Mods { shift, cmd, ..Mods::default() }, whole_shapes))
        }
        HandleKey::Activate => Some(connector_edit::activate(cx, index)),
        HandleKey::Delete => connector_edit::delete(cx, index),
    });
    let Some(keyed) = keyed else {
        if key == HandleKey::Delete
            && let Err(e) = app.run("edit.clear", serde_json::json!({}))
        {
            app.status(e);
        }
        return;
    };
    if keyed.actions.is_empty() {
        return;
    }
    let result = app.session.apply_actions(keyed.actions);
    super::apply_requests(app, result);
    app.ui.connector_refocus = keyed.focus;
    // An end: what it holds now.
    let end = [false, true].into_iter().find(|last| connector_edit::part_key((index >> 16) as usize, Part::End(*last)) == index);
    if let (Some(last), HandleKey::Nudge(..)) = (end, key) {
        let attached = app.session.active().and_then(|st| {
            let id = *st.selection.objects.get((index >> 16) as usize)?;
            let connector = st.doc.node(id)?.extras().connector?;
            Some(if last { connector.end } else { connector.start }.is_some())
        });
        match (last, attached) {
            (false, Some(true)) => app.status("Smart Connector start attached."),
            (false, Some(false)) => app.status("Smart Connector start free."),
            (true, Some(true)) => app.status("Smart Connector end attached."),
            (true, Some(false)) => app.status("Smart Connector end free."),
            _ => {}
        }
    }
}

/// A double click at `p` on a dot of connector `id`. On a connector that was selected before the double click it
/// gives the next route. When the first of the two clicks selected the connector, the dot was not there to be
/// clicked: the double click is one on the connector, which gives it a label or selects the one it has, as a double
/// click anywhere else on its line does with `tool`. So is a double click on the label, which a dot can lie on.
fn double_click_dot(app: &mut VectorcraftApp, tool: &str, id: vectorcraft_doc::NodeId, p: Point, selected_before: bool) {
    let info = app.view_info();
    let labels = matches!(tool, "selection" | "directSelection");
    if selected_before && !(labels && app.session.with_tool_context(info, |cx| connector_edit::on_label(cx, id, p))) {
        next_route(app, id);
        return;
    }
    if !labels {
        return;
    }
    let before = app.session.tool_id();
    let actions = app.session.with_tool_context(info, |cx| connector_edit::label_at(cx, id, p));
    let result = app.session.apply_actions(actions);
    super::apply_requests(app, result);
    // A new label is edited at once, as after a double click on the line ([`super::tool_adapter`]).
    if before != "type" && app.session.tool_id() == "type" {
        app.session.set_tool_option("prevTool", &serde_json::json!(before));
        app.session.set_tool_option("editAtPress", &serde_json::json!(true));
        for kind in [PointerKind::Down, PointerKind::Up] {
            super::tool_adapter::dispatch(app, &PointerEvent::new(kind, p.x, p.y), info);
        }
    }
}

/// Gives connector `id` the route after its own, in the order the options list them.
pub(super) fn next_route(app: &mut VectorcraftApp, id: vectorcraft_doc::NodeId) {
    use vectorcraft_doc::connector::Route;
    const ORDER: [Route; 4] = [Route::Straight, Route::Curved, Route::Elbow, Route::Rounded];
    let Some(route) = app.session.active().and_then(|st| st.doc.node(id)).and_then(|node| node.extras().connector).map(|c| c.route) else { return };
    let next = ORDER[(ORDER.iter().position(|r| *r == route).map_or(0, |i| i + 1)) % ORDER.len()];
    if let Err(e) = app.run("connector.set", serde_json::json!({"id": id, "route": next})) {
        app.status(e);
    }
}

/// Which widgets `tool` and the app's view show. `tool` is the tool whose widgets the canvas shows
/// ([`super::shown_tool`]): while Cmd is held, the selection tool a press borrows.
pub(super) fn shown(app: &VectorcraftApp, tool: &str) -> Show {
    let revolve_edit = super::revolve_editing(app);
    let selecting = tool == "selection" && app.ui.view.edges && !revolve_edit;
    Show { nine: true, selecting, shaper: matches!(tool, "shaper" | "selection") && !revolve_edit, trace: selecting && !app.outline_view() }
}

/// Shows the widgets over the document and runs the presses on them. Runs before the tool host, so a press on a part
/// never reaches the tool. While Cmd lends the Selection tool, its widgets show and take a press as that tool's,
/// without Cmd, and a press on one keeps them until the release.
pub(super) fn show(app: &mut VectorcraftApp, ui: &mut egui::Ui, space: &CanvasSpace, win: super::Win, kind: BodyKind) {
    if kind != BodyKind::Live || app.ui.screen_mode == 3 {
        return;
    }
    let id = super::canvas_id(win).with("selection_widget_drag");
    let tool_id = id.with("tool");
    let mut held: Option<Held> = ui.data(|d| d.get_temp::<Option<Held>>(id)).flatten();
    let tool = match held {
        Some(_) => ui.data(|d| d.get_temp::<&'static str>(tool_id)),
        None => None,
    }
    .unwrap_or_else(|| super::shown_tool(app, ui.ctx()));
    let lent = tool != app.session.tool_id();
    let (visible, info) = (shown(app, tool), app.view_info());
    let repeater_drag = held.as_ref().and_then(|held| match &held.drag {
        Drag::Repeater(drag) => Some(drag),
        _ => None,
    });
    let radial_drag = held.as_ref().and_then(|held| match &held.drag {
        Drag::Radial(drag) => Some(drag),
        _ => None,
    });
    let connector_drag = held.as_ref().and_then(|held| match &held.drag {
        Drag::Connector(drag) => Some(drag),
        _ => None,
    });
    // A selected smart connector shows its handles with the tools that select and with its own.
    let connectors = matches!(tool, "selection" | "directSelection" | vectorcraft_tools::connector::ID) && app.ui.view.edges;
    let layout = app.session.with_tool_context(info, |cx| {
        let mut layout = Layout::of(cx, &space.view, visible, repeater_drag, radial_drag);
        if connectors {
            layout.connectors(cx, &space.view, connector_drag, tool == vectorcraft_tools::connector::ID);
        }
        layout
    });
    end_hidden(app, &mut held, &layout);
    let mut widgets = SelectionWidgets::new(layout);
    widgets.refocus = app.ui.connector_refocus.take();
    let out = widgets.show_at(ui, space.view.rect);
    for (index, key) in out.keys {
        handle_key(app, &space.view, index, key);
    }
    for (widget, press) in out.presses {
        if !press.phase.start().is_some_and(|s| s.button == PointerButton::Primary) {
            continue;
        }
        let g = match press.phase {
            PressPhase::Down { start, .. } => Gesture::Press(space.view.to_doc(start.origin)),
            PressPhase::DragStart { pos, .. } | PressPhase::Drag { pos, .. } => Gesture::Move(space.view.to_doc(pos)),
            PressPhase::Release { pos, click, .. } if widget == Widget::Shaper && click => Gesture::Click(space.view.to_doc(pos)),
            PressPhase::Release { pos, .. } => Gesture::Release(space.view.to_doc(pos)),
            PressPhase::Cancel { .. } => Gesture::Cancel,
            _ => continue,
        };
        let mut mods = super::tool_adapter::tool_mods(press.mods, false);
        // The lent tool takes the press as a plain one, as the session lends it. A connector's handles are the same
        // with every tool, and read Cmd themselves.
        mods.cmd &= !lent || widget == Widget::Connector;
        // The dot on the line of a connector that a click, not a drag, is released on, and where.
        let clicked = match (&held, g) {
            (Some(Held { drag: Drag::Connector(drag), .. }), Gesture::Release(p)) if !drag.moved() => drag.line().map(|id| (id, p)),
            _ => None,
        };
        advance(app, &mut held, widget, g, mods);
        if widget != Widget::Connector {
            continue;
        }
        let Some((id, p)) = clicked.filter(|_| !(mods.cmd || mods.alt || mods.shift)) else { continue };
        // The click before this one, when it was on a dot of the same connector and close enough in time to be the
        // first of a double click: the connector was selected before the double click began.
        let click_id = super::canvas_id(win).with("connector_dot_click");
        let now = ui.input(|i| i.time);
        let within = ui.ctx().options(|o| o.input_options.max_double_click_delay + o.input_options.max_click_duration);
        let first: Option<(vectorcraft_doc::NodeId, f64)> = ui.data(|d| d.get_temp(click_id));
        let double = ui.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary));
        ui.data_mut(|d| {
            if double {
                d.remove::<(vectorcraft_doc::NodeId, f64)>(click_id);
            } else {
                d.insert_temp(click_id, (id, now));
            }
        });
        if double {
            let selected_before = first.is_some_and(|(on, at)| on == id && now - at <= within);
            double_click_dot(app, tool, id, p, selected_before);
        }
    }
    ui.data_mut(|d| {
        d.insert_temp(id, held);
        d.insert_temp(tool_id, tool);
    });
}
