//! Retype panel (Window › Retype): the fonts whose glyphs match the selected outlined text, ranked
//! by how many of its shapes each matches (`type.retypeScan`), each with a sample
//! (<https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/identify-fonts-using-retype.html>,
//! <https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/apply-retype-suggested-fonts-to-live-text.html>).
//! Find Matching Fonts lists ten, after reading the installed fonts not loaded yet off the UI
//! thread ([`crate::retype_runs`]), and Find more font matches at the end of the list five more. It
//! also opens the scan mode on the canvas ([`scan`]), which borders the words found and lists the
//! fonts of the one picked; Exit ends it. The
//! list stays after the selection changes, so choosing a font in it sets that font on the live text
//! selected then, as the font menus do. The Script menu limits the next search to the fonts and
//! characters of one script. The sample field sets the text the samples show, and the
//! panel menu sets their size; Reset Retype Panel clears the list. `retype.find`, `retype.list`,
//! `retype.setScript`, `retype.preview` and `retype.reset` do the same. A font's menu (a secondary click on its row, or
//! Shift+F10 on the focused row) selects the row and holds Apply Font, which sets that font as a
//! click does, then the panel menu's sample sizes and Reset Retype Panel. When no font matches every
//! shape, fonts that look like the selection and can be downloaded are listed below ([`similar`]).

use craft::behavior::{EditEvent, IconId, Mixed, keyed};
use craft::keymap::CommandRef;
use craft::ui::buttons::{Button, Link, ToggleButton};
use craft::ui::contract::{
    ActivateOn, Bind, CollectionEvent, Entry, Props as _, Scroll, SelectMode, Show as _, ShowCollection as _, ShowContainer as _,
};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::Stack;
use craft::ui::list::{List, ListRow, RowEvent, ThumbAspect, ThumbSize, TrailingFace, TrailingPart};
use craft::ui::menu::{Menu, MenuItem, PanelRow};
use craft::ui::pickers::Select;
use craft::ui::primitives::{ContentPainterCx, IconSpec};
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::style::Variant;
use craft::ui::text::TextField;
use egui::{Rect, Ui};
use serde_json::{Value, json};

use crate::VectorcraftApp;

pub(crate) mod scan;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod similar;
#[cfg(target_arch = "wasm32")]
#[path = "retype/no_similar.rs"]
pub(crate) mod similar;

pub const ID: &str = "retype";

/// The fonts Find Matching Fonts lists.
const FIRST: usize = 10;
/// The fonts Find more font matches adds.
const MORE: usize = 5;
/// The most fonts the list holds (`type.retypeFonts`' largest count).
const MAX: usize = 96;
/// The longest sample text, in characters.
const MAX_TEXT: usize = 100;
const FAVORITE: TrailingPart = TrailingPart::new(0);

/// How large the samples are drawn (the panel menu's three sizes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Size {
    Small,
    #[default]
    Medium,
    Large,
}

/// Each size with the name `retype.preview` takes for it and its thumbnail size.
const SIZES: [(Size, &str, ThumbSize); 3] =
    [(Size::Small, "small", ThumbSize::Small), (Size::Medium, "medium", ThumbSize::Medium), (Size::Large, "large", ThumbSize::Large)];

/// The script whose fonts and characters a search compares (`type.retypeScan`'s `script`), as the
/// Script menu has it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Script {
    #[default]
    All,
    Roman,
    Japanese,
}

/// Each script with the name `retype.setScript` and `type.retypeFonts` take for it.
const SCRIPTS: [(Script, &str); 3] = [(Script::All, "all"), (Script::Roman, "roman"), (Script::Japanese, "japanese")];

/// One font in the list.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Found {
    pub family: String,
    pub style: String,
    /// How many of the shapes it matched.
    pub matched: u64,
}

/// What the panel shows, kept while the app runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// A search has run since the panel was last reset.
    pub searched: bool,
    /// The fonts the list shows.
    pub fonts: Vec<Found>,
    /// The fonts the last search found after those, in rank order. Find more font matches moves
    /// the next five of them to the list.
    pub rest: Vec<Found>,
    /// The shapes the last search compared.
    pub shapes: u64,
    /// The last search left out shapes past `type.retype`'s limits (2,048 shapes, 16 nested
    /// groups), or its near matching ran out of comparisons.
    pub truncated: bool,
    /// The installed fonts that the search the list comes from did not fully compare, being past its limits
    /// (`installed.skipped` of `type.retypeScan`'s reply).
    pub skipped: u64,
    /// The ids of the selected images that the search the list comes from did not read (`imagesNotRead` of
    /// `type.retypeScan`'s reply).
    pub not_read: Vec<u64>,
    /// The script the next search is limited to.
    pub script: Script,
    pub size: Size,
    /// The samples' text (empty: a generic sample).
    pub text: String,
    /// Show only the matching families the user marked as favorites.
    pub favorites_only: bool,
}

