//! The color field that takes picked colors in place of the art. A panel with color fields of its own makes one active
//! ([`activate`]) while the person works in it. The Swatch Strip and the Swatches panel then give a clicked swatch to
//! that field ([`take_swatch`]) instead of painting the selection, and the field's eyedropper samples the canvas or,
//! when its press is let go outside the window, the screen. A solid color or None dragged from a panel sets the field it
//! is dropped on ([`take_drop`]), whether or not that field is active.
//!
//! A field stops being active when it is no longer shown, another document becomes active, or a press lands outside
//! its active areas. The release that ends a pick in the document, a color that the field takes from a panel and OK in
//! its Color Picker turn the eyedropper off. Escape turns off an armed eyedropper first, then ends the field. An
//! eyedropper that turns off without its button is announced. Picking a color records no undo step.

use craft::color_ui::ui::ScreenPickGesture;
use craft::keymap::{Chord, Key};
use craft::theme::Srgba;
use craft::ui::contract::{Politeness, announce};
use craft::ui::runtime::keys;
use craft_geom::Point;
use egui::{Context, Event, LayerId, Pos2, Rect, Ui, ViewportId};
use serde_json::Value;
use vectorcraft_color::recolor::ColorKey;
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{BlendMode, Color, Paint, cms};
use vectorcraft_doc::hit::{HitKind, HitOptions, hit_test_visible};
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeKind};
use vectorcraft_engine::swatch_state::SwatchEdit;

use crate::VectorcraftApp;
use crate::panel_drag::PanelDrag;
use crate::panels::swatches::follow;
use crate::panels::{search_replace, srgba};

/// How far a channel of a sampled color can be from the art's own color, from rounding to 8 bits and blending.
const SAMPLE_SLACK: f32 = 2.0 / 255.0;

/// A color field that can take picked colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ColorField {
    /// The color of the condition `row` in the Advanced Search & Replace panel, or with `replace` the panel's Replace
    /// color.
    SearchReplace { row: u64, replace: bool },
}

/// A color as it was picked: a swatch of a document, or a color in its own model.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ColorPick {
    paint: Paint,
    swatch: Option<PickedSwatch>,
}

/// The swatch a pick names.
#[derive(Clone, Debug, PartialEq)]
struct PickedSwatch {
    /// The uid of the document that has the swatch.
    document: u64,
    name: String,
    /// A tint other than the swatch's own, from 0 to 1.
    tint: Option<f32>,
}

impl ColorPick {
    /// No paint.
    pub(crate) fn none() -> Self {
        ColorPick { paint: Paint::None, swatch: None }
    }

    /// A solid color in its own model.
    pub(crate) fn color(color: Color) -> Self {
        ColorPick { paint: Paint::solid(color), swatch: None }
    }

    /// Color swatch `name` of `doc`, the document `uid`; `None` for a gradient, a pattern or an unknown name.
    pub(crate) fn swatch(uid: u64, doc: &Document, name: &str, tint: Option<f32>) -> Option<Self> {
        let paint = swatch_paint(doc, name, tint)?;
        Some(ColorPick { paint, swatch: Some(PickedSwatch { document: uid, name: name.to_owned(), tint }) })
    }

    /// The solid `paint` of an object in `doc`, the document `uid`, with its link to a swatch.
    pub(crate) fn of_paint(uid: u64, doc: &Document, paint: &Paint) -> Option<Self> {
        let Paint::Solid { color, swatch, tint } = paint else { return None };
        let linked = swatch.as_ref().and_then(|name| Self::swatch(uid, doc, name, (*tint < 1.0).then_some(*tint)));
        Some(linked.unwrap_or_else(|| Self::color(*color)))
    }

