//! Layer Options (double-click a layer row, or ≡ › Options for Selection…) and the same dialog for
//! a new layer or sublayer (≡ › New Layer…, Alt-click Create New Layer). Objects' rows get Name,
//! Show and Lock only.
//!
//! Fields: `ids` (the rows edited; none for a new layer), `mode` (`edit`, `new` or `newSublayer`),
//! `layer` (the rows are layers), `name`, `color` (a preset's name such as "Light Blue", or
//! `#rrggbb`), `template`, `locked`, `visible`, `printable`, `preview`, `dimImages`,
//! `dimPercent` and `dimAllArt`. OK runs `layer.setProps`, `layer.new` or `layer.newSublayer`. For several rows
//! the dialog shows the first row's settings, and OK sends only the ones set in the dialog.
//! Existing rows keep their stored names unless Name is edited; unchanged approval adds no Undo step.

use std::cell::RefCell;

use craft::behavior::CancelReason;
// PLAN: `craft::color_ui` and `craft::theme` need the `craft` facade (feature `color-ui`) in ui-egui's Cargo.toml, which has only `craft-ui`; the owner of the craft-libs pin adds it.
use craft::color_ui::ui::{ChosenColor, ColorChoice, NamedColor};
use craft::theme::Srgba;
use craft::theme::variant::Tone;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, FieldRefusal, HeldAnswer, HeldOk, StackDialog, dialog_id};
use craft::ui::display::Text;
use craft::ui::form::Field;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::patterns::form_dialogs::{FormDialog, ResetFooter, ResetPick};
use craft::ui::runtime::env::{Label, UnitKind};
use craft::ui::runtime::overlay::CloseReason;
use craft::ui::runtime::requests::ColorRequest;
use craft::ui::text::{NumberField, TextField};
use serde_json::{Value, json};
use vectorcraft_color::value::hex_with_alpha;
use vectorcraft_doc::{LAYER_COLORS, LayerColor, Node, NodeId, NodeKind};

use crate::VectorcraftApp;

/// The key of the Layer Options dialog.
pub const KEY: &str = "ui.layerOptions";

/// The preset a layer without a colour of its own shows.
const FALLBACK_COLOR: &str = "Light Blue";

/// The fields a dialog sets, as `ui.dialog.set` names them.
const FIELDS: [&str; 10] = ["name", "color", "template", "visible", "preview", "locked", "printable", "dimImages", "dimPercent", "dimAllArt"];

/// The first row's Template, Lock, Dim Images and percentage as the dialog opened, for several rows.
#[derive(Clone, Debug, PartialEq)]
struct Opened {
    template: bool,
    locked: bool,
    dim_images: bool,
    dim_percent: f64,
}

/// The settings the dialog edits, with the marks of the ones set in it.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerOptionsValue {
    name: String,
    color: ChosenColor,
    /// The custom colour, once one was picked or the layer has one.
    custom: Option<Srgba>,
    template: bool,
    visible: bool,
    preview: bool,
    locked: bool,
    printable: bool,
    dim_images: bool,
    dim_percent: f64,
    dim_all_art: bool,
    /// The rows are layers (not objects).
    layer: bool,
    /// More than one row is edited.
    many: bool,
    /// `edit`, `new` or `newSublayer`.
    mode: &'static str,
    ids: Vec<u64>,
    /// The fields set in the dialog, by its controls or `ui.dialog.set`.
    pub set: Vec<&'static str>,
    /// While a typed percentage runs: whether the percentage was set in the dialog when the typing began.
    dim_set_before_typing: Option<bool>,
    opened: Option<Opened>,
}

impl Default for LayerOptionsValue {
    fn default() -> Self {
        LayerOptionsValue {
            name: String::new(),
            color: ChosenColor::Named(FALLBACK_COLOR.to_owned()),
            custom: None,
            template: false,
            visible: true,
            preview: true,
            locked: false,
            printable: true,
            dim_images: false,
            dim_percent: 50.0,
            dim_all_art: false,
            layer: false,
            many: false,
            mode: "edit",
            ids: Vec::new(),
            set: Vec::new(),
            dim_set_before_typing: None,
            opened: None,
        }
    }
}

