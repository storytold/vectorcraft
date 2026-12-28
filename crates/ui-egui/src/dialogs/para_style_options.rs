//! Paragraph Style Options fields shared by editing and creating a paragraph style: General, Basic
//! Paragraph Formats (alignment, direction, indents and spacing), Tabs (the style's tab stops), Composition
//! (composer and Roman Hanging Punctuation), Hyphenation, Justification and East Asian Composition
//! Settings (Bunri-Kinshi and Korean Line Break Anywhere), as the tabs of a hosted properties dialog.
//! The character attributes the style gives its paragraphs' characters have the character formatting tabs
//! of [`super::char_style_options`].
//!
//! Each field is unset (empty, absent, or a checkbox in its unset state) or set, and an unset field leaves
//! its attribute out of the style. Distances are shown and typed in the General unit and kept in
//! points. The Hyphenation and Justification options are one attribute each (`hyphenation`,
//! `justification`): when any of their fields is set, a field left empty takes its default value.
//! The `tabs` field is unset (absent) or a list of stops, an empty list included, and is the `tabs`
//! attribute. A field still as it opened keeps the style's stored value as it is.
//!
//! Behavior reference (public documentation):
//! <https://helpx.adobe.com/illustrator/using/character-paragraph-styles.html>.

use std::sync::Arc;
use vectorcraft_ui_dialogs::para_style_options::{
    COLUMNS, COUNTS, DISTANCES, JUSTIFY_VALUES, ROWS, SINGLE_LINE_COMPOSERS, SINGLE_WORD_VALUES, TAB_ALIGNS, caption, label_of, needs_single_line,
    stop_field, stop_position,
};
pub(crate) use vectorcraft_ui_dialogs::para_style_options::{Opening, edited_style};

use craft::ui::buttons::Button;
use craft::ui::contract::{Props as _, Show as _, ShowContainer as _, clicked};
use craft::ui::layout_components::Row;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedPropertiesDialog, Param, ParamKind, PropertiesTab, PropertyRow};
use craft::ui::runtime::env::Label;
use serde_json::{Value, json};
use vectorcraft_doc::text::DEFAULT_TAB_INTERVAL;
use vectorcraft_doc::{TabAlign, TabStop, Unit};
use vectorcraft_engine::cmd::textstyles::{NORMAL_PARA, StyleAttrs};

use super::char_style_options;
use super::char_style_options::{Refusals, general_rows, pump_in_opening_document, rows, select, style_dialog, text, tri_state, value_of};
use crate::VectorcraftApp;

pub const KIND: &str = "paraStyleOptions";

/// The ids of General and the paragraph sections, in the order the tabs show them.
const SECTIONS: [&str; 7] = ["general", "basic", "tabs", "composition", "hyphenation", "justification", "eastAsian"];
/// The fields that edit the selected tab stop, with the `tabs` entry key each one shows.
const TAB_EDITORS: [(&str, &str); 4] =
    [("__tabAlign", "align"), ("__tabPosition", "position"), ("__tabLeader", "leader"), ("__tabAlignOn", "alignOn")];

/// Whether the first selected text is vertical type, where the Tabs section names a stop's
/// position Y and its Left and Right alignments Top and Bottom.
pub(crate) fn vertical_text(app: &VectorcraftApp) -> bool {
    crate::panels::character::first_selected_text(app).is_some_and(|t| t.vertical)
}

/// The `tabs` entries of `fields` (none while unset), the selected one's index (`__tabSel`, at most the
/// last) and the index of the one edited last (`__tabEdited`).
fn tab_rows(fields: &DialogFields) -> (Vec<Value>, usize, Option<usize>) {
    let rows: Vec<Value> = fields.get("tabs").map(value_of).as_ref().and_then(Value::as_array).cloned().unwrap_or_default();
    let sel = fields.text("__tabSel").and_then(|s| s.parse::<usize>().ok()).unwrap_or(0).min(rows.len().saturating_sub(1));
    (rows, sel, fields.int("__tabEdited").and_then(|i| usize::try_from(i).ok()))
}

/// Writes the stops and the selected one. The editors are seeded again from the selected stop at the
/// next draw of the Tabs row.
fn put_tabs(fields: &mut DialogFields, rows: Vec<Value>, sel: usize) {
    fields.set("tabs", FieldValue::Json(Value::Array(rows)));
    fields.set("__tabSel", FieldValue::Text(sel.to_string()));
    fields.remove("__tabShown");
}

