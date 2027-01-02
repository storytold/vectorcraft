//! Type → Compare Fonts…: the two to six fonts to set the selected text in, side by side on the
//! canvas. Each row picks a family and a style, or Match Text, which leaves every character in its
//! own style or the closest one the family has. Compare starts the comparison
//! ([`crate::canvas::font_comparison`]); nothing in the document changes until a font is kept there.
//!
//! The dialog starts with the two most recently used available families, skipping the family of the
//! text's first characters and filling any remaining slots from the font list.
//!
//! Field: `fonts` (2 to 6 of `{font, style?}`, as `text.compareFonts` takes them).

use std::sync::Arc;

use craft::behavior::IconId;
use craft::font_manager::picker::{FamilySet, FontFilters, FontPicker, FontPickerSettings};
use craft::ui::buttons::{Button, IconButton};
use craft::ui::contract::{Bind, Entry, Politeness, Props as _, Show as _, ShowContainer as _, announce};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, FieldRefusal, StackDialog, dialog_id};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::Row;
use craft::ui::patterns::form_dialogs::FormDialog;
use craft::ui::pickers::Select;
use craft::ui::runtime::focus::FocusRequest;
use egui::{Context, Ui};
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::cmd::comparefonts::{FONTS, FontChoice, check_text, selected_text};
use vectorcraft_text::FontDb;

use crate::VectorcraftApp;
use crate::canvas::font_comparison;
use crate::font_library::LibraryFonts;
use crate::font_menu::{picker_settings, sample_text, store_picker_settings};

/// The command that opens the dialog; the dialog's key.
pub(crate) const CMD: &str = "type.compareFonts";

/// The fonts the dialog edits.
#[derive(Clone, Debug, Default, PartialEq)]
struct CompareValues {
    fonts: Vec<FontChoice>,
}

impl CompareValues {
    /// Why these fonts can't be compared; `None` when they can.
    fn problem(&self) -> Option<&'static str> {
        if !FONTS.contains(&self.fonts.len()) {
            return Some(tl!("Choose 2 to 6 fonts to compare"));
        }
        let mut seen = Vec::new();
        for font in &self.fonts {
            let Ok(choice) = FontChoice::parse(&font_param(font), CMD) else {
                return Some(tl!("Choose available fonts and styles"));
            };
            if seen.contains(&choice) {
                return Some(tl!("Choose each font and style once"));
            }
            seen.push(choice);
        }
        None
    }

    /// The `fonts` param of `text.compareFonts`.
    fn param(&self) -> Value {
        self.fonts.iter().map(font_param).collect()
    }
}

fn font_param(font: &FontChoice) -> Value {
    match &font.style {
        Some(style) => json!({"font": font.font, "style": style}),
        None => json!({"font": font.font}),
    }
}

/// Offers each available family once, with recent families first and the text's own family last.
fn offered(recent: &[String], menu: &[String], current: &str) -> Vec<String> {
    let resolve = |font: &str| FontChoice::parse(&json!({"font": font}), CMD).ok().map(|choice| choice.font);
    let current = resolve(current);
    let mut seen = std::collections::HashSet::new();
    seen.extend(current.iter().map(|font| font.to_lowercase()));
    let mut families: Vec<String> =
        recent.iter().filter_map(|font| resolve(font)).chain(menu.iter().cloned()).filter(|font| seen.insert(font.to_lowercase())).collect();
    families.extend(current);
    families
}

/// Opens the dialog for the one selected text object.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    if let Some(reason) = font_comparison::unavailable(app) {
        return Err(reason.to_owned());
    }
    let id = selected_text(&app.session).ok_or(tl!("Select one text object to compare fonts"))?;
    check_text(&app.session, id).map_err(|e| e.to_string())?;
    let st = app.session.active().ok_or(tl!("No document is open"))?;
    let document = (st.uid, st.reverts);
    let current = match st.doc.node(id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => t.first_style().font_family,
        _ => return Err(tl!("Select one text object to compare fonts").to_owned()),
    };
    let offered = offered(app.recent_fonts(), &FontDb::global().menu_family_list(), &current);
    let font = picker_settings(app);
    let mut dialog = CompareFontsDialog {
        id: dialog_id(CMD),
        open: true,
        values: CompareValues::default(),
        document,
        text: id,
        offered,
        sample: sample_text(app),
        font_stored: font.clone(),
        font,
        filters: FontFilters::default(),
        library: crate::font_library::fonts(app),
    };
    for _ in 0..*FONTS.start() {
        add_font(&mut dialog.values, &dialog.offered);
    }
    let dialogs = app.dialogs().ok_or(tl!("No window is open"))?;
    dialogs.with(|host| host.open(dialog));
    Ok(json!({"dialog": CMD}))
}

