//! Object › Live Paint › Gap Options: Gap Detection, Paint Stops At (Small, Medium or Large Gaps,
//! or Custom with its size), Gap Preview Color (a layer color or a custom color) and Close Gaps
//! With Paths for the selected Live Paint groups, opened on the first group's options. With Preview
//! on, the options apply to the groups live and the gaps they find draw on the canvas in the preview
//! color; OK keeps them as one undo step (`livePaint.gapOptions`). View › Show Live Paint Gaps
//! draws the gaps of the selected groups the same way ([`selected_gaps`]).
//!
//! Fields: `detect`, `size` (`small` | `medium` | `large` | `custom`), `custom` (pt), `color`
//! (`#rrggbb`, or a preset's name such as "Red"), `closeGaps` and `preview`.

use craft::ui::contract::ShowContainer as _;
use craft::ui::dialog::{DialogId, HeldOk, StackDialog as _};
use craft::ui::layout_components::Row;
use craft_geom::{BezPath, Point};
use serde_json::{Map, Value, json};
use vectorcraft_color::Color;
use vectorcraft_color::value::hex_with_alpha;
use vectorcraft_doc::GapSize;
use vectorcraft_tools::Overlay;

use super::option_form::{self, OptionForm, OptionSpec, Rows, is_on};
use super::preview::LivePreview;
use super::tile_edge_color::checked;
use crate::VectorcraftApp;

/// The dialog kind of Gap Options.
pub const KIND: &str = "livePaintGapOptions";

const CMD: &str = "livePaint.gapOptions";
const WRONG_DOCUMENT: &str = tl_later!("Gap Options can only be applied in the document this dialog was opened for.");
/// The undo step the preview and OK make.
const PREVIEW_LABEL: &str = "Gap Options";
/// The status when the previewed options apply but the gap search passes its work limit, so the
/// preview shows only some of the gaps.
const GAPS_LIMITED: &str = "Live Paint: the paths have too many segments or pieces to show every gap";

/// Paint Stops At: (value, label).
const SIZES: [(&str, &str); 4] = [("small", "Small Gaps"), ("medium", "Medium Gaps"), ("large", "Large Gaps"), ("custom", "Custom")];

/// The dialog's description for the option form.
pub(crate) static SPEC: OptionSpec = OptionSpec {
    key: KIND,
    title: || tl!("Gap Options").to_owned(),
    tool: None,
    keys: &["detect", "size", "custom", "color", "closeGaps"],
    colors: &["color"],
    preview: true,
    body,
    // The custom size takes input while Custom is chosen.
    inactive: |values, key| key == "custom" && values.get("size").and_then(Value::as_str) != Some("custom"),
    run,
    cancelled: Some(cancelled),
};

/// Gap Options' running preview while its dialog is open. It lives on the app, not in the dialog: a Cancel or
/// Escape closes the dialog where no app is at hand to roll the preview back ([`cancelled`]).
pub struct Open {
    /// The dialog the preview belongs to.
    pub id: DialogId,
    /// The drawing and loaded contents that own the preview interaction.
    document: (u64, u64),
    /// The preview the options run as.
    pub preview: LivePreview,
}

impl Open {
    fn cancel(self, app: &mut VectorcraftApp) {
        if app.session().active().is_some_and(|active| (active.uid, active.reverts) == self.document) {
            self.preview.cancel(app);
        }
    }
}

/// Live Paint groups in the current object selection.
fn selected_groups(active: &vectorcraft_engine::DocState) -> impl Iterator<Item = u64> + '_ {
    active.selection.objects.iter().filter(|id| active.doc.node(**id).is_some_and(vectorcraft_tools::builder::is_live_paint)).map(|id| id.0)
}

/// Whether the menu can open Gap Options.
pub fn can_open(app: &VectorcraftApp) -> bool {
    app.session().active().is_some_and(|active| selected_groups(active).next().is_some())
}

