//! CSS Properties panel (Window → CSS Properties): the CSS web pages style the selected objects
//! with (`css.selection`), or after Generate CSS, while nothing is selected, the whole document's
//! (`css.generate`), in a code view. Copy Selected Style copies it (`css.copy`); Export Selected
//! CSS… and Export All… write a `.css` file with the pictures of rasterized art next to it
//! (`css.exportFile`). The panel menu holds the export options (units, absolute position, width
//! and height, unnamed objects, rasterize), which all of these use.

use std::sync::Arc;

use craft::behavior::IconId;
use craft::keymap::CommandRef;
use craft::theme::variant::Tone;
use craft::ui::contract::{Props as _, Scroll, Show as _, ShowContainer as _};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::Stack;
use craft::ui::menu::PanelRow;
use craft::ui::notices::{Notice, NoticeIcon, NoticeLayout};
use craft::ui::primitives::{IconSpec, Span};
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::sections::{FooterAction, FooterBar};
use craft::ui::style::{SurfaceKind, TypeRole};
use craft::ui::text::SelectableText;
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_engine::EngineError;
use vectorcraft_svg::{CssOptions, CssUnits};

use crate::io::export::OutputBatch;
use crate::{VectorcraftApp, io};

pub const ID: &str = "cssProperties";
/// The most rules the code view shows (Export All writes every one).
const MAX_SHOWN: usize = 300;

const COPY_SELECTED: &str = "ui.cssProperties.copySelected";
const EXPORT_SELECTED: &str = "ui.cssProperties.exportSelected";
const EXPORT_ALL: &str = "ui.cssProperties.exportAll";
const GENERATE: &str = "ui.cssProperties.generate";
const UNITS: &str = "ui.cssProperties.units";
const OPTION: &str = "ui.cssProperties.option";
/// The export options the panel menu switches, as `ui.cssProperties.option` names them.
const FLAGS: [&str; 4] = ["position", "dimensions", "unnamed", "rasterize"];

/// The CSS Properties panel's own state, kept while the app runs.
#[derive(Clone, Debug, Default)]
pub(crate) struct CssPropertiesPanel {
    /// The export options the panel menu sets, which the code view, Copy and Export use.
    pub(crate) options: CssOptions,
    /// Generate CSS: the whole document's CSS while nothing is selected.
    pub(crate) all: bool,
}

/// What [`shown`] was made for: (document uid, revision, whole document, options, the fonts now while
/// the document can't be laid out in them).
pub(crate) type CssKey = (u64, u64, bool, CssOptions, Option<u64>);

/// The CSS the code view shows.
#[derive(Debug, Default)]
pub(crate) struct Shown {
    /// The rules shown (at most [`MAX_SHOWN`]), as the command wrote them.
    // PLAN: the sheet drops `job` and lists no field for the rules' text, which the spans are made from.
    text: Vec<String>,
    rules: usize,
    /// Rules beyond [`MAX_SHOWN`].
    more: usize,
    skipped: u64,
    warnings: Vec<String>,
}

/// The command params of `opts` for `scope` (`selection` or `all`).
fn params(opts: &CssOptions, scope: &str) -> Value {
    let mut p = serde_json::to_value(opts).unwrap_or_else(|_| json!({}));
    p["scope"] = json!(scope);
    p
}

/// The CSS rules as a code view: selectors and braces strong, property names muted, one blank line between rules.
fn spans(rules: &[String]) -> Vec<Span<'_>> {
    let mut out = Vec::new();
    for (i, rule) in rules.iter().enumerate() {
        if i > 0 {
            out.push(Span::new("\n\n"));
        }
        for (j, line) in rule.lines().enumerate() {
            if j > 0 {
                out.push(Span::new("\n"));
            }
            match line.split_once(": ") {
                Some((k, v)) if line.starts_with("  ") => {
                    out.push(Span::new(k).muted());
                    out.push(Span::new(": ").muted());
                    out.push(Span::new(v));
                }
                _ => out.push(Span::new(line).strong()),
            }
        }
    }
    out
}