/// The position (pt) Add gives a new stop among `rows`: half an inch past the furthest stop that
/// reads, half an inch when none does, and at most 100000 pt. `None` while the list holds 256 stops
/// or when a stop already sits at that position.
fn new_tab_position(rows: &[Value], unit: Unit) -> Option<f64> {
    if rows.len() >= TabStop::MAX_STOPS {
        return None;
    }
    let positions: Vec<f64> = rows.iter().filter_map(|r| stop_position(r, unit)).collect();
    let furthest = positions.iter().copied().filter(|pt| (0.0..=TabStop::MAX_POSITION).contains(pt)).reduce(f64::max);
    let position = furthest.map_or(DEFAULT_TAB_INTERVAL, |pt| pt + DEFAULT_TAB_INTERVAL).min(TabStop::MAX_POSITION);
    (!positions.iter().any(|pt| (pt - position).abs() < 1e-6)).then_some(position)
}

/// Add in Tabs: a left stop at [`new_tab_position`], which becomes the selected and last edited stop.
/// Nothing when that gives no position.
pub(crate) fn add_tab(fields: &mut DialogFields, unit: Unit) {
    let (mut rows, _, _) = tab_rows(fields);
    let Some(position) = new_tab_position(&rows, unit) else { return };
    rows.push(stop_field(&TabStop { position, align: TabAlign::Left, leader: String::new(), align_on: '.' }, unit));
    let at = rows.len() - 1;
    put_tabs(fields, rows, at);
    fields.set("__tabEdited", FieldValue::Int(at as i64));
}

/// Delete Tab in Tabs: remove the selected stop; the next one (or the last) becomes selected.
pub(crate) fn delete_tab(fields: &mut DialogFields) {
    let (mut rows, sel, edited) = tab_rows(fields);
    if sel >= rows.len() {
        return;
    }
    rows.remove(sel);
    match edited {
        Some(e) if e == sel => {
            fields.remove("__tabEdited");
        }
        Some(e) if e > sel => fields.set("__tabEdited", FieldValue::Int(e as i64 - 1)),
        _ => {}
    }
    let at = sel.min(rows.len().saturating_sub(1));
    put_tabs(fields, rows, at);
}

/// Clear All Tabs in Tabs: an empty list of stops, which the style then sets.
pub(crate) fn clear_tabs(fields: &mut DialogFields) {
    put_tabs(fields, vec![], 0);
    fields.remove("__tabEdited");
}

/// Copies what the editors show into the selected stop when they were seeded from it.
fn sync_editors(fields: &mut DialogFields) {
    let (mut rows, sel, _) = tab_rows(fields);
    if fields.int("__tabShown") != i64::try_from(sel).ok() {
        return;
    }
    let Some(stop) = rows.get_mut(sel).and_then(Value::as_object_mut) else { return };
    let mut changed = false;
    for (field, key) in TAB_EDITORS {
        let typed = fields.text(field).unwrap_or_default();
        if stop.get(key).and_then(Value::as_str).unwrap_or_default() != typed {
            stop.insert(key.into(), json!(typed));
            changed = true;
        }
    }
    if changed {
        fields.set("tabs", FieldValue::Json(Value::Array(rows)));
        fields.set("__tabEdited", FieldValue::Int(sel as i64));
    }
}

/// Shows the selected stop in the editors, writing only what differs so a settled pass edits nothing.
fn seed_editors(fields: &mut DialogFields) {
    let (rows, sel, _) = tab_rows(fields);
    for (field, key) in TAB_EDITORS {
        let shown = rows.get(sel).and_then(|r| r.get(key)).and_then(Value::as_str).unwrap_or_default();
        if fields.text(field).unwrap_or_default() != shown {
            fields.set(field, FieldValue::Text(shown.into()));
        }
    }
    let selected = sel.to_string();
    if !rows.is_empty() && fields.text("__tabSel") != Some(selected.as_str()) {
        fields.set("__tabSel", FieldValue::Text(selected));
    }
    let shown = i64::try_from(sel).ok().filter(|_| sel < rows.len());
    if fields.int("__tabShown") != shown {
        match shown {
            Some(at) => fields.set("__tabShown", FieldValue::Int(at)),
            None => {
                fields.remove("__tabShown");
            }
        }
    }
}

