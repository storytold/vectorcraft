//! Type › Mojikumi Settings… (with Show East Asian Options): the active document's custom Mojikumi
//! sets, the one picked in Mojikumi Set shown with the spacing of its character pairs. Each row of the
//! table stands for the pairs of two kinds of character and shows their minimum, desired and maximum
//! space in percent of an em, and their priority. The fields under the table edit the picked row, and
//! Use Preset Spacing gives its pairs back to the preset the set is based on. New adds a set based on a
//! preset or on a set of the dialog, and Duplicate Set copies the one picked. In the open list of
//! Mojikumi Set, the menu of a set renames or deletes it. Nothing changes in the document until OK,
//! which runs `type.mojikumiSets.set` with every set as one undo step; Cancel leaves them as they were.
//!
//! Fields for automation: `sets` (the sets as `type.mojikumiSets.set` takes them, each with the name it
//! had in the document as `from`), `selected` (the index of the one picked), `name` (renames the one
//! picked) and `base` (what New starts from: a preset's value, or the name of a set of the dialog).
//!
//! Behavior reference: the help page
//! <https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/mojikumi-and-kinsoku-settings.html>.

use craft::behavior::{ColumnKey, ColumnWidth, Selection, keyed};
use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, ColumnSpec, Entry, Politeness, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Sizing};
use craft::ui::dialog::{Dialog, DialogId, DialogResult, DialogStack, FieldRefusal, HeldAnswer, HeldOk, StackDialog, dialog_id};
use craft::ui::display::{Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::ListRow;
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::patterns::presets::{
    NameCheck, NamedPresetEvent, NamedPresetOutput, NamedPresetRow, PickerField, PresetError, PresetEvent, PresetPicker, PresetRow, PresetSource,
    PresetState, PresetWords,
};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::{Env, Label, UnitKind};
use craft::ui::sections::{DialogRole, FooterButton};
use craft::ui::table::Table;
use craft::ui::text::NumberField;
use egui::{Context, Ui};
use serde::Serialize;
use serde_json::{Value, json};
use vectorcraft_doc::text::{KINSOKU_NAME_MAX, KINSOKU_SETS_MAX};
use vectorcraft_doc::{Mojikumi, MojikumiClass, MojikumiSet, MojikumiSpacing};
use vectorcraft_engine::DocState;

use super::composite_fonts::name_refusal;
use crate::VectorcraftApp;
use crate::panels::paragraph::{custom_mojikumi_label, mojikumi_sets as presets};
use crate::preset_keys::PresetKeys;

/// The command OK runs, the menu item's, and the key of the dialog on the host.
pub const COMMAND: &str = vectorcraft_engine::cmd::mojikumi_sets::SET;

/// How many rows of the spacing table show at once.
const TABLE_ROWS: u16 = 10;

const PAIR: ColumnKey = ColumnKey::new("pair");
const MINIMUM: ColumnKey = ColumnKey::new("minimum");
const DESIRED: ColumnKey = ColumnKey::new("desired");
const MAXIMUM: ColumnKey = ColumnKey::new("maximum");
const PRIORITY: ColumnKey = ColumnKey::new("priority");

/// The characters on one side of a table row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    One(MojikumiClass),
    /// Japanese text, Latin letters and digits: every character but marks and spaces.
    Text,
    /// Japanese text.
    Japanese,
    /// Text and every mark but a middle dot.
    Other,
}

impl Side {
    fn classes(self) -> Vec<MojikumiClass> {
        use MojikumiClass::*;
        match self {
            Side::One(class) => vec![class],
            Side::Text => vec![Hiragana, Katakana, Ideographic, WesternLetter, WesternDigit],
            Side::Japanese => vec![Hiragana, Katakana, Ideographic],
            Side::Other => {
                vec![Hiragana, Katakana, Ideographic, WesternLetter, WesternDigit, OpeningBracket, ClosingBracket, FullStop, Comma]
            }
        }
    }

    fn label(self) -> &'static str {
        match self {
            Side::One(MojikumiClass::LineStart) => tl!("Line Start"),
            Side::One(MojikumiClass::OpeningBracket) => tl!("Opening Bracket"),
            Side::One(MojikumiClass::ClosingBracket) => tl!("Closing Bracket"),
            Side::One(MojikumiClass::FullStop) => tl!("Full Stop"),
            Side::One(MojikumiClass::Comma) => tl!("Comma"),
            Side::One(MojikumiClass::MiddleDot) => tl!("Middle Dot"),
            Side::One(MojikumiClass::Hiragana) => tl!("Hiragana"),
            Side::One(MojikumiClass::Katakana) => tl!("Katakana"),
            Side::One(MojikumiClass::Ideographic) => tl!("Ideograph"),
            Side::One(MojikumiClass::WesternLetter) => tl!("Latin Letter"),
            Side::One(MojikumiClass::WesternDigit) => tl!("Latin Digit"),
            Side::One(MojikumiClass::WordSpace) => tl!("Word Space"),
            Side::One(MojikumiClass::LineEnd) => tl!("Line End"),
            Side::Text => tl!("Text"),
            Side::Japanese => tl!("Japanese Text"),
            Side::Other => tl!("Other Characters"),
        }
    }
}

