//! Type › Composite Fonts… (with Show East Asian Options): the active document's composite fonts,
//! the one picked in Composite Font shown as a table with a row for each class of character (Kanji,
//! Kana, Punctuation, Symbols, Roman, Numerals), then a row for each custom character set, with its
//! font, style, size, baseline and scales. The Composite Font row's New adds a font based on the one
//! picked, Delete takes it out, Rename renames it, Load… adds the fonts of a file, Replace… takes the
//! fonts of a file in place of those in the dialog and Save… writes the one picked to a file. Custom
//! shows the custom character sets of the font picked: the Character Set row's New adds a set based
//! on the one picked, Delete takes it out, and Add puts the characters typed (Direct Entry) or the
//! character of a Unicode code into it; Delete takes the character picked out. In the open list of
//! either row, the menu of a font or set renames or deletes it. Show Sample draws a
//! sample of the font picked with lines that mark its metrics ([`sample`]). Nothing changes in the
//! document until OK, which runs `type.compositeFonts.set` with every font as one undo step; Cancel
//! leaves them as they were. OK is refused once the document's composite fonts changed while the
//! dialog was open.
//!
//! Fields: `fonts` (the composite fonts as `type.compositeFonts.set` takes them), `selected` (the
//! index of the one picked), `name` (its name as typed) and `units` (`percent` or `q`, the display mode); `custom` (whether the custom character
//! sets show), `set` (the index of the set picked), `setName` (its name as typed), `entryMode`
//! (`direct` or `unicode`), `entry` (the characters or code typed) and `char` (the index of the
//! character picked in the set); `sample` (whether the sample shows), `zoom` (its magnification in
//! percent) and `lineIcfBox`, `lineEmBox`, `lineBaseline`, `lineCapHeight`, `lineAscentDescent`,
//! `lineAscender` and `lineXHeight` (whether each of its lines shows).
//!
//! Behavior reference (public documentation):
//! <https://help.adobe.com/archive/en_US/illustrator/cs3/illustrator_cs3_help.pdf#page=347>,
//! custom character sets:
//! <https://web.archive.org/web/20220911143322/https://helpx.adobe.com/pdf/cs6/illustrator_reference.pdf#page=348>.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use craft::behavior::{ColumnKey, ColumnWidth, Selection, SelectionChange, keyed};
use craft::font_manager::picker::{FontFilters, FontPickerSettings, FontPickerStore};
use craft::host::{PickRequest, Picked};
use craft::theme::variant::Tone;
use craft::ui::buttons::{Button, ToggleButton};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{
    Bind, CollectionEvent, ColumnSpec, Entry, Politeness, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Sizing, clicked,
};
use craft::ui::dialog::{Dialog, DialogId, DialogResult, DialogStack, FieldRefusal, HeldAnswer, HeldOk, HoldsOk, StackDialog, dialog_id};
use craft::ui::form::Field;
use craft::ui::layout_components::Row;
use craft::ui::list::{ListRow, ThumbSize};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::patterns::presets::{
    NameCheck, NamedPresetEvent, NamedPresetRow, PickerField, PresetError, PresetEvent, PresetExport, PresetFileEvent, PresetFileFailure,
    PresetFileRequest, PresetFiles, PresetPicker, PresetRow, PresetSource, PresetState, PresetWords,
};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::{Env, Label, UnitKind};
use craft::ui::runtime::overlay::CloseReason;
use craft::ui::runtime::words::CommonWords;
use craft::ui::sections::{DialogRole, FooterButton};
use craft::ui::table::Table;
use craft::ui::text::{NumberField, TextField};
use craft::ui::tile_grid::{Tile, TileGrid};
use egui::{Context, Ui};
use serde_json::{Map, Value, json};
use vectorcraft_doc::text::{COMPOSITE_BASELINE, COMPOSITE_SCALE, COMPOSITE_SIZE, CUSTOM_CHARS_MAX, CUSTOM_SETS_MAX};
use vectorcraft_doc::{CharClass, CompositeFont, CompositePart, CustomCharSet};
use vectorcraft_engine::EngineError;
use vectorcraft_engine::cmd::compositefonts::{EXTS, MAX_FILE_BYTES, check_not_installed, file_bytes};
use vectorcraft_text::FontDb;

use crate::VectorcraftApp;
use crate::file_asks::{Owner, ask_while, open_params, save};
use crate::font_library::LibraryFonts;
use crate::font_menu::{PickerHold, family_picker_with_store, family_sets};
use crate::preset_keys::PresetKeys;

mod sample {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::composite_fonts::sample::testing::*;
    pub use vectorcraft_ui_dialogs::composite_fonts::sample::*;

    #[cfg(test)]
    mod zoom_tests;
}

/// The dialog kind of Composite Fonts: the host's key of the dialog.
pub const KIND: &str = "compositeFonts";

/// The command OK runs, and the menu item's.
pub const COMMAND: &str = "type.compositeFonts.set";

/// Why OK is refused after the document's composite fonts changed while the dialog was open.
const FONTS_CHANGED: &str = tl_later!("The document's composite fonts changed. Reopen this dialog to continue.");

/// The command that reads the fonts of a file without adding them to the document.
const IMPORT: &str = "type.compositeFonts.import";

/// The purpose of the file picks, which keeps their last folder.
const PURPOSE: &str = "compositeFonts";
/// The rows of a custom set's characters shown before they scroll.
const CHAR_ROWS: u16 = 5;

/// The table's columns: the class (or the custom set's name) is the row's label.
const CLASS: ColumnKey = ColumnKey::new("class");
const FONT: ColumnKey = ColumnKey::new("font");
const STYLE: ColumnKey = ColumnKey::new("style");
const SIZE: ColumnKey = ColumnKey::new("size");
const BASELINE: ColumnKey = ColumnKey::new("baseline");
const H_SCALE: ColumnKey = ColumnKey::new("hScale");
const V_SCALE: ColumnKey = ColumnKey::new("vScale");
const CENTER: ColumnKey = ColumnKey::new("center");

/// How the Character row reads what is typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EntryMode {
    /// The characters typed.
    Direct,
    /// Hexadecimal codes, with or without `U+`, separated by spaces or commas.
    Unicode,
}

impl EntryMode {
    /// The mode's value in `entryMode`.
    fn name(self) -> &'static str {
        match self {
            EntryMode::Direct => "direct",
            EntryMode::Unicode => "unicode",
        }
    }
}

/// The dialog's display unit; the composite part stores percentages in either mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum CompositeUnits {
    #[default]
    Percent,
    Q,
}

impl CompositeUnits {
    fn key(self) -> &'static str {
        match self {
            Self::Percent => "percent",
            Self::Q => "q",
        }
    }

    fn kind(self) -> UnitKind {
        match self {
            Self::Percent => UnitKind::Percent,
            Self::Q => UnitKind::Q,
        }
    }

    fn decimals(self) -> usize {
        match self {
            Self::Percent => 2,
            Self::Q => 3,
        }
    }

    /// The Q display uses a fixed reference of 13 Q per 100 percent for all four attributes.
    fn display(self, percent: f64) -> f64 {
        match self {
            Self::Percent => percent,
            Self::Q => percent / 100.0 * 13.0,
        }
    }

    fn percent(self, value: f64) -> f64 {
        match self {
            Self::Percent => value,
            Self::Q => value / 13.0 * 100.0,
        }
    }
}