/// Open Gap Options on the selected Live Paint groups, filled in from the first one's options.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let active = app.session().active().ok_or("select a Live Paint group")?;
    let (document, reverts) = (active.uid, active.reverts);
    let groups: Vec<u64> = selected_groups(active).collect();
    let Some(&first) = groups.first() else { return Err("select a Live Paint group".into()) };
    let info = app.session_mut().execute("livePaint.info", &json!({ "group": first })).map_err(|e| e.to_string())?;
    let o = &info["gapOptions"];
    let (size, custom) = match o["size"].as_str() {
        Some(id) => (id.to_string(), o["points"].clone()),
        None => ("custom".to_string(), o["size"].clone()),
    };
    let fields =
        [("detect", o["detect"].clone()), ("size", json!(size)), ("custom", custom), ("color", o["color"].clone()), ("closeGaps", json!(false))];
    let values = Map::from_iter(fields.map(|(key, value)| (key.to_owned(), value)));
    option_form::open(app, &SPEC, values, json!({ "ids": groups, "document": document, "reverts": reverts })).ok_or("no window")?;
    Ok(Value::Null)
}

fn original_document(app: &VectorcraftApp, extra: &Value) -> Option<(u64, u64)> {
    let document = (extra["document"].as_u64()?, extra["reverts"].as_u64()?);
    app.session().active().filter(|active| (active.uid, active.reverts) == document).map(|_| document)
}

/// `livePaint.gapOptions` parameters from the values and the groups in `extra`.
fn params(values: &Map<String, Value>, extra: &Value) -> Value {
    let size = match values.get("size").and_then(Value::as_str) {
        Some("custom") => json!(values.get("custom").and_then(Value::as_f64).unwrap_or(GapSize::SMALL)),
        Some(id) => json!(id),
        None => Value::Null,
    };
    json!({
        "ids": extra["ids"],
        "detect": is_on(values, "detect"),
        "size": size,
        "color": values.get("color").cloned().unwrap_or(Value::Null),
        "closeGaps": is_on(values, "closeGaps"),
    })
}

fn body(ui: &mut egui::Ui, rows: &mut Rows<'_>) {
    rows.check(ui, "detect", tl!("Gap Detection"), true);
    let custom = rows.text("size") == "custom";
    let sizes = SIZES.map(|(value, label)| (value, tl!(label)));
    rows.field(ui, tl!("Paint Stops At"), true, |ui, rows, label| {
        Row::new().show(ui, |ui, _| {
            rows.select(ui, "size", label, &sizes);
            rows.length(ui, "custom", tl!("Custom"), 0.0..=GapSize::MAX, custom);
        });
    });
    rows.field(ui, tl!("Gap Preview Color"), true, |ui, rows, label| rows.color(ui, "color", label, true));
    rows.check(ui, "closeGaps", tl!("Close Gaps With Paths"), true);
}

/// OK: keep the previewed options as one undo step; with no preview running they run as one.
fn run(app: &mut VectorcraftApp, values: &Map<String, Value>, extra: &Value) -> Result<Value, String> {
    let document = original_document(app, extra).ok_or_else(|| {
        if app.session().active().is_some_and(|active| extra["document"].as_u64() == Some(active.uid)) {
            tl_later!("The document was reverted. Reopen this dialog to continue.").to_owned()
        } else {
            WRONG_DOCUMENT.to_owned()
        }
    })?;
    let preview = app.open_dialogs_mut().gaps.take().filter(|open| open.document == document).map_or_else(LivePreview::default, |open| open.preview);
    preview.commit(app, CMD, params(values, extra))
}

/// The dialog closed without OK: roll the preview back.
fn cancelled(app: &mut VectorcraftApp) {
    if let Some(open) = app.open_dialogs_mut().gaps.take() {
        open.cancel(app);
    }
}

/// Updates the pause state and returns the document that can receive the preview.
pub(crate) fn sync_preview_pause(app: &VectorcraftApp, form: &mut OptionForm, ctx: &egui::Context) -> Option<(u64, u64)> {
    let document = original_document(app, &form.extra);
    let paused = document.is_none();
    if form.preview_paused != paused {
        form.preview_paused = paused;
        let refusal = form.held.refusal().map(|(reason, _)| reason);
        if paused {
            form.paused_refusal = refusal.cloned();
        } else if refusal != form.paused_refusal.take().as_ref() {
            form.held.clear_refusal();
        }
        ctx.request_repaint();
    }
    document
}

