//! The Contextual Task Bar's members: its buttons, chips and fields, shown in one `MemoView` keyed on everything they
//! show. A pass that changes none of it replays them, also where a pan moved the bar: the bar's place is no input.

use std::sync::Arc;

use craft::behavior::{IconId, Mixed, Proposal};
use craft::color_ui::ui::{PaintChip, PaintChipSize};
use craft::theme::{Srgba, Variant};
use craft::ui::buttons::{Button, IconButton};
use craft::ui::contract::{Bind, MemoKey, MemoProps, MemoView, Outbox, PopupKind, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::display::Text;
use craft::ui::popover::Popover;
use craft::ui::primitives::{IconSpec, MixedMark};
use craft::ui::runtime::env::Env;
use craft::ui::style::UiTokens;
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::NodeKind;

use super::{
    Chip, Offer, TASK_BAR_CONNECTOR, TASK_BAR_CONSTRAIN, TASK_BAR_DIMENSION_TYPE, TASK_BAR_FIDELITY, TASK_BAR_TRANSFORM_MODE, TASK_BAR_UNITE,
    icon_only,
};
use crate::dock::inputs::generation;
use crate::field_grid::bar_lines;
use crate::panels::properties::{focus_off_canvas, previewing_type};
use crate::panels::{character, color, color_key, paint_chip_for, stroke, task_bar_paint_popover_open};
use crate::{VectorcraftApp, font_menu, free_transform};

/// What a click or an edit in the bar asks for.
pub(super) enum Picked {
    /// Run this command. The flag says whether Alt was held for the click.
    Run(&'static str, Value, bool),
    /// Show the Swatches panel: the Fill or the Stroke chip was clicked and is the active one now.
    Swatches,
}

/// What the members show in one pass, read from the app before the bar runs them.
pub(super) struct Shown {
    fill: Paint,
    stroke: Paint,
    /// Whether the selected objects' fills, and their strokes, differ ("?").
    mixed: (bool, bool),
    /// The Lock button's name and whether it is on.
    lock: (String, bool),
    /// Whether Connect or Join can run for the current selection.
    join: bool,
    /// The shortcut tooltip for Unite.
    unite_tip: Option<String>,
    /// A generation of every value the members show ([`generation`]).
    values: u64,
    /// Whether a Fill or Stroke chip opens its color palette at the chip (Task Bar Fill and Stroke Popovers).
    palettes: bool,
    /// Whether the members run in every pass: while an edit's preview can change what the type controls show without a
    /// command, and while a chip's palette is open.
    live: bool,
}

impl Shown {
    /// What the members of the bar that offers `offer` show now. `paints` is the selection's fill and stroke and whether
    /// each is mixed ([`super::chip_paints`]).
    pub(super) fn of(app: &mut VectorcraftApp, ctx: &egui::Context, offer: &Offer, paints: (Paint, Paint, bool, bool)) -> Self {
        let (fill, stroke, fill_mixed, stroke_mixed) = paints;
        let mixed = (fill_mixed, stroke_mixed);
        let palettes = app.session.prefs.task_bar_paint_popover;
        // The Lock button is on while Object › Lock › Selection is. Its tip names every key that command has on
        // this platform, as the menus write one.
        let name = crate::keymap::with_keys(tl!("Lock"), &crate::menus::all_shortcuts_of(app, "object.lock"));
        let lock = (name, crate::menus::enabled(app, "object.lock"));
        let join = offer.actions.iter().any(|(_, _, cmd, _)| *cmd == "path.join") && crate::menus::enabled(app, "path.join");
        let unite_tip = offer.actions.iter().find(|(_, _, cmd, _)| *cmd == TASK_BAR_UNITE).and_then(|(label, _, _, _)| {
            let members = !vectorcraft_engine::cmd::selected_member_modes(&app.session).is_empty();
            crate::panels::pathfinder::shape_mode_shortcut_tip(app, "object.pathfinder.unite", label, members, ctx.input(|i| i.modifiers.alt))
        });
        let type_shown = if offer.fonts { type_shown(app, ctx) } else { None };
        let tool = (offer.fidelity, offer.transform.clone(), offer.dimension.clone());
        let offered = (offer.actions.clone(), offer.chips.clone(), tool, offer.shape.is_some(), offer.connector.clone());
        // Only a chip that shows pictures its paint. The color conversions in use change how it does.
        let pictured = |chip, paint, mixed| {
            let digest = || stroke::paint_digest(&color::indicator_paint(app, paint));
            offer.chips.contains(&chip).then(|| (digest(), mixed, color_key(), app.session.fill_active, palettes))
        };
        let painted = (pictured(Chip::Fill, &fill, fill_mixed), pictured(Chip::Stroke, &stroke, stroke_mixed));
        let values = generation(ctx, "task-bar", (offered, painted, lock.clone(), join, unite_tip.clone(), type_shown, crate::i18n::current()));
        let live = (offer.fonts && previewing_type(app)) || task_bar_paint_popover_open(app);
        #[cfg(test)]
        let live = live || runs::every_pass();
        Shown { fill, stroke, mixed, lock, join, unite_tip, values, palettes, live }
    }
}

/// Whether the members run in every pass. Their key then changes in every pass, so the containers in them measure as
/// they do shown directly.
struct Live(bool);

impl MemoProps for Live {
    fn key(&self, key: &mut MemoKey) {
        if self.0 {
            key.changes_every_pass();
        } else {
            key.feed_hash(&0u8);
        }
    }
}

/// A generation of what the font family picker, the font style select and the Font Size field show and edit: the family
/// and style that typed text takes and those shown, the families an empty story mixes, the picker's settings, filters
/// and family sets, its sample text while a control outside the canvas has the keyboard focus (as an open picker has,
/// the only one that shows it), the size with its unit and edit target, whether a hovered row previews, and the fonts.
/// `None` with no type to show.
fn type_shown(app: &mut VectorcraftApp, ctx: &egui::Context) -> Option<u64> {
    let style = character::font_field_style(app)?;
    let hold = font_menu::hold(app);
    // A document in a window of its own shows its bar there.
    #[cfg(not(target_arch = "wasm32"))]
    crate::font_library::follow_menu(app, ctx);
    let shown = (character::shown_font(app, &style), character::empty_story_families(app));
    let fonts = (
        (style.font_family, style.font_style, shown),
        focus_off_canvas(app, ctx).then(|| font_menu::sample_text(app)),
        (hold.settings, hold.filters, hold.document, hold.recently_added, hold.library),
        app.session.prefs.font_preview,
        vectorcraft_text::layout_inputs(),
    );
    Some(generation(ctx, "task-bar-type", (fonts, character::size_inputs(app))))
}

#[derive(MemoProps)]
struct MembersProps<'a> {
    #[memo_props(covered_by = "values", reason = "the members read the app only where `values` and `live` follow it")]
    app: &'a mut VectorcraftApp,
    #[memo_props(covered_by = "values", reason = "`values` follows what the members show of the offer")]
    offer: &'a Offer,
    #[memo_props(covered_by = "values", reason = "`values` follows the paints and the Lock, Join and Unite buttons")]
    shown: &'a Shown,
    /// [`Shown::values`].
    values: u64,
    /// [`Shown::live`], and while the Shape Properties popover is open.
    live: Live,
    /// The width the members have.
    room: f32,
    picked: Outbox<'a, Picked>,
}

/// Shows the members of the bar that offers `offer` and adds what the user picked to `picked`. The members have the rest
/// of the bar's line up to its More Options button: they narrow to fit it, and wrap inside it when they cannot.
pub(super) fn show(app: &mut VectorcraftApp, ui: &mut Ui, offer: &Offer, shown: &Shown, picked: &mut Vec<Picked>) {
    let more = IconButton::new(IconId::new("more")).popup(PopupKind::Menu).label(tl!("More Options")).measure_in(ui, Proposal::Ideal);
    let room = (ui.available_rect_before_wrap().width() - ui.spacing().item_spacing.x - more.x).max(0.0);
    // The bar measures its content, in and outside its layer, before it shows it. The width there is another than where
    // the members show, so their view has no run to replay: the size they took in that width stands for them while they
    // show the same.
    let (at, sizing) = (ui.scope_id(), ui.is_sizing_pass());
    let tokens = Arc::clone(&Env::of(ui).tokens);
    let scale = ui.ctx().pixels_per_point();
    let key = MeasuredIn { at, values: shown.values, room, available: ui.available_size().x, tokens, scale };
    let keeps = sizing && !shown.live;
    let state = &app.canvas.task_bar_members;
    if keeps && let Some((_, size)) = state.measured.iter().find(|(of, _)| *of == key) {
        let _ = ui.allocate_space(*size);
        return;
    }
    let live = Live(shown.live || state.popover_in == Some(at));
    let props = MembersProps { app, offer, shown, values: shown.values, live, room, picked: Outbox::new(picked) };
    let ran = MemoView::new("task-bar-members", props, show_members).shown_out_of_view().show(ui);
    let state = &mut app.canvas.task_bar_members;
    let Some((x, y, popover)) = ran else { return };
    if keeps {
        state.measured.retain(|(of, _)| of.at != at || of.values == key.values);
        state.measured.truncate(MeasuredIn::KEPT - 1);
        state.measured.insert(0, (key, egui::vec2(x, y)));
    } else if !sizing && (popover || state.popover_in == Some(at)) {
        state.popover_in = popover.then_some(at);
    }
}

/// What the bar keeps of its members between passes.
#[derive(Default)]
pub struct MemberState {
    /// The `Ui` of the members whose Shape Properties popover is open.
    popover_in: Option<egui::Id>,
    /// The sizes the members took where the bar measures its content, the newest first. A run that shows the members
    /// drops them: what it ran for, a font that has loaded for one, can change their sizes too.
    measured: Vec<(MeasuredIn, egui::Vec2)>,
}

/// What a measured size follows: the `Ui`, what the members show ([`Shown::values`]), the width they have, the width the
/// bar's row has left, the theme and the display scale.
struct MeasuredIn {
    at: egui::Id,
    values: u64,
    room: f32,
    available: f32,
    tokens: Arc<UiTokens>,
    scale: f32,
}

impl MeasuredIn {
    /// How many sizes are kept: the bar measures in two widths in its layer and in two outside it, and two document
    /// windows can show one each.
    const KEPT: usize = 8;
}

impl PartialEq for MeasuredIn {
    fn eq(&self, other: &Self) -> bool {
        let of = |m: &Self| (m.at, m.values, m.room, m.available, m.scale);
        of(self) == of(other) && Arc::ptr_eq(&self.tokens, &other.tokens)
    }
}

/// Shows the members. Returns the size they took and whether their Shape Properties popover is open.
fn show_members(p: &mut MembersProps<'_>, ui: &mut Ui) -> (f32, f32, bool) {
    #[cfg(test)]
    runs::count();
    if !ui.is_sizing_pass() {
        p.app.canvas.task_bar_members.measured.clear();
    }
    if p.room.is_finite() {
        ui.set_max_width(p.room);
    }
    let popover = bar_lines(ui, |ui| row(p, ui));
    let size = ui.min_rect().size();
    (size.x, size.y, popover == Some(true))
}

/// The members, in the bar's order: the actions, the type controls and the chips. Returns whether the Shape Properties
/// popover is open.
fn row(p: &mut MembersProps<'_>, ui: &mut Ui) -> bool {
    let mut popover = false;
    let (app, offer, shown) = (&mut *p.app, p.offer, p.shown);
    for (label, icon, cmd, params) in &offer.actions {
        if *cmd == TASK_BAR_FIDELITY {
            // The Smooth tool's Fidelity, labeled, sets the tool's option once a typed or stepped value is
            // committed; Escape leaves the option as it was.
            if let Some(v) = offer.fidelity {
                Text::new(*label).show(ui);
                let events = crate::dialogs::freehand::fidelity_field(ui, "task-bar-fidelity", v, "smooth").edit.events;
                if let Some(x) = events.committed().and_then(|typed| typed.to_owned()).filter(|x| *x != v) {
                    p.picked.send(Picked::Run("tool.setOption", json!({"tool": "smooth", "values": {"fidelity": x}}), false));
                }
            }
        } else if *cmd == TASK_BAR_CONNECTOR {
            crate::toolbar::connector_bar(app, ui);
        } else if *cmd == TASK_BAR_CONSTRAIN {
            if let Some((mode, on)) = &offer.transform
                && let Some(on) = free_transform::constrain_toggle(ui, *on, mode)
            {
                p.picked.send(Picked::Run("tool.setOption", json!({"tool": "freeTransform", "values": {"constrain": on}}), false));
            }
        } else if *cmd == TASK_BAR_TRANSFORM_MODE {
            if let Some((mode, _)) = &offer.transform
                && let Some(picked) = free_transform::mode_buttons(ui, mode)
            {
                p.picked.send(Picked::Run("tool.setOption", json!({"tool": "freeTransform", "values": {"mode": picked}}), false));
            }
        } else if *cmd == TASK_BAR_DIMENSION_TYPE {
            crate::dialogs::dimension::mode_control(app, ui);
        } else if icon_only(cmd) {
            // Convert to Corner and to Smooth show their icon alone, named by their label, as production's did.
            if IconButton::new(IconSpec::svg(IconId::new(icon))).label(*label).show(ui).clicked() {
                p.picked.send(Picked::Run(cmd, params.clone(), false));
            }
        } else {
            let enabled = *cmd != "path.join" || shown.join;
            let mut button = Button::new(*label).variant(Variant::SECONDARY).icon(IconSpec::svg(IconId::new(icon))).enabled(enabled);
            if *cmd == TASK_BAR_UNITE
                && let Some(tip) = &shown.unite_tip
            {
                button = button.tooltip(tip.clone());
            }
            let button = button.show(ui);
            if button.clicked() {
                p.picked.send(Picked::Run(cmd, params.clone(), button.mods.alt));
            }
        }
    }
    // Type's font family, font style and Font Size, which act as the Character panel's do: on the
    // characters a Type tool selects, else on the selected type.
    if offer.fonts {
        character::task_bar(app, ui);
    }
    for chip in &offer.chips {
        match chip {
            Chip::Fill | Chip::Stroke => {
                let stroke = *chip == Chip::Stroke;
                let (paint, mixed) = if stroke { (&shown.stroke, shown.mixed.1) } else { (&shown.fill, shown.mixed.0) };
                if shown.palettes {
                    paint_chip_for(app, ui, stroke, paint, mixed, true);
                    continue;
                }
                let display = color::indicator_paint(app, paint);
                let value = if mixed { Mixed::Mixed } else { Mixed::Same(crate::paint_preview::well_paint(&display, &|_| None)) };
                // The fallback is unused: without the popover a click never switches the paint to Solid.
                let chip = PaintChip::new(chip.label(offer.shape.is_some()), Bind::given(value), Srgba::BLACK)
                    .popover(false)
                    .ring(stroke)
                    .mixed_mark(MixedMark::Question)
                    .chip_size(PaintChipSize::Compact)
                    .selected(app.session.fill_active != stroke)
                    .show(ui);
                if chip.clicked.is_some() {
                    app.session.fill_active = !stroke;
                    p.picked.send(Picked::Swatches);
                }
            }
            Chip::Recolor => {
                if IconButton::new(IconSpec::svg(IconId::new("palette"))).label(tl!("Recolor Artwork")).show(ui).clicked() {
                    p.picked.send(Picked::Run("ui.recolorDialog", json!({}), false));
                }
            }
            Chip::Lock => {
                if let Some(shape) = &offer.shape
                    && let NodeKind::Path { live: Some(live), .. } = &shape.kind
                {
                    // The shape's properties in a popover that stays open while its fields and its
                    // Corner dropdown are used; the popover keeps its own open state. While it is open the
                    // members run in every pass.
                    let props = IconButton::new(IconSpec::svg(IconId::new("shapes"))).label(tl!("Shape Properties")).show(ui);
                    popover = Popover::new(tl!("Shape Properties"), Bind::kept())
                        .overlay(|overlay| overlay.opened_by(&props.response, Trigger::Click))
                        .show(ui, |ui, _| crate::panels::transform::live_shape_rows(app, ui, shape, live, true))
                        .inner
                        .is_some();
                } else {
                    let (name, on) = shown.lock.clone();
                    if IconButton::new(IconSpec::svg(IconId::new("lock"))).label(name).enabled(on).show(ui).clicked() {
                        p.picked.send(Picked::Run("object.lock", json!({}), false));
                    }
                }
            }
        }
    }
    popover
}

#[cfg(test)]
pub(crate) mod runs {
    //! How often the members ran on this thread, and the switch that runs them in every pass.

    use std::cell::Cell;

    thread_local! {
        static RUNS: Cell<u64> = const { Cell::new(0) };
        static EVERY_PASS: Cell<bool> = const { Cell::new(false) };
    }

    pub(super) fn count() {
        RUNS.with(|runs| runs.set(runs.get() + 1));
    }

    /// How often the bar's members have run on this thread.
    pub(crate) fn total() -> u64 {
        RUNS.with(Cell::get)
    }

    pub(super) fn every_pass() -> bool {
        EVERY_PASS.with(Cell::get)
    }

    /// Makes this thread run the members in every pass with `on`, and only when what they show changed without it.
    pub(crate) fn run_in_every_pass(on: bool) {
        EVERY_PASS.with(|every| every.set(on));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::NodeId;

    #[test]
    fn another_empty_frames_family_changes_type_generation() {
        if !crate::testing::in_own_process("canvas::task_bar::members::tests::another_empty_frames_family_changes_type_generation") {
            return;
        }
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        let area = json!({"x": 10, "y": 10, "text": "", "font": "Source Sans 3", "area": {"width": 150, "height": 60}});
        let first = app.run("text.create", area).unwrap()["id"].as_u64().expect("text.create answers the new type's id");
        let second = app.run("text.thread.add", json!({"from": first, "rect": [200, 10, 150, 60]})).unwrap()["id"].as_u64();
        let second = NodeId(second.expect("text.thread.add answers the new frame's id"));
        app.run("select.set", json!({"ids": [first]})).unwrap();
        app.select_tool("type");
        app.session.set_tool_option("textSelection", &json!({"editing": first, "anchor": 0, "caret": 0}));
        app.run("select.all", json!({})).unwrap();

        let ctx = crate::testing::ui_context();
        let generation_for = |app: &mut VectorcraftApp, family: &str| {
            let doc = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
            let NodeKind::Text(text) = &mut doc.node_mut(second).unwrap().kind else { panic!("not text") };
            for run in &mut text.runs {
                run.style.font_family = family.into();
            }
            assert_eq!(character::empty_story_families(app), ["Source Sans 3", family]);
            type_shown(app, &ctx).expect("the task bar shows type controls")
        };
        let serif = generation_for(&mut app, "Source Serif 4");
        let mono = generation_for(&mut app, "JetBrains Mono");
        assert_ne!(mono, serif, "another family changes the generation");
        assert_eq!(type_shown(&mut app, &ctx), Some(mono), "the same story keeps the generation");
    }
}
