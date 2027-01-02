//! Character Styles and Paragraph Styles panels (one implementation, two kinds).
//!
//! The framework's [`TextStylesPanel`] draws the list and footer and reports what the user asked for; this
//! module runs it as commands on the document ([`run_action`]) and keeps what each panel highlights
//! ([`StylesPanels`]). Alt on New first asks for the style's name (`ui.newCharStyle`, `ui.newParaStyle`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

// PLAN: the framework import paths below are assumed from the crate names; adjust to the app's re-exports.
use craft::behavior::Selection;
use craft::host::{PickKind, PickRequest};
use craft::text::ui::style_panel::{TextStyleAction, TextStyleKind, TextStyleRow, TextStylesPanel};
use craft::ui::contract::Bind;
use craft::ui::menu::PanelRow;
use craft::ui::runtime::commands::{CommandRef, CommandState, CommandStates};
use egui::Ui;
use serde_json::{Map, Value, json};
use vectorcraft_doc::Document;
use vectorcraft_doc::text::{CharStyle, TypeStyles, UNSTYLED, same_attr};
use vectorcraft_engine::cmd::type_selection::TYPE_SELECTION;
use vectorcraft_engine::cmd::{fileio, textstyles};

use super::character::{at_caret, end_typing, shared_in_type, text_editing, text_style};
use super::memo::Memo;
use super::paragraph::shared_para;
use super::selection_len;
use crate::VectorcraftApp;
use crate::file_asks::{self, Owner};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Char,
    Para,
}

impl Kind {
    fn prefix(self) -> &'static str {
        if self == Kind::Char { "charStyle" } else { "paraStyle" }
    }
    #[cfg(test)]
    fn what(self) -> &'static str {
        if self == Kind::Char { "Character" } else { "Paragraph" }
    }
    /// The framework panel's kind.
    fn panel_kind(self) -> TextStyleKind {
        if self == Kind::Char { TextStyleKind::Character } else { TextStyleKind::Paragraph }
    }
}

/// What the two styles panels keep between frames.
#[derive(Clone, Debug, Default)]
pub(crate) struct StylesPanels {
    pub char: StylesPanel,
    pub para: StylesPanel,
    /// Pending new style highlights: document uid, paragraph-style flag, and name. Each document and style
    /// kind has at most one pending highlight.
    pub made: Vec<(u64, bool, String)>,
}

impl StylesPanels {
    fn of(&mut self, kind: Kind) -> &mut StylesPanel {
        if kind == Kind::Char { &mut self.char } else { &mut self.para }
    }
}

/// One panel's highlight. Names are the stored form: row ids are list positions, rebuilt every pass.
#[derive(Clone, Debug, Default)]
pub(crate) struct StylesPanel {
    /// The uid of the document the highlight was made in.
    document: Option<u64>,
    /// Changes when the panel switches documents, so reopening a document cannot restore its old popup.
    scope_generation: u64,
    /// The highlighted styles, in the order they were picked.
    highlight: Vec<String>,
    /// The selection's lead style.
    lead: Option<String>,
    /// The style a Shift-click extends the highlight from.
    anchor: Option<String>,
    /// The style row the panel scrolls into view the next time it draws.
    reveal: Option<String>,
}

/// The styles highlighted in the panel, in the order they were picked, among the styles `listed`; a
/// highlight made in another document is dropped. A highlight made before the panel first read one (an
/// action from the panel menu before the list drew) is the active document's.
fn highlighted<'a>(app: &'a mut VectorcraftApp, kind: Kind, listed: &[&str]) -> &'a [String] {
    let document = app.session.active().map(|st| st.uid);
    let panel = app.ui.text_styles.of(kind);
    if panel.document.is_some_and(|made| Some(made) != document) {
        *panel = StylesPanel { scope_generation: panel.scope_generation.wrapping_add(1), ..StylesPanel::default() };
    }
    panel.document = document;
    panel.highlight.retain(|n| listed.contains(&n.as_str()));
    &panel.highlight
}

