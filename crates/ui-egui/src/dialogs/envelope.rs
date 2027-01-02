//! Object → Envelope Distort's dialogs, previewed live on the canvas; OK keeps the preview as one
//! undo step:
//!
//! - **Warp Options** (`envelopeWarp`): Make with Warp, or Reset with Warp for a selected envelope
//!   (`reset`). Fields `style` (one of the 15 warp styles), `horizontal` (`horizontal` | `vertical`),
//!   `bend`, `h` and `v` (%, -100..100).
//! - **Envelope Mesh** (`envelopeMesh`): Make with Mesh, or Reset with Mesh (`reset`, with
//!   `maintainShape`). Fields `rows`, `cols` (1..50).
//! - **Envelope Options** (`envelopeOptions`): the selected envelopes' options, or with none
//!   selected the options new envelopes get (no preview then). Fields `antiAlias`,
//!   `preserveShape` (`clippingMask` | `transparency`), `fidelity` (0..100),
//!   `distortAppearance`, `distortLinearGradients`, `distortPatternFills`.
//!
//! The Control bar's envelope controls ([`control_bar`]) live here too.
//!
//! They open with the selected envelope's values (`object.envelope.info`). A field in which the
//! selected envelopes differ opens mixed, and each envelope keeps its own value until one is set.
//! The menu items and shortcuts of Make with Warp and Make with Mesh open the Reset variant while
//! an envelope is selected, as the reference app's do.

use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicU64, Ordering};

use craft::behavior::{IconId, Mixed};
use craft::ui::buttons::{Button, IconButton};
use craft::ui::choice::{Radio, RadioGroup};
use craft::ui::contract::{Bind, Gap, Props as _, Show as _, ShowContainer as _, clicked};
use craft::ui::dialog::DialogId;
use craft::ui::display::Divider;
use craft::ui::form::Field;
use craft::ui::layout_components::Row;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::Label;
use craft::ui::text::NumberField;
use serde_json::{Map, Value, json};
use vectorcraft_doc::live::EnvelopeOptions;
use vectorcraft_doc::{EnvelopeKind, NodeKind};

use super::form::{fields_of, json_of};
use super::host::{HeldOptions, PreviewsOn as _, open_held_with, preview_canvas};
use super::preview::LivePreview;
use super::warp_effect::{percent_param, row_label, static_style, style_entries, style_param};
use crate::VectorcraftApp;

/// The dialog kinds.
pub const WARP: &str = "envelopeWarp";
pub const MESH: &str = "envelopeMesh";
pub const OPTIONS: &str = "envelopeOptions";

const MAKE_WARP: &str = "object.envelope.makeWithWarp";
const RESET_WARP: &str = "object.envelope.resetWithWarp";
const MAKE_MESH: &str = "object.envelope.makeWithMesh";
const RESET_MESH: &str = "object.envelope.resetWithMesh";
const OPTIONS_CMD: &str = "object.envelope.options";

/// Counts the opens, so a held Cancel of an earlier dialog leaves a later one's preview alone.
static OPENED: AtomicU64 = AtomicU64::new(0);

/// The open envelope dialog and the preview it keeps on the canvas.
pub(crate) struct Open {
    /// The hosted dialog.
    pub id: DialogId,
    /// Which of the three dialogs it is.
    pub kind: &'static str,
    /// The drawing and loaded contents that supplied the selection and defaults at opening.
    document: Option<(u64, u64)>,
    /// The envelope the dialog previews.
    pub preview: LivePreview,
    // PLAN: ef.C11's `Open` has no `generation`; the same kind reopened has the same id, so the id cannot tell the held Cancel of the replaced dialog from the new one's.
    /// Which open this is ([`OPENED`]).
    pub generation: u64,
}

impl Open {
    fn on_original_drawing(&self, app: &VectorcraftApp) -> bool {
        app.session.active().map(|st| (st.uid, st.reverts)) == self.document
    }

    fn cancel_preview(self, app: &mut VectorcraftApp) {
        if self.on_original_drawing(app) {
            self.preview.cancel(app);
        }
    }
}

/// The dialog's title.
fn heading(kind: &str, reset: bool) -> Label {
    Label::from(
        match kind {
            WARP => tl!("Warp Options"),
            MESH if reset => tl!("Reset Envelope Mesh"),
            MESH => tl!("Envelope Mesh"),
            _ => tl!("Envelope Options"),
        }
        .to_string(),
    )
}

/// A whole-number row clamped to 1..50.
fn count(key: &str, label: Label) -> Param {
    Param::new(key, label, ParamKind::int(Some(1), Some(50), 4))
}

/// A check box row.
fn check(key: &str, label: Label, default: bool) -> Param {
    Param::new(key, label, ParamKind::bool(default))
}

/// A group of radio buttons without a title over `(id, label)` options.
fn choices(key: &str, options: [(&str, Label); 2]) -> Param {
    let options = options.into_iter().map(|(id, label)| (id.to_owned(), label)).collect();
    Param::new(key, Label::Empty, ParamKind::radio(options, None))
}

/// The rows of the dialog `kind`.
fn params(kind: &str, fields: &DialogFields) -> Vec<Param> {
    match kind {
        WARP => vec![
            style_param("style", fields.text("style").unwrap_or("arc")),
            choices("horizontal", [("horizontal", row_label(tl!("Horizontal"))), ("vertical", row_label(tl!("Vertical")))]),
            percent_param("bend", row_label(tl!("Bend:")), 50.0),
            Param::section(row_label(tl!("Distortion"))),
            percent_param("h", row_label(tl!("Horizontal:")), 0.0),
            percent_param("v", row_label(tl!("Vertical:")), 0.0),
        ],
        MESH => vec![
            count("rows", row_label(tl!("Rows:"))),
            count("cols", row_label(tl!("Columns:"))),
            check("maintainShape", row_label(tl!("Maintain Envelope Shape")), true).visible_when("reset", true),
        ],
        _ => {
            // Gradients and patterns bend only with the appearance, which some of the envelopes bend while it is mixed.
            let with_appearance = |row: Param| if fields.is_mixed("distortAppearance") { row } else { row.enabled_when("distortAppearance", true) };
            vec![
                Param::section(row_label(tl!("Rasters"))),
                check("antiAlias", row_label(tl!("Anti-Alias")), true),
                Param::section(row_label(tl!("Preserve Shape Using:"))),
                choices("preserveShape", [("clippingMask", row_label(tl!("Clipping Mask"))), ("transparency", row_label(tl!("Transparency")))]),
                Param::new("fidelity", row_label(tl!("Fidelity:")), ParamKind::range(0.0, 100.0, 50.0, craft::ui::value_drag::SliderScale::Linear)),
                check("distortAppearance", row_label(tl!("Distort Appearance")), false),
                with_appearance(check("distortLinearGradients", row_label(tl!("Distort Linear Gradients")), false)),
                with_appearance(check("distortPatternFills", row_label(tl!("Distort Pattern Fills")), false)),
            ]
        }
    }
}