/// The pairs one row of the table edits together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pairs {
    before: Side,
    after: Side,
    /// Whether the row also stands for the pairs in the other order.
    both: bool,
}

impl Pairs {
    const fn new(before: Side, after: Side) -> Self {
        Self { before, after, both: false }
    }

    const fn both(before: Side, after: Side) -> Self {
        Self { before, after, both: true }
    }

    fn list(self) -> Vec<(MojikumiClass, MojikumiClass)> {
        let (before, after) = (self.before.classes(), self.after.classes());
        let mut pairs: Vec<_> = before.iter().flat_map(|first| after.iter().map(|second| (*first, *second))).collect();
        if self.both {
            pairs.extend(after.iter().flat_map(|first| before.iter().map(|second| (*first, *second))));
        }
        pairs
    }

    fn label(self) -> String {
        let names = [("before", self.before.label()), ("after", self.after.label())];
        crate::i18n::fmt(if self.both { tl!("{before} ↔ {after}") } else { tl!("{before} → {after}") }, &names)
    }

    /// The spacing `set` gives every pair of the row, its own or its preset's. `None` when the pairs
    /// differ, and when neither has a range for them.
    fn spacing(self, set: &MojikumiSet) -> Option<MojikumiSpacing> {
        let mut pairs = self.list().into_iter().map(|(before, after)| set.spacing(before, after).or_else(|| set.base.pair_spacing(before, after)));
        let first = pairs.next()??;
        pairs.all(|spacing| spacing == Some(first)).then_some(first)
    }

    /// How many pairs of the row have a rule of their own in `set`.
    fn own(self, set: &MojikumiSet) -> usize {
        self.list().into_iter().filter(|(before, after)| set.spacing(*before, *after).is_some()).count()
    }
}

/// The rows every set shows: line ends, line starts, marks inside a line, then Latin text.
const ROWS: [Pairs; 16] = {
    use MojikumiClass::*;
    use Side::{Japanese, One, Other, Text};
    [
        Pairs::new(One(ClosingBracket), One(LineEnd)),
        Pairs::new(One(Comma), One(LineEnd)),
        Pairs::new(One(FullStop), One(LineEnd)),
        Pairs::new(One(MiddleDot), One(LineEnd)),
        Pairs::new(One(LineStart), One(OpeningBracket)),
        Pairs::new(One(LineStart), Text),
        Pairs::new(Text, One(OpeningBracket)),
        Pairs::new(One(ClosingBracket), Text),
        Pairs::new(One(ClosingBracket), One(OpeningBracket)),
        Pairs::new(One(Comma), One(OpeningBracket)),
        Pairs::new(One(Comma), Text),
        Pairs::new(One(FullStop), One(OpeningBracket)),
        Pairs::new(One(FullStop), Text),
        Pairs::both(Other, One(MiddleDot)),
        Pairs::both(Japanese, One(WesternLetter)),
        Pairs::both(Japanese, One(WesternDigit)),
    ]
};

/// The rows for `drafts`: [`ROWS`], then a row for each pair that a set has a rule for and none of them stands for.
fn rows_of(drafts: &[Draft]) -> Vec<Pairs> {
    let mut rows = ROWS.to_vec();
    let mut listed: Vec<_> = ROWS.iter().flat_map(|row| row.list()).collect();
    for (before, after) in drafts.iter().flat_map(|draft| draft.set.pairs()) {
        if !listed.contains(&(before, after)) {
            listed.push((before, after));
            rows.push(Pairs::new(Side::One(before), Side::One(after)));
        }
    }
    rows
}

/// The minimum, desired and maximum space of `spacing` in percent of an em, then its priority.
fn values(spacing: MojikumiSpacing) -> [f64; 4] {
    let [minimum, desired, maximum] = spacing.ems().map(|ems| (ems * 1000.0).round() / 10.0);
    [minimum, desired, maximum, f64::from(spacing.priority())]
}

/// A set of the dialog, as `type.mojikumiSets.set` takes it, with its name in the document as `from`.
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Draft {
    #[serde(flatten)]
    set: MojikumiSet,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<String>,
}

impl Draft {
    fn read(value: &Value) -> Option<Self> {
        let mut fields = value.as_object()?.clone();
        let from = match fields.remove("from") {
            None => None,
            Some(name) => Some(name.as_str()?.to_owned()),
        };
        if fields.keys().any(|key| !matches!(key.as_str(), "name" | "base" | "rules")) {
            return None;
        }
        Some(Self { set: serde_json::from_value(Value::Object(fields)).ok()?, from })
    }
}