/// What a button of the custom character sets asks for.
enum SetAction {
    /// A new set named so, based on the set picked.
    New(String),
    /// Add the characters typed, or the character of the code typed, to the set picked.
    AddChars,
    /// Take the character picked out of the set picked.
    DeleteChar,
}

/// A change made in a part's row of the table.
enum PartEdit {
    /// A family picked in the Font column, with the style the picker gave.
    Font(String, Option<String>),
    Style(String),
    Size(f64),
    Baseline(f64),
    HScale(f64),
    VScale(f64),
    ScaleAtCenter(bool),
}

/// The families of one of the font picker's filters.
type Families = Arc<[String]>;

/// The preferences last read from the app, and what the dialog's pickers have changed since.
struct PickerDraft {
    hold: PickerHold,
    before_settings: FontPickerSettings,
    before_filters: FontFilters,
    /// The families picked for parts since the dialog opened, newest last. The cells list them as recent, and an
    /// accepted OK records those its fonts use in the app's recent fonts.
    picks: Vec<String>,
}

impl PickerDraft {
    fn new(mut hold: PickerHold, picks: Vec<String>) -> Self {
        for family in &picks {
            hold.settings.note_recent(family);
        }
        Self { before_settings: hold.settings.clone(), before_filters: hold.filters.clone(), hold, picks }
    }
}

/// Every returned cell shares these preferences; the close hook keeps them alive through Cancel.
#[derive(Clone)]
struct PickerStore(Arc<Mutex<PickerDraft>>);

impl PickerStore {
    fn new(hold: PickerHold) -> Self {
        Self(Arc::new(Mutex::new(PickerDraft::new(hold, Vec::new()))))
    }

    fn with<R>(&self, f: impl FnOnce(&mut PickerDraft) -> R) -> R {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The families of the Document and Recently Added filters, and the font library.
    fn sets(&self) -> (Option<Families>, Families, Arc<LibraryFonts>) {
        self.with(|d| (d.hold.document.clone(), Arc::clone(&d.hold.recently_added), Arc::clone(&d.hold.library)))
    }

    /// Store only the changes made here, then refresh the family sets and preferences for the next pass.
    fn flush(&self, app: &mut VectorcraftApp) {
        let (before, settings, before_filters, filters) =
            self.with(|d| (d.before_settings.clone(), d.hold.settings.clone(), d.before_filters.clone(), d.hold.filters.clone()));
        crate::font_menu::store_picker_settings(app, &before, settings);
        let target = &mut app.ui.font_filters;
        changed(&mut target.class, before_filters.class, filters.class);
        changed(&mut target.favorites, before_filters.favorites, filters.favorites);
        changed(&mut target.variable, before_filters.variable, filters.variable);
        changed(&mut target.similar, before_filters.similar, filters.similar);
        changed(&mut target.script, before_filters.script, filters.script);
        changed(&mut target.indic_preset, before_filters.indic_preset, filters.indic_preset);
        changed(&mut target.sets, before_filters.sets, filters.sets);
        changed(&mut target.properties.weight, before_filters.properties.weight, filters.properties.weight);
        changed(&mut target.properties.width, before_filters.properties.width, filters.properties.width);
        changed(&mut target.properties.height, before_filters.properties.height, filters.properties.height);
        changed(&mut target.properties.contrast, before_filters.properties.contrast, filters.properties.contrast);
        changed(&mut target.properties.case, before_filters.properties.case, filters.properties.case);
        changed(&mut target.properties.figures, before_filters.properties.figures, filters.properties.figures);
        let hold = crate::font_menu::hold(app);
        self.with(|d| *d = PickerDraft::new(hold, std::mem::take(&mut d.picks)));
    }

    /// Remember `family`, picked for a part, as the newest of this dialog's picks.
    fn note_pick(&self, family: &str) {
        self.with(|d| {
            d.picks.retain(|picked| picked != family);
            d.picks.push(family.to_owned());
        });
    }

    /// Record the picks that a part of the accepted `fonts` uses in the app's recent fonts.
    fn record_recents(&self, app: &mut VectorcraftApp, fonts: &[CompositeFont]) {
        let used = |family: &str| {
            fonts.iter().any(|f| CharClass::ALL.iter().map(|c| f.parts.get(*c)).chain(f.custom.iter().map(|s| &s.part)).any(|p| p.font == family))
        };
        for family in self.with(|d| d.picks.clone()).iter().filter(|family| used(family)) {
            app.note_recent_font(family);
        }
    }
}

/// Apply this control's edit without replacing another control's newer value.
fn changed<T: PartialEq>(target: &mut T, before: T, after: T) {
    if before != after {
        *target = after;
    }
}

impl FontPickerStore for PickerStore {
    fn settings(&self) -> FontPickerSettings {
        self.with(|d| d.hold.settings.clone())
    }

    fn filters(&self) -> FontFilters {
        self.with(|d| d.hold.filters.clone())
    }

    fn set_settings(&self, settings: FontPickerSettings) {
        self.with(|d| d.hold.settings = settings);
    }