/// The Add, Delete Tab and Clear All Tabs buttons, which also keep the editors and the stop they edit in step.
fn tabs_buttons(unit: Unit) -> Param {
    Param::custom("tabs", tl!("Tabs"), move |ui, fields, _| {
        sync_editors(fields);
        let (rows, _, _) = tab_rows(fields);
        let can_add = new_tab_position(&rows, unit).is_some();
        let (mut add, mut delete, mut clear) = (false, false, false);
        // Wrap against the form's offered width rather than measuring an intrinsic-width
        // strip that may be clipped by the property group on small screens.
        let line = Row::new().fill_width().wrap(true).show(ui, |ui, _| {
            add = clicked(&Button::new(tl!("Add")).enabled(can_add).show(ui));
            delete = clicked(&Button::new(tl!("Delete Tab")).enabled(!rows.is_empty()).show(ui));
            clear = clicked(&Button::new(tl!("Clear All Tabs")).enabled(!rows.is_empty()).show(ui));
        });
        if add {
            add_tab(fields, unit);
        } else if delete {
            delete_tab(fields);
        } else if clear {
            clear_tabs(fields);
        }
        seed_editors(fields);
        line.output
    })
    .companions(["__tabSel", "__tabEdited", "__tabShown", "__tabAlign", "__tabPosition", "__tabLeader", "__tabAlignOn"])
}

fn tabs_rows(fields: &DialogFields, o: &Opening) -> Vec<PropertyRow> {
    let aligns: Vec<(String, Label)> =
        TAB_ALIGNS.iter().map(|(a, key)| ((*key).to_string(), crate::panels::tabs::align_name(*a, o.vertical).into())).collect();
    let (stops, _, _) = tab_rows(fields);
    let listed: Vec<(String, Label)> = stops
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let name = r
                .get("align")
                .and_then(Value::as_str)
                .and_then(|key| TAB_ALIGNS.iter().find(|(_, k)| *k == key))
                .map_or("", |(a, _)| crate::panels::tabs::align_name(*a, o.vertical));
            let mut line = format!("{}    {name}", r.get("position").and_then(Value::as_str).unwrap_or_default());
            if let Some(leader) = r.get("leader").and_then(Value::as_str).filter(|l| !l.is_empty()) {
                line += &format!("    {leader}");
            }
            (i.to_string(), line.into())
        })
        .collect();
    rows(vec![
        Param::new("__tabAlign", tl!("Alignment:"), ParamKind::choice(aligns, None)),
        text("__tabPosition", if o.vertical { tl!("Y:") } else { tl!("X:") }),
        text("__tabLeader", tl!("Leader:")),
        text("__tabAlignOn", tl!("Align On:")).enabled_when("__tabAlign", FieldValue::Text("decimal".into())),
        tabs_buttons(o.unit),
        Param::new("__tabSel", tl!("Tab Stops"), ParamKind::choice(listed, None)),
    ])
}

fn basic_rows() -> Vec<PropertyRow> {
    let alignments: Vec<(&'static str, &'static str)> = std::iter::once(("Auto", tl!("Auto")))
        .chain(JUSTIFY_VALUES[1..].iter().copied().zip(crate::panels::paragraph::ALIGNMENTS.iter().map(|(_, _, label, _)| tl!(*label))))
        .collect();
    let directions = [("auto", tl!("Auto")), ("leftToRight", tl!("Left to Right")), ("rightToLeft", tl!("Right to Left"))];
    let mut params = vec![select("justify", tl!("Alignment:"), &alignments), select("direction", tl!("Direction:"), &directions)];
    params.extend(DISTANCES.iter().map(|key| text(*key, label_of(key))));
    rows(params)
}

fn composition_rows() -> Vec<PropertyRow> {
    let composers = [
        ("singleLine", tl!("Middle Eastern & South Asian Single-line Composer")),
        ("everyLine", tl!("Middle Eastern & South Asian Every-line Composer")),
        ("balanced", tl!("Middle Eastern & South Asian Balanced Composer")),
        ("standardSingleLine", tl!("Standard Single-line Composer")),
        ("standardEveryLine", tl!("Standard Every-line Composer")),
        ("standardBalanced", tl!("Standard Balanced Composer")),
    ];
    rows(vec![select("composer", tl!("Composition"), &composers), tri_state("roman_hanging", tl!("Roman Hanging Punctuation"))])
}