/// What New starts from.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Base {
    Preset(Mojikumi),
    /// A set of the dialog, by its key.
    Own(u64),
}

/// What OK files for the pump: the document the dialog opened on, its sets then, and the sets now.
#[derive(Clone)]
struct Request {
    doc: u64,
    reverts: u64,
    opened: Vec<MojikumiSet>,
    drafts: Vec<Draft>,
}

/// The Mojikumi Settings dialog on the host.
pub(crate) struct MojikumiDialog {
    /// The drawing and its saved-content generation when the dialog opened.
    doc: u64,
    reverts: u64,
    /// The document's sets when the dialog opened: OK refuses to replace sets that changed since.
    opened: Vec<MojikumiSet>,
    drafts: Vec<Draft>,
    selected: usize,
    base: Base,
    /// The rows of the table. A pair's own row stays when its last rule goes, so it can get another one.
    rows: Vec<Pairs>,
    /// The picked row of the table.
    row: Pairs,
    /// The table selection waiting for the old row's fields to finish editing.
    waiting_row: Option<Pairs>,
    /// The fields of the picked row, in the order of [`values`]; blank without one spacing for its pairs.
    rule: [Option<f64>; 4],
    /// The fields hold values that are not a spacing, which the set does not have.
    rule_pending: bool,
    /// The row's baseline field values and explicit rules, in the order of [`Pairs::list`].
    loaded: ([Option<f64>; 4], Vec<Option<MojikumiSpacing>>),
    picker: PresetState<u64>,
    /// The keys of the sets the Mojikumi Set row lists.
    keys: PresetKeys,
    held: HeldAnswer<Request>,
    /// Why the last action or the last OK was refused, until a value changes.
    problem: Option<String>,
}

/// Open Mojikumi Settings on the active document's custom sets, the first one picked.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let dialog = MojikumiDialog::new(app.session.active().ok_or("no document open")?);
    app.dialogs().ok_or("no window")?.with(|host| host.open(dialog));
    Ok(Value::Null)
}

/// Why `typed` cannot name a set beside `drafts`: the command's naming rule, another set of the dialog
/// with it, or a built-in set, unless a set of the document (`opened`) has that name already.
fn name_problem<'a>(mut drafts: impl Iterator<Item = &'a Draft>, opened: &[MojikumiSet], typed: &str) -> Option<PresetError> {
    let name = typed.trim().to_lowercase();
    if name.is_empty() || name.chars().count() > KINSOKU_NAME_MAX || name.chars().any(char::is_control) {
        return Some(PresetError::InvalidName);
    }
    let built_in = presets().iter().any(|preset| preset.2.to_lowercase() == name) && !opened.iter().any(|set| set.name.to_lowercase() == name);
    (built_in || drafts.any(|draft| draft.set.name.to_lowercase() == name)).then_some(PresetError::NameTaken)
}

impl MojikumiDialog {
    fn new(st: &DocState) -> Self {
        let opened = st.doc.mojikumi_sets.to_vec();
        let drafts: Vec<_> = opened.iter().map(|set| Draft { set: set.clone(), from: Some(set.name.clone()) }).collect();
        let mut dialog = Self {
            doc: st.uid,
            reverts: st.reverts,
            rows: rows_of(&drafts),
            drafts,
            opened,
            selected: 0,
            base: Base::Preset(Mojikumi::None),
            row: ROWS[0],
            waiting_row: None,
            rule: [None; 4],
            rule_pending: false,
            loaded: Default::default(),
            picker: PresetState::default(),
            keys: PresetKeys::default(),
            held: HeldAnswer::new(),
            problem: None,
        };
        dialog.list_keys();
        dialog.load_rule();
        dialog
    }

    /// The set picked, if there is one.
    fn set(&self) -> Option<&MojikumiSet> {
        self.drafts.get(self.selected).map(|draft| &draft.set)
    }

    /// Fills the fields from the picked row of the picked set.
    fn load_rule(&mut self) {
        self.rule_pending = false;
        self.rule = self.set().and_then(|set| self.row.spacing(set)).map_or([None; 4], |spacing| values(spacing).map(Some));
        let rules = self.set().map(|set| self.row.list().into_iter().map(|(before, after)| set.spacing(before, after)).collect());
        self.loaded = (self.rule, rules.unwrap_or_default());
    }