    /// The solid color or None that `drag` carries. An unchanged row in the active document applies by name.
    /// Other rows keep their Registration link and tint or use their captured color. Returns `None` for a drag
    /// that color fields reject ([`takes_drag`]).
    fn of_drag(app: &mut VectorcraftApp, drag: &PanelDrag) -> Option<Self> {
        let document = app.session.active().map(|st| (st.uid, st.reverts));
        let PanelDrag::Paint { paint, rows, source, .. } = drag else { return None };
        if !takes_drag(drag, document) {
            return None;
        }
        let Some(color) = paint.color() else { return Some(Self::none()) };
        // Every document has Registration. A row of a tint of it has a name of its own.
        let named = match rows {
            Some(rows) => rows.grabbed == REGISTRATION || follow(app, rows).contains(&rows.grabbed),
            None => source.is_none() || *source == document,
        };
        let linked = app.session.active().and_then(|st| match rows {
            Some(rows) if named => Self::swatch(st.uid, &st.doc, &rows.grabbed, None),
            _ if named || paint.is_registration() => Self::of_paint(st.uid, &st.doc, paint),
            _ => None,
        });
        Some(linked.unwrap_or_else(|| Self::color(rows.as_ref().and_then(|rows| rows.held.shown).unwrap_or(color))))
    }

    /// The paint represented by this pick.
    pub(crate) fn paint(&self) -> &Paint {
        &self.paint
    }

    /// The linked swatch, when the pick names one.
    pub(crate) fn swatch_choice(&self) -> Option<(&str, Option<f64>)> {
        self.swatch.as_ref().map(|swatch| (swatch.name.as_str(), swatch.tint.map(|tint| f64::from(tint) * 100.0)))
    }

    /// The label shown for the pick: `none`, the name of a global or spot swatch, or the color's values in the
    /// form that commands read (`#ff0000`, `cmyk 0 100 100 0`).
    pub(crate) fn text(&self) -> String {
        match (&self.paint, &self.swatch) {
            (Paint::Solid { swatch: Some(_), .. }, Some(PickedSwatch { name, tint: Some(tint), .. })) => format!("{name} {:.0}%", tint * 100.0),
            (Paint::Solid { swatch: Some(_), .. }, Some(picked)) => picked.name.clone(),
            (Paint::Solid { color: color @ Color::Rgb { .. }, .. }, _) => color.to_hex(),
            (Paint::Solid { color, .. }, _) => ColorKey::of(color).to_string(),
            _ => "none".to_owned(),
        }
    }

    /// The pick as the active document has it now, when that differs: the swatch's edited color, or the color alone once
    /// the swatch is gone or another document is active.
    pub(crate) fn refreshed(&self, app: &VectorcraftApp) -> Option<Self> {
        let picked = self.swatch.as_ref()?;
        let st = app.session.active()?;
        let paint = (st.uid == picked.document).then(|| swatch_paint(&st.doc, &picked.name, picked.tint)).flatten();
        match paint {
            Some(paint) => (paint != self.paint).then(|| ColorPick { paint, swatch: self.swatch.clone() }),
            None => self.without_swatch(),
        }
    }

    /// The captured color alone, for a pick that has a swatch.
    pub(crate) fn without_swatch(&self) -> Option<Self> {
        self.swatch.as_ref().and_then(|_| self.paint.color()).map(Self::color)
    }

    /// Follows a rename or keeps the captured color when its swatch is removed.
    pub(crate) fn after_swatch_edit(&self, uid: u64, edit: &SwatchEdit) -> Option<Self> {
        let picked = self.swatch.as_ref().filter(|picked| picked.document == uid)?;
        match edit {
            SwatchEdit::Rename { from, to } if picked.name == *from => {
                let paint = match &self.paint {
                    Paint::Solid { color, swatch: Some(link), tint } if link == from => {
                        Paint::Solid { color: *color, swatch: Some(to.clone()), tint: *tint }
                    }
                    other => other.clone(),
                };
                Some(ColorPick { paint, swatch: Some(PickedSwatch { name: to.clone(), ..picked.clone() }) })
            }
            SwatchEdit::Presence { name, present: false, .. } if picked.name == *name => self.without_swatch(),
            _ => None,
        }
    }
}

