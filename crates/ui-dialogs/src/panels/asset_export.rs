//! What the dialogs and panels of this crate use of the app's `panels::asset_export`.

use crate::VectorcraftApp;
use craft::theme::variant::Tone;
use craft::ui::tile_grid::{BadgeKind, BadgeSlot, TileBadge};
use egui::{Color32, Rect};
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use vectorcraft_doc::{ColorMode, Document, ExportAsset, Node, NodeId};

/// The versions of an asset's objects ([`super::node_version`]), back to front: the identity of its look.
type Look = Vec<u64>;

/// A document (uid) at one revision.
type Revision = (u64, u64);

/// The key of an asset thumbnail: its objects' look, the size, a CMYK document with Document Setup ›
/// Don't Fill Open Paths, the definitions its objects draw by name ([`super::definitions`]) with what pictures show
/// besides the document ([`super::picture_key`]), and the stroke trimming generation.
type ThumbKey = (Look, u32, (bool, bool), (u64, u64), u64);

/// The asset thumbnails kept, each with which making of it this is
/// ([`crate::ink_retry::KeptPicture::tries`]) and the documents (uid) that showed it: one made again takes the place of
/// the one before.
type Thumbs = crate::graphics::ShownPictures<ThumbKey, (u64, egui::TextureHandle, Arc<Mutex<HashSet<u64>>>), 512>;

thread_local! {
    static THUMBS: crate::graphics::TexCache<Thumbs> = crate::graphics::TexCache::default();
    static DROPS: Cell<u64> = const { Cell::new(0) };
}

/// Drops the asset thumbnails that none of the `open` documents (uids) showed, also from the recordings of panels.
pub fn forget_closed_thumbs(open: &[u64]) {
    let mut dropped = false;
    THUMBS.with(|c| {
        c.borrow_mut().retain(|(.., shown_by)| {
            let shown_by = shown_by.lock().unwrap_or_else(PoisonError::into_inner);
            let kept = open.iter().any(|uid| shown_by.contains(uid));
            dropped |= !kept;
            kept
        });
    });
    if dropped {
        DROPS.with(|n| n.set(n.get() + 1));
    }
}

/// How many times [`forget_closed_thumbs`] has dropped thumbnails. A recorded view of thumbnails is drawn again when this
/// changes: a closed document that reopens has the same uid and revision.
pub fn thumb_drops() -> u64 {
    DROPS.with(Cell::get)
}