    /// The spacing the fields hold, or why they hold none.
    fn typed_rule(&self) -> Result<MojikumiSpacing, String> {
        let [Some(minimum), Some(desired), Some(maximum), Some(priority)] = self.rule else {
            return Err(tl!("Enter a minimum, a desired and a maximum space and a priority, or use the preset's spacing.").into());
        };
        let thousandths = |percent: f64| (percent * 10.0).round() as u16;
        MojikumiSpacing::new(thousandths(minimum), thousandths(desired), thousandths(maximum), priority.round() as u8)
            .ok_or_else(|| tl!("The desired space must be between the minimum and the maximum.").into())
    }

    /// Gives every pair of the picked row the spacing typed. While the fields hold none, and once they are back at the
    /// values they were filled with, the pairs have the rules they had then.
    fn rule_edited(&mut self) {
        let typed = self.typed_rule();
        let back = self.rule == self.loaded.0;
        self.rule_pending = typed.is_err() && !back;
        if let Some(draft) = self.drafts.get_mut(self.selected) {
            for ((before, after), rule) in self.row.list().into_iter().zip(&self.loaded.1) {
                match typed.as_ref().ok().filter(|_| !back).or(rule.as_ref()) {
                    Some(spacing) => draft.set.set_spacing(before, after, *spacing),
                    None => draft.set.remove_spacing(before, after),
                }
            }
        }
        if back {
            self.load_rule();
        }
        self.edited();
    }

    /// Takes the rules of the picked row out of the set.
    fn use_preset(&mut self) {
        if let Some(draft) = self.drafts.get_mut(self.selected) {
            for (before, after) in self.row.list() {
                draft.set.remove_spacing(before, after);
            }
        }
        self.load_rule();
        self.edited();
    }

    /// Refuses to leave the picked row while its fields hold no spacing: the set does not have what is typed.
    fn settle(&self) -> Result<(), String> {
        if self.rule_pending { self.typed_rule().map(|_| ()) } else { Ok(()) }
    }

    fn pick_row(&mut self, row: Pairs) -> Result<(), String> {
        self.settle()?;
        self.row = row;
        self.load_rule();
        Ok(())
    }

    /// Picks set `i`, its spacing going into the table.
    fn pick(&mut self, i: usize) -> Result<(), String> {
        self.waiting_row = None;
        self.settle()?;
        self.selected = i.min(self.drafts.len().saturating_sub(1));
        self.load_rule();
        Ok(())
    }

    /// Gives a set of `drafts` without `from` that has the name of a set of the document that name as its `from`, as the
    /// command reads it. A rename in the dialog then keeps the paragraphs that use it. The dialog must still have that set
    /// under its name, and no other one of `drafts` may replace it: otherwise the set is a new one, which
    /// [`Self::free_name`] refuses. A name that no set of the document has gives no `from`, also when a set of the dialog
    /// was given that name as its `from`.
    fn name_sources(&self, drafts: &mut [Draft]) -> Result<(), String> {
        let is = |text: &str, name: &str| text.trim().to_lowercase() == name;
        let opened: std::collections::HashSet<String> = self.opened.iter().map(|set| set.name.trim().to_lowercase()).collect();
        let replaces = |draft: &Draft, name: &str| draft.from.as_deref().is_some_and(|from| is(from, name));
        for i in 0..drafts.len() {
            if drafts[i].from.is_some() {
                continue;
            }
            let name = drafts[i].set.name.trim().to_lowercase();
            if !opened.contains(&name) {
                continue;
            }
            let kept = self.drafts.iter().find(|draft| is(&draft.set.name, &name) && replaces(draft, &name));
            match kept {
                Some(kept) if !drafts.iter().any(|draft| replaces(draft, &name)) => drafts[i].from.clone_from(&kept.from),
                _ => self.free_name(&name)?,
            }
        }
        Ok(())
    }

    /// A value changed: a refusal shown so far ends.
    fn edited(&mut self) {
        self.problem = None;
        self.held.clear_refusal();
    }

    /// Brings the keys of the sets in line with the sets.
    fn list_keys(&mut self) {
        self.keys.list(self.drafts.iter().map(|draft| draft.set.name.as_str()));
    }

    /// The index of the set `key` of the Mojikumi Set row, refused once the set is gone: the name prompt can still name
    /// a set that the open list has deleted.
    fn set_at(&mut self, key: u64) -> Result<usize, String> {
        self.list_keys();
        self.keys.position(key).ok_or_else(|| "no such Mojikumi set".into())
    }

    /// "Mojikumi Set N", the first N that no set of the dialog and none of the document's sets at open is named. A set
    /// Delete took out keeps its name out of New's, so OK gives its paragraphs its preset instead of the new set.
    fn new_name(&self) -> String {
        let opened = |name: &str| self.opened.iter().any(|set| set.name.to_lowercase() == name.to_lowercase());
        let taken = |name: &str| opened(name) || name_problem(self.drafts.iter(), &self.opened, name).is_some();
        (1..).map(|n| format!("Mojikumi Set {n}")).find(|name| !taken(name)).unwrap_or_default()
    }