/// The solid paint that swatch `name` of `doc` applies, at `tint` in place of its own for a global or spot swatch.
fn swatch_paint(doc: &Document, name: &str, tint: Option<f32>) -> Option<Paint> {
    let own = doc.swatch(name).map(|swatch| swatch.paint.clone()).filter(|paint| paint.color().is_some())?;
    match doc.swatch_link(name) {
        Some((base, link_tint)) => doc.tint_paint(&base, tint.unwrap_or(link_tint)).or(Some(own)),
        None => tint.is_none().then_some(own),
    }
}

/// The active field and the areas where a press leaves it active.
#[derive(Clone, Debug, Default)]
pub(crate) struct ColorFields {
    active: Option<Active>,
    /// The field whose color the running screen pick is for.
    screen: Option<ColorField>,
    areas: Vec<Area>,
    /// The frames counted by [`begin_frame`].
    frame: u64,
    /// Whether the eyedropper was on and has not been announced as off since ([`announce_off`]).
    was_on: bool,
    /// The window and its frame whose input was followed last.
    followed: Option<(ViewportId, u64)>,
}

#[derive(Clone, Debug)]
struct Active {
    field: ColorField,
    /// The document it was activated in ([`crate::screen_color::active_doc`]).
    document: Option<(u64, u64)>,
    /// The last frame that showed the field.
    shown: u64,
    /// Whether the field's eyedropper has the canvas.
    sampling: bool,
    /// The press that the eyedropper has.
    press: Option<Press>,
}

impl Active {
    /// Ends a press that gets no release on its canvas. An eyedropper that is on stays on for the next press, unless the field
    /// took a color during this one.
    fn lose_press(&mut self) {
        if let Some(press) = self.press.take() {
            self.sampling &= !press.spent;
        }
    }
}

/// A press that a canvas gives the eyedropper. Its release turns the eyedropper off.
#[derive(Clone, Copy, Debug)]
struct Press {
    canvas: egui::Id,
    /// The last frame that showed the canvas.
    shown: u64,
    /// Whether the field took a color from elsewhere during the press. The rest of it samples nothing, and no tool gets it.
    spent: bool,
}

/// What an [`Area`] shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AreaOf {
    /// A color field and its controls.
    Field(ColorField),
    /// The Swatch Strip.
    SwatchStrip,
    /// The dockable Swatches panel.
    Swatches,
    /// A document's canvas, where a press leaves the field active while its eyedropper is on.
    Canvas(egui::Id),
}

/// Where a pass showed something, in the coordinates of its window.
#[derive(Clone, Debug)]
struct Area {
    of: AreaOf,
    viewport: ViewportId,
    layer: LayerId,
    rect: Rect,
    /// The window's frame that showed it.
    frame: u64,
}

/// The active field, while the document it was activated in is active.
pub(crate) fn active(app: &VectorcraftApp) -> Option<ColorField> {
    current(app).map(|active| active.field)
}

fn current(app: &VectorcraftApp) -> Option<&Active> {
    app.ui.color_fields.active.as_ref().filter(|active| active.document == crate::screen_color::active_doc(app))
}

/// Whether the active field's eyedropper is on.
pub(crate) fn sampling(app: &VectorcraftApp) -> bool {
    current(app).is_some_and(|active| active.sampling)
}

/// Makes `field` the active one. Its eyedropper stays on when it is active already.
pub(crate) fn activate(app: &mut VectorcraftApp, field: ColorField) {
    if active(app) == Some(field) {
        return;
    }
    let (document, shown) = (crate::screen_color::active_doc(app), app.ui.color_fields.frame);
    app.ui.color_fields.active = Some(Active { field, document, shown, sampling: false, press: None });
}

/// Turns the eyedropper of `field` on, which makes the field active, or off.
pub(crate) fn set_sampling(app: &mut VectorcraftApp, field: ColorField, on: bool) {
    if on {
        activate(app, field);
    }
    if let Some(active) = app.ui.color_fields.active.as_mut().filter(|active| active.field == field) {
        (active.sampling, active.press) = (on, None);
        app.ui.color_fields.was_on = on;
    }
}