/// The CSS for the panel, made again only when the document, the scope or the options change.
fn shown(app: &mut VectorcraftApp, opts: &CssOptions, all: bool) -> Option<Arc<Shown>> {
    let st = app.session.active()?;
    let key: CssKey = (st.uid, st.revision, all, opts.clone(), app.session.fonts_not_laid_out_in());
    if let Some((k, v)) = &app.canvas.css_shown
        && *k == key
    {
        return Some(Arc::clone(v));
    }
    let (id, scope) = if all { ("css.generate", "all") } else { ("css.selection", "selection") };
    let out = app.session.with_layout_now(|s| s.execute(id, &params(opts, scope))).unwrap_or_default();
    let mut rules = out["rules"].as_array().into_iter().flatten().filter_map(|r| r["css"].as_str());
    let text: Vec<String> = rules.by_ref().take(MAX_SHOWN).map(str::to_owned).collect();
    let more = rules.count();
    let shown = Arc::new(Shown { rules: text.len() + more, text, more, skipped: out["skipped"].as_u64().unwrap_or(0), warnings: io::notes_of(&out) });
    app.canvas.css_shown = Some((key, Arc::clone(&shown)));
    Some(shown)
}

/// `w` as a sentence: capitalised, with a full stop.
fn sentence(w: &str) -> String {
    let mut c = w.chars();
    c.next().map(|f| f.to_uppercase().chain(c).chain(['.']).collect()).unwrap_or_default()
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(selected) = app.session.active().map(|st| !st.selection.is_empty()) else {
        Text::new(tl!("No document")).shade(Shade::Muted).show(ui);
        return;
    };
    let opts = app.ui.css_properties_panel.options.clone();
    let all = !selected && app.ui.css_properties_panel.all;
    let Some(shown) = shown(app, &opts, all) else { return };
    let notes: Vec<_> = (shown.more > 0)
        .then(|| crate::i18n::tn(shown.more as u64, "{n} more rule: Export writes it.", "{n} more rules: Export writes every one."))
        .into_iter()
        .chain((shown.skipped > 0).then(|| {
            crate::i18n::tn(
                shown.skipped,
                "{n} unnamed object left out: name it, or turn on Unnamed Objects in the panel menu.",
                "{n} unnamed objects left out: name them, or turn on Unnamed Objects in the panel menu.",
            )
        }))
        .chain(shown.warnings.iter().map(|w| sentence(w)))
        .collect();
    let has_css = shown.rules > 0;
    let scope = if all { "all" } else { "selection" };
    // Generate at the start edge; Export at the end edge with Copy before it.
    let actions = [
        FooterAction::new(IconId::new("sparkles"), tl!("Generate CSS: the whole document's CSS while nothing is selected"))
            .pressed(all)
            .enabled(!selected),
        FooterAction::new(IconId::new("save"), if all { tl!("Export All…") } else { tl!("Export Selected CSS…") }).enabled(has_css),
        FooterAction::new(IconId::new("copy"), if all { tl!("Copy All Styles") } else { tl!("Copy Selected Style") }).enabled(has_css),
    ];
    let mut picked = None;
    let notes_room = (ui.available_height() / 3.0).min(72.0);
    Stack::new()
        .fill()
        .footer(|ui, _| {
            if !notes.is_empty() {
                Stack::new().label(tl!("Notes")).fill_width().scroll(Scroll::vertical()).room_height(notes_room).show(ui, |ui, _| {
                    for note in &notes {
                        Text::new(note.clone()).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
                    }
                });
            }
            let footer = FooterBar::actions(actions.clone()).at_start(1).show_footer(ui);
            if !ui.is_sizing_pass() {
                picked = footer.picked;
            }
        })
        .show(ui, |ui, _| {
            // The code scrolls both ways; an empty state scrolls only down, so its notice wraps at the well's width.
            let scroll = if shown.rules > 0 { Scroll::both() } else { Scroll::vertical() };
            Stack::new().label(tl!("CSS Properties")).fill().surface(SurfaceKind::Well).scroll(scroll).show(ui, |ui, _| {
                let globe = NoticeIcon::Custom(IconSpec::svg(IconId::new("globe")));
                if shown.rules > 0 {
                    SelectableText::spans(tl!("CSS code"), spans(&shown.text)).mono().multiline().show(ui);
                } else if selected {
                    let hint = tl!("The selected objects have no CSS of their own (see below).");
                    Notice::new(Tone::Neutral, hint).title(tl!("No CSS")).layout(NoticeLayout::Centred).icon(globe).show(ui);
                } else {
                    let hint = tl!("Select objects to see their CSS, or Generate CSS for the whole document.");
                    Notice::new(Tone::Neutral, hint).title(tl!("No selection")).layout(NoticeLayout::Centred).icon(globe).show(ui);
                }
            });
        });
    match picked {
        Some(0) => {
            crate::menus::invoke(app, GENERATE, json!({}));
        }
        Some(1) => {
            crate::menus::invoke(app, "css.exportFile", params(&opts, scope));
        }
        Some(2) => {
            crate::menus::invoke(app, "css.copy", params(&opts, scope));
        }
        _ => {}
    }
}