    fn set_filters(&self, filters: FontFilters) {
        self.with(|d| d.hold.filters = filters);
    }
}

/// The Composite Fonts dialog on the dialog host. Its held OK runs [`COMMAND`]; [`pump`] stores picker
/// preferences and serves its file requests.
pub struct CompositeFontsDialog {
    /// The document whose fonts the draft edits.
    document: (u64, u64),
    /// The document's composite fonts when the dialog opened: their names stay allowed when an installed font has them.
    defined: Vec<CompositeFont>,
    fonts: Vec<CompositeFont>,
    /// The index of the font picked.
    selected: usize,
    /// Display units for the numeric part attributes in this dialog.
    units: CompositeUnits,
    /// The index of the custom set picked, in the font picked.
    set: usize,
    /// Whether the custom character sets show.
    custom: bool,
    entry: String,
    entry_mode: EntryMode,
    /// The index of the character picked in the set picked.
    picked_char: Option<usize>,
    /// Show Sample's fields ([`sample::defaults`]). Zoom previews menu choices and restores its opening
    /// percentage on cancellation; a later automation edit takes precedence over that older gesture.
    sample: Map<String, Value>,
    /// The view settings of the Composite Font row's picker and of the Character Set row's.
    pickers: (PresetState<u64>, PresetState<u64>),
    /// The keys of the fonts the Composite Font row lists.
    font_keys: PresetKeys,
    /// The keys of the sets the Character Set row lists for each font, by the font's key.
    set_keys: BTreeMap<u64, PresetKeys>,
    /// What the family pickers of the Font column read.
    hold: PickerStore,
    /// OK, from the click to the app's held-dialog verdict.
    held: HeldAnswer<Vec<CompositeFont>>,
    /// The file dialog a Load…, Replace… or Save… asked for, which [`pump`] takes.
    file: Option<PresetFileRequest>,
    /// Identifies the draft that opened a Load or Replace picker.
    file_owner: Arc<()>,
    /// Why the last action on the fonts or sets was refused.
    refusal: Option<String>,
    /// Why the Composite Font row's prompt refuses its name, when an installed font has it: set each pass.
    installed: Option<String>,
    /// The words of the file status line, kept from the last pass for [`pump`].
    words: Option<Arc<PresetWords>>,
}

/// Open Composite Fonts on the active document's composite fonts, the first one picked, with the
/// custom character sets and the sample hidden and nothing typed.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    // The host can reopen the key after Cancel but before its close hook is pumped.
    // Keep one preference store in this window so that replacement cannot discard its edits.
    let context = app.ui_ctx.clone().ok_or("no window to show the dialog in")?;
    let preference_key = egui::Id::unique((KIND, "pickerPreferences"));
    if let Some(store) = context.data(|data| data.get_temp::<PickerStore>(preference_key)) {
        store.flush(app);
    }
    let document = app.session.active().ok_or("no document open")?;
    app.dialogs().ok_or("no window to show the dialog in")?;
    let opened = document.doc.composite_fonts.clone();
    let dialog = CompositeFontsDialog::new((document.uid, document.reverts), opened.to_vec(), crate::font_menu::hold(app));
    let (store, cancelled) = (dialog.hold.clone(), dialog.hold.clone());
    context.data_mut(|data| data.insert_temp(preference_key, dialog.hold.clone()));
    super::host::open_held_with(
        app,
        dialog,
        move |app, (document, fonts)| {
            store.flush(app);
            match app.session.active().filter(|active| active.uid == document.0) {
                Some(active) if active.reverts != document.1 => Err(tl!("The document was reverted. Reopen this dialog to continue.").to_owned()),
                Some(active) if active.doc.composite_fonts != opened => Err(tl!(FONTS_CHANGED).to_owned()),
                Some(_) => {
                    app.run(COMMAND, json!({ "fonts": fonts }))?;
                    store.record_recents(app, fonts);
                    Ok(())
                }
                None => Err(tl!("Composite Fonts can only change the document where it was opened.").to_owned()),
            }
        },
        super::host::HeldOptions { cancel: Some(Box::new(move |app| cancelled.flush(app))), ..Default::default() },
    )
    .ok_or("no window to show the dialog in")?;
    Ok(Value::Null)
}

/// Runs `f` on the open dialog; `None` when it is not open.
fn with_dialog<R>(app: &VectorcraftApp, f: impl FnOnce(&mut CompositeFontsDialog) -> R) -> Option<R> {
    let dialogs = app.dialogs()?;
    dialogs.with(|host| host.get_mut::<CompositeFontsDialog>().map(f))
}

/// The name of a class's row.
fn class_label(c: CharClass) -> &'static str {
    match c {
        CharClass::Kanji => tl!("Kanji"),
        CharClass::Kana => tl!("Kana"),
        CharClass::Punctuation => tl!("Punctuation"),
        CharClass::Symbols => tl!("Symbols"),
        CharClass::Roman => tl!("Roman"),
        CharClass::Numerals => tl!("Numerals"),
    }
}

/// "Composite Font N", the first N no font in `fonts` and no installed font is named.
fn new_name(fonts: &[CompositeFont]) -> String {
    let db = vectorcraft_text::FontDb::global();
    (1..)
        .map(|n| format!("Composite Font {n}"))
        .find(|n| !fonts.iter().any(|f| CompositeFont::same_name(&f.name, n)) && (db.composite_font(n).is_some() || !db.has_family(n)))
        .unwrap_or_default()
}

/// "Character Set N", the first N no set in `sets` is named.
fn new_set_name(sets: &[CustomCharSet]) -> String {
    (1..).map(|n| format!("Character Set {n}")).find(|n| !sets.iter().any(|s| CompositeFont::same_name(&s.name, n))).unwrap_or_default()
}

/// Why `name` can't name a font or character set beside `names`: the document's naming rule refuses it, or
/// one of them has it in any case.
fn name_error<'a>(mut names: impl Iterator<Item = &'a str>, name: &str) -> Option<PresetError> {
    if CompositeFont::clean_name(name).is_none() {
        return Some(PresetError::InvalidName);
    }
    names.any(|taken| CompositeFont::same_name(taken, name)).then_some(PresetError::NameTaken)
}

/// Why a name was refused, in the words a preset row's name prompt uses.
pub(super) fn name_refusal(error: &PresetError, words: &PresetWords) -> String {
    match error {
        PresetError::NameTaken => words.name_taken.as_str().to_owned(),
        _ => words.name_invalid.as_str().to_owned(),
    }
}

/// Why a composite font can't be named `name` when an installed font has the name and none of `defined`, the
/// document's composite fonts, does: the reason OK's command gives.
fn installed_refusal(name: &str, defined: &[CompositeFont]) -> Option<String> {
    if CompositeFont::named(defined, name.trim()).is_some() {
        return None;
    }
    let reason = match check_not_installed(name, COMMAND).err()? {
        EngineError::BadParams { msg, .. } => msg,
        e => e.to_string(),
    };
    Some(crate::i18n::msg(&reason))
}

/// The suggested name of a file with extension `ext` for a font or set named `name`: the name without the
/// characters a path may not hold.
pub(super) fn export_name(name: &str, ext: &str) -> String {
    let safe: String = name.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c }).collect();
    format!("{safe}.{ext}")
}

/// The file entries of the Composite Font row over `fonts`: Load…, Replace… and Save…, which writes the
/// font the row names by its key in `keys`.
fn files<'a>(fonts: &'a [CompositeFont], keys: &'a PresetKeys) -> PresetFiles<'a, u64> {
    PresetFiles::new(PURPOSE, tl!("Composite fonts"), EXTS).replace(true).export(move |key: Option<&u64>| {
        let font = fonts.get(keys.position(*key?)?)?;
        let bytes = file_bytes(std::slice::from_ref(font)).ok()?;
        Some(PresetExport::new(export_name(&font.name, EXTS[0]), bytes))
    })
}

/// The part row `at` of `f` names: a class's part for the first rows, then each custom set's.
fn part_mut(f: &mut CompositeFont, at: usize) -> Option<&mut CompositePart> {
    match CharClass::ALL.get(at) {
        Some(class) => Some(f.parts.get_mut(*class)),
        None => f.custom.get_mut(at - CharClass::ALL.len()).map(|s| &mut s.part),
    }
}

impl CompositeFontsDialog {
    /// The dialog over `fonts`, the first picked.
    fn new(document: (u64, u64), fonts: Vec<CompositeFont>, hold: PickerHold) -> Self {
        let mut sample = Map::new();
        sample::defaults(&mut sample);
        CompositeFontsDialog {
            document,
            defined: fonts.clone(),
            fonts,
            selected: 0,
            units: CompositeUnits::default(),
            set: 0,
            custom: false,
            entry: String::new(),
            entry_mode: EntryMode::Direct,
            picked_char: None,
            sample,
            pickers: (PresetState::new(), PresetState::new()),
            font_keys: PresetKeys::default(),
            set_keys: BTreeMap::new(),
            hold: PickerStore::new(hold),
            held: HeldAnswer::new(),
            file: None,
            file_owner: Arc::new(()),
            refusal: None,
            installed: None,
            words: None,
        }
    }