    /// Refuses the name of a set that the document has for a set it does not have: the command would take the new set
    /// for the one of that name, renamed or deleted here, and give it to the paragraphs that use that one.
    fn free_name(&self, name: &str) -> Result<(), String> {
        let name = name.trim().to_lowercase();
        if self.opened.iter().any(|set| set.name.to_lowercase() == name) {
            return Err(tl!("A set of the document has this name until you click OK. Give the new set another name.").into());
        }
        Ok(())
    }

    /// Adds `set` as `name` and picks it.
    fn add(&mut self, name: &str, mut set: MojikumiSet) -> Result<(), String> {
        self.settle()?;
        if self.drafts.len() >= KINSOKU_SETS_MAX {
            return Err(tl!("The document has the most Mojikumi sets it can have.").into());
        }
        self.free_name(name)?;
        self.list_keys();
        name.trim().clone_into(&mut set.name);
        self.drafts.push(Draft { set, from: None });
        self.list_keys();
        self.waiting_row = None;
        self.selected = self.drafts.len() - 1;
        self.load_rule();
        Ok(())
    }

    /// Adds a set named `name` based on the choice in Based On, and picks it.
    fn create(&mut self, name: &str) -> Result<(), String> {
        let set = match self.base {
            Base::Preset(preset) => MojikumiSet::new(String::new(), preset),
            Base::Own(key) => {
                let i = self.set_at(key)?;
                self.drafts.get(i).ok_or("no such Mojikumi set")?.set.clone()
            }
        };
        self.add(name, set)
    }

    /// Adds a copy of the picked set under a new name, and picks it.
    fn duplicate(&mut self) -> Result<(), String> {
        let set = self.set().ok_or("no Mojikumi set is picked")?.clone();
        self.add(&self.new_name(), set)
    }

    /// Renames set `i` to `to`, and its key stays.
    fn rename(&mut self, i: usize, to: &str) -> Result<(), String> {
        self.list_keys();
        let draft = self.drafts.get(i).ok_or("no such Mojikumi set")?;
        if draft.from.is_none() {
            self.free_name(to)?;
        }
        if let Some(draft) = self.drafts.get_mut(i) {
            to.trim().clone_into(&mut draft.set.name);
        }
        self.keys.renamed_at(i, to.trim());
        Ok(())
    }

    /// Renames set `i` to `to`, a name no control has checked.
    fn rename_checked(&mut self, i: usize, to: &str, words: &PresetWords) -> Result<(), String> {
        let others = self.drafts.iter().enumerate().filter(|(at, _)| *at != i).map(|(_, draft)| draft);
        match name_problem(others, &self.opened, to) {
            Some(error) => Err(name_refusal(&error, words)),
            None => self.rename(i, to),
        }
    }

    /// Takes set `i` out with its key; a Based On naming it falls back to None.
    fn delete(&mut self, i: usize) -> Result<(), String> {
        self.list_keys();
        if i >= self.drafts.len() {
            return Err("no such Mojikumi set".into());
        }
        if self.keys.keys().nth(i).is_some_and(|key| self.base == Base::Own(key)) {
            self.base = Base::Preset(Mojikumi::None);
        }
        self.drafts.remove(i);
        self.keys.removed_at(i);
        if i < self.selected {
            self.selected -= 1;
        } else if i == self.selected {
            self.waiting_row = None;
            self.selected = i.min(self.drafts.len().saturating_sub(1));
            self.load_rule();
        }
        Ok(())
    }

    /// Applies what the Mojikumi Set row reported, then Rename and Delete on a row of its open list.
    fn apply(&mut self, row: NamedPresetOutput<u64>, words: &PresetWords) {
        for event in row.events {
            let done = match event {
                NamedPresetEvent::Apply(key) => self.set_at(key).and_then(|i| self.pick(i)),
                NamedPresetEvent::Create { name, .. } => self.create(&name),
                NamedPresetEvent::Rename { key, text, .. } => self.set_at(key).and_then(|i| self.rename(i, &text)),
                NamedPresetEvent::Delete(key) => self.set_at(key).and_then(|i| self.delete(i)),
                _ => Ok(()),
            };
            self.edited();
            self.problem = done.err();
        }
        for event in row.picker {
            let done = match event {
                PresetEvent::Rename { key, text, .. } => self.set_at(key).and_then(|i| self.rename_checked(i, &text, words)),
                PresetEvent::Delete(key) => self.set_at(key).and_then(|i| self.delete(i)),
                _ => continue,
            };
            self.edited();
            self.problem = done.err();
        }
    }

