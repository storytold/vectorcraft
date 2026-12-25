//! Asset Export panel (Window → Asset Export): the document's assets as thumbnails with their
//! names. Art dragged in off the canvas becomes assets, one per object (with Alt held, one asset
//! of them all), and so does the selection with the + button. Clicking selects assets (Shift or
//! Cmd adds), double-clicking one renames it and the bin removes the selected ones. Below are the
//! export settings: the format rows shared with Export for Screens (one set per document), and
//! Export, which writes the selected assets (else all of them) into a picked folder (on the
//! desktop with Background Export on, on the background thread); the web downloads them. The
//! screen button opens Export for Screens on its Assets tab.
//!
//! Export 3D Object (the panel menu, and the 3D and Materials panel's button) collects the selected objects with a 3D effect as 3D assets,
//! marked 3D on their tiles. While the panel's assets include 3D assets, a Format row picks their
//! mesh format (USDA, USDZ, glTF or OBJ), and Export writes them as mesh files beside the pictures.
//!
//! The panel menu also holds Format Settings… (Export for Screens showing the first row's format
//! settings), and Create Sub-folders and Open Location after Export, the dialog's two checkboxes,
//! which Export follows. Create Sub-folders sorts the pictures into a folder per format row, or per
//! format or item when Export for Screens remembers that choice; 3D assets' mesh files go in the
//! folder itself.
//!
//! A tile's context menu exports or removes the selected assets, renames the tile, selects its
//! artwork on the canvas, or adds the selected artwork as assets.
//!
//! Everything runs through the `assets.*` commands (the canvas selection through `select.set`);
//! the menu rows are the `ui.assetExport.*` commands ([`menu_rows`], [`menu_states`], [`run`]).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use craft::behavior::{DisplayOrder, GesturePhase, IconId, ItemSource, Mixed, Selection};
use craft::host::{PickKind, PickRequest};
use craft::keymap::CommandRef;
use craft::theme::Variant;
use craft::theme::variant::Tone;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::contract::{
    Bind, CollectionEvent, Entry, Lazy, Pad, PadEdges, Props as _, RowAlign, Scroll, SelectMode, Show as _, ShowCollection as _, ShowContainer as _,
    Sizing, TooltipSpec, clicked, request_rename,
};
use craft::ui::dialog::StackDialog as _;
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::ThumbAspect;
use craft::ui::menu::{Menu, MenuItem, PanelRow};
use craft::ui::notices::{Notice, NoticeIcon, NoticeLayout};
use craft::ui::pickers::Select;
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::sections::{DropAction, FooterAction, FooterBar};
use craft::ui::tile_grid::{BadgeKind, BadgeSlot, Tile, TileBadge, TileGrid};
use egui::{Color32, Rect, Ui};
use serde_json::{Map, Value, json};
use vectorcraft_doc::{ColorMode, Document, ExportAsset, Node, NodeId};
use vectorcraft_engine::DocState;
use vectorcraft_engine::cmd::fileio::{FORMATS_3D, SCREEN_SETTINGS_KEYS, format_3d_label, screen_export_builtin_presets, screen_export_preset_list};

use crate::background::{self, Waits};
use crate::dialogs::screen_formats::{self, PresetPick};
use crate::dialogs::{
    ExportForScreensDialog, drop_screens_preset, drop_unread_screen_settings, open_export_for_screens_assets, screen_saved_options, screen_saved_rows,
};
use crate::file_asks::{self, Owner};
use crate::panel_drag::PanelDrag;
use crate::{VectorcraftApp, io};

pub const ID: &str = "assetExport";
/// The id prefix of the panel menu's commands.
const PREFIX: &str = "ui.assetExport.";

/// The command that writes the picture assets, and the one that writes the 3D assets.
const EXPORT: &str = "assets.export";
const EXPORT_3D: &str = "assets.export3D";

/// The Asset Export panel's own state, kept while the app runs.
#[derive(Clone, Debug, Default)]
pub(crate) struct AssetExportPanel {
    /// The state of each document, by its `uid`: two documents can hold the same asset ids.
    pub(crate) docs: HashMap<u64, AssetExportDoc>,
}

/// What the panel remembers about one document.
#[derive(Clone, Debug, Default)]
pub(crate) struct AssetExportDoc {
    /// The assets selected in the panel.
    pub(crate) selection: Selection<u64>,
    /// The export preset applied last (none, or a name).
    pub(crate) applied: Option<String>,
    /// The name being typed to save a preset (none when not saving).
    pub(crate) saving: Option<String>,
    /// Set by Save As Preset: scroll to the name field (once), and focus it (until the field has been shown).
    pub(crate) reveal_save: (bool, bool),
    /// The tile whose context menu the grid last asked for.
    pub(crate) menu: Option<u64>,
}

/// The active document's panel state, made on first use.
pub(crate) fn doc_panel(app: &mut VectorcraftApp) -> Option<&mut AssetExportDoc> {
    let uid = app.session.active()?.uid;
    Some(app.ui.asset_export_panel.docs.entry(uid).or_default())
}

/// The asset IDs held in a document's panel selection.
fn held_selection(app: &VectorcraftApp, uid: u64) -> &[u64] {
    app.ui.asset_export_panel.docs.get(&uid).map(|d| d.selection.items.as_slice()).unwrap_or_default()
}

/// The assets selected in the panel that are still in the document.
pub(crate) fn selected(app: &VectorcraftApp) -> Vec<u64> {
    let Some(st) = app.session.active() else { return Vec::new() };
    held_selection(app, st.uid).iter().copied().filter(|id| st.doc.asset(*id).is_some()).collect()
}

/// A selection of exactly `ids`.
fn pick(ids: Vec<u64>) -> Selection<u64> {
    Selection::new(ids.clone(), ids.last().copied(), ids.first().copied())
}

/// Selects exactly `ids` in the active document's panel.
fn select(app: &mut VectorcraftApp, ids: Vec<u64>) {
    if let Some(d) = doc_panel(app) {
        d.selection = pick(ids);
    }
}

/// The addresses of an asset's objects, back to front: the identity of its look.
type Look = Vec<usize>;
/// A document (uid) at one revision.
type Revision = (u64, u64);

/// The key of an asset thumbnail: its objects' look, the size, a CMYK document with Document Setup ›
/// Don't Fill Open Paths, the color settings and the stroke trimming generation.
type ThumbKey = (Look, u32, (bool, bool), u64, u64);
/// The asset thumbnails kept, each with which making of it this is
/// ([`crate::ink_retry::KeptPicture::tries`]): one made again takes the place of the one before.
type Thumbs = HashMap<ThumbKey, (u64, egui::TextureHandle)>;