/// The warning of a copy whose rules refer to the pictures of rasterized art.
pub(crate) const PICTURES_NOT_COPIED: &str = "the copied CSS refers to pictures of rasterized art, which only an export of the CSS writes";

/// `css.copy {scope?, …css.selection options}`: copy the CSS of the selection (or with scope
/// `all` the document's) → `{css, rules, skipped, warnings}`, the warnings of the CSS and
/// [`PICTURES_NOT_COPIED`] when a rule refers to a picture.
pub(crate) fn copy(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let id = match p.get("scope").map(Value::as_str) {
        None | Some(Some("selection")) => "css.selection",
        Some(Some("all")) => "css.generate",
        scope => {
            let msg = match scope.flatten() {
                Some(other) => format!("scope must be selection or all (got {other})"),
                None => "`scope` must be a string".into(),
            };
            return Err(EngineError::BadParams { cmd: "css.copy".into(), msg }.to_string());
        }
    };
    let r = app.session.with_layout_now(|s| s.execute(id, p)).map_err(|e| e.to_string())?;
    let css = r["css"].as_str().filter(|c| !c.is_empty()).ok_or("no CSS to copy: select objects with CSS of their own")?.to_string();
    let rules = r["rules"].as_array().map_or(0, Vec::len);
    app.clipboard_out = Some(css.clone());
    // The status bar shows the warnings as a Copy on the canvas shows its notes.
    let mut warnings = io::notes_of(&r);
    if r["rules"].as_array().into_iter().flatten().any(|rule| rule["image"].is_string()) {
        warnings.push(PICTURES_NOT_COPIED.to_owned());
    }
    let status = match warnings.first() {
        Some(first) => crate::sysclip::copied_with_notes(false, warnings.len(), first),
        None => crate::i18n::msg_n(rules as u64, "Copied the CSS of {n} object", "Copied the CSS of {n} objects", &[]),
    };
    io::show_with_notes(app, status, warnings.clone());
    Ok(json!({ "css": css, "rules": rules, "skipped": r["skipped"], "warnings": warnings }))
}

/// `css.exportFile {path?, scope?, …css.selection options}`: `css.export` written to `path`, else
/// a picked file (the web downloads it), its pictures next to it → `{path, rules, images,
/// warnings}`.
pub(crate) fn export_file(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let mut q = p.clone();
    let path = p.get("path").and_then(Value::as_str).map(str::to_owned);
    // Leave invalid paths for css.export to check.
    if path.is_some()
        && let Some(o) = q.as_object_mut()
    {
        o.remove("path");
    }
    let given = path.as_ref().map(|path| OutputBatch::before_encoding(app, std::slice::from_ref(path)));
    let r = app.session.execute("css.export", &q).map_err(|e| e.to_string())?;
    let picked = path.is_none();
    io::target_path(app, path, "css", move |app, path| {
        // Nobody was asked about a file at a name that was free when it was picked.
        let free = vectorcraft_engine::cmd::fileio::expects_new(&path);
        let approved = picked && !free && app.services.exists.as_ref().is_some_and(|exists| exists(&path));
        let batch = given.unwrap_or_else(|| OutputBatch::before_encoding(app, std::slice::from_ref(&path)));
        write_export(app, batch, &q, r, path, approved)
    })
}

/// The sheet and the pictures of the reply `r` of `css.export` with params `p`, written through `batch` at `path` and
/// beside it, after asking whether to replace existing output files except the file confirmed by the save panel
/// ([`io::ReplaceAsk`]).
fn write_export(app: &mut VectorcraftApp, mut batch: OutputBatch, p: &Value, r: Value, path: String, approved: bool) -> Result<Value, String> {
    let folder = std::path::Path::new(&path).parent();
    let beside = |name: &str| folder.map_or_else(|| name.to_string(), |f| f.join(name).to_string_lossy().into_owned());
    let asking = io::ReplaceAsk::for_params(app, if approved { &path } else { "" }, p);
    let made = r["images"].as_array().into_iter().flatten();
    let pictures: Vec<(String, &str)> = made.filter_map(|im| Some((beside(im["name"].as_str()?), im["dataBase64"].as_str()?))).collect();
    batch.check_own_file(std::iter::once(path.as_str()).chain(pictures.iter().map(|(at, _)| at.as_str())))?;
    batch.push_in_format(&path, r["data"].as_str().unwrap_or_default().as_bytes(), Some("css"))?;
    let mut images = Vec::with_capacity(pictures.len());
    for (at, data) in pictures {
        let bytes = vectorcraft_format::base64_decode(data).ok_or("the export returned unreadable data")?;
        batch.push_in_format(&at, &bytes, Some("png"))?;
        images.push(at);
    }
    batch.write(app, asking, Box::new(move |app| report_export(app, r, path, images)))
}

