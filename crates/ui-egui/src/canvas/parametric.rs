//! On-canvas sketch controls. VectorCraft's selection and direct-selection tools
//! keep their ordinary gestures. Only the marking gesture, a pending pick or
//! dragging a dimension label owns the pointer here.
use super::{CanvasSpace, VectorcraftApp};
use Kind::*;
mod dimension_tool;
mod icons;
mod marks;
mod measurements;
mod overlays;
mod panel;
pub(crate) use icons::RelationGlyph;
pub(crate) use panel::{auto_relations, menu_rows, menu_states, show_panel};

pub(crate) const PANEL: &str = "parametric";
pub(crate) fn off_message() -> String {
    tl!("Turn on Parametric Relations in Preferences under Selection & Anchor Display.").to_string()
}

// Search and the shortcut editor store panel commands as panel:<id>.
pub(crate) fn control_key(key: &str) -> bool {
    key.starts_with("sketch.") || key.strip_prefix("panel:") == Some(PANEL)
}

pub(crate) fn is_control(id: &str, params: &Value) -> bool {
    id.starts_with("sketch.") || (id == "window.panel" && params.get("panel").and_then(Value::as_str) == Some(PANEL))
}

fn reveal(app: &mut VectorcraftApp) {
    if let Err(e) = crate::panel_docking::reveal_panel(app, PANEL) {
        app.status(e)
    }
}
use egui::{Align2, Pos2, Rect, Ui, vec2};
use serde_json::{Value, json};
use vectorcraft_doc::Document;
use vectorcraft_engine::cmd::parametric::{self as model, Kind, Part, Pick, Sketch};

#[derive(Default)]
pub(crate) struct SketchUi {
    uid: Option<u64>,
    // Undo and Revert can free a dimension's ID for reuse in the same tab.
    history: (u64, u64),
    overlays: overlays::Visibility,
    dimension: Option<dimension_tool::DimensionTool>,
    hint_status: u64,
    wheel: Option<Wheel>,
    awaiting: Option<Kind>,
    manual: Option<Vec<Pick>>,
    capture: bool,
    dragging: Option<(model::Rule, Pos2, [f64; 2])>,
    labels: Vec<(Rect, usize)>,
    editor: Option<Editor>,
    name: String,
    formula: String,
    error: String,
}

struct Editor {
    picks: Vec<Pick>,
    original: Option<(usize, model::Rule)>,
    kind: Kind,
    field: String,
    focus: bool,
    stage: Stage,
    typed: bool,
    panel_opened: bool,
    reference: bool,
}
/// Preview is a draft. Only a successful submit writes geometry and position.
/// Place keeps the panel's value-first "Place on canvas" path.
#[derive(Clone, Copy)]
enum Stage {
    Preview,
    Place,
    Inline(craft_geom::Point),
    Panel,
}

impl Editor {
    fn index(&self) -> Option<usize> {
        self.original.as_ref().map(|(index, _)| *index)
    }

    // An edit from another control or automation can leave the picks and
    // index unchanged while replacing the expression or reference setting.
    fn current(&self, app: &mut VectorcraftApp, sketch: Option<&Sketch>) -> bool {
        let Some((index, original)) = &self.original else { return true };
        if sketch.and_then(|s| s.rules.get(*index)) == Some(original) {
            return true;
        }
        let message = tl!("This dimension changed. Reopen it to edit the latest value.");
        app.sketch.error = message.to_string();
        app.status(message);
        false
    }

    fn guide(&self, doc: &Document, sketch: &Sketch) -> Option<model::display::Guide> {
        match self.index() {
            Some(i) => sketch.rules.get(i)?.guide(doc),
            None => model::display::guide(doc, self.kind, &self.picks),
        }
    }

    fn submit(&mut self, app: &mut VectorcraftApp, position: Option<craft_geom::Point>) -> bool {
        let args = if let Some(index) = self.index() {
            let live = app.session.active().and_then(|st| Sketch::load(&st.doc).ok());
            if !self.current(app, live.as_ref()) {
                return false;
            }
            json!({"action":"update","index":index,"expression":self.field,"reference":self.reference})
        } else {
            json!({"action":"add","kind":self.kind,"picks":self.picks,"expression":self.field,
                "reference":self.reference,"position":position.map(|p| [p.x,p.y])})
        };
        match app.run("parametric.edit", args) {
            Ok(_) => {
                app.sketch.manual = None;
                app.sketch.error.clear();
                true
            }
            Err(e) => {
                app.sketch.error = e;
                self.focus = true;
                false
            }
        }
    }
}

struct Wheel {
    // A modifier press stays a normal click unless the pointer moves.
    pending_click: bool,
    origin: Pos2,
    cursor: Pos2,
    keyboard: Option<usize>,
    picks: Vec<Pick>,
    items: Vec<Kind>,
}
impl Wheel {
    fn new(doc: &Document, picks: Vec<Pick>, origin: Pos2) -> Self {
        let mut options = model::choices(doc, &picks);
        if picks.len() == 1 && options.contains(&Horizontal) {
            options = vec![Parallel, Perpendicular, Equal, Collinear, Horizontal, Vertical, Fix, Distance];
        } else if picks.len() == 1 && matches!(picks[0].part, Part::Anchor(_) | Part::Center) {
            options = vec![Coincident, Midpoint, Horizontal, Vertical, Fix, DistanceX, DistanceY, Distance]
        } else if options.contains(&Coincident) {
            options.sort_by_key(|k| *k != Coincident)
        }
        options.truncate(8);
        Self { pending_click: false, origin, cursor: origin, keyboard: None, picks, items: options }
    }
    fn sectors(&self) -> usize {
        (self.items.len() + 1).min(8)
    }
    fn selected(&self) -> Option<usize> {
        if let Some(i) = self.keyboard {
            return Some(i);
        }
        let d = self.cursor - self.origin;
        if d.length() < 20. {
            return None;
        }
        let turns = d.x.atan2(-d.y) / std::f32::consts::TAU;
        Some(((turns + 1.) * self.sectors() as f32).round() as usize % self.sectors())
    }
    fn navigate(&mut self, ui: &Ui) -> bool {
        use egui::{Key, Modifiers};
        let n = self.sectors();
        ui.input_mut(|input| {
            let mut take = |key| input.consume_key(Modifiers::NONE, key);
            if take(Key::ArrowRight) || take(Key::ArrowDown) {
                self.keyboard = Some(self.selected().map_or(0, |i| (i + 1) % n));
            } else if take(Key::ArrowLeft) || take(Key::ArrowUp) {
                self.keyboard = Some((self.selected().unwrap_or(0) + n - 1) % n);
            }
            take(Key::Enter) || take(Key::Space)
        })
    }

    fn choose(self, app: &mut VectorcraftApp, i: usize) {
        if let Some(&kind) = self.items.get(i) { start(app, kind, self.picks, None) } else { reveal(app) }
    }