    /// The font picked.
    fn font(&self) -> Option<&CompositeFont> {
        self.fonts.get(self.selected)
    }

    /// The index of the custom set picked, within the font picked (0 when it has none).
    fn set_index(&self) -> usize {
        self.set.min(self.font().map_or(0, |f| f.custom.len().saturating_sub(1)))
    }

    /// Pick font `i` (the last when it is past them): its first custom set is picked, and no character.
    fn select(&mut self, i: usize) {
        self.selected = i.min(self.fonts.len().saturating_sub(1));
        self.select_set(0);
    }

    /// Pick custom set `i` of the font picked, and no character.
    fn select_set(&mut self, i: usize) {
        self.set = i;
        self.picked_char = None;
    }

    /// New: a font named `name`, based on the one picked, and picks it.
    fn new_font(&mut self, name: String) {
        let mut f = self.font().cloned().unwrap_or_else(|| {
            let st = vectorcraft_doc::CharStyle::default();
            CompositeFont::new("", st.font_family, st.font_style)
        });
        f.name = name;
        self.fonts.push(f);
        self.select(self.fonts.len() - 1);
    }

    /// Delete: take the font picked out and pick the one that takes its place.
    fn delete_font(&mut self) {
        self.remove_font(self.selected);
        self.select(self.selected);
    }

    /// Take font `i` out with its key; another font of its name keeps its own.
    fn remove_font(&mut self, i: usize) {
        if i < self.fonts.len() {
            self.list_fonts();
            self.font_keys.removed_at(i);
            self.fonts.remove(i);
        }
    }

    /// Delete: take the custom set picked out and pick the one that takes its place.
    fn delete_set(&mut self) {
        self.remove_set(self.set_index());
        self.select_set(self.set_index());
    }

    /// Take custom set `i` of the font picked out with its key; another set of its name keeps its own.
    fn remove_set(&mut self, i: usize) {
        if let Some(keys) = self.list_sets() {
            keys.removed_at(i);
        }
        if let Some(f) = self.fonts.get_mut(self.selected).filter(|f| i < f.custom.len()) {
            f.custom.remove(i);
        }
    }

    /// The index of the font `key` of the Composite Font row; `None` once the font is gone.
    fn font_at(&mut self, key: u64) -> Option<usize> {
        self.list_fonts();
        self.font_keys.position(key)
    }

    /// The index of the custom set `key` of the Character Set row, in the font picked; `None` once the set is gone or
    /// when it is another font's.
    fn set_at(&mut self, key: u64) -> Option<usize> {
        self.list_sets()?.position(key)
    }

    /// Bring the keys of the fonts in line with the fonts.
    fn list_fonts(&mut self) {
        self.font_keys.list(self.fonts.iter().map(|f| f.name.as_str()));
    }

    /// The keys of the custom sets of the font picked, in line with its sets.
    fn list_sets(&mut self) -> Option<&mut PresetKeys> {
        self.list_fonts();
        let font = self.fonts.get(self.selected)?;
        let keys = self.set_keys.entry(self.font_keys.keys().nth(self.selected)?).or_default();
        keys.list(font.custom.iter().map(|s| s.name.as_str()));
        Some(keys)
    }

    /// Name font `i` `name`; its key stays.
    fn name_font(&mut self, i: usize, name: String) -> Option<()> {
        self.list_fonts();
        self.font_keys.renamed_at(i, &name);
        self.fonts.get_mut(i)?.name = name;
        Some(())
    }

    /// Name custom set `i` of the font picked `name`; its key stays.
    fn name_set(&mut self, i: usize, name: String) -> Option<()> {
        self.list_sets()?.renamed_at(i, &name);
        self.fonts.get_mut(self.selected)?.custom.get_mut(i)?.name = name;
        Some(())
    }

    /// Rename the font `key` to `text`. The name prompt can still name a font that the open list has deleted, and then
    /// the rename is refused.
    fn rename_font(&mut self, key: u64, text: String) {
        if self.font_at(key).and_then(|i| self.name_font(i, text)).is_none() {
            self.refusal = Some("no such composite font".into());
        }
    }

    /// Load… adds `read` to the fonts, a font of the same name replaced, and picks the first of them;
    /// Replace… takes `read` in place of the fonts.
    fn load(&mut self, read: Vec<CompositeFont>, replace: bool) {
        if replace {
            self.fonts = read;
            self.select(0);
            return;
        }
        let mut first = None;
        for f in read {
            let at = match self.fonts.iter_mut().enumerate().find(|(_, g)| CompositeFont::same_name(&g.name, &f.name)) {
                Some((k, g)) => {
                    *g = f;
                    k
                }
                None => {
                    self.fonts.push(f);
                    self.fonts.len() - 1
                }
            };
            first.get_or_insert(at);
        }
        if let Some(k) = first {
            self.select(k);
        }
    }

    /// Apply what the Composite Font row reported.
    fn font_event(&mut self, event: NamedPresetEvent<u64>) {
        self.refusal = None;
        match event {
            NamedPresetEvent::Apply(key) => {
                if let Some(i) = self.font_at(key) {
                    self.select(i);
                }
            }
            NamedPresetEvent::Create { name, .. } => self.new_font(name),
            NamedPresetEvent::Rename { key, text, .. } => self.rename_font(key, text),
            NamedPresetEvent::Delete(key) => match self.font_at(key) {
                Some(i) if i == self.selected => self.delete_font(),
                // Another font of the open list: the one picked stays picked.
                Some(i) => {
                    self.remove_font(i);
                    self.selected -= usize::from(i < self.selected);
                }
                None => {}
            },
            NamedPresetEvent::File(request) => self.file = Some(request),
            _ => {}
        }
    }

    /// Apply what the open list of the Composite Font row reported: Rename and Delete on one of its rows.
    fn font_list_event(&mut self, event: PresetEvent<u64>, words: &PresetWords) {
        match event {
            PresetEvent::Rename { key, text, .. } => {
                let own = self.font_at(key);
                let others = self.fonts.iter().enumerate().filter(|(i, _)| Some(*i) != own).map(|(_, f)| f.name.as_str());
                self.refusal = name_error(others, &text).map(|error| name_refusal(&error, words)).or_else(|| installed_refusal(&text, &self.defined));
                if self.refusal.is_none() {
                    self.rename_font(key, text);
                }
            }
            PresetEvent::Delete(key) => self.font_event(NamedPresetEvent::Delete(key)),
            _ => {}
        }
    }

    /// Rename the custom set `key` of the font picked to `text`. The name prompt can still name a set that the open
    /// list has deleted, or a set of the font picked before, and then the rename is refused.
    fn rename_set(&mut self, key: u64, text: String) -> Result<(), String> {
        self.set_at(key).and_then(|i| self.name_set(i, text)).ok_or_else(|| "no such character set".into())
    }

