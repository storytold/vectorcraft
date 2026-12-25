//! Swatch Strip panel (Window › Swatch Strip): a None chip, then the document's color swatches, in a row of chips
//! that wraps to the room the panel has. Docked along the bottom of the window (`window.panel.dock {panel:
//! "swatchStrip", anchor: "canvas", placement: {"Edge": "Bottom"}}`, or a drop on the bottom edge) the chips run
//! across in one line; in a dock column or a narrow floating window they wrap down the column, and scroll when they
//! do not fit. A dock column or floating window with no other panel in it narrows to one chip ([`least_size`]).
//!
//! A click on a chip, or Space or Enter on the focused chip, sets the fill (`paint.setFill`); a right-click, an
//! Alt-click, Shift+F10 (or the Menu key off macOS) on the focused chip, or a screen reader's context menu action
//! sets the stroke (`paint.setStroke`).
//! Neither changes which of the Fill and Stroke proxies is active.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use craft::behavior::{IconId, Proposal};
use craft::theme::Srgba;
use craft::ui::choice::Swatch;
use craft::ui::contract::overlay::offer_context_menu;
use craft::ui::contract::{Props as _, Scroll, Show as _, ShowContainer as _};
use craft::ui::display::Icon;
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::env::Env;
use craft::ui::style::StyleCx;
use egui::{Event, PointerButton, Rect, Ui, Vec2, vec2};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::Document;

use super::color::indicator_color;
use super::srgba;
use crate::VectorcraftApp;
use crate::panel_docking::PANEL_MIN_WIDTH;

/// The panel's id, as `window.panel` takes it.
pub const ID: &str = "swatchStrip";

/// The panel's icon: in the icon column, and in its message while no document is open.
pub const ICON: &str = "swatch-book";

/// The least size of the panel's body: one chip with the panel's padding around it, and beside the chip the scroll bar.
/// A chip is as high and wide as a control, which grows with the line height of the interface font.
pub fn least_size(style: &StyleCx<'_>) -> Vec2 {
    let chip = style.control().height + 2.0 * style.tokens.space.pad.regular;
    vec2(chip + style.tokens.size.handle.sm, chip)
}

/// One chip: its name, the color it shows (`None`: the None chip) and the paint params a pick sends.
struct Chip {
    name: String,
    color: Option<Srgba>,
    params: Value,
}

/// The None chip, then each color swatch of the active document in the Swatches panel's order (the swatches outside
/// any color group, then each group's), shown in the color its art shows: in a CMYK document, an out-of-gamut color as
/// its nearest CMYK reproduction. Gradient and pattern swatches are left out.
fn chips(app: &VectorcraftApp) -> Vec<Chip> {
    let Some(st) = app.session.active() else { return Vec::new() };
    let d = &st.doc;
    let index = super::swatches::index_of(app);
    let none = Chip { name: tl!("None").to_owned(), color: None, params: json!({"none": true}) };
    let swatches = d.swatches_iter().filter_map(|s| match super::swatches::shown(d, &index, s).0 {
        Paint::Solid { color, .. } => {
            let color = srgba(&indicator_color(app, color));
            Some(Chip { name: s.name.clone(), color: Some(color), params: json!({"swatch": s.name}) })
        }
        _ => None,
    });
    std::iter::once(none).chain(swatches).collect()
}

/// Sets the fill (`stroke`: the stroke) to the chip's paint, leaving the active proxy as it is.
fn apply(app: &mut VectorcraftApp, chip: &Chip, stroke: bool) {
    let mut params = chip.params.clone();
    params["focus"] = json!(false);
    app.run(if stroke { "paint.setStroke" } else { "paint.setFill" }, params).ok();
}

/// Chip presentation and the stable control keys can be reused while their inputs stay the same.
struct StripDisplay {
    chips: Vec<Chip>,
    keys: Vec<String>,
}

struct HeldDisplay {
    document: Weak<Document>,
    stamp: (u64, u64, u64, crate::i18n::Lang),
    display: Rc<StripDisplay>,
}