fn size_name(size: Size) -> &'static str {
    SIZES.iter().find(|s| s.0 == size).map_or("medium", |s| s.1)
}

fn script_name(script: Script) -> &'static str {
    SCRIPTS.iter().find(|s| s.0 == script).map_or("all", |s| s.1)
}

/// The Script menu's name for `script`.
fn script_label(script: Script) -> &'static str {
    match script {
        Script::All => tl!("All Scripts"),
        Script::Roman => tl!("Roman"),
        Script::Japanese => tl!("Japanese"),
    }
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let mut run: Option<(&str, Value)> = None;
    let has_path = crate::menus::control_enabled(app, "type.retypeFonts");
    let scripts: Vec<Entry<Script>> = SCRIPTS.iter().map(|(script, _)| Entry::new(*script, script_label(*script))).collect();
    let current = app.ui.retype.script;
    Field::new(tl!("Script:")).show(ui, |ui, _| {
        let picked = Select::new(tl!("Script:"), Bind::given(current), &scripts).show(ui).events.committed().copied();
        if let Some(script) = picked.filter(|script| *script != current) {
            run = Some(("retype.setScript", json!({ "script": script_name(script) })));
        }
    });
    // The button searches the installed fonts off the UI thread, as `retype.find` from a menu does.
    if Button::new(tl!("Find Matching Fonts")).variant(Variant::PRIMARY).enabled(has_path).show(ui).clicked()
        && let Err(e) = find_in_background(app, &json!({}))
    {
        app.status(e);
    }
    if scan::scanning(app) {
        let hint = if scan::runs_on_canvas(app) {
            tl!("Click a word with a border, or drag a marquee around other text.")
        } else {
            tl!("Switch to another tool, such as Selection, to pick a word.")
        };
        Text::new(hint).shade(Shade::Muted).show(ui);
        if Button::new(tl!("Exit")).show(ui).clicked() {
            run = Some(("retype.exitScan", json!({})));
        }
    }
    let typed = TextField::new(tl!("Type your text to preview"), Bind::given(Mixed::Same(app.ui.retype.text.clone())))
        .placeholder(tl!("Type your text to preview"))
        .keeps_on_escape()
        .limit(MAX_TEXT)
        .show(ui);
    if let Some(text) = typed.events.value().filter(|text| **text != app.ui.retype.text) {
        run = Some(("retype.preview", json!({ "text": text })));
    }
    if app.ui.retype.searched {
        let before = app.ui.retype.favorites_only;
        ToggleButton::new(tl!("Show Favorites"), Bind::bound(&mut app.ui.retype.favorites_only)).show(ui);
        if app.ui.retype.favorites_only != before {
            scan::filter_chosen(app);
        }
    }
    Divider::horizontal().show(ui);
    if similar::shown(app) {
        Stack::new().id_salt("retype-results").fill().scroll(Scroll::vertical()).show(ui, |ui, _| {
            show_results(app, ui, &mut run);
            similar::show(app, ui);
        });
    } else {
        show_results(app, ui, &mut run);
    }
    if let Some((id, p)) = run
        && let Err(e) = app.run(id, p)
    {
        app.status(e);
    }
}

/// What the search the list comes from left out: a sentence for the images it did not read and for each limit it
/// reached.
fn left_out(view: &View) -> Vec<String> {
    let mut lines = vec![];
    if !view.not_read.is_empty() {
        let (one, other) = ("{n} selected image was not read.", "{n} selected images were not read.");
        lines.push(crate::i18n::msg(&crate::i18n::msg_n(view.not_read.len() as u64, one, other, &[])));
    }
    if view.searched && view.truncated {
        lines.push(tl!("The selection reached a search limit, so some shapes or fonts were not compared.").to_string());
    }
    if view.skipped > 0 {
        let (one, other) = ("{n} installed font was not fully compared.", "{n} installed fonts were not fully compared.");
        lines.push(crate::i18n::msg(&crate::i18n::msg_n(view.skipped, one, other, &[])));
    }
    lines
}