    /// Apply what the open list of the Character Set row reported: Rename and Delete on one of its rows.
    fn set_list_event(&mut self, event: PresetEvent<u64>, words: &PresetWords) {
        match event {
            PresetEvent::Rename { key, text, .. } => {
                let own = self.set_at(key);
                let sets = self.font().into_iter().flat_map(|f| &f.custom).enumerate();
                let others = sets.filter(|(i, _)| Some(*i) != own).map(|(_, s)| s.name.as_str());
                self.refusal = name_error(others, &text).map(|error| name_refusal(&error, words));
                if self.refusal.is_none() {
                    self.refusal = self.rename_set(key, text).err();
                }
            }
            PresetEvent::Delete(key) => self.set_event(NamedPresetEvent::Delete(key)),
            _ => {}
        }
    }

    /// Apply what the Character Set row reported.
    fn set_event(&mut self, event: NamedPresetEvent<u64>) {
        let done = match event {
            NamedPresetEvent::Apply(key) => {
                if let Some(i) = self.set_at(key) {
                    self.select_set(i);
                }
                Ok(())
            }
            NamedPresetEvent::Create { name, .. } => self.edit_sets(SetAction::New(name)),
            NamedPresetEvent::Rename { key, text, .. } => self.rename_set(key, text),
            NamedPresetEvent::Delete(key) => {
                let picked = self.set_index();
                match self.set_at(key) {
                    Some(i) if i == picked => self.delete_set(),
                    // Another set of the open list: the one picked stays picked.
                    Some(i) => {
                        self.remove_set(i);
                        self.set = picked - usize::from(i < picked);
                    }
                    None => {}
                }
                Ok(())
            }
            _ => Ok(()),
        };
        self.refusal = done.err();
    }

    /// Do custom set action `act` on the font picked. The set picked afterwards is the one the action
    /// leaves; nothing changes when it is refused.
    fn edit_sets(&mut self, act: SetAction) -> Result<(), String> {
        let CompositeFontsDialog { fonts, selected, set, entry, entry_mode, picked_char, .. } = self;
        let f = fonts.get_mut(*selected).ok_or("no composite font")?;
        let k = (*set).min(f.custom.len().saturating_sub(1));
        let after = match act {
            SetAction::New(name) => {
                if f.custom.len() >= CUSTOM_SETS_MAX {
                    return Err(format!("a composite font keeps at most {CUSTOM_SETS_MAX} character sets"));
                }
                // Based on the set picked: its characters, font and values.
                let mut s = f.custom.get(k).cloned().unwrap_or_else(|| CustomCharSet::new("", f.parts.kanji.clone()));
                s.name = name;
                f.custom.push(s);
                Some(f.custom.len() - 1)
            }
            SetAction::AddChars => {
                let set = f.custom.get_mut(k).ok_or("no character set")?;
                let add: Vec<char> = if *entry_mode == EntryMode::Unicode {
                    entry
                        .split(|c: char| c.is_whitespace() || c == ',')
                        .filter(|code| !code.is_empty())
                        .map(|code| CustomCharSet::char_from_code(code).ok_or_else(|| format!("`{code}` is not a code from U+0000 to U+FFFF")))
                        .collect::<Result<_, _>>()?
                } else {
                    entry.chars().collect()
                };
                if let Some(c) = add.iter().find(|&&c| !CustomCharSet::takes(c)) {
                    return Err(format!("`{}`: U+{:04X} is a control character or past U+FFFF", set.name, *c as u32));
                }
                let mut count = set.characters.chars().count();
                for c in add {
                    if set.characters.contains(c) {
                        continue;
                    }
                    if count == CUSTOM_CHARS_MAX {
                        return Err(format!("`{}`: a character set keeps at most {CUSTOM_CHARS_MAX} characters", set.name));
                    }
                    set.characters.push(c);
                    count += 1;
                }
                entry.clear();
                None
            }
            SetAction::DeleteChar => {
                let set = f.custom.get_mut(k).ok_or("no character set")?;
                if let Some(n) = *picked_char {
                    set.characters = set.characters.chars().enumerate().filter(|(j, _)| *j != n).map(|(_, c)| c).collect();
                }
                *picked_char = None;
                None
            }
        };
        if let Some(k) = after {
            *set = k;
            *picked_char = None;
        }
        Ok(())
    }

    /// Apply `edit` to the part of row `at` of the font picked.
    fn edit_part(&mut self, at: usize, edit: PartEdit) {
        let Some(part) = self.fonts.get_mut(self.selected).and_then(|f| part_mut(f, at)) else { return };
        match edit {
            PartEdit::Font(family, style) => {
                let db = FontDb::global();
                // A composite font can't be a part's font, as the command refuses.
                if db.composite_font(&family).is_some() {
                    return;
                }
                part.style = style.unwrap_or_else(|| db.styles(&family).first().cloned().unwrap_or_else(|| "Regular".into()));
                self.hold.note_pick(&family);
                part.font = family;
            }
            PartEdit::Style(style) => part.style = style,
            PartEdit::Size(v) => part.size = v,
            PartEdit::Baseline(v) => part.baseline = v,
            PartEdit::HScale(v) => part.h_scale = v,
            PartEdit::VScale(v) => part.v_scale = v,
            PartEdit::ScaleAtCenter(on) => part.scale_at_center = on,
        }
    }

    /// Files OK's answer for the shared held-dialog path, unless one waits.
    fn file_ok(&mut self) {
        if !self.held.is_waiting() {
            // The notice shows why OK was refused, not an earlier action.
            self.refusal = None;
            self.held.file(self.fonts.clone());
        }
    }

    /// The Composite Font row and its table, the Custom and Show Sample switches, the sample and the custom
    /// character sets.
    fn body(&mut self, ui: &mut Ui) {
        self.font_row(ui);
        if self.font().is_none() {
            self.notices(ui);
            return;
        }
        let units = [Entry::new(CompositeUnits::Percent, "%"), Entry::new(CompositeUnits::Q, "Q")];
        Field::new(tl!("Units")).show(ui, |ui, _| {
            Select::new(tl!("Units"), Bind::bound(&mut self.units), &units).show(ui);
        });
        self.parts_table(ui);
        let shown = sample::shown(&self.sample);
        Row::new().show(ui, |ui, _| {
            if let Some(on) = ToggleButton::new(tl!("Custom"), Bind::given(self.custom)).show(ui).value().copied() {
                self.custom = on;
            }
            if let Some(on) = Checkbox::new(Bind::given(shown)).label(tl!("Show Sample")).show(ui).value().copied() {
                self.sample.insert("sample".into(), json!(on));
            }
        });
        if shown && let Some(f) = self.fonts.get(self.selected) {
            sample::show(ui, &mut self.sample, f);
        }
        if self.custom {
            self.custom_sets(ui);
        }
        self.notices(ui);
    }