/// Asset `a` of `doc` (document uid and revision `revision`) fitted into `r` on white. Rendered once
/// per size and look of its objects (an edited object is a new allocation, so its address is a free change
/// detector, as in the Layers panel) and of the document's color mode (a CMYK document's objects
/// are drawn through ink planes), the active color settings and profile generation, and stroke trimming,
/// and again while it lacks a CMYK image for want of memory ([`crate::ink_retry`]). The panel and Export
/// for Screens share these pictures, so both show the image once there is memory.
pub(crate) fn paint_thumb(painter: &egui::Painter, revision: Revision, doc: &Document, a: &ExportAsset, r: Rect) {
    thread_local! {
        static RENDERER: RefCell<vectorcraft_render::Renderer> = RefCell::new(vectorcraft_render::Renderer::new());
        /// The addresses of each asset's objects in one document revision (no tree walks per frame).
        static KEYS: RefCell<(Revision, HashMap<u64, Look>)> = RefCell::new(Default::default());
        static CACHE: crate::graphics::TexCache<Thumbs> = crate::graphics::TexCache::default();
    }
    painter.rect_filled(r, 0.0, Color32::WHITE);
    if !painter.clip_rect().intersects(r) {
        return;
    }
    let ids = || doc.paint_order(a.nodes.iter().copied());
    let nodes = KEYS.with(|k| {
        let mut k = k.borrow_mut();
        if k.0 != revision {
            *k = (revision, HashMap::new());
        }
        k.1.entry(a.id).or_insert_with(|| ids().iter().filter_map(|id| doc.node(*id)).map(|n| std::ptr::from_ref(n) as usize).collect()).clone()
    });
    let px = (r.width() * painter.ctx().pixels_per_point()).round().max(8.0) as u32;
    let drawn = (doc.color_mode == ColorMode::Cmyk, doc.setup.dont_fill_open_paths);
    let key = (nodes, px, drawn, super::color_key(), vectorcraft_render::effects::stroke::trim_generation());
    let kept = crate::ink_retry::KeptPicture::new(painter.ctx(), "asset-thumbs", &key);
    let tries = kept.tries();
    let tex = CACHE.with(|c| c.borrow().get(&key).filter(|(made, _)| *made == tries).map(|(_, tex)| tex.clone())).or_else(|| {
        let art: Vec<&Node> = ids().iter().filter_map(|id| doc.node(*id)).collect();
        let color = kept.draw(|| RENDERER.with(|rr| thumb_image(&mut rr.borrow_mut(), doc, &art, px)))?;
        let tex = painter.ctx().load_texture(format!("asset-thumb-{}", a.id), color, egui::TextureOptions::LINEAR);
        CACHE.with(|c| {
            let mut c = c.borrow_mut();
            if c.len() > 512 {
                c.clear();
            }
            c.insert(key, (tries, tex.clone()));
        });
        Some(tex)
    });
    if let Some(t) = tex {
        painter.image(t.id(), r, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
    }
}

/// The objects `art` of `doc` (back to front) fitted into `px` pixels square, on the white paper
/// the tile shows them on (in a CMYK document the paper goes under the art on each ink plane, as on
/// the page): the image of an asset's tile. `None` when they have no bounds.
pub(super) fn thumb_image(r: &mut vectorcraft_render::Renderer, doc: &Document, art: &[&Node], px: u32) -> Option<egui::ColorImage> {
    // Same Art Optimized supersample as assets.export (#983): abutting fills leave no seam in
    // the tile (Layers row thumbs stay cheap without it).
    let opts = vectorcraft_render::RenderOptions { image_mips: true, precise: true, supersample: true, ..Default::default() };
    const PAPER: Option<[u8; 4]> = Some([255, 255, 255, 255]);
    let img = match art {
        [one] => r.render_node_thumbnail_words_with(doc, one, px, PAPER, &opts),
        many => {
            let group = Node::group(NodeId(0), many.iter().map(|n| Arc::new((*n).clone())).collect());
            r.render_node_thumbnail_words_with(doc, &group, px, PAPER, &opts)
        }
    }?;
    Some(crate::canvas::color_image_owned(img))
}

/// The document's assets as the tile grid's items.
struct Assets<'a>(&'a [ExportAsset]);

impl DisplayOrder<u64> for Assets<'_> {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn key(&self, at: usize) -> u64 {
        self.0.get(at).map_or(0, |asset| asset.id)
    }

    fn text(&self, at: usize) -> Option<std::borrow::Cow<'_, str>> {
        self.0.get(at).map(|asset| std::borrow::Cow::Borrowed(asset.name.as_str()))
    }
}

impl ItemSource<u64> for Assets<'_> {}

/// The tile of asset `id`: its art, name, and a 3D badge for a 3D asset.
fn tile(st: &DocState, id: u64, at: usize) -> Tile<'_> {
    let Some(a) = st.doc.assets.get(at).filter(|a| a.id == id).or_else(|| st.doc.asset(id)) else { return Tile::new("") };
    let mut tile = Tile::new(a.name.clone())
        .tooltip(TooltipSpec::new(format!("{}\n{}", a.name, tl!("Double-click to rename"))))
        .thumb(ThumbAspect::SQUARE, move |cx, r| paint_thumb(&cx.painter, (st.uid, st.revision), &st.doc, a, r));
    if a.format_3d.is_some() {
        tile = tile.badge(TileBadge::new(BadgeSlot::StartTop, BadgeKind::Text("3D".into()), Tone::Neutral, None));
    }
    tile
}

/// Run `cmd`, reporting a failure in the status bar.
fn run_command(app: &mut VectorcraftApp, cmd: &str, params: Value) -> Option<Value> {
    app.run(cmd, params).map_err(|e| app.status(e)).ok()
}