/// The settings that the dialog `kind` shows for an envelope, by their keys. An envelope of another kind has the values
/// that Reset with Warp and Reset with Mesh give it where they are left out, and a warp percentage outside -100..100 has
/// the nearest value in that range, as Reset with Warp takes it.
fn settings(kind: &str, shape: &EnvelopeKind, options: &EnvelopeOptions, fidelity: f64) -> Vec<(&'static str, Value)> {
    match kind {
        WARP => {
            let (style, numbers, horizontal) = match shape {
                EnvelopeKind::Warp { style, bend, h, v, horizontal, .. } => {
                    (static_style(style), [*bend, *h, *v].map(|n| n.clamp(-100.0, 100.0)), *horizontal)
                }
                _ => ("arc", [50.0, 0.0, 0.0], true),
            };
            let [bend, h, v] = numbers;
            vec![("style", json!(style)), ("horizontal", json!(horizontal)), ("bend", json!(bend)), ("h", json!(h)), ("v", json!(v))]
        }
        MESH => {
            let (rows, cols) = match shape {
                EnvelopeKind::Mesh { rows, cols, .. } => (*rows, *cols),
                _ => (4, 4),
            };
            vec![("rows", json!(rows)), ("cols", json!(cols))]
        }
        _ => vec![
            ("antiAlias", json!(options.anti_alias)),
            ("preserveShape", json!(options.preserve_shape.id())),
            ("fidelity", json!(fidelity)),
            ("distortAppearance", json!(options.distort_appearance)),
            ("distortLinearGradients", json!(options.distort_linear_gradients)),
            ("distortPatternFills", json!(options.distort_pattern_fills)),
        ],
    }
}

/// The keys of the dialog `kind` in which the selected envelopes differ. As in the commands that the dialog runs, a
/// selected object stands for itself or the nearest envelope around it, and an object of a symbol instance's art stands
/// for none.
fn differing(app: &VectorcraftApp, kind: &str) -> Vec<&'static str> {
    let Some(st) = app.session.active().filter(|st| st.selection.symbol_part.is_none()) else { return vec![] };
    let mut find = st.doc.nearest_finder();
    let mut envelopes =
        st.selection.objects.iter().filter_map(|id| match &find.nearest(*id, |n| matches!(n.kind, NodeKind::Envelope { .. }))?.kind {
            NodeKind::Envelope { kind: shape, options, fidelity, .. } => Some(settings(kind, shape, options, *fidelity)),
            _ => None,
        });
    let Some(first) = envelopes.next() else { return vec![] };
    let mut differs = vec![false; first.len()];
    for own in envelopes {
        for ((differs, (_, value)), (_, other)) in differs.iter_mut().zip(&first).zip(&own) {
            *differs |= value != other;
        }
    }
    first.into_iter().zip(differs).filter(|(_, differs)| *differs).map(|((key, _), _)| key).collect()
}

/// Does the menu item of command `id` open one of these dialogs?
pub fn opens(id: &str) -> bool {
    matches!(id, MAKE_WARP | RESET_WARP | MAKE_MESH | RESET_MESH | OPTIONS_CMD)
}

/// Open the dialog command `id`'s menu item opens, with the selected envelope's values. The fields in which several
/// selected envelopes differ open mixed.
pub fn open(app: &mut VectorcraftApp, id: &str) -> Result<Value, String> {
    let info = app.session.execute("object.envelope.info", &json!({})).map_err(|e| e.to_string())?;
    let envelope = !info["id"].is_null();
    if matches!(id, RESET_WARP | RESET_MESH) && !envelope {
        return Err("select an envelope".into());
    }
    let num = |k: &str, d: f64| info[k].as_f64().unwrap_or(d);
    let (kind, fields) = match id {
        MAKE_WARP | RESET_WARP => {
            let warp = info["type"] == "warp";
            let own = |k: &str, d: f64| if warp { num(k, d).clamp(-100.0, 100.0) } else { d };
            let style = if warp { info["style"].clone() } else { json!("arc") };
            let horizontal = if !warp || info["horizontal"] != false { "horizontal" } else { "vertical" };
            (
                WARP,
                json!({"reset": envelope, "style": style, "horizontal": horizontal, "bend": own("bend", 50.0), "h": own("h", 0.0), "v": own("v", 0.0)}),
            )
        }
        MAKE_MESH | RESET_MESH => {
            let mesh = info["type"] == "mesh";
            let own = |k: &str| if mesh { info[k].as_i64().unwrap_or(4) } else { 4 };
            (MESH, json!({"reset": envelope, "rows": own("rows"), "cols": own("cols"), "maintainShape": true}))
        }
        OPTIONS_CMD => {
            let mut f = json!({"__envelope": envelope});
            for k in ["antiAlias", "preserveShape", "fidelity", "distortAppearance", "distortLinearGradients", "distortPatternFills"] {
                f[k] = info[k].clone();
            }
            (OPTIONS, f)
        }
        _ => return Err(format!("`{id}` has no envelope dialog")),
    };
    open_dialog(app, kind, fields.as_object().cloned().unwrap_or_default(), envelope)
}

/// Opens the hosted dialog `kind` over `values`, replacing an open envelope dialog; with no envelope selected the
/// Options dialog sets the defaults for new envelopes and has nothing to preview.
fn open_dialog(app: &mut VectorcraftApp, kind: &'static str, values: Map<String, Value>, envelope: bool) -> Result<Value, String> {
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let document = app.session.active().map(|st| (st.uid, st.reverts));
    if let Some(previous) = app.effect_dialogs.envelope.take() {
        let id = previous.id;
        previous.cancel_preview(app);
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| host.cancel_by_id(&ctx, id));
        }
    }
    let mut fields = fields_of(&params(kind, &DialogFields::new()), &values);
    for key in differing(app, kind) {
        fields.set_mixed(key);
    }
    let canvas = preview_canvas(app);
    let dialog = HostedParamDialog::command(&ctx, kind, fields, move |fields| {
        let reset = fields.bool("reset").unwrap_or(false);
        ParamDialog::command(kind, heading(kind, reset), params(kind, fields))
            .previews_on(kind != OPTIONS || envelope, canvas)
            .values(Bind::bound(fields))
    });
    let generation = OPENED.fetch_add(1, Ordering::Relaxed);
    let cancel = Box::new(move |app: &mut VectorcraftApp| {
        if app.effect_dialogs.envelope.as_ref().is_some_and(|open| open.generation == generation)
            && let Some(open) = app.effect_dialogs.envelope.take()
        {
            open.cancel_preview(app);
        }
    });
    let id = open_held_with(app, dialog, accept, HeldOptions { cancel: Some(cancel), ..Default::default() }).ok_or("no window")?;
    app.effect_dialogs.envelope = Some(Open { id, kind, document, preview: LivePreview::default(), generation });
    Ok(Value::Null)
}