    /// Why the name in the Composite Font row's prompt is refused, then why the last action or OK was.
    fn notices(&self, ui: &mut Ui) {
        let action = self.refusal.clone().map(Label::from).or_else(|| self.held.refusal().map(|(reason, _)| reason.clone()));
        for (part, reason) in [("prompt", self.installed.clone().map(Label::from)), ("action", action)] {
            if let Some(reason) = reason {
                Notice::new(Tone::Bad, reason).id_salt(part).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui);
            }
        }
    }

    /// The Composite Font row: the fonts to pick, New, Rename, Delete and the file entries.
    fn font_row(&mut self, ui: &mut Ui) {
        let installed = RefCell::new(None);
        self.list_fonts();
        let row = {
            let fonts = &self.fonts;
            let rows: Vec<PresetRow<u64>> = self.font_keys.keys().zip(fonts).map(|(key, f)| PresetRow::item(key, f.name.clone(), 0)).collect();
            let current = self.font_keys.keys().nth(self.selected);
            let entries = files(fonts, &self.font_keys);
            let source = PresetSource::listed(&rows);
            // The prompt has no words for an installed font's name, so the dialog's notice names the font.
            let refuses = |typed: &str| {
                let error = name_error(fonts.iter().map(|f| f.name.as_str()), typed);
                let clash = if error.is_none() { installed_refusal(typed, &self.defined) } else { None };
                let error = error.or(clash.is_some().then_some(PresetError::InvalidName));
                installed.replace(clash);
                error
            };
            let picker =
                PresetPicker::new(tl!("Composite Font"), Bind::given(current), &source, Bind::bound(&mut self.pickers.0)).field(PickerField::Name);
            NamedPresetRow::new(tl!("Composite Font"), picker)
                .suggest_name(new_name(fonts))
                .check_name(NameCheck::of_host(&refuses))
                .files(&entries)
                .show(ui)
        };
        self.installed = installed.into_inner();
        for event in row.events {
            self.font_event(event);
        }
        let words = Env::of(ui).words::<PresetWords>();
        for event in row.picker {
            self.font_list_event(event, &words);
        }
    }

    /// The table of the font picked's parts: a row for each class, then for each custom character set,
    /// with its font, style, size, baseline, scales and (Kana) Scale at Center; a row has only the cells
    /// it can take.
    fn parts_table(&mut self, ui: &mut Ui) {
        let Some(font) = self.fonts.get(self.selected) else { return };
        let db = FontDb::global();
        let rows: Vec<PartRow> = CharClass::ALL
            .into_iter()
            .map(|class| (class_label(class).to_owned(), font.parts.get(class).clone(), class.scales(), class == CharClass::Kana))
            // A set's name is the user's own, shown as it is.
            .chain(font.custom.iter().map(|s| (s.name.clone(), s.part.clone(), true, false)))
            .map(|(label, part, scales, center)| {
                let styles = db.styles(&part.font).into_iter().map(|style| Entry::new(style.clone(), style)).collect();
                PartRow { label, part, scales, center, styles }
            })
            .collect();
        let columns = vec![
            ColumnSpec::new(CLASS, Label::Empty, ColumnWidth::Content),
            ColumnSpec::new(FONT, tl!("Font"), ColumnWidth::Content),
            ColumnSpec::new(STYLE, tl!("Style"), ColumnWidth::fill(1.0)),
            ColumnSpec::new(SIZE, tl!("Size"), ColumnWidth::Controls(4.0)),
            ColumnSpec::new(BASELINE, tl!("Baseline"), ColumnWidth::Controls(4.0)),
            ColumnSpec::new(H_SCALE, tl!("Horizontal Scale"), ColumnWidth::Controls(4.0)),
            ColumnSpec::new(V_SCALE, tl!("Vertical Scale"), ColumnWidth::Controls(4.0)),
            ColumnSpec::new(CENTER, Label::Empty, ColumnWidth::Content),
        ];
        let keys: Vec<usize> = (0..rows.len()).collect();
        let edits: RefCell<Vec<(usize, PartEdit)>> = RefCell::new(Vec::new());
        let store = self.hold.clone();
        let (document, recently_added, library) = store.sets();
        let size = Percent { column: SIZE, label: tl!("Size"), range: &COMPOSITE_SIZE, edit: PartEdit::Size };
        let baseline = Percent { column: BASELINE, label: tl!("Baseline"), range: &COMPOSITE_BASELINE, edit: PartEdit::Baseline };
        let h_scale = Percent { column: H_SCALE, label: tl!("Horizontal Scale"), range: &COMPOSITE_SCALE, edit: PartEdit::HScale };
        let v_scale = Percent { column: V_SCALE, label: tl!("Vertical Scale"), range: &COMPOSITE_SCALE, edit: PartEdit::VScale };
        let units = self.units;
        {
            let sets = family_sets(document.as_deref(), &recently_added, &library);
            let edits = &edits;
            Table::<usize>::new(tl!("Composite Font"), columns)
                .select(SelectMode::None)
                .min_rows(1)
                .max_rows(8)
                .sizing(Sizing::FillWidth)
                .show_items(ui, &keyed(&keys, |k: &usize| *k), &mut |key, icx| {
                    let at = *key;
                    let Some(row) = rows.get(at) else { return ListRow::new(Label::Empty) };
                    let p = &row.part;
                    let picker = family_picker_with_store(tl!("Font"), Bind::given(p.font.clone()), &store, &sets);
                    let style = Select::new(tl!("Style"), Bind::given(p.style.clone()), &row.styles);
                    let mut list = ListRow::new(row.label.clone())
                        .cells(icx.cells())
                        .cell_field(FONT, picker, move |out| {
                            if let Some(family) = out.picked {
                                edits.borrow_mut().push((at, PartEdit::Font(family, out.picked_style)));
                            }
                        })
                        .cell_field(STYLE, style, move |out| {
                            if let Some(style) = out.events.committed().cloned() {
                                edits.borrow_mut().push((at, PartEdit::Style(style)));
                            }
                        });
                    list = part_value(list, &size, p.size, units, at, edits);
                    list = part_value(list, &baseline, p.baseline, units, at, edits);
                    if row.scales {
                        list = part_value(list, &h_scale, p.h_scale, units, at, edits);
                        list = part_value(list, &v_scale, p.v_scale, units, at, edits);
                    }
                    if row.center {
                        let center = Checkbox::new(Bind::given(p.scale_at_center)).label(tl!("Scale at Center"));
                        list = list.cell_field(CENTER, center, move |out| {
                            if let Some(on) = out.value().copied() {
                                edits.borrow_mut().push((at, PartEdit::ScaleAtCenter(on)));
                            }
                        });
                    }
                    list
                });
        }
        for (at, edit) in edits.into_inner() {
            self.edit_part(at, edit);
        }
    }

    /// The custom character sets of the font picked: the Character Set row, the Character row that adds
    /// characters, and the set's characters with Delete.
    fn custom_sets(&mut self, ui: &mut Ui) {
        let picked = self.set_index();
        let keys: Vec<u64> = self.list_sets().map(|keys| keys.keys().collect()).unwrap_or_default();
        let row = {
            let sets = self.fonts.get(self.selected).map(|f| f.custom.as_slice()).unwrap_or_default();
            let rows: Vec<PresetRow<u64>> = keys.iter().zip(sets).map(|(key, s)| PresetRow::item(*key, s.name.clone(), 0)).collect();
            let current = keys.get(picked).copied();
            let source = PresetSource::listed(&rows);
            let refuses = |typed: &str| name_error(sets.iter().map(|s| s.name.as_str()), typed);
            let picker =
                PresetPicker::new(tl!("Character Set"), Bind::given(current), &source, Bind::bound(&mut self.pickers.1)).field(PickerField::Name);
            NamedPresetRow::new(tl!("Character Set"), picker).suggest_name(new_set_name(sets)).check_name(NameCheck::of_host(&refuses)).show(ui)
        };
        for event in row.events {
            self.set_event(event);
        }
        let words = Env::of(ui).words::<PresetWords>();
        for event in row.picker {
            self.set_list_event(event, &words);
        }
        let Some(set) = self.font().and_then(|f| f.custom.get(self.set_index())) else { return };
        let chars: Vec<char> = set.characters.chars().collect();
        let mut act = None;
        Row::new().show(ui, |ui, _| {
            let modes = [Entry::new(EntryMode::Direct, tl!("Direct Entry")), Entry::new(EntryMode::Unicode, tl!("Unicode"))];
            Select::new(tl!("Character"), Bind::bound(&mut self.entry_mode), &modes).show(ui);
            TextField::new(tl!("Character"), Bind::bound(&mut self.entry)).show(ui);
            if clicked(&Button::new(tl!("Add")).show(ui)) {
                act = Some(SetAction::AddChars);
            }
        });
        let keys: Vec<usize> = (0..chars.len()).collect();
        let selection = self.picked_char.map_or_else(Selection::default, Selection::single);
        let out = TileGrid::<usize>::new(tl!("Characters"))
            .select(SelectMode::Single)
            .thumb_size(ThumbSize::Small)
            .max_rows(CHAR_ROWS)
            .selection(Bind::given(selection))
            .show_items(ui, &keyed(&keys, |k: &usize| *k), &mut |key, _| {
                let c = chars.get(*key).copied().unwrap_or_default();
                Tile::new(c.to_string()).tooltip(format!("U+{:04X}", c as u32))
            });
        for event in out.response.events {
            if let CollectionEvent::Selection { change, .. } = event {
                match change {
                    SelectionChange::Set(keys) => self.picked_char = keys.last().copied(),
                    SelectionChange::Clear => self.picked_char = None,
                    _ => {}
                }
            }
        }
        let can_delete = self.picked_char.is_some_and(|n| n < chars.len());
        if clicked(&Button::new(tl!("Delete")).enabled(can_delete).show(ui)) {
            act = Some(SetAction::DeleteChar);
        }
        if let Some(act) = act {
            self.refusal = self.edit_sets(act).err();
        }
    }
}