fn show_results(app: &mut VectorcraftApp, ui: &mut Ui, run: &mut Option<(&str, Value)>) {
    let view = &app.ui.retype;
    for line in left_out(view) {
        Text::new(line).shade(Shade::Muted).show(ui);
    }
    if !view.searched {
        Text::new(tl!("Select outlined text or an image, then Find Matching Fonts.")).shade(Shade::Muted).show(ui);
    } else if view.fonts.is_empty() {
        Text::new(tl!("No font matches the selected shapes.")).shade(Shade::Muted).show(ui);
    } else {
        let sample = (!view.text.trim().is_empty()).then_some(view.text.as_str());
        let size = SIZES.iter().find(|s| s.0 == view.size).map_or(ThumbSize::Medium, |s| s.2);
        let on_white = app.session.prefs.font_samples_on_white;
        // The rows are keyed by place, so a list with other fonts, or another document, is another
        // list: a row's menu closes rather than act on the font that took its place.
        let document = app.session.active().map(|st| st.uid);
        // A click activates a row, so the same row chosen again sets its font again. A secondary
        // click selects its row and asks for the row's menu; it does not activate the row.
        let list = {
            let indexed: Vec<(usize, &Found)> =
                view.fonts.iter().enumerate().filter(|(_, f)| !view.favorites_only || app.ui.favorite_fonts.contains(&f.family)).collect();
            if indexed.is_empty() {
                Text::new(tl!("No favorite matching fonts.")).shade(Shade::Muted).show(ui);
            }
            let source = keyed(&indexed, |(at, _)| *at);
            List::<usize>::new(tl!("Matching fonts"))
                .id(ui.scope_id().with(("matching-fonts", document, &view.fonts, view.favorites_only)))
                .select(SelectMode::Single)
                .activate(ActivateOn::Click)
                .row_menu()
                .show_items(ui, &source, &mut |key, row| {
                    let (family, style) = view.fonts.get(*key).map_or(("", ""), |f| (f.family.as_str(), f.style.as_str()));
                    let sample = crate::font_menu::covered_sample(row, family, style, sample);
                    let row = ListRow::new(format!("{family} {style}")).thumb_aspect(
                        size,
                        ThumbAspect::new(8, 1),
                        move |cx: &ContentPainterCx, rect: Rect| {
                            crate::font_menu::paint_family_sample(cx, rect, family, style, sample, on_white);
                        },
                    );
                    favorite_part(row, family, app.ui.favorite_fonts.iter().any(|f| f == family))
                })
        };
        let toggled = list.events.iter().find_map(|event| match event {
            CollectionEvent::Item(at, RowEvent::Trailing { part, .. }) if *part == FAVORITE => view.fonts.get(*at).map(|f| f.family.clone()),
            _ => None,
        });
        let mut chosen = list.events.iter().find_map(|e| match e {
            CollectionEvent::Activate(at) => view.fonts.get(*at),
            _ => None,
        });
        if let Some(request) = list.menu
            && let Some(f) = view.fonts.get(request.key)
        {
            // Apply Font is off while choosing the font would set it on nothing.
            let live = live_text_selected(app);
            Menu::context(format!("{} {}", f.family, f.style), &list.response).show(ui, |ui, _| {
                if MenuItem::new(tl!("Apply Font")).enabled(live).show(ui).ran {
                    chosen = Some(f);
                }
                Divider::horizontal().show(ui);
                for (size, name, _) in SIZES {
                    if MenuItem::new(size_label(size)).check(view.size == size).show(ui).ran {
                        *run = Some(("retype.preview", json!({ "size": name })));
                    }
                }
                Divider::horizontal().show(ui);
                if MenuItem::new(tl!("Reset Retype Panel")).show(ui).ran {
                    *run = Some(("retype.reset", json!({})));
                }
            });
        }
        let has_more = !view.rest.is_empty();
        if let Some(f) = chosen.cloned()
            && live_text_selected(app)
        {
            // PLAN: ty.S4 gives `EditEvent::Set(family)`; the framework's `Set` is a struct variant, built with `EditEvent::set`.
            let event = EditEvent::set(Mixed::Mixed, f.family.clone(), f.family.as_str().into(), None);
            crate::font_menu::apply_family(app, event, Some(f.style.clone()));
        }
        if let Some(family) = toggled {
            toggle_favorite(app, family);
        }
        if has_more && Link::new(tl!("Find more font matches")).show(ui).clicked() {
            *run = Some(("retype.find", json!({ "more": true })));
        }
    }
}