/// OK: keeps the preview as one undo step. A refused command keeps the dialog open.
fn accept(app: &mut VectorcraftApp, result: &ParamResult) -> Result<(), String> {
    let Some(open) = app.effect_dialogs.envelope.as_ref().filter(|open| open.id == result.id) else {
        return Err("the envelope dialog is gone".into());
    };
    if !open.on_original_drawing(app) {
        if app.session.active().map(|st| st.uid) == open.document.map(|(uid, _)| uid) {
            return Err(tl!("The document was reverted. Reopen this dialog to continue.").into());
        }
        return Err(tl!("Return to the original drawing to apply the envelope").into());
    }
    let kind = open.kind;
    let (cmd, p, _) = command(kind, &json_of(&params(kind, &result.fields), &result.fields));
    let Open { id, document, preview, generation, .. } = app.effect_dialogs.envelope.take().ok_or("the envelope dialog is gone")?;
    match preview.commit(app, cmd, p) {
        Ok(_) => Ok(()),
        Err(e) => {
            // The attempt ended the preview; the next pass starts a new one over the same values. Nothing to undo
            // when no interaction was open, so the answer is not needed.
            let _ = app.session.cancel_interaction();
            app.effect_dialogs.envelope = Some(Open { id, kind, document, preview: LivePreview::default(), generation });
            Err(e)
        }
    }
}

/// The command OK runs, its parameters and the preview's undo label. A mixed field has no value in `f` and stays out of
/// the parameters, so each envelope keeps its own value.
fn command(kind: &str, f: &Map<String, Value>) -> (&'static str, Value, &'static str) {
    let given = |keys: &[&str]| Value::Object(keys.iter().filter_map(|key| Some(((*key).to_owned(), f.get(*key)?.clone()))).collect());
    let flag = |k: &str, d: bool| f.get(k).and_then(Value::as_bool).unwrap_or(d);
    let reset = flag("reset", false);
    match kind {
        WARP => {
            let mut p = given(&["style", "bend", "h", "v"]);
            if let Some(orientation) = f.get("horizontal").and_then(Value::as_str) {
                p["horizontal"] = json!(orientation != "vertical");
            }
            if reset { (RESET_WARP, p, "Reset with Warp") } else { (MAKE_WARP, p, "Make Envelope") }
        }
        MESH => {
            let mut p = given(&["rows", "cols"]);
            if reset {
                p["maintainShape"] = json!(flag("maintainShape", true));
                (RESET_MESH, p, "Reset with Mesh")
            } else {
                (MAKE_MESH, p, "Make Envelope")
            }
        }
        _ => {
            let p = given(&["fidelity", "preserveShape", "antiAlias", "distortAppearance", "distortLinearGradients", "distortPatternFills"]);
            (OPTIONS_CMD, p, "Envelope Options")
        }
    }
}

/// Runs the preview of the open envelope dialog from its values, once per frame: its Preview box decides whether the
/// canvas shows them. The dialog's Cancel rolls the preview back through the held record's cancel.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(mut open) = app.effect_dialogs.envelope.take() else { return };
    if !open.on_original_drawing(app) {
        app.effect_dialogs.envelope = Some(open);
        return;
    }
    let shown = app
        .dialogs()
        .and_then(|dialogs| dialogs.with(|host| host.get_mut_by_id::<HostedParamDialog>(open.id).map(|d| (d.is_previewing(), d.fields().clone()))));
    if let Some((on, fields)) = shown {
        let (cmd, p, label) = command(open.kind, &json_of(&params(open.kind, &fields), &fields));
        // PLAN: the sheet's `LivePreview::run` has no undo label; wg.A20's contract row passes one first.
        // The answer is not used: a refused preview is reported on the status line.
        open.preview.run(app, on, label, cmd, &p);
    }
    app.effect_dialogs.envelope = Some(open);
}

/// The settings that the Control bar shows for the selected envelopes. One in which they differ is mixed, or `None` for a
/// number.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Bar {
    /// The settings of the selected warps. Envelopes of another kind beside them have none of these settings, and
    /// setting one leaves them as they are.
    Warp { style: Mixed<&'static str>, bend: Option<f64>, h: Option<f64>, v: Option<f64>, horizontal: Mixed<bool> },
    /// The rows and columns while every selected envelope is a mesh: setting them makes each selected envelope a mesh.
    Mesh { rows: Option<u32>, cols: Option<u32> },
    /// No settings: no warp is selected, and a top object shapes at least one of the envelopes.
    TopObject,
}

/// What [`bar_of`] finds, for (document uid, revision).
pub(crate) type BarCache = ((u64, u64), Option<(Mixed<bool>, Bar)>);

/// Whether the contents of the selected envelopes are being edited, and the settings of the envelopes. `None` without an
/// envelope. As in the commands that the bar runs, a selected object stands for itself or the nearest envelope around
/// it, and an object of a symbol instance's art stands for none.
fn bar_of(app: &VectorcraftApp) -> Option<(Mixed<bool>, Bar)> {
    let st = app.session.active().filter(|st| st.selection.symbol_part.is_none())?;
    let mut find = st.doc.nearest_finder();
    let (mut edited, mut top_object) = (vec![], false);
    let (mut warps, mut grids) = (vec![], vec![]);
    for id in &st.selection.objects {
        let envelope = find.nearest(*id, |n| matches!(n.kind, NodeKind::Envelope { .. }));
        let Some(NodeKind::Envelope { kind, editing, .. }) = envelope.map(|n| &n.kind) else { continue };
        edited.push(*editing);
        match &**kind {
            EnvelopeKind::Warp { style, bend, h, v, horizontal, .. } => warps.push((static_style(style), [*bend, *h, *v], *horizontal)),
            EnvelopeKind::Mesh { rows, cols, .. } => grids.push((*rows, *cols)),
            EnvelopeKind::TopObject { .. } => top_object = true,
        }
    }
    if edited.is_empty() {
        return None;
    }
    let editing = shared(&edited, |editing| *editing).map_or(Mixed::Mixed, Mixed::Same);
    let bar = if !warps.is_empty() {
        let number = |k: usize| shared(&warps, |(_, numbers, _)| numbers[k]);
        Bar::Warp {
            style: shared(&warps, |(style, ..)| *style).map_or(Mixed::Mixed, Mixed::Same),
            bend: number(0),
            h: number(1),
            v: number(2),
            horizontal: shared(&warps, |(.., horizontal)| *horizontal).map_or(Mixed::Mixed, Mixed::Same),
        }
    } else if top_object {
        Bar::TopObject
    } else {
        Bar::Mesh { rows: shared(&grids, |(rows, _)| *rows), cols: shared(&grids, |(_, cols)| *cols) }
    };
    Some((editing, bar))
}