/// Highlights `names` in the panel; the first of them leads.
fn set_highlighted(app: &mut VectorcraftApp, kind: Kind, names: Vec<String>) {
    let panel = app.ui.text_styles.of(kind);
    panel.lead = names.first().cloned();
    panel.anchor = panel.lead.clone();
    panel.highlight = names;
}

/// Highlights the styles the panel just made and scrolls the first one's row into view.
fn highlight_made(app: &mut VectorcraftApp, kind: Kind, names: Vec<String>) {
    let first = names.first().cloned();
    set_highlighted(app, kind, names);
    app.ui.text_styles.of(kind).reveal = first;
}

/// Duplicates the styles `names` (`charStyle.duplicate`, `paraStyle.duplicate`) in one undo step
/// and highlights the copies; none runs nothing.
fn duplicate(app: &mut VectorcraftApp, kind: Kind, names: &[String]) {
    if names.is_empty() {
        return;
    }
    let p = kind.prefix();
    let made = if let [name] = names {
        app.run(&format!("{p}.duplicate"), json!({ "name": name })).map(|r| vec![r])
    } else {
        let commands: Vec<Value> = names.iter().map(|n| json!({ "command": format!("{p}.duplicate"), "params": { "name": n } })).collect();
        let label = if kind == Kind::Char { "New Character Style" } else { "New Paragraph Style" };
        app.run("command.batch", json!({ "label": label, "commands": commands })).map(|r| r["results"].as_array().cloned().unwrap_or_default())
    };
    if let Ok(made) = made {
        highlight_made(app, kind, made.iter().filter_map(|r| r["name"].as_str().map(str::to_string)).collect());
    }
}

type StyleRows = Vec<(String, textstyles::StyleAttrs, u64)>;

struct DisplayRows {
    rows: Vec<TextStyleRow>,
    by_name: HashMap<String, u64>,
}

type DisplayCache = Option<(Weak<StyleRows>, crate::i18n::Lang, Rc<DisplayRows>)>;

/// The list's display data, reused while the document style list and language are unchanged. Each kind keeps one
/// presentation, and a weak reference keeps its source allocation identity from being reused after it is dropped.
fn display_rows(all: &Rc<StyleRows>, kind: Kind) -> Rc<DisplayRows> {
    thread_local! {
        static DISPLAY: RefCell<[DisplayCache; 2]> = const { RefCell::new([None, None]) };
    }
    let language = crate::i18n::current();
    DISPLAY.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entry = &mut cache[kind as usize];
        if let Some((source, lang, rows)) = entry
            && source.as_ptr() == Rc::as_ptr(all)
            && *lang == language
        {
            return rows.clone();
        }
        let mut by_name = HashMap::with_capacity(all.len());
        let rows = all
            .iter()
            .enumerate()
            .map(|(i, style)| {
                by_name.entry(style.0.clone()).or_insert(i as u64);
                TextStyleRow::new(i as u64, super::label_or_name(&style.0, i == 0))
            })
            .collect();
        let display = Rc::new(DisplayRows { rows, by_name });
        *entry = Some((Rc::downgrade(all), language, display.clone()));
        display
    })
}