/// Turns the active field's eyedropper off; the field stays active.
pub(crate) fn stop_sampling(app: &mut VectorcraftApp) {
    if let Some(active) = &mut app.ui.color_fields.active {
        (active.sampling, active.press) = (false, None);
    }
}

/// Follows the press that `canvas` gives the eyedropper. It starts in the first pass that `sampled` a point. Without a
/// release on the canvas ([`sample_released`]) it ends when the button is no longer `down` in the canvas's window, or when
/// that canvas is no longer shown ([`begin_frame`]).
pub(crate) fn follow_press(app: &mut VectorcraftApp, canvas: egui::Id, sampled: bool, down: bool) {
    let fields = &mut app.ui.color_fields;
    let Some(active) = &mut fields.active else { return };
    match active.press {
        Some(press) if press.canvas == canvas => {
            if !sampled && !down {
                active.lose_press();
            }
        }
        _ if sampled => active.press = Some(Press { canvas, shown: fields.frame, spent: false }),
        _ => {}
    }
}

/// Notes that this pass shows `of` at `rect`.
pub(crate) fn note_area(app: &mut VectorcraftApp, ui: &Ui, of: AreaOf, rect: Rect) {
    if ui.is_sizing_pass() {
        return;
    }
    let ctx = ui.ctx();
    let fields = &mut app.ui.color_fields;
    match (of, &mut fields.active) {
        (AreaOf::Field(field), Some(active)) if active.field == field => {
            active.shown = fields.frame;
            hold_escape(app, ctx);
        }
        (AreaOf::Canvas(canvas), Some(Active { press: Some(press), .. })) if press.canvas == canvas => press.shown = fields.frame,
        _ => {}
    }
    let fields = &mut app.ui.color_fields;
    let (viewport, frame) = (ctx.viewport_id(), ctx.cumulative_frame_nr());
    fields.areas.retain(|area| area.viewport != viewport || area.of != of && area.frame + 1 >= frame);
    fields.areas.push(Area { of, viewport, layer: ui.layer_id(), rect, frame });
}

/// Once a frame, before the UI shows: ends the active field when it is due ([the module](self)) and a press whose canvas is
/// no longer shown, and gives a finished screen pick to its field.
pub(crate) fn begin_frame(app: &mut VectorcraftApp, ctx: &Context) {
    if ctx.current_pass_index() != 0 {
        return;
    }
    app.ui.color_fields.frame += 1;
    settle_screen(app, ctx);
    let frame = app.ui.color_fields.frame;
    if current(app).is_none_or(|active| active.shown + 1 < frame) {
        app.ui.color_fields.active = None;
    }
    if let Some(active) = &mut app.ui.color_fields.active
        && active.press.is_some_and(|press| press.shown + 1 < frame)
    {
        active.lose_press();
    }
    follow_input(app, ctx);
    announce_off(app, ctx);
}

/// Follows the input of the window `ctx` runs a pass for, when that is not the main window, which [`begin_frame`]
/// follows. The canvas and each panel body in the dock call it before they show.
pub(crate) fn follow_window(app: &mut VectorcraftApp, ctx: &Context) {
    if ctx.viewport_id() != ViewportId::ROOT && ctx.current_pass_index() == 0 {
        follow_input(app, ctx);
        announce_off(app, ctx);
    }
}

/// Announces an eyedropper that turned off without its button, in the window that has the focus.
fn announce_off(app: &mut VectorcraftApp, ctx: &Context) {
    let on = sampling(app);
    let was_on = &mut app.ui.color_fields.was_on;
    if on {
        *was_on = true;
    } else if *was_on && ctx.input(|i| i.focused) {
        *was_on = false;
        announce(ctx, tl!("The eyedropper is off."), Politeness::Polite);
    }
}