/// What `of` gives for every one of `items`; `None` when it differs between them, and without items.
fn shared<T, V: PartialEq>(items: &[T], of: impl Fn(&T) -> V) -> Option<V> {
    let first = of(items.first()?);
    items.iter().all(|item| of(item) == first).then_some(first)
}

/// [`bar_of`], looked up once per (document uid, revision): the bar asks for it on every pass.
fn shown_bar(app: &mut VectorcraftApp) -> Option<(Mixed<bool>, Bar)> {
    let key = app.session.active().map(|st| (st.uid, st.revision))?;
    if let Some((kept, bar)) = app.canvas.envelope_bar
        && kept == key
    {
        return bar;
    }
    let bar = bar_of(app);
    app.canvas.envelope_bar = Some((key, bar));
    bar
}

/// One member of the bar's envelope group: it leaves the bar whole, with the others of its rank, when the row is short.
fn member(ui: &mut egui::Ui, mut body: impl FnMut(&mut egui::Ui)) {
    Row::new().gap(Gap::Item).fit_rank(crate::chrome::rank::GROUP).show(ui, |ui, _| body(ui));
}

/// A labelled whole-number field of the bar over `range`, blank without a `value`; the value a commit gave.
fn field(
    ui: &mut egui::Ui,
    key: &'static str,
    caption: Label,
    value: Option<f64>,
    range: RangeInclusive<f64>,
    unit: Option<&'static str>,
) -> Option<f64> {
    let mut committed = None;
    Field::new(caption.clone()).id_salt(key).show(ui, |ui, _| {
        let mut number = NumberField::new(caption.clone(), Bind::given(value)).range(range.clone()).commit_decimals(0);
        if let Some(unit) = unit {
            number = number.unit(unit);
        }
        if let Some(&n) = number.show(ui).edit.events.committed() {
            committed = n;
        }
    });
    committed
}