/// The Hyphenation options take input as [`field_enabled`] says: Hyphenation Zone applies only
/// with a single-line composer, so it is disabled while Composition holds another one.
fn hyphenation_rows(fields: &DialogFields) -> Vec<PropertyRow> {
    let on = FieldValue::Bool(true);
    let composer_set = fields.text("composer").is_some_and(|composer| !composer.is_empty());
    let gate = |key: &str, param: Param| {
        let param = param.enabled_when("hyphenate", on.clone());
        if needs_single_line(key) && composer_set { param.and_enabled_when_in("composer", SINGLE_LINE_COMPOSERS) } else { param }
    };
    let mut params = vec![tri_state("hyphenate", tl!("Hyphenation"))];
    params.extend(COUNTS.iter().map(|(key, _, _)| gate(key, text(*key, label_of(key)))));
    params.push(gate("hyphenation_zone", text("hyphenation_zone", label_of("hyphenation_zone"))));
    params.push(gate("hyphenate_capitalized", tri_state("hyphenate_capitalized", tl!("Hyphenate Capitalized Words"))));
    rows(params)
}

fn justification_rows() -> Vec<PropertyRow> {
    let mut params = vec![];
    for (prefix, _, _) in ROWS {
        let row_label = label_of(prefix);
        for column in COLUMNS {
            params.push(text(format!("{prefix}_{column}"), format!("{} {}", caption(row_label), column_name(column))));
        }
    }
    params.push(text("auto_leading", label_of("auto_leading")));
    let choices: Vec<(&'static str, &'static str)> =
        SINGLE_WORD_VALUES.into_iter().zip([tl!("Full Justify"), tl!("Align left"), tl!("Align center"), tl!("Align right")]).collect();
    params.push(select("single_word", tl!("Single Word Justification:"), &choices));
    rows(params)
}

fn east_asian_rows() -> Vec<PropertyRow> {
    vec![
        PropertyRow::field(tri_state("bunri_kinshi", tl!("Bunri-Kinshi"))),
        PropertyRow::heading(tl!("Korean Composition Settings")),
        PropertyRow::field(tri_state("korean_line_break_anywhere", tl!("Korean Line Break Anywhere"))),
    ]
}

/// The heading of a spacing column, for the accessible name of its field.
fn column_name(column: &str) -> &'static str {
    match column {
        "min" => tl!("Minimum"),
        "desired" => tl!("Desired"),
        _ => tl!("Maximum"),
    }
}

/// The tabs of Paragraph Style Options and New Paragraph Style over the dialog's current values: General, Basic and
/// Advanced Character Formats, the paragraph sections, Character Color and OpenType Features. Every tab but General
/// has a Reset Panel.
pub(crate) fn tabs(fields: &DialogFields, opening: &Opening) -> Vec<PropertiesTab> {
    let titles = [
        tl!("General"),
        tl!("Basic Paragraph Formats"),
        tl!("Tabs"),
        tl!("Composition"),
        tl!("Hyphenation"),
        tl!("Justification"),
        tl!("East Asian Composition Settings"),
    ];
    let attributes = edited_style(fields, opening).map(|style| style.chars.into_iter().chain(style.attrs));
    let bodies = [
        general_rows(attributes, opening.style == NORMAL_PARA),
        basic_rows(),
        tabs_rows(fields, opening),
        composition_rows(),
        hyphenation_rows(fields),
        justification_rows(),
        east_asian_rows(),
    ];
    let mut paragraph = SECTIONS.into_iter().zip(titles).zip(bodies).map(|((id, title), rows)| {
        let tab = PropertiesTab::new(title, rows).key(id);
        if id == "general" { tab } else { tab.resettable() }
    });
    let [basic, advanced, color, opentype] = char_style_options::character_tabs(&opening.chars);
    paragraph.next().into_iter().chain([basic, advanced]).chain(paragraph).chain([color, opentype]).collect()
}