/// The asset ids an `assets.add` or `assets.add3D` answer names.
fn assets_of(answer: &Value) -> Vec<u64> {
    answer["assets"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect()
}

/// Export 3D Object: collects objects `ids` (else the selection) as 3D assets (`assets.add3D`), and
/// selects their assets in the panel, including those that were assets already.
pub(crate) fn add_3d(app: &mut VectorcraftApp, ids: Option<&[u64]>) -> Result<(), String> {
    let p = ids.map_or_else(|| json!({}), |ids| json!({ "ids": ids }));
    let r = app.run("assets.add3D", p)?;
    select(app, assets_of(&r));
    Ok(())
}

/// Collect objects `ids` (else the selection) as assets (one of them all with `single`), and select
/// them in the panel.
pub(crate) fn collect(app: &mut VectorcraftApp, ids: Option<&[u64]>, single: bool) {
    let mut p = json!({ "multiple": !single });
    if let Some(ids) = ids {
        p["ids"] = json!(ids);
    }
    if let Some(r) = run_command(app, "assets.add", p) {
        select(app, assets_of(&r));
    }
}

/// `ui.collectForExport`: collects art as assets with `assets.add` (params `p`: its `ids` and `multiple`), then shows
/// the Asset Export panel with those assets selected, also when they were assets already (`added: 0`, no undo
/// step). A `multiple` other than true, false or null (null: as omitted) is refused before anything runs, and when
/// `assets.add` refuses the call the panel is left as it was. Returns `assets.add`'s answer.
pub(crate) fn collect_and_show(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    crate::menus::run::opt_bool(p, "multiple")?;
    let answer = app.run("assets.add", p.clone())?;
    crate::panel_docking::reveal_panel(app, ID)?;
    select(app, assets_of(&answer));
    Ok(answer)
}

/// Does the USDA export of 3D asset `asset` write pictures, for its gradients and patterns, the
/// graphics mapped onto its faces or its library material's maps
/// ([`vectorcraft_engine::cmd::fileio::draws_textures`])? The object is built to find out.
fn writes_textures(doc: &vectorcraft_doc::Document, asset: &ExportAsset) -> bool {
    let nodes = asset.nodes.iter().filter_map(|id| doc.node(*id));
    vectorcraft_render::effects::three_d_meshes_of_in(Some(doc), nodes)
        .is_ok_and(|parts| vectorcraft_engine::cmd::fileio::draws_textures(doc, &parts))
}

/// Export assets `ids` into a picked folder (without a folder picker: the last folder Export for
/// Screens used, else the Desktop); the web downloads them, several as one zip.
pub(crate) fn export(app: &mut VectorcraftApp, ids: Vec<u64>) {
    if io::is_web(app) || !file_asks::can(app, PickKind::Folder) {
        return export_now(app, ids, None);
    }
    // The folder is picked off the UI thread; a cancelled pick drops the export.
    file_asks::ask(app, PickRequest::folder("export"), Owner::Document, move |app, picked| {
        if let Some(path) = picked.first_path() {
            export_now(app, ids, Some(path.to_string_lossy().into_owned()));
        }
        Ok(Value::Null)
    });
}

/// Writes assets `ids` into `folder`, else the remembered folder or the Desktop (the web needs none).
fn export_now(app: &mut VectorcraftApp, ids: Vec<u64>, folder: Option<String>) {
    // 3D assets are written as mesh files (`assets.export3D`), the others as pictures.
    let web = io::is_web(app);
    let Some(st) = app.session.active() else { return };
    let format = |id: &u64| st.doc.asset(*id).and_then(|a| a.format_3d.clone());
    let (three_d, ids): (Vec<u64>, Vec<u64>) = ids.into_iter().partition(|id| format(id).is_some());
    // An OBJ is at least two files, and a USDA with gradients, patterns, graphics or material maps
    // writes pictures beside it. Only the web, which zips several files, needs to know. At the texture
    // size used here an export's first picture always fits its limits, so a USDA alone keeps one.
    let mesh_files: usize = three_d
        .iter()
        .map(|id| {
            let format = format(id);
            let textures = web && format.as_deref() == Some("usda") && st.doc.asset(*id).is_some_and(|a| writes_textures(&st.doc, a));
            usize::from(format.as_deref() == Some("obj")) + 1 + usize::from(textures)
        })
        .sum();
    // Create Sub-folders as the panel menu checks it: on by default, and remembered folders (per
    // row, format or item) are used as Export for Screens uses them (a remembered `subfolders`
    // false beside them would alone put every file in the folder itself).
    let saved = &st.doc.export_settings;
    let mut p = keep_subfolders(saved, json!({ "assets": ids }));
    if let Some(f) = saved.get("folders").and_then(Value::as_str).filter(|f| !matches!(*f, "none" | "")) {
        p["folders"] = json!(f);
    }
    // Match the shared dialog's TIFF defaults, retaining saved choices and other formats.
    if let Some(st) = app.session.active()
        && screen_saved_rows(&st.doc.export_settings)
            .0
            .iter()
            .any(|row| row["format"].as_str().and_then(vectorcraft_engine::cmd::fileio::format).is_some_and(|f| f.id == "tiff"))
    {
        let saved = &st.doc.export_settings;
        let mut settings = saved.get("settings").and_then(Value::as_object).cloned().unwrap_or_default();
        settings.insert("tiff".into(), Value::Object(screen_saved_options(app, saved, "tiff")));
        // Without the keys the export no longer reads, which it would refuse.
        let mut given = Map::from_iter([("settings".to_string(), Value::Object(settings))]);
        drop_unread_screen_settings(&mut given);
        p["settings"] = given.remove("settings").unwrap_or_default();
    }
    if web {
        // The files the export names: rows that make the same file write it once.
        let files = vectorcraft_engine::cmd::asset_export_file_names(&app.session, &p).map_or(0, |files| files.len());
        p["zip"] = json!(files > 1);
    } else {
        let saved = app.session.active().map(|st| st.doc.export_settings.clone()).unwrap_or_default();
        let remembered = || saved.get("folder").and_then(Value::as_str).filter(|f| !f.is_empty()).map(str::to_string);
        let Some(folder) = folder.or_else(remembered).or_else(vectorcraft_engine::cmd::fileio::export_folder) else {
            return app.status("choose a folder to export to".to_string());
        };
        p["folder"] = json!(folder);
        p["openLocation"] = json!(open_location(&saved));
    }
    let mut meshes = json!({ "assets": three_d });
    if web {
        meshes["zip"] = json!(mesh_files > 1);
    } else {
        meshes["folder"] = p["folder"].clone();
        meshes["openLocation"] = p["openLocation"].clone();
    }
    if let Err(e) = write_assets(app, (!three_d.is_empty()).then_some(meshes), (!ids.is_empty()).then_some(p)) {
        app.status(e);
    }
}

/// Runs `assets.export3D` with `meshes`, then `assets.export` with `pictures`. With both, the
/// files there that either would replace are asked about at once, before the first is written.
pub(super) fn write_assets(app: &mut VectorcraftApp, meshes: Option<Value>, pictures: Option<Value>) -> Result<(), String> {
    if let (Some(m), Some(p), false) = (&meshes, &pictures, io::is_web(app)) {
        let asking = io::ReplaceAsk::new(app, "");
        let staged = io::export::stage_joint_assets(app, m.clone(), p.clone())?;
        staged.validate_destinations()?;
        let write = move |app: &mut VectorcraftApp, staged: io::export::JointAssets| {
            let files = staged.replaced(&asking);
            if files.is_empty() { staged.write(app, asking) } else { staged.ask(app, asking, files) }
        };
        // The files of the exports and saves started before are there by then.
        if background::queues(app, Waits::All) {
            let label = format!("Exporting {}", vectorcraft_engine::cmd::fileio::file_name(p["folder"].as_str().unwrap_or_default()));
            let start = move |app: &mut VectorcraftApp| {
                let staged = staged.after_waiting(app);
                write(app, staged).map(|()| Value::Null)
            };
            return background::queue(app, Waits::All, background::Kind::Export, label, start).map(drop);
        }
        return write(app, staged);
    }
    write_both(app, meshes, pictures, &[])
}

/// Writes the `meshes` at once, before the `pictures` start on the background thread; each may
/// replace the files in `allowed`. The pictures wait through mesh confirmation and do not run
/// when the mesh export fails or is canceled.
fn write_both(app: &mut VectorcraftApp, meshes: Option<Value>, pictures: Option<Value>, allowed: &[String]) -> Result<(), String> {
    if let Some(meshes) = meshes {
        let allowed = allowed.to_vec();
        io::save::allow_replacing(app, &allowed);
        let (again_meshes, again_pictures) = (meshes.clone(), pictures.clone());
        let retry: Option<crate::dialogs::confirm::Then> = pictures.as_ref().map(|_| {
            Box::new(move |app: &mut VectorcraftApp| write_assets(app, Some(again_meshes), again_pictures).map(|()| Value::Null))
                as crate::dialogs::confirm::Then
        });
        io::export_files_then(
            app,
            EXPORT_3D,
            meshes,
            Some(Box::new(move |app| {
                if let Some(pictures) = pictures {
                    // The report of the pictures replaces the one of the meshes, whose warnings it keeps.
                    let notes = app.ui.status_notes.take().filter(|(status, _)| *status == app.ui.status).map(|(_, notes)| notes);
                    let notes = notes.unwrap_or_default();
                    match write_pictures(app, pictures, &allowed) {
                        Ok(reply) => io::export::report_after_meshes(app, reply, notes),
                        Err(e) => {
                            io::export::stop_after_meshes(app, e.clone(), notes);
                            return Err(e);
                        }
                    }
                }
                Ok(Value::Null)
            })),
            retry,
        )?;
    } else if let Some(pictures) = pictures {
        write_pictures(app, pictures, allowed)?;
    }
    Ok(())
}

/// Writes the `pictures`, which may replace the files in `allowed`.
fn write_pictures(app: &mut VectorcraftApp, pictures: Value, allowed: &[String]) -> Result<Value, String> {
    io::save::allow_replacing(app, allowed);
    io::export_files(app, EXPORT, pictures)
}

/// Create Sub-folders for the remembered settings `saved`, as Export for Screens opens on it: off
/// for remembered folders `none`, on for any other remembered folders (a folder per row, format or
/// item); without them the remembered `subfolders`, else on for a document without settings or
/// with a preset's rows.
fn subfolders_on(saved: &Map<String, Value>) -> bool {
    match saved.get("folders").and_then(Value::as_str) {
        // An export reads empty folders as none.
        Some("none" | "") => false,
        Some(_) => true,
        None => saved.get("subfolders").and_then(Value::as_bool).unwrap_or_else(|| saved.is_empty() || screen_saved_rows(saved).1.is_some()),
    }
}

/// `p` (params of `assets.settings.set` or `assets.export`) with `subfolders: true` when `saved`
/// makes no Create Sub-folders choice and it is on by default: the export would otherwise write
/// into the folder itself, and settings `p` adds would turn the default off.
fn keep_subfolders(saved: &Map<String, Value>, mut p: Value) -> Value {
    if !saved.contains_key("folders") && !saved.contains_key("subfolders") && subfolders_on(saved) {
        p["subfolders"] = json!(true);
    }
    p
}

/// Open Location after Export for the remembered settings `saved` (on until it is turned off).
fn open_location(saved: &Map<String, Value>) -> bool {
    saved.get("openLocation").and_then(Value::as_bool).unwrap_or(true)
}

/// Open Export for Screens on the Assets tab with assets `ids` checked, showing the Format Settings
/// of format `format`.
fn format_settings(app: &mut VectorcraftApp, ids: &[u64], format: &str) {
    open_export_for_screens_assets(app, Some(ids));
    let Some(ctx) = app.ui_ctx.clone() else { return };
    let Some(dialogs) = app.dialogs() else { return };
    if let Some(Err(e)) = dialogs.with(|h| h.get_mut::<ExportForScreensDialog>().map(|d| d.set_json_field(&ctx, "__settings", json!(format)))) {
        app.status(e);
    }
}

/// What the export settings rows asked for.
enum Settings {
    /// Change the shared settings (`assets.settings.set`).
    Set(Value),
    /// Show a format's Format Settings (in Export for Screens).
    Format(String),
}

/// The Format of the selected 3D assets (all when no asset is selected): a row shown only when there are some, set to their
/// format (blank when they differ). Returns those assets and the format picked for them.
fn format_3d(ui: &mut Ui, st: &DocState, ids: &[u64]) -> Option<(Vec<u64>, &'static str)> {
    // Use document order when nothing is selected, otherwise follow the selected IDs. Only collect
    // IDs when a format is chosen, and stop looking for mixed formats as soon as one differs.
    let all_count = if ids.is_empty() { st.doc.assets.len() } else { 0 };
    let mut three_d = st
        .doc
        .assets
        .iter()
        .take(all_count)
        .chain(ids.iter().filter_map(|id| st.doc.asset(*id)))
        .filter_map(|a| Some((a.id, a.format_3d.as_deref()?)));
    let (first_id, first) = three_d.next()?;
    let current = if three_d.clone().all(|(_, f)| f == first) { FORMATS_3D.iter().position(|f| *f == first) } else { None };
    let entries: Vec<Entry<u8>> = FORMATS_3D.iter().enumerate().map(|(i, f)| Entry::new(i as u8, format_3d_label(f))).collect();
    let label = format!("3D {}", tl!("Format:"));
    let mut picked = None;
    Field::new(label.clone()).show(ui, |ui, _| {
        let value = current.map_or(Mixed::Mixed, |i| Mixed::Same(i as u8));
        let out = Select::new(label.clone(), Bind::given(value), &entries).show(ui);
        picked = out.events.committed().copied().and_then(|i| FORMATS_3D.get(usize::from(i)).copied());
    });
    picked.map(|f| (std::iter::once(first_id).chain(three_d.map(|(id, _)| id)).collect(), f))
}

/// The text of field `key` in `fields`.
fn text_of(fields: &Map<String, Value>, key: &str) -> String {
    fields.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// The document's shared export format rows. Returns the change asked for.
fn settings(ui: &mut Ui, st: &DocState) -> Option<Settings> {
    let (rows, preset) = screen_saved_rows(&st.doc.export_settings);
    let preset = preset.unwrap_or_default().to_string();
    let mut fields =
        Map::from_iter([("formats".to_string(), json!(&rows)), ("preset".to_string(), json!(preset)), ("__settings".to_string(), json!(""))]);
    screen_formats::rows(ui, &mut fields, None);
    let (shown, picked) = (text_of(&fields, "__settings"), text_of(&fields, "preset"));
    let formats = fields.remove("formats").unwrap_or(Value::Null);
    if !shown.is_empty() {
        Some(Settings::Format(shown))
    } else if picked != preset && !picked.is_empty() {
        Some(Settings::Set(json!({ "preset": picked, "subfolders": true })))
    } else if picked != preset || formats.as_array() != Some(&rows) {
        // Rows edited, or Custom picked: the rows as they are, without the preset.
        Some(Settings::Set(keep_subfolders(&st.doc.export_settings, json!({ "formats": formats, "preset": "" }))))
    } else {
        None
    }
}

/// The Save As Preset row while a name is being typed (`saving`): the pick it made, if any. The row
/// keeps the typed name in `__savePreset` and removes it when saved or cancelled. On the pass after
/// Save As Preset (`reveal`), the column scrolls to the row and its name field takes the focus.
fn save_row(ui: &mut Ui, saving: &mut Option<String>, reveal: &mut (bool, bool)) -> Option<PresetPick> {
    let name = saving.as_ref()?;
    let mut fields = Map::from_iter([("__savePreset".to_string(), json!(name))]);
    // The scroll is asked for once; the focus request lasts until the field has the focus.
    let glide = std::mem::take(&mut reveal.0);
    let focus = &mut reveal.1;
    let picked = Lazy::new("ae-save-preset", 24.0).reveal(glide).show(ui, |ui| screen_formats::save_preset_row(ui, &mut fields, focus)).flatten();
    *saving = fields.get("__savePreset").and_then(Value::as_str).map(str::to_string);
    picked
}

/// What the panel saw this frame, acted on once the document is no longer borrowed.
#[derive(Default)]
struct Seen {
    renames: Vec<(u64, String)>,
    dropped: Option<(Vec<u64>, bool)>,
    change: Option<Settings>,
    format_3d: Option<(Vec<u64>, &'static str)>,
    save: Option<PresetPick>,
    tile: Option<TileAct>,
}

/// What a tile's context menu runs.
enum TileAct {
    Export(Vec<u64>),
    Remove(Vec<u64>),
    Rename(u64),
    SelectArtwork(Vec<NodeId>),
    /// Add the selected artwork as assets: one of it all when `true`.
    Collect(bool),
}

/// The context menu of tile `a`, hanging from the grid, which picked the tile unless it was picked already: Export and
/// Remove for the picked assets (`sel`, else `a` alone), Rename, Select Artwork on Canvas, and the selected artwork
/// (`has_art`) added as one asset or as one per object.
fn tile_menu(ui: &mut Ui, opener: &egui::Response, a: &ExportAsset, sel: &[u64], has_art: bool) -> Option<TileAct> {
    let targets = if sel.contains(&a.id) { sel.to_vec() } else { vec![a.id] };
    let count = targets.len().to_string();
    let (export_label, remove_label) = if targets.len() > 1 {
        (crate::i18n::fmt(tl!("Export {count} Assets…"), &[("count", &count)]), crate::i18n::fmt(tl!("Remove {count} Assets"), &[("count", &count)]))
    } else {
        (tl!("Export Asset…").to_string(), tl!("Remove Asset").to_string())
    };
    let shown = Menu::context(a.name.clone(), opener).show(ui, |ui, _| {
        let mut act = None;
        if MenuItem::new(export_label.clone()).show(ui).ran {
            act = Some(TileAct::Export(targets.clone()));
        }
        if MenuItem::new(remove_label.clone()).show(ui).ran {
            act = Some(TileAct::Remove(targets.clone()));
        }
        if MenuItem::new(tl!("Rename")).show(ui).ran {
            act = Some(TileAct::Rename(a.id));
        }
        Divider::horizontal().show(ui);
        if MenuItem::new(tl!("Select Artwork on Canvas")).show(ui).ran {
            act = Some(TileAct::SelectArtwork(a.nodes.clone()));
        }
        Divider::horizontal().show(ui);
        if MenuItem::new(tl!("Add Selected Artwork as One Asset")).enabled(has_art).show(ui).ran {
            act = Some(TileAct::Collect(true));
        }
        if MenuItem::new(tl!("Add Selected Artwork as Multiple Assets")).enabled(has_art).show(ui).ran {
            act = Some(TileAct::Collect(false));
        }
        act
    });
    shown.inner.flatten()
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    // Closed documents' entries go.
    let session = &app.session;
    app.ui.asset_export_panel.docs.retain(|uid, _| session.documents().iter().any(|d| d.uid == *uid));
    let Some(st) = app.session.active() else {
        Text::new(tl!("No document")).shade(Shade::Muted).show(ui);
        return;
    };
    let uid = st.uid;
    let reverts = st.reverts;
    let model = app.ui.asset_export_panel.docs.entry(uid).or_default();
    model.selection.items.retain(|id| st.doc.asset(*id).is_some());
    let grid_id = ui.scope_id().with(("asset-export-grid", uid));
    let mut seen = Seen::default();
    let mut events = Vec::new();
    let mut opener = None;
    let alt = craft::ui::runtime::pointer::frame(&ctx).mods.alt;
    // The footer is measured before the grid: it reads the selection the grid starts the pass with.
    let shown_sel = model.selection.items.clone();
    let asset_count = st.doc.assets.len();
    let has_art = !st.selection.is_empty();
    let (selection, saving, reveal_save) = (&mut model.selection, &mut model.saving, &mut model.reveal_save);
    let (mut export_clicked, mut footer, mut screens) = (false, None, false);
    // The settings scroll in at most half the panel's height, so a long list of format rows stays reachable.
    // The preset name row stays below them, in view when Save As Preset opens it.
    let settings_room = ui.available_height() / 2.0;
    let settings_id = ui.scope_id().with(("asset-export-settings", uid));
    let mut settings_part = |ui: &mut Ui| {
        Stack::new().id(settings_id).label(tl!("Export Settings")).fill_width().scroll(Scroll::vertical()).room_height(settings_room).show(
            ui,
            |ui, _| {
                crate::panels::section(tl!("Export Settings")).show(ui, |ui, _| {
                    seen.change = settings(ui, st);
                    seen.format_3d = format_3d(ui, st, &shown_sel);
                });
            },
        );
        seen.save = save_row(ui, saving, reveal_save);
        Row::new().fill_width().align(RowAlign::End).show(ui, |ui, _| {
            let label = if shown_sel.is_empty() || shown_sel.len() == asset_count {
                tl!("Export").to_string()
            } else {
                crate::i18n::fmt(tl!("Export {count} Selected"), &[("count", &shown_sel.len().to_string())])
            };
            let button = Button::new(label)
                .variant(Variant::PRIMARY)
                .enabled(asset_count != 0)
                .tooltip(TooltipSpec::new(tl!("Export the selected assets (else all of them)")))
                .show(ui);
            export_clicked = clicked(&button);
        });
    };
    let mut bar_part = |ui: &mut Ui| {
        // The first action sits at the end edge, so Remove comes first and Add stands before it.
        let remove = FooterAction::new(IconSpec::svg(IconId::new("trash-2")), tl!("Remove Selected Assets")).enabled(!shown_sel.is_empty());
        let add = FooterAction::new(IconSpec::svg(IconId::new("plus")), tl!("Add Selected Artwork (Alt: as one asset)")).enabled(has_art);
        let (bar, leading) = FooterBar::actions([remove, add]).show_footer_leading(ui, |ui, _| {
            IconButton::new(IconSpec::svg(IconId::new("monitor"))).label(tl!("Export for Screens…")).show(ui).response
        });
        screens = leading.is_some_and(|r| clicked(&r));
        footer = Some(bar);
    };
    let drop_art = move || DropAction::<PanelDrag>::new(move |p| p.artwork_for(uid, reverts).is_some());
    let dropped = if st.doc.assets.is_empty() {
        // The drop area fills the room above the settings and keeps the notice's content height in a scrolling column.
        let footed = Stack::new().fill().footer(|ui, _| bar_part(ui));
        let zone = footed.show(ui, |ui, _| {
            Stack::new()
                .label(tl!("Asset Export"))
                .fill()
                .scroll(Scroll::vertical())
                .show(ui, |ui, _| {
                    let zone = drop_art().sizing(Sizing::Fill).show(ui, |ui, _| {
                        Stack::new().fill_width().pad(Pad::Control).pad_edges(PadEdges::Inline).show(ui, |ui, _| {
                            Notice::new(Tone::Neutral, tl!("Drag art here, or select it and click +. Hold Alt for one asset of several objects."))
                                .title(tl!("No assets"))
                                .icon(NoticeIcon::Custom(IconSpec::svg(IconId::new("share-2"))))
                                .layout(NoticeLayout::Centred)
                                .show(ui);
                        });
                    });
                    settings_part(ui);
                    zone
                })
                .inner
        });
        zone.inner.flatten().and_then(|zone| zone.output.dropped)
    } else {
        // The grid takes the room the settings, Export and the footer bar leave.
        let footed = Stack::new().fill().footer(|ui, _| {
            settings_part(ui);
            bar_part(ui);
        });
        let zone = footed.show(ui, |ui, _| {
            drop_art().sizing(Sizing::Fill).show(ui, |ui, _| {
                let items = Assets(&st.doc.assets);
                let grid =
                    TileGrid::<u64>::new(tl!("Assets")).id(grid_id).select(SelectMode::Multi).selection(Bind::bound(&mut *selection)).rename(true);
                let out = grid.show_items(ui, &items, &mut |id, item| tile(st, *id, item.at));
                opener = Some(out.response.response.clone());
                events = out.response.events;
            })
        });
        zone.inner.and_then(|zone| zone.output.dropped)
    };
    if let Some(payload) = dropped
        && let Some(ids) = payload.artwork_for(uid, reverts)
    {
        seen.dropped = Some((ids.iter().map(|id| id.0).collect(), alt));
    }
    for event in events {
        match event {
            CollectionEvent::Activate(id) => request_rename(&ctx, grid_id, &id),
            CollectionEvent::ContextMenu(request) => model.menu = Some(request.key),
            CollectionEvent::Rename(edit) => {
                let ended = matches!(edit.phase(), Some(GesturePhase::Commit) | None);
                if let Some(rename) = edit.value().filter(|_| ended) {
                    let text = rename.name.trim();
                    if !text.is_empty() && st.doc.asset(rename.key).is_some_and(|a| a.name != text) {
                        seen.renames.push((rename.key, text.to_string()));
                    }
                }
            }
            _ => {}
        }
    }
    let sel = &model.selection.items;
    if let (Some(id), Some(opener)) = (model.menu, &opener)
        && let Some(a) = st.doc.asset(id)
    {
        seen.tile = tile_menu(ui, opener, a, sel, has_art);
    }
    // Capture action targets before any commands can change the document or selection.
    // An idle pass needs only the asset count and the borrowed selection above.
    let footer_pick = footer.as_ref().and_then(|f| f.picked.map(|i| (i, f.mods.alt)));
    let export_targets = if matches!(&seen.change, Some(Settings::Format(_))) || screens || export_clicked {
        if sel.is_empty() { st.doc.assets.iter().map(|a| a.id).collect() } else { sel.to_vec() }
    } else {
        Vec::new()
    };
    let remove_targets = if matches!(footer_pick, Some((0, _))) { sel.to_vec() } else { Vec::new() };
    // Act on what the panel saw (the document is no longer borrowed).
    for (id, name) in seen.renames {
        run_command(app, "assets.rename", json!({ "asset": id, "name": name }));
    }
    if let Some((ids, single)) = seen.dropped {
        collect(app, Some(&ids), single);
    }
    match seen.change {
        Some(Settings::Set(p)) => {
            run_command(app, "assets.settings.set", p);
        }
        Some(Settings::Format(f)) => format_settings(app, &export_targets, &f),
        None => {}
    }
    if let Some(pick) = seen.save {
        preset(app, uid, pick);
    }
    if let Some((assets, format)) = seen.format_3d {
        run_command(app, "assets.set3DFormat", json!({ "assets": assets, "format": format }));
    }
    match footer_pick {
        Some((0, _)) => remove_selected(app, &remove_targets),
        Some((_, alt)) => collect(app, None, alt),
        None => {}
    }
    if screens {
        open_export_for_screens_assets(app, Some(&export_targets));
    }
    if export_clicked {
        export(app, export_targets);
    }
    match seen.tile {
        Some(TileAct::Export(targets)) => export(app, targets),
        Some(TileAct::Remove(targets)) => remove_selected(app, &targets),
        Some(TileAct::Rename(id)) => request_rename(&ctx, grid_id, &id),
        Some(TileAct::SelectArtwork(ids)) => {
            run_command(app, "select.set", json!({ "ids": ids }));
        }
        Some(TileAct::Collect(single)) => collect(app, None, single),
        None => {}
    }
}

/// Removes assets `sel` and clears the panel's selection.
fn remove_selected(app: &mut VectorcraftApp, sel: &[u64]) {
    run_command(app, "assets.remove", json!({ "assets": sel }));
    select(app, Vec::new());
}

/// Sets which preset document `doc` (uid) has applied.
fn set_applied(app: &mut VectorcraftApp, doc: u64, name: Option<String>) {
    app.ui.asset_export_panel.docs.entry(doc).or_default().applied = name;
}

/// Turns off, in every document and in an open Export for Screens, an applied preset that was deleted or is no longer
/// in the list. A preset saved under the same name, by a later step of the same batch too, is then not taken for the
/// one applied before. Runs before and after every command, and once a frame for what ran outside
/// [`VectorcraftApp::run`].
pub(crate) fn drop_deleted_presets(app: &mut VectorcraftApp) {
    static BUILT_IN: LazyLock<Vec<String>> = LazyLock::new(|| screen_export_builtin_presets().into_iter().map(|p| p.name).collect());
    let deleted = app.session.take_deleted_export_presets();
    let saved = &app.session.prefs.screen_export_presets;
    let gone = |name: &str| deleted.contains(name) || !(BUILT_IN.iter().any(|b| b == name) || saved.iter().any(|p| p.name == name));
    for doc in app.ui.asset_export_panel.docs.values_mut() {
        if doc.applied.as_deref().is_some_and(gone) {
            doc.applied = None;
        }
    }
    drop_screens_preset(app, gone);
}

/// Applies the preset `name` to the shared settings of document `doc` (uid).
fn apply_preset(app: &mut VectorcraftApp, doc: u64, name: &str) -> Result<(), String> {
    app.run("assets.settings.set", json!({ "exportPreset": name })).map(|_| set_applied(app, doc, Some(name.to_string())))
}

/// Act on a preset pick for document `doc` (uid): a preset applied to the shared settings, the
/// shared settings saved as one, a saved one deleted, presets imported from a file or the current
/// one written to a file.
pub(crate) fn preset(app: &mut VectorcraftApp, doc: u64, pick: PresetPick) {
    let done = match pick {
        PresetPick::Apply(p) => apply_preset(app, doc, p["name"].as_str().unwrap_or_default()),
        PresetPick::Save(name) => {
            let settings = preset_settings(app, doc);
            // The name as saved (trimmed and capped).
            app.run("document.exportPresets.save", json!({ "name": name, "settings": settings })).map(|r| {
                let d = app.ui.asset_export_panel.docs.entry(doc).or_default();
                d.applied = Some(r["name"].as_str().unwrap_or_default().to_string());
                d.saving = None;
            })
        }
        // The command turns the preset off where it is applied ([`drop_deleted_presets`]).
        PresetPick::Delete(name) => app.run("document.exportPresets.delete", json!({ "name": name })).map(|_| ()),
        // The file asks report when they are answered.
        PresetPick::Import => return screen_formats::import_presets(app, report::<Vec<String>>),
        PresetPick::Export(name) => return screen_formats::export_preset(app, &name, report::<String>),
    };
    report(app, done);
}

/// Reports a failed preset action in the status bar; a cancelled file ask says nothing.
fn report<T>(app: &mut VectorcraftApp, done: Result<T, String>) {
    if let Err(e) = done
        && e != "cancelled"
    {
        app.status(e);
    }
}

/// What Save Preset saves for document `doc` (uid): the preset the panel applied to this document,
/// with the document's current shared settings over it, replacing its format choice; else the
/// shared settings alone.
fn preset_settings(app: &VectorcraftApp, doc: u64) -> Value {
    let shared = shared_settings(app).as_object().cloned().unwrap_or_default();
    let current = app.ui.asset_export_panel.docs.get(&doc).and_then(|d| d.applied.clone()).filter(|name| !name.is_empty());
    let Some(current) = current else { return Value::Object(shared) };
    let list = screen_export_preset_list(&app.session.prefs.screen_export_presets);
    let Some(applied) = list.as_array().and_then(|rows| rows.iter().find(|p| p["name"] == current.as_str())).and_then(|p| p["settings"].as_object())
    else {
        return Value::Object(shared);
    };
    let Some(st) = app.session.active() else { return Value::Object(shared) };
    if st.uid != doc {
        return Value::Object(shared);
    }
    let mut settings = applied.clone();
    if shared.contains_key("preset") {
        settings.remove("formats");
    }
    if shared.contains_key("formats") {
        settings.remove("preset");
    }
    settings.extend(shared);
    drop_unread_screen_settings(&mut settings);
    Value::Object(settings)
}

/// The settings the panel shows, as a preset keeps them: the shared settings and effective folder
/// choice, with the row shown when the document has no rows or mobile/density preset of its own.
fn shared_settings(app: &VectorcraftApp) -> Value {
    let Some(st) = app.session.active() else { return json!({}) };
    let saved = &st.doc.export_settings;
    let mut settings: Map<String, Value> =
        SCREEN_SETTINGS_KEYS.iter().filter_map(|k| Some((k.to_string(), saved.get(*k).filter(|v| !v.is_null())?.clone()))).collect();
    let (rows, preset) = screen_saved_rows(saved);
    if let Some(folders) = saved.get("folders").filter(|v| !v.is_null()) {
        settings.insert("folders".into(), folders.clone());
    } else if preset.is_some() && settings.get("subfolders").and_then(Value::as_bool) == Some(false) {
        settings.insert("folders".into(), json!("none"));
    }
    if preset.is_none() {
        settings.remove("preset");
        if !settings.get("formats").and_then(Value::as_array).is_some_and(|a| a.iter().any(Value::is_object)) {
            settings.insert("formats".into(), json!(rows));
        }
    }
    drop_unread_screen_settings(&mut settings);
    Value::Object(settings)
}

/// All assets of the active document, in panel order.
fn all_assets(app: &VectorcraftApp) -> Vec<u64> {
    app.session.active().map(|st| st.doc.assets.iter().map(|a| a.id).collect()).unwrap_or_default()
}

/// The selected assets, else all of them.
fn selected_or_all(app: &VectorcraftApp) -> Vec<u64> {
    let sel = selected(app);
    if sel.is_empty() { all_assets(app) } else { sel }
}

/// What the panel menu's rows and commands read from the active document.
struct Facts {
    uid: u64,
    has_art: bool,
    has_assets: bool,
    has_selected: bool,
    subfolders: bool,
    open_location: bool,
    /// The format Format Settings opens on.
    format: &'static str,
    /// The preset applied to this document ("" for none).
    applied: String,
    /// The applied preset is a saved one, not a built-in.
    saved: bool,
    /// The applied preset is in the list.
    known: bool,
}

impl Facts {
    fn of(app: &VectorcraftApp) -> Option<Facts> {
        let st = app.session.active()?;
        let saved = &st.doc.export_settings;
        let applied = app.ui.asset_export_panel.docs.get(&st.uid).and_then(|d| d.applied.clone()).unwrap_or_default();
        let list = screen_export_preset_list(&app.session.prefs.screen_export_presets);
        let rows = list.as_array().map(Vec::as_slice).unwrap_or_default();
        let known = !applied.is_empty() && rows.iter().any(|p| p["name"] == applied.as_str());
        Some(Facts {
            uid: st.uid,
            has_art: !st.selection.is_empty(),
            has_assets: !st.doc.assets.is_empty(),
            has_selected: held_selection(app, st.uid).iter().any(|id| st.doc.asset(*id).is_some()),
            subfolders: subfolders_on(saved),
            open_location: open_location(saved),
            format: screen_formats::settings_format(&screen_saved_rows(saved).0),
            saved: known && rows.iter().any(|p| p["name"] == applied.as_str() && p["builtIn"] == false),
            known,
            applied,
        })
    }
}

/// The command of panel row `name` (`ui.assetExport.<name>`) with `params`.
fn row(name: &str, params: Value) -> PanelRow {
    PanelRow::Command(CommandRef::with_params(format!("{PREFIX}{name}"), params))
}

/// The panel (≡) menu, in production order.
pub(crate) fn menu_rows(app: &VectorcraftApp) -> Vec<PanelRow> {
    let mut rows = vec![
        row("add", json!({ "multiple": false })),
        row("add", json!({ "multiple": true })),
        row("add3D", Value::Null),
        PanelRow::Separator,
        row("selectAll", Value::Null),
        row("remove", Value::Null),
        PanelRow::Separator,
        row("exportForScreens", Value::Null),
        row("formatSettings", Value::Null),
        PanelRow::Separator,
        row("subfolders", Value::Null),
    ];
    // The web downloads the files: there is no location to open.
    if !io::is_web(app) {
        rows.push(row("openLocation", Value::Null));
    }
    rows.push(PanelRow::Separator);
    // Custom: no preset. The checked preset's row turns it off.
    rows.push(row("applyPreset", json!({ "name": "" })));
    let list = screen_export_preset_list(&app.session.prefs.screen_export_presets);
    let names = list.as_array().into_iter().flatten().filter_map(|p| p["name"].as_str());
    rows.extend(names.map(|name| row("applyPreset", json!({ "name": name, "toggle": true }))));
    rows.push(PanelRow::Separator);
    rows.extend(["savePresetAs", "saveChanges", "deletePreset", "importPreset", "exportPreset"].map(|name| row(name, Value::Null)));
    rows
}

/// The states of the panel menu's rows for the active document: all off without one.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let facts = Facts::of(app);
    for panel_row in menu_rows(app) {
        let PanelRow::Command(command) = panel_row else { continue };
        let row = command.id.strip_prefix(PREFIX).unwrap_or_default();
        let state = match (&facts, row) {
            (None, _) => CommandState::new().enabled(false),
            (Some(f), "add" | "add3D") => CommandState::new().enabled(f.has_art),
            (Some(f), "selectAll") => CommandState::new().enabled(f.has_assets),
            (Some(f), "remove") => CommandState::new().enabled(f.has_selected),
            (Some(f), "subfolders") => CommandState::new().checked(f.subfolders),
            (Some(f), "openLocation") => CommandState::new().checked(f.open_location),
            (Some(f), "applyPreset") => CommandState::new().checked(match command.params["name"].as_str() {
                None | Some("") => !f.known,
                Some(name) => f.applied == name,
            }),
            (Some(f), "saveChanges" | "deletePreset") => CommandState::new().enabled(f.saved),
            (Some(f), "exportPreset") => CommandState::new().enabled(f.known),
            _ => CommandState::new(),
        };
        let title = match row {
            "applyPreset" => match command.params["name"].as_str() {
                None | Some("") => tl!("Custom").to_string(),
                Some(name) => name.to_string(),
            },
            "add" if command.params["multiple"] == true => tl!("Add Selected Artwork as Multiple Assets").to_string(),
            row => tl!(menu_label(row)).to_string(),
        };
        states.set(command, state.title(title));
    }
}

/// The English label of the panel menu's row `row` (`ui.assetExport.<row>`); Add Selected Artwork as Multiple Assets
/// and the presets' rows are named by [`menu_states`].
fn menu_label(row: &str) -> &'static str {
    match row {
        "add" => "Add Selected Artwork as One Asset",
        "add3D" => "Export 3D Object",
        "selectAll" => "Select All Assets",
        "remove" => "Remove Selected Assets",
        "exportForScreens" => "Export for Screens…",
        "formatSettings" => "Format Settings…",
        "subfolders" => "Create Sub-folders",
        "openLocation" => "Open Location after Export",
        "savePresetAs" => "Save As Preset…",
        "saveChanges" => "Save Changes",
        "deletePreset" => "Delete Preset",
        "importPreset" => "Import Preset…",
        "exportPreset" => "Export Preset…",
        _ => "",
    }
}

/// Runs the panel menu command `id` (`ui.assetExport.*`); `None` when `id` is not one of them.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    let name = id.strip_prefix(PREFIX)?;
    let Some(f) = Facts::of(app) else { return Some(Err(tl!("No document").to_string())) };
    let uid = f.uid;
    let done: Result<(), String> = match name {
        "add" => {
            collect(app, None, !params["multiple"].as_bool().unwrap_or(false));
            Ok(())
        }
        "add3D" => add_3d(app, None),
        "selectAll" => {
            let all = all_assets(app);
            select(app, all);
            Ok(())
        }
        "remove" => {
            let sel = selected(app);
            remove_selected(app, &sel);
            Ok(())
        }
        "exportForScreens" => {
            let targets = selected_or_all(app);
            open_export_for_screens_assets(app, Some(&targets));
            Ok(())
        }
        "formatSettings" => {
            let targets = selected_or_all(app);
            format_settings(app, &targets, f.format);
            Ok(())
        }
        "subfolders" => app.run("assets.settings.set", json!({ "subfolders": !f.subfolders })).map(|_| ()),
        "openLocation" => app.run("assets.settings.set", json!({ "openLocation": !f.open_location })).map(|_| ()),
        "applyPreset" => match (params["name"].as_str(), params.get("toggle").map_or(Some(false), Value::as_bool)) {
            (None, _) => Err("missing `name`: a preset of document.exportPresets.list, or \"\" for none".to_string()),
            (_, None) => Err("`toggle` must be true or false".to_string()),
            // Custom, and the checked preset's row, turn the preset off and keep the settings.
            (Some(name), Some(toggle)) if name.is_empty() || (toggle && f.known && f.applied == name) => {
                set_applied(app, uid, None);
                Ok(())
            }
            (Some(name), _) => apply_preset(app, uid, name),
        },
        "savePresetAs" => {
            if let Some(d) = doc_panel(app) {
                d.saving = Some(String::new());
                d.reveal_save = (true, true);
            }
            Ok(())
        }
        "saveChanges" if f.saved => {
            preset(app, uid, PresetPick::Save(f.applied));
            Ok(())
        }
        "deletePreset" if f.saved => {
            preset(app, uid, PresetPick::Delete(f.applied));
            Ok(())
        }
        "importPreset" => {
            preset(app, uid, PresetPick::Import);
            Ok(())
        }
        "exportPreset" if f.known => {
            preset(app, uid, PresetPick::Export(f.applied));
            Ok(())
        }
        "saveChanges" | "deletePreset" | "exportPreset" => Err(tl!("Apply a saved preset first").to_string()),
        _ => return None,
    };
    Some(done.map(|()| Value::Null))
}