/// Ends the active field, or its eyedropper, for the presses and Escape of the window's frame. Each frame counts once.
fn follow_input(app: &mut VectorcraftApp, ctx: &Context) {
    let now = Some((ctx.viewport_id(), ctx.cumulative_frame_nr()));
    if std::mem::replace(&mut app.ui.color_fields.followed, now) == now {
        return;
    }
    // A press or a text field that had the key ([`hold_escape`]) leaves it among the Escapes of the frame.
    let escape = keys::take_claimed_press(ctx, escape_owner(), ESCAPE) || !keys::escape_places(ctx).is_empty();
    if !follows_input(app) {
        return;
    }
    let (held, presses) = ctx.input(|i| {
        let pressed = |event: &Event| match event {
            Event::PointerButton { pos, pressed: true, .. } => Some(*pos),
            _ => None,
        };
        (i.pointer.any_down(), i.events.iter().filter_map(pressed).collect::<Vec<_>>())
    });
    let elsewhere = presses.into_iter().any(|at| !keeps_active(app, ctx, at));
    let fields = &mut app.ui.color_fields;
    match &mut fields.active {
        // During a press the canvas gives the key to the eyedropper, whose cancel turns it off.
        Some(active) if escape && active.sampling && !elsewhere => active.sampling = held,
        _ if escape || elsewhere => fields.active = None,
        _ => {}
    }
    hold_escape(app, ctx);
}

/// Whether a field is active and no dialog or screen pick has the input.
fn follows_input(app: &VectorcraftApp) -> bool {
    let dialog = app.dialogs().is_some_and(|dialogs| dialogs.with(|host| !host.stack().is_empty()));
    app.ui.color_fields.active.is_some() && !app.screen_pick.busy() && !dialog
}

/// The key that ends the active field.
const ESCAPE: Chord = Chord::plain(Key::Escape);

/// The name the key is held under.
fn escape_owner() -> egui::Id {
    egui::Id::unique("vectorcraft.color-fields.escape")
}

/// Takes the next frame's Escape for the active field, ahead of the control with the focus and the window. A text field
/// keeps the key, which restores its text, and so does a press.
fn hold_escape(app: &VectorcraftApp, ctx: &Context) {
    if follows_input(app) && !ctx.input(|i| i.pointer.any_down()) && !crate::shortcuts::text_has_keys(app, ctx) {
        keys::capture(ctx, escape_owner(), ESCAPE);
    }
}

/// Whether a press at `at` leaves the active field active.
fn keeps_active(app: &VectorcraftApp, ctx: &Context, at: Pos2) -> bool {
    let fields = &app.ui.color_fields;
    let Some(active) = &fields.active else { return false };
    let (viewport, frame, layer) = (ctx.viewport_id(), ctx.cumulative_frame_nr(), ctx.layer_id_at(at));
    fields.areas.iter().any(|area| {
        let kept = match area.of {
            AreaOf::Field(field) => field == active.field,
            AreaOf::SwatchStrip | AreaOf::Swatches => true,
            AreaOf::Canvas(_) => active.sampling,
        };
        kept && area.viewport == viewport && area.frame + 1 >= frame && area.rect.contains(at) && layer == Some(area.layer)
    })
}

/// Gives the active field the swatch that `params` (`{swatch}` or `{none: true}`, as `paint.setFill` takes them) name.
/// `false` when no field is active: the caller then paints. A gradient or pattern is no color, which the status line
/// says.
pub(crate) fn take_swatch(app: &mut VectorcraftApp, params: &Value) -> bool {
    let Some(field) = active(app) else { return false };
    let pick = match params["swatch"].as_str() {
        Some(name) => app.session.active().and_then(|st| ColorPick::swatch(st.uid, &st.doc, name, None)),
        None => Some(ColorPick::none()),
    };
    match pick {
        Some(pick) => take_pick(app, field, pick),
        None => app.status("The color field takes a solid color swatch"),
    }
    true
}