/// `rgb` as a colour.
pub fn srgb([r, g, b]: [u8; 3]) -> Srgba {
    Srgba::rgb(f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0)
}

/// `color` as 8-bit channels; alpha is dropped.
pub fn rgb8(color: Srgba) -> [u8; 3] {
    color.to_rgb_array().map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// `#rrggbb` for `color`, whatever its alpha.
fn hex_of(color: Srgba) -> String {
    let [r, g, b] = rgb8(color);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// A layer colour as the dialog holds it: a preset's name, else the custom colour.
fn chosen_of(c: LayerColor) -> (ChosenColor, Option<Srgba>) {
    match c {
        LayerColor::Preset(i) => (ChosenColor::Named(LAYER_COLORS.get(i as usize).map_or(FALLBACK_COLOR, |(n, _)| *n).to_owned()), None),
        LayerColor::Custom(rgb) => (ChosenColor::Custom, Some(srgb(rgb))),
    }
}

impl LayerOptionsValue {
    /// Records that `field` was set.
    fn mark(&mut self, field: &'static str) {
        if !self.is_set(field) {
            self.set.push(field);
        }
    }

    /// Whether `field` was set in the dialog.
    fn is_set(&self, field: &str) -> bool {
        self.set.contains(&field)
    }

    /// The check box `key` names.
    fn flag(&self, key: &str) -> bool {
        match key {
            "template" => self.template,
            "visible" => self.visible,
            "preview" => self.preview,
            "locked" => self.locked,
            "printable" => self.printable,
            "dimImages" => self.dim_images,
            "dimAllArt" => self.dim_all_art,
            _ => false,
        }
    }

    /// Sets the check box `key` as its control does, and records it. Template also sets Lock and Dim Images.
    fn set_flag(&mut self, key: &'static str, on: bool) {
        match key {
            "template" if on != self.template => return self.set_template(on),
            "template" => {}
            "visible" => self.visible = on,
            "preview" => self.preview = on,
            "locked" => self.locked = on,
            "printable" => self.printable = on,
            "dimImages" => self.dim_images = on,
            "dimAllArt" => self.dim_all_art = on,
            _ => return,
        }
        self.mark(key);
    }

    /// Turns Template on or off. A template is locked and dims all its art, and turning Template
    /// off unlocks it and turns Dim Images off; a Dim Images that was set in the dialog keeps its value.
    /// For several rows, OK sends Lock and Dim Images only when they are set in the dialog. `layer.setProps` then locks each row that
    /// becomes a template and dims it to 50%, unless a percentage is set in the dialog, so the dialog shows 50%; it unlocks
    /// each row that stops being a template and stops dimming it.
    /// When Template is set back to the first row's value, Lock and Dim Images that were not set in
    /// the dialog show the first row's values again.
    fn set_template(&mut self, on: bool) {
        self.template = on;
        self.mark("template");
        self.locked = on;
        if !self.is_set("dimImages") {
            self.dim_images = on;
        }
        let Some(opened) = self.opened.clone() else { return };
        if opened.template == on {
            if !self.is_set("locked") {
                self.locked = opened.locked;
            }
            if !self.is_set("dimImages") {
                self.dim_images = opened.dim_images;
            }
            if !self.is_set("dimPercent") {
                self.dim_percent = opened.dim_percent;
            }
        } else if on && !self.is_set("dimPercent") {
            self.dim_percent = 50.0;
        }
    }

    /// The colour as `layer.setProps` takes it: a preset's name, else `#rrggbb`.
    fn color_text(&self) -> String {
        match (&self.color, self.custom) {
            (ChosenColor::Named(name), _) => name.clone(),
            (_, Some(custom)) => hex_of(custom),
            _ => FALLBACK_COLOR.to_owned(),
        }
    }

    /// Sets the colour from a preset's name (any case) or `#rrggbb`; `None` for anything else, `#rrggbbaa` included.
    fn set_color_text(&mut self, text: &str) -> Option<()> {
        if let Some((name, _)) = LAYER_COLORS.iter().find(|(n, _)| n.eq_ignore_ascii_case(text)) {
            self.color = ChosenColor::Named((*name).to_owned());
        } else if hex_with_alpha(text) {
            return None;
        } else {
            self.custom = Some(Srgba::from_hex(text)?);
            self.color = ChosenColor::Custom;
        }
        self.mark("color");
        Some(())
    }

    /// Whether the row of `key` shows: Name is for one row, the rest of the settings for layers.
    fn shows(&self, key: &str) -> bool {
        match key {
            "name" => !self.many,
            "visible" | "locked" => true,
            _ => self.layer,
        }
    }

    /// Whether the row of `key` takes input: a template is locked and printable as it is.
    fn takes_input(&self, key: &str) -> bool {
        !(self.layer && self.template && matches!(key, "locked" | "printable"))
    }

    fn heading(&self) -> &'static str {
        if self.layer || self.mode != "edit" { tl!("Layer Options") } else { tl!("Options") }
    }
}

/// The value for `n` (a layer or any other row).
/// `xml_id`: Preferences › Units › Identify Objects By › XML ID.
fn fields_of(n: &Node, xml_id: bool) -> LayerOptionsValue {
    let mut v = LayerOptionsValue { name: n.identify_label(xml_id), visible: n.visible, locked: n.locked, layer: n.is_layer(), ..Default::default() };
    if let NodeKind::Layer { color, template, printable, preview, dim_images, dim_all_art, .. } = &n.kind {
        (v.color, v.custom) = chosen_of(*color);
        v.template = *template;
        v.printable = *printable;
        v.preview = *preview;
        v.dim_images = dim_images.is_some();
        v.dim_percent = dim_images.unwrap_or(50) as f64;
        v.dim_all_art = *dim_all_art;
    }
    v
}

/// Opens the dialog on `value`.
fn open_value(app: &mut VectorcraftApp, value: LayerOptionsValue) -> Result<Value, String> {
    let st = app.session().active().ok_or("no document open")?;
    let dialogs = app.dialogs().ok_or("no window")?;
    dialogs.with(|host| host.open(LayerOptionsDialog::new(st.uid, st.reverts, value)));
    Ok(Value::Null)
}

/// `ui.layerOptions {ids?|id?}`: open Layer Options for rows (default: the highlighted rows, else
/// the current layer), filled in from the first.
pub fn open(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let st = app.session().active().ok_or("no document open")?;
    // Rows given are used as given: a malformed or unknown id fails rather than being skipped or
    // the dialog opening on the highlighted rows instead.
    let row = |v: &Value| -> Result<NodeId, String> {
        let id = NodeId(v.as_u64().ok_or_else(|| format!("object ids are non-negative integers, not {v}"))?);
        st.doc.node(id).map(|_| id).ok_or_else(|| "no such layer or object".to_string())
    };
    let ids: Vec<NodeId> = match (p.get("ids"), p.get("id")) {
        (Some(Value::Array(a)), _) => a.iter().map(row).collect::<Result<_, _>>()?,
        (Some(v), _) => return Err(format!("`ids` must be an array of object ids, not {v}")),
        (None, Some(v)) => vec![row(v)?],
        (None, None) => {
            let rows = st.highlighted_rows();
            if rows.is_empty() { st.current_layer().into_iter().collect() } else { rows }
        }
    };
    let first = ids.first().and_then(|id| st.doc.node(*id)).ok_or("no such layer or object")?;
    let xml_id = app.session().prefs.identify_objects_by == "xmlId";
    let mut v = fields_of(first, xml_id);
    v.many = ids.len() > 1;
    if v.many {
        v.opened = Some(Opened { template: v.template, locked: v.locked, dim_images: v.dim_images, dim_percent: v.dim_percent });
    }
    v.ids = ids.iter().map(|i| i.0).collect();
    open_value(app, v)
}

/// `ui.newLayer {sublayer?}`: Layer Options for a new layer (or sublayer), with the name and
/// colour it would get. In isolation mode a layer that would be outside the isolated art, where the
/// Layers panel does not list it, is an error.
pub fn open_new(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let st = app.session().active().ok_or("no document open")?;
    let sublayer = crate::menus::opt_bool(p, "sublayer")?.unwrap_or(false);
    if crate::panels::layers::new_layer_unlisted(st, sublayer, false) {
        return Err("exit isolation mode first".into());
    }
    let mut layers = vec![];
    st.doc.walk(|n| {
        if n.is_layer() {
            layers.push(n.display_name());
        }
    });
    let mut i = layers.len() + 1;
    while layers.contains(&format!("Layer {i}")) {
        i += 1;
    }
    let name = format!("Layer {i}");
    let name = if app.session().prefs.identify_objects_by == "xmlId" { vectorcraft_doc::xml_id::from_object_name(&name) } else { name };
    let (color, custom) = chosen_of(LayerColor::Preset((layers.len() % LAYER_COLORS.len()) as u8));
    let v = LayerOptionsValue { name, color, custom, layer: true, mode: if sublayer { "newSublayer" } else { "new" }, ..Default::default() };
    open_value(app, v)
}

/// A check box named `text`; the new state in the pass the user changed it.
pub fn check(ui: &mut egui::Ui, text: &'static str, on: bool, enabled: bool) -> Option<bool> {
    Checkbox::new(Bind::given(on)).label(text).id_salt(text).enabled(enabled).show(ui).value().copied()
}

/// The check box of `key`.
fn flag_row(ui: &mut egui::Ui, v: &mut LayerOptionsValue, key: &'static str, text: &'static str) {
    if let Some(on) = check(ui, text, v.flag(key), v.takes_input(key)) {
        v.set_flag(key, on);
    }
}

/// The dialog's rows; the colour request of Custom… goes to `requested`.
fn body(ui: &mut egui::Ui, v: &mut LayerOptionsValue, requested: &RefCell<Option<ColorRequest>>) {
    if v.shows("name") {
        Field::new(tl!("Name:")).id_salt("name").show(ui, |ui, _| {
            if TextField::new(tl!("Name:"), Bind::bound(&mut v.name)).show(ui).value().is_some() {
                v.mark("name");
            }
        });
    }
    if v.layer {
        Field::new(tl!("Color:")).id_salt("color").show(ui, |ui, _| {
            let named = LAYER_COLORS.iter().map(|&(n, c)| NamedColor::new(n, tl!(n), Some(srgb(c))));
            let out = ColorChoice::new(tl!("Color:"), &v.color).named(named).custom(v.custom).show(ui);
            if let Some(chosen) = out.chosen {
                v.color = chosen;
                v.mark("color");
            }
            // A second pass of the frame has no press: only a request keeps what the first pass asked for.
            if let Some(request) = out.pick_color {
                *requested.borrow_mut() = Some(request);
            }
        });
    }
    Row::new().show(ui, |ui, _| {
        Stack::new().show(ui, |ui, _| {
            if v.layer {
                flag_row(ui, v, "template", tl!("Template"));
            }
            flag_row(ui, v, "visible", tl!("Show"));
            if v.layer {
                flag_row(ui, v, "preview", tl!("Preview"));
                Row::new().show(ui, |ui, _| {
                    flag_row(ui, v, "dimImages", tl!("Dim Images to:"));
                    let field = NumberField::new(tl!("Dim Images to:"), Bind::given(Some(v.dim_percent)))
                        .range(0.0..=100.0)
                        .unit_kind(UnitKind::Percent)
                        .enabled(v.dim_images)
                        .show(ui);
                    let events = &field.edit.events;
                    if events.began() {
                        v.dim_set_before_typing = Some(v.is_set("dimPercent"));
                    }
                    if let Some(Some(percent)) = events.landed().copied() {
                        v.dim_percent = percent;
                        v.mark("dimPercent");
                    }
                    // A user rollback restores the percentage's mark; other cancels keep the host's mark.
                    if events.ended().is_some() {
                        if matches!(events.cancel_reason(), Some(CancelReason::Escape | CancelReason::Blur)) && v.dim_set_before_typing == Some(false)
                        {
                            v.set.retain(|field| *field != "dimPercent");
                        }
                        v.dim_set_before_typing = None;
                    }
                    flag_row(ui, v, "dimAllArt", tl!("Dim All Art"));
                });
            }
        });
        Stack::new().show(ui, |ui, _| {
            flag_row(ui, v, "locked", tl!("Lock"));
            if v.layer {
                flag_row(ui, v, "printable", tl!("Print"));
            }
        });
    });
}

/// The command and params OK runs. For several rows only the settings set in the dialog are sent,
/// so each row keeps its own values for the rest.
pub(crate) fn params(v: &LayerOptionsValue) -> (&'static str, Value) {
    let mut p = serde_json::Map::new();
    if !v.many && (v.mode != "edit" || v.is_set("name")) {
        p.insert("name".into(), json!(v.name));
    }
    p.insert("visible".into(), json!(v.visible));
    p.insert("locked".into(), json!(v.locked));
    if v.layer {
        p.insert("color".into(), json!(v.color_text()));
        p.insert("template".into(), json!(v.template));
        p.insert("printable".into(), json!(v.printable));
        p.insert("preview".into(), json!(v.preview));
        p.insert("dimImages".into(), if v.dim_images { json!(v.dim_percent.clamp(0.0, 100.0)) } else { json!(false) });
        if v.dim_all_art || v.is_set("dimAllArt") {
            p.insert("dimAllArt".into(), json!(v.dim_all_art));
        }
    }
    if v.many {
        // A percentage set in the dialog is sent whenever Dim Images is on, also when Dim Images
        // was turned on by Template.
        let percent = v.dim_images && v.is_set("dimPercent");
        p.retain(|k, _| v.is_set(k) || (k == "dimImages" && percent));
    }
    match v.mode {
        "new" => ("layer.new", Value::Object(p)),
        "newSublayer" => ("layer.newSublayer", Value::Object(p)),
        _ => {
            p.insert("ids".into(), json!(v.ids));
            ("layer.setProps", Value::Object(p))
        }
    }
}

/// The Layer Options dialog. OK files the value for [`pump`], which runs the command and answers it: a refusal keeps
/// the dialog open with the reason under its rows.
pub struct LayerOptionsDialog {
    id: DialogId,
    document: u64,
    reverts: u64,
    open: bool,
    /// The values the body edits.
    pub value: LayerOptionsValue,
    /// Unchanged approval is not an edit, even though the engine command records one.
    opening_params: Value,
    held: HeldAnswer<LayerOptionsValue>,
    /// The value the held OK was refused for: the reason shows until it changes.
    refused_at: Option<LayerOptionsValue>,
    /// The Custom… press, until the app takes it.
    pub color_request: Option<ColorRequest>,
}

impl LayerOptionsDialog {
    /// The dialog over `value`.
    fn new(document: u64, reverts: u64, value: LayerOptionsValue) -> Self {
        let opening_params = params(&value).1;
        LayerOptionsDialog {
            id: dialog_id(KEY),
            document,
            reverts,
            open: true,
            value,
            opening_params,
            held: HeldAnswer::new(),
            refused_at: None,
            color_request: None,
        }
    }

    /// The OK filed by the user, once.
    fn take_filed(&mut self) -> Option<LayerOptionsValue> {
        self.held.take()
    }

    /// The app's answer to the filed OK: `Ok` closes the dialog, `Err` keeps it open with the reason.
    fn answer(&mut self, answer: Result<(), Label>) {
        if answer.is_err() {
            self.refused_at = Some(self.value.clone());
        }
        self.held.answer(answer);
    }
}

impl StackDialog for LayerOptionsDialog {
    type Result = LayerOptionsValue;

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(KEY)
    }

    fn show(&mut self, ui: &mut egui::Ui, _: &DialogStack) -> Option<DialogResult<LayerOptionsValue>> {
        let finish = self.held.is_accepted();
        let refusal = self.held.refusal().map(|(reason, _)| reason.clone());
        let requested = RefCell::new(None);
        let latest = RefCell::new(None);
        let footer = ResetFooter::new(ui, None, true);
        let shown = FormDialog::new(self.value.heading(), Bind::bound(&mut self.value))
            .opened(Bind::bound(&mut self.open))
            .accept_stays_open(true)
            .ok_enabled(!self.held.is_waiting())
            .show(ui, |ui, form, v| {
                // A measuring run closes nothing: the real run of the same pass makes the close.
                if finish && !craft::ui::runtime::measure::active(ui.ctx()) {
                    form.request_close_as(CloseReason::Activated);
                }
                body(ui, v, &requested);
                if let Some(reason) = &refusal {
                    Text::new(reason.clone()).tone(Tone::Bad).show(ui);
                }
                *latest.borrow_mut() = Some(v.clone());
                true
            });
        if let Some(request) = requested.into_inner() {
            self.color_request = Some(request);
        }
        if self.refused_at.as_ref().is_some_and(|at| *at != self.value) {
            self.refused_at = None;
            self.held.clear_refusal();
        }
        if finish && matches!(shown.closed, Some(CloseReason::Activated)) {
            return Some(self.held.finish().map_or(DialogResult::Cancel, DialogResult::Ok));
        }
        // OK (the button, or Enter) files the value; the dialog stays open until the app answers.
        let pressed = footer.pick(shown.picked) == Some(ResetPick::Accept);
        if let Some(value) = shown.accepted.or_else(|| latest.into_inner().filter(|_| pressed)) {
            if !self.held.is_waiting() {
                self.held.file(value);
            }
            self.open = true;
            return None;
        }
        shown.closed.map(|_| DialogResult::Cancel)
    }

    fn confirm(&mut self, _: &egui::Context) -> Option<LayerOptionsValue> {
        if self.held.is_accepted() {
            return self.held.finish();
        }
        if !self.held.is_waiting() {
            self.held.file(self.value.clone());
        }
        None
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    fn json_fields(&self) -> Option<Value> {
        let v = &self.value;
        let mut f = serde_json::Map::new();
        for key in FIELDS.into_iter().filter(|key| v.shows(key)) {
            let value = match key {
                "name" => json!(v.name),
                "color" => json!(v.color_text()),
                "dimPercent" => json!(v.dim_percent),
                _ => json!(v.flag(key)),
            };
            f.insert(key.into(), value);
        }
        // The name is a field of one row; several rows show none but keep it in their fields.
        f.entry("name").or_insert_with(|| json!(v.name));
        f.insert("ids".into(), json!(v.ids));
        f.insert("mode".into(), json!(v.mode));
        f.insert("layer".into(), json!(v.layer));
        Some(Value::Object(f))
    }

    super::batch::sets_all_or_none!(value);

    fn set_json_field(&mut self, _: &egui::Context, field: &str, value: Value) -> Result<(), String> {
        if matches!(field, "ids" | "mode" | "layer") {
            return Err(FieldRefusal::ReadOnly.message(field));
        }
        let Some(key) = FIELDS.into_iter().find(|key| *key == field) else {
            return Err(FieldRefusal::Unknown.message(field));
        };
        let v = &mut self.value;
        if !v.shows(key) || !v.takes_input(key) {
            return Err(FieldRefusal::Inactive.message(field));
        }
        let rejects = || FieldRefusal::Rejects(&value).message(field);
        match key {
            "name" => {
                v.name = value.as_str().ok_or_else(rejects)?.to_owned();
                v.mark("name");
            }
            "color" => v.set_color_text(value.as_str().ok_or_else(rejects)?).ok_or_else(rejects)?,
            "dimPercent" => {
                v.dim_percent = value.as_f64().filter(|p| p.is_finite()).ok_or_else(rejects)?;
                v.mark("dimPercent");
            }
            _ => v.set_flag(key, value.as_bool().ok_or_else(rejects)?),
        }
        Ok(())
    }

    fn take_color_request(&mut self) -> Option<ColorRequest> {
        self.color_request.take()
    }

    fn answer_color(&mut self, key: &str, color: Srgba) {
        if key == ColorChoice::CUSTOM_KEY {
            self.value.custom = Some(color);
            self.value.color = ChosenColor::Custom;
            self.value.mark("color");
        }
    }
}

/// Runs the OK Layer Options filed: the command, once the isolation check passes. An invalid XML ID refusal keeps
/// the dialog open for correction; any other command error goes to the status line and closes it.
pub fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    // The closed dialog's answer was run when OK was filed.
    let _ = dialogs.with(|host| host.take::<LayerOptionsDialog>());
    let Some((id, document, reverts, value, opening_params)) = dialogs.with(|host| {
        let dialog = host.get_mut::<LayerOptionsDialog>()?;
        Some((dialog.id(), dialog.document, dialog.reverts, dialog.take_filed()?, dialog.opening_params.clone()))
    }) else {
        return;
    };
    let (cmd, p) = params(&value);
    let sublayer = match cmd {
        "layer.new" => Some(false),
        "layer.newSublayer" => Some(true),
        _ => None,
    };
    // Isolation mode can start while the dialog is open.
    let answer = match app.session().active().filter(|st| st.uid == document) {
        None => Err(tl_later!("Layer Options can only change the document it was opened for.").to_owned()),
        Some(st) if st.reverts != reverts => Err(tl_later!("The document was reverted. Reopen this dialog to continue.").to_owned()),
        Some(st) if sublayer.is_some_and(|sublayer| crate::panels::layers::new_layer_unlisted(st, sublayer, false)) => {
            Err("exit isolation mode first".to_owned())
        }
        _ => {
            let targets_exist = app.session().active().is_some_and(|st| value.ids.iter().all(|id| st.doc.node(NodeId(*id)).is_some()));
            if (cmd != "layer.setProps" || p != opening_params || !value.set.is_empty() || !targets_exist)
                && let Err(e) = app.run(cmd, p)
            {
                let invalid_xml_id = vectorcraft_engine::EngineError::BadParams {
                    cmd: cmd.into(),
                    msg: "Identify Objects By is XML ID: the name must be a valid XML ID (start with a letter, underscore or colon; no spaces)"
                        .into(),
                }
                .to_string();
                let refusal = (e == invalid_xml_id).then(|| e.clone());
                app.status(e);
                refusal.map_or(Ok(()), Err)
            } else {
                Ok(())
            }
        }
    };
    let answer = answer.map_err(|why| Label::from(app.refusal(id, why)));
    dialogs.with(|host| {
        if let Some(dialog) = host.get_mut::<LayerOptionsDialog>() {
            dialog.answer(answer);
        }
    });
    ctx.request_repaint();
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{LayerOptionsValue, Value};

    /// `params` of this module.
    pub fn params(v: &LayerOptionsValue) -> (&'static str, Value) {
        super::params(v)
    }
}
