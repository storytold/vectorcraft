//! File → New: the framework's New Document dialog over VectorCraft's settings. The cards (Recent,
//! Saved and the built-in categories of `file.newPresets`) and the Preset Details rows (size and
//! units, orientation, artboards, bleed, background contents, Advanced Options, More Settings and
//! Manage Profiles) are this file's; the tabs, the card grid, the name field with Save Preset and
//! Create and Close are the framework's. Create runs `file.new` through the held OK, so a refused
//! size keeps the dialog open with the reason; saved-preset edits and the Manage Profiles buttons
//! reach the app through [`pump`].
//!
//! With Preferences › General › New Document › Offer a Clipboard Preset Sized to Copied Art on and eligible art copied,
//! Recent starts with a Clipboard card as large as the art. The dialog and New Without Dialog both start with those
//! settings. Preset cards smaller than the art show "Too small" before their titles.
//!
//! The dialog's fields, as `ui.dialog.set` reads and writes them, are `file.new`'s params
//! (`name` is the document's name, `width`, `height` (pt), `units`, `artboards`, `artboardLayout`,
//! `bleed`, `backgroundContents`, `colorMode`, `rasterEffectsPpi`, `previewMode`,
//! `alignNewObjectsToPixelGrid`, `profile`), plus `basedOn`, the preset the fields were filled from, and
//! `basedOnUnits`, the units of that preset or Recent entry (null when the fields were edited).
//! The dialog opens in Preferences › Units › General, also on a Recent entry made in other units
//! (one in pixels, or a saved preset in the units it was saved in, keeps its units); units chosen in
//! the Units list or set with `ui.dialog.set` stay when a card is picked.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value, json};
use vectorcraft_doc::{Background, CanvasKind, ColorMode, Unit};
use vectorcraft_engine::cmd::newdoc::{self, ArtboardLayout, DocSettings, MAX_ARTBOARDS, PreviewMode, ProfileFile, RASTER_PPI};