/// Gives the active field `color`; `false` when no field is active.
pub(crate) fn take_color(app: &mut VectorcraftApp, color: Color) -> bool {
    let Some(field) = active(app) else { return false };
    take_pick(app, field, ColorPick::color(color));
    true
}

/// Whether a color field takes `drag` while `document` (its uid and revert count) is active: a solid color or None. It
/// takes no gradient, pattern or color group, and no swatch row from before File › Revert.
pub(crate) fn takes_drag(drag: &PanelDrag, document: Option<(u64, u64)>) -> bool {
    matches!(drag, PanelDrag::Paint { paint: Paint::None | Paint::Solid { .. }, params, .. } if !params.is_null()) && !drag.stale_rows(document)
}

/// Gives `field` the color of `drag`, which was dropped on it. It does not have to be the active field, and the active
/// field stays active.
pub(crate) fn take_drop(app: &mut VectorcraftApp, field: ColorField, drag: &PanelDrag) {
    if let Some(pick) = ColorPick::of_drag(app, drag) {
        take_pick(app, field, pick);
    }
}

/// Gives `field` a color that was picked in a panel, which turns its eyedropper off as a pick in the document does. Another
/// field's stays on.
fn take_pick(app: &mut VectorcraftApp, field: ColorField, pick: ColorPick) {
    give(app, field, pick);
    picked_elsewhere(app, field);
}

/// Turns the eyedropper of `field` off after a pick outside the document. A press that the canvas has goes on without
/// sampling, and its release turns the eyedropper off.
pub(crate) fn picked_elsewhere(app: &mut VectorcraftApp, field: ColorField) {
    if let Some(active) = app.ui.color_fields.active.as_mut().filter(|active| active.field == field) {
        match &mut active.press {
            Some(press) => press.spent = true,
            None => active.sampling = false,
        }
    }
}

/// Sets the color of `field`. A field that is gone takes nothing.
fn give(app: &mut VectorcraftApp, field: ColorField, pick: ColorPick) {
    match field {
        ColorField::SearchReplace { row, replace } => search_replace::set_color(app, row, replace, pick),
    }
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
}

/// The eyedropper sampled `shown` at the document point `at`. The field takes the color that the art there is painted
/// with, in its own model and with its swatch, when the canvas shows that color, and else the sampled one.
pub(crate) fn sampled_on_canvas(app: &mut VectorcraftApp, at: Point, shown: Srgba) {
    let samples = |active: &&Active| active.sampling && active.press.is_some_and(|press| !press.spent);
    let Some(field) = current(app).filter(samples).map(|active| active.field) else { return };
    let pick = art_color(app, at, shown).unwrap_or_else(|| sampled_color(shown));
    give(app, field, pick);
}

fn sampled_color(shown: Srgba) -> ColorPick {
    ColorPick::color(crate::screen_color::sampled(&cms::active(), [shown.r, shown.g, shown.b]))
}