fn build_display(app: &VectorcraftApp, uid: u64) -> StripDisplay {
    let chips = chips(app);
    // Each chip is keyed by its document and the paint it sends, so a swatch that moves in the list between a press
    // and its release keeps its control, and a release in another document reaches none of this one's chips. Chips
    // that send the same paint (two swatches with one name, which an opened file can hold) are numbered in list order,
    // so each keeps a control of its own.
    let mut seen = std::collections::HashMap::<String, usize>::new();
    let keys: Vec<String> = chips
        .iter()
        .map(|c| {
            let paint = c.params.to_string();
            let n = seen.entry(paint.clone()).or_default();
            let key = format!("{uid}:{paint}:{n}");
            *n += 1;
            key
        })
        .collect();
    StripDisplay { chips, keys }
}

fn display(app: &VectorcraftApp) -> Option<Rc<StripDisplay>> {
    thread_local! {
        static HELD: RefCell<Option<HeldDisplay>> = const { RefCell::new(None) };
    }
    let Some(st) = app.session.active() else {
        HELD.with(|held| *held.borrow_mut() = None);
        return None;
    };
    if app.session.in_interaction() || app.session.tool_busy() {
        return Some(Rc::new(build_display(app, st.uid)));
    }
    let stamp = (st.uid, st.revision, super::color_key(), crate::i18n::current());
    Some(HELD.with(|held| {
        let mut held = held.borrow_mut();
        if let Some(cached) = held.as_ref()
            && cached.document.as_ptr() == Arc::as_ptr(&st.doc)
            && cached.stamp == stamp
        {
            return Rc::clone(&cached.display);
        }
        let display = Rc::new(build_display(app, st.uid));
        *held = Some(HeldDisplay { document: Arc::downgrade(&st.doc), stamp, display: Rc::clone(&display) });
        display
    }))
}

/// What the strip shows while no document is open: the message, or the panel's icon where the panel is narrower than
/// the other panels' minimum or too short for the message. The icon's name and tooltip say what the message says.
fn no_document(ui: &mut Ui) {
    let (title, body) = (tl!("No document"), tl!("Open a document to see its swatches."));
    let room = ui.available_size();
    let padding = 2.0 * Env::of(ui).tokens.tokens().space.pad.regular;
    // Half a point of slack for a size rounded to whole pixels: a flyout is made as tall as the message measures.
    let fits = room.x + padding + 0.5 >= PANEL_MIN_WIDTH && {
        let message = Stack::new().id_salt("strip-message").measure_in(ui, Proposal::Width(room.x), |ui, _| {
            super::empty_state(ui, ICON, title, body);
        });
        message.y <= room.y + 0.5
    };
    if fits {
        super::empty_state(ui, ICON, title, body);
    } else {
        Row::new().fill_width().align(RowAlign::Center).show(ui, |ui, _| {
            Icon::new(IconSpec::svg(IconId::new(ICON))).label(title).tooltip(body).show(ui);
        });
    }
}