    fn paint(&self, ui: &mut Ui, held: bool, bounds: Rect, canvas: egui::Id) -> Option<usize> {
        use craft::ui::{
            runtime::env::Env,
            style::{StyleCx, TypeRole},
        };
        use egui::{Shape, Stroke};
        use std::f32::consts::{FRAC_PI_2, TAU};
        if self.pending_click {
            return None;
        }
        let mut activated = None;
        let center = wheel_center(bounds, self.origin);
        let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("parametric marking menu")));
        let env = Env::of(ui);
        let style = StyleCx::of_env(ui.ctx(), &env);
        let c = &style.tokens.color;
        let color = |token| style.color(token).egui();
        let ink = color(c.text.normal);
        let edge = Stroke::new(1., color(c.line.frame));
        let divider = Stroke::new(1., color(c.line.divider));
        let font = egui::FontId::proportional(style.tokens.typography.get(TypeRole::Caption).size);
        let selected = self.selected();
        let step = TAU / self.sectors() as f32;
        let radius = WHEEL_RADIUS;
        let hub = 34.;

        // One panel with a shared rim. Its slice boundaries follow selected()'s
        // angular rounding even when the selection offers fewer than eight actions.
        let shadow = color(c.surface.shadow).gamma_multiply(0.12);
        for spread in [6., 4., 2., 1.] {
            painter.circle_filled(center + vec2(0., 3.), radius + spread, shadow);
        }
        painter.circle(center, radius, color(c.surface.panel), edge);
        if let Some(i) = selected {
            let start = (i as f32 - 0.5) * step - FRAC_PI_2;
            let arc: Vec<_> = (0..=32).map(|j| center + egui::Vec2::angled(start + step * j as f32 / 32.) * (radius - 1.5)).collect();
            let mut sector = arc.clone();
            if self.sectors() > 2 {
                sector.push(center);
            }
            painter.add(Shape::convex_polygon(sector, color(c.state.hover), Stroke::NONE));
            painter.add(Shape::line(arc, Stroke::new(3., color(c.accent.indicator))));
        }
        for i in 0..self.sectors() {
            let angle = step * i as f32 - FRAC_PI_2;
            let boundary = egui::Vec2::angled(angle - step / 2.);
            painter.line_segment([center + boundary * hub, center + boundary * (radius - 1.)], divider);
            let kind = self.items.get(i).copied();
            let text = match kind {
                Some(DistanceX) => "X distance",
                Some(DistanceY) => "Y distance",
                Some(Curvature) => "Curvature",
                Some(k) => k.label(),
                None => "More…",
            };
            let dir = egui::Vec2::angled(angle);
            let anchor = center + dir * 90.;
            let text = tl!(text);
            let id = canvas.with(("relation wheel", i));
            let response = ui.interact(Rect::from_center_size(anchor, vec2(54., 42.)), id, egui::Sense::FOCUSABLE);
            ui.ctx().register_accesskit_parent(id, canvas);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text.to_string()));
            ui.ctx().accesskit_node_builder(id, |node| node.add_action(egui::accesskit::Action::Click));
            if self.keyboard == Some(i) {
                response.request_focus();
            }
            if !held && ui.input(|input| input.num_accesskit_action_requests(id, egui::accesskit::Action::Click) > 0) {
                activated = Some(i);
            }
            icons::symbol(&painter, anchor - vec2(0., 9.), 19., ink, kind);
            let mut label = font.clone();
            let mut galley = painter.layout_no_wrap(text.to_string(), label.clone(), ink);
            // Leave room for diagonal neighbours and the narrowing outer rim.
            let max_width = if dir.x.abs() < 0.1 && dir.y < 0. { 57. } else { 69. };
            if galley.size().x > max_width {
                label.size *= max_width / galley.size().x;
                galley = painter.layout_no_wrap(text.to_string(), label, ink);
            }
            painter.galley(anchor + vec2(0., 11.) - galley.size() * 0.5, galley, ink);
        }
        painter.circle(center, hub, color(c.surface.chrome), divider);
        let hint = if selected.is_none() {
            tl!("Cancel")
        } else if self.keyboard.is_some() {
            tl!("Enter")
        } else if held {
            tl!("Release")
        } else {
            tl!("Click")
        };
        painter.text(center, Align2::CENTER_CENTER, hint, font, ink);
        activated
    }
}
/// A single line or point can start a two-input relation. The solver
/// continues to accept only complete, compatible inputs.
fn applicable(doc: &Document, picks: &[Pick]) -> Vec<Kind> {
    let mut kinds = model::choices(doc, picks);
    if picks.len() == 1 && !kinds.is_empty() {
        if kinds.contains(&Horizontal) {
            kinds.splice(..0, [Parallel, Perpendicular, Equal, Collinear]);
        } else if matches!(picks[0].part, Part::Anchor(_) | Part::Center) {
            kinds.splice(..0, [Coincident, Midpoint, Horizontal, Vertical, Distance]);
        }
    }
    kinds
}

fn selected(app: &VectorcraftApp) -> Vec<Pick> {
    let Some(st) = app.session.active() else { return Vec::new() };
    if app.sketch.uid == Some(st.uid)
        && let Some(picks) = &app.sketch.manual
    {
        return picks.clone();
    }
    model::selection(&st.selection)
}

fn available(app: &VectorcraftApp) -> Vec<Kind> {
    let Some(st) = app.session.active() else { return Vec::new() };
    if app.sketch.uid == Some(st.uid) && (app.sketch.editor.is_some() || app.sketch.dimensioning()) {
        return Vec::new();
    }
    applicable(&st.doc, &selected(app))
}

pub(crate) fn relation_tiles(app: &VectorcraftApp) -> Vec<Kind> {
    available(app).into_iter().filter(|k| !k.dimension() || *k == Distance).collect()
}

pub(crate) fn can_open_wheel(app: &VectorcraftApp) -> bool {
    matches!(app.session.tool_id(), "selection" | "directSelection") && !app.sketch.capture && !available(app).is_empty()
}

const WHEEL_RADIUS: f32 = 133.;
fn wheel_center(bounds: Rect, pos: Pos2) -> Pos2 {
    let margin = WHEEL_RADIUS + 5.;
    bounds.shrink2(vec2(margin.min(bounds.width() / 2.), margin.min(bounds.height() / 2.))).clamp(pos)
}

fn open_wheel(app: &mut VectorcraftApp) -> Result<Value, String> {
    if !can_open_wheel(app) {
        return Err(tl!("Select a path or point with Selection or Direct Selection first.").into());
    }
    let bounds = app.canvas_view().ok_or("Open a drawing first.")?.rect;
    let pointer = app.ui_ctx.as_ref().and_then(|ctx| ctx.pointer_hover_pos());
    // Use the same center for drawing and hit testing, including near a canvas edge.
    let center = wheel_center(bounds, pointer.filter(|p| bounds.contains(*p)).unwrap_or_else(|| bounds.center()));
    let doc = &app.session.active().ok_or("Open a drawing first.")?.doc;
    let mut wheel = Wheel::new(doc, selected(app), center);
    wheel.keyboard = Some(0);
    app.sketch.wheel = Some(wheel);
    Ok(json!({"active":true}))
}

pub(crate) fn can_choose(app: &VectorcraftApp, params: &Value) -> bool {
    serde_json::from_value::<Kind>(params["kind"].clone()).is_ok_and(|kind| available(app).contains(&kind))
}

pub(crate) fn run(app: &mut VectorcraftApp, id: &str, params: &Value) -> Result<Value, String> {
    if !app.session.prefs.parametric_relations {
        return Err(off_message());
    }
    reset_document(app);
    if app.session.active().is_none() {
        return Err("Open a drawing first.".into());
    }
    if id == "sketch.wheel" {
        return open_wheel(app);
    }
    if id == "sketch.dimension" {
        return dimension_tool::activate(app);
    }
    if id == "sketch.autoRelations" {
        let on = !app.session.prefs.pen_auto_relations;
        return app.run("prefs.set", json!({"key":"penAutoRelations","value":on})).map(|_| json!({"enabled":on}));
    }
    if id == "sketch.panel" {
        crate::panel_docking::reveal_panel(app, PANEL)?;
        return Ok(json!({"open":true}));
    }
    let kind = serde_json::from_value::<Kind>(params["kind"].clone()).map_err(|_| "Choose a relation or dimension.")?;
    if !available(app).contains(&kind) {
        return Err("Select compatible points or edges first.".into());
    }
    let picks = selected(app);
    app.sketch.error.clear();
    start(app, kind, picks, None);
    if !app.sketch.error.is_empty() {
        return Err(app.sketch.error.clone());
    }
    Ok(json!({"kind":kind, "awaiting":app.sketch.awaiting, "editing":app.sketch.editor.is_some()}))
}

fn command(app: &mut VectorcraftApp, args: Value) -> bool {
    match app.run("parametric.edit", args) {
        Ok(_) => {
            app.sketch.error.clear();
            true
        }
        Err(e) => {
            app.sketch.error = e;
            reveal(app);
            false
        }
    }
}
fn start(app: &mut VectorcraftApp, kind: Kind, mut picks: Vec<Pick>, index: Option<usize>) {
    let Some(st) = app.session.active() else { return };
    app.sketch.hint_status = app.ui.status_sets;
    let doc = &st.doc;
    if !model::choices(doc, &picks).contains(&kind) {
        if picks.len() != 1 {
            return;
        }
        // The two-line workflow has an unambiguous other object. Otherwise
        // wait for an explicit target, preserving the original selection.
        let mut possible = vec![];
        if matches!(kind, Parallel | Perpendicular | Collinear | Equal) {
            let editable = doc.editable();
            doc.walk(|node| {
                if possible.len() > 1 || node.id == picks[0].node || !editable(node.id) {
                    return;
                }
                let other = Pick::object(node.id);
                if model::choices(doc, &[picks[0], other]).contains(&kind) {
                    possible.push(other)
                }
            });
        }
        if possible.len() == 1 {
            picks.push(possible[0])
        } else {
            app.sketch.manual = Some(picks);
            app.sketch.awaiting = Some(kind);
            return;
        }
    }
    if kind.dimension() {
        let sketch = index.and_then(|_| Sketch::load(doc).ok());
        let stored = sketch.as_ref().and_then(|s| s.rules.get(index?).map(|r| (s, r)));
        let value = match stored {
            Some((_, r)) if r.kind == kind && r.picks == picks => r.measure(doc),
            None if index.is_none() => model::measure(doc, kind, &picks),
            _ => return,
        };
        let Ok(value) = value else { return };
        let mut field = format!("{value:.6}").trim_end_matches('0').trim_end_matches('.').to_string();
        let mut reference = false;
        if let Some((s, r)) = stored {
            if !r.reference {
                field = r.expression.clone()
            } else {
                // A reference is read-only, but keep its original unit when
                // reopening the editor or converting it to a driving dimension.
                let label = model::display::number(s, r.kind, &r.expression, Some(value), false);
                if label.contains(' ') {
                    field = label;
                }
            }
            reference = r.reference;
        }
        app.sketch.error.clear();
        let stage = if index.is_some() { Stage::Panel } else { Stage::Preview };
        let original = index.zip(stored.map(|(_, rule)| rule.clone()));
        app.sketch.editor = Some(Editor { picks, original, kind, field, focus: true, stage, typed: false, panel_opened: false, reference });
        if index.is_some() {
            reveal(app);
        }
    } else if command(app, json!({"action":"add","kind":kind,"picks":picks})) {
        app.sketch.manual = None;
        app.sketch.awaiting = None;
    }
}