fn report_export(app: &mut VectorcraftApp, r: Value, path: String, images: Vec<String>) -> Result<Value, String> {
    // The status bar shows the warnings as Export As shows them.
    let warnings = io::notes_of(&r);
    let status = match warnings.first() {
        Some(first) => io::exported_with_notes(&path, warnings.len(), first),
        None => format!("Exported {path}"),
    };
    io::show_with_notes(app, status, warnings);
    Ok(json!({ "path": path, "rules": r["rules"], "images": images, "warnings": r["warnings"] }))
}

/// The option `name` of `opts`, as `ui.cssProperties.option` names them.
fn flag_mut<'a>(opts: &'a mut CssOptions, name: &str) -> Option<&'a mut bool> {
    match name {
        "position" => Some(&mut opts.position),
        "dimensions" => Some(&mut opts.dimensions),
        "unnamed" => Some(&mut opts.unnamed),
        "rasterize" => Some(&mut opts.rasterize),
        _ => None,
    }
}

fn units_ref(units: CssUnits) -> CommandRef {
    CommandRef::with_params(UNITS, json!({ "units": units }))
}

fn option_ref(name: &str) -> CommandRef {
    CommandRef::with_params(OPTION, json!({ "option": name }))
}

/// The panel (≡) menu's rows: copy and export, Generate CSS and the export options.
pub(crate) fn menu_rows(app: &VectorcraftApp) -> Vec<PanelRow> {
    let units = crate::i18n::fmt(tl!("Units: {units}"), &[("units", app.ui.css_properties_panel.options.units.name())]);
    let mut rows = vec![
        PanelRow::Command(CommandRef::new(COPY_SELECTED)),
        PanelRow::Command(CommandRef::new(EXPORT_SELECTED)),
        PanelRow::Command(CommandRef::new(EXPORT_ALL)),
        PanelRow::Separator,
        PanelRow::Command(CommandRef::new(GENERATE)),
        PanelRow::Separator,
        PanelRow::Submenu(units.into(), CssUnits::ALL.iter().map(|u| PanelRow::Command(units_ref(*u))).collect()),
    ];
    rows.extend(FLAGS.iter().map(|name| PanelRow::Command(option_ref(name))));
    rows
}

/// The rows' states: the copy and export of the selection need a selection, Export All and Generate CSS a
/// document; Generate CSS, the units and the options show what is set.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let panel = &app.ui.css_properties_panel;
    let selection = app.session.active().map(|st| !st.selection.is_empty());
    let (has_doc, selected) = (selection.is_some(), selection == Some(true));
    states.set(CommandRef::new(COPY_SELECTED), CommandState::new().enabled(selected).title(tl!("Copy Selected Style")));
    states.set(CommandRef::new(EXPORT_SELECTED), CommandState::new().enabled(selected).title(tl!("Export Selected CSS…")));
    states.set(CommandRef::new(EXPORT_ALL), CommandState::new().enabled(has_doc).title(tl!("Export All…")));
    states.set(CommandRef::new(GENERATE), CommandState::new().enabled(has_doc).checked(panel.all).title(tl!("Generate CSS")));
    for units in CssUnits::ALL {
        states.set(units_ref(units), CommandState::new().checked(panel.options.units == units).title(units.name()));
    }
    let mut options = panel.options.clone();
    let labels = [tl!("Absolute Position"), tl!("Width and Height"), tl!("Unnamed Objects"), tl!("Rasterize Unsupported Art")];
    for (name, label) in FLAGS.into_iter().zip(labels) {
        let on = flag_mut(&mut options, name).is_some_and(|on| *on);
        states.set(option_ref(name), CommandState::new().checked(on).title(label));
    }
}

