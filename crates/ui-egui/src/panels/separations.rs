//! Separations Preview panel: process plates C/M/Y/K plus spot plates with eye toggles (one visible
//! plate renders in grayscale or in its ink color; Alt-click an eye to show only that plate, and Alt-click
//! the eye of the plate shown alone to show every plate), and the
//! colour-management controls behind Edit → Color Settings… / Assign Profile… and View → Proof
//! Setup (working spaces, color management policies, intent, black-point compensation, proof
//! target, gamut check).

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use craft::behavior::{ColumnKey, ColumnWidth, DisplayOrder, EditEvent, IconId, ItemSource};
use craft::host::{PickRequest, Picked};
use craft::keymap::CommandRef;
use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::choice::{Checkbox, Radio, RadioGroup};
use craft::ui::contract::{
    Bind, CollectionEvent, ColumnSpec, Entry, FieldLayout, Lazy, Politeness, Props as _, Scroll, SelectMode, Show as _, ShowCollection as _,
    ShowContainer as _, Sizing, ToggleColumn, TooltipSpec, announce, clicked,
};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::{LabelLeast, List, ListRow, ThumbSize, ToggleCell};
use craft::ui::menu::{Menu, MenuItem, PanelRow};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::pickers::Select;
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::runtime::env::Label;
#[cfg(not(target_arch = "wasm32"))]
use craft::{
    behavior::Proposal,
    ui::{runtime::env::Env, style::StyleCx},
};
use egui::{Color32, Ui};
use serde_json::{Value, json};
use vectorcraft_color::cms::{self, Intent, Policy, ProfileKind};
use vectorcraft_doc::Document;
use vectorcraft_render::proof;

use crate::VectorcraftApp;
use crate::file_asks::{Owner, ask};

pub(crate) mod reads;

/// How long the panel waits before it looks again for the inks of files being read.
const READ_REFRESH: std::time::Duration = std::time::Duration::from_millis(250);

const PROOF_TARGETS: [(&str, &str); 7] = [
    ("workingCmyk", "Working CMYK"),
    ("legacyMacRgb", "Legacy Macintosh RGB (Gamma 1.8)"),
    ("srgb", "Internet Standard RGB (sRGB)"),
    ("monitorRgb", "Monitor RGB"),
    ("protanopia", "Color blindness – Protanopia-type"),
    ("deuteranopia", "Color blindness – Deuteranopia-type"),
    ("tritanopia", "Color blindness – Tritanopia-type"),
];

/// The eye column of the Plates list.
const EYE: ColumnKey = ColumnKey::new("eye");
/// The column that holds the plate's chip and name.
const NAME: ColumnKey = ColumnKey::new("name");
#[cfg(not(target_arch = "wasm32"))]
const COVERAGE: ColumnKey = ColumnKey::new("ink-coverage");
/// The command of the panel menu's Show All Plates row.
const SHOW_ALL_PLATES: &str = "ui.separations.showAllPlates";
/// Runs command `id` with `p`; a failure goes to the status bar, so it returns `None`.
fn act(app: &mut VectorcraftApp, id: &str, p: Value) -> Option<Value> {
    match app.run(id, p) {
        Ok(v) => Some(v),
        Err(e) => {
            app.status(e);
            None
        }
    }
}

/// A check box named `label` over `on`; the value the user set this pass.
fn check(ui: &mut Ui, label: &'static str, on: bool, enabled: bool) -> Option<bool> {
    Checkbox::new(Bind::given(on)).label(label).enabled(enabled).id_salt(label).show(ui).value().copied()
}

/// A select named `name` over `items` of `(value, shown name)`, in a field labelled `name` when `caption`, so the
/// select starts at its group's label column; the value the user chose this pass, not one only highlighted.
fn pick<T: Clone + PartialEq + Send + Sync + 'static>(
    ui: &mut Ui,
    name: &str,
    caption: bool,
    enabled: bool,
    current: T,
    items: Vec<(T, String)>,
) -> Option<T> {
    let entries: Vec<Entry<T>> = items.into_iter().map(|(value, label)| Entry::new(value, label)).collect();
    let label = Label::from(name.to_owned());
    let mut picked = None;
    let mut select = |ui: &mut Ui| {
        picked =
            Select::new(label.clone(), Bind::given(current.clone()), &entries).enabled(enabled).id_salt(name).show(ui).events.committed().cloned();
    };
    if caption {
        Field::new(label.clone()).id_salt(("pick", name)).show(ui, |ui, _| select(ui));
    } else {
        Row::new().show(ui, |ui, _| select(ui));
    }
    picked
}

/// One row of the Plates list: the CMYK composite or a plate.
struct PlateRow {
    /// The plate's name; the composite has none.
    plate: Option<String>,
    shown: String,
    /// The plate's ink; the composite has none.
    chip: Option<Color32>,
    visible: bool,
}

/// The Plates list's rows: the CMYK composite, then the plates. The key of a row is its plate's name,
/// so the keyboard focus stays on a plate when another is listed before it.
struct Plates(Vec<PlateRow>);

impl DisplayOrder<Option<String>> for Plates {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn key(&self, at: usize) -> Option<String> {
        self.0.get(at).and_then(|row| row.plate.clone())
    }

    fn text(&self, at: usize) -> Option<Cow<'_, str>> {
        self.0.get(at).map(|row| Cow::Borrowed(row.shown.as_str()))
    }
}

impl ItemSource<Option<String>> for Plates {
    fn toggled(&self, at: usize, column: &ColumnKey) -> bool {
        *column == EYE && self.0.get(at).is_some_and(|row| row.visible)
    }
}

/// The ink `rgb` (0..1 per channel) as a color.
fn chip(rgb: [f32; 3]) -> Color32 {
    let q = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgb(q(rgb[0]), q(rgb[1]), q(rgb[2]))
}

/// The plate catalog and display colors depend on document content, the placed files read and color
/// settings, while each eye's visibility is read from the current preview independently.
struct PlateCatalog {
    document: Weak<Document>,
    revision: u64,
    colors: u64,
    files: proof::PlacedFiles,
    plates: Rc<proof::PlacedPlates>,
}

/// The document's plates, including inks from the placed files read already. No file is read: during
/// `preview` the others are looked for, so the list tells whether one is missing ([`reads`]).
fn panel_plates(app: &VectorcraftApp, doc: &Arc<Document>, revision: u64, preview: bool) -> Rc<proof::PlacedPlates> {
    let files = if preview { proof::PlacedFiles::Held } else { proof::PlacedFiles::Read };
    if app.session.in_interaction() || app.session.tool_busy() {
        return Rc::new(proof::placed_plates(doc, files));
    }
    thread_local! {
        static CATALOG: RefCell<Option<PlateCatalog>> = const { RefCell::new(None) };
    }
    let colors = super::color_key();
    CATALOG.with(|held| {
        let mut held = held.borrow_mut();
        if let Some(cached) = held.as_ref()
            && cached.document.as_ptr() == Arc::as_ptr(doc)
            && cached.revision == revision
            && cached.colors == colors
            && cached.files == files
            && cached.plates.is_current()
        {
            return Rc::clone(&cached.plates);
        }
        let plates = Rc::new(proof::placed_plates(doc, files));
        *held = Some(PlateCatalog { document: Arc::downgrade(doc), revision, colors, files, plates: Rc::clone(&plates) });
        plates
    })
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, PartialEq)]
struct InkPoint {
    document: u64,
    revision: u64,
    at: craft_geom::Point,
    setup: proof::ProofSetup,
    color_generation: u64,
    color_settings: u64,
    plugin_revision: u64,
    /// The plates sampled, in the panel's order: reading a placed file can add one.
    plates: Vec<String>,
    /// Which placed files were not read ([`proof::PlacedPlates::read_state`]).
    files: (Vec<u64>, Vec<bool>),
    /// Counts one redraw per reading that brings at least one file between collections
    /// ([`reads::PlateReads::redraws`]). A nested file can add inks to the art without changing the fields above.
    reads: u64,
}

#[cfg(not(target_arch = "wasm32"))]
type InkValues = Arc<Vec<Option<f64>>>;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
enum InkReadout {
    Sampling(InkPoint),
    Sampled(InkPoint, InkValues),
}