/// Adds the first family of `offered` still available that `v` does not hold, or, once it holds them
/// all, their first style it does not hold.
fn add_font(v: &mut CompareValues, offered: &[String]) {
    let added = next_font(v, offered);
    v.fonts.extend(added);
}

fn next_font(v: &CompareValues, offered: &[String]) -> Option<FontChoice> {
    let family = offered.iter().find(|f| v.fonts.iter().all(|held| held.font != **f) && FontDb::global().has_family(f));
    match family {
        Some(font) => Some(FontChoice { font: font.clone(), style: None }),
        None => offered
            .iter()
            .filter(|f| FontDb::global().composite_font(f).is_none())
            .flat_map(|f| FontDb::global().styles(f).into_iter().map(|style| FontChoice { font: f.clone(), style: Some(style) }))
            .find(|font| !v.fonts.contains(font)),
    }
}

/// Holds the fonts the user chooses to compare.
struct CompareFontsDialog {
    id: DialogId,
    open: bool,
    values: CompareValues,
    /// The document it was opened on: its uid and how many times it was reverted.
    document: (u64, u64),
    /// The text to compare fonts on.
    text: NodeId,
    /// The families Add Font takes the next font from.
    offered: Vec<String>,
    /// The words of the text the font list samples.
    sample: Option<String>,
    /// The font list's settings, and as the app holds them.
    font: FontPickerSettings,
    font_stored: FontPickerSettings,
    filters: FontFilters,
    /// The user's font library, whose filters the font list offers. [`pump`] keeps it current.
    library: Arc<LibraryFonts>,
}

struct CompareAnswer {
    values: CompareValues,
    document: (u64, u64),
    text: NodeId,
}

impl CompareFontsDialog {
    fn answer(&self, values: CompareValues) -> CompareAnswer {
        CompareAnswer { values, document: self.document, text: self.text }
    }

    /// The font list's settings as (the app's, the list's) when the list changed them since the last
    /// call.
    fn font_change(&mut self) -> Option<(FontPickerSettings, FontPickerSettings)> {
        if self.font == self.font_stored {
            return None;
        }
        let before = std::mem::replace(&mut self.font_stored, self.font.clone());
        Some((before, self.font.clone()))
    }
}

/// What the font lists of the rows share.
struct Lists<'a> {
    settings: &'a mut FontPickerSettings,
    filters: &'a mut FontFilters,
    sets: &'a [FamilySet<'a>],
    sample: Option<&'a str>,
}

/// Row `n` of the dialog: the family and style of `font`. True when its Remove was pressed.
fn font_row(ui: &mut Ui, n: usize, font: &mut FontChoice, lists: &mut Lists<'_>, removable: bool) -> bool {
    let db = FontDb::global();
    let number = n.to_string();
    let name = crate::i18n::fmt(tl!("Font {n}"), &[("n", &number)]);
    let mut remove = false;
    Field::new(name.clone()).id_salt(("compare-font", n)).show(ui, |ui, _| {
        Row::new().show(ui, |ui, _| {
            let mut picker = FontPicker::new(name.clone(), Bind::given(font.font.clone()), db.catalog())
                .settings(Bind::bound(&mut *lists.settings))
                .filters(Bind::bound(&mut *lists.filters))
                .sets(lists.sets)
                .properties(true);
            if let Some(sample) = lists.sample {
                picker = picker.preview_text(sample);
            }
            let picked = picker.show(ui);
            if let Some(family) = picked.picked {
                // A family's own row reports the first style, which here is no choice of a style.
                let style = picked.picked_style.filter(|style| db.styles(&family).first() != Some(style));
                *font = FontChoice { font: family, style };
            }
            let mut styles = vec![Entry::new(None, tl!("Match Text"))];
            // A composite font has no styles of its own.
            let composite = db.composite_font(&font.font).is_some();
            if !composite {
                styles.extend(db.styles(&font.font).into_iter().map(|style| Entry::new(Some(style.clone()), style)));
            }
            let label = crate::i18n::fmt(tl!("Font {n} Style"), &[("n", &number)]);
            let select = Select::new(label, Bind::given(font.style.clone()), &styles).enabled(!composite);
            if let Some(style) = select.show(ui).events.committed().cloned() {
                font.style = style;
            }
            let label = crate::i18n::fmt(tl!("Remove Font {n}"), &[("n", &number)]);
            remove = IconButton::new(IconId::new("trash-2")).label(label.clone()).tooltip(label).enabled(removable).show(ui).clicked();
        });
    });
    remove
}

