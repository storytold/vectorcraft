//! The Find and Replace colors of a Color condition, beside each other with a button between them that exchanges them:
//! each has a chip, an eyedropper and a clear button. The one clicked or focused is the app's active color field
//! ([`crate::color_fields`]), so the Swatch Strip and the Swatches panel give it their swatches. A click on the chip of
//! the active color opens the Color Picker. A color or None dragged from a panel onto the row sets it.

use craft::behavior::{ColumnWidth, IconId, Mixed};
use craft::color_ui::ui::DropperButton;
use craft::theme::ControlSize;
use craft::ui::buttons::IconButton;
use craft::ui::choice::{Swatch, SwatchFill};
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _, Sizing};
use craft::ui::display::Text;
use craft::ui::layout::{CellAlign, RowAlign};
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::env::Env;
use craft::ui::sections::DropAction;
use craft::ui::style::{StyleCx, TypeRole};
use egui::{Rect, Ui};
use serde_json::{Value, json};
use vectorcraft_color::value::color_value;
use vectorcraft_color::{Color, Paint};
use vectorcraft_engine::swatch_state::SwatchEdit;

use super::ConditionRow;
use crate::color_fields::{self, AreaOf, ColorField, ColorPick};
use crate::panel_drag::PanelDrag;
use crate::{VectorcraftApp, paint_preview};

/// The width left over for each side column.
const REST: ColumnWidth = ColumnWidth::fill(1.).giving_way();

/// The two colors beside each other, with the button that exchanges them between.
const BESIDE: [ColumnWidth; 3] = [REST, ColumnWidth::Content, REST];

/// The two colors and the button one under the other.
const STACKED: [ColumnWidth; 1] = [REST];

/// What the active color field is, as the panel shows it.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Live {
    active: Option<ColorField>,
    sampling: bool,
    /// The uid and the revert count of the active document, which decide what drags the fields take.
    document: Option<(u64, u64)>,
}

impl Live {
    /// Reads the active field, the eyedropper state and the active document.
    pub(super) fn of(app: &VectorcraftApp) -> Self {
        let document = app.session.active().map(|st| (st.uid, st.reverts));
        Live { active: color_fields::active(app), sampling: color_fields::sampling(app), document }
    }
}

/// What the colors report in a pass.
#[derive(Clone, Debug)]
pub(super) enum ColorAction {
    /// The field shows in this rect.
    Shown(ColorField, Rect),
    /// The field was clicked or focused.
    Activate(ColorField),
    /// The field's eyedropper was turned on or off.
    Sample(ColorField, bool),
    /// The Color Picker was asked for, to open on the color of the field, `None` for a field without one.
    OpenPicker(ColorField, Option<Color>),
    /// A drag from a panel was dropped on the field.
    Dropped(ColorField, Box<PanelDrag>),
}

impl ConditionRow {
    fn text(&self, replace: bool) -> &str {
        if replace { &self.replace_color } else { &self.find_color }
    }

    /// The picked color, while the text still shows it.
    fn pick(&self, replace: bool) -> Option<&ColorPick> {
        let pick = if replace { &self.replace_pick } else { &self.find_pick };
        pick.as_ref().filter(|pick| pick.text() == self.text(replace))
    }

    /// Shows `pick` in the Find color, or with `replace` in the Replace color.
    pub(super) fn set_pick(&mut self, replace: bool, pick: ColorPick) {
        let (text, kept) = if replace { (&mut self.replace_color, &mut self.replace_pick) } else { (&mut self.find_color, &mut self.find_pick) };
        *text = pick.text();
        *kept = Some(pick);
    }

    /// The color as a param of `art.find` and `art.replace`: the picked color, or the stored value; `None` when empty.
    pub(super) fn color_param(&self, replace: bool) -> Option<Value> {
        if let Some(pick) = self.pick(replace) {
            return Some(pick.param());
        }
        let text = self.text(replace).trim();
        (!text.is_empty()).then(|| json!(text))
    }

    /// The color as text, or `None` when empty. The name of a picked swatch keeps the spaces around it.
    pub(super) fn color_text(&self, replace: bool) -> Option<&str> {
        let text = self.text(replace);
        if self.pick(replace).is_some() {
            return Some(text);
        }
        Some(text.trim()).filter(|text| !text.is_empty())
    }

    /// The paint that the chip shows.
    fn color_paint(&self, replace: bool) -> Paint {
        match self.pick(replace) {
            Some(pick) => pick.paint().clone(),
            None => color_value(&json!(self.text(replace).trim())).map_or(Paint::None, Paint::solid),
        }
    }