/// The panel menu's `ui.cssProperties.*` commands; `None` for any other id.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    let name = id.strip_prefix("ui.cssProperties.")?;
    let opts = app.ui.css_properties_panel.options.clone();
    Some(match name {
        "copySelected" => copy(app, &params(&opts, "selection")),
        "exportSelected" => export_file(app, &params(&opts, "selection")),
        "exportAll" => export_file(app, &params(&opts, "all")),
        "generate" => {
            let panel = &mut app.ui.css_properties_panel;
            panel.all = !panel.all;
            Ok(json!({ "all": panel.all }))
        }
        "units" => serde_json::from_value::<CssUnits>(p["units"].clone()).map_err(|_| "units: px, pt, mm, cm or in".to_string()).map(|units| {
            app.ui.css_properties_panel.options.units = units;
            json!({ "units": units })
        }),
        "option" => match p["option"].as_str().and_then(|n| flag_mut(&mut app.ui.css_properties_panel.options, n)) {
            Some(on) => {
                *on = !*on;
                Ok(json!({ "on": *on }))
            }
            None => Err(format!("option: one of {}", FLAGS.join(", "))),
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use vectorcraft_engine::Session;

    /// The panel shows the CSS that its Copy and Export give, also while the Dimension tool waits for
    /// its second point and keeps the open document from being laid out in the fonts now.
    #[test]
    fn the_code_has_type_laid_out_in_the_fonts_now_between_a_tools_clicks() {
        use craft_geom::PathData;
        use vectorcraft_doc::{NodeId, NodeKind, TextKind};
        use vectorcraft_engine::ViewInfo;
        use vectorcraft_engine::tools::{PointerEvent, PointerKind};
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({ "width": 600, "height": 600 })).unwrap();
        let area = json!({ "width": 170, "height": 40, "fit": "autoHeight" });
        let story = json!({ "x": 10, "y": 10, "text": "word ".repeat(40), "size": 13, "area": area });
        let id = NodeId(app.run("text.create", story).unwrap()["id"].as_u64().unwrap());
        let options = CssOptions::default();
        let laid_out = shown(&mut app, &options, true).unwrap().text.clone();
        assert_eq!(laid_out.len(), 1);
        let view = ViewInfo::default();
        app.session.select_tool("dimension", view).unwrap();
        for kind in [PointerKind::Down, PointerKind::Drag, PointerKind::Up] {
            app.session.pointer(&PointerEvent::new(kind, 400.0, 400.0), view).unwrap();
        }
        // A frame as other fonts sized it.
        let doc = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
        if let Some(NodeKind::Text(text)) = doc.node_mut(id).map(|node| &mut node.kind)
            && let TextKind::Area { frame } = &mut text.kind
        {
            let b = frame.bounds().unwrap();
            let sized = craft_geom::Rect::new(b.x0, b.y0, b.x1, b.y0 + 500.0);
            *frame = PathData::from_bezpath(&craft_geom::Shape::to_path(&sized, 0.1));
            text.cached_bounds = Some(sized);
        }
        doc.type_measured.set(0);
        let open = app.session.execute("css.generate", &params(&options, "all")).unwrap();
        assert_ne!(open["rules"][0]["css"], json!(laid_out[0]), "the open document has the other fonts' frame");
        assert_eq!(shown(&mut app, &options, true).unwrap().text, laid_out);
        assert!(app.session.tool_busy(), "the first point still waits for the second");
    }

    #[test]
    fn generated_css_notices_keep_the_actions_in_a_short_panel() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({ "width": 100, "height": 100 })).unwrap();
        for card in 0..12 {
            let id = app.run("shape.rectangle", json!({ "x": 0, "y": 0, "width": 20, "height": 20 })).unwrap()["id"].clone();
            app.run("layer.setProps", json!({ "id": id, "name": format!("Card-{card}") })).unwrap();
        }
        app.run("shape.ellipse", json!({ "x": 30, "y": 0, "width": 20, "height": 20 })).unwrap();
        app.run("select.none", json!({})).unwrap();
        let options = CssOptions { unnamed: false, ..CssOptions::default() };
        let styles = shown(&mut app, &options, true).unwrap();
        assert_eq!((styles.rules, styles.skipped), (12, 1));
        app.ui.css_properties_panel = CssPropertiesPanel { options, all: true };

        let mut panel = Panel::new(app, show);
        let room = egui::vec2(220.0, 220.0);
        panel.room(room).frame();
        panel.frame();
        for name in ["Copy All Styles", "Export All…"] {
            let action = panel.rect(name);
            assert!(action.bottom() <= room.y && action.right() <= room.x, "{name} overflows the panel at {action:?}");
            assert!(panel.enabled(name), "{name} is enabled when there is CSS");
        }
        let notice = panel.rect("1 unnamed object left out: name it, or turn on Unnamed Objects in the panel menu.");
        assert!(notice.top() >= 0.0 && notice.bottom() <= panel.rect("Copy All Styles").top(), "the notice fits above the actions: {notice:?}");
        assert!(notice.left() >= 0.0 && notice.right() <= room.x, "the notice wraps within the panel: {notice:?}");
    }
}