/// Asset `a` of `doc` (document uid and revision `revision`) fitted into `r` on white. Rendered once
/// per size and look of its objects and of the document's color mode (a CMYK document's objects
/// are drawn through ink planes), its symbols, patterns, brushes, images and swatches, the active color settings and
/// profile generation, the installed plug-ins, pure CMYK black as the canvas shows it and stroke trimming,
/// and again while it lacks a CMYK image for want of memory ([`crate::ink_retry`]). The panel and Export
/// for Screens share these pictures, so both show the image once there is memory.
pub fn paint_thumb(painter: &egui::Painter, revision: Revision, doc: &Arc<Document>, a: &ExportAsset, r: Rect) {
    thread_local! {
        static RENDERER: vectorcraft_render::KeptRenderer = vectorcraft_render::KeptRenderer::new();
        /// The versions of each asset's objects in one document revision (no tree walks per frame).
        static KEYS: RefCell<(Revision, HashMap<u64, Look>)> = RefCell::new(Default::default());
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
        k.1.entry(a.id).or_insert_with(|| ids().iter().filter_map(|id| doc.node_arc(*id)).map(super::node_version).collect()).clone()
    });
    let px = (r.width() * painter.ctx().pixels_per_point()).round().max(8.0) as u32;
    let drawn = (doc.color_mode == ColorMode::Cmyk, doc.setup.dont_fill_open_paths);
    let by_name = (super::definitions(doc), super::picture_key());
    let key = (nodes, px, drawn, by_name, vectorcraft_render::effects::stroke::trim_generation());
    let kept = crate::ink_retry::KeptPicture::new(painter.ctx(), "asset-thumbs", &key);
    let tries = kept.tries();
    let ctx = painter.ctx();
    let shown = THUMBS.with(|c| {
        c.borrow_mut().get(ctx, &key, |(made, ..)| *made == tries).map(|(_, tex, shown_by)| {
            shown_by.lock().unwrap_or_else(PoisonError::into_inner).insert(revision.0);
            tex.clone()
        })
    });
    let tex = shown.or_else(|| {
        let art: Vec<&Node> = ids().iter().filter_map(|id| doc.node(*id)).collect();
        let color = kept.draw(|| RENDERER.with(|rr| thumb_image(&mut rr.borrow_mut(), doc, &art, px)))?;
        let tex = ctx.load_texture(format!("asset-thumb-{}", a.id), color, egui::TextureOptions::LINEAR);
        let shown_by = Arc::new(Mutex::new(HashSet::from([revision.0])));
        THUMBS.with(|c| c.borrow_mut().insert(ctx, key, (tries, tex.clone(), shown_by)));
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
    let preview = vectorcraft_render::RenderOptions::for_preview();
    let opts = vectorcraft_render::RenderOptions { image_mips: true, precise: true, supersample: true, ..preview };
    const PAPER: Option<[u8; 4]> = Some([255, 255, 255, 255]);
    // The files of a layer leave out its template sublayers.
    let shown = |n: &&Node| {
        let n = Arc::new((*n).clone());
        Document::with_all_template_sublayers_emptied(&n).unwrap_or(n)
    };
    let art: Vec<Arc<Node>> = art.iter().map(shown).collect();
    let img = match art.as_slice() {
        [one] => r.render_node_thumbnail_words_with(doc, one, px, PAPER, &opts),
        _ => r.render_node_thumbnail_words_with(doc, &Node::group(NodeId(0), art), px, PAPER, &opts),
    }?;
    Some(crate::canvas::color_image_owned(img))
}

/// The badge that marks a 3D asset's tile.
pub fn badge_3d() -> TileBadge {
    TileBadge::new(BadgeSlot::StartTop, BadgeKind::Text("3D".into()), Tone::Neutral, None)
}

/// Does the USDA export of 3D asset `asset` write pictures, for its gradients and patterns, the
/// graphics mapped onto its faces or its library material's maps
/// ([`vectorcraft_engine::cmd::fileio::draws_textures`])? The object is built to find out.
fn writes_textures(doc: &Document, asset: &ExportAsset) -> bool {
    let nodes = || asset.nodes.iter().filter_map(|id| doc.node(*id));
    let doc = &*vectorcraft_render::effects::three_d_document(doc, nodes());
    vectorcraft_render::effects::three_d_meshes_of_in(Some(doc), nodes())
        .is_ok_and(|parts| vectorcraft_engine::cmd::fileio::draws_textures(doc, &parts))
}

/// Assets `ids` of `doc` as (the 3D assets, which `assets.export3D` writes as mesh files; the others, exported as
/// pictures), each in the order given.
pub fn split_3d(doc: &Document, ids: Vec<u64>) -> (Vec<u64>, Vec<u64>) {
    let solids = ids_3d(doc);
    ids.into_iter().partition(|id| solids.contains(id))
}

/// The ids of `doc`'s 3D assets.
fn ids_3d(doc: &Document) -> HashSet<u64> {
    doc.assets.iter().filter(|a| a.format_3d.is_some()).map(|a| a.id).collect()
}

/// Whether assets `ids` of `doc` (all its assets when `ids` is empty) are 3D assets alone: the picture format rows then
/// apply to none of them. False without assets.
pub fn only_3d(doc: &Document, ids: &[u64]) -> bool {
    let solids = ids_3d(doc);
    if ids.is_empty() { !solids.is_empty() && solids.len() == doc.assets.len() } else { ids.iter().all(|id| solids.contains(id)) }
}

/// Why the picture format rows are off for 3D assets alone.
pub fn only_3d_reason() -> &'static str {
    tl!("3D assets are written in the 3D Format set in the Asset Export panel.")
}

/// Why the settings that name and sort the pictures' files are off for 3D assets alone.
pub(crate) fn only_3d_names_reason() -> &'static str {
    tl!("3D assets keep their own names and go into the export folder itself.")
}

/// The `assets.export3D` params that write 3D assets `ids` of `doc` beside pictures: into `folder` with Open Location
/// as given or, without one, as the web's downloads (several files as one ZIP).
pub fn mesh_params(doc: &Document, ids: &[u64], folder: Option<(&str, bool)>) -> Value {
    let Some((folder, open_location)) = folder else {
        // An OBJ is at least two files, and a USDA with gradients, patterns, graphics or material maps writes
        // pictures beside it. At the texture size used here an export's first picture always fits its limits,
        // so a USDA alone keeps one.
        let several = |a: &ExportAsset| match a.format_3d.as_deref() {
            Some("obj") => true,
            Some("usda") => writes_textures(doc, a),
            _ => false,
        };
        let zip = ids.len() > 1 || ids.iter().filter_map(|id| doc.asset(*id)).any(several);
        return json!({ "assets": ids, "zip": zip });
    };
    json!({ "assets": ids, "folder": folder, "openLocation": open_location })
}

/// Open Location after Export for the remembered settings `saved` (on until it is turned off).
pub fn open_location(saved: &Map<String, Value>) -> bool {
    saved.get("openLocation").and_then(Value::as_bool).unwrap_or(true)
}

/// Runs `assets.export3D` with `meshes`, then the `pictures` command with its params. With both, they
/// are one export: the files there that either would replace are asked about at once, before the first
/// is written; on the web, neither downloads when the other fails.
pub(crate) fn write_assets(
    app: &mut VectorcraftApp,
    meshes: Option<serde_json::Value>,
    pictures: Option<crate::io::export::PictureExport>,
) -> Result<(), String> {
    app.panels_asset_export_write_assets(meshes, pictures)
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{Document, Node};

    /// How many asset thumbnails this thread keeps.
    pub fn thumb_count() -> usize {
        super::THUMBS.with(|c| c.borrow().len())
    }

    /// `thumb_image` of this module.
    pub fn thumb_image(r: &mut vectorcraft_render::Renderer, doc: &Document, art: &[&Node], px: u32) -> Option<egui::ColorImage> {
        super::thumb_image(r, doc, art, px)
    }
}