/// The panel's body.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(display) = display(app) else {
        no_document(ui);
        return;
    };
    let StripDisplay { chips, keys } = display.as_ref();
    let mut picked = None;
    // A secondary-button release in this frame: the chips' context requests then come from the pointer, which the
    // press tracking below handles, rather than from Shift+F10, the Menu key or a screen reader.
    let secondary_release =
        ui.input(|i| i.events.iter().any(|e| matches!(e, Event::PointerButton { button: PointerButton::Secondary, pressed: false, .. })));
    // Where each chip shows (clipped to the scroll area), for placing the frame's right-button events.
    // A sizing pass draws the chips first; the drawing pass after it writes over its rects.
    let mut hits: Vec<Option<Rect>> = vec![None; chips.len()];
    // The scroll area's edge fade is nearly as long as a chip is high, so it would tint every chip of a one-row strip.
    Stack::new().id_salt(ID).fill().scroll(Scroll::vertical().unfaded()).show(ui, |ui, _| {
        Row::new().fill_width().wrap(true).show(ui, |ui, _| {
            for (at, (chip, key)) in chips.iter().zip(keys).enumerate() {
                let swatch = match chip.color {
                    Some(color) => Swatch::new(chip.name.clone(), color),
                    None => Swatch::optional(chip.name.clone(), None::<Srgba>),
                };
                let out = swatch.id_salt(key).tooltip(chip.name.clone()).show(ui);
                // A screen reader's context menu action on the chip sets the stroke, as a right-click does.
                offer_context_menu(ui.ctx(), out.response.id);
                if let Some(hit) = hits.get_mut(at) {
                    *hit = Some(out.response.rect.intersect(ui.clip_rect()));
                }
                if out.clicked {
                    picked = Some((at, out.activation.is_some_and(|a| a.mods.alt)));
                } else if out.context && !secondary_release {
                    picked = Some((at, true));
                }
            }
        });
    });
    // A right-click sets the stroke when its press and its release both land on the same chip. The swatch's context
    // request counts any secondary release over it, wherever the press began, so the strip tracks the press itself.
    let press_id = ui.scope_id().with((ID, "secondary-press"));
    // A container's measuring run shows the strip in an invisible sizing pass with the same id and input before the
    // frame's real run; it leaves the remembered press alone, so the real run's release still finds it.
    if !ui.is_sizing_pass() {
        let mut pressed_on = ui.ctx().data(|d| d.get_temp::<Option<String>>(press_id)).flatten();
        let secondary_events: Vec<_> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|event| match event {
                    Event::PointerButton { pos, button: PointerButton::Secondary, pressed, .. } => Some((*pos, *pressed)),
                    _ => None,
                })
                .collect()
        });
        for (pos, pressed) in secondary_events {
            // A chip under another layer (a popup, a floating panel) does not take the event.
            let on_layer = ui.ctx().layer_id_at(pos) == Some(ui.layer_id());
            let key = if on_layer { hits.iter().zip(keys).find_map(|(rect, key)| rect.filter(|r| r.contains(pos)).map(|_| key)) } else { None };
            if pressed {
                pressed_on = key.cloned();
            } else if let Some(k) = pressed_on.take()
                && key == Some(&k)
            {
                picked = keys.iter().position(|x| *x == k).map(|at| (at, true));
            }
        }
        ui.ctx().data_mut(|d| d.insert_temp(press_id, pressed_on));
    }
    if let Some((at, stroke)) = picked
        && let Some(chip) = chips.get(at)
    {
        apply(app, chip, stroke);
    }
}

#[cfg(test)]
mod tests {
    use craft::behavior::Axis;
    use craft::behavior::dock::Node;
    use egui::{Modifiers, vec2};
    use serde_json::json;
    use vectorcraft_color::Paint;
    use vectorcraft_engine::Session;

    use super::show;
    use crate::VectorcraftApp;
    use crate::tests::panel_harness::Panel;

