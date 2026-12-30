//! Swatch Strip panel (Window › Swatch Strip): a None chip, then the document's color swatches, in a row of chips
//! that wraps to the room the panel has. Docked along the bottom of the window (`window.panel.dock {panel:
//! "swatchStrip", anchor: "canvas", placement: {"Edge": "Bottom"}}`, or a drop on the bottom edge) the chips run
//! across in one line; in a dock column or a narrow floating window they wrap down the column, and scroll when they
//! do not fit. A dock column or floating window with no other panel in it narrows to one chip ([`least_size`]).
//!
//! A click on a chip, or Space or Enter on the focused chip, sets the fill (`paint.setFill`); a right-click, an
//! Alt-click, Shift+F10 (or the Menu key off macOS) on the focused chip, or a screen reader's context menu action
//! sets the stroke (`paint.setStroke`).
//! Neither changes which of the Fill and Stroke proxies is active. While a color field of a panel is active
//! ([`crate::color_fields`]), each of these gives the chip to that field instead, and the art keeps its paint.
//!
//! A chip dragged off the strip carries what the swatch's row in the Swatches panel carries ([`PanelDrag::Paint`]), so
//! art, a color field and the other panels take it as they take that row. The None chip carries no paint.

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
use super::swatches::{DragStart, index_of};
use crate::VectorcraftApp;
use crate::color_fields::{self, AreaOf};
use crate::panel_docking::PANEL_MIN_WIDTH;
use crate::panel_drag::PanelDrag;

/// The panel's id, as `window.panel` takes it.
pub const ID: &str = "swatchStrip";

/// The panel's icon: in the icon column, and in its message while no document is open.
pub const ICON: &str = "dc-swatches-panel";

/// The least size of the panel's body: one chip with the panel's padding around it, and beside the chip the scroll bar.
/// A chip is as high and wide as a control, which grows with the line height of the interface font.
pub fn least_size(style: &StyleCx<'_>) -> Vec2 {
    let chip = style.control().height + 2.0 * style.tokens.space.pad.regular;
    vec2(chip + style.tokens.size.handle.sm, chip)
}

/// One chip: its name, the color it shows (`None`: the None chip), the paint params a pick sends and what a drag carries.
struct Chip {
    name: String,
    color: Option<Srgba>,
    params: Value,
    drag: PanelDrag,
}

/// The None chip, then each color swatch of the active document in the Swatches panel's order (the swatches outside
/// any color group, then each group's), shown in the color its art shows: in a CMYK document, an out-of-gamut color as
/// its nearest CMYK reproduction. Gradient and pattern swatches are left out.
fn chips(app: &VectorcraftApp) -> Vec<Chip> {
    let Some(st) = app.session.active() else { return Vec::new() };
    let d = &st.doc;
    let index = index_of(app);
    let start = DragStart::of(st, Arc::clone(&index)).for_many();
    let none = Chip { name: tl!("None").to_owned(), color: None, params: json!({"none": true}), drag: PanelDrag::paint(Paint::None) };
    let swatches = d.swatches_iter().filter_map(|s| match super::swatches::shown(d, &index, s).0 {
        Paint::Solid { color, .. } => {
            let color = srgba(&indicator_color(app, color));
            Some(Chip { name: s.name.clone(), color: Some(color), params: json!({"swatch": s.name}), drag: start.swatch(&s.name) })
        }
        _ => None,
    });
    std::iter::once(none).chain(swatches).collect()
}

/// Sets the fill (`stroke`: the stroke) to the chip's paint, leaving the active proxy as it is. While a panel's color
/// field is active, that field takes the paint instead.
fn apply(app: &mut VectorcraftApp, chip: &Chip, stroke: bool) {
    if color_fields::take_swatch(app, &chip.params) {
        return;
    }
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
    // The drags also depend on the document's reverts and undo steps, which the version covers.
    let version = DragStart::of(st, index_of(app)).version(st.revision);
    let stamp = (st.uid, version, super::color_key(), crate::i18n::current());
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
    color_fields::note_area(app, ui, AreaOf::SwatchStrip, ui.available_rect_before_wrap().intersect(ui.clip_rect()));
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
                let out = swatch.id_salt(key).tooltip(chip.name.clone()).drag(Some(chip.drag.clone())).show(ui);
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
    use serde_json::json;
    use vectorcraft_engine::Session;

    use crate::VectorcraftApp;

    include!("../tests/support/panels/swatch_strip/tests.rs");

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

    #[test]
    fn the_strip_docks_along_the_bottom_edge_below_the_canvas() {
        let mut app = app();
        app.run("window.panel.dock", json!({"panel": super::ID, "anchor": "canvas", "placement": {"Edge": "Bottom"}})).unwrap();
        let layout = crate::panel_docking::layout_of(&app.ui);
        let root = layout.root.as_ref().expect("a docked layout");
        assert!(above(root, crate::panel_docking::CANVAS, super::ID), "the strip lies in a row below the canvas: {root:?}");
    }
}