#[cfg(not(target_arch = "wasm32"))]
fn ink_point(app: &VectorcraftApp, view: &proof::ProofView) -> Option<InkPoint> {
    view.separations.as_ref()?;
    let st = app.session.active()?;
    let at = proof::plate_sample_center(&st.doc, app.hover_doc?)?;
    let catalog = panel_plates(app, &st.doc, st.revision, true);
    Some(InkPoint {
        document: st.uid,
        revision: st.revision,
        at,
        setup: view.setup.clone(),
        color_generation: cms::profiles_generation(),
        color_settings: crate::panels::color_key(),
        plugin_revision: vectorcraft_render::effects::plugin_revision(),
        plates: catalog.plates.iter().map(|plate| plate.name.clone()).collect(),
        files: catalog.read_state(),
        reads: app.plate_reads.redraws,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn ink_readout_id(ctx: &egui::Context) -> egui::Id {
    egui::Id::unique(("separations-ink-readout", ctx.viewport_id()))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn ink_readout_pending(app: &VectorcraftApp, ctx: &egui::Context) -> bool {
    let id = ink_readout_id(ctx);
    ink_point(app, &proof::view()).is_some_and(|point| {
        !matches!(
            ctx.data(|data| data.get_temp::<InkReadout>(id)),
            Some(InkReadout::Sampled(previous, _)) if previous == point
        )
    })
}

/// Sample one point at a time off the UI thread; only display values that match the current
/// document revision, point and proof settings. Further pointer moves replace the next sample.
#[cfg(not(target_arch = "wasm32"))]
fn coverage(app: &VectorcraftApp, ui: &Ui, view: &proof::ProofView) -> Option<InkValues> {
    let point = ink_point(app, view)?;
    let ctx = ui.ctx().clone();
    let id = ink_readout_id(&ctx);
    match ctx.data(|data| data.get_temp::<InkReadout>(id)) {
        Some(InkReadout::Sampled(previous, result)) if previous == point => return Some(result),
        Some(InkReadout::Sampling(_)) => return None,
        _ => {}
    }
    if ui.is_sizing_pass() {
        return None;
    }
    let st = app.session.active()?;
    let doc = st.doc.clone();
    let effects = st.plugin_effects.clone();
    let color = cms::active();
    let scope = vectorcraft_engine::file_access::ScopeHandle::capture();
    let worker_ctx = ctx.clone();
    ctx.data_mut(|data| data.insert_temp(id, InkReadout::Sampling(point.clone())));
    let error_point = point.clone();
    let started = std::thread::Builder::new().name("vectorcraft-ink-readout".into()).spawn(move || {
        let mut renderer = vectorcraft_render::Renderer::new();
        let result = scope.run(|| {
            cms::with_active(color, || {
                effects.view(|| point.plates.iter().map(|name| proof::sample_plate(&mut renderer, &doc, &point.setup, name, point.at)).collect())
            })
        });
        worker_ctx.data_mut(|data| {
            if matches!(data.get_temp::<InkReadout>(id), Some(InkReadout::Sampling(current)) if current == point) {
                data.insert_temp(id, InkReadout::Sampled(point, Arc::new(result)));
            }
        });
        worker_ctx.request_repaint();
    });
    if started.is_err() {
        ctx.data_mut(|data| data.insert_temp(id, InkReadout::Sampled(error_point, Arc::new(Vec::new()))));
    }
    None
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn ink_readout_pending(_: &VectorcraftApp, _: &egui::Context) -> bool {
    false
}

/// Tells screen readers which plates a read added: by name for up to eight of them, else how many.
fn announce_added_plates(ctx: &egui::Context, names: &[String]) {
    let text = match names.len() {
        0 => return,
        1..=8 => crate::i18n::fmt(tl!("Plates added: {names}"), &[("names", &names.join(", "))]),
        count => crate::i18n::fmt(tl!("Plates added: {count}"), &[("count", &count.to_string())]),
    };
    announce(ctx, text, Politeness::Polite);
}

/// The list row of `row` with what its name column holds: the name, the chip and the menu of a plate.
fn named_row(row: &PlateRow) -> ListRow<'static> {
    let named = ListRow::new(row.shown.clone()).label_least(LabelLeast::Short);
    let Some(ink) = row.chip else { return named };
    named.row_menu().thumb(ThumbSize::Small, move |painter, rect| {
        painter.painter.rect_filled(rect, 2.0, ink);
    })
}

/// The widths of the name and the Ink Coverage columns for `rows` in the room of `ui`. The names take the width they
/// need, and Ink Coverage takes the rest. Names too wide for the room are cut there, beside a column that still holds a
/// percentage.
#[cfg(not(target_arch = "wasm32"))]
fn column_widths(ui: &Ui, rows: &[PlateRow]) -> (ColumnWidth, ColumnWidth) {
    let control = StyleCx::of_env(ui.ctx(), &Env::of(ui)).control();
    // The eye's column is a control and its gap wide, and a list's columns are at least two controls wide. A second gap
    // allows for rounding.
    let others = 3.0 * control.height + 2.0 * control.gap;
    let names = rows.iter().map(|row| named_row(row).measure_in(ui, Proposal::Ideal).x).fold(0.0, f32::max);
    if names + others <= ui.available_width() {
        (ColumnWidth::Content, ColumnWidth::fill(1.0))
    } else {
        (ColumnWidth::fill(1.0), ColumnWidth::fill(0.0))
    }
}

/// The Plates section: the separations preview switch and the plates with their eyes.
fn plates_section(app: &mut VectorcraftApp, ui: &mut Ui) {
    let mut v = proof::view();
    if let Some(want) = check(ui, tl!("Overprint Preview (separations)"), v.separations.is_some(), app.session.active().is_some()) {
        act(app, "view.separationsPreview", json!({"on": want, "readFiles": false}));
        reads::poll(app);
        v = proof::view();
    }
    let on = v.separations.is_some();
    let Some((document, doc, revision)) = app.session.active().map(|d| (d.uid, d.doc.clone(), d.revision)) else {
        if !ui.is_sizing_pass() {
            app.plate_reads.clear_shown();
        }
        Notice::new(Tone::Neutral, tl!("No document open.")).show(ui);
        return;
    };
    if let Some(gray) = check(ui, tl!("Show Single Plates in Black"), !v.color_single_plate, on) {
        act(app, "view.separationsPreview", json!({"colorSinglePlate": !gray, "readFiles": false}));
    }
    if app.plate_reads.reads(document) {
        ui.ctx().request_repaint_after(READ_REFRESH);
    }
    let catalog = panel_plates(app, &doc, revision, on);
    if !ui.is_sizing_pass() {
        if !on {
            app.plate_reads.clear_shown();
        } else if !app.session.in_interaction() && !app.session.tool_busy() {
            announce_added_plates(ui.ctx(), &app.plate_reads.added(document, revision, &doc, &catalog));
        }
    }
    let plates = &catalog.plates;
    #[cfg(not(target_arch = "wasm32"))]
    let coverage = coverage(app, ui, &v);
    let every = plates.iter().all(|p| v.shows_plate(&p.name));
    let mut rows = vec![PlateRow { plate: None, shown: tl!("CMYK").to_string(), chip: None, visible: every }];
    rows.extend(plates.iter().map(|p| PlateRow {
        plate: Some(p.name.clone()),
        shown: if p.spot { crate::i18n::fmt(tl!("{name} (spot)"), &[("name", &p.name)]) } else { p.name.clone() },
        chip: Some(chip(p.rgb)),
        visible: v.shows_plate(&p.name),
    }));
    let rows = Plates(rows);
    let eye = ColumnSpec::toggle(EYE, Label::Empty, ToggleColumn::default()).icon(IconId::new("eye"));
    #[cfg(target_arch = "wasm32")]
    let columns = vec![eye, ColumnSpec::new(NAME, Label::Empty, ColumnWidth::fill(1.0))];
    #[cfg(not(target_arch = "wasm32"))]
    let columns = {
        let (name, coverage) = column_widths(ui, &rows.0);
        // The heading can be cut, so its tooltip shows it whole.
        let coverage = ColumnSpec::new(COVERAGE, tl!("Ink Coverage"), coverage).tip(tl!("Ink Coverage"));
        vec![eye, ColumnSpec::new(NAME, Label::Empty, name), coverage]
    };
    // Disabled while the preview is off: the eyes then take no press and the rows read dim.
    let out = List::new(tl!("Plates"))
        .id(ui.scope_id().with(("plates", document)))
        .select(SelectMode::None)
        .sizing(Sizing::FillWidth)
        .natural_height(true)
        .enabled(on)
        .columns(columns)
        .show_items(ui, &rows, &mut |key, item| {
            let Some(row) = rows.0.get(item.at) else { return ListRow::new(Label::Empty) };
            let tooltip =
                if key.is_none() { tl!("Show all plates") } else { tl!("Show/hide plate (Alt-click: only this plate; Alt-click again: all plates)") };
            #[cfg_attr(target_arch = "wasm32", expect(unused_mut, reason = "the web build has no Ink Coverage cell to add"))]
            let mut list_row = named_row(row).toggle(ToggleCell::eye(EYE, row.visible).tooltip(tooltip));
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(percent) = item.at.checked_sub(1).and_then(|i| coverage.as_ref()?.get(i).copied().flatten()) {
                list_row = list_row.cell(COVERAGE, format!("{percent:.0}%"));
            }
            list_row.cells(item.cells()).state(item.row.clone())
        });
    if on && !catalog.complete {
        Notice::new(Tone::Warn, tl!("A placed file has not been read in full, so its inks may be missing."))
            .layout(NoticeLayout::Inline)
            .announce(Politeness::Polite)
            .show(ui);
    }
    let target_id = out.response.id.with("ink-menu-target");
    for event in out.events {
        if let CollectionEvent::ContextMenu(request) = &event {
            ui.ctx().data_mut(|data| {
                data.remove::<String>(target_id);
                if let Some(ink) = &request.key {
                    data.insert_temp(target_id, ink.clone());
                }
            });
        }
        // A flip lands once: a click's set, or a sweep's commit at the release. It carries the Alt held at the press.
        let CollectionEvent::Toggle(EditEvent::Set { after: edit, .. } | EditEvent::Commit { after: edit, .. }) = event else { continue };
        let p = match &edit.key {
            Some(plate) => eye_click(plate, edit.mods.alt),
            None => json!({"allPlates": true, "readFiles": false}),
        };
        act(app, "view.separationsPreview", p);
    }
    let name = ui.ctx().data(|data| data.get_temp::<String>(target_id));
    if on && let Some(plate) = name.as_ref().and_then(|name| plates.iter().find(|p| &p.name == name)) {
        let menu = Menu::context(tl!("Plates"), &out.response).show(ui, |ui, _| {
            let toggle = if v.shows_plate(&plate.name) { tl!("Hide Plate") } else { tl!("Show Plate") };
            if MenuItem::new(toggle).show(ui).ran {
                act(app, "view.separationsPreview", eye_click(&plate.name, false));
            }
            if MenuItem::new(tl!("Show Only This Plate")).show(ui).ran {
                act(app, "view.separationsPreview", json!({"only": plate.name, "readFiles": false}));
            }
            if MenuItem::new(tl!("Show All Plates")).show(ui).ran {
                act(app, SHOW_ALL_PLATES, json!({}));
            }
        });
        if menu.output.closed.is_some() {
            ui.ctx().data_mut(|data| data.remove::<String>(target_id));
        }
    } else {
        ui.ctx().data_mut(|data| data.remove::<String>(target_id));
    }
}

/// The `view.separationsPreview` params for a click on plate `name`'s eye: with Alt, that plate
/// alone, or every plate when it already shows alone; without, the plate shown or hidden. The panel
/// lists the plates of the files read already, so the command reads none.
fn eye_click(name: &str, alt: bool) -> Value {
    let key = if alt { "soloToggle" } else { "toggle" };
    json!({ key: name, "readFiles": false })
}

/// The `kind` profiles after `extra` (a built-in entry, shown in the UI language) as `(name, shown
/// name)`; profile names are shown as they are.
pub(crate) fn profile_entries(kind: ProfileKind, extra: Option<&str>) -> Vec<(String, String)> {
    extra
        .map(str::to_string)
        .into_iter()
        .chain(cms::profiles().into_iter().filter(|p| p.kind == kind).map(|p| p.name))
        .map(|n| profile_entry(n, extra))
        .collect()
}

fn profile_entry(name: String, extra: Option<&str>) -> (String, String) {
    let shown = super::label_or_name(&name, extra == Some(name.as_str())).to_string();
    (name, shown)
}

/// The RGB and CMYK picker entries, listed from one ordered profile inventory. Each picker can prepend
/// its own localized built-in choice, as [`profile_entries`] does for an individual picker.
pub(crate) fn rgb_cmyk_profile_entries(extras: [Option<&str>; 2]) -> [Vec<(String, String)>; 2] {
    let mut entries = extras.map(|extra| extra.into_iter().map(|name| profile_entry(name.to_owned(), extra)).collect::<Vec<_>>());
    for profile in cms::profiles() {
        let at = match profile.kind {
            ProfileKind::Rgb => 0,
            ProfileKind::Cmyk => 1,
            ProfileKind::Gray => continue,
        };
        entries[at].push(profile_entry(profile.name, extras[at]));
    }
    entries
}

/// The Color Settings section's rows: the RGB and CMYK working spaces, intent, black point
/// compensation, the RGB and CMYK color management policies, the Ask boxes of Profile Mismatches and
/// Missing Profiles, Load Profile… and Gamut Check, and the profile the active document is assigned. The labelled
/// menus share one label column, so they start at one x.
fn settings_rows(app: &mut VectorcraftApp, ui: &mut Ui) {
    FieldGroup::new(tl!("Color Settings")).show(ui, |ui, _| settings_fields(app, ui));
}

/// The rows of [`settings_rows`].
fn settings_fields(app: &mut VectorcraftApp, ui: &mut Ui) {
    let st = cms::working_settings();
    let working = [("rgb", tl!("RGB:"), &st.rgb), ("cmyk", tl!("CMYK:"), &st.cmyk)];
    for ((key, name, current), entries) in working.into_iter().zip(rgb_cmyk_profile_entries([None, None])) {
        if let Some(n) = pick(ui, name, true, true, current.clone(), entries) {
            act(app, "edit.colorSettings", json!({ key: n }));
        }
    }
    let intents = Intent::ALL.iter().enumerate().map(|(i, x)| (i, intent_label(*x).to_string())).collect();
    let current = Intent::ALL.iter().position(|i| i.id() == st.intent.id()).unwrap_or_default();
    if let Some(i) = pick(ui, tl!("Intent:"), true, true, current, intents)
        && let Some(intent) = Intent::ALL.get(i)
    {
        act(app, "edit.colorSettings", json!({"intent": intent.id()}));
    }
    if let Some(on) = check(ui, tl!("Use Black Point Compensation"), st.bpc, true) {
        act(app, "edit.colorSettings", json!({"bpc": on}));
    }
    // Color management policies: what opening a document does with a profile it is tagged with
    // that is not the working space.
    let policies: [(&str, &str, Policy, &[Policy]); 2] =
        [("rgbPolicy", tl!("RGB Policy:"), st.rgb_policy, &Policy::RGB), ("cmykPolicy", tl!("CMYK Policy:"), st.cmyk_policy, &Policy::CMYK)];
    for (key, label, current, choices) in policies {
        let items = choices.iter().enumerate().map(|(i, p)| (i, policy_label(*p).to_string())).collect();
        let at = choices.iter().position(|p| p.id() == current.id()).unwrap_or_default();
        if let Some(i) = pick(ui, label, true, true, at, items)
            && let Some(p) = choices.get(i)
        {
            act(app, "edit.colorSettings", json!({ key: p.id() }));
        }
    }
    // Profile Mismatches and Missing Profiles: what opening and pasting ask about.
    let mismatches =
        [("askMismatchOpen", tl!("Ask When Opening"), st.ask_mismatch_open), ("askMismatchPaste", tl!("Ask When Pasting"), st.ask_mismatch_paste)];
    let missing = [("askMissingOpen", tl!("Ask When Opening"), st.ask_missing_open)];
    for (caption, boxes) in [(tl!("Profile Mismatches:"), &mismatches[..]), (tl!("Missing Profiles:"), &missing[..])] {
        Field::new(caption).layout(FieldLayout::Above).show(ui, |ui, _| {
            Stack::new().show(ui, |ui, _| {
                for &(key, label, on) in boxes {
                    // The two "Ask When Opening" boxes share a label: the key tells them apart.
                    let value = Checkbox::new(Bind::given(on)).label(label).id_salt(key).show(ui).value().copied();
                    if let Some(on) = value {
                        act(app, "edit.colorSettings", json!({ key: on }));
                    }
                }
            });
        });
    }
    Row::new().show(ui, |ui, _| {
        let load = tl!("Load Profile…");
        let picker = Button::new(load)
            .id_salt("load-profile")
            .enabled(app.host.files().can_pick())
            .tooltip(TooltipSpec::new(load).disabled_text(tl!("Loading color profiles requires a desktop file picker.")));
        if clicked(&picker.show(ui)) {
            load_profile(app);
        }
        if clicked(&Button::new(tl!("Gamut Check")).id_salt("gamut-check").show(ui)) {
            gamut_check(app);
        }
    });
    if let Some(row) = app.session.active().map(|d| AssignRow::of(&d.doc)) {
        assign_rows(app, ui, &row);
    }
    profile_warnings(ui);
}

/// Notices about the installed color profiles and folders that could not be read: the first three,
/// and how many more there are.
fn profile_warnings(ui: &mut Ui) {
    const SHOWN: usize = 3;
    let warnings = cms::installed::warning_details();
    for warning in warnings.iter().take(SHOWN) {
        Notice::new(Tone::Warn, one_line(&warning.message(crate::i18n::msg))).announce(Politeness::Polite).show(ui);
    }
    if warnings.len() > SHOWN {
        Notice::new(Tone::Warn, format!("… (+{})", warnings.len() - SHOWN)).announce(Politeness::Polite).show(ui);
    }
}

/// The longest warning shown, in characters.
const MAX_WARNING: usize = 500;

/// `message`, which holds a file's path, cut to [`MAX_WARNING`] characters and with its control
/// characters replaced.
fn one_line(message: &str) -> String {
    let mut shown: String = message.chars().take(MAX_WARNING).map(|c| if c.is_control() { '\u{fffd}' } else { c }).collect();
    if message.chars().nth(MAX_WARNING).is_some() {
        shown.push('…');
    }
    shown
}

/// Asks for an ICC profile file, off the UI thread; the answer loads it.
fn load_profile(app: &mut VectorcraftApp) {
    let request = PickRequest::open("profile").filter(crate::file_asks::filter_name(crate::i18n::current(), "ICC Profiles"), &["icc", "icm"]);
    // The answer comes later; what `ask` returns now is only the pending marker.
    let _ = ask(app, request, Owner::Free, |app, picked| match picked {
        Picked::Paths(paths) => match paths.first() {
            Some(path) => app.run("color.loadProfile", json!({ "path": path })),
            None => Ok(Value::Null),
        },
        Picked::Contents(files) if !files.is_empty() => Err("loading profiles from disk isn't available in the browser".into()),
        _ => Ok(Value::Null),
    });
}

/// Runs Gamut Check and reports how many colors fall outside the CMYK gamut on the status bar.
fn gamut_check(app: &mut VectorcraftApp) {
    if let Some(r) = act(app, "color.gamutCheck", json!({})) {
        let n = r["outOfGamut"].as_array().map_or(0, Vec::len);
        app.status(gamut_check_status(n));
    }
}

/// Edit › Assign Profile…'s three choices for the active document's color mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AssignChoice {
    /// Don't Color Manage This Document: no profile, so the colors show through the working space.
    None,
    /// The working space of the mode, assigned to the document as its profile.
    Working,
    /// Another profile of the mode's kind.
    Profile,
}

/// What the Assign rows show for a document: the profile of its color mode (`key` is the
/// `edit.assignProfile` param), the working space of that mode, and the other profiles of that kind.
#[derive(Debug)]
struct AssignRow {
    key: &'static str,
    mode: vectorcraft_doc::ColorMode,
    assigned: Option<String>,
    working: String,
    others: Vec<String>,
}

impl AssignRow {
    fn of(doc: &vectorcraft_doc::Document) -> Self {
        let (rgb, cmyk) = vectorcraft_engine::cmd::colormgmt::doc_profiles(doc);
        let st = cms::working_settings();
        let (key, kind, assigned, working) = match doc.color_mode {
            vectorcraft_doc::ColorMode::Rgb => ("rgb", ProfileKind::Rgb, rgb, st.rgb),
            vectorcraft_doc::ColorMode::Cmyk => ("cmyk", ProfileKind::Cmyk, cmyk, st.cmyk),
        };
        let working = cms::canonical_name(&working).to_string();
        let mut others: Vec<String> = cms::profiles().into_iter().filter(|p| p.kind == kind && p.name != working).map(|p| p.name).collect();
        // The profile the document's own file carries is in no list of the app.
        others.extend(assigned.clone().filter(|name| cms::document_profile_name(name).is_some()));
        AssignRow { key, mode: doc.color_mode, assigned, working, others }
    }

    fn choice(&self) -> AssignChoice {
        match &self.assigned {
            None => AssignChoice::None,
            Some(n) if *n == self.working => AssignChoice::Working,
            Some(_) => AssignChoice::Profile,
        }
    }

    /// The `edit.assignProfile` params for `choice` (with `profile`, the profile picked for
    /// [`AssignChoice::Profile`], else the first of the list), or `None` when the document already
    /// has it.
    fn params(&self, choice: AssignChoice, profile: Option<&str>) -> Option<Value> {
        let v = match choice {
            AssignChoice::None => Value::Null,
            AssignChoice::Working => json!(self.working),
            AssignChoice::Profile => json!(profile.or(self.others.first().map(String::as_str))?),
        };
        (v != json!(self.assigned)).then(|| json!({ self.key: v }))
    }
}

/// The Assign rows: Don't Color Manage This Document, the working space of the document's color
/// mode, and Profile with a list of the other profiles of that kind. A pick runs `edit.assignProfile`.
fn assign_rows(app: &mut VectorcraftApp, ui: &mut Ui, row: &AssignRow) {
    let choice = row.choice();
    let shown = if choice == AssignChoice::Profile { row.assigned.as_deref() } else { row.others.first().map(String::as_str) };
    let working = match row.mode {
        vectorcraft_doc::ColorMode::Rgb => tl!("Working RGB: {name}"),
        vectorcraft_doc::ColorMode::Cmyk => tl!("Working CMYK: {name}"),
    };
    let working = crate::i18n::fmt(working, &[("name", &row.working)]);
    let (mut listed, mut chosen) = (None, None);
    Field::new(tl!("Assign:")).layout(FieldLayout::Above).show(ui, |ui, _| {
        let group = RadioGroup::new(tl!("Assign:"), Bind::given(choice)).show(ui, |ui, _| {
            Radio::new(AssignChoice::None).label(tl!("Don't Color Manage This Document")).show(ui);
            Radio::new(AssignChoice::Working).label(working.clone()).show(ui);
            Row::new().show(ui, |ui, _| {
                Radio::new(AssignChoice::Profile).label(tl!("Profile:")).enabled(!row.others.is_empty()).show(ui);
                let items = row.others.iter().map(|n| (n.clone(), profile_label(n))).collect();
                listed = pick(ui, tl!("Profile:"), false, !row.others.is_empty(), shown.unwrap_or_default().to_string(), items);
            });
        });
        chosen = group.output.value().copied();
    });
    let radio = chosen.and_then(|c| row.params(c, shown));
    if let Some(p) = listed.and_then(|n| row.params(AssignChoice::Profile, Some(&n))).or(radio) {
        act(app, "edit.assignProfile", p);
    }
}

/// The name of profile `name` as shown: one that a document's file carries shows its description and
/// that it is the document's, without the digest in its name.
pub(crate) fn profile_label(name: &str) -> String {
    cms::document_profile_name(name).map_or_else(|| name.to_owned(), |own| crate::i18n::fmt(tl!("{name} (document profile)"), &[("name", own)]))
}

/// The name of color management policy `p` in the UI language.
fn policy_label(p: Policy) -> &'static str {
    match p {
        Policy::Off => tl!("Off"),
        Policy::PreserveEmbedded => tl!("Preserve Embedded Profiles"),
        Policy::Convert => tl!("Convert to Working Space"),
        Policy::PreserveNumbers => tl!("Preserve Numbers"),
    }
}

/// The name of rendering intent `i` in the UI language.
pub(crate) fn intent_label(i: Intent) -> &'static str {
    match i {
        Intent::Perceptual => tl!("Perceptual"),
        Intent::RelativeColorimetric => tl!("Relative Colorimetric"),
        Intent::Saturation => tl!("Saturation"),
        Intent::AbsoluteColorimetric => tl!("Absolute Colorimetric"),
    }
}

/// The status bar's line after Gamut Check finds `n` colors outside the CMYK gamut.
pub(crate) fn gamut_check_status(n: usize) -> String {
    if n == 0 {
        "All colors are within the CMYK gamut".into()
    } else {
        crate::i18n::msg_n(n as u64, "{n} color is out of the CMYK gamut", "{n} colors are out of the CMYK gamut", &[])
    }
}

/// The Proof Setup section: the target, Proof Colors, Simulate Paper and Overprint Preview.
fn proof_section(app: &mut VectorcraftApp, ui: &mut Ui) {
    let v = proof::view();
    let cur = v.setup.target.id();
    let mut targets: Vec<(String, String)> = PROOF_TARGETS.iter().map(|(id, l)| (id.to_string(), tl!(*l).to_string())).collect();
    // A target that isn't one of ours (a loaded profile) shows its name as it is.
    if !targets.iter().any(|(id, _)| *id == cur) {
        targets.push((cur.clone(), cur.clone()));
    }
    if let Some(id) = pick(ui, tl!("Proof Setup"), false, true, cur, targets) {
        act(app, "view.proofSetup", json!({"target": id}));
    }
    Row::new().show(ui, |ui, _| {
        if let Some(on) = check(ui, tl!("Proof Colors"), v.proof_colors, true) {
            act(app, "view.proofColors", json!({"on": on}));
        }
        if let Some(on) = check(ui, tl!("Simulate Paper"), v.setup.simulate_paper, v.setup.target.is_cmyk()) {
            act(app, "view.proofSetup", json!({"simulatePaper": on}));
        }
    });
    if let Some(on) = check(ui, tl!("Overprint Preview"), v.overprint, true) {
        act(app, "view.overprintPreview", json!({"on": on}));
    }
}

/// The panel: Plates, Proof Setup and Color Settings, each a fixed section. Edit › Color Settings… /
/// Assign Profile… ask for the last one to be scrolled into view ([`crate::state::UiState::color_settings_scroll`]):
/// the plates and Proof Setup above it fill a short window (#6419).
// PLAN: the sheet says `SectionStack`, which lets the user reorder sections; the old panel had no
// such thing, so the sections sit in a plain `Stack`.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    // The flag is read by every pass of the frame, so a second pass reveals as well; only a real
    // pass (not a sizing one) spends it.
    let reveal = app.ui.color_settings_scroll;
    Stack::new().label(tl!("Separations Preview")).fill().scroll(Scroll::vertical()).show(ui, |ui, _| {
        crate::panels::section(tl!("Separations Preview")).show(ui, |ui, _| plates_section(app, ui));
        crate::panels::section(tl!("Proof Setup")).show(ui, |ui, _| proof_section(app, ui));
        // The scroll target is separate from the controls so they are registered for keyboard navigation
        // even before the section has scrolled into view.
        Lazy::new("color-settings", 0.0).reveal(reveal).show(ui, |_| {});
        crate::panels::section(tl!("Color Settings")).show(ui, |ui, _| settings_rows(app, ui));
    });
    if reveal && !ui.is_sizing_pass() {
        app.ui.color_settings_scroll = false;
    }
}