    /// Files OK's answer for the pump.
    fn file_ok(&mut self) {
        if self.held.is_waiting() {
            return;
        }
        self.problem = self.settle().err();
        if self.problem.is_none() {
            self.held.file(Request { doc: self.doc, reverts: self.reverts, opened: self.opened.clone(), drafts: self.drafts.clone() });
        }
    }

    fn body(&mut self, ui: &mut Ui) {
        self.list_keys();
        let row = {
            let rows: Vec<PresetRow<u64>> =
                self.keys.keys().zip(&self.drafts).map(|(key, draft)| PresetRow::item(key, draft.set.name.clone(), 0)).collect();
            let mut value = self.keys.keys().nth(self.selected);
            let source = PresetSource::listed(&rows);
            let suggestion = self.new_name();
            let (drafts, opened) = (&self.drafts, &self.opened);
            let refuses = |typed: &str| name_problem(drafts.iter(), opened, typed);
            let picker = PresetPicker::new(tl!("Mojikumi Set"), Bind::bound(&mut value), &source, Bind::bound(&mut self.picker))
                .field(PickerField::Name)
                .placeholder(tl!("None"));
            NamedPresetRow::new(tl!("Mojikumi Set"), picker).suggest_name(suggestion).check_name(NameCheck::of_host(&refuses)).show(ui)
        };
        self.apply(row, &Env::of(ui).words::<PresetWords>());
        self.starting_points(ui);
        if !self.drafts.is_empty() {
            self.preset_row(ui);
            let waiting = self.waiting_row.take();
            self.waiting_row = self.table(ui, waiting.unwrap_or(self.row));
            self.rule_fields(ui);
            // Keep the old edit target through the next draw so the fields can finish their blur commit.
            if let Some(row) = waiting.filter(|_| self.waiting_row.is_none()) {
                let done = self.pick_row(row);
                self.edited();
                self.problem = done.err();
            }
            if waiting.is_some() || self.waiting_row.is_some() {
                craft::ui::runtime::frame::request_repaint(ui.ctx());
            }
        }
        if let Some(problem) = &self.problem {
            Notice::new(Tone::Bad, problem.clone()).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui);
        }
    }

    /// Based On, which New starts from, and Duplicate Set.
    fn starting_points(&mut self, ui: &mut Ui) {
        self.list_keys();
        let mut entries: Vec<Entry<Base>> = presets().iter().map(|preset| Entry::new(Base::Preset(preset.1), preset.0)).collect();
        entries.extend(self.keys.keys().zip(&self.drafts).map(|(key, draft)| Entry::new(Base::Own(key), custom_mojikumi_label(&draft.set.name))));
        let mut duplicate = false;
        Row::new().show(ui, |ui, _| {
            let picked = Field::new(tl!("Based on:"))
                .show(ui, |ui, _| Select::new(tl!("Based on:"), Bind::given(self.base), &entries).show(ui).events.committed().copied());
            if let Some(base) = picked.inner.flatten() {
                self.base = base;
                self.edited();
            }
            duplicate = Button::new(tl!("Duplicate Set")).enabled(!self.drafts.is_empty()).show(ui).clicked();
        });
        if duplicate {
            let done = self.duplicate();
            self.edited();
            self.problem = done.err();
        }
    }

    /// The preset that spaces the pairs the picked set has no rule for.
    fn preset_row(&mut self, ui: &mut Ui) {
        let Some(current) = self.set().map(|set| set.base) else { return };
        let entries: Vec<Entry<Mojikumi>> = presets().iter().map(|preset| Entry::new(preset.1, preset.0)).collect();
        let picked = Field::new(tl!("Preset for Other Pairs"))
            .show(ui, |ui, _| Select::new(tl!("Preset for Other Pairs"), Bind::given(current), &entries).show(ui).events.committed().copied());
        if let Some(Some(base)) = picked.inner {
            self.set_preset(base);
        }
    }

    fn set_preset(&mut self, base: Mojikumi) {
        let Some(draft) = self.drafts.get_mut(self.selected) else { return };
        draft.set.base = base;
        let pending = self.rule_pending.then_some(self.rule);
        self.load_rule();
        if let Some(rule) = pending {
            self.rule = rule;
            self.rule_pending = true;
        }
        self.edited();
    }

    /// Shows the set's rows with `shown` selected and returns a new selection.
    fn table(&self, ui: &mut Ui, shown: Pairs) -> Option<Pairs> {
        let set = self.set()?;
        let rows: Vec<(usize, Pairs, Option<MojikumiSpacing>)> = self.rows.iter().enumerate().map(|(i, row)| (i, *row, row.spacing(set))).collect();
        let columns = vec![
            ColumnSpec::new(PAIR, tl!("Character Pair"), ColumnWidth::fill(1.0)),
            ColumnSpec::new(MINIMUM, tl!("Minimum"), ColumnWidth::Content).numeric(),
            ColumnSpec::new(DESIRED, tl!("Desired"), ColumnWidth::Content).numeric(),
            ColumnSpec::new(MAXIMUM, tl!("Maximum"), ColumnWidth::Content).numeric(),
            ColumnSpec::new(PRIORITY, tl!("Priority"), ColumnWidth::Content).numeric(),
        ];
        let current = rows.iter().position(|(_, row, _)| *row == shown);
        let mut selection = current.map_or_else(Selection::default, Selection::single);
        let source = keyed(&rows, |(i, _, _)| *i);
        let _response = Table::<usize>::new(tl!("Character Spacing"), columns)
            .select(SelectMode::Single)
            .min_rows(TABLE_ROWS)
            .max_rows(TABLE_ROWS)
            .sizing(Sizing::FillWidth)
            .selection(Bind::bound(&mut selection))
            .show_items(ui, &source, &mut |i, item| {
                let Some((_, row, spacing)) = rows.get(*i) else { return ListRow::new("") };
                let line = ListRow::new(row.label()).cells(item.cells());
                let Some([minimum, desired, maximum, priority]) = spacing.map(values) else { return line };
                let format = item.env.format();
                line.cell(MINIMUM, format.percent_value(minimum, 1))
                    .cell(DESIRED, format.percent_value(desired, 1))
                    .cell(MAXIMUM, format.percent_value(maximum, 1))
                    .cell(PRIORITY, format.number(priority, 0))
            });
        let picked = selection.items.first().copied().filter(|i| Some(*i) != current)?;
        rows.get(picked).map(|(_, row, _)| *row)
    }

    /// The fields of the picked row, and the button that gives its pairs back to the preset.
    fn rule_fields(&mut self, ui: &mut Ui) {
        let target = (self.keys.keys().nth(self.selected), self.row.label());
        Text::new(target.1.clone()).show(ui);
        let before = self.rule;
        let labels = [(tl!("Minimum"), true), (tl!("Desired"), true), (tl!("Maximum"), true), (tl!("Priority"), false)];
        Row::new().show(ui, |ui, _| {
            for ((label, space), value) in labels.into_iter().zip(&mut self.rule) {
                Field::new(label).show(ui, |ui, _| {
                    let field = NumberField::new(label, Bind::bound(value)).edit_target(&target);
                    if space {
                        field.range(0.0..=6553.5).unit_kind(UnitKind::Percent).commit_decimals(1).show(ui);
                    } else {
                        field.range(0.0..=255.0).step(1.0).fixed_decimals(0).commit_decimals(0).show(ui);
                    }
                });
            }
        });
        if self.rule != before {
            self.rule_edited();
        }
        let own = self.set().map_or(0, |set| self.row.own(set));
        let note = if own == 0 {
            tl!("The preset spaces these pairs.")
        } else if self.rule == [None; 4] {
            tl!("These pairs have different spacing.")
        } else {
            tl!("The set spaces these pairs.")
        };
        let mut preset = false;
        Row::new().show(ui, |ui, _| {
            preset = Button::new(tl!("Use Preset Spacing")).enabled(own > 0 || self.rule_pending).show(ui).clicked();
            Text::new(note).shade(Shade::Muted).show(ui);
        });
        if preset {
            self.use_preset();
        }
    }

    /// Based On as automation reads it. A set of the dialog named as a preset's value reads in uppercase, which tells
    /// it from the preset as in `text.setFormat {mojikumi}`.
    fn base_text(&self) -> String {
        match self.base {
            Base::Preset(preset) => presets().iter().find(|own| own.1 == preset).map(|own| own.2.to_owned()).unwrap_or_default(),
            Base::Own(key) => {
                let name = self.keys.name(key).unwrap_or_default();
                if presets().iter().any(|preset| preset.2 == name) { name.to_uppercase() } else { name.to_owned() }
            }
        }
    }

    /// The choice of Based On that automation names `name`: a preset by its exact value, else a set in any case.
    fn base_named(&self, name: &str) -> Option<Base> {
        if let Some(preset) = presets().iter().find(|preset| preset.2 == name) {
            return Some(Base::Preset(preset.1));
        }
        let i = self.drafts.iter().position(|draft| draft.set.name.to_lowercase() == name.to_lowercase())?;
        self.keys.keys().nth(i).map(Base::Own)
    }
}