/// A row of the parts table as it shows this pass.
struct PartRow {
    label: String,
    part: CompositePart,
    /// The row has Horizontal and Vertical Scale.
    scales: bool,
    /// The row has Scale at Center.
    center: bool,
    /// The styles of the part's font.
    styles: Vec<Entry<String>>,
}

/// A percent column of the parts table.
struct Percent {
    column: ColumnKey,
    /// The name of the column's field.
    label: &'static str,
    /// The values the field takes.
    range: &'static RangeInclusive<f64>,
    /// The edit a value typed in the field makes.
    edit: fn(f64) -> PartEdit,
}

/// `list` with a field of the column `spec` names showing `value`, the value of row `at`, which reports what is typed into `edits`.
fn part_value<'r>(
    list: ListRow<'r>,
    spec: &Percent,
    value: f64,
    units: CompositeUnits,
    at: usize,
    edits: &'r RefCell<Vec<(usize, PartEdit)>>,
) -> ListRow<'r> {
    let Percent { column, label, range, edit } = spec;
    let (edit, low, high) = (*edit, *range.start(), *range.end());
    let shown = units.display(value);
    let field = NumberField::new(*label, Bind::given(Some(shown)))
        .range(units.display(low)..=units.display(high))
        .unit_kind(units.kind())
        .display_max_decimals(units.decimals())
        .edit_target(units);
    list.cell_field(column.clone(), field, move |out| {
        if let Some(Some(v)) = out.edit.events.landed().copied() {
            // Keep the stored value exactly when the displayed value has not changed.
            let percent = if v == shown { value } else { units.percent(v).clamp(low, high) };
            edits.borrow_mut().push((at, edit(percent)));
        }
    })
}

impl HoldsOk for CompositeFontsDialog {
    type Answer = ((u64, u64), Vec<CompositeFont>);

    fn held_ok(self) -> Self {
        self
    }

    fn take_ok(&mut self) -> Option<Self::Answer> {
        self.held.take().map(|fonts| (self.document, fonts))
    }

    fn answer_ok(&mut self, answer: Result<(), Label>) {
        self.held.answer(answer);
    }
}

impl StackDialog for CompositeFontsDialog {
    type Result = ();

    fn id(&self) -> DialogId {
        dialog_id(KIND)
    }