/// The fill or stroke Find compares, when it accounts for the color shown at `at`.
fn art_color(app: &VectorcraftApp, at: Point, shown: Srgba) -> Option<ColorPick> {
    // Outline view draws no paints.
    if app.outline_view() {
        return None;
    }
    let st = app.session.active()?;
    let options = HitOptions { scope: st.isolation, tol: 0.0, ..Default::default() };
    let hit = hit_test_visible(&st.doc, at, options)?;
    // Art that shows other art through it does not say which of them gave the pixel.
    if hit.ancestry.iter().chain([&hit.leaf]).any(|id| st.doc.node(*id).is_some_and(|node| node.opacity < 1.0)) {
        return None;
    }
    let leaf = st.doc.node(hit.leaf)?;
    let near = |a: Srgba| [(a.r, shown.r), (a.g, shown.g), (a.b, shown.b)].into_iter().all(|(a, b)| (a - b).abs() <= SAMPLE_SLACK);
    let shows = |color: Color| near(srgba(&color)) || near(srgba(&crate::panels::color::indicator_color(app, color)));
    let paint = match (hit.kind, &leaf.kind) {
        (HitKind::Fill | HitKind::Stroke | HitKind::Bounds, NodeKind::Text(text)) => {
            let (first, rest) = text.runs.split_first()?;
            fn drawn_stroke(run: &vectorcraft_doc::TextRun) -> Option<&Paint> {
                run.style.has_stroke().then_some(&run.style.stroke)
            }
            let (fill, stroke) = (&first.style.fill, drawn_stroke(first));
            if rest.iter().any(|run| &run.style.fill != fill || drawn_stroke(run) != stroke) {
                return None;
            }
            matching_paint(std::iter::once(fill).chain(stroke), shows)
        }
        (HitKind::Fill | HitKind::Stroke, _) => {
            let fill = matches!(hit.kind, HitKind::Fill);
            // Fills and strokes both count: where they overlap, either can be on top.
            let paints = leaf.appearance.items.iter().filter(|item| {
                item.visible()
                    && item.opacity() >= 1.0
                    && item.blend() == BlendMode::Normal
                    && !matches!(item, AppearanceItem::Stroke(stroke) if stroke.width <= 0.0)
            });
            let compared = if fill { leaf.appearance.fill().map(|layer| &layer.paint) } else { leaf.appearance.stroke().map(|layer| &layer.paint) };
            matching_paint(paints.map(AppearanceItem::paint), shows).filter(|paint| Some(*paint) == compared)
        }
        _ => return None,
    }?;
    ColorPick::of_paint(st.uid, &st.doc, paint)
}

/// Finds the one distinct paint that matches the sampled color.
fn matching_paint<'a>(paints: impl IntoIterator<Item = &'a Paint>, shows: impl Fn(Color) -> bool) -> Option<&'a Paint> {
    let mut matches = paints.into_iter().filter(|paint| paint.color().is_some_and(&shows));
    let first = matches.next()?;
    (!matches.any(|paint| paint != first)).then_some(first)
}

/// The fill and stroke of `node`, type's from its first characters.
pub(crate) fn paints(node: &Node) -> (Paint, Paint) {
    match &node.kind {
        NodeKind::Text(text) => match text.runs.first() {
            Some(run) => (run.style.fill.clone(), run.style.stroke.clone()),
            None => (vectorcraft_doc::CharStyle::default().fill, Paint::None),
        },
        _ => (node.appearance.fill_paint(), node.appearance.stroke_paint()),
    }
}

/// The eyedropper's press was let go at `at`. Outside the window the screen is sampled there, unless the field took a color
/// from elsewhere during the press or automation made the release: the screen shows other apps too.
pub(crate) fn sample_released(app: &mut VectorcraftApp, ctx: &Context, at: Pos2) {
    let Some(active) = app.ui.color_fields.active.as_mut() else { return };
    active.sampling = false;
    let spent = active.press.take().is_some_and(|press| press.spent);
    let field = active.field;
    ctx.request_repaint();
    if spent || !crate::screen_color::outside_window(ctx, at) {
        return;
    }
    if app.automation_is_acting() {
        app.status("only the person at the computer can sample the screen");
    } else if !crate::screen_color::available(app) {
        app.status(crate::screen_color::NO_SAMPLER);
    } else if app.screen_pick.busy() {
        app.status("the screen color sampler is already open");
    } else {
        app.ui.color_fields.screen = Some(field);
        crate::screen_color::hold(app, ctx, field, ScreenPickGesture::released(at));
    }
}

/// Gives a color picked on the screen to the field that asked for it.
fn settle_screen(app: &mut VectorcraftApp, ctx: &Context) {
    let Some(field) = app.ui.color_fields.screen else { return };
    let shown = crate::screen_color::take(app, ctx, field);
    if shown.is_some() || !app.screen_pick.busy() {
        app.ui.color_fields.screen = None;
    }
    if let Some(shown) = shown {
        give(app, field, sampled_color(shown));
    }
}

#[cfg(test)]
mod tests;