    fn has_colors(&self) -> bool {
        [false, true].into_iter().any(|replace| !self.text(replace).trim().is_empty())
    }

    fn clear_color(&mut self, replace: bool) {
        let (text, pick) = if replace { (&mut self.replace_color, &mut self.replace_pick) } else { (&mut self.find_color, &mut self.find_pick) };
        text.clear();
        *pick = None;
    }

    fn swap_colors(&mut self) {
        std::mem::swap(&mut self.find_color, &mut self.replace_color);
        std::mem::swap(&mut self.find_pick, &mut self.replace_pick);
    }

    /// Follows the document's swatches: an edited swatch changes the picked color, and a pick whose swatch is gone keeps
    /// the color alone.
    pub(super) fn refresh_picks(&mut self, app: &VectorcraftApp) {
        for replace in [false, true] {
            if let Some(pick) = self.pick(replace).and_then(|pick| pick.refreshed(app)) {
                self.set_pick(replace, pick);
            }
        }
    }

    /// Updates both picks after a swatch edit, also one whose text is being changed. That text stays as typed.
    pub(super) fn follow_swatch_edit(&mut self, uid: u64, edit: &SwatchEdit) {
        self.change_picks(|pick| pick.after_swatch_edit(uid, edit));
    }

    /// Keeps the color of both picks without its swatch, also of one whose text is being changed. That text stays as
    /// typed.
    pub(super) fn forget_swatches(&mut self) {
        self.change_picks(ColorPick::without_swatch);
    }

    /// Puts what `change` makes of each pick in its place. The text follows only when it shows the pick.
    fn change_picks(&mut self, change: impl Fn(&ColorPick) -> Option<ColorPick>) {
        for replace in [false, true] {
            let shown = self.pick(replace).is_some();
            let kept = if replace { &mut self.replace_pick } else { &mut self.find_pick };
            let Some(pick) = kept.as_ref().and_then(&change) else { continue };
            if shown {
                self.set_pick(replace, pick);
            } else {
                *kept = Some(pick);
            }
        }
    }
}

/// Whether the two colors have room beside each other: each needs a chip, an eyedropper and a clear button.
fn fit_beside(ui: &Ui) -> bool {
    let env = Env::of(ui);
    let control = StyleCx::of_env(ui.ctx(), &env).control().height;
    let gap = env.tokens.tokens().space.gap.inline;
    let side = 3. * control + 2. * gap;
    ui.available_width() >= 2. * side + control + 2. * gap
}