/// The Control bar's envelope controls (as in the reference app) while an envelope, or content
/// whose envelope is being edited, is selected: Edit Envelope / Edit Contents, both off while the
/// contents of only some selected envelopes are being edited; the style, orientation, bend and
/// distortions of the selected warps, or the rows and columns of the selected meshes; Reset Envelope
/// Shape; and Envelope Options. A setting in which the envelopes differ is mixed or blank, and a
/// value set there goes to each of them. Each control is a member of the bar that leaves it whole
/// when the row is short.
pub fn control_bar(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    let Some((editing, bar)) = shown_bar(app) else { return };
    let mut run: Option<(&'static str, Value)> = None;
    let mut options = false;
    Row::new().gap(Gap::Item).fit_rank(crate::chrome::rank::EDIT_MODE).show(ui, |ui, _| {
        Divider::vertical().show(ui);
        for (contents, icon, tip) in [(false, "dc-mesh", tl!("Edit Envelope")), (true, "shapes", tl!("Edit Contents"))] {
            let name = row_label(tip);
            let on = editing == Mixed::Same(contents);
            let button = IconButton::new(IconId::new(icon)).label(name.clone()).tooltip(name).selected(on).show(ui);
            if clicked(&button) && !on {
                run = Some(("object.envelope.editContents", json!({ "editing": contents })));
            }
        }
    });
    match bar {
        Bar::Warp { style, bend, h, v, horizontal } => {
            member(ui, |ui| {
                let entries = style_entries(false);
                let caption = row_label(tl!("Style:"));
                Field::new(caption.clone()).id_salt("style").show(ui, |ui, _| {
                    let pick = Select::new(caption.clone(), Bind::given(style), &entries).show(ui);
                    if let Some(&id) = pick.events.committed() {
                        run = Some((OPTIONS_CMD, json!({ "style": id })));
                    }
                });
            });
            member(ui, |ui| {
                let group = RadioGroup::<bool>::new(row_label(tl!("Warp Options")), Bind::given(horizontal)).show(ui, |ui, _| {
                    Row::new().gap(Gap::Item).show(ui, |ui, _| {
                        Radio::new(true).label(row_label(tl!("Horizontal"))).show(ui);
                        Radio::new(false).label(row_label(tl!("Vertical"))).show(ui);
                    });
                });
                if let Some(&h) = group.output.events.committed() {
                    run = Some((OPTIONS_CMD, json!({ "horizontal": h })));
                }
            });
            for (key, label, value) in [("bend", tl!("Bend:"), bend), ("h", tl!("H:"), h), ("v", tl!("V:"), v)] {
                member(ui, |ui| {
                    if let Some(n) = field(ui, key, row_label(label), value, -100.0..=100.0, Some("%")) {
                        run = Some((OPTIONS_CMD, json!({ key: n.round().clamp(-100.0, 100.0) })));
                    }
                });
            }
        }
        Bar::Mesh { rows, cols } => {
            for (key, label, value) in [("rows", tl!("Rows:"), rows), ("cols", tl!("Columns:"), cols)] {
                member(ui, |ui| {
                    if let Some(n) = field(ui, key, row_label(label), value.map(f64::from), 1.0..=50.0, None) {
                        run = Some((RESET_MESH, json!({ key: n.round().clamp(1.0, 50.0), "maintainShape": true })));
                    }
                });
            }
        }
        Bar::TopObject => {}
    }
    // Reset Envelope Shape: an unbent warp, a flat mesh.
    let reset = match bar {
        Bar::Warp { .. } => Some((OPTIONS_CMD, json!({"bend": 0, "h": 0, "v": 0}))),
        Bar::Mesh { .. } => Some((RESET_MESH, json!({"maintainShape": false}))),
        Bar::TopObject => None,
    };
    if let Some(reset) = reset {
        member(ui, |ui| {
            let button = Button::new(row_label(tl!("Reset"))).tooltip(row_label(tl!("Reset Envelope Shape"))).show(ui);
            if clicked(&button) {
                run = Some(reset.clone());
            }
        });
    }
    member(ui, |ui| {
        let name = row_label(tl!("Envelope Options"));
        options |= clicked(&IconButton::new(IconId::new("dc-options")).label(name.clone()).tooltip(name).show(ui));
    });
    if options {
        crate::menus::invoke(app, OPTIONS_CMD, json!({}));
    }
    if let Some((cmd, p)) = run
        && let Err(e) = app.run(cmd, p)
    {
        app.status(e);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::super::tests_warp::{accept, dismiss, host, json_fields, open_ids, pump, set, windowed};
    use super::*;
    use vectorcraft_doc::live::EnvelopeKind;
    use vectorcraft_doc::{NodeId, NodeKind};
    use vectorcraft_engine::Session;

    fn app_with_rect() -> (VectorcraftApp, NodeId) {
        let mut app = windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 200, "height": 100})).unwrap()["id"].as_u64().unwrap();
        app.run("select.all", json!({})).unwrap();
        (app, NodeId(id))
    }

    fn envelope(app: &VectorcraftApp) -> (NodeId, vectorcraft_doc::Node) {
        let st = app.session.doc().unwrap();
        let id = st.selection.objects[0];
        (id, st.doc.node(id).unwrap().clone())
    }

    /// The open envelope dialog.
    fn dialog(app: &VectorcraftApp) -> DialogId {
        app.effect_dialogs.envelope.as_ref().map(|open| open.id).expect("an open envelope dialog")
    }

    fn type_count(panel: &mut crate::tests::panel_harness::Panel, name: &str, text: &str) {
        panel.click(name);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(text);
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        panel.frame();
    }

    #[test]
    fn real_warp_choice_radio_and_slider_edits_reach_the_preview_and_ok() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;

        let (app, _) = app_with_rect();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        let before = panel.app().session.doc().unwrap().history.undo.len();
        crate::menus::invoke(&mut panel.app(), MAKE_WARP, json!({}));
        panel.frame();
        let opening_bounds = envelope(&panel.app()).1.geometric_bounds();
        panel.click_role("Style", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.click("Vertical");
        panel.click_role("Bend", Role::SLIDER);
        panel.key(egui::Key::ArrowLeft, egui::Modifiers::NONE);
        panel.frame();
        let id = dialog(&panel.app());
        let fields = json_fields(&panel.app(), id);
        assert_ne!(fields["style"], "arc");
        assert_ne!(fields["bend"], 50.0);
        let preview = envelope(&panel.app()).1;
        let NodeKind::Envelope { ref kind, .. } = preview.kind else { panic!("an envelope preview") };
        let EnvelopeKind::Warp { style, bend, horizontal, .. } = &**kind else { panic!("a warp") };
        assert_eq!(style.as_str(), fields["style"].as_str().unwrap());
        assert_eq!(*bend, fields["bend"].as_f64().unwrap());
        assert!(!*horizontal);
        let bounds = preview.geometric_bounds();
        assert_ne!(bounds, opening_bounds, "the nondefault warp changes the preview geometry");
        panel.click("OK");
        panel.frame();
        panel.frame();
        assert!(open_ids(&panel.app()).is_empty());
        assert_eq!(envelope(&panel.app()).1.geometric_bounds(), bounds);
        assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), before + 1);
    }

    #[test]
    fn real_mesh_counts_and_reset_maintain_shape_edits_reach_the_model() {
        use crate::tests::panel_harness::Panel;

        let (app, _) = app_with_rect();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        crate::menus::invoke(&mut panel.app(), MAKE_MESH, json!({}));
        type_count(&mut panel, "Rows", "2");
        type_count(&mut panel, "Columns", "3");
        assert!(
            matches!(envelope(&panel.app()).1.kind, NodeKind::Envelope { ref kind, .. } if matches!(**kind, EnvelopeKind::Mesh { rows: 2, cols: 3, .. }))
        );
        panel.click("OK");
        panel.frame();
        panel.frame();
        let confirmed = envelope(&panel.app()).1;
        crate::menus::invoke(&mut panel.app(), MAKE_MESH, json!({}));
        panel.frame();
        assert!(panel.shows("Maintain Envelope Shape"));
        panel.click("Maintain Envelope Shape");
        type_count(&mut panel, "Rows", "1");
        let id = dialog(&panel.app());
        assert_eq!(json_fields(&panel.app(), id)["maintainShape"], false);
        assert!(
            matches!(envelope(&panel.app()).1.kind, NodeKind::Envelope { ref kind, .. } if matches!(**kind, EnvelopeKind::Mesh { rows: 1, cols: 3, .. }))
        );
        panel.click("Cancel");
        panel.frame();
        assert_eq!(envelope(&panel.app()).1, confirmed);
    }

    #[test]
    fn real_options_controls_enable_dependents_and_confirm_defaults_without_preview() {
        use crate::tests::panel_harness::Panel;

        let (mut app, _) = app_with_rect();
        app.run(OPTIONS_CMD, json!({"distortAppearance": false, "distortLinearGradients": false})).unwrap();
        let initial = app.session.execute("object.envelope.info", &json!({})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        crate::menus::invoke(&mut panel.app(), OPTIONS_CMD, json!({}));
        panel.frame();
        assert!(!panel.enabled("Distort Linear Gradients"));
        panel.click("Distort Appearance");
        assert!(panel.enabled("Distort Linear Gradients"));
        panel.click("Distort Linear Gradients");
        panel.click("Anti-Alias");
        assert!(!panel.app().session.in_interaction(), "defaults have no artwork preview");
        panel.click("OK");
        panel.frame();
        panel.frame();
        let info = panel.app().session.execute("object.envelope.info", &json!({})).unwrap();
        assert_eq!(info["distortAppearance"], true);
        assert_eq!(info["distortLinearGradients"], true);
        assert_eq!(info["antiAlias"].as_bool(), initial["antiAlias"].as_bool().map(|on| !on));
        crate::menus::invoke(&mut panel.app(), OPTIONS_CMD, json!({}));
        panel.frame();
        panel.click("Anti-Alias");
        panel.click("Cancel");
        panel.frame();
        assert_eq!(panel.app().session.execute("object.envelope.info", &json!({})).unwrap(), info);
    }

    #[test]
    fn warp_dialog_previews_and_ok_keeps_one_step() {
        let (mut app, rect) = app_with_rect();
        crate::menus::invoke(&mut app, MAKE_WARP, json!({}));
        let id = dialog(&app);
        assert_eq!(app.effect_dialogs.envelope.as_ref().map(|open| open.kind), Some(WARP));
        assert_eq!(json_fields(&app, id)["reset"], json!(false));
        pump(&mut app);
        // The preview made the envelope already.
        assert!(matches!(envelope(&app).1.kind, NodeKind::Envelope { .. }));
        set(&app, id, "style", json!("flag"));
        set(&app, id, "horizontal", json!("vertical"));
        set(&app, id, "bend", json!(-30));
        pump(&mut app);
        let undo = app.session.doc().unwrap().history.undo.len();
        accept(&mut app, id);
        assert!(open_ids(&app).is_empty());
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
        let (_, n) = envelope(&app);
        match &n.kind {
            NodeKind::Envelope { kind, content, .. } => {
                let EnvelopeKind::Warp { style, bend, horizontal, .. } = &**kind else { panic!("{kind:?}") };
                assert_eq!((style.as_str(), *bend, *horizontal), ("flag", -30.0, false));
                assert_eq!(content[0].id, rect);
            }
            k => panic!("{k:?}"),
        }
        // With the envelope selected, the same item resets it, starting from its values.
        crate::menus::invoke(&mut app, MAKE_WARP, json!({}));
        let id = dialog(&app);
        let fields = json_fields(&app, id);
        assert_eq!((fields["reset"].clone(), fields["style"].clone(), fields["bend"].as_f64()), (json!(true), json!("flag"), Some(-30.0)));
        dismiss(&mut app, id);
        assert!(
            matches!(envelope(&app).1.kind, NodeKind::Envelope { ref kind, .. } if matches!(**kind, EnvelopeKind::Warp { .. })),
            "cancel rolls back"
        );
    }

    #[test]
    fn reset_warp_opens_at_the_limits_for_percentages_outside_the_range() {
        let (mut app, _) = app_with_rect();
        app.run(MAKE_WARP, json!({})).unwrap();
        let id = envelope(&app).0;
        let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
        let NodeKind::Envelope { kind, .. } = &mut doc.node_mut(id).unwrap().kind else { panic!("an envelope") };
        let EnvelopeKind::Warp { bend, h, v, .. } = kind.as_mut() else { panic!("a warp") };
        (*bend, *h, *v) = (150.0, -130.0, 120.0);

        open(&mut app, RESET_WARP).unwrap();
        let id = dialog(&app);
        let fields = json_fields(&app, id);
        assert_eq!([fields["bend"].as_f64(), fields["h"].as_f64(), fields["v"].as_f64()], [Some(100.0), Some(-100.0), Some(100.0)]);
        accept(&mut app, id);
        assert!(open_ids(&app).is_empty());
        let info = app.run("object.envelope.info", json!({})).unwrap();
        assert_eq!([info["bend"].as_f64(), info["h"].as_f64(), info["v"].as_f64()], [Some(100.0), Some(-100.0), Some(100.0)]);
    }

    #[test]
    fn envelope_warp_refuses_preview_and_ok_in_the_other_drawing() {
        let (mut app, _) = app_with_rect();
        open(&mut app, MAKE_WARP).unwrap();
        let id = dialog(&app);
        set(&app, id, "bend", json!(23));
        pump(&mut app);
        app.run("file.new", json!({"width": 300, "height": 150})).unwrap();
        app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 50})).unwrap();
        app.run("select.all", json!({})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        set(&app, id, "bend", json!(31));
        pump(&mut app);
        assert!(matches!(envelope(&app).1.kind, NodeKind::Path { .. }), "the other drawing keeps the rectangle");
        let ctx = app.ui_ctx.clone().unwrap();
        host(&app, |h| h.confirm_by_id(&ctx, id));
        pump(&mut app);
        assert!(
            matches!(host(&app, |h| h.held_state(id)), Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("original drawing"))
        );
        assert_eq!(json_fields(&app, id)["bend"], 31.0);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        app.run("document.activate", json!({"index": 0})).unwrap();
        accept(&mut app, id);
        let (_, node) = envelope(&app);
        assert!(matches!(node.kind, NodeKind::Envelope { ref kind, .. } if matches!(**kind, EnvelopeKind::Warp { bend: 31.0, .. })));
    }

    #[test]
    fn envelope_warp_and_mesh_do_not_preview_or_apply_to_restored_art() {
        for command in [MAKE_WARP, MAKE_MESH] {
            let (mut app, rect) = app_with_rect();
            let dir = vectorcraft_testkit::TempDir::new("envelope-revert");
            app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
            app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
            app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
            app.run("shape.ellipse", json!({"x": 5, "y": 5, "width": 20, "height": 20})).unwrap();
            app.run("select.set", json!({"ids": [rect.0]})).unwrap();
            open(&mut app, command).unwrap();
            let id = dialog(&app);
            pump(&mut app);
            assert!(matches!(envelope(&app).1.kind, NodeKind::Envelope { .. }));
            let source = app.session.active().unwrap();
            let (uid, reverts) = (source.uid, source.reverts);

            app.run("file.revert", json!({"confirmed": true})).unwrap();
            app.run("select.set", json!({"ids": [rect.0]})).unwrap();
            let loaded = app.session.active().unwrap();
            assert_eq!((loaded.uid, loaded.reverts), (uid, reverts + 1));
            let undo = loaded.history.undo.len();
            pump(&mut app);
            assert!(matches!(envelope(&app).1.kind, NodeKind::Path { .. }), "{command} preview");
            let ctx = app.ui_ctx.clone().unwrap();
            host(&app, |h| h.confirm_by_id(&ctx, id));
            pump(&mut app);
            assert!(matches!(host(&app, |h| h.held_state(id)), Some(craft::ui::dialog::HeldOk::Refused(_))));
            assert!(matches!(envelope(&app).1.kind, NodeKind::Path { .. }), "{command} approval");
            assert_eq!(app.session.active().unwrap().history.undo.len(), undo);

            dismiss(&mut app, id);
            open(&mut app, command).unwrap();
            let fresh = dialog(&app);
            accept(&mut app, fresh);
            assert!(matches!(envelope(&app).1.kind, NodeKind::Envelope { .. }));
        }
    }

    #[test]
    fn cancelling_an_envelope_dialog_keeps_the_other_drawings_active_edit() {
        let (mut app, _) = app_with_rect();
        open(&mut app, MAKE_WARP).unwrap();
        let id = dialog(&app);
        pump(&mut app);
        app.run("file.new", json!({"width": 300, "height": 150})).unwrap();
        app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 50})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.session.begin_interaction("Other drawing's edit").unwrap();
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        dismiss(&mut app, id);
        assert!(app.session.in_interaction(), "the other drawing's edit stays active");
    }

    #[test]
    fn reset_items_take_the_make_items_place_while_an_envelope_is_selected() {
        let labels = |app: &VectorcraftApp| -> Vec<String> {
            crate::menus::menu_entries(app)
                .into_iter()
                .filter(|e| e.path.last().map(String::as_str) == Some("Envelope Distort"))
                .map(|e| e.label)
                .collect()
        };
        let (mut app, _) = app_with_rect();
        let before = labels(&app);
        assert!(before.contains(&"Make with Warp…".to_string()) && !before.contains(&"Reset with Warp…".to_string()), "{before:?}");
        app.run(MAKE_MESH, json!({})).unwrap();
        let after = labels(&app);
        assert!(after.contains(&"Reset with Warp…".to_string()) && after.contains(&"Reset with Mesh…".to_string()), "{after:?}");
        assert!(!after.contains(&"Make with Warp…".to_string()) && !after.contains(&"Make with Mesh…".to_string()), "{after:?}");
        assert!(app.run("ui.menuDialog", json!({"command": RESET_WARP})).is_ok());
        app.run("select.none", json!({})).unwrap();
        assert!(app.run("ui.menuDialog", json!({"command": RESET_WARP})).is_err(), "nothing to reset");
    }

    #[test]
    fn reset_mesh_dialog_switches_the_kind_and_cancel_rolls_back() {
        let (mut app, _) = app_with_rect();
        app.run(MAKE_WARP, json!({"style": "arc", "bend": 50})).unwrap();
        app.run("ui.menuDialog", json!({"command": RESET_MESH})).unwrap();
        let id = dialog(&app);
        assert_eq!(app.effect_dialogs.envelope.as_ref().map(|open| open.kind), Some(MESH));
        pump(&mut app);
        assert!(
            matches!(envelope(&app).1.kind, NodeKind::Envelope { ref kind, .. } if matches!(**kind, EnvelopeKind::Mesh { rows: 4, cols: 4, .. })),
            "previewed"
        );
        dismiss(&mut app, id);
        assert!(matches!(envelope(&app).1.kind, NodeKind::Envelope { ref kind, .. } if matches!(**kind, EnvelopeKind::Warp { .. })));
        app.run("ui.menuDialog", json!({"command": RESET_MESH})).unwrap();
        let id = dialog(&app);
        set(&app, id, "rows", json!(2));
        accept(&mut app, id);
        assert!(
            matches!(envelope(&app).1.kind, NodeKind::Envelope { ref kind, .. } if matches!(**kind, EnvelopeKind::Mesh { rows: 2, cols: 4, .. }))
        );
    }

    #[test]
    fn options_dialog_starts_from_the_envelope_and_without_one_sets_the_defaults() {
        let (mut app, _) = app_with_rect();
        app.run(MAKE_WARP, json!({})).unwrap();
        app.run("object.envelope.options", json!({"fidelity": 80, "distortPatternFills": true})).unwrap();
        crate::menus::invoke(&mut app, OPTIONS_CMD, json!({}));
        let id = dialog(&app);
        let fields = json_fields(&app, id);
        assert_eq!((fields["fidelity"].as_f64(), fields["distortPatternFills"].clone()), (Some(80.0), json!(true)));
        set(&app, id, "preserveShape", json!("transparency"));
        pump(&mut app);
        accept(&mut app, id);
        let info = app.session.execute("object.envelope.info", &json!({})).unwrap();
        assert_eq!((info["preserveShape"].clone(), info["fidelity"].clone()), (json!("transparency"), json!(80.0)));
        // Nothing selected: the defaults for new envelopes, no preview.
        app.run("select.none", json!({})).unwrap();
        crate::menus::invoke(&mut app, OPTIONS_CMD, json!({}));
        let id = dialog(&app);
        assert_eq!(host(&app, |h| h.get_mut_by_id::<HostedParamDialog>(id).map(|d| d.is_previewing())), Some(false));
        set(&app, id, "distortAppearance", json!(false));
        pump(&mut app);
        assert!(!app.session.in_interaction());
        accept(&mut app, id);
        assert_eq!(app.session.execute("object.envelope.info", &json!({})).unwrap()["distortAppearance"], json!(false));
    }

    /// A drawing with two warp envelopes selected. They differ in style, bend, fidelity and Anti-Alias.
    fn app_with_two_envelopes() -> (VectorcraftApp, [NodeId; 2]) {
        let (mut app, _) = app_with_rect();
        app.run(MAKE_WARP, json!({"style": "arch", "bend": 30, "h": 10})).unwrap();
        app.run(OPTIONS_CMD, json!({"fidelity": 80, "antiAlias": false})).unwrap();
        let first = envelope(&app).0;
        app.run("shape.rectangle", json!({"x": 10, "y": 210, "width": 80, "height": 60})).unwrap();
        app.run(MAKE_WARP, json!({"style": "flag", "bend": -20, "h": 10})).unwrap();
        app.run(OPTIONS_CMD, json!({"fidelity": 40, "antiAlias": true})).unwrap();
        let second = envelope(&app).0;
        app.run("select.set", json!({"ids": [first.0, second.0]})).unwrap();
        (app, [first, second])
    }

    fn undo_steps(app: &VectorcraftApp) -> usize {
        app.session.doc().unwrap().history.undo.len()
    }

    /// The fields of the dialog `id` without a value, of `keys`.
    fn without_value(app: &VectorcraftApp, id: DialogId, keys: &[&'static str]) -> Vec<&'static str> {
        let fields = json_fields(app, id);
        keys.iter().copied().filter(|key| fields.get(*key).is_none_or(Value::is_null)).collect()
    }

    #[test]
    fn reset_warp_on_differing_envelopes_sets_only_the_fields_given() {
        let (mut app, ids) = app_with_two_envelopes();
        let warps = |app: &VectorcraftApp| {
            ids.map(|id| match &app.session.doc().unwrap().doc.node(id).unwrap().kind {
                NodeKind::Envelope { kind, .. } => match &**kind {
                    EnvelopeKind::Warp { style, bend, h, .. } => (style.to_string(), *bend, *h),
                    k => panic!("{k:?}"),
                },
                k => panic!("{k:?}"),
            })
        };
        let (made, steps) = (warps(&app), undo_steps(&app));
        open(&mut app, RESET_WARP).unwrap();
        let id = dialog(&app);
        assert_eq!(without_value(&app, id, &["style", "horizontal", "bend", "h", "v"]), ["style", "bend"]);
        pump(&mut app);
        accept(&mut app, id);
        assert!(open_ids(&app).is_empty());
        assert_eq!((warps(&app), undo_steps(&app)), (made, steps), "OK keeps each envelope's warp and records no step");

        open(&mut app, RESET_WARP).unwrap();
        let id = dialog(&app);
        set(&app, id, "bend", json!(45));
        pump(&mut app);
        accept(&mut app, id);
        assert_eq!(warps(&app), [("arch".to_string(), 45.0, 10.0), ("flag".to_string(), 45.0, 10.0)], "each envelope keeps its style");
        assert_eq!(undo_steps(&app), steps + 1);
    }

    #[test]
    fn reset_mesh_on_differing_envelopes_sets_only_the_counts_given() {
        let (mut app, ids) = app_with_two_envelopes();
        for (id, rows) in ids.into_iter().zip([2, 3]) {
            app.run("select.set", json!({"ids": [id.0]})).unwrap();
            app.run(RESET_MESH, json!({"rows": rows, "cols": 2})).unwrap();
        }
        app.run("select.set", json!({"ids": [ids[0].0, ids[1].0]})).unwrap();
        let steps = undo_steps(&app);
        open(&mut app, RESET_MESH).unwrap();
        let id = dialog(&app);
        assert_eq!(without_value(&app, id, &["rows", "cols"]), ["rows"]);
        pump(&mut app);
        accept(&mut app, id);
        assert!(open_ids(&app).is_empty());
        assert_eq!(undo_steps(&app), steps, "OK keeps each envelope's mesh and records no step");

        open(&mut app, RESET_MESH).unwrap();
        let id = dialog(&app);
        set(&app, id, "cols", json!(5));
        pump(&mut app);
        accept(&mut app, id);
        let counts = ids.map(|id| match &app.session.doc().unwrap().doc.node(id).unwrap().kind {
            NodeKind::Envelope { kind, .. } => match &**kind {
                EnvelopeKind::Mesh { rows, cols, .. } => (*rows, *cols),
                k => panic!("{k:?}"),
            },
            k => panic!("{k:?}"),
        });
        assert_eq!(counts, [(2, 5), (3, 5)], "each envelope keeps its rows");
    }

    #[test]
    fn envelope_options_on_differing_envelopes_set_only_the_fields_given() {
        let (mut app, ids) = app_with_two_envelopes();
        let options = |app: &VectorcraftApp| {
            ids.map(|id| match &app.session.doc().unwrap().doc.node(id).unwrap().kind {
                NodeKind::Envelope { options, fidelity, .. } => (options.anti_alias, options.preserve_shape.id().to_string(), *fidelity),
                k => panic!("{k:?}"),
            })
        };
        let keys = ["antiAlias", "preserveShape", "fidelity", "distortAppearance", "distortLinearGradients", "distortPatternFills"];
        let (made, steps) = (options(&app), undo_steps(&app));
        open(&mut app, OPTIONS_CMD).unwrap();
        let id = dialog(&app);
        assert_eq!(without_value(&app, id, &keys), ["antiAlias", "fidelity"]);
        pump(&mut app);
        accept(&mut app, id);
        assert!(open_ids(&app).is_empty());
        assert_eq!((options(&app), undo_steps(&app)), (made, steps), "OK keeps each envelope's options and records no step");

        open(&mut app, OPTIONS_CMD).unwrap();
        let id = dialog(&app);
        set(&app, id, "preserveShape", json!("transparency"));
        pump(&mut app);
        accept(&mut app, id);
        assert_eq!(options(&app), [(false, "transparency".to_string(), 80.0), (true, "transparency".to_string(), 40.0)]);
        assert_eq!(undo_steps(&app), steps + 1);
    }

    #[test]
    fn edit_contents_reads_edit_envelope_while_editing() {
        let (mut app, _) = app_with_rect();
        app.run(MAKE_WARP, json!({})).unwrap();
        let label = |app: &VectorcraftApp| crate::menus::dynamic_label(app, "object.envelope.editContents", "Edit Contents");
        assert_eq!(label(&app), "Edit Contents");
        app.run("object.envelope.editContents", json!({})).unwrap();
        assert_eq!(label(&app), "Edit Envelope");
        crate::tests_synthetic::key_frame(&mut app, &crate::testing::ui_context(), vec![]);
        assert!(crate::menus::shortcut_of(&app, "object.envelope.editContents").is_none(), "its reference shortcut is Paste in Place's here");
        // The label goes by the first envelope selected, as the command does, wherever it is in the selection.
        let (envelope, _) = envelope(&app);
        let other = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [other, envelope.0]})).unwrap();
        assert_eq!(label(&app), "Edit Envelope");
        app.run("object.envelope.editContents", json!({})).unwrap();
        assert_eq!(label(&app), "Edit Contents");
    }

    #[test]
    fn the_control_bar_switches_to_edit_contents_and_back() {
        let (mut app, rect) = app_with_rect();
        app.run(MAKE_WARP, json!({"style": "arch"})).unwrap();
        assert!(matches!(bar_of(&app), Some((Mixed::Same(false), Bar::Warp { style: Mixed::Same("arch"), .. }))));
        let app = Rc::new(RefCell::new(app));
        let shown = Rc::clone(&app);
        let mut fixture = craft::ui::testing::Fixture::new(move |ui| crate::chrome::control_bar(&mut shown.borrow_mut(), ui));
        fixture.frame(Vec::new());
        fixture.frame(Vec::new());
        let contents = fixture.by_label("Edit Contents").expect("the Edit Contents button");
        fixture.click(&contents);
        assert_eq!(app.borrow().session.doc().unwrap().selection.objects, vec![rect], "Edit Contents selects the content");
        assert_eq!(bar_of(&app.borrow()).map(|(editing, _)| editing), Some(Mixed::Same(true)), "the content keeps the envelope's controls");
        fixture.frame(Vec::new());
        let envelope = fixture.by_label("Edit Envelope").expect("the Edit Envelope button");
        fixture.click(&envelope);
        assert_eq!(bar_of(&app.borrow()).map(|(editing, _)| editing), Some(Mixed::Same(false)));
    }
}