fn reset_document(app: &mut VectorcraftApp) {
    let active = app.session.active();
    let uid = active.map(|s| s.uid);
    let history = active.map(|s| (s.reverts, s.history_restores)).unwrap_or_default();
    if uid != app.sketch.uid {
        app.sketch = SketchUi { uid, history, ..Default::default() };
    } else if history != app.sketch.history {
        app.sketch.history = history;
        app.sketch.dragging = None;
        app.sketch.editor = None;
    }
}
impl SketchUi {
    pub(crate) fn dimension_hint(&self) -> Option<String> {
        let Some(ed) = &self.editor else {
            return self.dimension.map(dimension_tool::DimensionTool::hint);
        };
        match ed.stage {
            Stage::Inline(_) => Some(tl!("Type a value or formula. Return applies it. Esc cancels.").to_string()),
            Stage::Preview | Stage::Place if ed.reference || (matches!(ed.stage, Stage::Place) && ed.typed) => {
                Some(tl!("Click to place the dimension. Esc cancels.").to_string())
            }
            Stage::Preview | Stage::Place => Some(tl!("Click to place the dimension, then type a value. Esc cancels.").to_string()),
            Stage::Panel => None,
        }
    }

    pub(crate) fn menu_key(&self, state: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        self.dimensioning().hash(state);
        self.capture.hash(state);
        self.manual.hash(state);
        self.editor.is_some().hash(state);
    }

    pub(crate) fn relation_inputs(&self) -> (Option<u64>, bool, Option<Vec<Pick>>) {
        (self.uid, self.dimensioning() || self.editor.is_some(), self.manual.clone())
    }

    pub(crate) fn status_hint(&self, status_sets: u64) -> Option<String> {
        if self.hint_status == status_sets { self.dimension_hint() } else { None }
    }

    pub(crate) fn dimensioning(&self) -> bool {
        self.dimension.is_some()
    }

    pub(crate) fn wheel_open(&self) -> bool {
        self.wheel.is_some()
    }

    pub(super) fn marking(&self) -> bool {
        self.dimensioning() || self.wheel_open() || self.editor.as_ref().is_some_and(|ed| !matches!(ed.stage, Stage::Panel))
    }

    pub(crate) fn cancel(&mut self) -> bool {
        if !self.dimensioning() && self.editor.is_none() && self.manual.is_none() && self.dragging.is_none() && self.wheel.is_none() {
            return false;
        }
        self.dimension = None;
        self.editor = None;
        self.manual = None;
        self.awaiting = None;
        self.wheel = None;
        self.dragging = None;
        self.error.clear();
        true
    }
}
// Control alone becomes a secondary press on macOS. Use the exact pair
// at button down so Command, Shift and Option keep their normal gestures.
fn wheel_modifiers(m: egui::Modifiers) -> bool {
    m.mac_cmd && m.ctrl && !m.shift && !m.alt
}

fn wheel_input(app: &mut VectorcraftApp, ui: &Ui, space: &CanvasSpace) -> bool {
    let Some(wheel) = app.sketch.wheel.as_mut() else { return false };
    let (pressed, down, origin, pos) =
        ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.press_origin(), i.pointer.interact_pos()));
    // A menu invocation starts open. A drag measures its direction
    // from the press, even if the drawing area clips the wheel.
    if !app.sketch.capture && !pressed {
        if ui.input(|i| i.key_pressed(egui::Key::Tab)) {
            app.sketch.wheel = None;
            return false;
        }
        if wheel.navigate(ui) {
            if let Some(i) = wheel.selected()
                && let Some(w) = app.sketch.wheel.take()
            {
                w.choose(app, i);
            }
            return true;
        }
    }
    if let Some(p) = pos
        && (pressed || app.sketch.capture || ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO))
    {
        wheel.keyboard = None;
        wheel.pending_click &= p.distance(wheel.origin) < 3.;
        wheel.cursor = p;
    }
    if pressed {
        let Some(at) = origin.or(pos).filter(|at| space.view.rect.contains(*at)) else {
            app.sketch.wheel = None;
            return false;
        };
        app.sketch.capture = true;
        if at.distance(wheel.origin) > 175. {
            app.sketch.wheel = None;
        }
    }
    if app.sketch.capture && !down {
        app.sketch.capture = false;
        if let Some(wheel) = app.sketch.wheel.take() {
            if wheel.pending_click {
                use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
                let p = space.view.to_doc(wheel.origin);
                let view = app.view_info();
                for kind in [PointerKind::Down, PointerKind::Up] {
                    let event = PointerEvent::new(kind, p.x, p.y).with_mods(Mods { cmd: true, ctrl: true, ..Default::default() });
                    if let Err(e) = app.session.pointer(&event, view) {
                        app.status(e.to_string());
                        break;
                    }
                }
            } else if let Some(i) = wheel.selected() {
                wheel.choose(app, i);
            }
        }
    }
    true
}

pub(super) fn intercept(app: &mut VectorcraftApp, ui: &mut Ui, space: &CanvasSpace) -> bool {
    if !app.session.prefs.parametric_relations {
        return false;
    }
    reset_document(app);
    let (pressed, down, origin, pos, cmd, wheel_press, esc) =
        ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.press_origin(),
                i.pointer.interact_pos(),
                i.modifiers.command,
                i.pointer.primary_pressed() && !i.key_down(egui::Key::Space) && i.events.iter().any(|event| {
                    matches!(event,
                        egui::Event::PointerButton {button: egui::PointerButton::Primary, pressed: true, modifiers, ..} if wheel_modifiers(*modifiers)
                    )
                }),
                i.key_pressed(egui::Key::Escape),
            )
        });
    if ui.ctx().current_pass_index() > 0 {
        return app.sketch.capture;
    }
    if (app.sketch.capture || app.sketch.wheel_open()) && !ui.input(|i| i.focused) {
        app.sketch.cancel();
        app.sketch.capture = false;
        return true;
    }
    // The host routes Escape during a captured press before the window's Cancel
    // intent. Keep swallowing the button until release, including a release now.
    if (app.sketch.capture || app.sketch.wheel_open()) && (esc || !craft::ui::runtime::keys::escape_places(ui.ctx()).is_empty()) {
        app.sketch.cancel();
        app.sketch.capture = down;
        return true;
    }
    let Some(st) = app.session.active() else { return false };
    if wheel_press
        && !app.sketch.wheel_open()
        && !esc
        && let Some(at) = origin.or(pos)
        && space.view.rect.contains(at)
        && ui.ctx().layer_id_at(at).is_none_or(|layer| layer == ui.layer_id())
        && can_open_wheel(app)
    {
        let mut wheel = Wheel::new(&st.doc, selected(app), at);
        wheel.pending_click = true;
        app.sketch.wheel = Some(wheel);
    }
    if app.sketch.wheel_open() {
        return wheel_input(app, ui, space);
    }
    if !app.sketch.capture
        && pressed
        && !ui.input(|i| i.key_down(egui::Key::Space))
        && !esc
        && let Some(at) = origin.or(pos)
        && space.view.rect.contains(at)
        && ui.ctx().layer_id_at(at).is_none_or(|id| {
            id == ui.layer_id()
                || (id.id == egui::Id::unique("dimension entry")
                    && app.sketch.editor.as_ref().is_some_and(|e| matches!(e.stage, Stage::Preview | Stage::Place)))
        })
    {
        app.sketch.hint_status = app.ui.status_sets;
        let doc = &st.doc;
        let select = matches!(app.session.tool_id(), "selection" | "directSelection");
        if let Some(mut ed) = app.sketch.editor.take_if(|e| !matches!(e.stage, Stage::Panel)) {
            if (matches!(ed.stage, Stage::Place) && ed.typed) || ed.reference {
                if !ed.submit(app, Some(space.view.to_doc(at + vec2(0., 28.)))) {
                    ed.stage = Stage::Panel;
                    app.sketch.editor = Some(ed);
                    reveal(app);
                }
            } else {
                ed.stage = Stage::Inline(space.view.to_doc(at));
                ed.focus = true;
                app.sketch.editor = Some(ed);
            }
        } else if let Some(tool) = app.sketch.dimension {
            tool.click(app, space, at);
        } else if let Some(picks) = app.sketch.manual.as_mut() {
            let p = space.view.to_doc(at);
            let tol = 8. / space.view.zoom;
            let target = [true, false].into_iter().find_map(|point| {
                let hit = model::hit(doc, p, tol, point, picks)?;
                let mut candidate = picks.clone();
                candidate.push(hit);
                if app.sketch.awaiting.is_none_or(|k| model::choices(doc, &candidate).contains(&k)) { Some(hit) } else { None }
            });
            if let Some(hit) = target
                && picks.len() < 4
            {
                picks.push(hit);
                app.sketch.error.clear();
                if let Some(k) = app.sketch.awaiting.take() {
                    let picks = app.sketch.manual.take().unwrap_or_default();
                    start(app, k, picks, None);
                }
            } else {
                app.sketch.error = tl!("Choose another compatible edge or point.").into()
            }
        } else if select
            && !cmd
            && let Some(&(rect, i)) = app.sketch.labels.iter().find(|(rect, _)| rect.contains(at))
            && let Ok(s) = Sketch::load(doc)
            && let Some(r) = s.rules.get(i)
        {
            let offset = model::label_point(doc, &r.picks)
                .map(|anchor| {
                    let delta = space.view.to_doc(rect.center() + vec2(0., 28.)) - anchor;
                    [delta.x, delta.y]
                })
                .unwrap_or(r.offset);
            app.sketch.dragging = Some((r.clone(), at, offset));
        } else {
            return false;
        }
        app.sketch.capture = true;
    }
    if !app.sketch.capture {
        return false;
    }
    if !down {
        app.sketch.capture = false;
        // Another edit can remove or reorder rules during a captured press.
        // Follow the original rule, cancelling if it was changed or removed.
        if let Some((r, at, offset)) = app.sketch.dragging.take()
            && let Some(pos) = pos
            && let Some(st) = app.session.active()
            && let Ok(s) = Sketch::load(&st.doc)
            && let Some(index) = s.rules.iter().position(|current| current == &r)
        {
            if at.distance(pos) > 3. {
                let d = space.view.to_doc(pos) - space.view.to_doc(at);
                command(app, json!({"action":"offset","index":index,"offset":[offset[0]+d.x,offset[1]+d.y]}));
            } else {
                start(app, r.kind, r.picks, Some(index));
                if let Some(ed) = app.sketch.editor.as_mut().filter(|ed| !ed.reference) {
                    let center = app.sketch.labels.iter().find(|(_, i)| *i == index).map_or(at, |(rect, _)| rect.center());
                    ed.stage = Stage::Inline(space.view.to_doc(center));
                    ed.panel_opened = app.ui.open_panel.as_deref() == Some(PANEL);
                }
            }
        }
        ui.ctx().request_repaint()
    }
    true
}