/// The rows of the dialog, and Add Font under them.
fn body(ui: &mut Ui, v: &mut CompareValues, offered: &[String], lists: &mut Lists<'_>) {
    let count = v.fonts.len();
    let removable = v.fonts.len() > *FONTS.start();
    let mut remove = None;
    for (i, font) in v.fonts.iter_mut().enumerate() {
        if font_row(ui, i + 1, font, lists, removable) {
            remove = Some(i);
        }
    }
    if let Some(i) = remove {
        v.fonts.remove(i);
    }
    Row::new().show(ui, |ui, _| {
        let added = (v.fonts.len() < *FONTS.end()).then(|| next_font(v, offered)).flatten();
        let mut add = Button::new(tl!("Add Font")).enabled(added.is_some());
        if remove.is_some() && added.is_some() {
            add = add.request_focus(FocusRequest::Take);
        }
        if add.show(ui).clicked() {
            v.fonts.extend(added);
        }
    });
    if v.fonts.len() != count {
        let count = v.fonts.len().to_string();
        announce(ui.ctx(), crate::i18n::fmt(tl!("{count} fonts selected for comparison"), &[("count", &count)]), Politeness::Polite);
    }
}

impl StackDialog for CompareFontsDialog {
    type Result = CompareAnswer;

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(CMD)
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<CompareAnswer>> {
        let problem = self.values.problem();
        let CompareFontsDialog { open, values, offered, sample, font, filters, library, .. } = self;
        let sets: Vec<_> = library.family_sets().collect();
        let mut form = FormDialog::new(tl!("Compare Fonts"), Bind::bound(values)).opened(Bind::bound(open)).ok_label(tl!("Compare"));
        if let Some(reason) = problem {
            form = form.ok_reason(reason);
        }
        let shown = form.show(ui, |ui, _, v| {
            let mut lists = Lists { settings: &mut *font, filters: &mut *filters, sets: &sets, sample: sample.as_deref() };
            FieldGroup::new(tl!("Fonts")).show(ui, |ui, _| body(ui, v, offered, &mut lists));
            v.problem().is_none()
        });
        match (shown.accepted, shown.closed) {
            (Some(values), _) => Some(DialogResult::Ok(self.answer(values))),
            (None, Some(_)) => Some(DialogResult::Cancel),
            (None, None) => None,
        }
    }

    fn confirm(&mut self, _: &Context) -> Option<CompareAnswer> {
        self.values.problem().is_none().then(|| self.answer(self.values.clone()))
    }

    fn json_fields(&self) -> Option<Value> {
        Some(json!({"fonts": self.values.param()}))
    }

    fn set_json_field(&mut self, _: &Context, field: &str, value: Value) -> Result<(), String> {
        if field != "fonts" {
            return Err(FieldRefusal::Unknown.message(field));
        }
        let fonts = value.as_array().and_then(|list| list.iter().map(|entry| FontChoice::parse(entry, CMD).ok()).collect::<Option<Vec<_>>>());
        let values = fonts.map(|fonts| CompareValues { fonts }).filter(|values| values.problem().is_none());
        self.values = values.ok_or_else(|| FieldRefusal::Rejects(&value).message(field))?;
        Ok(())
    }
}

/// Saves picker settings and starts the confirmed comparison on its original document.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &Context) {
    let Some(dialogs) = app.dialogs() else { return };
    if let Some(reason) = font_comparison::unavailable(app) {
        let closed = dialogs.with(|host| {
            let closed = host.cancel_by_id(ctx, dialog_id(CMD));
            let confirmed = matches!(host.take::<CompareFontsDialog>(), Some(DialogResult::Ok(_)));
            closed || confirmed
        });
        if closed {
            app.status(reason);
            announce(ctx, tl!(reason), Politeness::Polite);
        }
        return;
    }
    let library = app.font_library.current();
    let changed = dialogs.with(|host| {
        let dialog = host.get_mut_by_id::<CompareFontsDialog>(dialog_id(CMD))?;
        if !Arc::ptr_eq(&dialog.library, library) {
            dialog.library = Arc::clone(library);
            library.keep_known_sets(&mut dialog.filters.sets);
            ctx.request_repaint();
        }
        dialog.font_change()
    });
    if let Some((before, after)) = changed {
        store_picker_settings(app, &before, after);
    }
    let Some(DialogResult::Ok(CompareAnswer { values, document, text })) = dialogs.with(|host| host.take::<CompareFontsDialog>()) else { return };
    let started = if app.session.active().is_some_and(|st| (st.uid, st.reverts) == document) {
        font_comparison::start(app, &json!({"id": text.0, "fonts": values.param()})).map(drop)
    } else {
        Err("Compare Fonts works on the document it was opened on".to_owned())
    };
    if let Err(e) = started {
        announce(ctx, crate::i18n::reason(&e), Politeness::Polite);
        app.status(e);
    }
    ctx.request_repaint();
}

#[cfg(test)]
mod tests;