/// The Find and Replace colors of `row`.
pub(super) fn show(ui: &mut Ui, row: &mut ConditionRow, live: Live, actions: &mut Vec<ColorAction>) {
    let beside = fit_beside(ui);
    let (columns, icon): (&'static [ColumnWidth], _) = if beside { (&BESIDE, "arrow-left-right") } else { (&STACKED, "arrow-up-down") };
    Grid::new(columns).fill_width().cells(CellAlign::Top).id_salt(("fra-colors", row.id)).show(ui, |ui, _| {
        side(ui, row, false, false, live, actions);
        let swap = IconButton::new(IconSpec::svg(IconId::new(icon)))
            .label(tl!("Swap Find and Replace Colors"))
            .tooltip(tl!("Swap Find and Replace Colors"))
            .enabled(row.has_colors())
            .id_salt(("fra-swap", row.id));
        if swap.show(ui).clicked() {
            row.swap_colors();
        }
        side(ui, row, true, beside, live, actions);
    });
}

/// One color: its caption, its chip, its eyedropper and a clear button. `mirrored` puts the chip at the end.
fn side(ui: &mut Ui, row: &mut ConditionRow, replace: bool, mirrored: bool, live: Live, actions: &mut Vec<ColorAction>) {
    let field = ColorField::FindReplaceArt { row: row.id, replace };
    let edge = if mirrored { RowAlign::End } else { RowAlign::Start };
    Stack::new().id_salt(("fra-color", row.id, replace)).show(ui, |ui, _| {
        Row::new().fill_width().align(edge).show(ui, |ui, _| {
            Text::new(if replace { tl!("Replace:") } else { tl!("Find:") }).role(TypeRole::Caption).show(ui);
        });
        let line = DropAction::<PanelDrag>::new(move |drag| color_fields::takes_drag(drag, live.document));
        let line = line.sizing(Sizing::FillWidth).id_salt(("fra-drop", row.id, replace)).show(ui, |ui, _| {
            Row::new().fill_width().wrap(false).align(edge).show(ui, |ui, _| {
                let dropper_label = if replace { tl!("Take the Replace color from the art") } else { tl!("Take the Find color from the art") };
                let clear_label = if replace { tl!("Clear Replace Color") } else { tl!("Clear Find Color") };
                let has_color = !row.text(replace).trim().is_empty();
                let on = live.sampling && live.active == Some(field);
                let clear = IconButton::new(IconSpec::svg(IconId::new("x"))).label(clear_label).tooltip(clear_label).enabled(has_color).id_salt((
                    "fra-color-clear",
                    row.id,
                    replace,
                ));
                if mirrored {
                    if clear.show(ui).clicked() {
                        row.clear_color(replace);
                    }
                    if let Some(on) = DropperButton::new(dropper_label, Bind::given(on)).show(ui).edit.value() {
                        actions.push(ColorAction::Sample(field, *on));
                    }
                    chip(ui, row, field, live, actions);
                } else {
                    chip(ui, row, field, live, actions);
                    if let Some(on) = DropperButton::new(dropper_label, Bind::given(on)).show(ui).edit.value() {
                        actions.push(ColorAction::Sample(field, *on));
                    }
                    if clear.show(ui).clicked() {
                        row.clear_color(replace);
                    }
                }
            });
        });
        if let Some(drag) = line.output.dropped {
            actions.push(ColorAction::Dropped(field, Box::new(drag)));
        }
        if !ui.is_sizing_pass() {
            actions.push(ColorAction::Shown(field, ui.min_rect().intersect(ui.clip_rect())));
        }
    });
}

fn chip(ui: &mut Ui, row: &ConditionRow, field: ColorField, live: Live, actions: &mut Vec<ColorAction>) {
    let ColorField::FindReplaceArt { replace, .. } = field else { return };
    let label = if replace { tl!("Pick Replace Color") } else { tl!("Pick Find Color") };
    let paint = row.color_paint(replace);
    let value_text = row.pick(replace).map(ColorPick::text).unwrap_or_else(|| row.text(replace).trim().to_owned());
    let has_value = row.color_param(replace).is_some();
    let active = live.active == Some(field);
    let hint = if active { tl!("Click a swatch to use its color, or click here to choose a color") } else { tl!("Click to take a swatch's color") };
    let tip = if value_text.is_empty() { hint.to_owned() } else { format!("{value_text} — {hint}") };
    let mut chip = match (has_value, paint.color()) {
        (false, _) => Swatch::with_fill(label, SwatchFill::Empty),
        (true, None) => Swatch::with_fill(label, SwatchFill::None),
        (true, Some(color)) => {
            Swatch::with_fill(label, SwatchFill::Color(Mixed::Same(crate::panels::srgba(&color)))).face(paint_preview::rect_face(&paint))
        }
    }
    .size(ControlSize::Sm)
    .selected(active)
    .tooltip(tip)
    .id_salt(("fra-swatch", row.id, replace));
    if !value_text.is_empty() {
        chip = chip.description(value_text);
    }
    let chip = chip.show(ui);
    // A click's own focus comes with its press, before the click says what it does.
    let by_pointer = ui.input(|i| i.pointer.any_down() || i.pointer.any_released());
    if chip.clicked && active {
        actions.push(ColorAction::OpenPicker(field, paint.color()));
    } else if chip.clicked || chip.response.gained_focus() && !by_pointer {
        actions.push(ColorAction::Activate(field));
    }
}

/// Carries out what the colors reported in this pass of `ui`.
pub(super) fn run(app: &mut VectorcraftApp, ui: &Ui, actions: Vec<ColorAction>) -> Result<(), String> {
    let mut opened = Ok(());
    for action in actions {
        if !matches!(action, ColorAction::Shown(..)) {
            ui.ctx().request_repaint();
        }
        match action {
            ColorAction::Shown(field, rect) => color_fields::note_area(app, ui, AreaOf::Field(field), rect),
            ColorAction::Activate(field) => color_fields::activate(app, field),
            ColorAction::Sample(field, on) => color_fields::set_sampling(app, field, on),
            ColorAction::OpenPicker(ColorField::FindReplaceArt { row, replace }, color) => {
                opened = crate::dialogs::color_picker::open_for_find_replace_art(app, row, replace, color).map(drop);
            }
            ColorAction::OpenPicker(ColorField::SearchReplace { row, replace }, color) => {
                opened = crate::dialogs::color_picker::open_for_search_replace(app, row, replace, color).map(drop);
            }
            ColorAction::Dropped(field, drag) => color_fields::take_drop(app, field, &drag),
        }
    }
    opened
}