/// The dialog of style `name` over `opening`, which `title` heads, kept open by a held OK.
pub(crate) fn hosted(key: &'static str, title: &'static str, opening: &Arc<Opening>, name: &str) -> HostedPropertiesDialog {
    let rows_of = Arc::clone(opening);
    HostedPropertiesDialog::new(key, opening.fields(name), move |values| {
        let now = values.value().cloned().unwrap_or_else(DialogFields::new);
        craft::ui::patterns::form_dialogs::PropertiesDialog::new(key, title, tabs(&now, &rows_of), values)
            .tab_layout(craft::ui::patterns::form_dialogs::TabLayout::List)
    })
    .held_ok()
}

/// The open Paragraph Style Options dialog.
pub(crate) struct ParaStyleOptions {
    inner: HostedPropertiesDialog,
    opening: Arc<Opening>,
    /// The opening document's uid and revert count.
    document: (u64, u64),
}

impl ParaStyleOptions {
    /// The style's attributes as the dialog's values set them, or why they are refused.
    pub(crate) fn edited(&self) -> Result<StyleAttrs, String> {
        edited_style(self.inner.fields(), &self.opening)
    }

    /// The parameters of `paraStyle.edit`. The character attributes are left out while they are as the dialog opened
    /// with them, which keeps the style's own without a check.
    fn command(&self, style: StyleAttrs) -> Value {
        let to = self.inner.fields().text("name").unwrap_or_default();
        let mut params = json!({"name": self.opening.style, "to": to, "attrs": style.attrs});
        if style.chars != self.opening.chars.attrs {
            params["charAttrs"] = Value::Object(style.chars);
        }
        params
    }
}
style_dialog!(ParaStyleOptions, KIND);

pub fn open(app: &mut VectorcraftApp, name: &str) -> Result<Value, String> {
    crate::panels::character::end_typing(app);
    let unit = app.session.general_unit();
    let state = app.session.active().ok_or("no document open")?;
    let (document, doc) = ((state.uid, state.reverts), &state.doc);
    // [Normal Paragraph Style] has no definition until it is first redefined: it sets nothing.
    let style = match doc.para_styles.iter().find(|s| s.name == name) {
        Some(def) => StyleAttrs { attrs: def.attrs.clone(), chars: def.char_attrs.clone() },
        None if name == NORMAL_PARA => StyleAttrs::default(),
        None => return Err(format!("no style `{name}`")),
    };
    let opening = Arc::new(Opening::new(name, style, doc, unit, vertical_text(app)));
    let dialog = ParaStyleOptions { inner: hosted(KIND, tl!("Paragraph Style Options"), &opening, name).previews(), opening, document };
    app.dialogs().ok_or("no window")?.with(|host| host.open(dialog));
    Ok(json!({"dialog": KIND}))
}

/// Reset Panel: clears the settings of the tab the open Paragraph Style Options or New Paragraph Style
/// dialog shows.
pub fn reset_panel(app: &mut VectorcraftApp) -> Result<Value, String> {
    let dialogs = app.dialogs().ok_or("no dialog open")?;
    let reset = dialogs.with(|host| {
        let options = host.get_mut::<ParaStyleOptions>().map(|d| (KIND, d.hosted_mut().reset_tab()));
        options.or_else(|| {
            let new = host.get_mut::<super::new_text_style::NewTextStyle>().filter(|d| d.para);
            new.map(|d| (super::new_text_style::KIND, d.hosted_mut().reset_tab()))
        })
    });
    match reset {
        Some((kind, true)) => Ok(json!({"dialog": kind})),
        _ => Err("the open dialog has no Reset".into()),
    }
}

/// The dialog's frame work: previews the values, commits at OK, and rolls the preview back at Cancel.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let refusals = Refusals {
        busy: "finish the active edit before applying Paragraph Style Options",
        elsewhere: "switch back to the document where Paragraph Style Options was opened",
        closed: "the document where Paragraph Style Options was opened has closed",
    };
    pump_in_opening_document::<ParaStyleOptions>(
        app,
        |app| app.para_style_preview_mut(),
        |d| (d.document, d.frame()),
        ParaStyleOptions::hosted_mut,
        (tl!("Paragraph Style Options"), "paraStyle.edit"),
        &refusals,
    );
}

#[cfg(test)]
mod tests;