fn favorite_part<'a>(row: ListRow<'a>, family: &str, favorite: bool) -> ListRow<'a> {
    let face = TrailingFace::toggle_icons(IconSpec::svg(IconId::new("star")), IconSpec::svg(IconId::new("star_filled")), favorite);
    let name = if favorite { tl!("Remove from Favorites") } else { tl!("Add to Favorites") };
    let label = format!("{name}: {family}");
    if favorite { row.trailing_part(FAVORITE, face, label) } else { row.trailing_part_revealed(FAVORITE, face, label) }
}

fn toggle_favorite(app: &mut VectorcraftApp, family: String) {
    let mut after = crate::font_menu::picker_settings(app);
    let before = after.clone();
    if after.favorites.contains(&family) {
        after.favorites.retain(|f| f != &family);
    } else {
        after.favorites.push(family);
    }
    crate::font_menu::store_picker_settings(app, &before, after);
}

/// Live type is selected, inside a selected group too, or being edited: what choosing a font sets
/// it on, as the font menus do.
fn live_text_selected(app: &VectorcraftApp) -> bool {
    crate::panels::character::text_editing(app).is_some() || !crate::panels::character::selected_stories(app).is_empty()
}

/// The panel menu's name for `size`.
fn size_label(size: Size) -> &'static str {
    match size {
        Size::Small => tl!("Small"),
        Size::Medium => tl!("Medium"),
        Size::Large => tl!("Large"),
    }
}

/// The panel menu's rows: the three sample sizes, then Reset Retype Panel.
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    let sizes = SIZES.iter().map(|(_, name, _)| PanelRow::Command(CommandRef::with_params("retype.preview", json!({ "size": name }))));
    sizes.chain([PanelRow::Separator, PanelRow::Command(CommandRef::new("retype.reset"))]).collect()
}

/// The titles and checks of the size rows, and Reset enabled while a list shows.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    for (size, name, _) in SIZES {
        let state = CommandState::new().title(size_label(size)).checked(app.ui.retype.size == size);
        states.set(CommandRef::with_params("retype.preview", json!({ "size": name })), state);
    }
    states.set(CommandRef::new("retype.reset"), CommandState::new().enabled(app.ui.retype.searched));
}

/// The Retype panel's UI commands: `retype.find`, `retype.list`, `retype.scan`, `retype.pick`,
/// `retype.exitScan`, `retype.setScript`, `retype.preview`, `retype.reset`, `retype.downloadFont`
/// and `retype.stopDownload`.
pub(crate) fn command(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    Some(match id {
        "retype.find" => find(app, p),
        "retype.list" => Ok(list(app)),
        "retype.downloadFont" | "retype.stopDownload" => similar::command(app, id, p).map(|()| list(app)),
        "retype.scan" | "retype.pick" | "retype.exitScan" => scan::command(app, id, p),
        "retype.setScript" => set_script(app, p),
        "retype.preview" => preview(app, p),
        "retype.reset" => {
            // A search Find Matching Fonts started does not fill the list again.
            crate::retype_runs::drop_panel_search(app);
            scan::end(app);
            scan::clear_exit_filter(app);
            let v = &mut app.ui.retype;
            (v.searched, v.fonts, v.rest, v.shapes, v.truncated, v.skipped) = (false, vec![], vec![], 0, false, 0);
            v.not_read.clear();
            similar::reset(app);
            Ok(list(app))
        }
        _ => return None,
    })
}

/// `retype.list`: what the panel shows → `{searched, fonts: [{family, style, matched}], shapes,
/// more, imagesNotRead, truncated, installedSkipped, script, size, text, similar}`.
fn list(app: &VectorcraftApp) -> Value {
    let v = &app.ui.retype;
    json!({
        "similar": similar::list(app),
        "searched": v.searched,
        "fonts": v.fonts.iter().map(|f| json!({"family": f.family, "style": f.style, "matched": f.matched})).collect::<Vec<_>>(),
        "shapes": v.shapes,
        "more": !v.rest.is_empty(),
        "imagesNotRead": v.not_read,
        "truncated": v.truncated,
        "installedSkipped": v.skipped,
        "script": script_name(v.script),
        "size": size_name(v.size),
        "text": v.text,
    })
}

/// `retype.find {more?, installed?}`: show the panel, open the scan mode and list the first ten fonts matching the
/// words with the largest border of the
/// selected outlined text or placed-image lettering (with `installed` false, the loaded fonts only) in the Script menu's
/// script, or with `more` add the next five the last search found, whatever is selected now → what `retype.list` returns. The
/// list stays as it was when the search fails.
fn find(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let more = crate::menus::opt_bool(p, "more")?.unwrap_or(false);
    // A bad installed is an error even when no search runs.
    if p.get("installed").is_some_and(|v| !v.is_null() && !v.is_boolean()) {
        return Err("`installed` must be true, false or null".into());
    }
    if more && app.ui.retype.searched {
        // The panel shows first: a failure leaves the list as it was.
        crate::panel_docking::reveal_panel(app, ID)?;
        let v = &mut app.ui.retype;
        let next: Vec<Found> = v.rest.drain(..v.rest.len().min(MORE)).collect();
        v.fonts.extend(next);
        return Ok(list(app));
    }
    // A search Find Matching Fonts started in the background does not replace this one's list.
    crate::retype_runs::drop_panel_search(app);
    let params = search_params(app, p);
    search(app, &params)
}