use craft::behavior::{ColumnWidth, IconId};
use craft::color_ui::ui::{Paint, PaintChip};
use craft::theme::Srgba;
use craft::ui::buttons::Button;
use craft::ui::choice::{Checkbox, Segmented};
use craft::ui::contract::{Bind, Entry, FieldLayout, Gap, Props as _, Show as _, ShowContainer as _, SideLabel, Sizing, clicked};
use craft::ui::display::{Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout::CellAlign;
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::patterns::form_dialogs::{
    CardCx, CardSource, DetailsCx, DocumentCard, DocumentSettings, HostedNewDocument, NewDocumentDialog, NewDocumentWords, Orientation,
    PresetCategory,
};
use craft::ui::patterns::presets::{GroupPath, NamedPresetEvent, PresetLibrary};
use craft::ui::pickers::Select;
use craft::ui::popover::Popover;
use craft::ui::runtime::env::{Env, Label, LengthUnits, UnitKind, WordRows};
use craft::ui::sections::Section;
use craft::ui::style::TypeRole;
use craft::ui::text::{LinkMode, LinkedWords, NumberField, follow_equal, link_toggle};

use super::host::open_held;
use crate::VectorcraftApp;

/// The fields `file.new` takes.
const PARAMS: [&str; 15] = [
    "preset",
    "name",
    "width",
    "height",
    "units",
    "artboards",
    "artboardLayout",
    "bleed",
    "backgroundContents",
    "colorMode",
    "canvas",
    "rasterEffectsPpi",
    "previewMode",
    "alignNewObjectsToPixelGrid",
    "profile",
];
/// The units New Document offers (all ten).
const UNITS: [Unit; 10] = [
    Unit::Pixels,
    Unit::Points,
    Unit::Picas,
    Unit::Inches,
    Unit::Millimeters,
    Unit::Centimeters,
    Unit::Feet,
    Unit::Yards,
    Unit::Meters,
    Unit::FeetInches,
];
const BACKGROUNDS: [(Background, &str); 2] = [(Background::Transparent, "Transparent (Default)"), (Background::White, "White")];
const COLOR_MODES: [(ColorMode, &str); 2] = [(ColorMode::Rgb, "RGB Color"), (ColorMode::Cmyk, "CMYK Color")];
/// The name settings take once a field of Preset Details was edited: no preset any more.
const CUSTOM: &str = "Custom";
/// The ids of the Manage Profiles buttons' actions, followed by `:` and the profile's name.
const RESET_PROFILE: &str = "profile.reset";
const EDIT_PROFILE: &str = "profile.edit";
/// The size fields' range, in points: the engine accepts a side up to the canvas less both bleeds.
// PLAN: `newdoc::MAX_SIDE` and `MAX_SPACING` are private to the engine; the two constants repeat their values.
const MAX_SIDE: f64 = vectorcraft_doc::MAX_COORD - 2.0 * vectorcraft_doc::setup::MAX_BLEED;
const MIN_SIDE: f64 = 0.01;
const MAX_SPACING: f64 = 1.0e5;

/// What New Document edits: the document's name over the engine's settings, whose own `name` is the
/// preset they were filled from.
#[derive(Clone, Debug, Default)]
pub(crate) struct VcNewDocument {
    /// The new document's name.
    title: String,
    /// The settings; `name` is the preset they came from, `Custom` once edited.
    settings: DocSettings,
    /// The orientation automation set, which [`DocumentSettings::note_set`] turns the page to: read back from the
    /// fields, the width and height carry the orientation, so the one listed with them is not applied.
    turn: Option<Value>,
    /// The units of the card or Recent entry the settings were filled from, which can differ from the units shown:
    /// Recent keeps one entry per size and units, so these tell two entries of one size apart. None once a field
    /// other than the units or the orientation was edited in Preset Details.
    entry_units: Option<Unit>,
    /// The units were chosen in Preset Details ([`Memory::units_chosen`], copied here for the card hooks, which are not
    /// given the memory): the built-in cards show their sizes in those units instead of their own.
    units_chosen: bool,
}

/// The same document whatever orientation a set asked for: `turn` is spent by the set that gave it, `entry_units`
/// only says which card the settings came from, and `units_chosen` only governs the units of the cards shown and
/// picked later.
impl PartialEq for VcNewDocument {
    fn eq(&self, other: &Self) -> bool {
        (&self.title, &self.settings) == (&other.title, &other.settings)
    }
}

impl VcNewDocument {
    /// `settings` as they are, with an empty document name (a card's value).
    fn of(settings: DocSettings) -> Self {
        Self { title: String::new(), settings, turn: None, entry_units: None, units_chosen: false }
    }

    /// The fields as `ui.dialog.set` and `file.new` name them.
    fn value(&self) -> Value {
        let mut v = self.settings.to_json();
        if let Value::Object(m) = &mut v {
            m.insert("name".into(), json!(self.title));
            m.insert("basedOn".into(), json!(self.settings.name));
            m.insert("basedOnUnits".into(), json!(self.entry_units.map(Unit::label)));
        }
        v
    }

    /// The settings the fields `value` describe; a missing field keeps its default and a bad one is
    /// refused with the engine's own message.
    fn from_value(value: &Value) -> Result<Self, String> {
        let mut sizes = value.clone();
        let turn = sizes.as_object_mut().and_then(|m| m.remove("orientation"));
        let read = |p: &Value| DocSettings::default().with_params(p, "ui.dialog.set").map_err(|e| e.to_string());
        // A bad orientation is refused with the engine's own message.
        if let Some(o) = &turn {
            read(&json!({ "orientation": o }))?;
        }
        let mut settings = read(&sizes)?;
        let text = |field: &str, default: &str| match value.get(field) {
            None => Ok(default.to_owned()),
            Some(v) => v.as_str().map(str::to_owned).ok_or_else(|| format!("{field}: expected a string")),
        };
        settings.name = text("basedOn", CUSTOM)?;
        let title = text("name", "")?;
        let entry_units = match value.get("basedOnUnits") {
            None | Some(Value::Null) => None,
            Some(u) => Some(u.as_str().and_then(Unit::named).ok_or_else(|| format!("basedOnUnits: unknown units `{u}`"))?),
        };
        Ok(Self { title, settings, turn, entry_units, units_chosen: false })
    }
}

impl Serialize for VcNewDocument {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for VcNewDocument {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_value(&Value::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

/// What the dialog is set up with besides the cards.
#[derive(Clone, Default)]
pub(crate) struct Setup {
    /// The name of the next untitled document.
    untitled: String,
    /// The New Document profiles, each with what is at its file.
    profiles: Vec<(&'static str, ProfileFile)>,
    /// Whether profiles can be edited (the web build and runs without preferences have no folder).
    has_profile_folder: bool,
    /// Numbers Without Units Are Points.
    bare_points: bool,
    /// The settings of the Clipboard card, read once as the dialog opens ([`newdoc::clipboard_preset`]): a Custom
    /// document the size of the art on the internal clipboard, in Preferences › Units › General. None unless
    /// Preferences › General › New Document › Offer a Clipboard Preset Sized to Copied Art is on and the clipboard holds
    /// objects of a size a document can have.
    clipboard: Option<DocSettings>,
}

impl Setup {
    /// The setup the app's session gives now.
    fn of(app: &VectorcraftApp) -> Self {
        Self {
            untitled: app.session.peek_untitled().to_string(),
            profiles: newdoc::profile_names().map(|name| (name, app.session.new_doc_profile_file(name))).collect(),
            has_profile_folder: app.session.new_doc_profile_dir().is_some(),
            bare_points: app.session.prefs.numbers_without_units_are_points,
            clipboard: newdoc::clipboard_preset(&app.session),
        }
    }
}

/// The Clipboard card ([`Setup::clipboard`]), in the units chosen in Preset Details when units were chosen there.
fn clipboard_card(clipboard: &DocSettings, values: &VcNewDocument, words: &NewDocumentWords) -> DocumentCard<VcNewDocument> {
    let mut s = clipboard.clone();
    if values.units_chosen {
        s.set_units(values.settings.units);
    }
    let line = s.size_label();
    DocumentCard::new(words.clipboard.clone(), line, VcNewDocument { title: values.title.clone(), ..VcNewDocument::of(s) }, CardSource::Clipboard)
}

/// Whether a page `w` × `h` (pt) is narrower or shorter than the art on the clipboard (`clipboard`).
fn smaller_than(w: f64, h: f64, clipboard: &DocSettings) -> bool {
    const EPSILON: f64 = 1e-6;
    w + EPSILON < clipboard.width || h + EPSILON < clipboard.height
}

/// `card` with "Too small" before its title, and the art's size in its hover text, when its page is smaller than the
/// art on the clipboard ([`Setup::clipboard`]); unchanged without a Clipboard card. The size line stays as it was.
fn mark_smaller(mut card: DocumentCard<VcNewDocument>, setup: &Setup) -> DocumentCard<VcNewDocument> {
    let Some(clipboard) = &setup.clipboard else { return card };
    let (w, h) = card.settings.page();
    if !smaller_than(w, h, clipboard) {
        return card;
    }
    let size = DocSettings { units: card.settings.settings.units, ..clipboard.clone() }.size_label();
    card.title = text(&format!("{} · {}", tl!("Too small"), card.title.as_str()));
    card.tooltip = Some(crate::i18n::fmt(tl!("Smaller than the art on the clipboard ({size})"), &[("size", size.as_str())]));
    card
}

/// What the dialog's session keeps for the Preset Details rows.
// PLAN: the sheet's `card_units` and `Setup::general_units` are not kept: a card carries its own units and the
// first settings are filled before the dialog opens, so nothing reads them.
#[derive(Clone, Default)]
pub(crate) struct Memory {
    /// More Settings' pop-up is open.
    more_open: bool,
    /// Manage Profiles' pop-up is open.
    profiles_open: bool,
    /// The units were chosen (other units in the Units list, or any units with `ui.dialog.set`): a card picked after
    /// keeps them, and the built-in cards show their sizes in them.
    units_chosen: bool,
    /// The four bleed fields were unlinked.
    bleed_split: bool,
    /// The units of the settings as the dialog last saw them, which a `ui.dialog.set` of the units replaces.
    /// Opening seeds the actual initial units before either a registered edit or the first frame.
    units: Option<Unit>,
}

impl DocumentSettings for VcNewDocument {
    type Preset = DocSettings;
    type Setup = Setup;
    type Memory = Memory;

    fn name(&self) -> &str {
        &self.title
    }

    fn set_name(&mut self, name: String) {
        self.title = name;
    }

    fn page(&self) -> (f64, f64) {
        (self.settings.width, self.settings.height)
    }

    /// One entry per size (orientation included), units and colour set-up: a landscape and a portrait
    /// A3 are two documents (#2860).
    fn same_document(&self, other: &Self) -> bool {
        let (a, b) = (&self.settings, &other.settings);
        (a.width, a.height, a.units, a.color_mode, a.background, a.canvas) == (b.width, b.height, b.units, b.color_mode, b.background, b.canvas)
    }

    fn fits(&self) -> bool {
        Self::from_value(&self.value()).is_ok()
    }

    fn note_set(&mut self, field: &str, memory: &mut Memory) {
        if field == "units" {
            memory.units_chosen = true;
            // The set read the fields back with Align New Objects to Pixel Grid as it was: units changed from pixels
            // turn it off, as the Units list does.
            if let Some(before) = memory.units.or(self.entry_units) {
                let now = self.settings.units;
                self.settings.units = before;
                self.settings.set_units(now);
            }
        }
        memory.units = Some(self.settings.units);
        self.units_chosen = memory.units_chosen;
        if let Some(o) = self.turn.take().filter(|_| field == "orientation") {
            let name = self.settings.name.clone();
            if let Ok(turned) = self.settings.clone().with_params(&json!({ "orientation": o }), "ui.dialog.set") {
                self.settings = DocSettings { name, ..turned };
            }
        }
    }

    fn open(&mut self, setup: &Setup, _untitled: &str) {
        self.title.clone_from(&setup.untitled);
    }

    fn preset_card(preset: &DocSettings, cx: &CardCx<'_, Self>) -> DocumentCard<Self> {
        mark_smaller(built_in_card(preset, cx.values, cx.orientation), cx.setup)
    }

    /// The Clipboard card first when [`Setup::clipboard`] has one (the dialog opens on it), then the recent documents.
    fn recent_cards(cx: &CardCx<'_, Self>) -> Vec<DocumentCard<Self>> {
        let now = &cx.values.settings;
        let clipboard = cx.setup.clipboard.as_ref().map(|c| clipboard_card(c, cx.values, cx.words));
        let recents = cx.recents.iter().map(|recent| {
            let s = &recent.settings;
            // The entry the fields were filled from shows the units chosen in Preset Details, which
            // the new document will have (#2078); the others keep their own. Entries of one size
            // can differ in their original units or canvas kind.
            let from = cx.values.entry_units.unwrap_or(now.units);
            let chosen = (s.name.as_str(), s.width, s.height, s.units, s.canvas) == (now.name.as_str(), now.width, now.height, from, now.canvas);
            let shown = DocSettings { units: if chosen { now.units } else { s.units }, ..s.clone() };
            let name = card_name(&s.name);
            let title = if s.canvas.is_infinite() { text(&format!("{} · {name}", tl!("Infinite"))) } else { text(name) };
            mark_smaller(DocumentCard::new(title, card_line(&shown), recent.clone(), CardSource::Recent), cx.setup)
        });
        clipboard.into_iter().chain(recents).collect()
    }

    fn saved_card(name: &str, saved: &Self, cx: &CardCx<'_, Self>) -> DocumentCard<Self> {
        // PLAN: `CardSource::Saved` takes a `PresetId` this hook is not given; the framework sets the source of a saved row.
        mark_smaller(DocumentCard::new(text(name), saved.settings.size_label(), saved.clone(), CardSource::Recent), cx.setup)
    }

    /// A card sets everything but the document's name, and keeps the units chosen in Preset Details. A pixel card in
    /// other units chosen there does not align new objects to the pixel grid ([`DocSettings::set_units`]).
    fn apply_card(&mut self, card: &DocumentCard<Self>, _setup: &Setup, memory: &mut Memory) {
        let units = self.settings.units;
        self.settings = card.settings.settings.clone();
        self.entry_units = Some(self.settings.units);
        if memory.units_chosen {
            self.settings.set_units(units);
        }
        memory.units = Some(self.settings.units);
        self.units_chosen = memory.units_chosen;
        memory.bleed_split = !self.settings.bleed.iter().all(|b| *b == self.settings.bleed[0]);
    }

    fn details(ui: &mut egui::Ui, values: &mut Self, cx: &mut DetailsCx<'_, Self>) {
        let words = cx.words();
        let (width, height, orientation, artboards, background, portrait, landscape) = (
            words.width.clone(),
            words.height.clone(),
            words.orientation.clone(),
            words.artboards.clone(),
            words.background.clone(),
            words.portrait.clone(),
            words.landscape.clone(),
        );
        let setup = cx.setup().clone();
        let mut memory = cx.memory().clone();
        let before = values.settings.clone();
        let unit = before.units;
        let lengths = crate::fields::bare_points(LengthUnits::new(UnitKind::Points, unit_kind(unit), pixels_per_inch()), setup.bare_points);
        let current = if before.width > before.height { Orientation::Landscape } else { Orientation::Portrait };
        let (mut turned, mut picked, mut action) = (false, None, None);

        let s = &mut values.settings;
        let units: Vec<Entry<Unit>> = UNITS.iter().map(|u| Entry::new(*u, Label::from(tl!(u.label())))).collect();
        // Each label stands above its field, and the fields fill the column, as Name above them does.
        Field::new(width.clone()).layout(FieldLayout::Above).id_salt("width").show(ui, |ui, _| {
            Row::new().show(ui, |ui, _| {
                size_field(ui, &width, &mut s.width, lengths);
                let select = Select::new(text(tl!("Units")), Bind::given(unit), &units).sizing(Sizing::Content);
                // Picking the units already shown changes nothing, so the built-in cards keep their own units: the
                // dialog keeps its settings only when they changed, and the cards read the choice from them.
                if let Some(u) = select.show(ui).events.committed().cloned().filter(|u| *u != unit) {
                    s.set_units(u);
                    memory.units_chosen = true;
                }
            });
        });
        let compact = compact_details(ui);
        let mut orientation_field = |ui: &mut egui::Ui| {
            Field::new(orientation.clone()).layout(FieldLayout::Above).id_salt("orientation").show(ui, |ui, _| {
                let entries = [
                    Entry::new(Orientation::Portrait, portrait.clone()).icon(IconId::new("orientation_portrait")),
                    Entry::new(Orientation::Landscape, landscape.clone()).icon(IconId::new("orientation_landscape")),
                ];
                picked = Segmented::new(orientation.clone(), Bind::given(current), &entries).show(ui).events.committed().cloned();
            });
        };
        // A wide column holds Height, Orientation and Artboards in one row. A narrow one holds Height and Artboards in
        // two equal shares and Orientation under them, so its two buttons stay side by side.
        let columns: &'static [ColumnWidth] = if compact { &HALVES } else { &THIRDS };
        Grid::new(columns).fill().cells(CellAlign::Top).show(ui, |ui, _| {
            Field::new(height.clone()).layout(FieldLayout::Above).id_salt("height").show(ui, |ui, _| size_field(ui, &height, &mut s.height, lengths));
            if !compact {
                orientation_field(ui);
            }
            Field::new(artboards.clone()).layout(FieldLayout::Above).id_salt("artboards").show(ui, |ui, _| {
                let field = NumberField::new(artboards.clone(), Bind::given(Some(f64::from(s.artboards))))
                    .range(1.0..=f64::from(MAX_ARTBOARDS))
                    .step(1.0)
                    .commit_decimals(0)
                    .sizing(Sizing::FillWidth);
                if let Some(n) = field.show(ui).edit.events.committed().copied().flatten().filter(|n| n.is_finite()) {
                    s.artboards = n.round().clamp(1.0, f64::from(MAX_ARTBOARDS)) as u32;
                }
            });
        });
        if compact {
            orientation_field(ui);
        }
        if let Some(o) = picked
            && o != current
        {
            std::mem::swap(&mut s.width, &mut s.height);
            turned = true;
        }

        let bleed = text(tl!("Bleed"));
        Field::new(bleed.clone()).layout(FieldLayout::Above).id_salt("bleed").show(ui, |ui, _| bleed_row(ui, s, &mut memory, lengths, compact));

        // The list with a chip after it: white, or No Color's slash for transparent.
        Field::new(background.clone()).layout(FieldLayout::Above).id_salt("background").show(ui, |ui, _| {
            Row::new().show(ui, |ui, _| {
                let entries: Vec<Entry<Background>> = BACKGROUNDS.iter().map(|(b, name)| Entry::new(*b, text(tl!(name)))).collect();
                let select = Select::new(background.clone(), Bind::given(s.background), &entries).sizing(Sizing::FillWidth);
                if let Some(b) = select.show(ui).events.committed().copied() {
                    s.background = b;
                }
                background_chip(ui, s.background);
            });
        });

        Section::new(text(tl!("Advanced Options"))).initially_open(false).show(ui, |ui, _| advanced(ui, s));

        // The two buttons side by side, each as wide as its words.
        let (mut more, mut manage) = (None, None);
        Row::new().gap(Gap::Item).show(ui, |ui, _| {
            more = Some(Button::new(text(tl!("More Settings"))).id_salt("more-settings").sizing(Sizing::Content).show(ui));
            manage = Some(Button::new(text(tl!("Manage Profiles"))).id_salt("manage-profiles").sizing(Sizing::Content).show(ui));
        });
        if let Some(more) = &more {
            let mut more_open = memory.more_open != clicked(more);
            Popover::new(text(tl!("More Settings")), Bind::bound(&mut more_open)).opened_by(more).show(ui, |ui, _| more_settings(ui, s, lengths));
            memory.more_open = more_open;
        }
        if let Some(manage) = &manage {
            let mut profiles_open = memory.profiles_open != clicked(manage);
            Popover::new(text(tl!("Manage Profiles")), Bind::bound(&mut profiles_open))
                .opened_by(manage)
                .show(ui, |ui, _| manage_profiles(ui, &setup, &mut action));
            memory.profiles_open = profiles_open;
        }

        // Drafts stay in their controls until committed: ending the preset or choosing units cannot be undone by
        // restoring only a scalar value. Units and orientation only change how the page shows; other edits end the preset.
        // Units changed from pixels also turn Align New Objects to Pixel Grid off, as part of choosing the units.
        let mut after = values.settings.clone();
        after.units = before.units;
        if values.settings.units != before.units {
            after.align_new_objects_to_pixel_grid = before.align_new_objects_to_pixel_grid;
        }
        if !turned && after != before {
            values.settings.name = CUSTOM.into();
            values.entry_units = None;
            cx.drop_card();
        }
        if let Some(o) = picked {
            cx.set_orientation(o);
        }
        if let Some(id) = action {
            cx.request_action(id);
        }
        memory.units = Some(values.settings.units);
        values.units_chosen = memory.units_chosen;
        *cx.memory() = memory;
    }
}

/// The card of the built-in `preset`, turned to the picked `orientation` (a square has none). The card is in the units
/// chosen in Preset Details when units were chosen there, and otherwise in the preset's own units: pixels for the
/// presets sized in pixels, Preferences › Units › General for the others. A pixel preset turned to other units does
/// not align new objects to the pixel grid.
fn built_in_card(preset: &DocSettings, values: &VcNewDocument, orientation: Option<Orientation>) -> DocumentCard<VcNewDocument> {
    let mut s = preset.clone();
    if values.units_chosen {
        s.set_units(values.settings.units);
    }
    let landscape = orientation.map(|o| o == Orientation::Landscape);
    if let Some(landscape) = landscape
        && s.width != s.height
        && (s.width > s.height) != landscape
    {
        std::mem::swap(&mut s.width, &mut s.height);
    }
    let line = s.size_label();
    let value = VcNewDocument { title: values.title.clone(), settings: s, turn: None, entry_units: None, units_chosen: false };
    DocumentCard::new(text(card_name(&preset.name)), line, value, CardSource::preset(None))
}

/// The longest size line, in characters, that a Recent card shows whole in a narrow dialog.
const CARD_LINE_CHARS: usize = 14;

/// The size line of a Recent card: [`DocSettings::size_label`], or the same size with fewer decimals when that line is
/// longer than [`CARD_LINE_CHARS`], down to whole numbers. B4 (ISO) in points reads `709 × 1001 pt` instead of
/// `708.661 × 1000.63 pt`. Preset Details still shows the exact size.
fn card_line(s: &DocSettings) -> String {
    let full = s.size_label();
    if full.chars().count() <= CARD_LINE_CHARS {
        return full;
    }
    let u = s.units;
    let number = |pt: f64, places: usize| {
        let v = format!("{:.*}", places, u.from_pt(pt));
        let v = if places == 0 { v.as_str() } else { v.trim_end_matches('0').trim_end_matches('.') };
        // A side too small for these decimals keeps all of its own: no side reads 0.
        if matches!(v, "0" | "-0") { u.number(pt) } else { v.to_owned() }
    };
    let line = |places| format!("{} × {} {}", number(s.width, places), number(s.height, places), u.suffix());
    (1..u.decimals()).rev().map(line).find(|l| l.chars().count() <= CARD_LINE_CHARS).unwrap_or_else(|| line(0))
}

/// The chip after Background Contents: the paper white, or No Color for transparent. It shows the choice and opens
/// nothing. It is display-only: it is not a Tab stop, offers no click and draws in full color.
fn background_chip(ui: &mut egui::Ui, background: Background) {
    let name = crate::i18n::fmt(tl!("{row} swatch"), &[("row", tl!("Background Contents"))]);
    let paint = match background {
        Background::White => Paint::Solid(Srgba::WHITE),
        Background::Transparent => Paint::None,
    };
    PaintChip::new(name, Bind::given(paint), Srgba::WHITE).display_only().show(ui);
}

/// A label with the text `s`, already translated.
fn text(s: &str) -> Label {
    Label::from(s.to_owned())
}

/// The framework's unit for `unit`; Feet and Inches counts in feet.
fn unit_kind(unit: Unit) -> UnitKind {
    match unit {
        Unit::Pixels => UnitKind::Pixels,
        Unit::Picas => UnitKind::Picas,
        Unit::Inches => UnitKind::Inches,
        Unit::Millimeters => UnitKind::Millimetres,
        Unit::Centimeters => UnitKind::Centimetres,
        Unit::Meters => UnitKind::Metres,
        Unit::Yards => UnitKind::Yards,
        Unit::Feet | Unit::FeetInches => UnitKind::Feet,
        _ => UnitKind::Points,
    }
}

/// Pixels to the inch, as the engine sizes a pixel.
fn pixels_per_inch() -> f64 {
    72.0 / Unit::Pixels.to_pt(1.0)
}

/// The four Bleed fields, each under its side's name, and the link button at the end; linked, an edit to one side sets
/// all four, and turning the link on sets all four to Top's. Each field is as wide as the widest bleed it takes. A wide
/// column holds them in one row. A narrow (`compact`) column holds them in two rows, Top and Bottom above Left and
/// Right, with the link button after Right.
fn bleed_row(ui: &mut egui::Ui, s: &mut DocSettings, memory: &mut Memory, lengths: LengthUnits, compact: bool) {
    let mut linked = !memory.bleed_split;
    let link = LinkMode::Equal.label(&Env::of(ui).words::<LinkedWords>());
    let sides = [text(tl!("Top")), text(tl!("Bottom")), text(tl!("Left")), text(tl!("Right"))];
    let mut edited = None;
    let mut side_field = |ui: &mut egui::Ui, i: usize| {
        // A drag on the side's name scrubs its field.
        let field = Field::new(sides[i].clone()).layout(FieldLayout::Above).side(SideLabel::new().scrub(true)).sizing(Sizing::Content);
        field.id_salt(("bleed", i)).show(ui, |ui, _| {
            let field = NumberField::length(sides[i].clone(), Bind::given(Some(s.bleed[i])), lengths)
                .range(0.0..=vectorcraft_doc::setup::MAX_BLEED)
                .scrub_by_label()
                .sizing(Sizing::Content);
            if let Some(v) = field.show(ui).edit.events.committed().copied().flatten().filter(|v| v.is_finite()) {
                edited = Some((i, v.clamp(0.0, vectorcraft_doc::setup::MAX_BLEED)));
            }
        });
    };
    let mut turned_on = None;
    // Turning the link on sets every side to Top's bleed.
    let mut link_button = |ui: &mut egui::Ui| {
        if let Some(on) = link_toggle(link.clone(), Bind::given(linked)).id_salt("bleed-link").show(ui).value().copied() {
            turned_on = Some(on);
        }
    };
    if compact {
        Stack::new().gap(Gap::Stack).show(ui, |ui, _| {
            Row::new().show(ui, |ui, _| (0..2).for_each(|i| side_field(ui, i)));
            Row::new().show(ui, |ui, _| {
                (2..4).for_each(|i| side_field(ui, i));
                link_button(ui);
            });
        });
    } else {
        Row::new().wrap(true).show(ui, |ui, _| {
            (0..sides.len()).for_each(|i| side_field(ui, i));
            link_button(ui);
        });
    }
    if let Some(on) = turned_on {
        linked = on;
        if on {
            s.bleed = [s.bleed[0]; 4];
        }
    }
    if let Some((i, v)) = edited {
        if linked {
            s.bleed = follow_equal(s.bleed, i, v);
        } else {
            s.bleed[i] = v;
        }
    }
    memory.bleed_split = !linked;
}

/// The Height, Orientation and Artboards row of a wide details column.
const THIRDS: [ColumnWidth; 3] = [ColumnWidth::fill(1.0), ColumnWidth::fill(1.4), ColumnWidth::fill(1.0)];

/// The Height and Artboards row of a narrow details column.
const HALVES: [ColumnWidth; 2] = [ColumnWidth::fill(1.0), ColumnWidth::fill(1.0)];

/// The least width of a wide details column, in control heights: the four Bleed fields and the link button in one row,
/// and Orientation's two buttons side by side between Height and Artboards.
const WIDE_DETAILS: f32 = 11.0;

/// Whether the details column is narrower than [`WIDE_DETAILS`] control heights.
fn compact_details(ui: &egui::Ui) -> bool {
    ui.available_width() < WIDE_DETAILS * Env::of(ui).tokens.size.control.md
}

/// A side of the page in points, shown in the chosen units.
fn size_field(ui: &mut egui::Ui, name: &Label, points: &mut f64, lengths: LengthUnits) {
    let field = NumberField::length(name.clone(), Bind::given(Some(*points)), lengths).range(MIN_SIDE..=MAX_SIDE).sizing(Sizing::FillWidth);
    if let Some(v) = field.show(ui).edit.events.committed().copied().flatten().filter(|v| v.is_finite()) {
        *points = v;
    }
}

/// The rows of Advanced Options: Color Mode, Canvas, Raster Effects, Preview Mode and Align New
/// Objects to Pixel Grid.
fn advanced(ui: &mut egui::Ui, s: &mut DocSettings) {
    let modes: Vec<Entry<ColorMode>> = COLOR_MODES.iter().map(|(m, name)| Entry::new(*m, text(tl!(name)))).collect();
    let ppi: Vec<Entry<u32>> = RASTER_PPI.iter().map(|(v, name)| Entry::new(*v as u32, text(tl!(name)))).collect();
    let previews: Vec<Entry<PreviewMode>> = PreviewMode::ALL
        .iter()
        .map(|m| {
            let name = match m {
                PreviewMode::Default => tl!("Default"),
                PreviewMode::Pixel => tl!("Pixel"),
                PreviewMode::Overprint => tl!("Overprint"),
            };
            Entry::new(*m, text(name))
        })
        .collect();
    let (mode, effects, preview) = (text(tl!("Color Mode")), text(tl!("Raster Effects")), text(tl!("Preview Mode")));
    Field::new(mode.clone()).show(ui, |ui, _| {
        if let Some(m) = Select::new(mode.clone(), Bind::given(s.color_mode), &modes).show(ui).events.committed().copied() {
            s.color_mode = m;
        }
    });
    canvas_field(ui, &mut s.canvas);
    Field::new(effects.clone()).show(ui, |ui, _| {
        // A resolution none of the entries is (a saved preset's 144 ppi) shows as its own value, under the entry value 0.
        let current = RASTER_PPI.iter().find(|(v, _)| *v == s.raster_effects_ppi).map_or(0, |(v, _)| *v as u32);
        let shown = (s.raster_effects_ppi * 100.0).round() / 100.0;
        let unlisted = text(&crate::i18n::fmt(tl!("{n} ppi"), &[("n", &shown.to_string())]));
        let select = Select::new(effects.clone(), Bind::given(current), &ppi).unlisted_label(unlisted);
        if let Some(v) = select.show(ui).events.committed().copied() {
            s.raster_effects_ppi = f64::from(v);
        }
    });
    Field::new(preview.clone()).show(ui, |ui, _| {
        if let Some(m) = Select::new(preview.clone(), Bind::given(s.preview_mode), &previews).show(ui).events.committed().copied() {
            s.preview_mode = m;
        }
    });
    let align = Checkbox::new(Bind::given(s.align_new_objects_to_pixel_grid)).label(text(tl!("Align New Objects to Pixel Grid"))).show(ui);
    if let Some(on) = align.events.committed().copied() {
        s.align_new_objects_to_pixel_grid = on;
    }
}

/// The Canvas choice of Advanced Options: a standard canvas, or an infinite one that holds art much
/// farther from the origin and zooms further.
fn canvas_field(ui: &mut egui::Ui, canvas: &mut CanvasKind) {
    let entries = [Entry::new(CanvasKind::Standard, text(tl!("Standard"))), Entry::new(CanvasKind::Infinite, text(tl!("Infinite")))];
    let name = text(tl!("Canvas"));
    Field::new(name.clone()).show(ui, |ui, _| {
        if let Some(c) = Select::new(name.clone(), Bind::given(*canvas), &entries).show(ui).events.committed().copied() {
            *canvas = c;
        }
    });
}

/// More Settings' pop-up: the artboard layout, spacing and columns. All three are off with one
/// artboard, Columns also for the row and column layouts; columns stay within the artboards.
fn more_settings(ui: &mut egui::Ui, s: &mut DocSettings, lengths: LengthUnits) {
    crate::panels::popover_body(ui, |ui| more_settings_rows(ui, s, lengths));
}

fn more_settings_rows(ui: &mut egui::Ui, s: &mut DocSettings, lengths: LengthUnits) {
    let several = s.artboards > 1;
    let grid = matches!(s.layout, ArtboardLayout::GridByRow | ArtboardLayout::GridByColumn);
    let (layout, spacing, columns, right_to_left) =
        (text(tl!("Artboard Layout")), text(tl!("Spacing")), text(tl!("Columns")), text(tl!("Change to Right-to-Left Layout")));
    Field::new(layout.clone()).show(ui, |ui, _| {
        let entries: Vec<Entry<ArtboardLayout>> = ArtboardLayout::ALL.iter().map(|l| Entry::new(*l, text(tl!(l.label())))).collect();
        if let Some(l) = Segmented::new(layout.clone(), Bind::given(s.layout), &entries).enabled(several).show(ui).events.committed().copied() {
            choose_layout(s, l);
        }
    });
    let rtl = Checkbox::new(Bind::given(s.right_to_left)).label(right_to_left).enabled(several).show(ui);
    if let Some(on) = rtl.events.committed().copied() {
        s.right_to_left = on;
    }
    Field::new(spacing.clone()).show(ui, |ui, _| {
        let field = NumberField::length(spacing.clone(), Bind::given(Some(s.spacing)), lengths).range(0.0..=MAX_SPACING).enabled(several);
        if let Some(v) = field.show(ui).edit.events.committed().copied().flatten().filter(|v| v.is_finite()) {
            s.spacing = v;
        }
    });
    Field::new(columns.clone()).show(ui, |ui, _| {
        let n = f64::from(s.artboards.max(1));
        let shown = f64::from(shown_columns(s));
        let field = NumberField::new(columns.clone(), Bind::given(Some(shown))).range(1.0..=n).step(1.0).commit_decimals(0).enabled(several && grid);
        if let Some(v) = field.show(ui).edit.events.committed().copied().flatten().filter(|v| v.is_finite()) {
            set_columns(s, v.round().clamp(1.0, n) as u32);
        }
    });
}

/// The columns More Settings shows: for a grid by column made with `file.new`'s `rows`, the columns
/// those rows give the current number of artboards, as `file.new` lays them out; otherwise the
/// stored count, where a stored 0 shows the columns `file.new` lays out for the layout. At most
/// one for each artboard.
fn shown_columns(s: &DocSettings) -> u32 {
    let n = s.artboards.max(1);
    if s.layout == ArtboardLayout::GridByColumn && s.rows > 0 {
        u32::try_from(s.grid_columns()).unwrap_or(n)
    } else if s.columns == 0 {
        u32::try_from(s.grid_columns()).unwrap_or(n).clamp(1, n)
    } else {
        s.columns.min(n)
    }
}

/// Chooses a layout in More Settings. Another layout replaces a preset's rows and keeps the column
/// count those rows showed; choosing the layout that is already selected keeps the rows.
fn choose_layout(s: &mut DocSettings, l: ArtboardLayout) {
    if l == s.layout {
        return;
    }
    if s.rows > 0 {
        s.columns = shown_columns(s);
        s.rows = 0;
    }
    s.layout = l;
}

/// A column count entered in More Settings replaces the rows of a preset made with `file.new`'s
/// `rows`; the same count as shown changes nothing.
fn set_columns(s: &mut DocSettings, columns: u32) {
    if columns != shown_columns(s) {
        s.columns = columns;
        s.rows = 0;
    }
}

/// Manage Profiles' pop-up: a row per New Document profile with Edit, which opens the profile as a
/// document, and Reset, which brings back the shipped profile. The button pressed is put in `action`.
fn manage_profiles(ui: &mut egui::Ui, setup: &Setup, action: &mut Option<String>) {
    crate::panels::popover_body(ui, |ui| {
        Text::new(text(tl!("NEW DOCUMENT PROFILES"))).role(TypeRole::SectionCaption).shade(Shade::Muted).show(ui);
        // The names in one column and the Edit and Reset buttons in columns of their own, so the buttons line up.
        Grid::new(&PROFILE_COLUMNS).gap(Gap::Item).show(ui, |ui, _| {
            for (name, file) in &setup.profiles {
                // A link or a folder in the profile's place is not read: its name is dimmed and says why, Edit
                // is off, and Reset removes a link but not a folder.
                let unusable = matches!(file, ProfileFile::NotPlain | ProfileFile::Folder);
                let mut shown = Text::new(text(tl!(name))).id_salt(("profile", name));
                if unusable {
                    let why = tl!("The profile's file is a link or a folder, so new documents get the default settings");
                    shown = shown.shade(Shade::Muted).tooltip(text(why));
                }
                shown.show(ui);
                let edit = Button::new(text(tl!("Edit"))).id_salt(("edit", name)).enabled(setup.has_profile_folder && !unusable);
                if clicked(&edit.show(ui)) {
                    *action = Some(format!("{EDIT_PROFILE}:{name}"));
                }
                let reset = Button::new(text(tl!("Reset"))).id_salt(("reset", name)).enabled(file.resettable());
                if clicked(&reset.show(ui)) {
                    *action = Some(format!("{RESET_PROFILE}:{name}"));
                }
            }
        });
    });
}

/// The columns of Manage Profiles' rows: the profile's name, Edit and Reset.
const PROFILE_COLUMNS: [ColumnWidth; 3] = [ColumnWidth::Content, ColumnWidth::Content, ColumnWidth::Content];

/// The category New Document opens on without a Clipboard card: Recent when it has entries, otherwise Print.
fn first_category(app: &VectorcraftApp) -> &'static str {
    if app.session.prefs.recent_new_docs.is_empty() { "Print" } else { "Recent" }
}

/// The settings of the first preset of `category`, as opening the dialog starts on them; None when
/// the category has none. The most recent entry keeps its size and takes Preferences › Units ›
/// General, as the built-in presets do, unless it is in pixels or it is a saved preset in the units
/// it was saved in.
fn first_settings(app: &VectorcraftApp, category: &str) -> Option<VcNewDocument> {
    let first = newdoc::category(&app.session, category)?.into_iter().next()?;
    // `file.new` reads a named preset in its own units, and names the entry Custom in others.
    let as_saved = newdoc::find(&app.session, &first.name).is_some_and(|p| p.units == first.units);
    let own = !category.eq_ignore_ascii_case("Recent") || first.units == Unit::Pixels || as_saved;
    let units = if own { first.units } else { app.session.default_units() };
    let entry_units = Some(first.units);
    Some(VcNewDocument {
        title: app.session.peek_untitled().to_string(),
        settings: DocSettings { units, ..first },
        turn: None,
        entry_units,
        units_chosen: false,
    })
}

/// The initial settings for both New Document commands: Clipboard, then the most recent entry, then Letter.
fn offered(app: &VectorcraftApp, clipboard: Option<&DocSettings>) -> VcNewDocument {
    if let Some(clipboard) = clipboard {
        return VcNewDocument {
            title: app.session.peek_untitled().to_string(),
            entry_units: Some(clipboard.units),
            ..VcNewDocument::of(clipboard.clone())
        };
    }
    first_settings(app, first_category(app)).unwrap_or_else(|| VcNewDocument {
        title: app.session.peek_untitled().to_string(),
        settings: DocSettings { units: app.session.default_units(), ..DocSettings::default() },
        turn: None,
        entry_units: None,
        units_chosen: false,
    })
}

/// The words that name New Document's name field "Document Name" while the dialog is open, for the window's shell to
/// show its dialogs under. The framework names the field "Name". Temporary: this is removed once the craft-libs pin
/// includes storytold/craft-libs#5291, which names the field and gives Save Document Preset its save icon.
pub(crate) fn name_words(app: &VectorcraftApp) -> Option<WordRows> {
    let open = app.dialogs()?.with(|host| host.is_open::<HostedNewDocument<VcNewDocument>>());
    open.then(|| WordRows::new().row(craft::i18n::Word::keyed("newDocument.name", "Name"), tl!("Document Name")))
}

/// Open New Document with the next untitled name and the initial settings from [`offered`].
pub fn open(app: &mut VectorcraftApp) {
    let Some(ctx) = app.ui_ctx.clone() else {
        app.status(tl!("There is no window to show New Document in."));
        return;
    };
    let setup = Setup::of(app);
    let first = offered(app, setup.clipboard.as_ref());
    let memory = Memory { units: Some(first.settings.units), ..Memory::default() };
    let categories: Vec<PresetCategory<DocSettings>> = newdoc::category_names()
        .skip(2)
        .filter_map(|name| Some(PresetCategory::new(name, text(tl!(name)), newdoc::category(&app.session, name)?)))
        .collect();
    let opens_on_print = app.session.prefs.recent_new_docs.is_empty() && setup.clipboard.is_none();
    let mut saved = PresetLibrary::new();
    for preset in &app.session.prefs.new_doc_presets {
        // The engine keeps names the library refuses (an empty one); such a preset is not offered here.
        saved.add(&GroupPath::root(), &preset.name, VcNewDocument { title: preset.name.clone(), ..VcNewDocument::of(preset.clone()) }).ok();
    }
    let recent: Vec<VcNewDocument> = app.session.prefs.recent_new_docs.iter().cloned().map(VcNewDocument::of).collect();
    let mut dialog = HostedNewDocument::<VcNewDocument>::new(&ctx, first, move |options| {
        NewDocumentDialog::over(Bind::bound(options)).categories(categories.clone()).setup(setup.clone()).saved_after_recent(true).recent_items(true)
    })
    .memory(memory)
    .saved(saved)
    .recent(recent);
    if opens_on_print {
        dialog = dialog.tab("Print");
    }
    open_held(app, dialog, |app, answer| {
        let r = app.run("file.new", Value::Object(params(app, &answer.options)))?;
        report_profile(app, &r);
        Ok(())
    });
}

/// Run what the open New Document dialog asked of the app this frame: saved-preset edits
/// (`file.newPresets.save` and `.delete`) and the Manage Profiles buttons (`file.newProfiles.reset`
/// and `.edit`; an Edit that succeeds closes the dialog). A frame's second pass finds nothing: the
/// dialog hands each request over once.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    let (presets, actions) = dialogs.with(|host| match host.get_mut::<HostedNewDocument<VcNewDocument>>() {
        Some(d) => {
            let events = d.take_preset_events();
            let presets: Vec<PresetEdit> = events
                .into_iter()
                .filter_map(|event| match event {
                    NamedPresetEvent::Create { name, .. } => {
                        let value = d.saved_presets().items().into_iter().find(|item| item.name == name).map(|item| item.value.clone())?;
                        Some(PresetEdit::Save(name, value))
                    }
                    NamedPresetEvent::Delete(name) => Some(PresetEdit::Delete(name)),
                    _ => None,
                })
                .collect();
            (presets, d.take_actions())
        }
        None => (Vec::new(), Vec::new()),
    });
    for edit in presets {
        let done = match edit {
            PresetEdit::Save(name, doc) => save_preset(app, &name, &doc),
            PresetEdit::Delete(name) => app.run("file.newPresets.delete", json!({ "name": name })),
        };
        if let Err(e) = done {
            app.status(e);
        }
    }
    if actions.is_empty() {
        return;
    }
    let mut close = false;
    for id in &actions {
        close |= profile_action(app, id);
    }
    if close {
        dialogs.with(|host| host.cancel::<HostedNewDocument<VcNewDocument>>(ctx));
    } else {
        let setup = Setup::of(app);
        dialogs.with(|host| {
            if let Some(d) = host.get_mut::<HostedNewDocument<VcNewDocument>>() {
                d.set_setup(setup);
            }
        });
    }
}

/// A saved-preset edit of the dialog.
enum PresetEdit {
    /// A preset made of the dialog's settings under this name.
    Save(String, VcNewDocument),
    /// The preset of this name was deleted.
    Delete(String),
}

/// Store `doc` as the preset `name`.
fn save_preset(app: &mut VectorcraftApp, name: &str, doc: &VcNewDocument) -> Result<Value, String> {
    let mut p = params(app, doc);
    p.insert("name".into(), json!(name));
    p.remove("preset");
    app.run("file.newPresets.save", Value::Object(p))
}

/// Run the Manage Profiles action `id` (`profile.reset:<name>` or `profile.edit:<name>`); true when
/// it was an Edit that opened the profile, which closes New Document.
fn profile_action(app: &mut VectorcraftApp, id: &str) -> bool {
    let Some((verb, name)) = id.split_once(':') else { return false };
    let command = match verb {
        RESET_PROFILE => "file.newProfiles.reset",
        EDIT_PROFILE => "file.newProfiles.edit",
        _ => return false,
    };
    match app.run(command, json!({ "name": name })) {
        Ok(_) => verb == EDIT_PROFILE,
        Err(e) => {
            app.status(e);
            false
        }
    }
}

/// Say in the status bar when `file.new`'s result `r` reports a profile it could not read, or
/// color profiles its file carries that can't be used.
fn report_profile(app: &mut VectorcraftApp, r: &Value) {
    if let Some(e) = r.get("profileError") {
        let (name, reason) = (e["profile"].as_str().unwrap_or_default(), e["reason"].as_str().unwrap_or_default());
        app.status(format!("The {name} profile could not be read, so the new document has the default settings: {reason}"));
    } else if let Some(w) = r["warnings"].as_array().filter(|w| !w.is_empty()) {
        app.status(w.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; "));
    }
}

/// New Without Dialog (`file.newWithoutDialog`, Cmd+Alt+N): create the document [`open`] would
/// offer, as its Create would, without showing the dialog. A dialog already open stays open.
pub fn create_without_dialog(app: &mut VectorcraftApp) -> Result<Value, String> {
    let clipboard = newdoc::clipboard_preset(&app.session);
    let p = params(app, &offered(app, clipboard.as_ref()));
    let r = app.run("file.new", Value::Object(p))?;
    report_profile(app, &r);
    Ok(r)
}

/// The `file.new` params of `doc`.
fn params(app: &VectorcraftApp, doc: &VcNewDocument) -> Map<String, Value> {
    let Value::Object(fields) = doc.value() else { return Map::new() };
    let mut p: Map<String, Value> = PARAMS.iter().filter_map(|k| Some((k.to_string(), fields.get(*k)?.clone()))).collect();
    // Only a preset `file.new` knows keeps its name; Custom and Recent entries made from none don't.
    if newdoc::find(&app.session, &doc.settings.name).is_some() {
        p.insert("preset".into(), json!(doc.settings.name));
    }
    p
}

/// Is `name` a built-in preset's? Those are ours (translated); Recent and Saved hold the names of
/// the user's documents and presets, shown as they are.
fn is_builtin_preset(name: &str) -> bool {
    newdoc::CATEGORIES.iter().any(|(_, _, _, presets)| presets.iter().any(|(n, ..)| *n == name))
}

/// A preset's name as shown: a built-in one translated, the user's as it is.
pub(crate) fn preset_name(name: &str) -> &str {
    if is_builtin_preset(name) { tl!(name) } else { name }
}

/// A preset's name on its card: [`preset_name`] without the pixel size it ends with, which the card's size line shows.
/// A built-in name that only its size tells from another of its category (Phone 390×844, Web 1920×1080) keeps it.
fn card_name(name: &str) -> &str {
    let whole = preset_name(name);
    let size_only_repeats = newdoc::CATEGORIES.iter().any(|(_, _, _, presets)| {
        let kind = presets.iter().find(|(n, ..)| *n == name).and_then(|&(n, w, h, _)| n.strip_suffix(format!(" {w}×{h}").as_str()));
        kind.is_some_and(|kind| presets.iter().filter(|(n, ..)| n.starts_with(kind)).count() == 1)
    });
    // A translation may write the size in its own digits, or with spaces round the ×.
    let kind = whole.trim_end_matches(|c: char| c.is_numeric() || c.is_whitespace() || c == '×');
    if size_only_repeats && !kind.is_empty() && whole[kind.len()..].contains('×') { kind } else { whole }
}

#[cfg(test)]
mod tests {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::dialog::StackDialog;
    use egui::{Key, Modifiers};
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::*;

    type Hosted = HostedNewDocument<VcNewDocument>;

    /// An app with a window context, so New Document has a host to open on.
    fn app() -> VectorcraftApp {
        crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()))
    }

    fn ctx(app: &VectorcraftApp) -> egui::Context {
        app.ui_ctx.clone().unwrap()
    }

    /// The open dialog's fields, as `ui.dialog.get` lists them.
    fn fields(app: &VectorcraftApp) -> Value {
        app.dialogs().unwrap().with(|h| h.get::<Hosted>().unwrap().json_fields().unwrap())
    }

    fn actual_preset_dialog() -> Panel {
        let mut app = app();
        let preset = DocSettings {
            name: "Cancel fixture".into(),
            width: 200.0,
            height: 100.0,
            units: Unit::Points,
            artboards: 5,
            layout: ArtboardLayout::GridByColumn,
            columns: 2,
            rows: 4,
            spacing: 10.0,
            color_mode: ColorMode::Rgb,
            background: Background::Transparent,
            raster_effects_ppi: 72.0,
            preview_mode: PreviewMode::Default,
            ..DocSettings::default()
        };
        app.session.prefs.new_doc_presets = vec![preset.clone(), DocSettings { name: "Inch fixture".into(), units: Unit::Inches, ..preset }];
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1100.0));
        // The hosted opening belongs to the fixture's window context.
        open(&mut panel.app());
        set(&panel.app(), "preset", json!("Cancel fixture")).unwrap();
        panel.frame();
        panel.frame();
        assert_eq!(fields(&panel.app())["basedOn"], "Cancel fixture");
        panel
    }

    fn actual_create(panel: &mut Panel, expected: &Value) {
        let expected: VcNewDocument = serde_json::from_value(expected.clone()).unwrap();
        panel.click("Create");
        panel.frame();
        let app = panel.app();
        assert!(!app.dialogs().unwrap().with(|h| h.is_open::<Hosted>()), "{:?}", app.ui.status);
        assert_eq!(app.session.prefs.recent_new_docs[0], expected.settings, "Create preserves the accepted settings and preset metadata");
        let doc = &app.session.active().unwrap().doc;
        assert_eq!(doc.units, expected.settings.units);
        assert_eq!(doc.color_mode, expected.settings.color_mode);
        assert_eq!(doc.canvas, expected.settings.canvas);
        assert_eq!(doc.artboards.len(), expected.settings.artboards as usize);
        assert_eq!(doc.artboards[0].rect.width(), expected.settings.width);
        assert_eq!(doc.artboards[0].rect.height(), expected.settings.height);
        assert_eq!(doc.setup.background, expected.settings.background);
    }

    /// Clicks the control named `name` once the details column has scrolled it into view: at the dialog's open size the
    /// column shows only its first rows.
    fn click_shown(panel: &mut Panel, name: &str) {
        panel.reveal(name);
        panel.click(name);
    }

    /// [`click_shown`] for the control of `role` named `name`.
    fn click_shown_role(panel: &mut Panel, name: &str, role: Role) {
        panel.access_role(name, role, craft::ui::testing::focus::AccessActionKind::ScrollIntoView);
        panel.click_role(name, role);
    }

    /// The side and bleed fields show a length with the unit's decimals, four in millimeters.
    #[test]
    fn sides_and_bleed_show_the_units_decimals() {
        let mut panel = actual_preset_dialog();
        set(&panel.app(), "units", json!("Millimeters")).unwrap();
        set(&panel.app(), "bleed", json!([10, 10, 10, 10])).unwrap();
        panel.frame();
        assert_eq!(panel.value("Height"), Some("35.2778 mm".to_owned()));
        assert_eq!(panel.value("Top"), Some("3.5278 mm".to_owned()));
    }

    fn canceled_detail_choice(label: &str) {
        let mut panel = actual_preset_dialog();
        if matches!(label, "Color Mode" | "Raster Effects" | "Preview Mode") {
            click_shown(&mut panel, "Advanced Options");
        }
        let original = fields(&panel.app());
        click_shown_role(&mut panel, label, Role::COMBO_BOX);
        panel.key(Key::End, Modifiers::NONE);
        panel.frame();
        assert_eq!(fields(&panel.app()), original, "a proposed choice preserves the preset and its full settings");
        panel.key(Key::Escape, Modifiers::NONE);
        assert_eq!(fields(&panel.app()), original, "Escape leaves no setting or preset change");
        if label == "Units" {
            // This follows the same apply_card route as a card pick. A canceled Units proposal must not set
            // units_chosen, which would make this saved preset incorrectly keep Points.
            set(&panel.app(), "preset", json!("Inch fixture")).unwrap();
            panel.frame();
            assert_eq!(fields(&panel.app())["units"], "Inches");
        }
        let expected = fields(&panel.app());
        actual_create(&mut panel, &expected);
    }

    #[test]
    fn canceled_new_document_units_preserve_preset_unit_policy() {
        canceled_detail_choice("Units");
    }
    #[test]
    fn canceled_new_document_background_preserves_preset() {
        canceled_detail_choice("Background Contents");
    }
    #[test]
    fn canceled_new_document_color_mode_preserves_preset() {
        canceled_detail_choice("Color Mode");
    }
    #[test]
    fn canceled_new_document_raster_effects_preserve_preset() {
        canceled_detail_choice("Raster Effects");
    }
    #[test]
    fn canceled_new_document_preview_preserves_preset() {
        canceled_detail_choice("Preview Mode");
    }

    fn canceled_detail_number(label: &str, typed: &str) {
        let mut panel = actual_preset_dialog();
        if matches!(label, "Spacing" | "Columns") {
            click_shown(&mut panel, "More Settings");
        }
        let original = fields(&panel.app());
        panel.click(label);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text(typed);
        assert_eq!(panel.value(label).as_deref(), Some(typed), "the actual numeric field holds the typed draft");
        assert_eq!(fields(&panel.app()), original, "numeric drafts preserve the preset, including its rows");
        panel.key(Key::Escape, Modifiers::NONE);
        if matches!(label, "Spacing" | "Columns") {
            assert_eq!(fields(&panel.app()), original, "closing More Settings keeps the selected preset");
            if panel.shows("Columns") {
                click_shown(&mut panel, "More Settings");
            }
        } else {
            {
                let app = panel.app();
                assert!(!app.dialogs().unwrap().with(|h| h.is_open::<Hosted>()), "Escape from a modal field cancels New Document");
                assert!(app.session.documents().is_empty());
            }
            open(&mut panel.app());
            set(&panel.app(), "preset", json!("Cancel fixture")).unwrap();
            panel.frame();
            assert_eq!(fields(&panel.app()), original);
        }
        actual_create(&mut panel, &original);
    }

    #[test]
    fn canceled_new_document_width_preserves_preset() {
        canceled_detail_number("Width", "250");
    }
    #[test]
    fn canceled_new_document_height_preserves_preset() {
        canceled_detail_number("Height", "150");
    }
    #[test]
    fn canceled_new_document_artboards_preserve_preset() {
        canceled_detail_number("Artboards", "3");
    }
    #[test]
    fn canceled_new_document_bleed_preserves_preset() {
        canceled_detail_number("Top", "3");
    }
    #[test]
    fn canceled_new_document_spacing_preserves_preset() {
        canceled_detail_number("Spacing", "20");
    }
    #[test]
    fn canceled_new_document_columns_preserve_preset_rows() {
        canceled_detail_number("Columns", "3");
    }

    #[test]
    fn new_document_choice_enter_commits_before_create() {
        // Preview Mode's last choice, Overprint, turns on the whole process's Overprint Preview.
        let _view = crate::testing::DefaultProofView::new();
        let mut panel = actual_preset_dialog();
        click_shown(&mut panel, "Advanced Options");
        for (label, key) in [
            ("Units", "units"),
            ("Background Contents", "backgroundContents"),
            ("Color Mode", "colorMode"),
            ("Canvas", "canvas"),
            ("Raster Effects", "rasterEffectsPpi"),
            ("Preview Mode", "previewMode"),
        ] {
            let before = fields(&panel.app())[key].clone();
            click_shown_role(&mut panel, label, Role::COMBO_BOX);
            panel.key(Key::End, Modifiers::NONE);
            panel.key(Key::Enter, Modifiers::NONE);
            assert_ne!(fields(&panel.app())[key], before, "Enter commits {label}");
        }
        assert_eq!(fields(&panel.app())["basedOn"], CUSTOM);
        assert_eq!(fields(&panel.app())["canvas"], "infinite");
        let expected = fields(&panel.app());
        actual_create(&mut panel, &expected);
        assert!(panel.app().session.active().unwrap().doc.canvas.is_infinite(), "the Canvas choice reaches the document");
    }

    /// A saved preset's Raster Effects resolution that the menu does not list shows as its own value, Create keeps it,
    /// and a pick from the menu still replaces it.
    #[test]
    fn a_saved_presets_unlisted_raster_effects_resolution_shows_and_reaches_the_document() {
        for (ppi, pick) in [(144.0, false), (144.5, false), (72.4, false), (144.0, true)] {
            let mut app = app();
            app.session.prefs.new_doc_presets =
                vec![DocSettings { name: "Resolution fixture".into(), raster_effects_ppi: ppi, ..DocSettings::default() }];
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(1280.0, 1100.0));
            open(&mut panel.app());
            set(&panel.app(), "preset", json!("Resolution fixture")).unwrap();
            panel.frame();
            panel.frame();
            click_shown(&mut panel, "Advanced Options");
            panel.access_role("Raster Effects", Role::COMBO_BOX, craft::ui::testing::focus::AccessActionKind::ScrollIntoView);
            let shown = format!("{ppi} ppi");
            assert_eq!(panel.value_role("Raster Effects", Role::COMBO_BOX).as_deref(), Some(shown.as_str()), "the closed menu reads {ppi} ppi");
            assert!(panel.painted(&shown).iter().any(|r| r.width() > 0.0), "the closed menu draws {shown}");
            assert_eq!(fields(&panel.app())["rasterEffectsPpi"], json!(ppi));
            let mut want = ppi;
            if pick {
                click_shown_role(&mut panel, "Raster Effects", Role::COMBO_BOX);
                panel.key(Key::End, Modifiers::NONE);
                panel.key(Key::Enter, Modifiers::NONE);
                panel.frame();
                want = 300.0;
                assert_eq!(panel.value_role("Raster Effects", Role::COMBO_BOX).as_deref(), Some("High (300 ppi)"));
            }
            assert_eq!(fields(&panel.app())["rasterEffectsPpi"], json!(want));
            let expected = fields(&panel.app());
            actual_create(&mut panel, &expected);
            assert_eq!(panel.app().session.active().unwrap().doc.raster_effects_ppi, want, "the document takes {want} ppi");
        }
    }

    #[test]
    fn create_commits_the_focused_width_without_a_prior_tab() {
        for tab_first in [false, true] {
            let mut panel = actual_preset_dialog();
            panel.click("Width");
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("250");
            assert_eq!(panel.value("Width").as_deref(), Some("250"));
            if tab_first {
                panel.key(Key::Tab, Modifiers::NONE);
            }
            let mut expected = fields(&panel.app());
            expected["width"] = json!(250.0);
            expected["basedOn"] = json!(CUSTOM);
            actual_create(&mut panel, &expected);
        }
    }

    /// Set a field of the open dialog, as `ui.dialog.set` does.
    fn set(app: &VectorcraftApp, field: &str, value: Value) -> Result<(), String> {
        let ctx = ctx(app);
        app.dialogs().unwrap().with(|h| {
            let id = h.get::<Hosted>().unwrap().id();
            h.set_json_field(&ctx, id, field, value)
        })
    }

    fn assert_invalid_text_field_is_atomic(field: &str) {
        let mut app = app();
        open(&mut app);
        let original = fields(&app);
        for value in [Value::Null, json!(17), json!(false), json!([]), json!({"text": "Poster"})] {
            let result = set(&app, field, value.clone());
            assert!(result.is_err(), "a supplied non-string {field} is refused, not silently replaced: {value}");
            assert_eq!(fields(&app), original, "refusing {field} preserves every field");
        }
        set(&app, field, json!("Poster")).unwrap();
        assert_eq!(fields(&app)[field], json!("Poster"), "a valid string still reaches the field");
    }

    #[test]
    fn new_document_refuses_a_non_string_name_without_changing_the_dialog() {
        assert_invalid_text_field_is_atomic("name");
    }

    #[test]
    fn new_document_refuses_a_non_string_based_on_without_changing_the_dialog() {
        assert_invalid_text_field_is_atomic("basedOn");
    }

    #[test]
    fn new_document_optional_text_fields_keep_defaults_and_valid_strings() {
        let defaults = VcNewDocument::from_value(&json!({})).unwrap();
        assert_eq!((defaults.title.as_str(), defaults.settings.name.as_str()), ("", CUSTOM));
        let named = VcNewDocument::from_value(&json!({"name": "Poster", "basedOn": "A4"})).unwrap();
        let decoded = VcNewDocument::from_value(&named.value()).unwrap();
        assert_eq!((decoded.title.as_str(), decoded.settings.name.as_str()), ("Poster", "A4"));
    }

    /// The dialog reads rows as `file.new` does: a whole number from 1 to the artboard limit,
    /// `4.0` included, and a fractional, zero or larger count is refused with nothing changed.
    /// In a translated interface the Units menu shows the units in that language, and a unit picked from it is filed
    /// under its English name.
    #[test]
    fn the_units_menu_shows_the_units_in_the_interface_language() {
        use crate::i18n::LangExt as _;
        let pt = crate::i18n::Lang::from_code("pt-br").expect("pt-br registered");
        let [points, units] = ["Points", "Units"].map(|w| crate::i18n::tr(pt, w));
        assert_ne!([points, units], ["Points", "Units"], "pt-br translates Points and Units");
        crate::i18n::set_current(pt);
        let mut app = app();
        general_units(&mut app, "Points");
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1100.0));
        open(&mut panel.app());
        panel.frame();
        panel.frame();
        let shown = (panel.shows_value(points), panel.shows_value("Points"));
        panel.click_role(units, Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!(shown, (true, false), "{:?}", panel.values());
        assert_eq!(fields(&panel.app())["units"], json!("Picas"));
    }

    #[test]
    fn the_dialog_reads_rows_as_file_new_does() {
        let mut app = app();
        open(&mut app);
        set(&app, "artboards", json!(5)).unwrap();
        set(&app, "artboardLayout", json!({"layout": "gridByColumn", "rows": 4.0})).unwrap();
        assert_eq!(fields(&app)["artboardLayout"]["rows"], json!(4));
        for rows in [json!(3.5), json!(0.4), json!(MAX_ARTBOARDS + 1), json!(0)] {
            let e = set(&app, "artboardLayout", json!({"layout": "gridByColumn", "rows": rows})).unwrap_err();
            assert!(e.contains("can't take"), "{rows}: {e}");
            assert_eq!(fields(&app)["artboardLayout"]["rows"], json!(4), "{rows}");
        }
    }

    /// Press Create: the dialog files its answer and the pump runs `file.new` with it.
    fn create(app: &mut VectorcraftApp) {
        let ctx = ctx(app);
        app.dialogs().unwrap().with(|h| h.confirm::<Hosted>(&ctx));
        crate::dialogs::host::pump(app, &ctx);
        // A held OK closes at the dialog's next pass.
        crate::tests_synthetic::key_frame(app, &ctx, vec![]);
    }

    /// Create, then the new document's units.
    fn create_units(app: &mut VectorcraftApp) -> Unit {
        create(app);
        assert!(app.dialogs().unwrap().with(|h| !h.is_open::<Hosted>()), "{:?}", app.ui.status);
        app.session.active().unwrap().doc.units
    }

    fn general_units(app: &mut VectorcraftApp, units: &str) {
        app.run("prefs.set", json!({"key": "unitsGeneral", "value": units, "documentUnits": false})).unwrap();
    }

    /// The window's frames with the dialog open, laid out; the last frame's output.
    fn laid_out(app: &mut VectorcraftApp) -> egui::FullOutput {
        laid_out_in(app, egui::vec2(1280.0, 900.0))
    }

    /// [`laid_out`] in a window of `size`.
    fn laid_out_in(app: &mut VectorcraftApp, size: egui::Vec2) -> egui::FullOutput {
        let ctx = ctx(app);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let mut frame = |i: u32| {
            let input = egui::RawInput { time: Some(0.1 * f64::from(i)), screen_rect: Some(screen), ..Default::default() };
            crate::testing::part_frame(app, &ctx, input, |app, ui| app.ui(ui))
        };
        (0..3).for_each(|i| drop(frame(i)));
        frame(3)
    }

    /// Orientation shows a page icon for Portrait and for Landscape, named for screen readers, as production's buttons
    /// did; before, it showed the words, and Landscape, cut short, ran into Artboards.
    #[test]
    fn orientation_shows_two_page_icons_beside_artboards() {
        let mut app = app();
        open(&mut app);
        let out = laid_out(&mut app);
        let drawn: Vec<(String, egui::Pos2)> = crate::tests_labels::text_shapes(&out)
            .into_iter()
            .map(|(t, transform)| (t.galley.text().to_string(), (transform * t.visual_bounding_rect()).center()))
            .collect();
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        let bounds = |label: &str, role: egui::accesskit::Role| {
            let (_, n) = nodes.iter().find(|(_, n)| n.label() == Some(label) && n.role() == role).unwrap_or_else(|| panic!("no {role:?} {label}"));
            n.bounds().expect("bounds")
        };
        let landscape = bounds("Landscape", egui::accesskit::Role::RadioButton);
        let artboards = bounds("Artboards", egui::accesskit::Role::SpinButton);
        // Artboards follows Landscape on its line, or wraps below it when the column has no room for it.
        assert!(landscape.x1 <= artboards.x0 || landscape.y1 <= artboards.y0, "Landscape {landscape:?} stays clear of Artboards {artboards:?}");
        let group = bounds("Orientation", egui::accesskit::Role::RadioGroup);
        let inside: Vec<_> = drawn
            .iter()
            .filter(|(_, at)| (group.x0..=group.x1).contains(&f64::from(at.x)) && (group.y0..=group.y1).contains(&f64::from(at.y)))
            .collect();
        assert!(inside.is_empty(), "the segments draw icons, not words: {inside:?}");
    }

    /// Each preset card rests on a tile, a light veil of the scrim over the dialog's surface, with its paper on it, so a
    /// card that is not selected still stands apart from the dialog.
    #[test]
    fn resting_preset_cards_stand_on_a_tile() {
        use craft::ui::runtime::env::Env;
        use craft::ui::style::rgba_color;
        let mut scrim = egui::Color32::TRANSPARENT;
        let mut theme =
            crate::testing::ui_context().run_ui(Default::default(), |ui| scrim = rgba_color(Env::of(ui).tokens.tokens().color.surface.scrim));
        // The test reads the theme; no renderer applies the frame's textures.
        theme.textures_delta.clear();
        let mut app = app();
        open(&mut app);
        let out = laid_out(&mut app);
        let nodes = out.platform_output.accesskit_update.as_ref().map(|u| u.nodes.clone()).unwrap_or_default();
        // The Home screen's own document cards stand behind the dialog, and the update lists nodes in no fixed order:
        // the card is looked for under the dialog only.
        let by_id: std::collections::HashMap<_, _> = nodes.iter().map(|(id, n)| (*id, n)).collect();
        let mut in_dialog = Vec::new();
        let mut stack: Vec<_> = nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::Dialog).map(|(id, _)| *id).collect();
        while let Some(id) = stack.pop() {
            if let Some(node) = by_id.get(&id) {
                in_dialog.push(*node);
                stack.extend(node.children().iter().copied());
            }
        }
        let cards: Vec<_> = in_dialog
            .iter()
            .filter(|n| n.role() == egui::accesskit::Role::ListItem && n.label().is_some_and(|l| !l.is_empty()) && n.is_selected() == Some(false))
            .filter_map(|n| n.bounds())
            .map(|b| egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)))
            .collect();
        // The cards' pane scrolls, and a card it cuts off reports only its shown part, shorter than the others: the
        // cards it shows whole are checked.
        let whole = cards.iter().map(|card| card.height()).fold(0.0, f32::max);
        let cards: Vec<_> = cards.into_iter().filter(|card| card.height() >= whole - 1.0).collect();
        assert!(!cards.is_empty(), "a preset card that is not selected");
        let shapes = crate::tests_labels::flat_painted_shapes(&out.shapes);
        let rects: Vec<_> = shapes.iter().filter_map(|shape| if let egui::Shape::Rect(rect) = shape { Some(rect) } else { None }).collect();
        let veil = |fill: egui::Color32| fill.a() > 0 && fill.a() < scrim.a() && fill.to_opaque() == scrim.to_opaque();
        for card in cards {
            assert!(
                rects.iter().any(|rect| veil(rect.fill) && rect.rect.contains_rect(card.shrink(1.0)) && card.expand(1.0).contains_rect(rect.rect)),
                "a veil of the scrim {scrim:?} covers the resting card {card:?}: {:?}",
                rects.iter().filter(|rect| card.expand(1.0).contains_rect(rect.rect)).map(|rect| (rect.rect, rect.fill)).collect::<Vec<_>>()
            );
            assert!(rects.iter().any(|rect| rect.fill == egui::Color32::WHITE && card.contains_rect(rect.rect)), "the card's paper is on the tile");
        }
    }

    /// An app in a window with a `width` × `height` pt rectangle copied onto the internal clipboard, and Offer a
    /// Clipboard Preset Sized to Copied Art set to `offer`.
    fn copied_rectangle(width: f64, height: f64, offer: bool) -> VectorcraftApp {
        let mut app = app();
        app.run("file.new", json!({"preset": "Letter"})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": width, "height": height})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
        app.session.execute("prefs.set", &json!({"key": "newDocumentClipboardPreset", "value": offer})).unwrap();
        app
    }

    /// The texts the open dialog draws.
    fn drawn_texts(app: &mut VectorcraftApp) -> Vec<String> {
        let out = laid_out(app);
        crate::tests_labels::text_shapes(&out).into_iter().map(|(t, _)| t.galley.text().to_owned()).collect()
    }

    /// The preference is off by default, and New Document then offers no Clipboard card and does not open on the
    /// copied art's size.
    #[test]
    fn without_the_preference_new_document_offers_no_clipboard_card() {
        assert!(!Session::new().prefs.new_document_clipboard_preset, "off by default");
        let mut app = copied_rectangle(300.0, 500.0, false);
        assert!(app.session.clipboard.bounds().is_some(), "the rectangle is on the clipboard");
        open(&mut app);
        let f = fields(&app);
        assert_ne!(f["basedOn"], json!(CUSTOM), "the dialog opens on a preset or Recent entry: {f}");
        let drawn = drawn_texts(&mut app);
        assert!(!drawn.iter().any(|t| t == "Clipboard"), "no Clipboard card: {drawn:?}");
        assert!(!drawn.iter().any(|t| t.contains("Too small")), "no card is marked: {drawn:?}");
    }

    /// With the preference on, Recent starts with a Clipboard card as large as the copied art's visual bounds and the
    /// dialog opens on it. The Recent Letter, shorter than the art, draws "Too small" in its title.
    #[test]
    fn the_clipboard_card_is_sized_to_the_copied_art() {
        let mut app = copied_rectangle(300.0, 900.0, true);
        let bounds = app.session.clipboard.bounds().unwrap();
        assert!(bounds.width() >= 300.0 && bounds.height() >= 900.0, "the visual bounds hold the rectangle: {bounds:?}");
        open(&mut app);
        let f = fields(&app);
        assert_eq!((f["width"].as_f64(), f["height"].as_f64()), (Some(bounds.width()), Some(bounds.height())), "{f}");
        assert_eq!(f["basedOn"], json!(CUSTOM), "the Clipboard card is no preset `file.new` knows");
        let drawn = drawn_texts(&mut app);
        assert!(drawn.iter().any(|t| t == "Clipboard"), "Recent shows the Clipboard card: {drawn:?}");
        assert!(drawn.iter().any(|t| t.starts_with("Too small") && t.contains("Letter")), "the Recent Letter is marked: {drawn:?}");
        assert!(!drawn.iter().any(|t| t.contains("Clipboard") && t.contains("Too small")), "the Clipboard card fits its art: {drawn:?}");
    }

    /// Create on the Clipboard card makes a document as large as the copied art.
    #[test]
    fn create_on_the_clipboard_card_makes_a_document_of_its_size() {
        let app = copied_rectangle(300.0, 500.0, true);
        let bounds = app.session.clipboard.bounds().unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1100.0));
        open(&mut panel.app());
        panel.frame();
        panel.frame();
        panel.click("Create");
        panel.frame();
        let app = panel.app();
        assert!(!app.dialogs().unwrap().with(|h| h.is_open::<Hosted>()), "{:?}", app.ui.status);
        let board = app.session.active().unwrap().doc.artboards[0].rect;
        assert_eq!((board.width(), board.height()), (bounds.width(), bounds.height()));
    }

    /// New Without Dialog makes the document the dialog opens on: the copied art's size with the preference on, and
    /// the most recent entry with it off.
    #[test]
    fn new_without_dialog_uses_the_copied_art_size_when_enabled() {
        let mut app = copied_rectangle(300.0, 500.0, true);
        let bounds = app.session.clipboard.bounds().unwrap();
        create_without_dialog(&mut app).unwrap();
        let board = app.session.active().unwrap().doc.artboards[0].rect;
        assert_eq!((board.width(), board.height()), (bounds.width(), bounds.height()));

        let mut app = copied_rectangle(300.0, 500.0, false);
        let bounds = app.session.clipboard.bounds().unwrap();
        create_without_dialog(&mut app).unwrap();
        let board = app.session.active().unwrap().doc.artboards[0].rect;
        assert_ne!((board.width(), board.height()), (bounds.width(), bounds.height()));
    }

    /// With the preference on and nothing copied, New Document opens as it does without it.
    #[test]
    fn an_empty_clipboard_gives_no_clipboard_card() {
        let mut app = app();
        app.session.execute("prefs.set", &json!({"key": "newDocumentClipboardPreset", "value": true})).unwrap();
        assert!(newdoc::clipboard_preset(&app.session).is_none());
        open(&mut app);
        assert_eq!(fields(&app)["basedOn"], json!("Letter"), "the dialog opens on Print's first preset");
        let drawn = drawn_texts(&mut app);
        assert!(!drawn.iter().any(|t| t == "Clipboard"), "{drawn:?}");
    }

    /// A card narrower or shorter than the copied art says so in its title and its hover text, as it is turned: Letter
    /// is too short for 700 × 500 pt of art in portrait and holds it in landscape. A card at least as large in both
    /// sides, and every card without a Clipboard card, is left as it was.
    #[test]
    fn cards_smaller_than_the_copied_art_are_marked() {
        let session = Session::new();
        let letter = DocSettings { units: Unit::Points, ..newdoc::find(&session, "Letter").unwrap() };
        let a3 = newdoc::find(&session, "A3").unwrap();
        let clipboard = DocSettings { name: CUSTOM.into(), width: 700.0, height: 500.0, units: Unit::Points, ..DocSettings::default() };
        let setup = Setup { clipboard: Some(clipboard), ..Setup::default() };
        let values = VcNewDocument::of(letter.clone());
        let marked = |preset: &DocSettings, o, setup: &Setup| mark_smaller(built_in_card(preset, &values, o), setup);

        let portrait = marked(&letter, Some(Orientation::Portrait), &setup);
        assert_eq!(portrait.title.as_str(), "Too small · Letter");
        assert_eq!(portrait.line, "612 × 792 pt", "the size line stays whole");
        assert!(portrait.tooltip.as_deref().is_some_and(|t| t.contains("700 × 500 pt")), "{:?}", portrait.tooltip);
        let landscape = marked(&letter, Some(Orientation::Landscape), &setup);
        assert!(landscape.title.as_str() == "Letter" && landscape.tooltip.is_none(), "{}", landscape.title.as_str());
        let large = marked(&a3, Some(Orientation::Portrait), &setup);
        assert!(!large.title.as_str().contains("Too small"), "{}", large.title.as_str());
        let without = marked(&letter, Some(Orientation::Portrait), &Setup::default());
        assert_eq!(without, built_in_card(&letter, &values, Some(Orientation::Portrait)), "no Clipboard card, no mark");

        let saved = VcNewDocument::of(DocSettings { width: 600.0, height: 600.0, ..letter });
        let row = mark_smaller(DocumentCard::new(text("Mine"), saved.settings.size_label(), saved, CardSource::Recent), &setup);
        assert_eq!(row.title.as_str(), "Too small · Mine", "a saved or Recent row is marked too");
    }

    /// Recent shows each entry as it was made: a portrait and a landscape A3 are two documents, and
    /// the built-in cards turn to the picked orientation (#2860).
    #[test]
    fn recent_cards_keep_the_orientation_they_were_made_in() {
        let app = VectorcraftApp::new(Session::new(), Default::default());
        let a3 = newdoc::find(&app.session, "A3").unwrap();
        let landscape = VcNewDocument::of(DocSettings { width: a3.height, height: a3.width, ..a3.clone() });
        let portrait = VcNewDocument::of(a3.clone());
        assert!(!landscape.same_document(&portrait));
        assert!(portrait.same_document(&portrait.clone()));
        for preset in newdoc::category(&app.session, "Print").unwrap() {
            let card = built_in_card(&preset, &portrait, Some(Orientation::Portrait));
            let (w, h) = card.settings.page();
            assert!(h >= w, "{} turns portrait", preset.name);
        }
    }

    /// Recent is headed as the recent documents it lists, and Saved is the second tab, right after Recent; before,
    /// Recent read "Blank Document Presets (n)" and Saved was the last tab.
    #[test]
    fn recent_heads_its_documents_and_saved_follows_it() {
        use egui::accesskit::Role;
        let mut app = app();
        app.run("file.new", json!({"preset": "Letter"})).unwrap();
        app.run("file.new", json!({"preset": "Web 1920×1080"})).unwrap();
        open(&mut app);
        let out = laid_out(&mut app);
        let drawn: Vec<String> = crate::tests_labels::text_shapes(&out).into_iter().map(|(t, _)| t.galley.text().to_uppercase()).collect();
        assert!(drawn.iter().any(|t| t == "YOUR RECENT ITEMS (2)"), "Recent counts its two documents: {drawn:?}");
        assert!(!drawn.iter().any(|t| t.starts_with("BLANK DOCUMENT PRESETS")), "Recent is not headed as presets: {drawn:?}");
        // The Home screen behind the dialog has tabs of its own: only the dialog's are read.
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        let by_id: std::collections::HashMap<_, _> = nodes.iter().map(|(id, n)| (*id, n)).collect();
        let mut stack: Vec<_> = nodes.iter().filter(|(_, n)| n.role() == Role::Dialog).map(|(id, _)| *id).collect();
        let mut tabs = Vec::new();
        while let Some(id) = stack.pop() {
            if let Some(node) = by_id.get(&id) {
                if let (Role::Tab, Some(label), Some(b)) = (node.role(), node.label(), node.bounds()) {
                    tabs.push((b.x0, label.to_owned()));
                }
                stack.extend(node.children().iter().copied());
            }
        }
        tabs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let order: Vec<&str> = tabs.iter().map(|(_, label)| label.as_str()).collect();
        assert!(order.len() > 2, "the dialog's tabs: {order:?}");
        assert_eq!(order[..2], ["Recent", "Saved"], "Saved follows Recent: {order:?}");
    }

    #[test]
    fn a_preset_fills_the_details_and_create_makes_the_document() {
        let mut app = app();
        open(&mut app);
        let f = fields(&app);
        assert_eq!((&f["name"], &f["basedOn"], &f["colorMode"]), (&json!("Untitled-1"), &json!("Letter"), &json!("cmyk")));
        for (k, v) in [
            ("units", json!("Pixels")),
            ("width", json!(3840.0)),
            ("height", json!(2160.0)),
            ("colorMode", json!("rgb")),
            ("artboards", json!(4)),
            ("artboardLayout", json!({"layout": "gridByRow", "columns": 2, "spacing": 10})),
            ("bleed", json!([0, 0, 0, 0])),
            ("previewMode", json!("pixel")),
            ("backgroundContents", json!("white")),
        ] {
            set(&app, k, v).unwrap();
        }
        create(&mut app);
        let st = app.session.active().unwrap();
        let rects: Vec<_> = st.doc.artboards.iter().map(|a| (a.rect.x0, a.rect.y0)).collect();
        assert_eq!(rects, [(0.0, 0.0), (3850.0, 0.0), (0.0, 2170.0), (3850.0, 2170.0)]);
        assert_eq!(st.doc.setup.background, vectorcraft_doc::Background::White);
        assert!(app.ui.view.pixel_preview, "Pixel preview mode");
        // Next time it opens on the document just made, named after the next untitled one.
        open(&mut app);
        assert_eq!(fields(&app)["name"], json!("Untitled-2"));
    }

    /// Create with the Film & Video profile in the fields opens the document with the transparency
    /// grid shown; with the Print profile or none it stays hidden.
    #[test]
    fn a_film_and_video_profile_creates_a_document_with_the_transparency_grid() {
        let mut app = app();
        for (profile, shown) in [(json!("Film & Video"), true), (json!("Print"), false), (Value::Null, false)] {
            open(&mut app);
            set(&app, "profile", profile.clone()).unwrap();
            assert_eq!(fields(&app)["profile"], profile);
            create(&mut app);
            assert!(app.dialogs().unwrap().with(|h| !h.is_open::<Hosted>()), "{:?}", app.ui.status);
            assert_eq!(app.session.active().unwrap().transparency_grid, shown, "{profile}");
        }
    }

    /// The New Document key and fields in docs/control-protocol.md.
    const CONTROL_NEW_DOCUMENT: [&str; 4] = [
        "opens the `new-document` dialog",
        "`tab` (the tab shown, such as `recent`)",
        "Use `ui.click {control: {name: \"Preset Name\", role: \"TextInput\"}}` on the Preset Name field, select its text with \
         `ui.key {key: \"A\", cmd: true}` and enter the name with `ui.text`",
        "(there is no `ui.dialog.set` field for the preset name)",
    ];

    /// New Document answered with the requests docs/control-protocol.md gives, sent through the control channel:
    /// `tab` and `preset` are fields, the tab, preset-name and saving fields the dialog does not list are refused, and
    /// the Save Document Preset pane saves a preset under the name typed into Preset Name.
    #[test]
    fn the_documented_new_document_fields_are_the_ones_it_takes() {
        crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../docs/control-protocol.md"), &CONTROL_NEW_DOCUMENT);
        let mut app = app();
        app.session.prefs.new_doc_presets = vec![DocSettings { name: "Poster".into(), width: 300.0, height: 500.0, ..DocSettings::default() }];
        open(&mut app);
        let listed = crate::control::inspect(&app, &ctx(&app))["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("listed");
        assert_eq!(listed["key"], "new-document", "{listed}");
        for field in ["category", "presetName", "__saving", "advanced", "bleedLinked"] {
            assert!(listed["fields"].get(field).is_none(), "{field} is listed: {listed}");
            let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": field, "value": "Print"}));
            assert_eq!(r["ok"], false, "New Document takes {field}: {r}");
            assert_eq!(r["error"], format!("unknown field `{field}`"), "{r}");
        }
        for (field, value) in [("tab", json!("recent")), ("preset", json!("Poster"))] {
            let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": field, "value": value}));
            assert_eq!(r["ok"], true, "ui.dialog.set {field} {value} is refused: {r}");
            if field == "tab" {
                assert_eq!(fields(&app)["tab"], json!("recent"));
            }
        }
        let f = fields(&app);
        assert_eq!(
            (&f["preset"], &f["basedOn"], &f["width"], &f["height"]),
            (&json!("Poster"), &json!("Poster"), &json!(300.0), &json!(500.0)),
            "{f}"
        );
        drop(laid_out(&mut app));
        crate::dialogs::tests_print::press(&mut app, "Save Document Preset");
        crate::dialogs::tests_print::press_control(&mut app, json!({"name": "Preset Name", "role": "TextInput"}));
        let listed = crate::control::inspect(&app, &ctx(&app))["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("listed");
        for field in ["presetName", "__saving"] {
            assert!(listed["fields"].get(field).is_none(), "{field} is listed: {listed}");
            let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": field, "value": "Print"}));
            assert_eq!(r["ok"], false, "New Document takes {field}: {r}");
            assert_eq!(r["error"], format!("unknown field `{field}`"), "{r}");
        }
        let before = app.session.prefs.new_doc_presets.len();
        crate::dialogs::tests_print::call(&mut app, "ui.key", json!({"key": "A", "cmd": true}));
        crate::dialogs::tests_print::call(&mut app, "ui.text", json!({"text": "Saved Poster"}));
        crate::dialogs::tests_print::call(&mut app, "ui.key", json!({"key": "Enter"}));
        assert_eq!(app.session.prefs.new_doc_presets.len(), before + 1);
        let names: Vec<&str> = app.session.prefs.new_doc_presets.iter().map(|p| p.name.as_str()).collect();
        let saved =
            app.session.prefs.new_doc_presets.iter().find(|p| p.name == "Saved Poster").unwrap_or_else(|| panic!("saved as one of {names:?}"));
        assert_eq!((saved.width, saved.height), (300.0, 500.0));
        assert!(app.dialogs().unwrap().with(|h| h.is_open::<Hosted>()), "New Document stays open after saving a preset");
    }

    /// The four Bleed fields stay inside the narrow dialog, with a stack gap before the second row's captions.
    #[test]
    fn bleed_fields_stay_inside_the_dialog() {
        let mut app = app();
        open(&mut app);
        let out = laid_out(&mut app);
        let nodes = out.platform_output.accesskit_update.as_ref().map_or(&[][..], |update| update.nodes.as_slice());
        let bounds = |label: Option<&str>, role: egui::accesskit::Role| {
            let found = nodes.iter().find(|(_, n)| n.role() == role && label.is_none_or(|l| n.label() == Some(l)));
            let (_, n) = found.unwrap_or_else(|| panic!("no {role:?} {label:?}"));
            n.bounds().expect("bounds")
        };
        let dialog = bounds(None, egui::accesskit::Role::Dialog);
        let [top, bottom, left, right] = ["Top", "Bottom", "Left", "Right"].map(|side| bounds(Some(side), egui::accesskit::Role::SpinButton));
        for field in [top, bottom, left, right] {
            assert!(dialog.x0 <= field.x0 && field.x1 <= dialog.x1, "Bleed field {field:?} stays inside the dialog {dialog:?}");
        }
        let first_row_end = top.y1.max(bottom.y1);
        let stack = f64::from(craft::theme::sizes::builtin(craft::theme::Size::Comfortable).base.space.gap.stack);
        for (side, field) in [("Left", left), ("Right", right)] {
            let caption = crate::tests_labels::text_shapes(&out)
                .into_iter()
                .filter(|(text, _)| text.galley.text() == side)
                .map(|(text, transform)| f64::from((transform * text.galley.rect.translate(text.pos.to_vec2())).top()))
                .find(|y| *y >= first_row_end && *y < field.y0)
                .unwrap_or_else(|| panic!("no {side} caption above {field:?} in the second Bleed row"));
            let gap = caption - first_row_end;
            assert!(gap + 0.5 >= stack, "{side} caption stands {gap} points below the first Bleed row");
        }
    }

    /// The title and tabs stand apart, and Preset Details uses the comfortable stack gap even in the compact layout.
    /// Height sits that far below Width, and Bleed that far below Height.
    #[test]
    fn preset_details_rows_stand_a_stack_gap_apart() {
        let stack = craft::theme::sizes::builtin(craft::theme::Size::Comfortable).base.space.gap.stack;
        let mut app = app();
        open(&mut app);
        let out = laid_out(&mut app);
        let captions: Vec<(String, egui::Rect)> = crate::tests_labels::text_shapes(&out)
            .into_iter()
            .map(|(t, transform)| (t.galley.text().to_string(), transform * t.visual_bounding_rect()))
            .collect();
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        let field = |label: &str| {
            let (_, n) = nodes
                .iter()
                .find(|(_, n)| n.label() == Some(label) && n.role() == egui::accesskit::Role::SpinButton)
                .unwrap_or_else(|| panic!("no field {label}"));
            n.bounds().expect("bounds")
        };
        let (width, height, top) = (field("Width"), field("Height"), field("Top"));
        let caption_below = |text: &str, y: f64| {
            captions.iter().filter(|(t, r)| t == text && f64::from(r.top()) >= y - 1.0).map(|(_, r)| f64::from(r.top())).fold(f64::INFINITY, f64::min)
        };
        let (_, title) = captions.iter().find(|(name, _)| name == "New Document").expect("the dialog title");
        let title_bottom = f64::from(title.bottom());
        let recent = caption_below("Recent", title_bottom);
        let gap = recent - title_bottom;
        assert!(recent.is_finite() && gap + 0.5 >= f64::from(stack), "Recent sits {gap} points below the title, at least the stack gap {stack}");
        let height_caption = caption_below("Height", width.y1);
        assert!(height_caption.is_finite(), "no Height caption stands below the Width field {width:?}");
        let gap = height_caption - width.y1;
        assert!(gap + 0.5 >= f64::from(stack), "the Height caption stands {gap} below Width, at least the stack gap {stack}");
        let bleed_caption = caption_below("Bleed", height.y1);
        assert!(bleed_caption < top.y0, "Bleed's caption {bleed_caption} stands above its Top field {top:?}");
        let gap = bleed_caption - height.y1;
        assert!(gap + 0.5 >= f64::from(stack), "the Bleed caption stands {gap} below Height, at least the stack gap {stack}");
    }

    /// More Settings and Manage Profiles stand side by side, each as wide as its words, not across the whole column.
    #[test]
    fn more_settings_and_manage_profiles_stand_in_a_row() {
        let mut app = app();
        open(&mut app);
        let out = laid_out(&mut app);
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        let bounds = |label: &str, role: egui::accesskit::Role| {
            let (_, n) = nodes.iter().find(|(_, n)| n.label() == Some(label) && n.role() == role).unwrap_or_else(|| panic!("no {role:?} {label}"));
            n.bounds().expect("bounds")
        };
        let more = bounds("More Settings", egui::accesskit::Role::Button);
        let manage = bounds("Manage Profiles", egui::accesskit::Role::Button);
        assert!(more.x1 <= manage.x0 && (more.y0 - manage.y0).abs() < 1.0, "Manage Profiles {manage:?} follows More Settings {more:?} on its line");
    }

    /// More Settings edits only the artboard layout, spacing and columns, and creates nothing.
    #[test]
    fn more_settings_is_a_popup_holding_only_the_artboard_layout() {
        let mut app = app();
        open(&mut app);
        set(&app, "artboards", json!(3)).unwrap();
        set(&app, "artboardLayout", json!({"layout": "column", "columns": 2, "spacing": 25, "rightToLeft": true})).unwrap();
        let layout = fields(&app)["artboardLayout"].clone();
        assert_eq!((&layout["layout"], &layout["spacing"], &layout["rightToLeft"]), (&json!("column"), &json!(25.0), &json!(true)));
        let ctx = ctx(&app);
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.documents().is_empty(), "no document was made");
    }

    /// A new column count replaces a preset's rows; the count already shown changes nothing.
    #[test]
    fn a_new_column_count_replaces_a_presets_rows() {
        let rows = DocSettings { artboards: 9, layout: ArtboardLayout::GridByColumn, columns: 2, rows: 4, ..DocSettings::default() };
        let mut s = rows.clone();
        set_columns(&mut s, 3);
        assert_eq!(s, rows, "3 is what the rows show");
        set_columns(&mut s, 2);
        assert_eq!((s.layout, s.columns, s.rows), (ArtboardLayout::GridByColumn, 2, 0));
        assert_eq!(s.grid_columns(), 2);
    }

    /// A stored column count of 0 shows the one row of all the artboards that `file.new` lays out, so
    /// entering 1 is stored and the same count as the row changes nothing.
    #[test]
    fn a_column_count_without_rows_is_stored() {
        let mut s = DocSettings { artboards: 4, layout: ArtboardLayout::GridByRow, columns: 0, rows: 0, ..DocSettings::default() };
        assert_eq!(shown_columns(&s), u32::try_from(s.grid_columns()).unwrap_or(0));
        set_columns(&mut s, 4);
        assert_eq!((s.columns, s.rows), (0, 0), "4 is what the row shows");
        set_columns(&mut s, 1);
        assert_eq!((s.columns, s.rows), (1, 0));
        assert_eq!(s.grid_columns(), 1);
        let column = DocSettings { artboards: 4, layout: ArtboardLayout::Column, columns: 0, rows: 0, ..DocSettings::default() };
        assert_eq!(shown_columns(&column), 1, "the Column layout is one column");
    }

    /// The preset keeps the artboard layout, spacing and columns More Settings set (#4893); an empty
    /// name is refused.
    #[test]
    fn save_preset_saves_what_more_settings_set() {
        let mut app = app();
        open(&mut app);
        set(&app, "artboards", json!(4)).unwrap();
        set(&app, "artboardLayout", json!({"layout": "column", "spacing": 30, "rightToLeft": true})).unwrap();
        let doc: VcNewDocument = serde_json::from_value(fields(&app)).unwrap();
        assert!(save_preset(&mut app, "   ", &doc).is_err(), "an empty name is refused");
        save_preset(&mut app, "Strip", &doc).unwrap();
        let saved = app.session.prefs.new_doc_presets.iter().find(|p| p.name == "Strip").expect("saved");
        assert_eq!(saved.artboards, 4);
        assert!(saved.right_to_left);
        assert_eq!((saved.layout, saved.spacing), (ArtboardLayout::Column, 30.0));
    }

    /// A grid by column with a preset's rows.
    fn by_rows(artboards: u32, rows: u32) -> DocSettings {
        DocSettings { artboards, layout: ArtboardLayout::GridByColumn, columns: 2, rows, ..DocSettings::default() }
    }

    /// Columns shows what a preset's rows give the current number of artboards, and the stored
    /// count without rows.
    #[test]
    fn columns_follow_a_presets_rows_as_artboards_change() {
        for (artboards, shown) in [(5, 2), (9, 3), (2, 1)] {
            assert_eq!(shown_columns(&by_rows(artboards, 4)), shown, "{artboards} artboards");
        }
        assert_eq!(shown_columns(&by_rows(9, 0)), 2);
    }

    /// Another layout replaces a preset's rows and keeps the columns they showed, so Create lays out
    /// what the dialog showed; the layout already selected keeps the rows.
    #[test]
    fn a_new_layout_keeps_the_columns_a_presets_rows_showed() {
        for to in [ArtboardLayout::GridByRow, ArtboardLayout::Row, ArtboardLayout::Column] {
            let mut s = by_rows(9, 4);
            choose_layout(&mut s, to);
            assert_eq!((s.layout, s.columns, s.rows), (to, 3, 0), "{to:?}");
        }
        let mut s = by_rows(9, 4);
        choose_layout(&mut s, ArtboardLayout::GridByColumn);
        assert_eq!(s, by_rows(9, 4));
        let mut s = by_rows(9, 0);
        choose_layout(&mut s, ArtboardLayout::GridByRow);
        assert_eq!((s.columns, s.rows), (2, 0));
    }

    /// A preset's rows reach the dialog's fields and Create puts that many artboards in each column.
    #[test]
    fn a_presets_rows_reach_the_document_create_makes() {
        let mut app = app();
        open(&mut app);
        set(&app, "artboards", json!(5)).unwrap();
        assert!(set(&app, "artboardLayout", json!({"layout": "gridByColumn", "rows": 3.6, "spacing": 10})).is_err(), "a fraction is refused");
        set(&app, "artboardLayout", json!({"layout": "gridByColumn", "rows": 4, "spacing": 10})).unwrap();
        assert_eq!(fields(&app)["artboardLayout"]["rows"], json!(4));
        create(&mut app);
        let st = app.session.active().unwrap();
        assert_eq!(st.doc.artboards.len(), 5);
        let first: Vec<_> = st.doc.artboards.iter().filter(|a| a.rect.x0 == 0.0).map(|a| a.rect.y0).collect();
        assert_eq!(first.len(), 4, "four artboards in the first column: {first:?}");
    }

    /// Align New Objects to Pixel Grid reaches a saved preset and the document Create makes.
    #[test]
    fn align_new_objects_checkbox_follows_the_preset_and_reaches_the_document() {
        const KEY: &str = "alignNewObjectsToPixelGrid";
        let mut app = app();
        open(&mut app);
        assert_eq!(fields(&app)[KEY], json!(false));
        set(&app, KEY, json!(true)).unwrap();
        let doc: VcNewDocument = serde_json::from_value(fields(&app)).unwrap();
        save_preset(&mut app, "Pixel Letter", &doc).unwrap();
        assert!(app.session.prefs.new_doc_presets.iter().find(|p| p.name == "Pixel Letter").expect("saved").align_new_objects_to_pixel_grid);
        create(&mut app);
        assert!(app.session.active().unwrap().doc.setup.align_new_objects_to_pixel_grid);
    }

    /// A pixel card's Align New Objects to Pixel Grid turns off when its units change to inches, and stays off when the
    /// card is picked again in those units; the document Create makes takes it (#11134). A built-in pixel card shown in
    /// inches does not align new objects either; shown in pixels, it does.
    #[test]
    fn a_pixel_card_in_chosen_units_does_not_align_new_objects() {
        const KEY: &str = "alignNewObjectsToPixelGrid";
        let mut app = app();
        app.run(
            "file.newPresets.save",
            json!({"name": "Screen", "width": 800, "height": 600, "units": "Pixels", "alignNewObjectsToPixelGrid": true}),
        )
        .unwrap();
        open(&mut app);
        set(&app, "preset", json!("Screen")).unwrap();
        assert_eq!(fields(&app)[KEY], json!(true));
        set(&app, "units", json!("Inches")).unwrap();
        assert_eq!(fields(&app)[KEY], json!(false), "changing the units from pixels");
        set(&app, "preset", json!("Screen")).unwrap();
        assert_eq!(fields(&app)[KEY], json!(false), "picking the pixel card in the chosen units");
        create(&mut app);
        let doc = &app.session.active().unwrap().doc;
        assert_eq!((doc.units, doc.setup.align_new_objects_to_pixel_grid), (Unit::Inches, false));
        // A built-in pixel card shows in the units chosen.
        let web = newdoc::find(&app.session, "Web 1920×1080").unwrap();
        let aligns = |units| {
            let values = VcNewDocument { units_chosen: true, ..VcNewDocument::of(DocSettings { units, ..DocSettings::default() }) };
            built_in_card(&web, &values, None).settings.settings.align_new_objects_to_pixel_grid
        };
        assert_eq!((aligns(Unit::Pixels), aligns(Unit::Inches)), (true, false));
    }

    /// With no units chosen in Preset Details, a built-in screen preset shows and opens in pixels with Align New Objects
    /// to Pixel Grid on, though the dialog opened in points, and a print preset is in the general units (#12724).
    /// Picking the units already shown in the Units list does not choose them. Units chosen in Preset Details still
    /// apply to every built-in card.
    #[test]
    fn built_in_screen_presets_stay_in_pixels_until_units_are_chosen() {
        const KEY: &str = "alignNewObjectsToPixelGrid";
        const WEB: &str = "Web 1920×1080";
        let mut app = app();
        general_units(&mut app, "Points");
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1440.0, 900.0));
        open(&mut panel.app());
        panel.frame();
        panel.frame();
        assert_eq!(fields(&panel.app())["units"], json!("Points"));
        // Picking the units already shown in the Units list is not a choice of units.
        panel.click("Units");
        panel.frame();
        panel.click("Points");
        panel.frame();
        // A card is named for its preset and its size line, so a click on the name in some units also checks the
        // units the card shows.
        let card = |preset: &str, units| {
            let s = DocSettings { units, ..newdoc::find(&Session::new(), preset).unwrap() };
            format!("{preset}, {}", s.size_label())
        };
        panel.click(&card("A4", Unit::Points));
        panel.frame();
        let f = fields(&panel.app());
        assert_eq!((f["basedOn"].clone(), f["units"].clone()), (json!("A4"), json!("Points")), "a print preset is in the general units");
        panel.click("Web");
        panel.frame();
        panel.click("Web 1920×1080, 1920 × 1080 px");
        panel.frame();
        let f = fields(&panel.app());
        assert_eq!((f["basedOn"].clone(), f["units"].clone(), f[KEY].clone()), (json!(WEB), json!("Pixels"), json!(true)));
        panel.click("Create");
        panel.frame();
        let made = panel.app().session.active().map(|d| (d.doc.units, d.doc.setup.align_new_objects_to_pixel_grid));
        assert_eq!(made, Some((Unit::Pixels, true)), "Create makes a pixel document aligned to the pixel grid");

        open(&mut panel.app());
        panel.frame();
        panel.click("Units");
        panel.frame();
        panel.click("Millimeters");
        panel.frame();
        panel.click("Web");
        panel.frame();
        let other_web = "Web 1440×900";
        panel.click(&card(other_web, Unit::Millimeters));
        panel.frame();
        let f = fields(&panel.app());
        assert_eq!(f["basedOn"], json!(other_web), "clicking the card changes the preset");
        assert_eq!((f["units"].clone(), f[KEY].clone()), (json!("Millimeters"), json!(false)), "chosen units apply to the card");
        panel.click("Create");
        panel.frame();
        let made = panel.app().session.active().map(|d| (d.doc.units, d.doc.setup.align_new_objects_to_pixel_grid));
        assert_eq!(made, Some((Unit::Millimeters, false)), "Create makes the document in the chosen units");
    }

    /// With Preferences › Units › General in millimeters, New Document opens on the most recent
    /// entry in millimeters even though that entry was made in points, and New Without Dialog makes
    /// the same document. An entry in pixels stays in pixels, as the screen presets do.
    #[test]
    fn the_dialog_opens_in_the_general_units_over_a_recent_entry() {
        let mut app = app();
        app.run("file.new", json!({"units": "Points"})).unwrap();
        general_units(&mut app, "Millimeters");
        assert_eq!(app.session.prefs.recent_new_docs[0].units, Unit::Points);
        open(&mut app);
        assert_eq!(fields(&app)["units"], json!("Millimeters"));
        assert_eq!(create_units(&mut app), Unit::Millimeters, "the dialog's Create");
        app.run("file.new", json!({"units": "Points"})).unwrap();
        create_without_dialog(&mut app).unwrap();
        assert_eq!(app.session.active().unwrap().doc.units, Unit::Millimeters, "New Without Dialog");
        app.run("file.new", json!({"preset": "Web 1920×1080"})).unwrap();
        open(&mut app);
        assert_eq!(fields(&app)["units"], json!("Pixels"));
        assert_eq!(create_units(&mut app), Unit::Pixels);
    }

    /// Setting the units with `ui.dialog.set` before the first frame chooses them, the units already shown included, also
    /// when the dialog opened in the general units over a Recent entry in other units: a built-in pixel card picked after
    /// keeps them.
    #[test]
    fn units_set_before_the_first_frame_are_chosen() {
        const WEB: &str = "Web 1920×1080";
        const KEY: &str = "alignNewObjectsToPixelGrid";
        for units in [Unit::Points, Unit::Millimeters] {
            let mut app = app();
            app.run("file.new", json!({"units": "Points"})).unwrap();
            general_units(&mut app, "Millimeters");
            let card = DocSettings { units, ..newdoc::find(&app.session, WEB).unwrap() };
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(1440.0, 900.0));
            open(&mut panel.app());
            let initial = fields(&panel.app());
            assert_eq!(initial["units"], "Millimeters");
            assert_eq!(initial["basedOnUnits"], "Points");
            set(&panel.app(), "units", json!(units.label())).unwrap();
            panel.frame();
            panel.frame();
            panel.click("Web");
            panel.frame();
            panel.click(&format!("{WEB}, {}", card.size_label()));
            panel.frame();
            let f = fields(&panel.app());
            assert_eq!((f["basedOn"].clone(), f["units"].clone(), f[KEY].clone()), (json!(WEB), json!(units.label()), json!(false)));
        }
    }

    /// Actual initial units, not a Recent entry's identity, govern every registered unit edit before the first draw.
    #[test]
    fn first_frame_unit_edits_use_the_actual_pixel_grid_units() {
        const KEY: &str = "alignNewObjectsToPixelGrid";
        for rendered_first in [true, false] {
            let mut app = app();
            app.run("file.new", json!({"units": "Points", "alignNewObjectsToPixelGrid": true})).unwrap();
            general_units(&mut app, "Pixels");
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(1440.0, 1000.0));
            open(&mut panel.app());
            let initial = fields(&panel.app());
            assert_eq!(initial["units"], "Pixels", "the actual initial units come from General");
            assert_eq!(initial["basedOnUnits"], "Points", "the Recent entry retains its identity units");
            assert_eq!(initial[KEY], json!(true), "the fixture starts with pixel alignment enabled");
            if rendered_first {
                panel.frame();
            }
            set(&panel.app(), "units", json!("Inches")).unwrap();
            assert_eq!(
                fields(&panel.app())[KEY],
                json!(false),
                "leaving the actual Pixels units clears pixel alignment, even before a frame (rendered_first={rendered_first})"
            );
            set(&panel.app(), KEY, json!(true)).unwrap();
            set(&panel.app(), "units", json!("Millimeters")).unwrap();
            assert_eq!(fields(&panel.app())[KEY], json!(true), "a later non-pixel transition preserves an explicit grid choice");
            set(&panel.app(), "units", json!("Pixels")).unwrap();
            set(&panel.app(), "units", json!("Inches")).unwrap();
            assert_eq!(fields(&panel.app())[KEY], json!(false), "a second departure from Pixels uses the most recent units");
            create(&mut panel.app());
            let app = panel.app();
            let doc = &app.session.active().expect("Create opens the new document").doc;
            assert_eq!((doc.units, doc.setup.align_new_objects_to_pixel_grid), (Unit::Inches, false), "Create keeps the corrected grid state");
        }
    }

    /// A Recent entry that is a saved preset in the units it was saved in opens in those units, so
    /// Create keeps the preset's name in Recent; the General unit is millimeters.
    #[test]
    fn a_recent_saved_preset_keeps_its_units_and_name() {
        let mut app = app();
        app.run("file.newPresets.save", json!({"name": "Zine", "width": "5.5 in", "height": "8.5 in", "units": "Inches"})).unwrap();
        app.run("file.new", json!({"preset": "Zine"})).unwrap();
        general_units(&mut app, "Millimeters");
        open(&mut app);
        assert_eq!((fields(&app)["basedOn"].clone(), fields(&app)["units"].clone()), (json!("Zine"), json!("Inches")));
        assert_eq!(create_units(&mut app), Unit::Inches);
        let recent = &app.session.prefs.recent_new_docs;
        assert_eq!((recent.len(), recent[0].name.as_str()), (1, "Zine"), "{recent:?}");
    }

    /// Millimeters chosen in the Units list stay chosen when a preset is picked after them, and reach
    /// the new document.
    #[test]
    fn units_chosen_in_the_menu_survive_tabs_and_presets() {
        let mut app = app();
        app.run("file.newPresets.save", json!({"name": "Zine", "width": "5.5 in", "height": "8.5 in", "units": "Inches"})).unwrap();
        open(&mut app);
        assert_eq!(fields(&app)["units"], json!("Points"));
        set(&app, "units", json!("Millimeters")).unwrap();
        set(&app, "preset", json!("Zine")).unwrap();
        let f = fields(&app);
        assert_eq!((f["units"].clone(), f["width"].clone()), (json!("Millimeters"), json!(Unit::Inches.to_pt(5.5))));
        assert_eq!(create_units(&mut app), Unit::Millimeters);
    }

    /// The units rules of picking a card: the default follows Preferences, a Recent entry keeps its
    /// own units unless in pixels, chosen units stay, a saved preset keeps its own, entries of one
    /// size in two units stay apart and the cards follow the chosen units.
    #[test]
    fn a_card_pick_keeps_the_chosen_units() {
        let mut app = app();
        general_units(&mut app, "Millimeters");
        assert_eq!(offered(&app, None).settings.units, Unit::Millimeters, "the default follows the general units");
        let entry = |units| DocSettings { units, name: "Custom".into(), ..DocSettings::default() };
        app.session.prefs.recent_new_docs = vec![entry(Unit::Points)];
        assert_eq!(first_settings(&app, "Recent").unwrap().settings.units, Unit::Millimeters, "a Recent entry takes the general units");
        app.session.prefs.recent_new_docs = vec![entry(Unit::Pixels)];
        assert_eq!(first_settings(&app, "Recent").unwrap().settings.units, Unit::Pixels, "unless it is in pixels");

        let card = |units| DocumentCard::new("Card", "line", VcNewDocument::of(entry(units)), CardSource::Recent);
        let setup = Setup::default();
        let mut doc = VcNewDocument { title: "Mine".into(), ..VcNewDocument::of(DocSettings { units: Unit::Millimeters, ..DocSettings::default() }) };
        let mut memory = Memory::default();
        doc.apply_card(&card(Unit::Inches), &setup, &mut memory);
        assert_eq!((doc.settings.units, doc.title.as_str()), (Unit::Inches, "Mine"), "a saved preset keeps its own units, the name stays");
        doc.settings.units = Unit::Millimeters;
        doc.note_set("units", &mut memory);
        doc.apply_card(&card(Unit::Inches), &setup, &mut memory);
        assert_eq!(doc.settings.units, Unit::Millimeters, "chosen units stay when a card is picked");

        let (inches, points) = (VcNewDocument::of(entry(Unit::Inches)), VcNewDocument::of(entry(Unit::Points)));
        assert!(!inches.same_document(&points), "two entries of one size in two units stay apart");
        let built_in = newdoc::find(&app.session, "A4").unwrap();
        let shown = built_in_card(&built_in, &doc, None);
        assert_eq!(shown.settings.settings.units, Unit::Millimeters, "the cards follow the chosen units");
    }

    /// Recent keeps an A4 made in pixels and one made in millimeters as two entries. Only the card the fields came
    /// from shows the units in Preset Details (the newest entry, opened in the general units unless it is in pixels);
    /// the other card keeps its own units, also after the units are set from outside the dialog.
    #[test]
    fn recent_entries_of_one_size_in_two_units_show_two_sizes() {
        let a4 = newdoc::find(&Session::new(), "A4").unwrap();
        let entry = |units| DocSettings { units, ..a4.clone() };
        let label = |units| card_line(&entry(units));
        let count = |panel: &Panel, units| panel.painted(&label(units)).len();
        let opened = |newest, older| {
            let mut app = app();
            general_units(&mut app, "Points");
            app.session.prefs.recent_new_docs = vec![entry(newest), entry(older)];
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(1280.0, 1100.0));
            open(&mut panel.app());
            panel
        };
        for (newest, older, shown) in [(Unit::Pixels, Unit::Millimeters, Unit::Pixels), (Unit::Millimeters, Unit::Pixels, Unit::Points)] {
            let mut panel = opened(newest, older);
            panel.frame();
            panel.frame();
            assert_eq!(fields(&panel.app())["units"], json!(shown.label()));
            assert_eq!(fields(&panel.app())["basedOnUnits"], json!(newest.label()));
            assert_eq!(count(&panel, shown), 1, "the newest entry shows the units of the fields: {:?}", panel.texts());
            assert_eq!(count(&panel, older), 1, "the older entry keeps its own units: {:?}", panel.texts());

            set(&panel.app(), "units", json!("Inches")).unwrap();
            panel.frame();
            assert_eq!(count(&panel, Unit::Inches), 1, "the chosen units reach the newest entry only: {:?}", panel.texts());
            assert_eq!(count(&panel, older), 1, "the older entry still keeps its own units: {:?}", panel.texts());

            // The same set before the dialog's first frame.
            let mut panel = opened(newest, older);
            set(&panel.app(), "units", json!("Inches")).unwrap();
            panel.frame();
            panel.frame();
            assert_eq!(count(&panel, Unit::Inches), 1, "a set before the first frame reaches the newest entry: {:?}", panel.texts());
            assert_eq!(count(&panel, older), 1, "and leaves the older entry in its own units: {:?}", panel.texts());
        }
        let panel = opened(Unit::Pixels, Unit::Millimeters);
        assert!(set(&panel.app(), "basedOnUnits", json!("Furlongs")).is_err(), "unknown units are refused");
    }

    #[test]
    fn recent_entries_of_one_size_distinguish_canvas_kinds() {
        let mut app = app();
        general_units(&mut app, "Points");
        let standard = DocSettings { units: Unit::Points, ..newdoc::find(&app.session, "Letter").unwrap() };
        let infinite = DocSettings { canvas: CanvasKind::Infinite, ..standard.clone() };
        app.session.prefs.recent_new_docs = vec![infinite, standard.clone()];
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1100.0));
        open(&mut panel.app());
        panel.frame();
        panel.frame();

        assert_eq!(panel.painted("Infinite · Letter").len(), 1, "the infinite card names its canvas: {:?}", panel.texts());
        assert_eq!(panel.painted("Letter").len(), 1, "the standard card shows the preset name: {:?}", panel.texts());

        set(&panel.app(), "units", json!("Inches")).unwrap();
        panel.frame();
        let points = card_line(&standard);
        let inches = card_line(&DocSettings { units: Unit::Inches, ..standard });
        assert_eq!(panel.painted(&points).len(), 1, "the standard card keeps its units: {:?}", panel.texts());
        assert_eq!(panel.painted(&inches).len(), 1, "the infinite card shows the chosen units: {:?}", panel.texts());
    }

    /// A size line longer than a Recent card shows drops decimals until it fits, so the card draws it whole instead of
    /// cutting a number in the middle; a line that fits keeps every decimal.
    #[test]
    fn recent_size_lines_fit_without_cutting_a_number() {
        let session = Session::new();
        let in_points = |name: &str| DocSettings { units: Unit::Points, ..newdoc::find(&session, name).unwrap() };
        let (iso, jis) = (in_points("B4 (ISO)"), in_points("B4 (JIS)"));
        assert_eq!(iso.size_label(), "708.661 × 1000.63 pt");
        let mm = |v: f64| Unit::Millimeters.to_pt(v);
        let metric = DocSettings { width: mm(297.3861), height: mm(420.2517), units: Unit::Millimeters, ..DocSettings::default() };

        let mut app = app();
        general_units(&mut app, "Points");
        app.session.prefs.recent_new_docs = vec![iso.clone(), jis.clone(), metric.clone()];
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        open(&mut panel.app());
        panel.frame();
        panel.frame();
        let cut = panel.cut_texts();
        for line in [card_line(&iso), card_line(&jis), card_line(&metric)] {
            assert_eq!(panel.painted(&line).len(), 1, "the card draws {line:?}");
            assert!(!cut.contains(&line), "the card draws {line:?} whole");
        }

        assert_eq!(card_line(&iso), "709 × 1001 pt");
        assert_eq!(card_line(&jis), "729 × 1032 pt");
        assert_eq!(card_line(&metric), "297 × 420 mm");
        let a3 = DocSettings { units: Unit::Inches, ..newdoc::find(&session, "A3").unwrap() };
        assert_eq!(a3.size_label(), "11.6929 × 16.5354 in");
        assert_eq!(card_line(&a3), "11.7 × 16.5 in", "as many decimals as fit");
        let small = DocSettings { width: 225.0, height: 360.0, units: Unit::Inches, ..DocSettings::default() };
        assert_eq!(card_line(&small), "3.125 × 5 in");
        assert_eq!(card_line(&small), small.size_label(), "a line that fits keeps its decimals");
        let huge = DocSettings { width: 16_383.4, height: 16_383.6, units: Unit::Points, ..DocSettings::default() };
        assert_eq!(card_line(&huge), "16383 × 16384 pt", "whole numbers when no decimals fit");
        let thin = DocSettings { width: 0.25, height: 1000.25, units: Unit::Points, ..DocSettings::default() };
        assert_eq!(card_line(&thin), "0.25 × 1000 pt", "no side reads 0");
    }

    /// A Social card's name leaves its size to the card's size line, so a long translation is not cut. Presets that
    /// only their sizes tell apart keep them in their names.
    #[test]
    fn social_cards_draw_their_names_whole_in_german() {
        use crate::i18n::LangExt as _;
        let lang = crate::i18n::Lang::from_code("de").unwrap();
        let mut app = app();
        app.session.prefs.interface_language = "de".into();
        crate::i18n::set_current(lang);
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1440.0, 900.0));
        open(&mut panel.app());
        panel.frame();
        panel.frame();
        panel.click(crate::i18n::tr(lang, "Social"));
        panel.frame();
        let cut = panel.cut_texts();
        let shown = panel.texts();
        let post = crate::i18n::tr(lang, "Social Square Post 1080×1080").strip_suffix(" 1080×1080").unwrap();
        assert_eq!(panel.painted(post).len(), 1, "the name without its size: {shown:?}");
        assert!(!cut.iter().any(|t| t == post), "the name is whole: {cut:?}");
        let size = |t: &str| t.starts_with("1080 × 1080 ");
        assert_eq!(shown.iter().filter(|(t, _)| size(t)).count(), 1, "the size is on its own line: {shown:?}");
        assert!(!cut.iter().any(|t| size(t)), "the size is whole: {cut:?}");
        panel.click(crate::i18n::tr(lang, "Mobile"));
        panel.frame();
        let phone = crate::i18n::tr(lang, "Phone 390×844");
        assert!(phone.ends_with("390×844"));
        assert_eq!(panel.painted(phone).len(), 1, "one phone of several keeps its size: {:?}", panel.texts());
    }

    /// Every language's Social names drop the size they end with, whatever digits it is written in.
    #[test]
    fn social_card_names_drop_the_size_in_every_language() {
        use crate::i18n::{Lang, LangExt as _};
        let social = newdoc::CATEGORIES.iter().find(|c| c.0 == "Social").unwrap().3;
        for lang in Lang::all() {
            crate::i18n::set_current(lang);
            for (name, ..) in social {
                let shown = card_name(name);
                assert!(!shown.is_empty() && !shown.contains('×'), "{name} in {}: {shown}", lang.code());
            }
        }
    }

    /// Edit opens a profile as a document and closes the dialog, Reset does not; the rows list every
    /// profile and say which were edited.
    #[test]
    fn manage_profiles_edits_and_resets_the_profiles() {
        let dir = std::env::temp_dir().join(format!("vc-ui-newdoc-profiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut app = app();
        assert!(!Setup::of(&app).has_profile_folder, "without a folder there is nothing to edit");
        app.session.attach_new_doc_profiles(dir.clone());
        let setup = Setup::of(&app);
        assert!(setup.has_profile_folder);
        assert_eq!(setup.profiles.len(), newdoc::profile_names().count());
        assert!(setup.profiles.iter().all(|(_, file)| *file == ProfileFile::None));
        assert!(profile_action(&mut app, "profile.edit:Print"), "Edit closes the dialog");
        assert_eq!(app.session.active().unwrap().doc.title, "Print");
        assert!(dir.join("Print.vectorcraft").is_file());
        assert!(Setup::of(&app).profiles.iter().any(|(name, file)| *name == "Print" && *file == ProfileFile::Plain));
        assert!(!profile_action(&mut app, "profile.reset:Print"), "Reset leaves the dialog open");
        assert!(!dir.join("Print.vectorcraft").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn orientation_remains_clickable_in_compact_web_windows() {
        use crate::i18n::LangExt;
        use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

        for code in ["en", "de", "fr", "el"] {
            for width in [800.0, 640.0, 540.0, 799.0, 801.0] {
                let services = crate::Services { download: Some(Box::new(|_: &str, _: &[u8]| Ok(()))), ..Default::default() };
                let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
                app.session.prefs.interface_language = code.into();
                let lang = crate::i18n::Lang::from_code(code).unwrap();
                crate::i18n::set_current(lang);
                open(&mut app);
                set(&app, "width", json!(400)).unwrap();
                set(&app, "height", json!(600)).unwrap();
                set(&app, "units", json!("pt")).unwrap();
                let context = ctx(&app);
                let size = vec2(width, 500.0);
                let screen = Rect::from_min_size(Pos2::ZERO, size);
                let mut time = 0.0;
                let mut draw = |app: &mut VectorcraftApp, events| {
                    time += 0.25;
                    let out = crate::testing::app_frame(
                        app,
                        &context,
                        RawInput { events, time: Some(time), screen_rect: Some(screen), ..Default::default() },
                    );
                    assert_eq!(context.content_rect().size(), size, "the web host keeps the requested viewport");
                    out
                };
                for _ in 0..6 {
                    draw(&mut app, vec![]);
                }
                let original = fields(&app);
                let out = draw(&mut app, vec![]);
                let nodes = out.platform_output.accesskit_update.unwrap().nodes;
                let bounds = nodes
                    .iter()
                    .find(|(_, node)| node.role() == egui::accesskit::Role::RadioButton && node.label() == Some(crate::i18n::tr(lang, "Landscape")))
                    .and_then(|(_, node)| node.bounds())
                    .expect("Landscape is shown");
                let at = pos2(((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32);
                draw(&mut app, vec![Event::PointerMoved(at)]);
                for pressed in [true, false] {
                    draw(&mut app, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
                }
                draw(&mut app, vec![]);
                let turned = fields(&app);
                assert_eq!(turned["width"], original["height"], "{code} {width}: Landscape swaps the page width");
                assert_eq!(turned["height"], original["width"], "{code} {width}: Landscape swaps the page height");
                for _ in 0..3 {
                    draw(&mut app, vec![]);
                }
                for idle in 0..3 {
                    let output = draw(&mut app, vec![]);
                    assert_eq!(output.platform_output.num_completed_passes, 1, "{code} {width}: idle frame {idle} repeats layout");
                }
            }
        }
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }

    /// The accessibility nodes of New Document opened in a window of `width` by `height`: role, name and bounds.
    fn dialog_nodes(width: f32, height: f32) -> Vec<(egui::accesskit::Role, String, egui::accesskit::Rect)> {
        let mut app = app();
        open(&mut app);
        let out = laid_out_in(&mut app, egui::vec2(width, height));
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        nodes.iter().filter_map(|(_, n)| Some((n.role(), n.label()?.to_owned(), n.bounds()?))).collect()
    }

    /// The bounds of the node named `name` in `role`.
    fn node(nodes: &[(egui::accesskit::Role, String, egui::accesskit::Rect)], name: &str, role: egui::accesskit::Role) -> egui::accesskit::Rect {
        nodes.iter().find(|(r, n, _)| *r == role && n == name).map(|(_, _, b)| *b).unwrap_or_else(|| panic!("no {role:?} {name}"))
    }

    /// The name field is named Document Name; before, screen readers read it as plain Name.
    #[test]
    fn new_document_names_its_name_field_document_name() {
        use egui::accesskit::Role;
        let nodes = dialog_nodes(1280.0, 900.0);
        let field = |name: &str| nodes.iter().any(|(role, label, _)| *role == Role::TextInput && label == name);
        assert!(field("Document Name"), "a text field named Document Name");
        assert!(!field("Name"), "no text field named plain Name");
    }

    /// Every Preset Details label stands above its field, at the field's left edge; before, Width, Height,
    /// Orientation, Artboards, the Bleed sides and Background Contents sat right-aligned beside their fields.
    #[test]
    fn new_document_labels_sit_above_their_fields() {
        use egui::accesskit::Role;
        let nodes = dialog_nodes(1280.0, 900.0);
        for (name, role) in [
            ("Width", Role::SpinButton),
            ("Height", Role::SpinButton),
            ("Orientation", Role::RadioGroup),
            ("Artboards", Role::SpinButton),
            ("Top", Role::SpinButton),
            ("Bottom", Role::SpinButton),
            ("Left", Role::SpinButton),
            ("Right", Role::SpinButton),
            ("Background Contents", Role::ComboBox),
        ] {
            let (label, field) = (node(&nodes, name, Role::Label), node(&nodes, name, role));
            assert!(label.y1 <= field.y0 + 0.5, "the {name} label {label:?} stands above its field {field:?}");
            assert!((label.x0 - field.x0).abs() <= 1.0, "the {name} label {label:?} starts at its field's left edge {field:?}");
        }
        // The details column the dialog opens with is narrow: Top and Bottom share a row above Left and Right, and the
        // link button follows Right.
        let sides = ["Top", "Bottom", "Left", "Right"].map(|side| node(&nodes, side, Role::SpinButton));
        for pair in [[sides[0], sides[1]], [sides[2], sides[3]]] {
            assert!(pair[0].y0 == pair[1].y0 && pair[0].x1 <= pair[1].x0, "two sides to a row, in order: {sides:?}");
        }
        assert!(sides[1].y1 <= sides[2].y0, "Left and Right stand under Top and Bottom: {sides:?}");
        let link = node(&nodes, "Make all settings the same", Role::Button);
        assert!(sides[3].x1 <= link.x0 && link.y0 < sides[3].y1 && sides[3].y0 < link.y1, "the link button {link:?} follows Right {sides:?}");
    }

    /// A chip as tall as the Background Contents list follows it in its row: No Color while the list says Transparent,
    /// white once it says White. Before, the list stood alone.
    #[test]
    fn new_document_background_contents_shows_its_chip() {
        use egui::accesskit::{Action, Role};
        let chip_name = "Background Contents swatch";
        let mut app = app();
        open(&mut app);
        let look = |app: &mut VectorcraftApp| {
            let out = laid_out_in(app, egui::vec2(1280.0, 900.0));
            let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
            let find = |name: &str, role: Role| {
                nodes
                    .iter()
                    .find(|(_, n)| n.role() == role && n.label() == Some(name))
                    .map(|(_, n)| (n.bounds().expect("laid out"), n.value().map(str::to_owned)))
                    .unwrap_or_else(|| panic!("no {role:?} {name}"))
            };
            let (list, _) = find("Background Contents", Role::ComboBox);
            let (chip, value) = find(chip_name, Role::ColorWell);
            let node = nodes.iter().find(|(_, n)| n.role() == Role::ColorWell && n.label() == Some(chip_name)).map(|(_, n)| n).expect("the chip");
            assert!(!node.supports_action(Action::Click), "the chip opens nothing, so it offers no click");
            assert!(!node.supports_action(Action::Focus), "the chip is not a Tab stop");
            assert!(!node.is_disabled(), "the chip is not disabled, so it draws in full color");
            assert!(node.is_read_only(), "the chip shows the choice; the list changes it");
            let dialog = nodes.iter().find(|(_, n)| n.role() == Role::Dialog).and_then(|(_, n)| n.bounds()).expect("the dialog");
            assert!(list.x1 <= chip.x0, "the chip {chip:?} follows the list {list:?}");
            assert!(chip.y0 < list.y1 && list.y0 < chip.y1, "the chip {chip:?} shares the list's row {list:?}");
            let (high, list_high) = (chip.y1 - chip.y0, list.y1 - list.y0);
            assert!((high - list_high).abs() <= 1.0, "the chip {chip:?} is as tall as the list {list:?}");
            assert!(chip.x1 <= dialog.x1, "the chip {chip:?} ends inside the dialog {dialog:?}");
            value.expect("the chip names its paint")
        };
        let transparent = look(&mut app);
        set(&app, "backgroundContents", json!("white")).unwrap();
        let white = look(&mut app);
        assert_eq!(transparent, "No Color", "Transparent shows No Color");
        assert_ne!(white, transparent, "White shows a color, not No Color");
    }

    /// Turning the Bleed link on sets every side to Top's bleed; unlinking keeps the four values.
    #[test]
    fn new_document_bleed_link_turned_on_sets_every_side_to_top() {
        let mut panel = actual_preset_dialog();
        set(&panel.app(), "bleed", json!([1, 2, 3, 4])).unwrap();
        panel.frame();
        panel.click("Make all settings the same");
        panel.frame();
        assert_eq!(fields(&panel.app())["bleed"], json!([1.0, 2.0, 3.0, 4.0]), "unlinking keeps the values");
        panel.click("Make all settings the same");
        panel.frame();
        assert_eq!(fields(&panel.app())["bleed"], json!([1.0, 1.0, 1.0, 1.0]), "linking sets every side to Top");
    }

    /// At the size the dialog opens at the preset cards stand three to a row, with the details column beside them.
    #[test]
    fn new_document_presets_show_three_columns_at_the_default_size() {
        use egui::accesskit::Role;
        let nodes = dialog_nodes(1280.0, 900.0);
        let list = node(&nodes, "Blank Document Presets", Role::ListBox);
        let inside = |b: &egui::accesskit::Rect| list.x0 <= b.x0 && b.x1 <= list.x1 && list.y0 <= b.y0 && b.y1 <= list.y1;
        let cards: Vec<_> = nodes.iter().filter(|(r, _, b)| *r == Role::ListItem && inside(b)).map(|(_, _, b)| *b).collect();
        let first = cards.iter().map(|b| b.y0).fold(f64::INFINITY, f64::min);
        let row = cards.iter().filter(|b| (b.y0 - first).abs() < 0.5).count();
        assert_eq!(row, 3, "three cards to the first row: {cards:?}");
        let details = node(&nodes, "Width", Role::SpinButton);
        assert!(cards.iter().all(|b| b.x1 < details.x0), "the cards stay left of the details column");
    }

    /// In a 900 by 700 window every Preset Details control ends inside the dialog; before, the Bleed row's Left and
    /// Right fields ran past its right edge.
    #[test]
    fn new_document_details_are_not_clipped_at_the_right_edge() {
        use egui::accesskit::Role;
        for (width, height) in [(900.0, 700.0), (1280.0, 900.0)] {
            let nodes = dialog_nodes(width, height);
            let dialog = nodes.iter().find(|(r, _, _)| *r == Role::Dialog).map(|(_, _, b)| *b).expect("the dialog");
            for (name, role) in [
                ("Width", Role::SpinButton),
                ("Units", Role::ComboBox),
                ("Height", Role::SpinButton),
                ("Landscape", Role::RadioButton),
                ("Artboards", Role::SpinButton),
                ("Top", Role::SpinButton),
                ("Bottom", Role::SpinButton),
                ("Left", Role::SpinButton),
                ("Right", Role::SpinButton),
                ("Make all settings the same", Role::Button),
                ("Background Contents", Role::ComboBox),
                ("More Settings", Role::Button),
                ("Manage Profiles", Role::Button),
            ] {
                let field = node(&nodes, name, role);
                assert!(field.x1 <= dialog.x1 - 8.0, "{width}x{height}: {name} {field:?} ends inside the dialog {dialog:?}");
            }
            let (portrait, landscape) = (node(&nodes, "Portrait", Role::RadioButton), node(&nodes, "Landscape", Role::RadioButton));
            assert!(portrait.y0 == landscape.y0 && portrait.x1 <= landscape.x0, "{width}x{height}: Portrait and Landscape side by side");
        }
    }

    /// In small windows Height and Artboards share a row, Orientation's two buttons stand side by side, and the Bleed
    /// fields stand in one row, or in two rows of two when the column is narrow, with the link button after Right;
    /// before, at 800 by 600 Orientation's buttons stood one above the other between Height and Artboards.
    #[test]
    fn new_document_details_stay_in_rows_in_small_windows() {
        use egui::accesskit::Role;
        for (width, height) in [(800.0, 600.0), (640.0, 500.0), (900.0, 700.0)] {
            let nodes = dialog_nodes(width, height);
            let at = format!("{width}x{height}");
            let dialog = nodes.iter().find(|(r, _, _)| *r == Role::Dialog).map(|(_, _, b)| *b).expect("the dialog");
            let (portrait, landscape) = (node(&nodes, "Portrait", Role::RadioButton), node(&nodes, "Landscape", Role::RadioButton));
            assert!(portrait.y0 == landscape.y0 && portrait.x1 <= landscape.x0, "{at}: Portrait {portrait:?} beside Landscape {landscape:?}");
            let (h, a) = (node(&nodes, "Height", Role::SpinButton), node(&nodes, "Artboards", Role::SpinButton));
            assert!(h.y0 == a.y0 && h.x1 <= a.x0, "{at}: Height {h:?} and Artboards {a:?} share a row");
            assert!(a.y1 <= portrait.y0 || landscape.x1 <= a.x0, "{at}: Orientation {landscape:?} stays clear of Artboards {a:?}");
            let [top, bottom, left, right] = ["Top", "Bottom", "Left", "Right"].map(|side| node(&nodes, side, Role::SpinButton));
            // A column wide enough holds the four fields in one row; a narrower one, in two rows of two.
            let one_row = [bottom, left, right].iter().all(|f| f.y0 == top.y0) && top.x1 <= bottom.x0 && bottom.x1 <= left.x0 && left.x1 <= right.x0;
            let two_rows = top.y0 == bottom.y0 && left.y0 == right.y0 && top.y1 <= left.y0 && top.x0 == left.x0 && bottom.x0 == right.x0;
            let two_rows = two_rows && top.x1 <= bottom.x0 && left.x1 <= right.x0;
            assert!(one_row || two_rows, "{at}: the Bleed fields stand in one row or two: {top:?} {bottom:?} {left:?} {right:?}");
            let link = node(&nodes, "Make all settings the same", Role::Button);
            assert!(right.x1 <= link.x0 && link.x1 <= dialog.x1, "{at}: the link button {link:?} follows Right {right:?} inside {dialog:?}");
        }
    }
}