impl StackDialog for MojikumiDialog {
    type Result = ();

    fn id(&self) -> DialogId {
        dialog_id(COMMAND)
    }

    fn key(&self) -> Option<&str> {
        Some(COMMAND)
    }

    fn show(&mut self, ui: &mut Ui, _stack: &DialogStack) -> Option<DialogResult<()>> {
        if self.held.finish().is_some() {
            return Some(DialogResult::Ok(()));
        }
        let shown = Dialog::new(tl!("Mojikumi Settings"))
            .buttons([
                FooterButton::new(tl!("OK"), DialogRole::Accept).stays_open(true).enabled(!self.held.is_waiting()),
                FooterButton::new(tl!("Cancel"), DialogRole::Cancel),
            ])
            .show(ui, |ui, _| {
                Stack::new().show(ui, |ui, _| self.body(ui));
            });
        if shown.output.picked == Some(0) {
            self.file_ok();
        }
        shown.output.closed.map(|_| DialogResult::Cancel)
    }

    fn confirm(&mut self, _ctx: &Context) -> Option<()> {
        if self.held.finish().is_some() {
            return Some(());
        }
        self.file_ok();
        None
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    fn json_fields(&self) -> Option<Value> {
        let name = self.set().map(|set| set.name.as_str()).unwrap_or_default();
        Some(json!({"sets": self.drafts, "selected": self.selected, "name": name, "base": self.base_text()}))
    }

    super::batch::sets_all_or_none!(drafts, selected, base, rows, row, waiting_row, rule, rule_pending, loaded, keys, held, problem);

    fn set_json_field(&mut self, _ctx: &Context, field: &str, value: Value) -> Result<(), String> {
        let refused = || FieldRefusal::Rejects(&value).message(field);
        match field {
            "sets" => {
                if value.as_array().is_some_and(|sets| sets.len() > KINSOKU_SETS_MAX) {
                    return Err("a document can have up to 256 Mojikumi sets".into());
                }
                let mut drafts: Vec<_> = value.as_array().and_then(|sets| sets.iter().map(Draft::read).collect()).ok_or_else(refused)?;
                self.name_sources(&mut drafts)?;
                self.drafts = drafts;
                self.waiting_row = None;
                self.list_keys();
                self.rows = rows_of(&self.drafts);
                if !self.rows.contains(&self.row) {
                    self.row = ROWS[0];
                }
                if let Base::Own(key) = self.base
                    && self.keys.position(key).is_none()
                {
                    self.base = Base::Preset(Mojikumi::None);
                }
                self.selected = self.selected.min(self.drafts.len().saturating_sub(1));
                self.load_rule();
            }
            "selected" => {
                let i = value.as_u64().and_then(|i| usize::try_from(i).ok()).filter(|i| *i < self.drafts.len().max(1)).ok_or_else(refused)?;
                self.pick(i)?;
            }
            "name" => {
                let to = value.as_str().ok_or_else(refused)?;
                if self.drafts.is_empty() {
                    return Err("no Mojikumi set is picked".into());
                }
                self.rename(self.selected, to)?;
            }
            "base" => {
                let name = value.as_str().ok_or_else(refused)?;
                self.list_keys();
                self.base = self.base_named(name).ok_or_else(refused)?;
            }
            _ => return Err(FieldRefusal::Unknown.message(field)),
        }
        self.edited();
        Ok(())
    }
}

/// Runs the OK the dialog filed: the sets go to the document it opened on, also when another tab is active
/// by now; a document closed since closes the dialog and changes nothing. Called by `dialogs::host::pump`.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &Context) {
    let Some(host) = app.dialogs() else { return };
    let Some(request) = host.with(|h| h.get_mut::<MojikumiDialog>().and_then(|dialog| dialog.held.take())) else { return };
    let answer = apply(app, &request);
    let gone = !app.session.documents().iter().any(|doc| doc.uid == request.doc);
    // The dialog closes with its document, so the status bar says why nothing was set.
    if gone && let Err(reason) = &answer {
        app.status(reason.clone());
    }
    // The command ran outside the host's lock, which a dialog's own methods take.
    host.with(|h| {
        if let Some(dialog) = h.get_mut::<MojikumiDialog>() {
            if let Err(reason) = &answer {
                dialog.problem = Some(reason.clone());
            }
            dialog.held.answer(answer.map_err(Label::from));
        }
        if gone {
            h.cancel::<MojikumiDialog>(ctx);
        }
    });
}

fn apply(app: &mut VectorcraftApp, request: &Request) -> Result<(), String> {
    let (index, document) =
        app.session.documents().iter().enumerate().find(|(_, st)| st.uid == request.doc).ok_or("that document is no longer open")?;
    if document.reverts != request.reverts {
        return Err(tl!("The document was reverted. Reopen this dialog to continue.").into());
    }
    if document.doc.mojikumi_sets.as_slice() != request.opened.as_slice() {
        return Err(tl!("The document's Mojikumi sets changed. Reopen this dialog to continue.").into());
    }
    if app.session.active().is_none_or(|st| st.uid != request.doc) {
        app.run("document.activate", json!({ "index": index }))?;
    }
    app.run(COMMAND, json!({ "sets": request.drafts })).map(|_| ())
}

#[cfg(test)]
mod tests;