/// The rows of the panel's menu: Overprint Preview and Proof Colors (their checks come from the
/// menu state) and Show All Plates.
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    ["view.overprintPreview", "view.proofColors", SHOW_ALL_PLATES].into_iter().map(|id| PanelRow::Command(CommandRef::from(id))).collect()
}

/// Show All Plates is available while the separations preview is on.
pub(crate) fn menu_states(_app: &VectorcraftApp, states: &mut CommandStates) {
    states.set(SHOW_ALL_PLATES, CommandState::new().enabled(proof::view().separations.is_some()).title(tl!("Show All Plates")));
}

/// Runs the panel's own menu command `id`; `None` for any other id. Show All Plates shows every
/// plate, those of placed files that are read later included.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, _params: &Value) -> Option<Result<Value, String>> {
    (id == SHOW_ALL_PLATES).then(|| app.run("view.separationsPreview", json!({"allPlates": true, "readFiles": false})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use vectorcraft_engine::Session;

    #[test]
    fn incomplete_plates_are_announced_only_during_preview() {
        use vectorcraft_doc::{ImageBlob, LinkInfo, Node, NodeId, NodeKind, PlacedDocument};

        if !crate::testing::in_own_process("panels::separations::tests::incomplete_plates_are_announced_only_during_preview") {
            return;
        }
        const WARNING: &str = "A placed file has not been read in full, so its inks may be missing.";
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        app.run("view.separationsPreview", json!({"on": true})).unwrap();
        let mut panel = Panel::new(app, plates_section);
        assert!(!panel.shows(WARNING));

        let mut doc = Document::new(100.0, 100.0);
        let placed = PlacedDocument {
            link: LinkInfo::new("missing-ink.vectorcraft"),
            key: "missing-ink-preview".into(),
            bounding: false,
            page_box: Default::default(),
            width: 20.0,
            height: 20.0,
            xf: craft_geom::Affine::IDENTITY,
            placement: Default::default(),
        };
        let mut blob = ImageBlob::new("image/png", Vec::new());
        blob.proxy = Some(blob.bytes.clone());
        doc.images.insert(placed.key.clone(), blob);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, Node::new(NodeId(50), NodeKind::PlacedDocument(Box::new(placed)))).unwrap();
        assert!(panel.app().session.replace_document(0, doc));
        panel.frame();
        assert!(panel.is_live(WARNING));

        panel.app().run("view.separationsPreview", json!({"on": false})).unwrap();
        panel.frame();
        assert!(!panel.is_live(WARNING));
    }

    /// An installed CMYK profile is offered in the CMYK working space list and for a CMYK document, and in no RGB list.
    #[test]
    fn an_installed_cmyk_profile_is_offered_only_in_the_cmyk_lists() {
        if !crate::testing::in_own_process("panels::separations::tests::an_installed_cmyk_profile_is_offered_only_in_the_cmyk_lists") {
            return;
        }
        let name = "Installed Press";
        let dir = vectorcraft_testkit::TempDir::new("separations-installed");
        std::fs::write(dir.join("press.icc"), crate::testing::named_cmyk_profile(name)).unwrap();
        cms::installed::use_folders(vec![dir.to_path_buf()]);
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        let mut offered = |mode: &str| {
            app.run("file.documentColorMode", json!({"mode": mode, "convert": false})).unwrap();
            AssignRow::of(&app.session.active().unwrap().doc).others.iter().any(|n| n == name)
        };
        assert_eq!(["cmyk", "rgb"].map(&mut offered), [true, false], "Assign Profile");
        let listed = |kind| profile_entries(kind, None).contains(&(name.to_owned(), name.to_owned()));
        assert_eq!([ProfileKind::Cmyk, ProfileKind::Rgb].map(listed), [true, false], "the working spaces");
    }

    /// The profile a document's file carries is offered for that document alone, by its description.
    #[test]
    fn a_carried_profile_shows_its_description_in_its_own_document() {
        let carried = format!("Studio RGB (document ICC {})", "a".repeat(64));
        let plain = Document::new(100.0, 100.0);
        let mut tagged = plain.clone();
        for doc in [&plain, &tagged] {
            assert!(!AssignRow::of(doc).others.contains(&carried));
        }
        tagged.color_mode = vectorcraft_doc::ColorMode::Rgb;
        tagged.color_profiles.rgb = Some(carried.clone());
        let row = AssignRow::of(&tagged);
        assert_eq!((row.choice(), row.others.iter().filter(|n| **n == carried).count()), (AssignChoice::Profile, 1));
        assert_eq!(profile_label(&carried), "Studio RGB (document profile)");
        assert_eq!(profile_label(cms::DISPLAY_P3), cms::DISPLAY_P3);
    }

    /// What could not be read shows while it is so: three notices, and the number of the others.
    #[test]
    fn unreadable_profile_folders_show_as_notices_until_they_can_be_read() {
        if !crate::testing::in_own_process("panels::separations::tests::unreadable_profile_folders_show_as_notices_until_they_can_be_read") {
            return;
        }
        let dir = vectorcraft_testkit::TempDir::new("separations-warnings");
        // A file in the place of a folder can't be listed.
        let folders = ["a", "b", "c", "d", "e"].map(|name| dir.join(name));
        for folder in &folders {
            std::fs::write(folder, b"x").unwrap();
        }
        cms::installed::use_folders(folders.to_vec());
        let messages = cms::installed::listing_and_warnings(true).1;
        assert_eq!(messages.len(), 5, "{messages:?}");
        let mut panel = Panel::new(VectorcraftApp::new(Session::new(), Default::default()), |_, ui| profile_warnings(ui));
        let shown: Vec<bool> = messages.iter().map(|message| panel.shows(message)).collect();
        assert_eq!(shown, [true, true, true, false, false], "{:?}", panel.names());
        assert!(panel.shows("… (+2)"), "{:?}", panel.names());
        assert!(panel.is_live(&messages[0]) && panel.is_live("… (+2)"), "a screen reader says them");

        cms::installed::use_folders(vec![dir.to_path_buf()]);
        assert_eq!(cms::installed::listing_and_warnings(true).1, Vec::<String>::new());
        panel.frame();
        assert!(!panel.shows(&messages[0]) && !panel.shows("… (+2)"), "{:?}", panel.names());
    }

    #[test]
    fn a_long_warning_is_cut_between_characters() {
        let whole = "é".repeat(MAX_WARNING);
        assert_eq!(one_line(&whole), whole);
        assert_eq!(one_line(&format!("{whole}é")), format!("{whole}…"));
        assert_eq!(one_line("a\nb\u{7}"), "a\u{fffd}b\u{fffd}");
    }

    /// Ink Coverage is sampled again once a placed file is read whose ink another file brought already.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_file_read_later_samples_the_ink_coverage_again() {
        use craft_geom::{Affine, Point, Rect};
        use vectorcraft_doc::{ImageBlob, LinkInfo, Node, NodeId, NodeKind, PlacedDocument};

        if !crate::testing::in_own_process("panels::separations::tests::a_file_read_later_samples_the_ink_coverage_again") {
            return;
        }
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        app.run("view.separationsPreview", json!({"on": true})).unwrap();
        let file = || {
            let mut file = Document::new(20.0, 20.0);
            let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 1.0, 1.0, 0.0));
            file.swatches.push(vectorcraft_color::Swatch { name: "Both Ink".into(), paint, global: true, spot: true });
            (file, Node::group(NodeId(1), vec![]), Rect::new(0.0, 0.0, 20.0, 20.0))
        };
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let mut place = |id: u64, key: &str| {
            let placed = PlacedDocument {
                link: LinkInfo::new(format!("{key}.vectorcraft")),
                key: key.into(),
                bounding: false,
                page_box: Default::default(),
                width: 20.0,
                height: 20.0,
                xf: Affine::IDENTITY,
                placement: Default::default(),
            };
            let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
            let bytes = blob.bytes.clone();
            doc.images.insert(key.into(), blob);
            doc.insert(Some(layer), 0, Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(placed.clone())))).unwrap();
            (placed, bytes)
        };
        let (first, first_bytes) = place(50, "coverage-first");
        let (later, later_bytes) = place(51, "coverage-later");
        doc.keep_placed_read(&first, first_bytes, file());
        assert!(app.session.replace_document(0, doc));
        app.hover_doc = Some(Point::new(10.0, 10.0));

        let before = ink_point(&app, &proof::view()).unwrap();
        assert!(before.plates.iter().any(|name| name == "Both Ink"));
        vectorcraft_doc::placed_document::prime(&later, later_bytes, file());
        let after = ink_point(&app, &proof::view()).unwrap();
        assert_eq!(after.plates, before.plates);
        assert_ne!(after, before, "the coverage sampled before the read is not shown after it");
        assert_eq!(ink_point(&app, &proof::view()).unwrap(), after);

        // What the panel shows with a sample of `point` kept.
        let shown = |point: &InkPoint| {
            let sample: InkValues = Arc::new(vec![Some(12.0); point.plates.len()]);
            let mut shown = None;
            let ctx = crate::testing::ui_context();
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let id = ink_readout_id(ui.ctx());
                ui.ctx().data_mut(|data| data.insert_temp(id, InkReadout::Sampled(point.clone(), sample.clone())));
                shown = coverage(&app, ui, &proof::view());
            });
            out.textures_delta.clear();
            shown.is_some_and(|values| Arc::ptr_eq(&values, &sample))
        };
        assert!(shown(&after), "a sample taken after the read is shown");
        assert!(!shown(&before), "the percentages of the saved preview are not");
    }

    /// In a docked panel's default width every plate name is whole, and so are the percentages beside them. The names
    /// take their room before the Ink Coverage heading does.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn plate_names_are_whole_beside_the_ink_coverage() {
        // Plate visibility belongs to the process-wide proof view.
        if !crate::testing::in_own_process("panels::separations::tests::plate_names_are_whole_beside_the_ink_coverage") {
            return;
        }
        const ROOM: egui::Vec2 = egui::vec2(234.0, 600.0);
        const PROCESS: [&str; 5] = ["CMYK", "Cyan", "Magenta", "Yellow", "Black"];
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        app.run("view.separationsPreview", json!({"on": true})).unwrap();
        let mut panel = Panel::new(app, plates_section);
        panel.room(ROOM);
        panel.frame();
        panel.frame();
        panel.assert_whole(&PROCESS, ROOM.x);
        panel.assert_whole(&["Ink Coverage"], ROOM.x);

        // Adds spot ink `name`, shows a sample with 60% of it and 100% of each other ink, and checks the row of `name`.
        let with_spot = |panel: &mut Panel, name: &str| {
            let ink = json!({"name": name, "color": {"c": 0, "m": 60, "y": 100, "k": 0}, "spot": true});
            panel.app().run("swatch.new", ink).unwrap();
            panel.app().hover_doc = Some(craft_geom::Point::new(10.0, 10.0));
            let point = ink_point(&panel.app(), &proof::view()).unwrap();
            let sample = point.plates.iter().map(|plate| Some(if plate == name { 60.0 } else { 100.0 })).collect();
            let id = ink_readout_id(panel.ctx());
            panel.ctx().data_mut(|data| data.insert_temp(id, InkReadout::Sampled(point, Arc::new(sample))));
            panel.frame();
            panel.frame();
            panel.assert_whole(&PROCESS, ROOM.x);
            panel.assert_whole(&["100%", "60%"], ROOM.x);
            let (row, percent) = (panel.painted(&format!("{name} (spot)")), panel.painted("60%"));
            assert_eq!((row.len(), percent.len()), (1, 1), "one row of {name}: {:?}", panel.texts());
            assert!((row[0].center().y - percent[0].center().y).abs() < 4.0, "the percentage is on the row of {name}: {row:?} {percent:?}");
        };
        with_spot(&mut panel, "Gloss");
        panel.assert_whole(&["Gloss (spot)"], ROOM.x);

        // A name longer than the panel is cut beside its percentage.
        let long = "Transparent High Gloss Overprint Varnish 2";
        with_spot(&mut panel, long);
        assert!(panel.elided(&format!("{long} (spot)")), "the long name is cut: {:?}", panel.texts());
        panel.assert_whole(&["Gloss (spot)"], ROOM.x);
    }

    #[test]
    fn plate_menu_keyboard_focus_and_actions() {
        use egui::{Key, Modifiers};

        if !crate::testing::in_own_process("panels::separations::tests::plate_menu_keyboard_focus_and_actions") {
            return;
        }
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        app.run("view.separationsPreview", json!({"on": true})).unwrap();
        let mut panel = Panel::new(app, plates_section);
        panel.focus("Black");
        assert!(panel.focused("Black"));
        panel.key(Key::F10, Modifiers::SHIFT);
        panel.frame();
        panel.frame();
        assert!(panel.focused("Hide Plate"));
        for item in ["Hide Plate", "Show Only This Plate", "Show All Plates"] {
            assert!(panel.menu_item_enabled(item));
        }
        panel.key(Key::Escape, Modifiers::NONE);
        panel.frame();
        panel.frame();
        assert!(!panel.shows("Hide Plate"));
        assert!(panel.focused("Black"));
        panel.key(Key::F10, Modifiers::SHIFT);
        panel.frame();
        panel.frame();
        panel.key(Key::ArrowDown, Modifiers::NONE);
        assert!(panel.focused("Show Only This Plate"));
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!(proof::view().separations.unwrap(), ["Black"]);
    }

    /// The keyboard focus stays on a plate when an ink is listed before it.
    #[test]
    fn a_focused_plate_keeps_the_focus_when_an_ink_is_listed_before_it() {
        if !crate::testing::in_own_process("panels::separations::tests::a_focused_plate_keeps_the_focus_when_an_ink_is_listed_before_it") {
            return;
        }
        let ink = |name: &str| {
            let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 0.6, 1.0, 0.0));
            vectorcraft_color::Swatch { name: name.into(), paint, global: true, spot: true }
        };
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        let mut doc = Document::new(100.0, 100.0);
        doc.swatches = vec![ink("Kept Ink")].into();
        assert!(app.session.replace_document(0, doc.clone()));
        app.run("view.separationsPreview", json!({"on": true})).unwrap();
        let mut panel = Panel::new(app, plates_section);
        panel.focus("Kept Ink (spot)");
        assert!(panel.focused("Kept Ink (spot)"));

        doc.swatches.insert(0, ink("Earlier Ink"));
        assert!(panel.app().session.replace_document(0, doc));
        panel.frame();
        panel.frame();
        assert!(panel.shows("Earlier Ink (spot)"));
        assert!(panel.focused("Kept Ink (spot)"));
    }

    #[test]
    fn plate_menu_targets_the_clicked_process_or_spot_ink() {
        // Plate visibility belongs to the process-wide proof view.
        if !crate::testing::in_own_process("panels::separations::tests::plate_menu_targets_the_clicked_process_or_spot_ink") {
            return;
        }
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        app.run("swatch.new", json!({"name": "Menu Test Ink", "color": {"c": 0, "m": 60, "y": 100, "k": 0}, "spot": true})).unwrap();
        app.run("view.separationsPreview", json!({"on": true})).unwrap();
        let visible = || proof::view().separations.unwrap();
        let all = visible();
        let mut panel = Panel::new(app, plates_section);
        panel.secondary_click("Magenta");
        panel.click_menu_item("Hide Plate");
        assert_eq!(visible(), all.iter().filter(|n| n.as_str() != "Magenta").cloned().collect::<Vec<_>>());
        panel.secondary_click("Magenta");
        panel.click_menu_item("Show Plate");
        assert!(visible().iter().any(|n| n == "Magenta"));
        for _ in 0..2 {
            panel.secondary_click("Menu Test Ink (spot)");
            panel.click_menu_item("Show Only This Plate");
            assert_eq!(visible(), ["Menu Test Ink"]);
        }
        panel.secondary_click("Menu Test Ink (spot)");
        panel.click_menu_item("Show All Plates");
        assert_eq!(visible(), all);
    }

    /// The Intent menu shows the working intent's name in the interface language.
    #[test]
    fn intent_menu_names_the_intent_in_the_interface_language() {
        use crate::i18n::LangExt as _;
        // The interface language is process-wide.
        if !crate::testing::in_own_process("panels::separations::tests::intent_menu_names_the_intent_in_the_interface_language") {
            return;
        }
        let intent = cms::working_settings().intent;
        crate::i18n::set_current(crate::i18n::Lang::from_code("cs").expect("cs registered"));
        let shown = intent_label(intent);
        assert_ne!(shown, intent.label(), "the catalog names the intent");
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        let panel = Panel::new(app, settings_rows);
        let (czech, english) = (panel.shows_value(shown), panel.shows_value(intent.label()));
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert!(czech && !english, "the menu shows {shown:?}");
    }

    /// In a narrow panel the CMYK working space is cut short in its menu, and a rest on the menu shows the
    /// profile's whole name.
    #[test]
    fn a_cut_cmyk_working_space_shows_its_whole_name_on_hover() {
        use craft::ui::contract::Role;
        // The working spaces are process-wide.
        if !crate::testing::in_own_process("panels::separations::tests::a_cut_cmyk_working_space_shows_its_whole_name_on_hover") {
            return;
        }
        let name = cms::working_settings().cmyk;
        assert_eq!(name, cms::GENERIC_CMYK);
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        let mut panel = Panel::new(app, settings_rows);
        panel.room(egui::vec2(240.0, 600.0));
        panel.frame();
        let at = panel.rect_role("CMYK:", Role::COMBO_BOX);
        assert!(at.width() < 240.0, "the CMYK menu fits the panel: {at:?}");
        assert!(panel.elided(&name), "the narrow menu cuts the profile name");
        let before = panel.painted(&name).len();
        panel.frame_with(vec![egui::Event::PointerMoved(at.center())]);
        assert_eq!(panel.painted(&name).len(), before, "the tooltip waits for a rest");
        panel.advance(craft::ui::contract::tooltip::DELAY);
        panel.frame();
        panel.frame();
        let shown = panel.painted_runs(&name);
        assert_eq!(shown.len(), before + 1, "a rest on the cut CMYK menu shows {name:?} whole: {shown:?}");
        assert!(
            shown.iter().any(|(rect, clip, elided)| !elided && clip.contains_rect(*rect) && !at.contains_rect(*rect)),
            "the whole name is visible outside the menu: {shown:?} {at:?}"
        );
        panel.frame_with(vec![egui::Event::PointerMoved(egui::pos2(239.0, 599.0))]);
        panel.advance(craft::ui::contract::tooltip::DELAY);
        panel.frame();
        panel.frame();
        assert_eq!(panel.painted(&name).len(), before, "leaving the menu dismisses the tooltip");
    }

    /// The Color Settings menus share one label column: RGB, CMYK, Intent and the two policies start at one x whatever
    /// the length of their own labels.
    #[test]
    fn color_settings_menus_start_at_one_left_edge() {
        use craft::ui::contract::Role;

        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        let panel = Panel::new(app, settings_rows);
        let lefts: Vec<(&str, f32)> = ["RGB:", "CMYK:", "Intent:", "RGB Policy:", "CMYK Policy:"]
            .into_iter()
            .map(|name| (name, panel.rect_role(name, Role::COMBO_BOX).left()))
            .collect();
        let (first, x) = lefts[0];
        for (name, left) in &lefts {
            assert!((left - x).abs() < 0.5, "{name} starts at x {left}, {first} at x {x}");
        }
    }

    #[test]
    fn load_profile_only_offers_a_picker_that_returns_a_path() {
        use craft::host::ScriptedFiles;
        use std::sync::Arc;

        for browser in [false, true] {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({})).unwrap();
            let files = ScriptedFiles::held();
            let files = Arc::new(if browser { files.in_browser() } else { files });
            crate::tests::picks::install_files(&mut app, files.clone());
            let mut panel = Panel::new(app, settings_rows);
            assert_eq!(panel.enabled("Load Profile…"), !browser);
            assert!(panel.enabled("Gamut Check"));
            panel.click("Load Profile…");
            assert_eq!(files.requests().len(), usize::from(!browser));
        }
    }

    #[test]
    fn browser_profile_pick_reports_why_it_cannot_load() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let picker = crate::tests::picks::scripted(&mut app);
        app.status("Previous status");

        load_profile(&mut app);
        picker.cancel();
        crate::file_asks::poll(&mut app);
        assert_eq!(app.ui.status, "Previous status");

        load_profile(&mut app);
        assert_eq!(picker.requests().len(), 2);
        picker.answer_contents(&[("proof.icc", b"test profile")]);
        crate::file_asks::poll(&mut app);
        assert_eq!(app.ui.status, "loading profiles from disk isn't available in the browser");
    }

    /// The panel's Proof Setup list offers the targets of View › Proof Setup, in the same order and
    /// with the same labels, and each one is a target `view.proofSetup` accepts.
    #[test]
    fn proof_targets_match_the_proof_setup_menu() {
        let app = VectorcraftApp::new(Session::new(), Default::default());
        let menu: Vec<(String, String)> = crate::menus::menu_entries(&app)
            .into_iter()
            .filter(|e| e.path == ["View", "Proof Setup"] && e.command.as_deref() == Some("view.proofSetup"))
            .map(|e| (e.params["target"].as_str().unwrap_or_default().to_string(), e.label))
            .collect();
        let panel: Vec<(String, String)> = PROOF_TARGETS.iter().map(|(id, label)| (id.to_string(), label.to_string())).collect();
        assert_eq!(menu, panel);
        assert!(panel.iter().any(|(id, _)| id == "tritanopia"));
        assert!(panel.iter().all(|(id, _)| cms::ProofTarget::parse(id).is_some_and(|t| t.id() == *id)));
    }

    /// Assign Profile's three choices: no profile, the working space assigned as the profile, or
    /// another profile; a choice the document already has runs nothing.
    #[test]
    fn assign_choices_give_the_profile_params_of_the_color_mode() {
        let row = |assigned: Option<&str>| AssignRow {
            key: "rgb",
            mode: vectorcraft_doc::ColorMode::Rgb,
            assigned: assigned.map(str::to_string),
            working: "W".into(),
            others: vec!["A".into(), "B".into()],
        };
        assert_eq!(row(None).choice(), AssignChoice::None);
        assert_eq!(row(Some("W")).choice(), AssignChoice::Working);
        assert_eq!(row(Some("B")).choice(), AssignChoice::Profile);
        assert_eq!(row(None).params(AssignChoice::None, None), None);
        assert_eq!(row(Some("B")).params(AssignChoice::None, None), Some(json!({"rgb": null})));
        assert_eq!(row(None).params(AssignChoice::Working, None), Some(json!({"rgb": "W"})));
        assert_eq!(row(Some("W")).params(AssignChoice::Working, None), None);
        assert_eq!(row(None).params(AssignChoice::Profile, None), Some(json!({"rgb": "A"})));
        assert_eq!(row(Some("W")).params(AssignChoice::Profile, Some("B")), Some(json!({"rgb": "B"})));
        assert_eq!(row(Some("B")).params(AssignChoice::Profile, Some("B")), None);
        let none = AssignRow { others: vec![], ..row(None) };
        assert_eq!(none.params(AssignChoice::Profile, None), None, "no other profile to pick");
    }

    /// Each Ask box sets its own setting, and the first two Assign buttons clear and assign the working space.
    #[test]
    fn the_ask_boxes_and_the_assign_buttons_reach_their_settings() {
        use craft::ui::contract::Role;

        if !crate::testing::in_own_process("panels::separations::tests::the_ask_boxes_and_the_assign_buttons_reach_their_settings") {
            return;
        }
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        app.run("edit.assignProfile", json!({"rgb": null, "cmyk": null})).unwrap();
        let working = AssignRow::of(&app.session.active().unwrap().doc).working;
        let mut panel = Panel::new(app, show);
        let asks = || {
            let st = cms::working_settings();
            [st.ask_mismatch_open, st.ask_mismatch_paste, st.ask_missing_open]
        };
        let mut want = asks();
        for (at, name, nth) in [(0, "Ask When Opening", 0), (1, "Ask When Pasting", 0), (2, "Ask When Opening", 1)] {
            panel.click_role_nth(name, Role::CHECK_BOX, nth);
            panel.frame();
            want[at] = !want[at];
            assert_eq!(asks(), want, "{name} {nth}");
        }
        let rgb = |panel: &Panel| vectorcraft_engine::cmd::colormgmt::doc_profiles(&panel.app().session.active().unwrap().doc).0;
        panel.click_role(&format!("Working RGB: {working}"), Role::RADIO_BUTTON);
        panel.frame();
        assert_eq!(rgb(&panel), Some(working));
        panel.click_role("Don't Color Manage This Document", Role::RADIO_BUTTON);
        panel.frame();
        assert_eq!(rgb(&panel), None);
    }

    /// A profile highlighted in the Assign rows' Profile list assigns nothing, Escape leaves the document as it was,
    /// and the profile chosen with Enter is assigned in one undo step.
    #[test]
    fn a_highlighted_profile_is_assigned_only_once_it_is_chosen() {
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};

        // Assigning a profile to the front document changes the process's active color settings.
        if !crate::testing::in_own_process("panels::separations::tests::a_highlighted_profile_is_assigned_only_once_it_is_chosen") {
            return;
        }
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        app.run("edit.assignProfile", json!({"rgb": null, "cmyk": null})).unwrap();
        let row = AssignRow::of(&app.session.active().unwrap().doc);
        assert!(row.others.len() >= 2, "{row:?}");
        let mut panel = Panel::new(app, show);
        let state = |panel: &Panel| {
            let app = panel.app();
            let st = app.session.active().unwrap();
            (vectorcraft_engine::cmd::colormgmt::doc_profiles(&st.doc), st.history.undo.len())
        };
        let before = state(&panel);
        panel.click_role("Profile:", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.frame();
        assert_eq!(state(&panel), before, "a highlighted profile assigns nothing");
        panel.key(Key::Escape, Modifiers::NONE);
        panel.frame();
        assert_eq!(state(&panel), before, "Escape leaves the document's profiles as they were");
        panel.click_role("Profile:", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        let ((rgb, _), undo) = state(&panel);
        assert_eq!(rgb.as_deref(), Some(row.others[1].as_str()), "Enter assigns the chosen profile");
        assert_eq!(undo, before.1 + 1, "the choice is one undo step");
    }

    /// The Assign rows follow the document's color mode: an RGB document lists the RGB working space
    /// and the RGB profiles and assigns its RGB profile, a CMYK document the CMYK ones, and the other
    /// model's profile stays as it was.
    #[test]
    fn assign_rows_follow_the_document_color_mode() {
        // Assigning a profile to the front document changes the process's active color settings.
        if !crate::testing::in_own_process("panels::separations::tests::assign_rows_follow_the_document_color_mode") {
            return;
        }
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        for (mode, key, kind, other) in [("rgb", "rgb", ProfileKind::Rgb, "cmyk"), ("cmyk", "cmyk", ProfileKind::Cmyk, "rgb")] {
            app.run("edit.assignProfile", json!({"rgb": null, "cmyk": null})).unwrap();
            app.run("file.documentColorMode", json!({"mode": mode, "convert": false})).unwrap();
            let row = AssignRow::of(&app.session.active().unwrap().doc);
            assert_eq!((row.key, row.choice()), (key, AssignChoice::None));
            assert!(!row.others.is_empty() && !row.others.contains(&row.working));
            assert!(row.others.iter().chain([&row.working]).all(|n| cms::profile(n).is_some_and(|p| p.kind == kind)), "{row:?}");
            app.run("edit.assignProfile", row.params(AssignChoice::Profile, None).unwrap()).unwrap();
            let doc = &app.session.active().unwrap().doc;
            let (rgb, cmyk) = vectorcraft_engine::cmd::colormgmt::doc_profiles(doc);
            let (mine, theirs) = if key == "rgb" { (rgb, cmyk) } else { (cmyk, rgb) };
            assert_eq!((mine.as_deref(), theirs), (row.others.first().map(String::as_str), None), "{other} stays untagged");
        }
    }
}