    fn key(&self) -> Option<&str> {
        Some(KIND)
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<()>> {
        let env = Env::of(ui);
        let common = env.words::<CommonWords>();
        self.words = Some(env.words::<PresetWords>());
        // The app accepted the held OK: this pass closes the dialog with it. A measuring run closes nothing.
        let finish = self.held.is_accepted() && !craft::ui::runtime::measure::active(ui.ctx());
        let buttons = [
            FooterButton::new(common.ok.clone(), DialogRole::Accept).stays_open(true).enabled(!self.held.is_waiting()),
            FooterButton::new(common.cancel.clone(), DialogRole::Cancel),
        ];
        let shown = Dialog::new(tl!("Composite Fonts")).buttons(buttons).enabled(!finish).close_on_enter(true).show(ui, |ui, cx| {
            if finish {
                cx.request_close_as(CloseReason::Activated);
            }
            self.body(ui);
        });
        let output = shown.output;
        if self.held.refusal().is_some_and(|(_, refused)| *refused != self.fonts) {
            self.held.clear_refusal();
        }
        // The pass reports a press only in the pass that took the input, so a second pass of the frame files nothing.
        if output.picked == Some(0) {
            self.file_ok();
        }
        if finish && output.closed == Some(CloseReason::Activated) {
            return Some(self.held.finish().map_or(DialogResult::Cancel, |_| DialogResult::Ok(())));
        }
        output.closed.map(|_| DialogResult::Cancel)
    }

    /// OK as the button: files the fonts for the app and answers none; once the app accepted them, it answers.
    fn confirm(&mut self, _: &Context) -> Option<()> {
        if self.held.is_accepted() {
            return self.held.finish().map(|_| ());
        }
        self.file_ok();
        None
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    fn json_fields(&self) -> Option<Value> {
        let mut fields = Map::new();
        fields.insert("fonts".into(), json!(self.fonts));
        fields.insert("selected".into(), json!(self.selected));
        fields.insert("name".into(), json!(self.font().map(|f| f.name.as_str()).unwrap_or_default()));
        fields.insert("units".into(), json!(self.units.key()));
        fields.insert("custom".into(), json!(self.custom));
        fields.insert("entryMode".into(), json!(self.entry_mode.name()));
        fields.insert("entry".into(), json!(self.entry));
        fields.insert("set".into(), json!(self.set));
        let set_name = self.font().and_then(|f| f.custom.get(self.set_index())).map(|s| s.name.as_str()).unwrap_or_default();
        fields.insert("setName".into(), json!(set_name));
        // `char` is held only while a character is picked.
        if let Some(n) = self.picked_char {
            fields.insert("char".into(), json!(n));
        }
        fields.extend(self.sample.clone());
        Some(Value::Object(fields))
    }

    super::batch::sets_all_or_none!(fonts, selected, units, set, custom, entry, entry_mode, picked_char, sample, font_keys, set_keys);

    fn set_json_field(&mut self, _: &Context, field: &str, value: Value) -> Result<(), String> {
        let rejected = |value: &Value| FieldRefusal::Rejects(value).message(field);
        let index = |value: &Value| value.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| rejected(value));
        let text = |value: &Value| value.as_str().map(str::to_owned).ok_or_else(|| rejected(value));
        match field {
            "fonts" => {
                self.fonts = serde_json::from_value(value.clone()).map_err(|_| rejected(&value))?;
                self.select(self.selected);
            }
            "selected" => {
                let i = index(&value)?;
                if i >= self.fonts.len() {
                    return Err(rejected(&value));
                }
                self.select(i);
            }
            "name" => {
                let name = text(&value)?;
                self.name_font(self.selected, name).ok_or_else(|| FieldRefusal::Inactive.message(field))?;
            }
            "units" => {
                self.units = match value.as_str() {
                    Some("percent") => CompositeUnits::Percent,
                    Some("q") => CompositeUnits::Q,
                    _ => return Err(rejected(&value)),
                };
            }
            "custom" => self.custom = value.as_bool().ok_or_else(|| rejected(&value))?,
            "entryMode" => {
                self.entry_mode = match value.as_str() {
                    Some("direct") => EntryMode::Direct,
                    Some("unicode") => EntryMode::Unicode,
                    _ => return Err(rejected(&value)),
                }
            }
            "entry" => self.entry = text(&value)?,
            "set" => {
                let i = index(&value)?;
                if i >= self.font().map_or(0, |f| f.custom.len()) {
                    return Err(rejected(&value));
                }
                self.select_set(i);
            }
            "setName" => {
                let name = text(&value)?;
                self.name_set(self.set_index(), name).ok_or_else(|| FieldRefusal::Inactive.message(field))?;
            }
            "char" => self.picked_char = Some(index(&value)?),
            field if sample::is_field(field) => {
                sample::check_field(field, &value)?;
                self.sample.insert(field.to_owned(), value);
            }
            _ => return Err(FieldRefusal::Unknown.message(field)),
        }
        Ok(())
    }
}

/// Runs once per frame after the shell pass: stores picker preferences and takes the file dialog a Load…,
/// Replace… or Save… asked for. The shared held-dialog path answers OK.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &Context) {
    let Some((store, request)) = with_dialog(app, |d| {
        let request = d.file.take().map(|request| (request, Arc::clone(&d.file_owner)));
        (d.hold.clone(), request)
    }) else {
        return;
    };
    store.flush(app);
    if let Some((request, owner)) = request {
        ask_file(app, request, owner);
    }
}

/// Asks for the file `request` names. Open answers belong to the draft that requested them.
fn ask_file(app: &mut VectorcraftApp, request: PresetFileRequest, owner: Arc<()>) {
    // The pick's answer comes back through the continuation, so the immediate `{pending}` value says nothing more.
    match request.clone() {
        PresetFileRequest::Open { purpose, filter, extensions, replace, .. } => {
            let exts: Vec<&str> = extensions.iter().map(String::as_str).collect();
            let pick = PickRequest::open(purpose).filter(filter, &exts);
            let current = move |app: &VectorcraftApp| with_dialog(app, |draft| Arc::ptr_eq(&draft.file_owner, &owner)).unwrap_or(false);
            ask_while(app, pick, Owner::Free, current, move |app, picked| load_file(app, &request, replace, &picked));
        }
        PresetFileRequest::Save { purpose, filter, extensions, file_name, bytes, .. } => {
            let exts: Vec<&str> = extensions.iter().map(String::as_str).collect();
            let mut pick = PickRequest::save(purpose).filter(filter, &exts).file_name(file_name);
            if let Some(ext) = exts.first() {
                pick = pick.suggested_extension(*ext);
            }
            save(app, pick, bytes, Owner::Free, move |app, picked| saved(app, &request, picked));
        }
        _ => {}
    }
}

/// Reads the fonts of the file picked and gives them to the dialog (Load… or Replace…).
fn load_file(app: &mut VectorcraftApp, request: &PresetFileRequest, replace: bool, picked: &Picked) -> Result<Value, String> {
    // Refuse the browser's raw file before open_params allocates its base64 representation.
    if let Picked::Contents(files) = picked
        && files.first().is_some_and(|(_, bytes)| bytes.len() > MAX_FILE_BYTES)
    {
        return Err(vectorcraft_engine::EngineError::BadParams { cmd: IMPORT.into(), msg: "the file is larger than 4 MB".into() }.to_string());
    }
    let Some(mut params) = open_params(picked) else { return Ok(Value::Null) };
    let browser_name = params.remove("name");
    let name = picked
        .first_path()
        .as_deref()
        .or_else(|| browser_name.as_ref().and_then(Value::as_str).map(Path::new))
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    params.insert("apply".into(), json!(false));
    let read = app.run(IMPORT, Value::Object(params))?;
    let fonts: Vec<CompositeFont> = serde_json::from_value(read["fonts"].clone()).map_err(|e| e.to_string())?;
    with_dialog(app, |d| d.load(fonts, replace));
    if let Some(event) = request.loaded(name, Vec::new()) {
        report(app, event);
    }
    Ok(Value::Null)
}

/// Reports the save Save… asked for: the file service wrote it where the user picked, asking first about
/// replacing a file, or the browser took it (its save picker or a download).
fn saved(app: &mut VectorcraftApp, request: &PresetFileRequest, picked: Picked) -> Result<Value, String> {
    let event = match picked {
        Picked::Saved { path, .. } => request.saved(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
        Picked::Downloaded(name) => request.saved(name),
        // The service's message is the system's; the words give the reason.
        Picked::Failed(_) => {
            let PresetFileRequest::Save { file_name, .. } = request else { return Ok(Value::Null) };
            Some(request.failed(file_name.clone(), PresetFileFailure::Other))
        }
        _ => return Ok(Value::Null),
    };
    if let Some(event) = event {
        report(app, event);
    }
    Ok(Value::Null)
}

/// Puts what a file pick did on the status line.
fn report(app: &mut VectorcraftApp, event: PresetFileEvent) {
    if let Some(words) = with_dialog(app, |d| d.words.clone()).flatten() {
        app.status(event.status(&words));
    }
}

#[cfg(test)]
mod tests;