/// Find Matching Fonts as the user asks for it (the panel's button, `retype.find` from a menu or the
/// command palette, `p` its params without `more`): the installed fonts are searched off the UI
/// thread ([`crate::retype_runs`]), then the list is filled.
pub(crate) fn find_in_background(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    // A bad more is an error here too, as `retype.find` has it.
    crate::menus::opt_bool(p, "more")?;
    let params = search_params(app, p);
    crate::retype_runs::start(app, "type.retypeScan", params, true)
}

/// `type.retypeScan`'s params for a new search with `retype.find`'s params `p`, in the Script menu's
/// script.
fn search_params(app: &VectorcraftApp, p: &Value) -> Value {
    let mut q = json!({ "count": MAX, "script": script_name(app.ui.retype.script) });
    if let Some(installed) = p.get("installed") {
        q["installed"] = installed.clone();
    }
    q
}

/// Shows the panel, runs `type.retypeScan` with params `p` on the selected outlined text, lists the
/// first ten fonts of the words with the largest border, or of the marquee `p` gives, and opens the
/// scan mode ([`scan`]) → what `retype.list` returns. The list stays as it was when the search
/// fails.
pub(crate) fn search(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let r = app.session.execute("type.retypeScan", p).map_err(|e| e.to_string())?;
    crate::panel_docking::reveal_panel(app, ID)?;
    scan::found(app, p, &r);
    Ok(list(app))
}

/// The fonts of a reply that has them under `fonts`.
fn found(r: &Value) -> Vec<Found> {
    let font = |f: &Value| {
        Some(Found { family: f["family"].as_str()?.to_string(), style: f["style"].as_str()?.to_string(), matched: f["matched"].as_u64()? })
    };
    r["fonts"].as_array().into_iter().flatten().filter_map(font).collect()
}

/// Lists the first ten of `fonts`, found by comparing `shapes` shapes, and keeps the others for Find more font matches.
/// `truncated`, `skipped` and `not_read` are what the search left out ([`View`]).
fn list_fonts(app: &mut VectorcraftApp, mut fonts: Vec<Found>, shapes: u64, truncated: bool, skipped: u64, not_read: Vec<u64>) {
    let rest = fonts.split_off(fonts.len().min(FIRST));
    let v = &mut app.ui.retype;
    (v.searched, v.fonts, v.rest, v.shapes, v.truncated, v.skipped) = (true, fonts, rest, shapes, truncated, skipped);
    v.not_read = not_read;
}

/// `retype.setScript {script}`: the script `retype.find` is limited to from now on (all, roman or
/// japanese) → what `retype.list` returns. The list stays as the last search left it, and another
/// script stops the panel's search running in the background. A bad or missing value is an error
/// and changes nothing.
fn set_script(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let script = p.get("script").and_then(Value::as_str).and_then(|s| SCRIPTS.iter().find(|x| x.1 == s));
    let script = script.ok_or("`script` must be all, roman or japanese")?.0;
    if app.ui.retype.script != script {
        // The list it would fill is of the script it started with.
        crate::retype_runs::drop_panel_search(app);
        app.ui.retype.script = script;
    }
    Ok(list(app))
}

/// `retype.preview {size?, text?}`: the samples' size (small, medium or large) and text (at most
/// 100 characters; empty for a generic sample) → what `retype.list` returns. A bad value is an
/// error and changes nothing.
fn preview(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let size = match p.get("size") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_str().and_then(|s| SIZES.iter().find(|x| x.1 == s)).map(|x| x.0).ok_or("`size` must be small, medium or large")?),
    };
    let text = match p.get("text") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.chars().count() <= MAX_TEXT => Some(s.clone()),
        Some(_) => return Err("`text` must be a string of at most 100 characters".into()),
    };
    let v = &mut app.ui.retype;
    if let Some(s) = size {
        v.size = s;
    }
    if let Some(t) = text {
        v.text = t;
    }
    Ok(list(app))
}

#[cfg(test)]
mod tests;