    /// A document with three global color swatches (art painted with one stays linked to it) and a gradient swatch,
    /// and one selected rectangle.
    fn app() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        for (name, color) in [("Strip Red", "#cc2222"), ("Strip Green", "#22aa44"), ("Strip Blue", "#2244cc")] {
            app.run("swatch.new", json!({"name": name, "color": color, "global": true})).unwrap();
        }
        let ramp = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]});
        app.run("swatch.new", json!({"name": "Strip Ramp", "gradient": ramp})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        app
    }

    /// The fill and stroke the Fill and Stroke proxies show: the selected rectangle's.
    fn paints(panel: &Panel) -> (Paint, Paint) {
        crate::panels::current_paints(&panel.app())
    }

    /// The swatch a solid paint is linked to.
    fn swatch_of(paint: &Paint) -> Option<String> {
        match paint {
            Paint::Solid { swatch, .. } => swatch.clone(),
            _ => None,
        }
    }

    #[test]
    fn a_click_sets_the_fill_and_a_right_click_or_alt_click_the_stroke() {
        let mut panel = Panel::new(app(), show);
        let fill_active = panel.app().session.fill_active;

        panel.click("Strip Red");
        let (fill, stroke) = paints(&panel);
        assert_eq!(swatch_of(&fill).as_deref(), Some("Strip Red"), "a click sets the fill");
        assert_ne!(swatch_of(&stroke).as_deref(), Some("Strip Red"), "a click leaves the stroke");

        panel.secondary_click("Strip Green");
        let (fill, stroke) = paints(&panel);
        assert_eq!(swatch_of(&stroke).as_deref(), Some("Strip Green"), "a right-click sets the stroke");
        assert_eq!(swatch_of(&fill).as_deref(), Some("Strip Red"), "a right-click leaves the fill");

        panel.click_with("Strip Blue", Modifiers::ALT);
        let (fill, stroke) = paints(&panel);
        assert_eq!(swatch_of(&stroke).as_deref(), Some("Strip Blue"), "an Alt-click sets the stroke");
        assert_eq!(swatch_of(&fill).as_deref(), Some("Strip Red"), "an Alt-click leaves the fill");

        assert_eq!(panel.app().session.fill_active, fill_active, "the active proxy stays as it was");
    }

    #[test]
    fn shift_f10_on_the_focused_chip_sets_the_stroke() {
        let mut panel = Panel::new(app(), show);
        let before = paints(&panel);
        panel.focus("Strip Red");
        assert!(panel.focused("Strip Red"), "the chip takes the focus");
        assert_eq!(paints(&panel), before, "focus alone sets nothing");

        panel.key(egui::Key::F10, Modifiers::SHIFT);
        panel.frame();
        let (fill, stroke) = paints(&panel);
        assert_eq!(swatch_of(&stroke).as_deref(), Some("Strip Red"), "Shift+F10 sets the stroke");
        assert_eq!(fill, before.0, "Shift+F10 leaves the fill");
    }

    #[test]
    fn a_screen_readers_context_menu_action_sets_the_stroke() {
        let mut panel = Panel::new(app(), show);
        assert!(panel.offers_context_menu("Strip Green"), "the chip offers the context menu action");
        let before = paints(&panel).0;
        panel.show_context_menu("Strip Green");
        let (fill, stroke) = paints(&panel);
        assert_eq!(swatch_of(&stroke).as_deref(), Some("Strip Green"), "the action sets the stroke");
        assert_eq!(fill, before, "the action leaves the fill");
    }

    #[test]
    fn a_right_drag_from_outside_onto_a_chip_leaves_the_stroke() {
        let mut panel = Panel::new(app(), show);
        let before = paints(&panel).1;
        let chip = panel.rect("Strip Green");
        let outside = egui::pos2(chip.center().x, chip.bottom() + chip.height() * 3.0);
        let button =
            |at, pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![egui::Event::PointerMoved(outside)]);
        panel.frame_with(vec![button(outside, true)]);
        panel.frame_with(vec![egui::Event::PointerMoved(chip.center())]);
        panel.frame_with(vec![button(chip.center(), false)]);
        panel.frame();
        assert_eq!(paints(&panel).1, before, "a right-button release on a chip whose press began elsewhere sets nothing");

        panel.frame_with(vec![
            egui::Event::PointerMoved(outside),
            button(outside, true),
            egui::Event::PointerMoved(chip.center()),
            button(chip.center(), false),
        ]);
        panel.frame();
        assert_eq!(paints(&panel).1, before, "the same gesture within one frame sets nothing either");

        panel.secondary_click("Strip Green");
        assert_eq!(swatch_of(&paints(&panel).1).as_deref(), Some("Strip Green"), "a right-click on the chip still sets the stroke");
    }

    #[test]
    fn a_right_click_counts_for_the_swatch_pressed_when_the_list_reorders_under_it() {
        let mut panel = Panel::new(app(), show);
        let from = panel.rect("Strip Red").center();
        let button =
            |at, pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![egui::Event::PointerMoved(from)]);
        panel.frame_with(vec![button(from, true)]);
        panel.app().run("swatch.move", json!({"names": ["Strip Blue"], "to": 0})).unwrap();
        panel.frame();
        let to = panel.rect("Strip Red").center();
        assert_ne!(from, to, "the move shifts the pressed chip: {from:?}");
        panel.frame_with(vec![egui::Event::PointerMoved(to), button(to, false)]);
        panel.frame();
        assert_eq!(swatch_of(&paints(&panel).1).as_deref(), Some("Strip Red"), "the release on the same swatch sets the stroke");
    }

    #[test]
    fn a_click_counts_for_the_swatch_pressed_when_another_moves_in_under_it() {
        let mut panel = Panel::new(app(), show);
        let from = panel.rect("Strip Red").center();
        let button = |pressed| egui::Event::PointerButton { pos: from, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![egui::Event::PointerMoved(from)]);
        panel.frame_with(vec![button(true)]);
        panel.app().run("swatch.move", json!({"names": ["Strip Blue"], "to": 0})).unwrap();
        panel.frame();
        assert!(!panel.rect("Strip Red").contains(from), "the move takes the pressed chip from under the pointer");
        panel.frame_with(vec![button(false)]);
        panel.frame();
        assert_eq!(swatch_of(&paints(&panel).0).as_deref(), Some("Strip Red"), "the click sets the pressed swatch, not the one that moved in");
    }

    #[test]
    fn a_click_released_in_another_document_leaves_its_fill() {
        let mut app = app();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("swatch.new", json!({"name": "Strip Green", "color": "#22aa44", "global": true})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        let mut panel = Panel::new(app, show);
        let at = panel.rect("Strip Green").center();
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![egui::Event::PointerMoved(at)]);
        panel.frame_with(vec![button(true)]);
        assert!(panel.app().session.set_active(0), "the first document becomes active");
        panel.frame();
        let before = paints(&panel).0;
        panel.frame_with(vec![button(false)]);
        panel.frame();
        assert_eq!(paints(&panel).0, before, "a press in one document and a release in another set nothing");
    }

    #[test]
    fn a_right_click_in_the_frame_the_strip_remeasures_still_sets_the_stroke() {
        let mut panel = Panel::new(app(), show);
        panel.room(vec2(4000.0, 200.0)).frame();
        panel.frame();
        let at = panel.rect("Strip Green").center();
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![egui::Event::PointerMoved(at)]);
        // A new width makes the strip measure itself again in the frame that carries the press.
        panel.room(vec2(3000.0, 200.0));
        panel.frame_with(vec![button(true)]);
        panel.frame_with(vec![button(false)]);
        panel.frame();
        assert_eq!(swatch_of(&paints(&panel).1).as_deref(), Some("Strip Green"), "the right-click sets the stroke");
    }

    #[test]
    fn a_right_release_in_another_document_leaves_its_stroke() {
        let mut app = app();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("swatch.new", json!({"name": "Strip Green", "color": "#22aa44", "global": true})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        let mut panel = Panel::new(app, show);
        let from = panel.rect("Strip Green").center();
        let button =
            |at, pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![egui::Event::PointerMoved(from)]);
        panel.frame_with(vec![button(from, true)]);
        assert!(panel.app().session.set_active(0), "the first document becomes active");
        panel.frame();
        let before = paints(&panel).1;
        let to = panel.rect("Strip Green").center();
        panel.frame_with(vec![egui::Event::PointerMoved(to), button(to, false)]);
        panel.frame();
        assert_eq!(paints(&panel).1, before, "a press in one document and a release in another set nothing");
    }

    /// The strip measured first in an invisible sizing pass elsewhere on the screen, with the same scope id, then shown.
    fn measured(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        let away = ui.max_rect().translate(vec2(5000.0, 5000.0));
        let mut sizing = ui.new_child(egui::UiBuilder::new().scope_id(ui.scope_id()).max_rect(away).sizing_pass().invisible());
        show(app, &mut sizing);
        show(app, ui);
    }

    #[test]
    fn a_sizing_pass_leaves_the_right_click_to_the_shown_strip() {
        let mut panel = Panel::new(app(), measured);
        let at = panel.rect("Strip Green").center();
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![egui::Event::PointerMoved(at)]);
        panel.frame_with(vec![button(true)]);
        panel.frame_with(vec![button(false)]);
        panel.frame();
        assert_eq!(swatch_of(&paints(&panel).1).as_deref(), Some("Strip Green"), "the shown strip's right-click sets the stroke");

        let steps = |panel: &Panel| panel.app().session.active().map_or(0, |st| st.history.undo.len());
        let before = steps(&panel);
        panel.focus("Strip Blue");
        panel.key(egui::Key::F10, Modifiers::SHIFT);
        panel.frame();
        assert_eq!(swatch_of(&paints(&panel).1).as_deref(), Some("Strip Blue"), "Shift+F10 on the shown strip sets the stroke");
        assert_eq!(steps(&panel), before + 1, "the sizing pass and the shown strip set it once between them");
    }

    thread_local! {
        /// Whether [`covered`] draws its cover.
        static COVER: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    }

    /// The strip with a foreground area covering the first 400 by 400 points while [`COVER`] is set.
    fn covered(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        show(app, ui);
        if COVER.with(|c| c.get()) {
            egui::Area::new(egui::Id::unique("strip-cover")).order(egui::Order::Foreground).fixed_pos(egui::pos2(0.0, 0.0)).show(ui.ctx(), |ui| {
                ui.allocate_exact_size(vec2(400.0, 400.0), egui::Sense::click());
            });
        }
    }

    #[test]
    fn a_right_press_on_a_layer_covering_a_chip_leaves_the_stroke() {
        COVER.with(|c| c.set(true));
        let mut panel = Panel::new(app(), covered);
        let before = paints(&panel).1;
        let at = panel.rect("Strip Green").center();
        assert!(at.x < 400.0 && at.y < 400.0, "the cover lies over the chip: {at:?}");
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        panel.frame_with(vec![egui::Event::PointerMoved(at)]);
        panel.frame_with(vec![button(true)]);
        // The cover goes away while the button is down, so the release lands on the chip itself.
        COVER.with(|c| c.set(false));
        panel.frame();
        panel.frame();
        panel.frame_with(vec![button(false)]);
        panel.frame();
        assert_eq!(paints(&panel).1, before, "a press on the covering layer does not count as a press on the chip");

        panel.secondary_click("Strip Green");
        assert_eq!(swatch_of(&paints(&panel).1).as_deref(), Some("Strip Green"), "with the cover gone a right-click reaches the chip");
    }

    #[test]
    fn the_none_chip_comes_first_and_takes_the_paint_off() {
        let mut panel = Panel::new(app(), show);
        let none = panel.rect("None");
        let red = panel.rect("Strip Red");
        assert!(none.left() < red.left() || none.top() < red.top(), "the None chip comes before the swatches: {none:?} {red:?}");

        panel.click("Strip Red");
        panel.click("None");
        assert!(paints(&panel).0.is_none(), "a click on None takes the fill off");
        panel.secondary_click("None");
        assert!(paints(&panel).1.is_none(), "a right-click on None takes the stroke off");
    }

    #[test]
    fn only_color_swatches_get_chips() {
        let panel = Panel::new(app(), show);
        assert!(panel.shows("Strip Red"), "a color swatch has a chip");
        assert!(!panel.shows("Strip Ramp"), "a gradient swatch has none");
    }

    #[test]
    fn two_swatches_with_one_name_keep_a_chip_each() {
        let mut app = app();
        let st = app.session.doc_mut().expect("a document");
        let green = std::sync::Arc::make_mut(&mut st.doc).swatch_mut("Strip Green").expect("the green swatch");
        green.name = "Strip Red".to_owned();
        let panel = Panel::new(app, show);
        assert_eq!(panel.count_named("Strip Red"), 2, "each of the two swatches named Strip Red has a control of its own");
    }

    #[test]
    fn the_chips_run_along_a_wide_strip_and_wrap_down_a_narrow_one() {
        let mut panel = Panel::new(app(), show);
        let names = ["None", "Strip Red", "Strip Green", "Strip Blue"];

        panel.room(vec2(4000.0, 200.0)).frame();
        panel.frame();
        let rects: Vec<_> = names.iter().map(|n| panel.rect(n)).collect();
        for pair in rects.windows(2) {
            assert!((pair[0].center().y - pair[1].center().y).abs() < 1.0, "the chips share one line: {pair:?}");
            assert!(pair[0].right() <= pair[1].left(), "each chip lies after the one before it without overlapping: {pair:?}");
        }

        let one_chip = rects[0].width();
        panel.room(vec2(one_chip * 2.5, 2000.0)).frame();
        panel.frame();
        let first = panel.rect("None");
        let last = panel.rect("Strip Blue");
        assert!(last.top() >= first.bottom(), "in a narrow column a later chip wraps below the first: {first:?} {last:?}");
        assert!(last.right() <= one_chip * 2.5 + 0.5, "the chips stay inside the column: {last:?}");
    }

    /// Whether `node` holds panel `panel`.
    fn holds(node: &Node<String>, panel: &str) -> bool {
        match node {
            Node::Split { first, second, .. } => holds(first, panel) || holds(second, panel),
            Node::Tabs { panels, .. } => panels.iter().any(|p| p == panel),
            Node::Stack { entries, .. } => entries.iter().any(|e| e.panel == panel),
            Node::Dock { columns, .. } => columns.iter().any(|c| c.panels().any(|p| p == panel)),
            _ => false,
        }
    }

    /// Whether `node` has a split of rows with `upper` in its top part and `lower` in its bottom part.
    fn above(node: &Node<String>, upper: &str, lower: &str) -> bool {
        match node {
            Node::Split { axis: Axis::Y, first, second, .. } if holds(first, upper) && holds(second, lower) => true,
            Node::Split { first, second, .. } => above(first, upper, lower) || above(second, upper, lower),
            _ => false,
        }
    }

    /// In a CMYK document a chip shows an out-of-gamut swatch as its nearest CMYK reproduction; a click sets the
    /// swatch's own color. An RGB document's chip shows the swatch's color.
    #[test]
    fn a_cmyk_documents_chips_show_printable_colors() {
        use crate::tests::panel_harness::{assert_shown_printable, previews_of};
        use vectorcraft_color::Color;

        let blue = Color::rgb8(0, 0, 255);
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
        app.run("swatch.new", json!({"name": "Vivid Blue", "color": "#0000ff", "keepModel": true})).unwrap();
        let mut panel = Panel::new(app, show);
        assert_shown_printable(&mut panel, blue, 1);
        panel.click("Vivid Blue");
        assert_eq!(paints(&panel).0.color(), Some(blue), "the click sets the stored color");

        panel.app().run("file.documentColorMode", json!({"mode": "rgb", "convert": false})).unwrap();
        panel.frame();
        assert_eq!(previews_of(&mut panel, blue), 1, "an RGB document shows the blue itself");
    }

    #[test]
    fn the_strip_docks_along_the_bottom_edge_below_the_canvas() {
        let mut app = app();
        app.run("window.panel.dock", json!({"panel": super::ID, "anchor": "canvas", "placement": {"Edge": "Bottom"}})).unwrap();
        let layout = crate::panel_docking::layout_of(&app.ui);
        let root = layout.root.as_ref().expect("a docked layout");
        assert!(above(root, crate::panel_docking::CANVAS, super::ID), "the strip lies in a row below the canvas: {root:?}");
    }
}