/// Runs the open Gap Options' preview as its options stand, once per frame after the shell pass: with Preview on the
/// options apply to the groups, off they are rolled back; the gaps a new preview finds are kept for [`overlays`].
/// Nothing runs while an OK waits for its answer, which keeps or refuses the preview that is running.
pub fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    let shown = dialogs.with(|host| {
        let form = host.get_mut::<OptionForm>().filter(|form| form.is(KIND))?;
        let source = form.extra["document"].as_u64()?;
        if !app.session().documents().iter().any(|doc| doc.uid == source) {
            host.cancel::<OptionForm>(ctx);
            return None;
        }
        let Some(document) = sync_preview_pause(app, form, ctx) else {
            form.previewed = Value::Null;
            return None;
        };
        if !form.held.state().is_none_or(|state| matches!(state, HeldOk::Refused(_))) {
            return None;
        }
        let mut params = params(&form.values, &form.extra);
        // OK refuses a color with an alpha part, so the preview leaves each group's own color.
        if form.values.get("color").and_then(Value::as_str).is_some_and(hex_with_alpha) {
            params["color"] = Value::Null;
        }
        Some((form.id(), document, params, form.preview))
    });
    let Some((id, document, params, on)) = shown else { return };
    // A preview of another dialog is rolled back before this one starts its own.
    let mut open = match app.open_dialogs_mut().gaps.take() {
        Some(open) if open.id == id && open.document == document => open,
        stale => {
            if let Some(stale) = stale {
                stale.cancel(app);
            }
            Open { id, document, preview: LivePreview::default() }
        }
    };
    let ran = open.preview.run(app, on, PREVIEW_LABEL, CMD, &params);
    app.open_dialogs_mut().gaps = Some(open);
    let found = match ran {
        Some(Ok(done)) => {
            if done["gapsLimited"].as_bool() == Some(true) {
                app.status(GAPS_LIMITED);
            }
            Some(done["gaps"].clone())
        }
        Some(Err(e)) => {
            app.status(e);
            // The failed preview rolled the groups back, so the gaps an earlier one found are gone too.
            Some(Value::Null)
        }
        None => None,
    };
    dialogs.with(|host| {
        if let Some(form) = host.get_mut_by_id::<OptionForm>(id) {
            if !on {
                form.previewed = Value::Null;
            } else if let Some(gaps) = found {
                form.previewed = gaps;
            }
        }
    });
}

/// The gaps the open Gap Options previews, as lines in its preview color (none while Preview is
/// off or another dialog is open).
pub fn overlays(app: &VectorcraftApp) -> Vec<Overlay> {
    let Some(dialogs) = app.dialogs() else { return vec![] };
    let shown = dialogs.with(|host| {
        let form = host.get::<OptionForm>().filter(|form| form.is(KIND) && form.preview)?;
        original_document(app, &form.extra)?;
        Some((form.previewed.clone(), form.values.get("color").and_then(Value::as_str)?.to_owned()))
    });
    let Some((gaps, color)) = shown else { return vec![] };
    let [r, g, b, _] = checked(&color).unwrap_or(Color::BLACK).to_rgba8(1.0);
    gaps.as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|gap| {
            let v: Vec<f64> = gap.as_array()?.iter().filter_map(Value::as_f64).collect();
            let [x0, y0, x1, y1] = v.as_slice() else { return None };
            Some(gap_line(Point::new(*x0, *y0), Point::new(*x1, *y1), [r, g, b]))
        })
        .collect()
}

/// View › Show Live Paint Gaps: the gaps of the selected Live Paint groups, as lines in each
/// group's Gap Preview Color, drawn as the preview draws them.
pub fn selected_gaps(app: &VectorcraftApp) -> Vec<Overlay> {
    let Some(st) = app.session().active() else { return vec![] };
    let groups = st.selection.objects.iter().filter_map(|id| st.doc.node(*id)).filter(|n| vectorcraft_tools::builder::is_live_paint(n));
    groups
        .flat_map(|n| {
            let color = n.gap_options().color;
            vectorcraft_engine::cmd::live_paint_gaps(&st.doc, n).into_iter().map(move |[a, b]| gap_line(a, b, color))
        })
        .collect()
}

/// A gap from `a` to `b` as a line in `color`, 2 screen points wide.
fn gap_line(a: Point, b: Point, color: [u8; 3]) -> Overlay {
    let mut path = BezPath::new();
    path.move_to(a);
    path.line_to(b);
    Overlay::Path { path, color, width: 2.0, dashed: false }
}