/// (name, attrs, uses) for every style, Normal first, listed and extracted once per document version.
fn styles(app: &mut VectorcraftApp, kind: Kind) -> Rc<StyleRows> {
    thread_local! {
        static MEMO: RefCell<[Memo<Document, StyleRows>; 2]> = RefCell::new([Memo::default(), Memo::default()]);
    }
    let Some((doc, revision)) = app.session.active().map(|st| (st.doc.clone(), st.revision)) else { return Rc::default() };
    let list = || {
        #[cfg(test)]
        LISTED.with(|n| n.set(n.get() + 1));
        let v = app.session.execute(&format!("{}.list", kind.prefix()), &json!({})).unwrap_or_default();
        v["styles"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|s| {
                        (
                            s["name"].as_str().unwrap_or("").to_string(),
                            textstyles::StyleAttrs {
                                attrs: s["attrs"].as_object().cloned().unwrap_or_default(),
                                chars: s["charAttrs"].as_object().cloned().unwrap_or_default(),
                            },
                            s["uses"].as_u64().unwrap_or(0),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    MEMO.with(|m| m.borrow_mut()[kind as usize].get(&doc, revision, list))
}

#[cfg(test)]
thread_local! {
    /// How many times [`styles`] has run `charStyle.list` or `paraStyle.list` on this thread.
    static LISTED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The style name (`None`: the Normal style) that every character the panel acts on has (paragraph
/// styles: every paragraph), with the Selection tool in every frame of the selected stories;
/// `None` when they differ or no type is selected.
fn current(app: &VectorcraftApp, kind: Kind) -> Option<Option<String>> {
    match kind {
        Kind::Char => shared_in_type(app, |s| s.style_name.clone()),
        Kind::Para => shared_para(app, |p| p.style_name.clone()),
    }
}

/// Whether any character (paragraph styles: paragraph) the panel acts on differs from the
/// attributes of `style` in one of them. Where paragraph styles set character attributes, a
/// character without a character style differs from the Normal style, and a paragraph's characters
/// from the paragraph's style, where they differ from the look their styles give them together.
fn has_overrides(app: &VectorcraftApp, kind: Kind, style: &textstyles::StyleAttrs) -> bool {
    let attrs = &style.attrs;
    let found = std::cell::Cell::new(false);
    let differs = |m: Map<String, Value>| {
        let different = attrs.iter().any(|(k, v)| !same_attr(k, m.get(k), Some(v)));
        found.set(different);
        different
    };
    let layered = |cur: &CharStyle| kind == Kind::Para || cur.style_name.is_none();
    let all = app.session.active().map(|st| TypeStyles::of(&st.doc));
    let char_differs = |cur: &CharStyle| {
        let m = textstyles::char_run_attrs(cur);
        let different =
            attrs.iter().any(|(k, v)| !same_attr(k, m.get(k), Some(v)) && !all.as_ref().is_some_and(|styles| unstyled(styles, None, cur, k)));
        found.set(different);
        different
    };
    let styles = all.as_ref().filter(|styles| styles.holds_chars());
    if let Some(styles) = styles {
        // The looks, with the attributes of them to compare, by the paragraph style and the character
        // style. A paragraph style has those of the Normal one under its own, and the Normal character
        // style those the paragraph's style lays over it too.
        type Look = (Vec<String>, Map<String, Value>);
        let mut looks: HashMap<[Option<String>; 2], Look> = HashMap::new();
        super::character::each_style(app, |_, para, cur, _| {
            if found.get() || !layered(cur) {
                return;
            }
            let (keys, look) = looks.entry([para.style_name.clone(), cur.style_name.clone()]).or_insert_with(|| {
                let (para, name) = (para.style_name.as_deref(), cur.style_name.as_deref());
                let mut keys: Vec<String> = styles.para_attrs(para).keys().cloned().collect();
                if kind == Kind::Char {
                    keys.extend(attrs.keys().cloned());
                }
                (keys, textstyles::char_run_attrs(&styles.layered(para, name)))
            });
            if keys.is_empty() {
                return;
            }
            let m = textstyles::char_run_attrs(cur);
            // The settings of the paragraph style's font mean nothing in another one, and clearing its
            // overrides leaves them as they are there. [Normal Character Style] brings its font back.
            let other_font = kind == Kind::Para && ["font_family", "font_style"].iter().any(|k| m.get(*k) != look.get(*k));
            let skipped = |k: &str| other_font && matches!(k, "fontAxes" | "font_version" | "font_postscript");
            let differs = |k: &str| !same_attr(k, m.get(k), look.get(k)) && !skipped(k) && !styles.char_style_sets(cur, k);
            found.set(keys.iter().any(|k| differs(k) && !unstyled(styles, para.style_name.as_deref(), cur, k)));
        });
    }
    // The shared readers still visit the selection. An empty definition has nothing to compare,
    // and one differing style is enough for the override indicator.
    let same = match kind {
        Kind::Char => shared_in_type(app, |s| found.get() || (!attrs.is_empty() && !(styles.is_some() && layered(s)) && char_differs(s))),
        Kind::Para => shared_para(app, |p| found.get() || (!attrs.is_empty() && differs(textstyles::para_attrs(p)))),
    };
    same != Some(false)
}

/// Does a character with the look `cur`, in a paragraph in style `para`, have the value of attribute
/// `key` that it was made with, or the document's language, where no style sets one?
fn unstyled(styles: &TypeStyles, para: Option<&str>, cur: &CharStyle, key: &str) -> bool {
    UNSTYLED.contains(&key) && styles.unstyled(para, cur.style_name.as_deref(), key, &cur.new_type).is_some_and(|v| v == cur.unstyled_attr(key))
}

/// Parameters targeting the selection: the Type tool's selected characters (paragraph styles: the
/// paragraphs its selection or caret touches), or the selected objects.
fn target(app: &VectorcraftApp, kind: Kind, mut p: Value) -> Value {
    if let Some((id, a, b)) = text_editing(app) {
        p["id"] = json!(id.0);
        p[TYPE_SELECTION] = json!(true);
        if kind == Kind::Para || b > a {
            p["start"] = json!(a);
            p["end"] = json!(b);
        }
    }
    p
}

/// [`target`] for applying a style: after Select All in threaded text, all the text of every
/// frame of the story; with the Selection tool, every frame of the selected stories
/// ([`super::character::selected_stories`]).
fn apply_target(app: &VectorcraftApp, kind: Kind, mut p: Value) -> Value {
    if text_editing(app).is_none() {
        super::character::target_selected_stories(app, &mut p);
        return p;
    }
    match super::character::text_story(app) {
        Some(story) => {
            p["ids"] = json!(story.iter().map(|f| f.0).collect::<Vec<_>>());
            p[TYPE_SELECTION] = json!(true);
            p
        }
        None => target(app, kind, p),
    }
}

/// Open New Character Style (`Kind::Para`: New Paragraph Style) to name a style made from the
/// selected text: `ui.newCharStyle` and `ui.newParaStyle`.
pub(crate) fn open_new(app: &mut VectorcraftApp, kind: Kind) -> Result<Value, String> {
    // A later typing preview must not restore the document from before this capture.
    end_typing(app);
    let t = target(app, kind, json!({}));
    crate::dialogs::new_text_style::open(app, kind == Kind::Para, t)
}

/// Opens `name`'s options: Character Style Options for a character style, Paragraph Style Options
/// for a paragraph style.
fn open_style_options(app: &mut VectorcraftApp, kind: Kind, name: &str) {
    let command = if kind == Kind::Char { "ui.charStyleOptions" } else { "ui.paraStyleOptions" };
    app.run(command, json!({ "name": name })).ok();
}

/// Takes the style a New style dialog made for this kind's panel on its own document, and drops the entries of
/// documents that have closed.
fn take_made(app: &mut VectorcraftApp, kind: Kind) -> Option<String> {
    app.ui.text_styles.made.retain(|(uid, _, _)| app.session.documents().iter().any(|doc| doc.uid == *uid));
    let index = app
        .ui
        .text_styles
        .made
        .iter()
        .position(|(uid, para, _)| *para == (kind == Kind::Para) && app.session.active().is_some_and(|doc| doc.uid == *uid))?;
    Some(app.ui.text_styles.made.remove(index).2)
}

/// The style list and its footer: the framework panel over this document's styles. Shift-click and Cmd/Ctrl-click
/// highlight several styles without touching the text; the footer's Delete deletes every highlighted style but
/// the Normal style.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui, kind: Kind) {
    let all = styles(app, kind);
    let display = display_rows(&all, kind);
    let listed: Vec<&str> = all.iter().map(|s| s.0.as_str()).collect();
    let id_of = |name: &str| display.by_name.get(name).copied();
    // Drops a highlight made in another document before the made style replaces it.
    highlighted(app, kind, &listed);
    if let Some(name) = take_made(app, kind) {
        highlight_made(app, kind, vec![name]);
        highlighted(app, kind, &listed);
    }
    let panel = app.ui.text_styles.of(kind);
    let reveal = super::take_request(ui, &mut panel.reveal);
    let scope = (panel.document, panel.scope_generation);
    let mut sel = Selection::new(
        panel.highlight.iter().filter_map(|n| id_of(n)).collect(),
        panel.lead.as_deref().and_then(id_of),
        panel.anchor.as_deref().and_then(id_of),
    );
    let cur_id = current(app, kind).and_then(|n| match n {
        None => Some(0),
        Some(n) => id_of(&n),
    });
    let overridden = cur_id.and_then(|i| all.get(i as usize)).is_some_and(|s| has_overrides(app, kind, &s.1));
    let label = if kind == Kind::Char { tl!("Character Styles") } else { tl!("Paragraph Styles") };
    let mut list = TextStylesPanel::new(label, kind.panel_kind(), &display.rows, Bind::bound(&mut sel))
        .current(cur_id, overridden)
        .target(text_style(app).is_some() || selection_len(app) > 0)
        // A character style has nothing to apply to at a bare caret; the panel then reports a status instead.
        .text_selected(text_editing(app).is_none_or(|range| !at_caret(app, range)))
        // [Normal Character Style] takes Style Options, Duplicate and Redefine, as [Normal Paragraph Style] does.
        .base_character_style(true)
        .highlighting(true);
    if let Some(id) = reveal.as_deref().and_then(id_of) {
        list = list.reveal(id);
    }
    // The framework's row menu and footer drag use list indices that are local to this document.
    let out = ui.push_id(("text-styles-document", kind.panel_kind(), scope), |ui| list.show(ui)).inner;
    let name_of = |id: &u64| listed.get(*id as usize).copied();
    let panel = app.ui.text_styles.of(kind);
    if panel.highlight.iter().map(String::as_str).ne(sel.items.iter().filter_map(name_of)) {
        panel.highlight = sel.items.iter().filter_map(name_of).map(str::to_owned).collect();
    }
    let lead = sel.lead.as_ref().and_then(name_of);
    if panel.lead.as_deref() != lead {
        panel.lead = lead.map(str::to_owned);
    }
    let anchor = sel.anchor.as_ref().and_then(name_of);
    if panel.anchor.as_deref() != anchor {
        panel.anchor = anchor.map(str::to_owned);
    }
    if let Some(msg) = out.status {
        app.status(msg.text.as_str());
    }
    if let Some(action) = out.action {
        run_action(app, kind, action);
    }
}

/// Runs what a styles panel asked for on the document.
pub(crate) fn run_action(app: &mut VectorcraftApp, kind: Kind, action: TextStyleAction) {
    let all = styles(app, kind);
    let listed: Vec<&str> = all.iter().map(|s| s.0.as_str()).collect();
    let name = |id: u64| listed.get(id as usize).map(|n| n.to_string());
    let normal = listed.first().map(|n| n.to_string()).unwrap_or_default();
    let current_name = current(app, kind).map(|n| n.unwrap_or_else(|| normal.clone()));
    let p = kind.prefix();
    // The highlighted styles in list order, with or without Normal.
    let marked = |app: &mut VectorcraftApp, with_normal: bool| -> Vec<String> {
        let picked = highlighted(app, kind, &listed);
        listed.iter().enumerate().filter(|(i, n)| (with_normal || *i != 0) && picked.iter().any(|s| s == *n)).map(|(_, n)| n.to_string()).collect()
    };
    match action {
        TextStyleAction::Apply { id, clear_overrides, .. } => {
            if let Some(n) = name(id) {
                app.run(&format!("{p}.apply"), apply_target(app, kind, json!({ "name": n, "clearOverrides": clear_overrides }))).ok();
            }
        }
        TextStyleAction::ClearOverride => {
            if let Some(n) = current_name {
                app.run(&format!("{p}.apply"), apply_target(app, kind, json!({ "name": n, "clearOverrides": true }))).ok();
            }
        }
        TextStyleAction::Redefine(id) => {
            if let Some(n) = name(id) {
                end_typing(app);
                app.run(&format!("{p}.redefine"), target(app, kind, json!({ "name": n }))).ok();
            }
        }
        TextStyleAction::New { ask_name: true, .. } => {
            open_new(app, kind).ok();
        }
        TextStyleAction::New { ask_name: false, .. } => {
            end_typing(app);
            if let Ok(r) = app.run(&format!("{p}.new"), target(app, kind, json!({}))) {
                highlight_made(app, kind, r["name"].as_str().map(str::to_string).into_iter().collect());
            }
        }
        TextStyleAction::Duplicate(id) => {
            if let Some(n) = name(id) {
                duplicate(app, kind, &[n]);
            }
        }
        TextStyleAction::DuplicateHighlighted => {
            let names = marked(app, true);
            duplicate(app, kind, &names);
        }
        TextStyleAction::Delete(id) => {
            if let Some(n) = name(id).filter(|_| id != 0)
                && app.run(&format!("{p}.delete"), json!({ "names": [n] })).is_ok()
            {
                set_highlighted(app, kind, vec![]);
            }
        }
        TextStyleAction::DeleteHighlighted => {
            let names = marked(app, false);
            if app.run(&format!("{p}.delete"), json!({ "names": names })).is_ok() {
                set_highlighted(app, kind, vec![]);
            }
        }
        // The Normal style of either kind opens its options too; its name stays fixed there.
        TextStyleAction::Options(id) => {
            if let Some(n) = name(id) {
                open_style_options(app, kind, &n);
            }
        }
        TextStyleAction::SelectUnused => {
            if let Ok(r) = app.run(&format!("{p}.unused"), json!({})) {
                set_highlighted(app, kind, serde_json::from_value(r["names"].clone()).unwrap_or_default());
            }
        }
        // The panel offers no other action.
        _ => {}
    }
}

/// The load command ids of `kind`'s panel menu: its own styles, then every kind.
fn load_commands(kind: Kind) -> [&'static str; 2] {
    [if kind == Kind::Char { "ui.loadCharStyles" } else { "ui.loadParaStyles" }, "ui.loadAllStyles"]
}

/// The panel menu: the framework's rows, then the load commands.
pub(crate) fn menu_rows(_app: &VectorcraftApp, kind: Kind) -> Vec<PanelRow> {
    let mut rows = TextStylesPanel::panel_rows();
    rows.push(PanelRow::Separator);
    rows.extend(load_commands(kind).map(|id| PanelRow::Command(CommandRef::new(id))));
    rows
}

/// Publishes the load rows' state; the framework's rows publish their own.
pub(crate) fn menu_states(app: &VectorcraftApp, kind: Kind, states: &mut CommandStates) {
    let can = app.session.active().is_some() && file_asks::can(app, PickKind::Open);
    for id in load_commands(kind) {
        states.set(id, CommandState::new().enabled(can));
    }
}

/// Load Character Styles…, Load Paragraph Styles… and Load All Styles… (`ui.loadCharStyles`,
/// `ui.loadParaStyles`, `ui.loadAllStyles`): the engine command `load` (`charStyle.load`,
/// `paraStyle.load`, `textStyle.loadAll`) on the document at `path`, else on one picked in an open
/// dialog. A cancelled dialog loads nothing.
pub(crate) fn load(app: &mut VectorcraftApp, load: &str, path: Option<String>) -> Result<Value, String> {
    if let Some(path) = path {
        return app.run(load, json!({ "path": path }));
    }
    let request = fileio::builtin_open_filters().fold(PickRequest::open("textStyles"), |r, (name, exts)| r.filter(name, exts));
    let load = load.to_string();
    Ok(file_asks::ask(app, request, Owner::Document, move |app, picked| match file_asks::open_params(&picked) {
        Some(params) => app.run(&load, Value::Object(params)),
        None => Ok(Value::Null),
    }))
}

#[cfg(test)]
mod tests;