fn names(picks: &[Pick]) -> String {
    picks.iter().map(|p| p.label()).collect::<Vec<_>>().join("  ·  ")
}
fn formatted(doc: &Document, sketch: &Sketch, r: &model::Rule) -> String {
    let title = r.kind.title(doc, &r.picks);
    let Ok(v) = r.measure(doc) else { return title.to_string() };
    let label = model::display::number(sketch, r.kind, &r.expression, Some(v), r.reference);
    format!("{title}  {label}")
}
fn draw_labels(app: &mut VectorcraftApp, ui: &Ui, space: &CanvasSpace, doc: &Document, sketch: &Sketch) {
    let labels = &mut app.sketch.labels;
    labels.clear();
    if app.sketch.overlays.hidden() {
        return;
    }
    let painter = ui.painter().with_clip_rect(space.view.rect);
    let text = measurements::INK;
    for (i, r) in sketch.rules.iter().enumerate() {
        if app.sketch.editor.as_ref().is_some_and(|ed| ed.index() == Some(i) && matches!(ed.stage, Stage::Inline(_))) {
            continue;
        }
        if !r.kind.dimension()
            || !r.matches_topology(doc)
            || !app.sketch.overlays.visible(overlays::Group::for_kind(r.kind))
            || r.picks.iter().any(|p| !doc.is_visible(p.node))
        {
            continue;
        }
        let Some(p) = model::label_point(doc, &r.picks) else { continue };
        let anchor = space.view.to_screen(p);
        let mut at = if r.offset == [0., 0.] {
            measurements::default_center(space, doc, r, anchor)
        } else {
            space.view.to_screen(p + craft_geom::Vec2::new(r.offset[0], r.offset[1])) - vec2(0., 28.)
        };
        if let Some((ref original, from, offset)) = app.sketch.dragging
            && r == original
            && let Some(now) = ui.input(|x| x.pointer.interact_pos())
        {
            at = space.view.to_screen(p + craft_geom::Vec2::new(offset[0], offset[1])) - vec2(0., 28.) + (now - from)
        }
        let Ok(measured) = r.measure(doc) else { continue };
        let value = model::display::number(sketch, r.kind, &r.expression, Some(measured), r.reference);
        let galley = painter.layout_no_wrap(value, egui::FontId::proportional(14.), text);
        let mut rect = Rect::from_center_size(at, galley.size() + vec2(10., 5.));
        if r.offset == [0., 0.] && app.sketch.dragging.as_ref().is_none_or(|(original, ..)| original != r) {
            while labels.iter().any(|(other, _)| other.expand(2.).intersects(rect)) {
                rect = rect.translate(vec2(0., -rect.height() - 4.))
            }
        }
        if !space.view.rect.intersects(rect) {
            continue;
        }
        measurements::paint(&painter, space, r.guide(doc), anchor, rect);
        measurements::number(&painter, rect.center(), galley);
        labels.push((rect, i));
    }
}
pub(super) fn show(app: &mut VectorcraftApp, ui: &mut Ui, space: &CanvasSpace, canvas: egui::Id) {
    if !app.session.prefs.parametric_relations {
        return;
    }
    reset_document(app);
    let Some(st) = app.session.active() else { return };
    let doc = st.doc.clone();
    let picks = app.sketch.manual.clone().unwrap_or_else(|| model::selection(&st.selection));
    let bounds = space.view.rect;
    let sketch = match Sketch::load(&doc) {
        Ok(data) => data,
        Err(e) => {
            app.sketch.error = e.to_string();
            Sketch::default()
        }
    };
    draw_labels(app, ui, space, &doc, &sketch);
    if app.sketch.overlays.visible(overlays::Group::Relations) && app.sketch.wheel.is_none() {
        marks::show(ui, space, &doc, &sketch, &picks, &app.sketch.labels);
    }
    if let Some(ed) = app.sketch.editor.as_ref().filter(|e| matches!(e.stage, Stage::Preview | Stage::Place))
        && let Some(p) = model::label_point(&doc, &ed.picks)
        && let Some(at) = ui.input(|i| i.pointer.hover_pos()).filter(|p| bounds.contains(*p))
        && ui.ctx().layer_id_at(at).is_none_or(|layer| layer == ui.layer_id())
    {
        let painter = ui.painter().with_clip_rect(bounds);
        let actual = if ed.reference {
            match ed.index().and_then(|i| sketch.rules.get(i)) {
                Some(rule) => rule.measure(&doc).ok(),
                None => model::measure(&doc, ed.kind, &ed.picks).ok(),
            }
        } else {
            None
        };
        let value = model::display::number(&sketch, ed.kind, &ed.field, actual, ed.reference);
        let galley = painter.layout_no_wrap(value, egui::FontId::proportional(14.), measurements::INK);
        let rect = Rect::from_center_size(at, galley.size() + vec2(10., 5.));
        measurements::paint(&painter, space, ed.guide(&doc, &sketch), space.view.to_screen(p), rect);
        measurements::number(&painter, at, galley);
    }
    if let Some(tool) = app.sketch.dimension {
        tool.show(ui, space, &doc, app.sketch.editor.as_ref());
    }
    panel::inline_dimension(app, ui, space, &doc, &sketch);
    if app.sketch.manual.is_some() {
        for &p in &picks {
            if let Some(at) = model::location(&doc, p) {
                ui.painter().circle(space.view.to_screen(at), 5., ui.visuals().selection.bg_fill, ui.visuals().selection.stroke);
            }
        }
    }
    if let Some(kind) = app.sketch.awaiting {
        egui::Area::new(egui::Id::unique("pick second feature"))
            .fixed_pos(bounds.center_top() + vec2(0., 14.))
            .pivot(Align2::CENTER_TOP)
            .movable(false)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    use craft::ui::{contract::Show as _, display::Text};
                    let name = tl!(kind.label());
                    let hint = tl!("Click the next feature   ·   Esc cancels");
                    Text::new(format!("{name}   ·   {hint}")).show(ui);
                    if !app.sketch.error.is_empty() {
                        Text::new(app.sketch.error.clone()).show(ui);
                    }
                });
            });
    }
    if let Some(w) = &app.sketch.wheel
        && let Some(i) = w.paint(ui, app.sketch.capture, bounds, canvas)
        && let Some(wheel) = app.sketch.wheel.take()
    {
        wheel.choose(app, i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Event, Modifiers, PointerButton};
    use vectorcraft_engine::Session;

    fn frame(app: &mut VectorcraftApp, ctx: &Context, cmd: bool, events: Vec<Event>) {
        app.ui_ctx = Some(ctx.clone());
        let modifiers = Modifiers { command: cmd, mac_cmd: cmd, ..Default::default() };
        let events = std::iter::once(Event::ModifiersChanged(modifiers)).chain(events).collect();
        let raw = egui::RawInput { events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(930., 670.))), ..Default::default() };
        let mut output = ctx.run_ui(raw, |ui| super::super::show(app, ui));
        output.textures_delta.clear();
    }
    fn press(pos: Pos2, pressed: bool, cmd: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers { command: cmd, mac_cmd: cmd, ..Default::default() },
        }
    }
    fn app() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.prefs.parametric_relations = true;
        app.run("file.new", json!({"width":500,"height":400})).unwrap();
        app.ui.task_bar = false;
        app.canvas.worker_started = true;
        app.ui.view.smart_guides = false;
        app.ui.view.snap_to_point = false;
        app
    }
    #[test]
    fn parametric_two_pen_lines_select_and_mark_parallel() {
        let mut app = app();
        app.session.prefs.pen_auto_relations = false;
        let ctx = crate::testing::ui_context();
        app.select_tool("pen");
        frame(&mut app, &ctx, false, vec![]);
        let view = app.canvas_view().unwrap();
        let at = |x, y| view.to_screen(craft_geom::Point::new(x, y));
        let click = |app: &mut VectorcraftApp, p| {
            frame(app, &ctx, false, vec![Event::PointerMoved(p)]);
            frame(app, &ctx, false, vec![press(p, true, false)]);
            frame(app, &ctx, false, vec![press(p, false, false)]);
        };
        click(&mut app, at(100., 100.));
        click(&mut app, at(240., 100.));
        app.select_tool("pen");
        click(&mut app, at(130., 200.));
        click(&mut app, at(300., 260.));
        app.select_tool("selection");
        click(&mut app, at(170., 100.));
        let chosen = model::selection(&app.session.active().unwrap().selection);
        assert_eq!(chosen.len(), 1);
        let pos = at(335., 280.);
        frame(&mut app, &ctx, false, vec![Event::PointerMoved(pos)]);
        app.run("sketch.wheel", json!({})).unwrap();
        let origin = app.sketch.wheel.as_ref().unwrap().origin;
        let up = origin - vec2(0., 80.);
        frame(&mut app, &ctx, false, vec![press(origin, true, false)]);
        frame(&mut app, &ctx, false, vec![Event::PointerMoved(up)]);
        assert_eq!(app.sketch.wheel.as_ref().unwrap().selected(), Some(0));
        frame(&mut app, &ctx, false, vec![press(up, false, false)]);
        let doc = &app.session.active().unwrap().doc;
        let s = Sketch::load(doc).unwrap();
        assert_eq!(s.rules.len(), 1, "{} {:?}", app.sketch.error, app.sketch.awaiting);
        let r = &s.rules[0];
        assert_eq!(r.kind, Parallel);
        assert!(model::measure(doc, Angle, &r.picks).unwrap() < 1e-5);
        app.run("edit.undo", json!({})).unwrap();
        assert!(!Sketch::present(&app.session.active().unwrap().doc));
    }
    #[test]
    fn parametric_wheel_accepts_a_click_from_either_arrow() {
        for tool in ["selection", "directSelection"] {
            let mut app = app();
            let ctx = crate::testing::ui_context();
            app.run("path.create", json!({"d":"M60 150 L340 150"})).unwrap();
            app.run("path.create", json!({"d":"M80 210 L320 280"})).unwrap();
            app.run("select.none", json!({})).unwrap();
            app.select_tool(tool);
            frame(&mut app, &ctx, false, vec![]);
            frame(&mut app, &ctx, false, vec![]);
            let at = app.canvas_view().unwrap().to_screen(craft_geom::Point::new(200., 150.));
            frame(&mut app, &ctx, false, vec![Event::PointerMoved(at)]);
            frame(&mut app, &ctx, false, vec![press(at, true, false)]);
            frame(&mut app, &ctx, false, vec![press(at, false, false)]);
            let picks = selected(&app);
            assert!(available(&app).contains(&Parallel), "{tool}: {picks:?}");
            app.run("sketch.wheel", json!({})).unwrap();
            let up = app.sketch.wheel.as_ref().unwrap().origin - vec2(0., 62.);
            frame(&mut app, &ctx, false, vec![Event::PointerMoved(up)]);
            assert_eq!(app.sketch.wheel.as_ref().unwrap().selected(), Some(0));
            frame(&mut app, &ctx, false, vec![press(up, true, false)]);
            frame(&mut app, &ctx, false, vec![press(up, false, false)]);
            let doc = &app.session.active().unwrap().doc;
            let sketch = Sketch::load(doc).unwrap();
            assert_eq!(sketch.rules.len(), 1, "{tool}: {:?}", app.sketch.error);
            assert_eq!(sketch.rules[0].kind, Parallel);
            assert!(model::measure(doc, Angle, &sketch.rules[0].picks).unwrap() < 1e-5);
            assert_eq!(app.session.tool_id(), tool);
        }
    }

    #[test]
    fn parametric_object_menu_respects_selection_and_undo() {
        use crate::tests::panel_harness::Panel;
        let mut app = app();
        let a = app.run("path.create", json!({"d":"M60 150 L340 150"})).unwrap()["id"].clone();
        app.run("path.create", json!({"d":"M80 210 L320 280"})).unwrap();
        app.select_tool("selection");
        app.run("select.all", json!({})).unwrap();
        let mut menu = Panel::in_window_menu(app, |app, ui| {
            crate::menus::model::refresh(app, ui.ctx());
            craft::menu::MenuBarUi::new(&app.menus.laid).show(ui);
        });
        menu.room(vec2(1200., 900.)).frame();
        menu.click("Object");
        menu.hover("Relations");
        menu.frame();
        assert!(menu.menu_item_enabled("Parallel"));
        assert!(!menu.menu_item_enabled("Coincident"));
        menu.click_menu_item("Parallel");
        {
            let mut app = menu.app();
            let s = Sketch::load(&app.session.active().unwrap().doc).unwrap();
            assert_eq!(s.rules.len(), 1);
            assert_eq!(s.rules[0].kind, Parallel);
            app.run("edit.undo", json!({})).unwrap();
            app.run("select.set", json!({"ids":[a]})).unwrap();
        }
        menu.frame();
        menu.click("Object");
        menu.hover("Dimensions");
        menu.frame();
        assert!(menu.menu_item_enabled("Distance"));
        assert!(!menu.menu_item_enabled("Diameter"));
        menu.click_menu_item("Distance");
        assert_eq!(menu.app().sketch.editor.as_ref().unwrap().kind, Distance);
    }

    #[test]
    fn parametric_properties_relation_tile_runs_the_selected_rule() {
        use crate::tests::panel_harness::Panel;
        let mut app = app();
        app.run("path.create", json!({"d":"M60 150 L340 150"})).unwrap();
        app.run("path.create", json!({"d":"M80 210 L320 280"})).unwrap();
        app.select_tool("selection");
        app.run("select.all", json!({})).unwrap();
        let mut properties = Panel::new(app, |app, ui| {
            crate::menus::model::refresh(app, ui.ctx());
            crate::panels::properties::show(app, ui);
        });
        assert!(properties.enabled("Perpendicular"));
        assert_eq!(properties.count_named("Coincident"), 0);
        properties.click("Perpendicular");
        let mut app = properties.app();
        let doc = &app.session.active().unwrap().doc;
        let s = Sketch::load(doc).unwrap();
        assert_eq!(s.rules.len(), 1);
        assert_eq!(s.rules[0].kind, Perpendicular);
        app.run("edit.undo", json!({})).unwrap();
        assert!(!Sketch::present(&app.session.active().unwrap().doc));
    }

    #[test]
    fn parametric_window_control_command_drag_opens_and_escape_cancels_the_wheel() {
        let mut app = app();
        let ctx = crate::testing::ui_context();
        app.run("path.create", json!({"d":"M60 150 L340 150"})).unwrap();
        app.run("path.create", json!({"d":"M80 210 L320 280"})).unwrap();
        app.select_tool("selection");
        app.run("select.none", json!({})).unwrap();
        let pass = |app: &mut VectorcraftApp, cmd, mut events: Vec<Event>| {
            events.insert(0, Event::ModifiersChanged(Modifiers { command: cmd, mac_cmd: cmd, ..Default::default() }));
            crate::testing::app_frame(
                app,
                &ctx,
                egui::RawInput { events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1360., 1000.))), ..Default::default() },
            );
        };
        for _ in 0..4 {
            pass(&mut app, false, vec![]);
        }
        let at = app.canvas_view().unwrap().to_screen(craft_geom::Point::new(200., 150.));
        pass(&mut app, false, vec![Event::PointerMoved(at)]);
        pass(&mut app, false, vec![press(at, true, false)]);
        pass(&mut app, false, vec![press(at, false, false)]);
        assert!(available(&app).contains(&Parallel), "{:?} at {at:?}", selected(&app));
        let open = |app: &mut VectorcraftApp| {
            let mods = Modifiers { ctrl: true, command: true, mac_cmd: true, ..Default::default() };
            pass(
                app,
                true,
                vec![Event::ModifiersChanged(mods), Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: mods }],
            );
            assert!(app.sketch.wheel.as_ref().is_some_and(|w| w.pending_click));
        };
        open(&mut app);
        let center = app.sketch.wheel.as_ref().unwrap().origin;
        assert_eq!(center, at);
        let target = center - vec2(0., 100.);
        pass(&mut app, false, vec![Event::PointerMoved(target)]);
        assert_eq!(app.sketch.wheel.as_ref().unwrap().selected(), Some(0));
        pass(&mut app, false, vec![press(target, false, false)]);
        assert_eq!(Sketch::load(&app.session.active().unwrap().doc).unwrap().rules[0].kind, Parallel);
        app.run("edit.undo", json!({})).unwrap();
        pass(&mut app, false, vec![Event::PointerMoved(at)]);
        open(&mut app);
        pass(&mut app, false, vec![Event::PointerMoved(target)]);
        assert!(app.sketch.wheel_open());
        let escape = |pressed| Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
        pass(&mut app, false, vec![escape(true), escape(false)]);
        assert!(app.sketch.wheel.is_none());
        pass(&mut app, false, vec![press(target, false, false)]);
        assert!(!Sketch::present(&app.session.active().unwrap().doc));
        assert!(available(&app).contains(&Parallel));
        app.run("sketch.choose", json!({"kind":"distance"})).unwrap();
        for _ in 0..3 {
            pass(&mut app, false, vec![]);
        }
        assert_eq!(app.sketch.editor.as_ref().unwrap().kind, Distance);
    }

    #[test]
    fn parametric_wheel_only_uses_the_exact_two_modifier_drag() {
        for mask in 0..16 {
            let m = Modifiers { ctrl: mask & 1 != 0, mac_cmd: mask & 2 != 0, command: mask & 2 != 0, shift: mask & 4 != 0, alt: mask & 8 != 0 };
            assert_eq!(wheel_modifiers(m), mask == 3, "{m:?}");
        }
        assert!(!wheel_modifiers(Modifiers { ctrl: true, command: true, ..Default::default() }));
    }

    #[test]
    fn parametric_command_drag_and_click_stay_with_the_native_selection_tools() {
        let mut app = app();
        let ctx = crate::testing::ui_context();
        let id = app.run("path.create", json!({"d":"M60 80 L220 80"})).unwrap()["id"].as_u64().unwrap();
        app.select_tool("selection");
        app.run("select.set", json!({"ids":[id]})).unwrap();
        frame(&mut app, &ctx, false, vec![]);
        let pos = app.canvas_view().unwrap().to_screen(craft_geom::Point::new(260., 230.));
        frame(&mut app, &ctx, true, vec![Event::PointerMoved(pos), press(pos, true, true)]);
        assert!(!app.sketch.capture && !app.sketch.wheel_open());
        let target = pos - vec2(0., 60.);
        frame(&mut app, &ctx, true, vec![Event::PointerMoved(target)]);
        assert!(!app.sketch.capture && !app.sketch.wheel_open());
        frame(&mut app, &ctx, true, vec![press(target, false, true)]);
        assert!(!app.sketch.capture && !Sketch::present(&app.session.active().unwrap().doc));
        assert!(selected(&app).is_empty());
        frame(&mut app, &ctx, false, vec![]);
        frame(&mut app, &ctx, true, vec![Event::PointerMoved(pos), press(pos, true, true)]);
        frame(&mut app, &ctx, true, vec![press(pos, false, true)]);
        assert!(app.session.behind_armed());
    }

    fn key(key: egui::Key) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }
    }

    // Use the real window routing for keyboard input and cancellation.
    fn entry_frame(app: &mut VectorcraftApp, ctx: &Context, events: Vec<Event>) {
        crate::testing::app_frame(
            app,
            ctx,
            egui::RawInput { events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1360., 1000.))), ..Default::default() },
        );
    }

    #[test]
    fn parametric_keyboard_wheel_navigates_applies_and_cancels_without_a_pointer() {
        let mut app = app();
        let ctx = crate::testing::ui_context();
        app.select_tool("selection");
        let a = app.run("path.create", json!({"d":"M60 150L340 150"})).unwrap()["id"].clone();
        let b = app.run("path.create", json!({"d":"M80 210L320 280"})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids":[a,b]})).unwrap();
        for _ in 0..3 {
            entry_frame(&mut app, &ctx, vec![]);
        }
        let before = app.session.active().unwrap().doc.clone();
        app.run("sketch.wheel", json!({})).unwrap();
        entry_frame(&mut app, &ctx, vec![]);
        entry_frame(&mut app, &ctx, vec![key(egui::Key::ArrowRight)]);
        assert_eq!(app.sketch.wheel.as_ref().unwrap().selected(), Some(1));
        entry_frame(&mut app, &ctx, vec![key(egui::Key::Escape)]);
        assert!(!app.sketch.wheel_open());
        assert_eq!(before, app.session.active().unwrap().doc);
        app.run("sketch.wheel", json!({})).unwrap();
        entry_frame(&mut app, &ctx, vec![]);
        entry_frame(&mut app, &ctx, vec![key(egui::Key::Enter)]);
        assert!(!app.sketch.wheel_open());
        assert_eq!(Sketch::load(&app.session.active().unwrap().doc).unwrap().rules[0].kind, Parallel);
    }

    #[test]
    fn parametric_tool_switch_abandons_drafts_and_pending_picks() {
        for kind in ["distance", "parallel"] {
            let mut app = app();
            app.select_tool("selection");
            app.run("path.create", json!({"d":"M60 150L340 150"})).unwrap();
            app.run("sketch.choose", json!({"kind":kind})).unwrap();
            assert!(app.sketch.editor.is_some() || app.sketch.awaiting.is_some());
            app.try_select_tool("pen").unwrap();
            assert!(app.sketch.editor.is_none() && app.sketch.awaiting.is_none() && app.sketch.manual.is_none());
        }
    }

    #[test]
    fn parametric_dimension_leaves_space_drag_and_new_status_messages_to_the_host() {
        let mut app = app();
        let ctx = crate::testing::ui_context();
        app.run("path.create", json!({"d":"M60 150L340 150"})).unwrap();
        app.select_tool("selection");
        for _ in 0..3 {
            entry_frame(&mut app, &ctx, vec![]);
        }
        app.run("sketch.dimension", json!({})).unwrap();
        assert!(relation_tiles(&app).is_empty());
        let at = app.canvas_view().unwrap().to_screen(craft_geom::Point::new(200., 150.));
        entry_frame(&mut app, &ctx, vec![key(egui::Key::Space), Event::PointerMoved(at), press(at, true, false)]);
        assert!(!app.sketch.capture && app.sketch.editor.is_none());
        entry_frame(&mut app, &ctx, vec![Event::PointerMoved(at + vec2(25., 45.))]);
        entry_frame(&mut app, &ctx, vec![press(at + vec2(25., 45.), false, false)]);
        assert_ne!(at, app.canvas_view().unwrap().to_screen(craft_geom::Point::new(200., 150.)));
        assert!(app.sketch.dimensioning());
        app.status("Zoom out of range");
        assert_eq!(crate::chrome::status_message(&app), "Zoom out of range");
    }

    fn click_canvas(app: &mut VectorcraftApp, ctx: &Context, at: Pos2) {
        entry_frame(app, ctx, vec![Event::PointerMoved(at), press(at, true, false)]);
        entry_frame(app, ctx, vec![press(at, false, false)]);
        assert!(matches!(app.sketch.editor.as_ref().map(|ed| ed.stage), Some(Stage::Inline(_))), "expected a canvas field at {at:?}");
    }

    #[test]
    fn parametric_dimension_tool_repeats_from_line_to_endpoints_then_escapes() {
        let mut app = app();
        let ctx = crate::testing::ui_context();
        let id = app.run("path.create", json!({"d":"M60 80 L220 80"})).unwrap()["id"].clone();
        app.run("path.create", json!({"d":"M60 250 L240 250"})).unwrap();
        app.run("select.set", json!({"ids":[id]})).unwrap();
        app.select_tool("pen");
        for _ in 0..4 {
            entry_frame(&mut app, &ctx, vec![]);
        }
        app.run("sketch.dimension", json!({})).unwrap();
        entry_frame(&mut app, &ctx, vec![]);
        let view = app.canvas_view().unwrap();
        let pt = |x, y| view.to_screen(craft_geom::Point::new(x, y));
        let click = |app: &mut VectorcraftApp, x, y| {
            let at = pt(x, y);
            entry_frame(app, &ctx, vec![Event::PointerMoved(at), press(at, true, false)]);
            entry_frame(app, &ctx, vec![press(at, false, false)]);
        };
        let accept = |app: &mut VectorcraftApp, text: &str| {
            entry_frame(app, &ctx, vec![Event::Text(text.into())]);
            entry_frame(app, &ctx, vec![key(egui::Key::Enter)]);
            entry_frame(
                app,
                &ctx,
                vec![Event::Key { key: egui::Key::Enter, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE }],
            );
        };
        // Escape exits even if the user only picked the first point or
        // is previewing an unplaced dimension. A new activation starts clean.
        for x in [60., 140.] {
            click(&mut app, x, 80.);
            assert_eq!(app.sketch.editor.is_some(), x == 140.);
            entry_frame(&mut app, &ctx, vec![key(egui::Key::Escape)]);
            entry_frame(
                &mut app,
                &ctx,
                vec![Event::Key { key: egui::Key::Escape, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE }],
            );
            assert!(!app.sketch.dimensioning() && app.sketch.editor.is_none());
            app.run("sketch.dimension", json!({})).unwrap();
        }
        click(&mut app, 140., 80.);
        click_canvas(&mut app, &ctx, pt(140., 45.));
        accept(&mut app, "3 in");
        let inspect = |app: &mut VectorcraftApp| app.run("parametric.inspect", json!({})).unwrap();
        let one = inspect(&mut app);
        assert!((one["measurements"][0].as_f64().unwrap() - 216.).abs() < 1e-5);
        click(&mut app, 60., 250.);
        // A miss, or clicking the first vertex again, cannot place a dimension.
        click(&mut app, 60., 250.);
        click(&mut app, 160., 330.);
        assert!(app.sketch.editor.is_none());
        click(&mut app, 240., 250.);
        click_canvas(&mut app, &ctx, pt(160., 300.));
        accept(&mut app, "200 px");
        let two = inspect(&mut app);
        assert_eq!(two["sketch"]["rules"][1]["picks"].as_array().unwrap().len(), 2);
        assert!((two["measurements"][1].as_f64().unwrap() - 200.).abs() < 1e-5);
        click(&mut app, 145., 80.);
        click_canvas(&mut app, &ctx, pt(100., 110.));
        entry_frame(&mut app, &ctx, vec![Event::Text("123".into())]);
        entry_frame(&mut app, &ctx, vec![key(egui::Key::Escape)]);
        entry_frame(&mut app, &ctx, vec![]);
        assert_eq!(inspect(&mut app)["sketch"], two["sketch"]);
        click(&mut app, 155., 80.);
        assert!(app.sketch.editor.is_none());
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(inspect(&mut app)["sketch"], one["sketch"]);
    }

    #[test]
    fn parametric_click_then_type_places_the_solved_length_in_one_edit() {
        let mut app = app();
        let ctx = crate::testing::ui_context();
        let id = app.run("path.create", json!({"d":"M60 80 L220 80"})).unwrap()["id"].as_u64().unwrap();
        app.select_tool("selection");
        app.run("select.set", json!({"ids":[id]})).unwrap();
        for _ in 0..4 {
            entry_frame(&mut app, &ctx, vec![]);
        }
        app.run("sketch.choose", json!({"kind":"distance"})).unwrap();
        let dest = app.canvas_view().unwrap().to_screen(craft_geom::Point::new(120., 165.));
        click_canvas(&mut app, &ctx, dest);
        assert!(!Sketch::present(&app.session.active().unwrap().doc));
        entry_frame(&mut app, &ctx, vec![Event::Text("3.000 in".into())]);
        assert_eq!(app.sketch.editor.as_ref().unwrap().field, "3.000 in");
        entry_frame(&mut app, &ctx, vec![key(egui::Key::Enter)]);
        entry_frame(&mut app, &ctx, vec![]);
        let pick = Pick::object(vectorcraft_doc::NodeId(id));
        let length = |app: &VectorcraftApp| model::measure(&app.session.active().unwrap().doc, Distance, &[pick]).unwrap();
        assert!(app.sketch.editor.is_none(), "{}", app.sketch.error);
        assert!((length(&app) - 216.).abs() < 1e-5);
        assert!(app.sketch.labels[0].0.center().distance(dest) < 0.1);
        app.run("edit.undo", json!({})).unwrap();
        assert!((length(&app) - 160.).abs() < 1e-5);
        assert!(!Sketch::present(&app.session.active().unwrap().doc));
    }

    #[test]
    fn parametric_two_points_inline_retry_and_escape_leave_no_partial_rule() {
        let mut app = app();
        let ctx = crate::testing::ui_context();
        let id = app.run("path.create", json!({"d":"M60 80 L120 160 L260 200"})).unwrap()["id"].as_u64().unwrap();
        app.select_tool("directSelection");
        app.run("select.anchors", json!({"id":id,"anchors":[[0,0],[0,2]],"mode":"set"})).unwrap();
        for _ in 0..4 {
            entry_frame(&mut app, &ctx, vec![]);
        }
        let picks = selected(&app);
        assert_eq!(picks.len(), 2);
        let dest = app.canvas_view().unwrap().to_screen(craft_geom::Point::new(210., 80.));
        for attempt in ["bad_input", "180 px"] {
            app.run("sketch.choose", json!({"kind":"distance"})).unwrap();
            click_canvas(&mut app, &ctx, dest);
            entry_frame(&mut app, &ctx, vec![Event::Text(attempt.into())]);
            entry_frame(&mut app, &ctx, vec![key(egui::Key::Enter)]);
            entry_frame(&mut app, &ctx, vec![]);
            if attempt == "bad_input" {
                assert!(!app.sketch.error.is_empty());
                assert!(!Sketch::present(&app.session.active().unwrap().doc));
                entry_frame(&mut app, &ctx, vec![key(egui::Key::Escape)]);
                assert!(app.sketch.editor.is_none());
                assert!(app.sketch.error.is_empty());
                assert_eq!(selected(&app), picks);
            }
        }
        let doc = &app.session.active().unwrap().doc;
        let s = Sketch::load(doc).unwrap();
        assert_eq!(s.rules.len(), 1, "{}", app.sketch.error);
        assert_eq!(s.rules[0].picks, picks);
        assert!((model::measure(doc, Distance, &picks).unwrap() - 180.).abs() < 1e-5);
    }

    #[test]
    fn parametric_panel_places_typed_dimension_and_undo_restores_length() {
        use crate::tests::panel_harness::Panel;
        fn click(app: &mut VectorcraftApp, ctx: &Context, at: Pos2) {
            frame(app, ctx, false, vec![Event::PointerMoved(at)]);
            frame(app, ctx, false, vec![press(at, true, false)]);
            frame(app, ctx, false, vec![press(at, false, false)]);
        }
        let mut app = app();
        let ctx = crate::testing::ui_context();
        let id = app.run("path.create", json!({"d":"M60 80 L220 80"})).unwrap()["id"].as_u64().unwrap();
        app.select_tool("selection");
        app.run("select.set", json!({"ids":[id]})).unwrap();
        app.run("sketch.panel", json!({})).unwrap();
        assert!(crate::panel_docking::visible(&app, PANEL));
        let mut panel = Panel::new(app, show_panel);
        panel.room(vec2(320., 720.)).frame();
        panel.click("Distance");
        panel.frame();
        panel.type_text("3 in");
        panel.click("Place on canvas");
        let mut app = panel.app();
        assert_eq!(app.sketch.editor.as_ref().unwrap().field, "3 in");
        frame(&mut app, &ctx, false, vec![]);
        let dest = app.canvas_view().unwrap().to_screen(craft_geom::Point::new(120., 165.));
        click(&mut app, &ctx, dest);
        let pick = Pick::object(vectorcraft_doc::NodeId(id));
        let size = |app: &VectorcraftApp| model::measure(&app.session.active().unwrap().doc, Distance, &[pick]).unwrap();
        frame(&mut app, &ctx, false, vec![]);
        assert!(app.sketch.labels[0].0.center().distance(dest) < 0.1);
        assert!((size(&app) - 216.).abs() < 1e-5, "{}  {}", size(&app), app.sketch.error);
        app.run("edit.undo", json!({})).unwrap();
        assert!((size(&app) - 160.).abs() < 1e-5);
    }

    #[test]
    fn parametric_panel_toggles_auto_relations_and_edits_parameter() {
        use crate::tests::panel_harness::Panel;
        let mut app = app();
        app.session.prefs.pen_auto_relations = false;
        app.run("sketch.panel", json!({})).unwrap();
        let mut panel = Panel::new(app, show_panel);
        panel.room(vec2(320., 720.)).frame();
        panel.click("Auto Relations");
        assert!(panel.app().session.prefs.pen_auto_relations);
        panel.app().run("sketch.autoRelations", json!({})).unwrap();
        assert!(!panel.app().session.prefs.pen_auto_relations);
        panel.type_into("Name", "span");
        panel.type_into("Formula", "120 pt");
        panel.click("Set parameter");
        let app = panel.app();
        let sketch = Sketch::load(&app.session.active().unwrap().doc).unwrap();
        assert_eq!(sketch.parameters["span"], "120 pt");
    }

    #[test]
    fn hidden_measurements_have_no_hit_targets_even_while_dimensioning() {
        let mut app = app();
        let ctx = crate::testing::ui_context();
        let a = app.run("path.create", json!({"d":"M60 80 L220 80"})).unwrap()["id"].as_u64().unwrap();
        let p = Pick::object(vectorcraft_doc::NodeId(a));
        frame(&mut app, &ctx, false, vec![]);
        assert!(command(&mut app, json!({"action":"add","kind":Distance,"picks":[p],"expression":"200"})));
        frame(&mut app, &ctx, false, vec![]);
        assert_eq!(app.sketch.labels.len(), 1);
        app.sketch.overlays.set(overlays::Group::Linear, false);
        frame(&mut app, &ctx, false, vec![]);
        assert!(app.sketch.labels.is_empty());
        app.sketch.overlays.set(overlays::Group::Linear, true);
        app.sketch.overlays.toggle_all();
        app.run("sketch.dimension", json!({})).unwrap();
        frame(&mut app, &ctx, false, vec![]);
        assert!(app.sketch.dimensioning());
        assert!(app.sketch.labels.is_empty());
        app.sketch.overlays.toggle_all();
        frame(&mut app, &ctx, false, vec![]);
        assert_eq!(app.sketch.labels.len(), 1);
    }

    #[test]
    fn a_saved_dimension_changed_by_automation_cannot_be_overwritten_by_a_stale_editor() {
        use crate::tests::panel_harness::Panel;
        for (expression, reference, stage) in [("120", false, Stage::Inline(craft_geom::Point::new(60., 40.))), ("100", true, Stage::Panel)] {
            let mut app = app();
            let id = app.run("path.create", json!({"d":"M10 20 L110 20"})).unwrap()["id"].as_u64().unwrap();
            let line = Pick::object(vectorcraft_doc::NodeId(id));
            assert!(command(&mut app, json!({"action":"add","kind":Distance,"picks":[line],"expression":"100"})));
            reset_document(&mut app);
            start(&mut app, Distance, vec![line], Some(0));
            let mut ed = app.sketch.editor.take().unwrap();
            ed.stage = stage;
            ed.field = "140".into();
            app.run("parametric.edit", json!({"action":"update","index":0,"expression":expression,"reference":reference})).unwrap();
            let before = app.run("parametric.inspect", json!({})).unwrap();
            assert!(!ed.submit(&mut app, None));
            assert!(!app.sketch.error.is_empty());
            assert_eq!(app.run("parametric.inspect", json!({})).unwrap(), before);
            let doc = &app.session.active().unwrap().doc;
            assert!((model::measure(doc, Distance, &[line]).unwrap() - if reference { 100. } else { 120. }).abs() < 1e-6);

            // Even without a submit, the next frame must dismiss the stale field.
            app.sketch.error.clear();
            app.sketch.editor = Some(ed);
            if matches!(stage, Stage::Inline(_)) {
                frame(&mut app, &crate::testing::ui_context(), false, vec![]);
                assert!(app.sketch.editor.is_none() && !app.sketch.error.is_empty());
            } else {
                let mut panel = Panel::new(app, show_panel);
                panel.room(vec2(320., 720.)).frame();
                let app = panel.app();
                assert!(app.sketch.editor.is_none() && !app.sketch.error.is_empty());
            }
        }
    }

    #[test]
    fn replacing_a_dimension_with_an_identical_one_drops_the_old_draft() {
        let mut app = app();
        let id = app.run("path.create", json!({"d":"M10 20 L110 20"})).unwrap()["id"].as_u64().unwrap();
        let line = Pick::object(vectorcraft_doc::NodeId(id));
        let add = json!({"action":"add","kind":Distance,"picks":[line],"expression":"100"});
        assert!(command(&mut app, add.clone()));
        reset_document(&mut app);
        start(&mut app, Distance, vec![line], Some(0));
        let mut ed = app.sketch.editor.take().unwrap();
        ed.field = "140".into();
        app.run("parametric.edit", json!({"action":"remove","index":0})).unwrap();
        app.run("parametric.edit", add).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        assert!(!ed.submit(&mut app, None));
        assert_eq!(before, app.session.active().unwrap().doc);
    }

    #[test]
    fn undo_and_recreate_cannot_redirect_a_captured_dimension_drag() {
        let mut app = app();
        let ctx = crate::testing::ui_context();
        let id = app.run("path.create", json!({"d":"M60 85 L220 85"})).unwrap()["id"].as_u64().unwrap();
        let line = Pick::object(vectorcraft_doc::NodeId(id));
        let add = json!({"action":"add","kind":Distance,"picks":[line],"expression":"160"});
        assert!(command(&mut app, add.clone()));
        frame(&mut app, &ctx, false, vec![]);
        let at = app.sketch.labels[0].0.center();
        frame(&mut app, &ctx, false, vec![Event::PointerMoved(at), press(at, true, false)]);
        assert!(app.sketch.dragging.is_some());
        app.run("edit.undo", json!({})).unwrap();
        app.run("parametric.edit", add).unwrap();
        let dest = at + vec2(18., 20.);
        frame(&mut app, &ctx, false, vec![Event::PointerMoved(dest)]);
        frame(&mut app, &ctx, false, vec![press(dest, false, false)]);
        let sketch = Sketch::load(&app.session.active().unwrap().doc).unwrap();
        assert_eq!(sketch.rules[0].offset, [0., 0.]);
        assert!(app.sketch.dragging.is_none());
    }

    #[test]
    fn converting_a_reversed_reference_keeps_the_original_signed_value() {
        let mut app = app();
        let id = app.run("path.create", json!({"d":"M10 20 L70 20"})).unwrap()["id"].as_u64().unwrap();
        let a = Pick::object(vectorcraft_doc::NodeId(id));
        assert!(command(&mut app, json!({"action":"add","kind":DistanceX,"picks":[a],"reference":true})));
        app.run("path.reverse", json!({"ids":[id]})).unwrap();
        start(&mut app, DistanceX, vec![a], Some(0));
        let mut ed = app.sketch.editor.take().unwrap();
        assert_eq!(ed.field, "60");
        ed.reference = false;
        assert!(ed.submit(&mut app, None));
        let doc = &app.session.active().unwrap().doc;
        assert_eq!(model::measure(doc, DistanceX, &[a]).unwrap(), -60.);
    }

    #[test]
    fn removing_an_earlier_rule_during_a_drag_cannot_move_another_label() {
        let mut app = app();
        let ctx = crate::testing::ui_context();
        app.select_tool("selection");
        for y in [85, 190, 300] {
            let id = app.run("path.create", json!({"d":format!("M60 {y} L220 {y}")})).unwrap()["id"].as_u64().unwrap();
            let a = Pick::object(vectorcraft_doc::NodeId(id));
            assert!(command(&mut app, json!({"action":"add","kind":Distance,"picks":[a],"expression":"160"})));
        }
        frame(&mut app, &ctx, false, vec![]);
        let pos = app.sketch.labels[1].0.center();
        let dest = pos + vec2(18., 20.);
        frame(&mut app, &ctx, false, vec![Event::PointerMoved(pos), press(pos, true, false)]);
        assert!(app.sketch.dragging.is_some());
        app.run("parametric.edit", json!({"action":"remove","index":0})).unwrap();
        frame(&mut app, &ctx, false, vec![Event::PointerMoved(dest)]);
        frame(&mut app, &ctx, false, vec![press(dest, false, false)]);
        let s = Sketch::load(&app.session.active().unwrap().doc).unwrap();
        assert_eq!(s.rules.len(), 2);
        assert_ne!(s.rules[0].offset, [0., 0.]);
        assert_eq!(s.rules[1].offset, [0., 0.]);
        assert!(app.sketch.dragging.is_none());
    }

    #[test]
    fn parametric_point_and_line_wheel_and_dimension_labels() {
        let mut app = app();
        let ctx = crate::testing::ui_context();
        let a = app.run("path.create", json!({"d":"M60 80 L220 80"})).unwrap()["id"].as_u64().unwrap();
        let b = app.run("path.create", json!({"d":"M130 190 L320 250"})).unwrap()["id"].as_u64().unwrap();
        app.select_tool("selection");
        frame(&mut app, &ctx, false, vec![]);
        let a = Pick::object(vectorcraft_doc::NodeId(a));
        let b = Pick { part: Part::Anchor(0), ..Pick::object(vectorcraft_doc::NodeId(b)) };
        let w = Wheel::new(&app.session.active().unwrap().doc, vec![a, b], Pos2::ZERO);
        assert_eq!(w.items[0], Coincident);
        assert!(!w.items.contains(&Parallel));
        start(&mut app, Coincident, vec![a, b], None);
        assert!(command(&mut app, json!({"action":"add","kind":Distance,"picks":[a],"expression":"200"})));
        frame(&mut app, &ctx, false, vec![]);
        let pos = app.sketch.labels[0].0.center();
        let dest = pos + vec2(15., 22.);
        frame(&mut app, &ctx, false, vec![Event::PointerMoved(pos), press(pos, true, false)]);
        frame(&mut app, &ctx, false, vec![Event::PointerMoved(dest)]);
        frame(&mut app, &ctx, false, vec![press(dest, false, false)]);
        let s = Sketch::load(&app.session.active().unwrap().doc).unwrap();
        assert_ne!(s.rules[1].offset, [0., 0.]);
        frame(&mut app, &ctx, false, vec![press(dest, true, false)]);
        frame(&mut app, &ctx, false, vec![press(dest, false, false)]);
        assert!(crate::panel_docking::visible(&app, PANEL));
        assert_eq!(app.sketch.editor.as_ref().unwrap().field, "200");
    }
}
