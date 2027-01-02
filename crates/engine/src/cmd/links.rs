//! Linked images (File → Place with Link): finding their files, telling when they changed, and
//! reading them again.
//!
//! A linked image keeps its file's absolute path, the path relative to the document (written on
//! save), the file's size, modification time and hash ([`LinkInfo`]), and a low-resolution
//! preview that the document saves in place of the pixels ([`ImageBlob::proxy`]). A file is looked
//! for at its path, then at its relative path and by name in the document's folder. When a
//! document opens ([`resolve`]), the files found unchanged are read again, modified ones follow
//! Preferences → File Handling → Update Links, and missing ones show their preview.
//!
//! `links.check` reports, `links.update` reads modified files again, `links.relink` points images
//! at other files. A file read again takes the image's place as its Placement Options say
//! ([`PlacementOptions`]: keep the bounds or the transforms, fit or fill the bounds…).
//!
//! The Links panel lists every image (`links.list`) with its Link Info (`links.info`); Go To
//! selects one (`links.goTo`), Embed keeps a linked file's pixels in the document
//! (`links.embed`) and Unembed writes an embedded image to a file it then links to
//! (`links.unembed`).
//!
//! Placed documents ([`PlacedDocument`], VectorCraft documents and PDF or `.ai` pages placed with
//! Link) link to their files the same way: checking, updating, relinking and finding them on open
//! work alike, and they are listed. Embed (Break Link) turns one into an editable copy of its art.

use std::borrow::Cow;
#[cfg(test)]
use std::cell::Cell;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use craft_docpath::PathKind;
use craft_geom::{Affine, FillRule, Homography, PathData, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_brush::stored_art::StoredArt;
use vectorcraft_color::cms::{self, Cms};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::color_mask::ColorMask;
use vectorcraft_doc::links::{Align, DROPPED_PATH, LinkGiven, Preserve, ShownFile, dropped_path_key, hash_bytes, hash_reader, path_separators};
use vectorcraft_doc::placed_document::key_for;
use vectorcraft_doc::separated::PlateFile;
use vectorcraft_doc::source::{Source, SourceError};
use vectorcraft_doc::source_icc::{InkSource, watch_inks_within};
use vectorcraft_doc::swatches::{colorizes_transparency_with, is_process_black};
use vectorcraft_doc::{
    Appearance, ChangedMasks, ColorMode, DataValue, Document, GraySource, ImageBlob, ImageObject, LinkInfo, LinkedPixels, Node, NodeId, NodeKind,
    PageBox, PlacedDocument, PlacementOptions, Selection, StoredPlace, StoredRoot,
};
pub use vectorcraft_flatten::plates::with_brush_art;
pub(super) use vectorcraft_flatten::plates::{document_plate_usage, mapped_plate_names, rename_image_plates, visit_plate_images};
pub(crate) use vectorcraft_import::load::{kept_unread, readable, readable_and_kept};

use super::fileio::{self, FileBytes, RasterImage, absolute_path, file_created, file_stamp, read_file, write_data_file};
use super::place::dcs::{PlateComparison, PlateFingerprints, compare_plate_files, compare_plate_files_with};
use super::place::document::ColorsShown;
use super::{
    CommandSpec, EngineError, Result, Session, bad, cmd, has_doc, ids_param, object_param, recorded_switch_or, recorded_text, str_param, switch_or,
    text_param,
};

mod contents;
mod read_room;
mod relink_files;
mod update_files;

pub(crate) use contents::{LinkContents, Scanned};
use read_room::ReadRoom;
#[cfg(test)]
pub(crate) use read_room::with_limit;
pub(super) use read_room::{name_still_left, says_left_unread};

pub use relink_files::{RelinkCall, RelinkJob, RelinkLinks, RelinkRead};
use relink_files::{RelinkFailure, RelinkFile, RelinkTarget};
use update_files::{FilePlaces, FileToUpdate, Updated};
pub use update_files::{UpdateJob, UpdateRead};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "view.showMissingLinks", "Show Missing Links", ["View"], None,
            "{on?: bool (default: toggle)} show non-printing red outlines and badges on missing linked images and placed documents in the active document; transient view state, no undo step; reads no files (the desktop app scans in the background, links.marked inspects now) → {on}",
            has_doc, show_missing_links),
        cmd!(query "links.marked", "Marked Missing Links", [], None,
            "{} inspect missing links now; only visible image objects and placed documents are marked, and none when the toggle is off; a caller whose read folders do not cover the same files as the document's, or a script command, gets its own answer and the canvas markers stay as they are → {on, images: [{id, bounds: [x0, y0, x1, y1]}]}",
            has_doc, marked),
        cmd!(
            query "links.check",
            "Check Links",
            [],
            None,
            "{ids?: [image or placed document ids] (default: every linked image and placed document, in the layers and in opacity-mask art, symbols, graph designs, patterns and the art of stored brushes)} where each linked file is and whether it changed since it was read → {links: [{name, path?, status: ok|modified|missing, ids, found?: path (found away from its path: relative to the document, or by name in its folder), preview: true (showing the low-resolution preview, not the file), refused?: why the path is not followed (another computer, a device or a URL: missing if the file is not found elsewhere)}], missing, modified}. A row is for one stored path and the content shown from it. If objects with one path find different files by their own relative paths, each file gets a row. Under automation read roots, path and found are left out when the file they name is outside the roots",
            has_doc,
            check
        ),
        cmd!(
            "links.update",
            "Update Links",
            [],
            None,
            "{ids?: [image or placed document ids] (default: the linked images whose file was modified or is showing its preview, and placed documents whose file was modified)} read their linked files again; each keeps its bounds. An unchanged placed document that the document still has the content of is read again only when ids names it, which also reads the files it links to that were left unread when it was read. On the first read, black-and-white or gray pixels take the image's color and see-through white. Gray pixels with an alpha channel take a spot color, black, or white, with a warning when another color is left off. A color file keeps its own colors. Files with a palette of grays and gray PSDs have pixels stored in RGB. They keep their own look, with a warning when see-through white, a spot color, or a color other than black is left off. Images and placed documents inside symbols, graph designs, patterns, opacity masks and the art of stored brushes have ids of their own, as links.list gives them; those that show the same content as one read again are read again too. An image changed by Perspective Distort or Free Distort keeps its corners, with the file's pixels between them, and its Placement Options do not apply; the clipping path its file names is drawn through the corners, and a clip group of the old file's clipping path gets the new one, or becomes a plain group when the file names none. One undo step → {updated: [ids], missing: [ids], warnings?: [a DCS file's spot plate whose ink a swatch of the document already names, as file.place warns; a .pcraft file read only as its reduced preview, after the file's name; each gray file with a color or see-through white left off, by its name; each file whose embedded CMYK profile can't be used for an image shown through it, by its name]}",
            has_doc,
            update
        ),
        cmd!(
            "links.updateChanged",
            "Update Changed Links",
            [],
            None,
            "{} read again the active document's linked files that changed on disk since they were last seen (size, modification time or content), except those whose content the document already shows, whatever Preferences → File Handling → Update Links says; the desktop app looks every two seconds and follows that preference. A file that is not at its link's path is looked for as links.check does. Files seen for the first time are only remembered. One undo step → {updated: [ids], ask: [], modified: []}",
            has_doc,
            crate::link_watch::update_changed
        ),
        cmd!(
            "links.relink",
            "Relink",
            [],
            None,
            "{ids?: [image or placed document ids] (default: the selected ones; with folder and nothing selected, every missing link), path | folder, scope?: selected (default: ids) | all (ids and every other object linked to the same file as one of them, in the layers, opacity-mask art, symbols, graph designs, patterns and the art of stored brushes; missing files of one name that a drawing keeps in different folders are different files, and one missing file of placed drawings in different folders is the same file; a link whose path isn't followed counts as missing unless its file is found by its relative path, or by its name or last folders from the document's folder) | missingInFolder (with path: ids, then every other missing link whose file name is in path's folder, each to the file of its name there; names not there are in notFound; with copy, only images are looked for) | each (with paths), paths?: [{ids, path}] (with scope each, in place of ids, path and folder: each link to its own file; an id in two entries is an error), copy?: false (with path or paths, for images of a saved document: copy the file into the document's folder and link to the copy; the names Name.png, Name 2.png … Name 99.png are tried in turn until one is free, which gets the copy, or is a file with the same contents, which is used; an error for a DCS file that reads plate files of its own), preserve?: transforms|bounds|fileDimensions|fit|fill (how the new file takes each image's place this time, as links.placementOptions describes; default: each image's Placement Options; fit keeps the new file's aspect ratio inside the old bounds: Replace)} link images (or placed documents, each showing the same artboard or page of the new file) to the file at path, or each to the file of its link's name in folder; embedded images become linked; each keeps its bounds. An image changed by Perspective Distort or Free Distort keeps its corners, with the new file's pixels between them, whatever preserve or its Placement Options say, and its clipping is handled as links.update handles it. One undo step → {relinked: [ids], notFound: [file names], copied?: [{from, to}], kept?: [{from, to}] (with copy; to is the file name alone when the document's folder is outside the automation read roots), warnings?: (as links.update's, one for each image file whose embedded CMYK profile can't be used, and, when preserve is given, one naming the distorted images it was not applied to)}",
            has_doc,
            relink
        ),
        cmd!(
            "links.replaceEmbedded",
            "Replace Image",
            [],
            None,
            "{ids: [canvas image ids], dataBase64: raster file bytes} replace the images with embedded pixels, keeping their ids and fitting their new aspect ratio inside their old bounds. Distorted images keep their corners. If the linked file was never read, the new pixels take the image's color as described by links.update, with the same warning. Color Settings' policies apply to the pixels, as file.place applies them to an embedded image. One undo step → {replaced: [ids], warnings?: [a .pcraft document read only as its reduced preview; color or see-through white left off as in links.update; an image that kept its own colors though a policy asked for a change, or that converted without black-point compensation]}",
            has_doc,
            replace_embedded
        ),
        cmd!(
            query "links.list",
            "Links",
            [],
            None,
            "{show?: all (default)|missing|modified|embedded, sort?: name|kind (file format)|status (missing, modified, ok, embedded)|size (the linked file's size in bytes as Link Info shows it, smallest first; rows without one, embedded images and missing files whose size is not kept, last; equal sizes by name); default: stacking order; top first, dcsTransparency?: false (Show DCS Transparency Interactions: mark the images placed from DCS files that are transparent, themselves or a group or layer holding them, or that overlap a visible object with its own transparency; it looks at every object, so it takes longer)} every image object and placed document the document stores, as the Links panel lists them: those in the layers, then those in opacity-mask art and in the art of symbols, graph designs, patterns and stored brushes (one row per stored object, never one per symbol instance, pattern tile or brushed stroke) → {links: [{id, name, linked, status: ok|modified|missing|embedded, format (DCS for an image placed from a DCS file), pixelWidth, pixelHeight, path?, found?: path (found away from its path), page?, preview?: true (showing the saved preview), note?: said of an image past the decode allowance (shown at reduced size, or too large to draw), document?: true (a placed document: pageWidth and pageHeight in pt instead of pixels), dcsTransparency?: true (with dcsTransparency), owner?: {kind: layers|symbol|graphDesign|pattern|brush, name? (of the symbol, graph design, pattern or brush), index? (a brush's place in the Brushes panel, from 0), tile?: side|outerCorner|innerCorner|start|end (a pattern brush's tile), maskOf?: id (in the opacity-mask art of that object)} (an object outside the layer tree)}], missing, modified, embedded}; under automation read roots, path and found are left out when the file they name is outside the roots",
            has_doc,
            list
        ),
        cmd!(
            "links.goTo",
            "Go To Link",
            [],
            None,
            "{id?} select image or placed document `id` (default: the first selected one); the Links panel scrolls it into view → {id, bounds: [x0, y0, x1, y1], onCanvas: true}; one in opacity-mask art or in the art of a symbol, graph design, pattern or stored brush has no place of its own on the canvas: the selection is cleared → {id, onCanvas: false, owner} (owner as links.list gives it)",
            has_doc,
            go_to
        ),
        cmd!(
            "links.embed",
            "Embed Image",
            [],
            None,
            "{ids?: [image or placed document ids] (default: the selected linked ones)} break the links (the Links panel's Break Link): images keep the linked files' pixels in the document; a placed document becomes an editable copy of its art, as placing its file without link gives (its symbols, patterns, swatches, graph designs and images joining the document; in a clipping path, clipped to its frame, by which the path keeps clipping). An image whose file can't be found and that shows the saved preview, or a placed document whose file can't be read or changed, stays linked: relink or update it first. An image placed from a DCS file can't be embedded, nor a placed document in an Intertwine group when its art holds what object.intertwine.make refuses (an error, and nothing changes). An image changed by Perspective Distort or Free Distort keeps its corners. Color Settings' policies now in force apply to the embedded pixels, as file.place applies them to an embedded image. The own fills and strokes of a group or layer around a placed document become paths among its members, so they do not paint the editable art; where they can't (such as under an effect that reshapes the members), the document stays linked, and the command fails when nothing else is embedded; one in a symbol, pattern or other stored art is embedded all the same, with a warning when the paint can't become paths there. One undo step → {embedded: [ids], missing: [ids], leftLive?: [placed documents that stay linked for the paint of a group around them], warnings?: [that some stay for that; spot swatch conflicts; an image that kept its own colors though a policy asked for a change, or that converted without black-point compensation, or what an image read from its file now leaves out of it; art of a placed document that nested too deep and was merged or left out; a stroke of an unevenly scaled placed document that was too complex to outline and took the mean scale; each linked file whose embedded CMYK profile can't be used, by its name]}",
            has_doc,
            embed
        ),
        cmd!(
            "links.unembed",
            "Unembed",
            [],
            None,
            "{id?: an embedded image (default: the one selected), path?, ids?: [image ids] (instead of id; one id is the same as id), folder?} write the image's pixels to the file at path and link the image to it, keeping its bounds (an image changed by Perspective Distort or Free Distort keeps its corners). The image is written as stored (PNG, JPEG, GIF, WebP or TIFF; as PNG when that format is not one of VectorCraft's raster file formats) when path has no extension or names the stored format, and converted when path ends in another of .png/.jpg/.jpeg/.gif/.webp/.tif/.tiff/.bmp (a CMYK image keeps its inks in a TIFF and has the colors the canvas shows in the other formats). Written as stored (here and with folder), an image from a PSD or PSB file keeps the clip group of the clipping path that file names, and the file written keeps the path, so Open, Place, Relink and Update Links read the file with that clip group (drawn through a distorted image's corners); a converted file holds no clipping path, and the clip group becomes a plain group. A clipping mask released, edited or made in the document stays as it is, in either case. One undo step → {id, path}; no path → {name, dataBase64} (nothing changes: there is no file to link to). With folder: write each embedded image of ids or id (default: the selected embedded images) to a new file in folder, as stored (as PNG when that format is not one of VectorCraft's raster file formats), named after the image (characters a file name can't hold become _; Image when nothing is left), with Name 2 … Name 99 when the name is taken; a file already there is never replaced. Linked images among ids are left as they are. Each image links to its file and keeps its bounds (a distorted image its corners). One undo step (undo does not remove the files); when a file can't be written, the files this call wrote are removed and nothing changes → {unembedded: [{id, path}], skipped: [ids of linked images]}; id with ids, path with folder, and ids of more or fewer than one image without folder are errors",
            has_doc,
            unembed
        ),
        cmd!(
            query "links.info",
            "Link Info",
            [],
            None,
            "{id?, metadataOnly?: false} an image's or placed document's Link Info (default: the one selected) → image.info's fields (id, name, linked, link, colorMode, pixelWidth, pixelHeight, width, height) and status: ok|modified|missing|embedded, format, ppi: [x, y] (the file's), effectivePpi: [x, y] (at its placed size), scale: [x%, y%] (of its 100% size), rotation (degrees, counter-clockwise), placement: {preserve, align, clip}; linked images also fileName, location (its folder), page?, fileSize? (bytes), modified?, created? (ms since the Unix epoch), refused? (why the path is not followed); a placed document has document: true, pageWidth and pageHeight (pt) instead of pixels, ppi and colorMode, and its scale is of its artboard's or page's 100% size; under automation read roots, a link whose file is outside the roots has no link, path or location, and fileSize and modified come only from the file. With metadataOnly: true, the reply contains only a placed document's stored id, fileName, format, document: true, pageWidth, pageHeight and optional page. It does not read or check the source file. metadataOnly must be true or false, and true requires a placed document.",
            has_doc,
            info
        ),
        cmd!(
            "links.placementOptions",
            "Placement Options",
            [],
            None,
            "{ids?: [image or placed document ids] (default: the selected ones), preserve?: transforms|bounds (default)|fileDimensions|fit|fill, align?: topLeft|top|topRight|left|center (default)|right|bottomLeft|bottom|bottomRight (where the new art sits; not for bounds), clip?: false (clip it to the old bounds where it is larger)} how a file read again (links.relink, links.update) takes each image's place: transforms keeps its scale (relative to each file's 100% size), rotation and position; bounds stretches it into the old bounds; fileDimensions puts it at 100%, unrotated; fit and fill scale it proportionally to fit inside or cover the old bounds. Without options → {ids, placement, mixed?: [the options, of preserve, align and clip, that differ between the images]} (the images read, and the placement of the first); else one undo step → {ids, placement}",
            has_doc,
            placement_options
        ),
    ]
}

// ---------- finding files ----------

/// What became of a linked file since it was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Modified,
    Missing,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Modified => "modified",
            Status::Missing => "missing",
        }
    }
}

/// The image objects that show one linked file as one content (same path, same image) and make their
/// colors from it alike ([`LinkInfo::pixels`]), or the placed documents that show one artboard or page
/// of it.
#[derive(Clone)]
struct Group {
    link: LinkInfo,
    key: String,
    /// The stored objects showing it: in the layers, in opacity-mask art and in the art of symbols,
    /// graph designs and patterns ([`Document::visit_stored`]), each once.
    ids: Vec<NodeId>,
    /// The copies of those objects in the art of symbol variants ([`Document::is_variant_art`]),
    /// which that art draws and no command lists or changes.
    copies: Vec<NodeId>,
    /// Those of `ids` that can show image files only ([`stays_image`]).
    images_only: Vec<NodeId>,
    /// Placed documents: what they show.
    document: Option<Shown>,
    /// Images: whether the first object showing it shows its inks through the CMYK profile the file
    /// embeds ([`vectorcraft_doc::NodeExtras::embedded_profile`]).
    own_profile: bool,
    /// An image placed from a DCS file: the plate files of their own its plates were read from.
    plate_files: Vec<vectorcraft_doc::separated::PlateFile>,
    /// The stored relative paths of the group's objects other than `link`'s, each once: objects
    /// with the same path and content can each keep a relative path of its own, or none.
    other_relatives: Vec<Option<String>>,
    /// `other_relatives` as a set, looked up for every object added to the group.
    relatives_seen: std::collections::HashSet<Option<String>>,
    /// Placed documents refreshed after a save of their file: the links that lead to it. One with the
    /// same path and content and another link stays as it is.
    matched: Option<Arc<StoredLinks>>,
    /// What tells the group from the others with its path and content ([`groups_apart`]). `None` also
    /// when there is no other.
    place: Option<String>,
    /// The stored relative paths of the objects that belong to the group ([`Showing::relatives`]).
    relatives: Option<Arc<BTreeSet<Option<String>>>>,
    /// The objects outside the layer tree that keep what they show ([`Showing::left_out`]).
    left_out: Arc<BTreeSet<u64>>,
}

/// A link as it is stored: its path and its relative path.
pub(crate) type StoredLink = (String, Option<String>);

/// Links as they are stored.
type StoredLinks = std::collections::HashSet<StoredLink>;

/// What tells the images read from linked files apart: the path of the file, whether the inks show through
/// its own profile, and how the colors are made. Images that are alike in these share what was read.
type ReadAs = (String, bool, LinkedPixels);

impl Group {
    /// What the image is that is read for the group from the file at `path`.
    fn read_as(&self, path: &str) -> ReadAs {
        (path.to_owned(), self.own_profile, self.link.pixels.clone())
    }

    /// The objects showing the file, their copies in the art of symbol variants after them.
    fn drawn_ids(&self) -> impl Iterator<Item = NodeId> {
        self.ids.iter().chain(&self.copies).copied()
    }

    /// The group's link with the stored relative path of each of its objects, each once.
    fn links(&self) -> impl Iterator<Item = LinkInfo> {
        let others = self.other_relatives.iter().map(|r| LinkInfo { relative: r.clone(), ..self.link.clone() });
        std::iter::once(self.link.clone()).chain(others)
    }

    /// The read-ahead key for this link, independent of other objects.
    fn file_read(&self) -> FileOf {
        (self.link.path.clone(), self.key.clone(), self.link.relative.clone(), self.link.pixels.clone())
    }

    /// What the group's objects show.
    fn showing(&self) -> Showing {
        Showing {
            path: self.link.path.clone(),
            key: self.key.clone(),
            pixels: self.link.pixels.clone(),
            relatives: self.relatives.clone(),
            left_out: self.left_out.clone(),
        }
    }
}

/// A linked file and the content shown of it, to find the objects that show it.
struct Showing {
    /// The link's stored path.
    path: String,
    /// The content key.
    key: String,
    /// How the links make the colors.
    pixels: LinkedPixels,
    /// The links' stored relative paths. `None` when the file is the same one for every relative path.
    relatives: Option<Arc<BTreeSet<Option<String>>>>,
    /// The ids of objects that do not count, as their file was read later.
    left_out: Arc<BTreeSet<u64>>,
}

/// What tells links apart ([`groups_apart`]), by their stored path and relative path.
type Places = BTreeMap<(String, Option<String>), Option<String>>;

/// What a placed document shows: whether the art's bounds (not the artboard or page) are shown,
/// and a PDF page's box.
type Shown = (bool, PageBox);

/// The linked object `n` as (link, content key, what a placed document shows).
fn linked(n: &Node) -> Option<(&LinkInfo, &str, Option<Shown>)> {
    match &n.kind {
        NodeKind::Image(im) => Some((im.link.as_ref()?, &im.key, None)),
        NodeKind::PlacedDocument(p) => Some((&p.link, &p.key, Some((p.bounding, p.page_box)))),
        _ => None,
    }
}

/// Whether `node`, or anything it holds, its mask art included, links to a file.
pub(crate) fn holds_link(node: &Node) -> bool {
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks(node, &mut |n| found |= linked(n).is_some());
    found
}

/// Whether an object of `d`, wherever it is stored, is linked to a file.
pub(crate) fn has_links(d: &Document) -> bool {
    !groups(d, None).is_empty()
}

/// A link of a document and the objects that have it, for [`crate::link_watch`] to look for its file
/// away from the document.
pub(crate) struct WatchedLink {
    link: LinkInfo,
    ids: Vec<u64>,
    /// An image placed from a DCS file: the names of its plate files of their own.
    plates: Vec<String>,
}

/// Every link of `d` with the ids of the objects that have it, wherever they are stored. No file is
/// looked for.
pub(crate) fn watched_links(d: &Document) -> Vec<WatchedLink> {
    watched_links_of(d, None)
}

/// [`watched_links`] of objects `ids` alone, or of every object.
pub(crate) fn watched_links_of(d: &Document, ids: Option<&[NodeId]>) -> Vec<WatchedLink> {
    groups_by_relative(d, ids)
        .into_iter()
        .filter(|g| !g.ids.is_empty())
        .map(|g| WatchedLink { ids: ids_json(&g.ids), plates: g.plate_files.into_iter().map(|f| f.name).collect(), link: g.link })
        .collect()
}

impl WatchedLink {
    /// Whether one of the objects `ids` has the link.
    pub(crate) fn is_of(&self, ids: &std::collections::HashSet<u64>) -> bool {
        self.ids.iter().any(|id| ids.contains(id))
    }
}

/// What the links of a document keep of the files that its objects show, by the objects' ids.
pub(crate) struct KeptFiles(std::collections::HashMap<u64, Rc<(LinkInfo, Vec<PlateFile>)>>);

impl KeptFiles {
    /// Those of `d`. An object whose content still has to be read from its file is left out, except a placed
    /// document that shows its saved preview, which counts as read ([`read_blob`]).
    pub(crate) fn of(d: &Document) -> Self {
        let mut kept = std::collections::HashMap::new();
        for g in groups(d, None).into_iter().filter(|g| !stale(d, g)) {
            let files = Rc::new((g.link, g.plate_files));
            kept.extend(g.ids.iter().map(|id| (id.0, Rc::clone(&files))));
        }
        Self(kept)
    }

    /// Whether object `id` shows the file at `place` as that file is now: with `size` bytes that have `hash`,
    /// modified at `modified` (ms). As in [`probe`], only a plate file has to keep its time too.
    pub(crate) fn has(&self, id: u64, place: &WatchedPlace, (size, modified): (u64, u64), hash: &str) -> bool {
        let Some((link, plates)) = self.0.get(&id).map(|files| &**files) else { return false };
        if place.path == place.main {
            return link.hash.as_deref() == Some(hash);
        }
        plates.iter().any(|plate| {
            (plate.size, plate.modified, plate.hash.as_deref()) == (size, modified, Some(hash))
                && super::place::dcs::plate_file_path(&place.main, &plate.name).as_ref() == Some(&place.path)
        })
    }
}

/// A place links lead to: that of a link's file, or of a plate file beside it of an image placed from
/// a DCS file. Two DCS files that name one plate file have a place each for it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WatchedPlace {
    /// The link's file.
    pub(crate) main: String,
    /// `main`, or its plate file.
    pub(crate) path: String,
}

impl WatchedPlace {
    /// Whether the link's file is there now.
    pub(crate) fn is_there(&self) -> bool {
        file_stamp(&self.main).is_some()
    }
}

/// A file that links lead to, where [`locate`] finds a link's file and beside it.
#[derive(Clone)]
pub(crate) struct WatchedFile {
    /// Where the link's file was found, and the file to stamp: that one or a plate file beside it.
    pub(crate) place: WatchedPlace,
    /// The objects whose link's own path leads there.
    pub(crate) ids: Vec<u64>,
    /// The links that find it away from their own path, with their objects.
    pub(crate) away: BTreeMap<StoredLink, Vec<u64>>,
}

/// The files that links lead to.
#[derive(Default)]
pub(crate) struct WatchedFiles {
    /// Each file found, once.
    pub(crate) found: Vec<WatchedFile>,
    /// The places looked at before a link's file was found, or all of them when it was not, and the
    /// plate files beside them.
    pub(crate) passed: BTreeSet<WatchedPlace>,
}

/// The files `links` (of a document looking from `base`) lead to now.
pub(crate) fn watched_files(links: &[WatchedLink], base: LinkBase) -> WatchedFiles {
    let mut out = WatchedFiles::default();
    let mut index: BTreeMap<WatchedPlace, usize> = BTreeMap::new();
    // Each place is looked at once, so links that lead to one place agree on whether a file is there.
    let mut there: BTreeMap<String, bool> = BTreeMap::new();
    for of in links {
        let own = fileio::document_path(&of.link.path, base.doc).ok();
        for main in places(&of.link, base) {
            let at_own_path = own.as_ref() == Some(&main);
            let is_file = *there.entry(main.clone()).or_insert_with(|| file_stamp(&main).is_some());
            let plates = of.plates.iter().filter_map(|name| super::place::dcs::plate_file_path(&main, name));
            let files = std::iter::once(main.clone()).chain(plates).map(|path| WatchedPlace { main: main.clone(), path });
            if !is_file {
                out.passed.extend(files);
                continue;
            }
            for place in files {
                let i = *index.entry(place).or_insert_with_key(|place| {
                    out.found.push(WatchedFile { place: place.clone(), ids: vec![], away: BTreeMap::new() });
                    out.found.len() - 1
                });
                let Some(file) = out.found.get_mut(i) else { continue };
                let ids = if at_own_path { &mut file.ids } else { file.away.entry((of.link.path.clone(), of.link.relative.clone())).or_default() };
                ids.extend(&of.ids);
            }
            break;
        }
    }
    out
}

/// Every place a linked image or placed document of `d` (a document looking from `base`) is read
/// from, wherever it is stored, brush art included, whether or not a file is there: each place
/// [`locate`] looks at, and beside each one the plate files of an image placed from a DCS file,
/// as its plate-change check finds them. A link's absolute stored and relative paths are listed
/// too, for the relative path of every object in a group. Document-path restrictions apply before
/// any filesystem probe.
pub(crate) fn link_read_places(d: &Document, base: LinkBase) -> Vec<String> {
    let mut out = vec![];
    for g in groups(d, None) {
        for link in g.links() {
            let mut mains: Vec<String> = std::iter::once(link.path.as_str())
                .chain(link.relative.as_deref())
                .filter(|p| Path::new(p).is_absolute())
                .filter_map(|p| fileio::document_path(p, base.doc).ok())
                .collect();
            mains.extend(places(&link, base));
            for main in mains {
                out.extend(g.plate_files.iter().filter_map(|f| super::place::dcs::plate_file_path(&main, &f.name)));
                out.push(main);
            }
        }
    }
    out
}

/// The linked images and placed documents of `d` by file and content, wherever they are stored
/// (only `ids` when given), in [`Document::visit_stored`] order. An object whose id an object
/// visited before it has (art being edited on a layer and its definition) counts once, by its
/// first place; without `ids` its content is still grouped. The objects of a symbol variant's art are
/// the group's `copies`.
fn groups(d: &Document, ids: Option<&[NodeId]>) -> Vec<Group> {
    groups_where(d, ids, |_, _, _| true, &Places::new())
}

/// [`groups`], with a group for each file that the objects of one stored path and content find from
/// `base`: when no file is at that path, each object's relative path can lead to a file of its own.
/// Only groups accepted by `include` are checked and returned.
fn groups_by_file(d: &Document, ids: Option<&[NodeId]>, base: LinkBase, include: impl Fn(&Group) -> bool) -> Vec<Group> {
    let mut all = groups(d, None);
    all.retain(&include);
    let places = places_of(&with_other_relatives(d, &all, ids), base);
    if ids.is_none() && places.is_empty() { all } else { groups_apart(d, ids, &places).into_iter().filter(include).collect() }
}

/// The groups among `all` of `d` whose objects have different stored relative paths, which can lead to
/// different files. With `ids`, only the groups with a path of one of these objects.
fn with_other_relatives<'a>(d: &Document, all: &'a [Group], ids: Option<&[NodeId]>) -> Vec<&'a Group> {
    let asked: Option<BTreeSet<String>> = ids.map(|ids| groups(d, Some(ids)).into_iter().map(|g| g.link.path).collect());
    all.iter().filter(|g| !g.other_relatives.is_empty() && asked.as_ref().is_none_or(|paths| paths.contains(&g.link.path))).collect()
}

/// The files that the links of `groups` lead to from `base`, without those of a group whose file is at
/// its stored path.
fn places_of(groups: &[&Group], base: LinkBase) -> Places {
    let mut places = Places::new();
    for g in groups {
        let found = located_path(&g.link, base);
        let stored = fileio::document_path(&g.link.path, base.doc).ok();
        // The file at the stored path is every object's.
        if found.is_some() && found == stored {
            continue;
        }
        places.entry((g.link.path.clone(), g.link.relative.clone())).or_insert(found);
        for link in g.links().skip(1) {
            places.entry((link.path.clone(), link.relative.clone())).or_insert_with(|| located_path(&link, base));
        }
    }
    places
}

/// [`groups`], with a group for each stored relative path of the objects of one path and content. No
/// file is looked for.
fn groups_by_relative(d: &Document, ids: Option<&[NodeId]>) -> Vec<Group> {
    let all = groups(d, None);
    let of = |link: LinkInfo| ((link.path, link.relative.clone()), link.relative);
    let places: Places = all.iter().filter(|g| !g.other_relatives.is_empty()).flat_map(Group::links).map(of).collect();
    if ids.is_none() && places.is_empty() { all } else { groups_apart(d, ids, &places) }
}

/// [`groups`], where the links that `places` gives different values are in groups of their own.
fn groups_apart(d: &Document, ids: Option<&[NodeId]>, places: &Places) -> Vec<Group> {
    let mut together: BTreeMap<(&str, &Option<String>), BTreeSet<Option<String>>> = BTreeMap::new();
    for ((path, relative), place) in places {
        together.entry((path, place)).or_default().insert(relative.clone());
    }
    let together: BTreeMap<_, _> = together.into_iter().map(|(of, relatives)| (of, Arc::new(relatives))).collect();
    let mut out = groups_where(d, ids, |_, _, _| true, places);
    for g in &mut out {
        if places.contains_key(&(g.link.path.clone(), g.link.relative.clone())) {
            g.relatives = together.get(&(g.link.path.as_str(), &g.place)).cloned();
        }
    }
    out
}

fn groups_where(
    d: &Document,
    ids: Option<&[NodeId]>,
    include: impl Fn(&Node, Option<&vectorcraft_doc::OpacityMask>, bool) -> bool,
    places: &Places,
) -> Vec<Group> {
    let view = with_brush_art(d);
    let d = &*view;
    let mut out: Vec<Group> = vec![];
    // The groups by path, content key, whether they show placed documents, place and colors.
    let mut index: BTreeMap<(String, String, bool, Option<String>, LinkedPixels), usize> = BTreeMap::new();
    let place_of = |link: &LinkInfo| {
        if places.is_empty() { None } else { places.get(&(link.path.clone(), link.relative.clone())).cloned().flatten() }
    };
    // Looked up for every linked node: a set, not the list (which may repeat an id many times).
    let wanted: Option<std::collections::HashSet<NodeId>> = ids.map(|ids| ids.iter().copied().collect());
    let mut add = |n: &Node, (link, key, document): (&LinkInfo, &str, Option<Shown>), id: Option<NodeId>, copy: bool| {
        let place = place_of(link);
        let i = *index.entry((link.path.clone(), key.to_string(), document.is_some(), place.clone(), link.pixels.clone())).or_insert_with(|| {
            let plate_files = match document {
                None => d.images.get(key).map(ImageBlob::plate_files).unwrap_or_default(),
                Some(_) => vec![],
            };
            out.push(Group {
                link: link.clone(),
                key: key.to_string(),
                ids: vec![],
                copies: vec![],
                images_only: vec![],
                document,
                own_profile: n.extras().embedded_profile,
                plate_files,
                other_relatives: vec![],
                relatives_seen: Default::default(),
                matched: None,
                place,
                relatives: None,
                left_out: Arc::default(),
            });
            out.len() - 1
        });
        let Some(g) = out.get_mut(i) else { return };
        if g.link.relative != link.relative && !g.relatives_seen.contains(&link.relative) {
            g.relatives_seen.insert(link.relative.clone());
            g.other_relatives.push(link.relative.clone());
        }
        if let Some(id) = id {
            if copy {
                g.copies.push(id)
            } else {
                g.ids.push(id)
            }
            if !copy && stays_image(n) {
                g.images_only.push(id);
            }
        }
    };
    let mut seen = std::collections::HashSet::new();
    d.visit_stored_where(include, |n, place| {
        let Some(of) = linked(n) else { return };
        let copy = d.is_variant_art(place.root);
        if copy && ids.is_some() {
            return;
        }
        // Id 0 names no object.
        let first = n.id.0 != 0 && seen.insert(n.id);
        if first && wanted.as_ref().is_none_or(|ids| ids.contains(&n.id)) {
            add(n, of, Some(n.id), copy);
        } else if ids.is_none() {
            add(n, of, None, copy);
        }
    });
    out
}

/// Stored object `id` of `d` ([`Document::stored_node`]).
fn stored(d: &Document, id: NodeId) -> Option<&Node> {
    d.stored_node(id).map(|(n, _)| &**n)
}

/// `f` run on `d` with the art of its stored brushes set on it as [`with_brush_art`] sets it; the
/// brushes whose art `f` changed are then written back into the library, the color masks of its
/// images made for their pixels first. The ids it gives that art are the ones [`with_brush_art`]
/// gives it in the same document.
pub(crate) fn editing_brush_art<T>(d: &mut Document, f: impl FnOnce(&mut Document) -> T) -> T {
    if !d.mounted_art.is_empty() {
        return f(d);
    }
    let mut art = StoredArt::read(d);
    if art.is_empty() {
        return f(d);
    }
    art.mount(d);
    let before: Vec<Arc<Node>> = d.mounted_art.iter().map(|(n, _)| n.clone()).collect();
    let out = f(d);
    if d.mounted_art.len() != before.len() || d.mounted_art.iter().zip(&before).any(|((n, _), b)| !Arc::ptr_eq(n, b)) {
        super::refresh_color_masks(None, d);
    }
    art.write_back(d);
    out
}

/// Of `ids`, the objects of `d` outside the layer tree (where [`Document::node`] finds none).
fn nested_ids(d: &Document, ids: &[NodeId]) -> std::collections::HashSet<NodeId> {
    ids.iter().copied().filter(|id| d.node(*id).is_none()).collect()
}

/// `links.list`'s `owner` of an object stored at `place` of `d`, when it is not in the layer tree
/// itself: `{kind: layers|symbol|graphDesign|pattern, name?, maskOf?}`, or for one in the art of a
/// stored brush, `{kind: brush, name, index, tile?, maskOf?}`.
fn owner_json(d: &Document, place: StoredPlace) -> Option<Value> {
    if place.in_layers() {
        return None;
    }
    let mut owner = match place.root {
        StoredRoot::Layer(_) => json!({ "kind": "layers" }),
        StoredRoot::Symbol(i) => json!({ "kind": "symbol", "name": d.symbols.get(i).map(|s| s.name.as_str()) }),
        StoredRoot::GraphDesign(i) => json!({ "kind": "graphDesign", "name": d.graph_designs.get(i).map(|g| g.name.as_str()) }),
        StoredRoot::Pattern { pattern, .. } => json!({ "kind": "pattern", "name": d.patterns.get(pattern).map(|p| p.name.as_str()) }),
        StoredRoot::Mounted(i) => d.mounted_art.get(i).map_or_else(|| json!({}), |(_, owner)| owner.clone()),
    };
    if let Some(m) = place.mask_of {
        owner["maskOf"] = json!(m.0);
    }
    Some(owner)
}

/// A linked file where it was found.
struct Found {
    path: String,
    size: u64,
    modified: Option<u64>,
    /// `modified` when it had settled ([`settled`]) as the file was found, before any of its bytes
    /// were read.
    settled: Option<u64>,
    /// Read when telling whether it changed needed them.
    bytes: Option<Arc<Vec<u8>>>,
    /// The hash of its contents, taken without holding them.
    hash: Option<String>,
    /// `path` relative to the folder of [`LinkBase::relative`], when [`locate`] had that file.
    relative: Option<Option<String>>,
}

/// The files a document's links are looked for from: `doc`, whose folder a link's path is followed
/// from and its file is looked for by name in, and `relative`, the file its links' stored relative
/// paths name places from (the file the document was read from).
#[derive(Clone, Copy, Default)]
pub struct LinkBase<'a> {
    pub doc: Option<&'a str>,
    pub relative: Option<&'a str>,
    pub(crate) alternate: Option<AlternatePaths<'a>>,
}

/// Verified copies of the enclosing placement, produced only as the search needs them.
#[derive(Clone, Copy)]
pub(crate) struct AlternatePaths<'a> {
    pub(crate) get: &'a (dyn Fn(usize) -> Option<String> + Sync),
    pub(crate) limited: &'a AtomicBool,
}

impl<'a> LinkBase<'a> {
    /// Both the file at `path`.
    pub fn file(path: Option<&'a str>) -> Self {
        Self { doc: path, relative: path, alternate: None }
    }

    /// The open document `st`'s. One with no file of its own looks beside the file it was read from.
    pub fn of(st: &'a crate::DocState) -> Self {
        Self::of_files(st.path.as_deref(), st.links_from.as_deref())
    }

    /// An open document's, by its own file `path` and the file it was read from, `from`
    /// ([`crate::DocState::links_from`]), as [`Self::of`] gives them.
    pub(crate) fn of_files(path: Option<&'a str>, from: Option<&'a str>) -> Self {
        Self { doc: path.or(from), relative: from.or(path), alternate: None }
    }
}

/// The files an open document's links are looked for from ([`LinkBase::of`]), for work done once
/// the document can have changed or closed. The default is that of a document without a file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkPaths {
    path: Option<String>,
    from: Option<String>,
}

impl LinkPaths {
    /// Those of the open document `st` now.
    pub fn of(st: &crate::DocState) -> Self {
        Self { path: st.path.clone(), from: st.links_from.clone() }
    }

    /// The files of `base`, without the copies of an enclosing placement.
    pub(crate) fn in_base(base: LinkBase<'_>) -> Self {
        Self { path: base.doc.map(str::to_owned), from: base.relative.map(str::to_owned) }
    }

    /// Those of a copy of `st` whose links have their relative paths from the file `dest`
    /// ([`with_relative_paths`]). A file is still looked for by name beside `st`'s own.
    pub(crate) fn rebased(st: &crate::DocState, dest: &str) -> Self {
        Self { path: st.path.clone().or_else(|| st.links_from.clone()), from: Some(absolute_path(dest)) }
    }

    /// The base to look for the links from.
    pub fn base(&self) -> LinkBase<'_> {
        LinkBase::of_files(self.path.as_deref(), self.from.as_deref())
    }
}

impl Found {
    /// The file's bytes (read now unless already read), in a buffer that what is read from them can
    /// keep.
    fn read(&mut self) -> Result<Arc<Vec<u8>>> {
        match self.bytes.take() {
            Some(b) => Ok(b),
            None => {
                let key = ProbeReads::key(self);
                if let Some(bytes) = ProbeReads::bytes(key.as_ref()) {
                    return Ok(bytes);
                }
                ProbeReads::before_read();
                #[cfg(test)]
                if FAILED_BUFFER_READS.get().is_some() {
                    FAILED_BUFFER_READS.set(FAILED_BUFFER_READS.get().map(|n| n + 1));
                    return Err(SourceError::Memory.into());
                }
                let bytes = read_file(&self.path).map(fileio::share_file)?;
                if key == ProbeReads::key(self) && bytes.len() as u64 == self.size {
                    ProbeReads::keep_bytes(key, &bytes);
                }
                Ok(bytes)
            }
        }
    }

    /// The fingerprint of the bytes which were read, shared by the comparisons and reads of this file.
    fn bytes_hash(&self, bytes: &[u8]) -> String {
        ProbeReads::hash_bytes(self, bytes)
    }

    /// Whether the file has the size and the time that `link` keeps.
    fn is_as_linked(&self, link: &LinkInfo) -> bool {
        link.size == Some(self.size) && link.modified.is_some() && link.modified == self.modified
    }

    /// Whether the file still has the contents whose size and hash `link` keeps, told without holding
    /// them. `None` when `link` keeps no hash, and when the file can't be read that way: [`Self::read`]
    /// then tells.
    fn has_contents_of(&mut self, link: &LinkInfo) -> Option<bool> {
        let kept = link.hash.as_ref()?;
        if link.size.is_some_and(|size| size != self.size) {
            return fileio::can_read(&self.path, self.size).then_some(false);
        }
        let key = ProbeReads::key(self);
        let hash = if let Some(hash) = ProbeReads::hash(key.as_ref()) {
            hash
        } else if let Some(bytes) = ProbeReads::bytes(key.as_ref()) {
            self.bytes_hash(&bytes)
        } else {
            ProbeReads::count_read();
            let hash = fileio::hash_file(&self.path, self.size)?;
            if key == ProbeReads::key(self) {
                ProbeReads::keep_hash(key, &hash);
            }
            hash
        };
        let same = hash == *kept;
        self.hash = Some(hash);
        Some(same)
    }

    /// Whether a placed document's file can be held: its bytes are, or it is no longer than its
    /// [`file_room`](super::place::document::file_room). Where the free memory isn't known, any file is read.
    fn has_room(&self) -> bool {
        use super::place::document::file_room;
        self.bytes.is_some()
            || ProbeReads::retain_for(self)
            || vectorcraft_doc::source::free_memory().is_none()
            || self.size <= file_room(self.size) as u64
    }

    /// Reads and holds the bytes of a file whose hash was taken on disk and checks that hash.
    /// Returns `Some(true)` if no hash was taken and `None` if the read fails or there isn't the memory for it.
    fn holds_what_was_hashed(&mut self) -> Option<bool> {
        let Some(hash) = self.hash.take() else { return Some(true) };
        if !self.has_room() {
            return None;
        }
        let bytes = self.read().ok()?;
        let same = self.bytes_hash(&bytes) == hash;
        self.bytes = Some(bytes);
        Some(same)
    }

    /// `base` pointing at this file with the size and hash of `bytes`. Keeps the settled time only
    /// when the bytes read match the size found earlier.
    fn link(&self, bytes: &[u8], base: &LinkInfo) -> LinkInfo {
        self.link_hashed(self.bytes_hash(bytes), bytes.len() as u64, base)
    }

    /// [`Self::link`] with the hash already taken of the `size` bytes read of the file.
    fn link_hashed(&self, hash: String, size: u64, base: &LinkInfo) -> LinkInfo {
        let modified = self.settled.filter(|_| size == self.size);
        LinkInfo { size: Some(size), modified, hash: Some(hash), ..self.moved(base) }
    }

    /// `base` pointing at this file. A file found away from `base`'s path takes its relative path
    /// from where it was found.
    fn moved(&self, base: &LinkInfo) -> LinkInfo {
        let relative = match &self.relative {
            Some(found) if self.path != base.path => found.clone(),
            _ => base.relative.clone(),
        };
        LinkInfo { path: self.path.clone(), relative, ..base.clone() }
    }
}

/// A file as located and stamped in the current operation. An exact modification time and the
/// file's identity distinguish most replacements and rewrites; Unix also supplies a change time.
/// Windows does not expose change time through our safe file identity API. We accept that an
/// in-place rewrite preserving size and modification time may go unnoticed within one operation.
/// A separate operation does not reuse this cache.
type ProbedFile = (PathBuf, u64, (bool, std::time::Duration), Option<[u64; 4]>);

#[derive(Default)]
struct ProbeResult {
    hash: Option<String>,
    bytes: Weak<Vec<u8>>,
}

#[derive(Default)]
struct Probed {
    files: BTreeMap<ProbedFile, ProbeResult>,
    // Retain only the last read ourselves. A placed page or decoded image that still holds the
    // original file keeps its weak entry usable, even across intervening reads of other files.
    last: Option<Arc<Vec<u8>>>,
}

thread_local! {
    static PROBED: RefCell<Option<Probed>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    // Counts actual full-file reads, including the streamed hash that status checks use.
    static PROBE_READS: Cell<usize> = const { Cell::new(0) };
    // Simulate a failed full-buffer allocation without affecting the streamed comparison.
    static FAILED_BUFFER_READS: Cell<Option<usize>> = const { Cell::new(None) };
}

/// Within each check, update or resolve, reuse a file's fingerprint and any already-held bytes.
/// Nested operations on a thread share the outer scope; separate operations and threads do not.
pub(super) struct ProbeReads(bool);

impl ProbeReads {
    pub(super) fn begin() -> Self {
        Self(PROBED.with(|p| {
            let mut p = p.borrow_mut();
            let outermost = p.is_none();
            p.get_or_insert_with(Probed::default);
            outermost
        }))
    }

    fn key(f: &Found) -> Option<ProbedFile> {
        if !PROBED.with(|p| p.borrow().is_some()) {
            return None;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !fileio::hash_read_allowed(f.size) {
            return None;
        }
        // Recheck the path's authority and stamp, not just the earlier locate. A refused path
        // must never get bytes through another authorized path's cached entry.
        let stamp = fileio::source_stamp(&f.path)?;
        if !fileio::can_read(&f.path, f.size) {
            return None;
        }
        if stamp.size != f.size || stamp.modified.and_then(|(before, time)| (!before).then_some(time.as_millis() as u64)) != f.modified {
            return None;
        }
        crate::file_access::check_read(&f.path).ok()?;
        let real = std::fs::canonicalize(&f.path).unwrap_or_else(|_| PathBuf::from(&f.path));
        #[cfg(windows)]
        let identity = {
            let (volume, index) = vectorcraft_doc::source::file_id(&real)?;
            Some([volume, index, 0, 0])
        };
        #[cfg(not(windows))]
        let identity = stamp.id;
        Some((real, stamp.size, stamp.modified?, identity))
    }

    fn bytes(key: Option<&ProbedFile>) -> Option<Arc<Vec<u8>>> {
        PROBED.with(|p| p.borrow().as_ref()?.files.get(key?)?.bytes.upgrade())
    }

    fn hash(key: Option<&ProbedFile>) -> Option<String> {
        PROBED.with(|p| p.borrow().as_ref()?.files.get(key?)?.hash.clone())
    }

    fn count_read() {
        #[cfg(test)]
        PROBE_READS.with(|n| n.set(n.get() + 1));
    }

    /// Whether this file's bytes are already held. Drop the cache's unrelated most-recent
    /// buffer on a miss, before the caller asks the system how much memory remains.
    fn retain_for(f: &Found) -> bool {
        let cached = Self::bytes(Self::key(f).as_ref()).is_some();
        if !cached {
            Self::release_last();
        }
        cached
    }

    fn before_read() {
        Self::count_read();
        Self::release_last();
    }

    fn release_last() {
        PROBED.with(|p| {
            if let Some(p) = p.borrow_mut().as_mut() {
                p.last = None;
            }
        });
    }

    fn keep_bytes(key: Option<ProbedFile>, bytes: &Arc<Vec<u8>>) {
        let Some(key) = key else { return };
        PROBED.with(|p| {
            if let Some(p) = p.borrow_mut().as_mut() {
                let result = p.files.entry(key).or_default();
                // A previous streamed fingerprint may describe a different read. Only use it
                // together with the exact buffer whose hash we computed.
                result.hash = None;
                result.bytes = Arc::downgrade(bytes);
                p.last = Some(Arc::clone(bytes));
            }
        });
    }

    fn keep_hash(key: Option<ProbedFile>, hash: &str) {
        let Some(key) = key else { return };
        PROBED.with(|p| {
            if let Some(p) = p.borrow_mut().as_mut() {
                p.files.entry(key).or_default().hash = Some(hash.to_owned());
            }
        });
    }

    fn hash_bytes(f: &Found, bytes: &[u8]) -> String {
        let key = Self::key(f);
        // The saved hash can stand for this slice only if the slice is the actual cached buffer.
        let cached = Self::bytes(key.as_ref()).is_some_and(|held| std::ptr::eq(held.as_slice(), bytes));
        if cached && let Some(hash) = Self::hash(key.as_ref()) {
            return hash;
        }
        let hash = hash_bytes(bytes);
        if cached {
            Self::keep_hash(key, &hash);
        }
        hash
    }
}

impl Drop for ProbeReads {
    fn drop(&mut self) {
        if self.0 {
            PROBED.with(|p| *p.borrow_mut() = None);
        }
    }
}

/// The link to the file at `path` whose bytes were just read. It keeps the file's modification time
/// when that time has settled ([`settled`]) and the file still has the size of `bytes`.
pub(crate) fn link_info(path: &str, bytes: &[u8]) -> LinkInfo {
    link_to(path, bytes.len() as u64, Some(hash_bytes(bytes)))
}

/// [`link_info`] of the file `file`, which was read from `path`. One on disk is read a chunk at a time for
/// its hash, unless its reader holds all of it. Without `kept`, for art that is embedded or only described,
/// the link has no hash and the file isn't read.
pub(crate) fn link_info_of(path: &str, file: Source<'_>, kept: bool) -> Result<LinkInfo> {
    let hash = match file {
        _ if !kept => None,
        Source::File(open) if !open.is_held_whole() => Some(hash_reader(file.reader(0)).map_err(SourceError::from)?),
        held => Some(hash_bytes(held.whole()?.head())),
    };
    Ok(link_to(path, file.len(), hash))
}

/// The link to the file at `path` of `size` bytes with the hash `hash`.
fn link_to(path: &str, size: u64, hash: Option<String>) -> LinkInfo {
    let path = absolute_path(path);
    LinkInfo {
        size: Some(size),
        modified: settled(file_stamp(&path).filter(|(now, _)| *now == size).and_then(|(_, m)| m)),
        hash,
        ..LinkInfo::new(path)
    }
}

/// Keeps a link's settled time only if the file still matches the stamp from before the read.
pub(crate) fn keep_time_read(link: &mut LinkInfo, read: Option<crate::SourceStamp>) {
    keep_time_read_with(link, read, crate::cmd::fileio::source_stamp);
}

fn keep_time_read_with(link: &mut LinkInfo, read: Option<crate::SourceStamp>, current: impl FnOnce(&str) -> Option<crate::SourceStamp>) {
    let time = read.filter(|stamp| link.size == Some(stamp.size)).and_then(|stamp| stamp.link_time);
    if link.modified.is_some() && (link.modified != time || current(&link.path) != read) {
        link.modified = None;
    }
}

/// Checks the links of all pages from one file against a shared stamp.
pub(crate) fn keep_page_times_read(d: &mut Document, read: Option<crate::SourceStamp>) {
    let mut current = None;
    d.edit_nodes_where(
        |n| matches!(&n.kind, NodeKind::PlacedDocument(p) if p.link.modified.is_some()),
        |n| {
            if let NodeKind::PlacedDocument(p) = &mut n.kind {
                keep_time_read_with(&mut p.link, read, |path| *current.get_or_insert_with(|| crate::cmd::fileio::source_stamp(path)));
            }
        },
    );
}

/// How long after a file's modification time (ms) a link keeps that time. File systems store
/// modification times in coarse steps (2 s on FAT and exFAT, 1 s on HFS+, the clock tick on NTFS
/// and ext4), and a write in the same step as the one before it can leave a file with the same size
/// and time and different content.
#[cfg(not(target_arch = "wasm32"))]
const STAMP_SETTLE_MS: u64 = 2_000;

/// `modified`, a file's modification time read just now, when at least [`STAMP_SETTLE_MS`] have
/// passed since it; `None` for a newer time or one in the future. A link without a time has its
/// file's content compared by [`probe`].
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn settled(modified: Option<u64>) -> Option<u64> {
    #[cfg(test)]
    let set = test_clock::NOW.with(std::cell::Cell::get);
    #[cfg(not(test))]
    let set = None;
    let now = match set {
        Some(now) => now,
        None => std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64,
    };
    modified.filter(|m| now >= m.saturating_add(STAMP_SETTLE_MS))
}

/// The time [`settled`] compares with on this thread (ms since the Unix epoch), set by tests.
#[cfg(test)]
pub(crate) mod test_clock {
    thread_local! {
        pub(crate) static NOW: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    }

    pub(crate) struct Clock(Option<u64>);

    pub(crate) fn at(now: u64) -> Clock {
        Clock(NOW.replace(Some(now)))
    }

    impl Drop for Clock {
        fn drop(&mut self) {
            NOW.set(self.0);
        }
    }
}

/// The web build has no file times.
#[cfg(target_arch = "wasm32")]
pub(crate) fn settled(modified: Option<u64>) -> Option<u64> {
    modified
}

/// The file at `path` when there is one.
fn found_at(path: String) -> Option<Found> {
    let (size, modified) = file_stamp(&path)?;
    Some(Found { path, size, modified, settled: settled(modified), bytes: None, hash: None, relative: None })
}

/// Where the file of `link` (of a document looking from `base`) is: at its path, else at its
/// relative path from the folder of [`LinkBase::relative`], then from the document's folder, else
/// by name in the document's folder, then in that of [`LinkBase::relative`], else after the last
/// folders of its path ([`path_tails`]) in the document's folder. Only paths
/// [`fileio::document_path`] follows from the document's own file are looked at.
fn locate(link: &LinkInfo, base: LinkBase) -> Option<Found> {
    let mut f = places(link, base).inspect(|path| watch_output_file(path)).find_map(found_at)?;
    f.relative = base.relative.map(|from| relative_to_document(&f.path, from));
    Some(f)
}

fn relative_to_document(path: &str, from: &str) -> Option<String> {
    let from = absolute_path(from);
    Path::new(&from).parent().and_then(|dir| relative_path(Path::new(path), dir))
}

/// The places [`locate`] looks for the file of `link` at, in its order, whether or not a file is
/// there.
pub(super) fn places<'a>(link: &'a LinkInfo, base: LinkBase<'a>) -> impl Iterator<Item = String> + 'a {
    OutputSearch::All.places(link, base)
}

/// Search a placed document's own paths before spending its shared budget verifying outer copies.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OutputSearch {
    All,
    Primary,
    Copies,
}

impl OutputSearch {
    pub(super) fn places<'a>(self, link: &'a LinkInfo, base: LinkBase<'a>) -> impl Iterator<Item = String> + 'a {
        let own = (self != Self::Copies).then(|| primary_places(link, base)).into_iter().flatten();
        let copies = (self != Self::Primary).then(|| copy_places(link, base)).into_iter().flatten();
        own.chain(copies)
    }
}

fn primary_places<'a>(link: &'a LinkInfo, base: LinkBase<'a>) -> impl Iterator<Item = String> + 'a {
    let other = base.doc != base.relative;
    let named = [(Some(link.name()), base.doc), (other.then_some(link.name()), base.relative)];
    let named = named.into_iter().filter_map(move |(p, from)| follow_from(p?, from, base.doc, fileio::document_path));
    // A file moved with its folders kept (a package's `Links` folder, written by another computer as
    // an absolute path): the last folders of the stored path, from the document's folder.
    let tails = path_tails(link).into_iter().filter_map(move |t| follow_from(&t, base.doc, base.doc, fileio::document_path));
    stored_places(link, base).chain(named).chain(tails)
}

/// The places that the paths stored in `link` name, the absolute path first, whether or not a file is there.
pub(super) fn stored_places<'a>(link: &'a LinkInfo, base: LinkBase<'a>) -> impl Iterator<Item = String> + 'a {
    let (relative, other) = (link.relative.as_deref(), base.doc != base.relative);
    let stored = [(Some(link.path.as_str()), base.doc), (relative, base.relative), (relative.filter(|_| other), base.doc)];
    stored.into_iter().filter_map(move |(p, from)| follow_from(p?, from, base.doc, fileio::document_path))
}

fn copy_places<'a>(link: &'a LinkInfo, base: LinkBase<'a>) -> impl Iterator<Item = String> + 'a {
    (0..).map_while(move |index| base.alternate.and_then(|alternate| (alternate.get)(index))).flat_map(move |file| {
        [link.relative.as_deref(), Some(link.name())]
            .into_iter()
            .flatten()
            .map(str::to_owned)
            .chain(path_tails(link))
            .filter_map(move |path| follow_from(&path, Some(&file), base.doc, fileio::document_path))
    })
}

/// The most folders of a link's stored path that [`path_tails`] keeps with its file name.
const TAIL_FOLDERS: usize = 3;

/// The URL schemes `craft_docpath` refuses on every system even when the rest of the path does not
/// look like a URL (its `URL_SCHEMES`, pinned with the dependency's `rev`), compared ignoring ASCII
/// case. `ms-…` is refused too. A colon-separated path is told from them here, as `craft_docpath`
/// only does it off Windows.
const URL_SCHEMES: &[&str] = &[
    "about",
    "blob",
    "data",
    "file",
    "ftp",
    "ftps",
    "http",
    "https",
    "jar",
    "javascript",
    "mailto",
    "news",
    "nntp",
    "search-ms",
    "sftp",
    "shell",
    "smb",
    "sms",
    "ssh",
    "tel",
    "vbscript",
    "view-source",
    "webdav",
    "ws",
    "wss",
];

/// Whether the first name of a colon-separated path (`Disk:Work:a.png`) is a URL scheme as
/// `craft_docpath` reads one: the whole name or one of its `+`-separated parts is in
/// [`URL_SCHEMES`] or starts with `ms-`, or the path ends in its first colon (`shell:`).
fn names_url_scheme(p: &str) -> bool {
    let Some((scheme, rest)) = p.split_once(':') else { return false };
    rest.is_empty()
        || scheme.split('+').any(|part| {
            let part = part.to_ascii_lowercase();
            part.starts_with("ms-") || URL_SCHEMES.contains(&part.as_str())
        })
}

/// Whether the stored path of a link may have its last folders looked for: not a network path, a
/// device or a URL (`data:` too, without `//`) of another computer. `craft_docpath` follows a local
/// `file:` URL, so that is ruled out by name. A colon-separated path (a classic Mac one, no slash in
/// it) is decided by its first name ([`names_url_scheme`]), never by [`craft_docpath::classify`],
/// which on Windows calls every `name:…` a URL, so it is searched on every system.
fn tail_candidate(p: &str) -> bool {
    if p.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("file:")) {
        return false;
    }
    match craft_docpath::classify(p) {
        PathKind::Network | PathKind::Device => false,
        PathKind::Url if path_separators(p) == [':'] => !names_url_scheme(p),
        PathKind::Url => false,
        _ => true,
    }
}

/// The file name of `link` after its last one, two or three folders (`Links/a.png`,
/// `Art/Links/a.png`), `/`-separated and relative, shortest first. A folder that names a drive or
/// a place (`C:`, `.`, `..`) or holds a control character ends them: they stay inside the folder
/// they are looked for from.
fn path_tails(link: &LinkInfo) -> Vec<String> {
    if !tail_candidate(link.path.as_str()) {
        return vec![];
    }
    let parts: Vec<&str> = link.path.split(path_separators(&link.path)).filter(|p| !p.is_empty()).collect();
    let Some((name, folders)) = parts.split_last() else { return vec![] };
    let usable: Vec<&str> = folders
        .iter()
        .rev()
        .take(TAIL_FOLDERS)
        .take_while(|f| !matches!(**f, "." | "..") && !f.contains(':') && !f.chars().any(char::is_control))
        .copied()
        .collect();
    (1..=usable.len()).map(|n| usable[..n].iter().rev().chain([name]).copied().collect::<Vec<_>>().join("/")).collect()
}

pub(crate) fn located_path(link: &LinkInfo, base: LinkBase) -> Option<String> {
    locate(link, base).map(|f| f.path)
}

/// The current caller's roots, falling back to the document opener's roots.
fn caller_roots(st: &crate::DocState) -> Option<Arc<crate::file_access::AutomationRoots>> {
    crate::file_access::current().or_else(|| st.opened_by.clone())
}

/// Run `f` within the read scope of the current caller or document opener.
fn as_caller<T>(st: &crate::DocState, f: impl FnOnce() -> T) -> T {
    let roots = caller_roots(st);
    crate::file_access::confine(roots.as_ref(), f)
}

/// The files the links of `d` (a document looking from `base`) lead to now: where [`locate`]
/// finds each linked image's and placed document's file from `base` and from no document (as
/// output reads them, [`full_linked_images`]), the plate files of their own of images placed from
/// DCS files, and the image files its data sets name. The commands a script runs may read these
/// for the documents open when the run began, as the person left them
/// ([`crate::file_access::ScriptGate::linked`]).
pub(crate) fn files_linked(d: &Document, base: LinkBase) -> Vec<String> {
    let mut out = vec![];
    for g in groups(d, None) {
        let mut found = BTreeSet::new();
        for link in g.links() {
            found.extend([base, LinkBase::default()].into_iter().filter_map(|from| located_path(&link, from)));
        }
        for path in found {
            out.extend(g.plate_files.iter().filter_map(|p| super::place::dcs::plate_file_path(&path, &p.name)));
            out.push(path);
        }
    }
    let values = d.variables.datasets.iter().flat_map(|set| set.values.values());
    out.extend(values.filter_map(|v| match v {
        DataValue::Image(path) => fileio::document_path(path, base.doc).ok(),
        _ => None,
    }));
    out
}

/// The place `stored` names from the file `from`, as `resolve` ([`fileio::document_path`]) follows
/// it, when it also follows that place from the document's own file `doc`: a network share the
/// document is no longer on is refused.
pub(crate) fn follow_from(
    stored: &str,
    from: Option<&str>,
    doc: Option<&str>,
    resolve: impl Fn(&str, Option<&str>) -> std::result::Result<String, craft_docpath::Refused>,
) -> Option<String> {
    let path = resolve(stored, from).ok()?;
    if from == doc { Some(path) } else { resolve(&path, doc).ok() }
}

/// Why the path of `link` (stored in the document saved at `doc_path`) isn't followed, when it
/// names another computer, a device or a URL.
fn refused(link: &LinkInfo, doc_path: Option<&str>) -> Option<craft_docpath::Refused> {
    fileio::document_path(&link.path, doc_path).err().filter(|r| *r != craft_docpath::Refused::Invalid)
}

/// Where the file of group `g` (of a document looking from `base`) is and whether it still has
/// the content shown. Its bytes are read when its size or modification time changed, or when the
/// link keeps no time (it was read within [`STAMP_SETTLE_MS`] of the file's modification). A placed
/// document's file is not held for that, and one of another size is changed without being read; the
/// file of a link that keeps no hash, and one whose hash can't be taken on disk, is read as others. An
/// image placed from a DCS file is modified when one of its plate files of their own changed.
fn probe(g: &Group, base: LinkBase) -> (Status, Option<Found>) {
    probe_with_bytes(g, base, false)
}

/// Like `probe`, but keep a file that must be read again when the comparison needs its bytes.
fn probe_with_bytes(g: &Group, base: LinkBase, prefer_bytes: bool) -> (Status, Option<Found>) {
    find_file(g, base).map_or((Status::Missing, None), |f| compare_file(g, f, None, prefer_bytes))
}

/// Where the file of group `g` (of a document looking from `base`) is.
fn find_file(g: &Group, base: LinkBase) -> Option<Found> {
    #[cfg(test)]
    probe_gate::hold(&g.link.path);
    locate(&g.link, base)
}

/// What [`probe`] tells of the file `f` found for group `g`. `scanned`: the images whose plate files the
/// panel's worker found changed in the same document.
fn compare_file(g: &Group, f: Found, scanned: Option<&BTreeSet<NodeId>>, prefer_bytes: bool) -> (Status, Option<Found>) {
    if plates_changed(g, &f, scanned) {
        return (Status::Modified, Some(f));
    }
    if f.is_as_linked(&g.link) {
        return (Status::Ok, Some(f));
    }
    compare_contents(g, f, prefer_bytes)
}

/// Whether the plate files of group `g` beside its file `f` changed, with `scanned` as in [`compare_file`].
fn plates_changed(g: &Group, f: &Found, scanned: Option<&BTreeSet<NodeId>>) -> bool {
    !g.plate_files.is_empty()
        && (scanned.is_some_and(|ids| g.drawn_ids().any(|id| ids.contains(&id)))
            || compare_plate_files(&g.plate_files, &f.path, scanned.is_none()) == PlateComparison::Changed)
}

/// [`compare_file`] by the contents of the file, whatever its size and time tell.
fn compare_contents(g: &Group, mut f: Found, prefer_bytes: bool) -> (Status, Option<Found>) {
    let l = &g.link;
    // A known fingerprint answers the comparison even after the temporary source buffer was
    // released. Only read a placed file again if it will actually be needed.
    let known = g.document.is_some() && ProbeReads::hash(ProbeReads::key(&f).as_ref()).is_some();
    // Status checks keep the disk-only path; a read that will use the result can fingerprint
    // the same buffer it decodes. Do not allocate merely for a known hash, a changed size or over the room limit.
    let keep = prefer_bytes && !known && f.has_room() && l.size.is_none_or(|size| size == f.size);
    if g.document.is_some()
        && !keep
        && let Some(same) = f.has_contents_of(l)
    {
        return (if same { Status::Ok } else { Status::Modified }, Some(f));
    }
    let bytes = match f.read() {
        Ok(bytes) => bytes,
        Err(_) => {
            // The early full-buffer read is only an optimization for placed documents. If it
            // fails (e.g. an allocation), retain the streamed comparison and let the actual
            // update report its own read error if the file is modified.
            if g.document.is_some()
                && keep
                && let Some(same) = f.has_contents_of(l)
            {
                return (if same { Status::Ok } else { Status::Modified }, Some(f));
            }
            return (Status::Missing, None);
        }
    };
    let same = match &l.hash {
        Some(h) => *h == f.bytes_hash(&bytes),
        // Linked before links kept a hash: the image the file decodes to.
        None => g.document.is_none() && super::place::dcs::raster(&bytes, Some(&f.path)).is_ok_and(|img| img.key == g.key),
    };
    f.bytes = Some(bytes);
    (if same { Status::Ok } else { Status::Modified }, Some(f))
}

/// The status of the file of group `g` of `doc`, for the replies that show it. A file is not held in memory
/// where its size and hash tell whether it changed. One that has never been read is not read either: it is a
/// modified file while it can be opened.
///
/// The Links panel and Preflight ask on the UI thread every two seconds, with `scanned`: what a file's size
/// and time do not tell is then as the link watch's worker found it last. The objects of a file that it has
/// not compared since its size or time changed are added to `uncompared`. A file never compared counts as unchanged.
fn shown_status(doc: &Document, g: &Group, base: LinkBase, scanned: Option<Scanned>, uncompared: &mut BTreeSet<NodeId>) -> (Status, Option<Found>) {
    let Some(mut f) = find_file(g, base) else { return (Status::Missing, None) };
    if is_unread(doc, &g.link, &g.key, g.document.is_some()) {
        let there = fileio::read_file_head(&f.path, 0).is_ok();
        return if there { (Status::Modified, Some(f)) } else { (Status::Missing, None) };
    }
    let l = &g.link;
    let plates = scanned.map(|scanned| scanned.plates);
    if let Some(contents) = scanned.and_then(|scanned| scanned.contents) {
        if plates_changed(g, &f, plates) {
            return (Status::Modified, Some(f));
        }
        if f.is_as_linked(l) {
            return (Status::Ok, Some(f));
        }
        let resized = l.hash.is_some() && l.size.is_some_and(|size| size != f.size);
        let status = if resized && fileio::can_read(&f.path, f.size) {
            Status::Modified
        } else {
            let (status, compared) = contents.status(g, &f).unwrap_or((Status::Ok, false));
            if !compared {
                uncompared.extend(g.drawn_ids());
            }
            status
        };
        return (status, (status != Status::Missing).then_some(f));
    }
    if g.plate_files.is_empty()
        && !f.is_as_linked(l)
        && let Some(same) = f.has_contents_of(l)
    {
        return (if same { Status::Ok } else { Status::Modified }, Some(f));
    }
    compare_file(g, f, plates, false)
}

/// Whether [`probe`] would find group `g`'s file missing, without reading or hashing its content.
/// A changed file is opened to check it can be read, and nothing more: the canvas markers ask only
/// this, and with Update Links set to Manually a changed file keeps differing from its stored link,
/// so a full probe would read the whole file again on every look while the markers are on.
fn missing(g: &Group, base: LinkBase) -> bool {
    #[cfg(test)]
    probe_gate::hold(&g.link.path);
    let Some(f) = locate(&g.link, base) else { return true };
    let l = &g.link;
    if !g.plate_files.is_empty() && compare_plate_files(&g.plate_files, &f.path, false) == PlateComparison::Changed {
        return false;
    }
    if l.size == Some(f.size) && l.modified.is_some() && l.modified == f.modified {
        return false;
    }
    fileio::read_file_head(&f.path, 0).is_err()
}

/// Does `d` lack the full file content for `key`?
pub(crate) fn previewing(d: &Document, key: &str) -> bool {
    d.images.get(key).is_none_or(ImageBlob::is_proxy)
}

/// A linked raster image whose file is an EPS (Preferences › File Handling › Use Low Resolution
/// Proxy for Linked EPS).
fn linked_eps(link: &LinkInfo) -> bool {
    fileio::format_for_name(link.name()).is_some_and(|f| f.id == "eps")
}

/// With `low_res_proxy_eps`, a linked EPS image that already shows its saved preview keeps it on
/// open instead of reading the file again (Update Links still reads modified files).
fn keep_eps_preview(low_res_proxy_eps: bool, g: &Group, d: &Document) -> bool {
    low_res_proxy_eps && g.document.is_none() && linked_eps(&g.link) && previewing(d, &g.key)
}

/// Is the linked file `f` found a DCS file? Only the start of the file is read, unless a binary EPS
/// header puts its PostScript further on; a DCS file read in full stays in `f`. A file that can't
/// be read is not one.
fn is_dcs_file(f: &mut Found) -> bool {
    probe_dcs_file(f).unwrap_or(false)
}

fn probe_dcs_file(f: &mut Found) -> Option<bool> {
    use super::place::dcs;
    if let Some(b) = &f.bytes {
        return Some(dcs::is_dcs(b));
    }
    let head = fileio::read_file_head(&f.path, dcs::HEAD_BYTES).ok()?;
    if let Some(is) = dcs::head_is_dcs(&head, f.size) {
        return Some(is);
    }
    let b = f.read().ok()?;
    let is = dcs::is_dcs(&b);
    if is {
        f.bytes = Some(b);
    }
    Some(is)
}

/// Returns the stored content that counts as read. A placed document can show its saved preview.
pub(crate) fn read_blob<'a>(d: &'a Document, key: &str, placed_document: bool) -> Option<&'a ImageBlob> {
    d.images.get(key).filter(|blob| placed_document || !blob.is_proxy())
}

/// Whether the group needs to reread an unchanged file. A placed document can keep its preview.
fn stale(d: &Document, g: &Group) -> bool {
    read_blob(d, &g.key, g.document.is_some()).is_none()
}

/// What a link's file is looked for by: its stored path and its stored relative path.
pub(crate) type LinkPlace = (String, Option<String>);

/// The [`LinkPlace`] of `link`.
pub(crate) fn link_place(link: &LinkInfo) -> LinkPlace {
    (link.path.clone(), link.relative.clone())
}

/// The [`LinkPlace`] of a link and the key of the content its object shows. Objects whose links have
/// one place can show different content of a file that is missing now.
pub(crate) type ShownLink = (LinkPlace, String);

/// A linked file of a document (File → Package): its path, its name and where its bytes are.
pub(crate) struct LinkedFile {
    /// The links' stored path.
    pub path: String,
    /// The links that lead to this file, each once.
    pub links: Vec<ShownLink>,
    /// The file name of the stored path.
    pub name: String,
    /// `None` for [`LinkedBytes::Unread`]. For [`LinkedBytes::Held`], the hash of the content the
    /// document holds, else the hash the link recorded, else `None`.
    pub held_hash: Option<String>,
    /// Where the file is, which may be next to the current document after a move.
    /// Nested links must be resolved against this folder, not the obsolete original path.
    pub found_path: Option<String>,
    /// Where [`Self::read`] takes its bytes from.
    pub bytes: LinkedBytes,
    /// The number of the first of `links` in the order [`linked_files`] visits them. It visits each
    /// stored path and content group with its relative paths.
    pub first: usize,
    /// The number of each of `links`, in their order, and what the document holds for it.
    held: Vec<(usize, Rc<HeldFile>)>,
}

/// Where the bytes of a [`LinkedFile`] are.
pub(crate) enum LinkedBytes {
    /// In the file at [`LinkedFile::found_path`], which has not been read.
    Unread,
    /// The bytes the document holds of the file, of any linked format, or `None` when it holds none or
    /// only a preview.
    Held(Option<Arc<Vec<u8>>>),
}

/// The content a document holds of a linked file.
struct HeldFile {
    /// [`held_file`].
    bytes: Option<Arc<Vec<u8>>>,
    /// The hash the link keeps of the file as last read.
    link_hash: Option<String>,
    /// The hash of `bytes`, once it was asked for.
    hashed: OnceCell<String>,
}

impl HeldFile {
    fn hash(&self) -> Option<String> {
        self.bytes.as_ref().map(|bytes| self.hashed.get_or_init(|| hash_bytes(bytes)).clone()).or_else(|| self.link_hash.clone())
    }
}

impl LinkedFile {
    /// The file's bytes, read now when it was found. `None` when it can't be read
    /// ([`Self::held_versions`] then stand for it) and when the document holds nothing of a missing one.
    pub fn read(&self) -> Option<Arc<Vec<u8>>> {
        match &self.bytes {
            LinkedBytes::Unread => read_file(self.found_path.as_deref()?).ok().map(fileio::share_file),
            LinkedBytes::Held(bytes) => bytes.clone(),
        }
    }

    /// What the document holds of the file, for one that is missing or can't be read: one file for each
    /// content that its links show.
    pub fn held_versions(&self) -> Vec<Self> {
        let mut out: Vec<Self> = vec![];
        let mut index: BTreeMap<Option<String>, usize> = BTreeMap::new();
        for (link, (number, held)) in self.links.iter().zip(&self.held) {
            let held_hash = held.hash();
            let i = *index.entry(held_hash.clone()).or_insert(out.len());
            if let Some(known) = out.get_mut(i) {
                known.links.push(link.clone());
                known.held.push((*number, held.clone()));
                if matches!(known.bytes, LinkedBytes::Held(None)) {
                    known.bytes = LinkedBytes::Held(held.bytes.clone());
                }
                continue;
            }
            out.push(Self {
                path: self.path.clone(),
                links: vec![link.clone()],
                name: self.name.clone(),
                held_hash,
                found_path: self.found_path.clone(),
                bytes: LinkedBytes::Held(held.bytes.clone()),
                first: *number,
                held: vec![(*number, held.clone())],
            });
        }
        out
    }
}

/// Every file the linked images of `d` (looking from `base`) show, in the layers, symbols and
/// patterns, once for each stored path that leads to it. The links of one stored path can lead to
/// several files by their relative paths. Those whose file is missing are one file when they show one
/// content, and files of their own when they show different content. Reads are deferred to
/// [`LinkedFile::read`]. The caller decides how many file payloads to keep.
pub(crate) fn linked_files(d: &Document, base: LinkBase) -> Vec<LinkedFile> {
    let mut seen: BTreeSet<ShownLink> = BTreeSet::new();
    // Each place is looked at once, whatever content is shown of it.
    let mut located: BTreeMap<LinkPlace, Option<String>> = BTreeMap::new();
    let mut files: Vec<LinkedFile> = vec![];
    // The index in `files` by stored path and path found.
    let mut index: BTreeMap<(String, Option<String>), usize> = BTreeMap::new();
    for g in groups(d, None) {
        let held = Rc::new(HeldFile { bytes: held_file(d, &g), link_hash: g.link.hash.clone(), hashed: OnceCell::new() });
        for link in g.links() {
            let place = link_place(&link);
            let shown = (place.clone(), g.key.clone());
            let first = seen.len();
            if !seen.insert(shown.clone()) {
                continue;
            }
            let found_path = located.entry(place).or_insert_with(|| located_path(&link, base)).clone();
            let i = *index.entry((link.path.clone(), found_path.clone())).or_insert(files.len());
            if let Some(known) = files.get_mut(i) {
                known.links.push(shown);
                known.held.push((first, held.clone()));
                continue;
            }
            let name = link.name().to_string();
            let (links, held) = (vec![shown], vec![(first, held.clone())]);
            files.push(LinkedFile { path: link.path, links, name, held_hash: None, found_path, bytes: LinkedBytes::Unread, first, held });
        }
    }
    let mut files: Vec<LinkedFile> =
        files.into_iter().flat_map(|file| if file.found_path.is_some() { vec![file] } else { file.held_versions() }).collect();
    files.sort_by_key(|file| file.first);
    files
}

/// The content `d` holds of the file of group `g`, when it is the file's own.
fn held_file(d: &Document, g: &Group) -> Option<Arc<Vec<u8>>> {
    let name = g.link.name();
    let blob = d.images.get(&g.key).filter(|b| !b.is_proxy())?;
    let named = fileio::format_for_name(name).or_else(|| fileio::readable_format_for_name(name));
    // A placed document's PostScript bytes are its file's own only when its name is one that
    // PostScript is read from (`.eps`, `.epsf`, `.ps`, a PostScript `.ai` or `.ait`).
    let postscript = || {
        g.document.is_some()
            && matches!(fileio::extension(name).as_str(), "eps" | "epsf" | "ps" | "ai" | "ait")
            && blob.mime == super::place::document::POSTSCRIPT
            && super::place::document::is_postscript(&blob.bytes)
    };
    (named.is_some_and(|f| f.mime == blob.mime) || postscript()).then(|| blob.bytes.clone())
}

/// `d` for output: linked raster images that still show only their saved preview read their files
/// again (Preferences › Use Low Resolution Proxy for Linked EPS keeps the preview on screen only).
/// If `sources` includes art left out of `d`, its links can supply the original pixels for a key
/// whose included links could not be read.
pub(crate) fn full_linked_images<'a>(d: &'a Document, sources: &Document, base: LinkBase) -> (Cow<'a, Document>, Vec<String>) {
    output_linked_images(d, sources, base, OutputArt::All)
}

#[derive(Clone, Copy)]
pub(super) enum OutputArt<'a> {
    All,
    /// [`Self::All`], with the template sublayers that drawing leaves out of a placed file's art.
    /// Linked images that keep only their previews give a warning when `image_warnings` is set.
    Editable {
        image_warnings: bool,
    },
    AllWithReadableLinks(&'a SvgLinkChecks),
    /// Visible art for print, with the notes from the linked raster reads.
    Print(&'a RefCell<ProfileNotes>),
    /// All the art but the placed documents whose keys are not given.
    Placed(&'a std::collections::HashSet<String>),
}

impl OutputArt<'_> {
    /// Does the output warn of linked images that keep only their previews?
    pub(super) fn warns_of_images(self) -> bool {
        matches!(self, Self::All | Self::Editable { image_warnings: true })
    }

    pub(super) fn includes(self, n: &Node, mask: Option<&vectorcraft_doc::OpacityMask>, symbol_root: bool) -> bool {
        match self {
            Self::All | Self::Editable { .. } | Self::AllWithReadableLinks(_) => true,
            Self::Print(_) => mask.map_or(n.visible || symbol_root, |mask| !mask.disabled) && !n.is_template(),
            Self::Placed(keys) => !matches!(&n.kind, NodeKind::PlacedDocument(p) if !keys.contains(&p.key)),
        }
    }

    /// The art to prepare in the files that placed documents show. The keys of [`Self::Placed`] are
    /// those of the document that places them, so all the art in the files counts.
    pub(super) fn in_placed_files(self) -> Self {
        if matches!(self, Self::Placed(_)) { Self::All } else { self }
    }
}

/// Candidate files consulted during output preparation, including missing files and plate sidecars.
#[derive(Clone, Default)]
pub(super) struct OutputFiles {
    stamps: BTreeMap<String, Option<OutputFileStamp>>,
    hashes: BTreeMap<String, OutputFingerprint>,
}

#[derive(Clone)]
enum OutputFingerprint {
    Read(u64, String),
    Unreadable {
        max_size: u64,
    },
    /// There was no memory for the file.
    NoMemory,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, PartialEq, Eq)]
struct OutputFileStamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
    created: Option<std::time::SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
    #[cfg(windows)]
    identity: Option<vectorcraft_doc::source::FileId>,
}

#[cfg(not(target_arch = "wasm32"))]
fn output_file_stamp(path: &str) -> Option<OutputFileStamp> {
    let m = fileio::file_metadata(path).filter(std::fs::Metadata::is_file)?;
    Some(OutputFileStamp {
        len: m.len(),
        modified: m.modified().ok(),
        created: m.created().ok(),
        #[cfg(unix)]
        identity: {
            use std::os::unix::fs::MetadataExt;
            (m.dev(), m.ino(), m.ctime(), m.ctime_nsec())
        },
        #[cfg(windows)]
        identity: vectorcraft_doc::source::file_id(std::path::Path::new(path)),
    })
}

#[cfg(target_arch = "wasm32")]
type OutputFileStamp = ();

#[cfg(target_arch = "wasm32")]
fn output_file_stamp(_: &str) -> Option<OutputFileStamp> {
    None
}

thread_local! {
    static OUTPUT_FILES: std::cell::RefCell<Option<OutputFiles>> = const { std::cell::RefCell::new(None) };
}

/// The files that [`OutputFiles::capture`] is capturing on this thread, for the work an export hands to
/// another thread.
pub(in crate::cmd) fn captured_output_files() -> Option<OutputFiles> {
    OUTPUT_FILES.with_borrow(|files| files.clone())
}

/// Sets the files that [`OutputFiles::capture`] is capturing on this thread ([`captured_output_files`]).
pub(in crate::cmd) fn set_captured_output_files(files: Option<OutputFiles>) {
    OUTPUT_FILES.replace(files);
}

impl OutputFiles {
    pub(super) fn capture<T>(prepare: impl FnOnce() -> T) -> (T, Self) {
        struct Restore(Option<OutputFiles>);
        impl Drop for Restore {
            fn drop(&mut self) {
                OUTPUT_FILES.replace(self.0.take());
            }
        }

        let _restore = Restore(OUTPUT_FILES.replace(Some(Self::default())));
        let art = prepare();
        (art, OUTPUT_FILES.take().unwrap_or_default())
    }

    pub(super) fn include(&mut self, other: Self) {
        for (path, stamp) in other.stamps {
            self.stamps.entry(path).or_insert(stamp);
        }
        for (path, hash) in other.hashes {
            self.hashes.entry(path).or_insert(hash);
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.stamps.is_empty()
    }

    #[cfg(test)]
    pub(super) fn assume_current_stamps(&mut self) {
        for (path, stamp) in &mut self.stamps {
            *stamp = output_file_stamp(path);
        }
    }

    pub(super) fn changed(&self, verify_contents: bool) -> bool {
        self.stamps.iter().any(|(path, before)| output_file_stamp(path) != *before)
            || (verify_contents
                && self.hashes.iter().any(|(path, before)| match before {
                    OutputFingerprint::Read(size, hash) => fileio::hash_file(path, *size).as_ref() != Some(hash),
                    OutputFingerprint::Unreadable { max_size } => fileio::file_stamp(path)
                        .is_some_and(|(size, _)| can_retry_output_read(size, *max_size) && fileio::hash_file(path, size).is_some()),
                    OutputFingerprint::NoMemory => {
                        fileio::file_stamp(path).is_some_and(|(size, _)| vectorcraft_doc::source::need_memory(size).is_ok())
                    }
                }))
    }
}

/// Allows an output read of `size` bytes to be retried within the recorded limit, or, for a linked document
/// refused at [`MAX_FILE`](super::place::document::MAX_FILE), within the room there is for it now.
fn can_retry_output_read(size: u64, max_size: u64) -> bool {
    use super::place::document::{MAX_FILE, file_room};
    size <= max_size || (max_size == MAX_FILE as u64 && size <= file_room(size) as u64)
}

/// Record the state before trying the file, so a change during preparation invalidates the result.
pub(super) fn watch_output_file(path: &str) {
    OUTPUT_FILES.with_borrow_mut(|files| {
        if let Some(files) = files
            && !files.stamps.contains_key(path)
        {
            files.stamps.insert(path.to_owned(), output_file_stamp(path));
        }
    });
}

/// Save the fingerprint from an output read for the forced preview check.
pub(super) fn watch_output_hash(path: &str, size: u64, hash: impl FnOnce() -> String) {
    OUTPUT_FILES.with_borrow_mut(|files| {
        if let Some(files) = files {
            files.hashes.entry(path.to_owned()).or_insert_with(|| OutputFingerprint::Read(size, hash()));
        }
    });
}

/// Remember an unreadable candidate with a known stamp so a later content check can retry it.
pub(super) fn watch_output_read_failure(path: &str, max_size: u64) {
    watch_output_failure(path, OutputFingerprint::Unreadable { max_size });
}

/// Remember a file there was no memory for, so a later content check retries it once there is.
pub(super) fn watch_output_without_memory(path: &str) {
    watch_output_failure(path, OutputFingerprint::NoMemory);
}

fn watch_output_failure(path: &str, why: OutputFingerprint) {
    OUTPUT_FILES.with_borrow_mut(|files| {
        if let Some(files) = files
            && files.stamps.get(path).is_some_and(Option::is_some)
        {
            files.hashes.entry(path.to_owned()).or_insert(why);
        }
    });
}

/// Supply output pixels for the document being exported.
pub(super) fn output_linked_images<'a>(d: &'a Document, sources: &Document, base: LinkBase, art: OutputArt<'_>) -> (Cow<'a, Document>, Vec<String>) {
    output_linked_images_with_cache(d, sources, base, false, art, OutputSearch::All, &mut OutputImageCache::for_art(art))
}

/// For a recovered placed document, verify the primary link against the stored image as well as
/// any alternates.
pub(super) fn output_linked_images_with_cache<'a>(
    d: &'a Document,
    sources: &Document,
    base: LinkBase,
    verify_primary: bool,
    art: OutputArt<'_>,
    search: OutputSearch,
    decoded: &mut OutputImageCache,
) -> (Cow<'a, Document>, Vec<String>) {
    let mut keys = BTreeSet::new();
    // The images that `art` includes and that show their previews.
    let mut included = BTreeSet::new();
    let mut svg_candidates = SvgHrefCandidates::new();
    let mut svg_plates = BTreeMap::new();
    let svg_checks = match art {
        OutputArt::AllWithReadableLinks(checks) if search != OutputSearch::Primary => Some(checks),
        _ => None,
    };
    decoded.key_hashes.clear();
    // The art of the stored brushes draws its images too.
    with_brush_art(d).visit_stored_where(
        |n, mask, symbol_root| art.includes(n, mask, symbol_root),
        |n, _| {
            let NodeKind::Image(im) = &n.kind else { return };
            let Some((blob, link)) = d.image_blob(im).zip(im.link.as_ref()) else { return };
            if blob.is_proxy() {
                let key = (im.key.clone(), link.pixels.clone());
                keys.insert(key.clone());
                included.insert(n.id);
                let hash = link.hash.clone();
                let recorded = decoded.key_hashes.entry(key).or_insert_with(|| hash.clone());
                if *recorded != hash {
                    *recorded = None;
                }
            }
            if svg_checks.is_some() && d.shown_image(n, im).link.is_some() {
                let plates = svg_plates.entry(im.key.clone()).or_insert_with(|| Arc::new(blob.plate_files()));
                let policy_href = link.pixels != LinkedPixels::File && link.hash.as_deref() == im.key.split(' ').next();
                if blob.is_proxy() || !plates.is_empty() || policy_href {
                    svg_candidates.insert(n.id, (im.key.clone(), plates.clone(), blob.is_proxy()));
                }
            }
        },
    );
    if keys.is_empty() && svg_candidates.is_empty() && decoded.primary_notes.notes.is_empty() {
        return (Cow::Borrowed(d), vec![]);
    }
    let mut recovered = BTreeMap::new();
    let mut tried = BTreeMap::<_, BTreeSet<_>>::new();
    for (source, outside) in [(d, false), (sources, true)] {
        if keys.is_empty() || (outside && std::ptr::eq(d, sources)) {
            break;
        }
        for g in groups_where(source, None, |n, mask, symbol_root| outside || art.includes(n, mask, symbol_root), &Places::new()) {
            let key = (g.key.clone(), g.link.pixels.clone());
            if g.document.is_some() || !keys.contains(&key) {
                continue;
            }
            let links = tried.entry(key.clone()).or_default();
            let preview = d.images.get(&g.key).map(|b| &b.bytes);
            // A link without a relative path is looked for only at places the others are looked for at too.
            let relatives = std::iter::once(g.link.relative.clone()).chain(g.other_relatives.into_iter().filter(Option::is_some));
            let mut seen = BTreeSet::new();
            let image = relatives
                .filter_map(|relative| {
                    let check = if outside || !links.is_empty() {
                        OutputImageCheck::Alternate
                    } else if verify_primary {
                        OutputImageCheck::VerifyOriginal
                    } else {
                        OutputImageCheck::Original
                    };
                    links.insert((g.link.path.clone(), relative.clone())).then(|| (LinkInfo { relative, ..g.link.clone() }, check))
                })
                .find_map(|(link, check)| output_image(&g.key, &link, (base, search), preview, check, (&mut seen, decoded)));
            if let Some(image) = image {
                keys.remove(&key);
                recovered.insert(key, image);
            }
        }
    }
    // Each link's own file is checked against its own hash, including links that share an image but record different files.
    let hashes = std::mem::take(&mut decoded.key_hashes);
    decoded.svg_plate_checks.retain(|(key, _), verified| *verified || hashes.get(key) != Some(&None));
    let mut out = Cow::Borrowed(d);
    let mut notes = std::mem::take(&mut decoded.primary_notes);
    if !recovered.is_empty() || !svg_candidates.is_empty() {
        let doc = out.to_mut();
        editing_brush_art(doc, |doc| {
            let held = keys.iter().map(|(key, _)| key.as_str()).collect();
            let blobs = recovered_blobs(doc, &mut recovered, &held);
            // SVG hrefs for the exported document can follow a readable source independently
            // of the verified pixels used for output.
            let mut printed = match art {
                OutputArt::Print(notes) => Some(notes.borrow_mut()),
                _ => None,
            };
            use_raster_sources(
                doc,
                (&recovered, &included),
                base,
                (&svg_candidates, svg_checks),
                verify_primary,
                decoded,
                printed.as_deref_mut().unwrap_or(&mut notes),
            );
            let update_masks = !recovered.is_empty();
            for recovered in recovered.into_values() {
                if recovered.unread {
                    super::place::dcs::add_spot_swatches(doc, &recovered.image.blob.spot_plates());
                }
            }
            doc.images.extend(blobs);
            if update_masks {
                super::refresh_color_masks(None, doc);
            }
        });
    }
    let mut warnings = vec![];
    if search == OutputSearch::Primary {
        decoded.primary_notes = notes;
    } else if !matches!(art, OutputArt::Editable { image_warnings: false }) {
        warnings = notes.warnings();
        let images = notes.images_by_warning();
        if !images.is_empty() {
            let out = out.to_mut();
            out.keep_image_notes(&images);
            out.mark_unaffected_images(notes.unaffected);
        }
    }
    if search != OutputSearch::Primary && !keys.is_empty() {
        let limited = base.alternate.is_some_and(|alternate| alternate.limited.load(Ordering::Relaxed));
        let keys = keys.into_iter().map(|(key, _)| key).collect::<BTreeSet<_>>();
        if limited {
            out.to_mut().mark_image_preview_read_limit(&keys);
        }
        if art.warns_of_images() {
            if limited {
                warn_image_preview_limit(keys.len(), &mut warnings);
            } else {
                warn_image_previews(keys.len(), &mut warnings);
            }
        }
    }
    (out, warnings)
}

pub(super) fn warn_image_previews(count: usize, warnings: &mut Vec<String>) {
    match count {
        0 => {}
        1 => {
            warnings.push("1 linked image output as its preview: its source is missing, unreadable, or has changed (relink or update it)".to_string())
        }
        n => warnings.push(format!(
            "{n} linked images output as their previews: their sources are missing, unreadable, or have changed (relink or update them)"
        )),
    }
}

pub(super) fn warn_image_preview_limit(count: usize, warnings: &mut Vec<String>) {
    match count {
        0 => {}
        1 => warnings.push("1 linked image output as its preview: the source search reached its read limit".into()),
        n => warnings.push(format!("{n} linked images output as their previews: the source search reached its read limit")),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputImageCheck {
    Original,
    VerifyOriginal,
    Alternate,
}

type OutputImageKey = (String, LinkedPixels);
type RasterSources = BTreeMap<OutputImageKey, RecoveredImage>;

fn recovered_blobs(d: &Document, sources: &mut RasterSources, held: &BTreeSet<&str>) -> BTreeMap<String, ImageBlob> {
    let mut blobs: BTreeMap<String, ImageBlob> = BTreeMap::new();
    for ((key, _), source) in sources {
        let blob = &source.image.blob;
        let assigned = if !held.contains(key.as_str()) && blobs.get(key).is_none_or(|old: &ImageBlob| old.bytes == blob.bytes) {
            key.clone()
        } else {
            recovery_key(blob, None, |key| blobs.get(key).or_else(|| d.images.get(key)))
        };
        source.image.blob = blobs.entry(assigned.clone()).or_insert_with(|| blob.clone()).clone();
        source.image.key = assigned;
    }
    blobs
}

/// A distinct recovered image uses its content key, with a copy number if the key is occupied.
fn recovery_key<'a>(blob: &ImageBlob, reserved: Option<&str>, stored: impl Fn(&str) -> Option<&'a ImageBlob>) -> String {
    let content = blob.content_key();
    let copies = (2u64..).map(|n| format!("{content} {n}"));
    std::iter::once(content.clone())
        .chain(copies)
        .find(|key| reserved != Some(key.as_str()) && stored(key).is_none_or(|old| !old.is_proxy() && old.bytes == blob.bytes))
        .unwrap_or_else(|| content.clone())
}

struct RecoveredImage {
    image: RasterImage,
    link: LinkInfo,
    unread: bool,
    color_note: Option<String>,
}

impl RecoveredImage {
    /// Adds to `notes` what image object `id`, which shows this file, loses of its color, when it is `included`.
    fn report_color(&self, notes: &mut ProfileNotes, id: NodeId, included: &BTreeSet<NodeId>, loss: Option<&str>) {
        if !included.contains(&id) {
            return;
        }
        if let Some(note) = joined_image_notes(self.color_note.as_deref(), loss) {
            notes.add(&self.link.path, note);
            notes.add_image(&self.link.path, &self.image.blob.bytes);
        } else {
            notes.unaffected.insert(id);
        }
    }
}

#[derive(Default)]
struct SvgLinkWarnings {
    unverified: BTreeSet<String>,
    unavailable: BTreeSet<String>,
}

impl SvgLinkWarnings {
    fn warn(self, warnings: &mut Vec<String>) {
        match self.unverified.len() {
            0 => {}
            1 => warnings.push("SVG export found a changed or unverifiable linked image source (relink or update it)".into()),
            n => warnings.push(format!("SVG export found {n} changed or unverifiable linked image sources (relink or update them)")),
        }
        match self.unavailable.len() {
            0 => {}
            1 => warnings.push("SVG export found a linked image source that is missing or unreadable".into()),
            n => warnings.push(format!("SVG export found {n} linked image sources that are missing or unreadable")),
        }
    }
}

enum SvgLinkCheck {
    Unavailable,
    Unverified,
    Plates(Arc<Vec<PlateFile>>),
}

type SvgSourceIdentity = (String, Option<String>, BTreeMap<String, String>);

fn svg_source_identity(href: &str, link: &LinkInfo) -> SvgSourceIdentity {
    (href.to_owned(), link.hash.clone(), link.plate_names.clone())
}

struct SvgImageChecks {
    // Keep the allocation alive while its address identifies the image.
    _bytes: Arc<Vec<u8>>,
    links: BTreeMap<SvgSourceIdentity, SvgLinkCheck>,
}

/// Source checks belong to the external image references the writer actually emits.
#[derive(Default)]
pub(super) struct SvgLinkChecks {
    // Placed art prefixes its resource keys but shares the underlying image bytes.
    pending: RefCell<BTreeMap<*const Vec<u8>, SvgImageChecks>>,
    warnings: RefCell<SvgLinkWarnings>,
    verified: RefCell<BTreeMap<String, String>>,
}

impl SvgLinkChecks {
    pub(super) fn verified(&self, link: &LinkInfo) -> bool {
        link.hash.as_ref().is_some_and(|hash| self.verified.borrow().get(&link.path) == Some(hash))
    }

    fn record_file_hash(&self, link: &LinkInfo, decoded: &OutputImageCache) {
        if link.pixels != LinkedPixels::File
            && let Some(Some(hash)) = decoded.svg_reads.as_ref().and_then(|reads| reads.get(&link.path))
        {
            self.verified.borrow_mut().insert(link.path.clone(), hash.clone());
        }
    }

    fn record(&self, bytes: &Arc<Vec<u8>>, link: &LinkInfo, check: SvgLinkCheck) {
        let mut pending = self.pending.borrow_mut();
        let checks = pending.entry(Arc::as_ptr(bytes)).or_insert_with(|| SvgImageChecks { _bytes: bytes.clone(), links: BTreeMap::new() });
        checks.links.entry(svg_source_identity(&link.path, link)).or_insert(check);
    }

    pub(super) fn href_written(&self, blob: &ImageBlob, link: &LinkInfo) {
        let href = &link.path;
        let identity = svg_source_identity(href, link);
        let mut pending = self.pending.borrow_mut();
        let Some(check) = pending.get_mut(&Arc::as_ptr(&blob.bytes)).and_then(|checks| checks.links.remove(&identity)) else {
            return;
        };
        let mut warnings = self.warnings.borrow_mut();
        match check {
            SvgLinkCheck::Unavailable => {
                warnings.unavailable.insert(href.to_owned());
            }
            SvgLinkCheck::Plates(plates) if saved_svg_plates_match(&plates, href) => {}
            SvgLinkCheck::Plates(_) | SvgLinkCheck::Unverified => {
                warnings.unverified.insert(href.to_owned());
            }
        }
    }

    pub(super) fn warn(self, warnings: &mut Vec<String>) {
        self.warnings.into_inner().warn(warnings);
    }
}

/// Each candidate names the stored blob, its plate files, and whether it is a preview.
type SvgHrefCandidates = BTreeMap<NodeId, (String, Arc<Vec<PlateFile>>, bool)>;

/// The linked images of `d` show the files in `sources`, by preview key and color rule. `refused`
/// collects color policy notes and what those files leave off ([`LinkColors::settle`]) of the
/// images `included` in the output.
fn use_raster_sources(
    d: &mut Document,
    (sources, included): (&RasterSources, &BTreeSet<NodeId>),
    base: LinkBase<'_>,
    (svg_candidates, svg_checks): (&SvgHrefCandidates, Option<&SvgLinkChecks>),
    verify_primary: bool,
    decoded: &mut OutputImageCache,
    refused: &mut ProfileNotes,
) {
    let pick = |n: &Node| {
        matches!(&n.kind, NodeKind::Image(im) if im.link.as_ref().is_some_and(|link|
            sources.contains_key(&(im.key.clone(), link.pixels.clone())) || svg_candidates.contains_key(&n.id)))
    };
    let previews: BTreeMap<_, _> = sources
        .keys()
        .map(|(key, _)| key)
        .chain(svg_candidates.values().map(|(key, ..)| key))
        .filter_map(|key| d.images.get(key).map(|blob| (key.as_str(), blob.bytes.clone())))
        .collect();
    let spots = spot_names(d);
    let colors: BTreeMap<_, _> =
        sources.iter().filter(|(_, source)| source.unread).map(|(key, source)| (key, LinkColors::of(&source.image, &spots))).collect();
    let mut readable = BTreeMap::new();
    let mut hrefs = BTreeMap::new();
    let mut make = |n: &Node, held: Option<(&PathData, FillRule)>| {
        let mut out = n.clone();
        let NodeKind::Image(im) = &mut out.kind else { return (out, ClipTo::Keep) };
        let Some(link) = im.link.as_mut() else { return (out, ClipTo::Keep) };
        let key = (im.key.clone(), link.pixels.clone());
        let source = sources.get(&key);
        let preview = previews.get(im.key.as_str());
        // Inside a placement, give any verified recovery priority over an unverified href.
        let svg_plates = svg_candidates.get(&n.id);
        let resolve = svg_plates.is_some() && (!verify_primary || source.is_none());
        let (keeps_href, check) = if let Some((_, plates, proxy)) = svg_plates.filter(|_| resolve) {
            let found = hrefs.entry((link.path.clone(), link.relative.clone())).or_insert_with(|| readable_svg_href(link, base, decoded)).as_ref();
            let proxy_plates_verified =
                !*proxy || !plates.is_empty() || found.is_none_or(|(path, _)| decoded.verify_svg_plates(&im.key, link, path, preview));
            resolve_svg_href(link, source, found, proxy_plates_verified, plates)
        } else {
            (false, None)
        };
        let record = |link: &LinkInfo, decoded: &OutputImageCache| {
            if let Some(checks) = svg_checks {
                checks.record_file_hash(link, decoded);
                let bytes = im.pixels.as_ref().map(|blob| &blob.bytes).or_else(|| source.map(|r| &r.image.blob.bytes)).or(preview);
                if let (Some(check), Some(bytes)) = (check, bytes) {
                    checks.record(bytes, link, check);
                }
            }
        };
        let Some(source) = source else {
            record(link, decoded);
            return (out, ClipTo::Keep);
        };
        let different_path = link.path != source.link.path || link.relative != source.link.relative;
        let own_source = (!keeps_href && !resolve && different_path)
            .then(|| {
                let identity = (key.clone(), link.path.clone(), link.relative.clone(), link.hash.clone(), link.plate_names.clone());
                readable
                    .entry(identity)
                    .or_insert_with(|| {
                        output_image(
                            &im.key,
                            link,
                            (base, OutputSearch::Primary),
                            preview,
                            OutputImageCheck::VerifyOriginal,
                            (&mut BTreeSet::new(), decoded),
                        )
                        .map(|original| original.link)
                    })
                    .as_ref()
            })
            .flatten();
        if let Some(own) = own_source {
            link.path.clone_from(&own.path);
            link.relative.clone_from(&own.relative);
            // A link whose file was never read takes the details of the read that gave its pixels.
            if source.unread && own.path == source.link.path {
                link.hash.clone_from(&source.link.hash);
                (link.size, link.modified) = (source.link.size, source.link.modified);
            }
        } else if !keeps_href && (source.unread || different_path) {
            link.path.clone_from(&source.link.path);
            link.relative.clone_from(&source.link.relative);
            // SVG changes the href while the writer still needs the saved verification identity.
            if !resolve {
                link.hash.clone_from(&source.link.hash);
                link.size = source.link.size;
                link.modified = source.link.modified;
            }
        }
        record(link, decoded);
        im.key.clone_from(&source.image.key);
        // Only a source never read has its colors here.
        let Some(colors) = colors.get(&key) else {
            source.report_color(refused, n.id, included, None);
            return (out, ClipTo::Keep);
        };
        let img = &source.image;
        // A hidden image takes the pixels too, but its color is not missing from a print.
        let mut settle = |out: &mut Node| {
            let loss = colors.settle(out, awaits_file_color(n));
            source.report_color(refused, n.id, included, loss);
        };
        if n.is_distorted_image() {
            let link = im.link.clone();
            let clip = refill_distorted(&mut out, None, link.as_ref(), img, held);
            settle(&mut out);
            return (out, clip);
        }
        let xf = im.xf * Affine::scale_non_uniform(f64::from(im.width) / f64::from(img.width), f64::from(im.height) / f64::from(img.height));
        let clip = clip_to(im.xf, None, None, img, xf, held);
        (im.width, im.height, im.xf) = (img.width, img.height, xf);
        settle(&mut out);
        (out, clip)
    };
    Nested { pick: &pick, make: &mut make, next: 0 }.run_in_layers(d);
}

/// Verify full DCS images directly against the plate identity in their stored TIFF.
fn saved_svg_plates_match(plates: &[PlateFile], main: &str) -> bool {
    plates.iter().all(|plate| {
        let Some(path) = super::place::dcs::plate_file_path(main, &plate.name) else { return false };
        if let Some(hash) = &plate.hash {
            fileio::hash_file(&path, plate.size).as_ref() == Some(hash)
        } else {
            file_stamp(&path).is_some_and(|(size, modified)| size == plate.size && modified.unwrap_or(0) == plate.modified)
        }
    })
}

fn resolve_svg_href(
    link: &mut LinkInfo,
    recovered: Option<&RecoveredImage>,
    found: Option<&(String, String)>,
    proxy_plates_verified: bool,
    plates: &Arc<Vec<PlateFile>>,
) -> (bool, Option<SvgLinkCheck>) {
    let selected = found.map(|(path, hash)| (path, Some(hash))).or_else(|| recovered.map(|r| (&r.link.path, r.link.hash.as_ref())));
    let Some((path, hash)) = selected else {
        return (false, Some(SvgLinkCheck::Unavailable));
    };
    let same_bytes = link.hash.as_ref().is_some_and(|saved| Some(saved) == hash);
    let recovered_without_hash = link.hash.is_none() && recovered.is_some_and(|r| r.link.path == *path);
    let check = if !proxy_plates_verified || (!same_bytes && !recovered_without_hash) {
        Some(SvgLinkCheck::Unverified)
    } else {
        (!plates.is_empty()).then(|| SvgLinkCheck::Plates(plates.clone()))
    };
    let keeps_href = found.is_some() && recovered.is_none_or(|r| link.path != r.link.path);
    if keeps_href {
        link.path.clone_from(path);
    }
    (keeps_href, check)
}

fn readable_svg_href(link: &LinkInfo, base: LinkBase<'_>, reads: &mut OutputImageCache) -> Option<(String, String)> {
    primary_places(link, base).find_map(|path| {
        watch_output_file(&path);
        let candidates = reads.svg_reads.as_mut()?;
        let hash = candidates.entry(path.clone()).or_insert_with(|| fileio::hash_file(&path, file_stamp(&path)?.0));
        hash.clone().map(|hash| (path, hash))
    })
}

/// Read a linked raster for output. An alternate file must draw the exact image the shared key
/// represents, including any renamed spot plates, or have the bytes that every link drawing the key
/// records.
fn output_image(
    key: &str,
    link: &LinkInfo,
    (base, search): (LinkBase, OutputSearch),
    proxy: Option<&Arc<Vec<u8>>>,
    check: OutputImageCheck,
    (seen, decoded): (&mut BTreeSet<String>, &mut OutputImageCache),
) -> Option<RecoveredImage> {
    let mut files =
        search.places(link, base).filter(|path| seen.insert(path.clone())).inspect(|path| watch_output_file(path)).filter_map(found_at).map(
            |mut file| {
                file.relative = Some(base.relative.and_then(|from| relative_to_document(&file.path, from)));
                file
            },
        );
    let first = files.next()?;
    let primary = follow_from(&link.path, base.doc, base.doc, fileio::document_path);
    let check = if search != OutputSearch::Copies && primary.as_deref() == Some(first.path.as_str()) { check } else { OutputImageCheck::Alternate };
    read_output_image(key, link, first, proxy, check, decoded)
        .or_else(|| files.find_map(|file| read_output_image(key, link, file, proxy, OutputImageCheck::Alternate, decoded)))
}

struct DecodedOutputImage {
    bytes: Arc<Vec<u8>>,
    image: RasterImage,
    hash: String,
}

type SvgPlateCheck = (OutputImageKey, SvgSourceIdentity);

/// Cache only this preparation pass. A candidate can be valid for a different link group,
/// whose original identity and plate mapping must still be checked independently.
pub(super) struct OutputImageCache {
    candidates: BTreeMap<String, Option<Arc<DecodedOutputImage>>>,
    bytes_left: usize,
    /// Warnings held until the copy pass so each file is reported once.
    primary_notes: ProfileNotes,
    /// The result of reading each main file for SVG, including files that failed to decode
    /// or were too large to keep in the decoded cache.
    svg_reads: Option<BTreeMap<String, Option<String>>>,
    svg_dcs_sources: BTreeMap<String, Option<bool>>,
    svg_plate_checks: BTreeMap<SvgPlateCheck, bool>,
    /// While an image is looked for, the hash shared by links with the same key and color rule; `None` when they record different ones or none. A file that doesn't reproduce the
    /// key stands for all of them only with that hash.
    key_hashes: BTreeMap<OutputImageKey, Option<String>>,
}

impl OutputImageCache {
    fn new() -> Self {
        Self {
            candidates: BTreeMap::new(),
            bytes_left: 64 << 20,
            primary_notes: ProfileNotes::default(),
            svg_reads: None,
            svg_dcs_sources: BTreeMap::new(),
            svg_plate_checks: BTreeMap::new(),
            key_hashes: BTreeMap::new(),
        }
    }

    pub(super) fn for_art(art: OutputArt<'_>) -> Self {
        Self { svg_reads: matches!(art, OutputArt::AllWithReadableLinks(_)).then(BTreeMap::new), ..Self::new() }
    }

    /// Drop decoded pixels while nested placements run their own recovery.
    /// Keep the color warnings and SVG checks for the copy pass.
    pub(super) fn finish_primary(&mut self) {
        *self = Self {
            primary_notes: std::mem::take(&mut self.primary_notes),
            svg_reads: self.svg_reads.take(),
            svg_dcs_sources: std::mem::take(&mut self.svg_dcs_sources),
            svg_plate_checks: std::mem::take(&mut self.svg_plate_checks),
            ..Self::new()
        };
    }

    fn verify_svg_plates(&mut self, key: &str, link: &LinkInfo, path: &str, preview: Option<&Arc<Vec<u8>>>) -> bool {
        let saved_dcs = preview.is_some_and(|bytes| fileio::has_dcs_identity(bytes));
        let mut file = None;
        if !saved_dcs {
            // A legacy preview has no plate identity. Classify the main source even when its
            // plate pixels could not be decoded, or only its href and hash have been read.
            let source_dcs = self.svg_dcs_sources.get(path).copied().unwrap_or_else(|| {
                file = found_at(path.to_owned());
                let dcs = file.as_mut().and_then(probe_dcs_file);
                self.svg_dcs_sources.insert(path.to_owned(), dcs);
                dcs
            });
            match source_dcs {
                Some(false) => return true,
                None => return false,
                Some(true) => {}
            }
        }
        let identity = ((key.to_owned(), link.pixels.clone()), svg_source_identity(path, link));
        if let Some(&verified) = self.svg_plate_checks.get(&identity) {
            return verified;
        }
        file.or_else(|| found_at(path.to_owned()))
            .and_then(|file| read_output_image(key, link, file, preview, OutputImageCheck::VerifyOriginal, self))
            .is_some()
    }

    fn cached(&mut self, file: &mut Found) -> Option<Arc<DecodedOutputImage>> {
        if let Some(decoded) = self.candidates.get(&file.path) {
            return decoded.clone();
        }
        let decoded = self.decode(file).map(Arc::new);
        let bytes = decoded.as_ref().map_or(0, |image| {
            let blob = &image.image.blob.bytes;
            image.bytes.len().saturating_add(if Arc::ptr_eq(&image.bytes, blob) { 0 } else { blob.len() })
        });
        if self.candidates.len() < 128
            && let Some(left) = self.bytes_left.checked_sub(bytes)
        {
            self.bytes_left = left;
            self.candidates.insert(file.path.clone(), decoded.clone());
        }
        decoded
    }

    fn decode(&mut self, file: &mut Found) -> Option<DecodedOutputImage> {
        let bytes = file.read().inspect_err(|_| watch_output_read_failure(&file.path, u64::MAX)).ok();
        let hash = bytes.as_ref().map(|bytes| hash_bytes(bytes));
        if let Some(reads) = &mut self.svg_reads {
            reads.insert(file.path.clone(), hash.clone());
        }
        let (bytes, hash) = (bytes?, hash?);
        watch_output_hash(&file.path, bytes.len() as u64, || hash.clone());
        use super::place::dcs;
        let is_dcs = dcs::is_dcs(&bytes);
        if self.svg_reads.is_some() {
            self.svg_dcs_sources.insert(file.path.clone(), Some(is_dcs));
        }
        let mut image =
            if is_dcs { dcs::read(&bytes, Some(&file.path)).map(|art| art.img) } else { FileBytes::Shared(&bytes).raster_image() }.ok()?;
        image.blob = readable(image.blob, kept_unread(&bytes), false).ok()?;
        image.gray = vectorcraft_import::freehand::is_gray(&bytes);
        let bytes = if bytes == image.blob.bytes { image.blob.bytes.clone() } else { bytes };
        Some(DecodedOutputImage { bytes, image, hash })
    }
}

fn read_output_image(
    key: &str,
    link: &LinkInfo,
    file: Found,
    proxy: Option<&Arc<Vec<u8>>>,
    check: OutputImageCheck,
    cache: &mut OutputImageCache,
) -> Option<RecoveredImage> {
    let path = cache.svg_reads.as_ref().map(|_| file.path.clone());
    let recovered = recover_output_image(key, link, file, proxy, check, cache);
    if let Some(path) = path
        && (cache.svg_dcs_sources.get(&path) == Some(&Some(true)) || proxy.is_some_and(|bytes| fileio::has_dcs_identity(bytes)))
    {
        cache.svg_plate_checks.insert(((key.to_owned(), link.pixels.clone()), svg_source_identity(&path, link)), recovered.is_some());
    }
    recovered
}

fn recover_output_image(
    key: &str,
    link: &LinkInfo,
    mut file: Found,
    proxy: Option<&Arc<Vec<u8>>>,
    check: OutputImageCheck,
    decoded: &mut OutputImageCache,
) -> Option<RecoveredImage> {
    let svg = decoded.svg_reads.is_some();
    let key_hash = decoded.key_hashes.get(&(key.to_owned(), link.pixels.clone())).filter(|_| !svg_link_key(key)).cloned();
    let decoded = decoded.cached(&mut file)?;
    let mut img = decoded.image.clone();
    let original = &decoded.image.blob;
    let hash = &decoded.hash;
    let renamed = rename_image_plates(original, &link.plate_names).ok()?;
    let blob = renamed.as_ref().unwrap_or(original);
    let proxy_bytes = proxy.map(|p| p.as_slice());
    let sidecars = !original.plate_files().is_empty();
    let saved_dcs = proxy_bytes.is_some_and(fileio::has_dcs_identity);
    let unread_original = check != OutputImageCheck::Alternate && !saved_dcs && proxy_bytes.is_some_and(|preview| is_unread_key(key, link, preview));
    if !unread_original
        && (check != OutputImageCheck::Original || sidecars || saved_dcs)
        && !matches_output_image(key, link, original, blob, proxy_bytes)
    {
        // The stored link hash identifies the source even when its pixels were converted another
        // way before they were stored, and in SVG imports, which key the stored pixels and the
        // path separately. Every link that draws the key has to record it.
        let recorded = link.hash.as_ref() == Some(hash) && key_hash.is_none_or(|all| all.as_ref() == Some(hash));
        let same_source = !sidecars && !saved_dcs && recorded;
        // Legacy previews lack the timestamps needed to reproduce the TIFF key. Print can use
        // readable plates at the original path, but SVG must warn when it cannot verify the href.
        let legacy_original = check == OutputImageCheck::Original
            && !svg
            && Path::new(&link.path).is_absolute()
            && sidecars
            && proxy_bytes.is_some_and(|p| p.starts_with(b"\x89PNG\r\n\x1a\n"))
            && !saved_dcs
            && link.hash.as_ref() == Some(hash);
        if !same_source && !legacy_original {
            return None;
        }
    }
    // The colors the document shows: those its link makes from the file's.
    let (made, color_note) = match &link.pixels {
        LinkedPixels::File => (None, None),
        pixels => {
            let (made, note) = fileio::linked_colors(RasterImage { blob: blob.clone(), ..img.clone() }, pixels).ok()?;
            (Some(made.blob), note)
        }
    };
    let blob = made.as_ref().unwrap_or(blob);
    // A file read as it is keeps its own type; one turned upright keeps its converted type.
    let mime = match fileio::format_for_name(link.name()) {
        Some(f) if blob.bytes.as_slice() == decoded.bytes.as_slice() => f.mime.to_string(),
        _ => blob.mime.clone(),
    };
    img.blob = ImageBlob { mime, bytes: blob.bytes.clone(), proxy: proxy.cloned(), file_font: Default::default() };
    img.key = key.to_string();
    let link = file.link_hashed(hash.clone(), decoded.bytes.len() as u64, link);
    Some(RecoveredImage { image: img, link, unread: unread_original, color_note })
}

/// A paste can retain the source key after rewriting the TIFF. New previews record the
/// rewritten TIFF's key. Older pastes can still verify against the original, unrenamed TIFF.
fn matches_output_image(key: &str, link: &LinkInfo, original: &ImageBlob, drawn: &ImageBlob, proxy: Option<&[u8]>) -> bool {
    let saved = proxy.and_then(fileio::preview_dcs_key);
    let matches = |original: &ImageBlob, drawn: &ImageBlob| {
        saved.map_or_else(
            || {
                matches_image_key(key, &linked_image_key(drawn.content_key(), link))
                    || (!std::ptr::eq(original, drawn) && matches_image_key(key, &original.content_key()))
            },
            |saved| saved == drawn.content_key(),
        )
    };
    matches(original, drawn)
        || proxy.and_then(fileio::preview_dcs_stamps).and_then(|stamps| restamp_plates(original, stamps)).is_some_and(|restamped| {
            rename_image_plates(&restamped, &link.plate_names).is_ok_and(|renamed| matches(&restamped, renamed.as_ref().unwrap_or(&restamped)))
        })
}

/// Only the comparison uses the preview's sidecar timestamps. Output keeps the candidate's plates.
fn restamp_plates(blob: &ImageBlob, stamps: Vec<u64>) -> Option<ImageBlob> {
    let mut files = blob.plate_files();
    if files.is_empty() || files.len() != stamps.len() {
        return None;
    }
    for (file, stamp) in files.iter_mut().zip(stamps) {
        file.modified = stamp;
    }
    let plates = blob.separated()?;
    ImageBlob::separated_tiff_clipped(&plates, fileio::ppi::resolution(&blob.bytes), &files, blob.separated_clip().as_ref())
}

/// A stored image key may have copy numbers from pasting or adopting art with an image collision.
pub(super) fn matches_image_key(stored: &str, content: &str) -> bool {
    let mut parts = stored.split(' ');
    parts.next() == Some(content) && parts.all(|part| part.parse::<u32>().is_ok_and(|number| number >= 2))
}

/// The key that `stored` is a numbered copy of ([`matches_image_key`]), or `stored` itself.
pub(super) fn without_copy_numbers(stored: &str) -> &str {
    match stored.split_once(' ') {
        Some((content, _)) if matches_image_key(stored, content) => content,
        _ => stored,
    }
}

/// SVG imports use `img-<pixel hash>-img<path hash>`, before any copy numbers.
fn svg_link_key(stored: &str) -> bool {
    let Some(key) = stored.split(' ').next() else { return false };
    let Some((pixels, path)) = key.strip_prefix("img-").and_then(|key| key.split_once("-img")) else { return false };
    [pixels, path].into_iter().all(|hash| hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())) && matches_image_key(stored, key)
}

/// Imported links that have never been read use a key derived from the preview bytes and stored path.
/// Callers may use this only for a file found at the original path.
pub(super) fn unread_preview_key(link: &LinkInfo, preview: &[u8]) -> Option<String> {
    (link.hash.is_none() && link.size.is_none()).then(|| format!("{}-{}", hash_bytes(preview), hash_bytes(link.path.as_bytes())))
}

/// Whether `key` is that of an image with `preview` whose `link` to the file at its path has never been
/// read. The path is relative in a drawing that was opened and not placed: the file is beside it.
fn is_unread_key(key: &str, link: &LinkInfo, preview: &[u8]) -> bool {
    unread_preview_key(link, preview).is_some_and(|preview_key| {
        let hash = hash_bytes(preview);
        if !Path::new(&link.path).is_absolute() {
            return matches_image_key(key, &preview_key)
                || dropped_path(key).is_some_and(|stored| matches_image_key(key, &format!("{hash}{DROPPED_PATH}{stored}")));
        }
        matches_image_key(key, &preview_key)
            || matches_image_key(key, &vectorcraft_eps::page_picture_key(&preview_key))
            // A path that a computer of another system did not know, and this one does.
            || matches_image_key(key, &dropped_path_key(&hash, &link.path))
            // The file beside the drawing, in place of one at a path that this system does not know.
            || dropped_path(key).is_some_and(|stored| {
                matches_image_key(key, &format!("{hash}{DROPPED_PATH}{stored}{ANCHORED}{}", hash_bytes(link.path.as_bytes())))
            })
            || (svg_link_key(key)
                && vectorcraft_doc::links::missing_placeholder().is_some_and(|placeholder| placeholder == preview)
                && matches_image_key(key, &format!("img-{}", &preview_key[3..])))
    })
}

/// Stands in a key of [`dropped_path_key`] before the hash of the path that
/// [`anchor_missing_relative`] gave the link.
const ANCHORED: &str = "-at-";

/// The key for `path`, to which [`anchor_missing_relative`] moves `link`, of an image with the key
/// `key` whose file has never been read. It keeps apart files of one name beside different drawings,
/// and still tells which stored path was dropped. `None`: the key does not come from the link's path.
fn anchored_key(key: &str, link: &LinkInfo, path: &str) -> Option<String> {
    let dropped = !unread_source(link, key)?.is_empty();
    let (made, copies) = key.split_at(key.find(' ').unwrap_or(key.len()));
    let at = hash_bytes(path.as_bytes());
    if dropped {
        let stored = made.split_once(ANCHORED).map_or(made, |(stored, _)| stored);
        return Some(format!("{stored}{ANCHORED}{at}{copies}"));
    }
    let preview = made.strip_suffix(&hash_bytes(link.path.as_bytes()))?.strip_suffix('-')?;
    Some(format!("{preview}-{at}{copies}"))
}

/// The key for `path`, to which the link of `p` moves, of a placed document that shows the preview
/// `blob` and whose file has never been read. `None`: the key does not come from the link's path.
fn anchored_document_key(p: &PlacedDocument, blob: &ImageBlob, path: &str) -> Option<String> {
    let key = |link: &LinkInfo| Some(key_for(&unread_preview_key(link, &blob.bytes)?, p.page(), p.bounding, p.page_box));
    let made = key(&p.link)?;
    let copies = p.key.strip_prefix(&made).filter(|_| matches_image_key(&p.key, &made))?;
    Some(format!("{}{copies}", key(&LinkInfo { path: path.to_owned(), ..p.link.clone() })?))
}

/// The hash of the stored path in a key of [`dropped_path_key`] or an [`anchored_key`] made from one,
/// before any copy numbers.
fn dropped_path(key: &str) -> Option<&str> {
    let made = key.split(' ').next()?;
    let (preview, path) = made.split_once(DROPPED_PATH)?;
    let (path, at) = path.split_once(ANCHORED).map_or((path, None), |(path, at)| (path, Some(at)));
    // As `hash_bytes` writes them.
    let hash = |part: &str| part.strip_prefix("img").is_some_and(|hex| hex.len() == 16 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
    (hash(preview) && hash(path) && at.is_none_or(hash) && matches_image_key(key, made)).then_some(path)
}

/// Which file at its path a link that has never been read means: the [`dropped_path`] of its `key`,
/// or an empty text for the file at the path itself. `None` once it has been read, when the link is to
/// whatever file is at the path.
fn unread_source<'a>(link: &LinkInfo, key: &'a str) -> Option<&'a str> {
    (link.hash.is_none() && link.size.is_none()).then(|| dropped_path(key).unwrap_or_default())
}

/// The linked files of the open document `st` that `links.findFiles` looks for, each with the
/// stored objects that show it: the files of objects `ids` whatever their status, else the files
/// that can't be found.
pub(crate) fn files_to_find(st: &crate::DocState, ids: Option<&[NodeId]>) -> Vec<(LinkInfo, Vec<NodeId>)> {
    groups_by_file(&st.doc, ids, LinkBase::of(st), |_| true)
        .into_iter()
        .filter(|g| !g.ids.is_empty() && (ids.is_some() || probe(g, LinkBase::of(st)).0 == Status::Missing))
        .map(|g| (g.link, g.ids))
        .collect()
}

// ---------- reading files into the document ----------

/// Keep `full` (a file's pixels) as image `key` of `d`, unless pixels are there already; a
/// preview there is kept, and a linked image gets the one `full` carries ([`readable`] makes it
/// when the file is read). A linked CMYK image's takes the place of the one there, whose inks can
/// have shown through another profile ([`ShownInks`]). A linked image's preview keeps the file's
/// clipping path ([`fileio::preview_with_clip`]), a preview kept from a document saved without it
/// included. Nothing is decoded here.
pub(crate) fn store_image(d: &mut Document, key: &str, full: ImageBlob, linked: bool) {
    let made = full.proxy.clone().filter(|_| linked);
    let old = d.images.get(key);
    let kept = old.and_then(|b| b.proxy.clone()).filter(|_| made.is_none() || !shows_inks(&full));
    let kept_preview = kept.is_some();
    let proxy = kept.or(made);
    let blob = match old {
        Some(b) if !b.is_proxy() => ImageBlob { proxy, ..b.clone() },
        _ => ImageBlob { proxy, ..full },
    };
    let blob = if linked { fileio::preview_with_metadata(blob, kept_preview) } else { blob };
    d.images.insert(key.to_string(), blob);
}

/// Keeps the pixels of `blob`, an image Color Settings' policies wrote again, in the renderers'
/// image store as [`readable_and_kept`] does. The store takes no CMYK image, so one is not decoded.
pub(crate) fn keep_pixels(blob: &ImageBlob) {
    if !blob.is_cmyk()
        && let Some((_, Some(pixels))) = blob.clone().checked_with_pixels(false)
    {
        vectorcraft_render::keep_decoded_image(blob, pixels);
    }
}

/// Whether the image of `blob` shows inks through a CMYK profile: a CMYK image other than a DCS
/// file's plates.
fn shows_inks(blob: &ImageBlob) -> bool {
    blob.is_cmyk() && !blob.is_separated()
}

/// How a document shows the inks of a CMYK image: with its color settings, through the CMYK profile
/// the image embeds or the document's.
pub(crate) struct ShownInks {
    through: Arc<Cms>,
    /// Through the profile the image embeds, when that one can be used.
    own: bool,
}

impl ShownInks {
    /// As a linked image that `policies` take into a document shows them.
    pub(crate) fn taken_in(policies: &fileio::ImagePolicies) -> Self {
        Self { through: policies.color_settings().clone(), own: policies.linked_own_profiles() }
    }

    /// As an image object of `d` shows them, `own` its choice
    /// ([`vectorcraft_doc::NodeExtras::embedded_profile`]).
    fn in_document(d: &Document, own: bool) -> Self {
        Self { through: super::colormgmt::doc_cms(d), own: own && d.color_mode != ColorMode::Cmyk }
    }

    /// `blob`, a linked image, with a preview in the colors its inks show in; making it also checks
    /// that the pixels can be read. Unchanged when it isn't a CMYK image, is no larger than a preview,
    /// its inks can't be read or there isn't enough memory for them; [`readable`] then checks it and
    /// makes its preview. The preview keeps the file's clipping path ([`fileio::preview_with_clip`]),
    /// and copies of the documents that link to the file store it ([`Self::stored_preview`]).
    pub(crate) fn preview(&self, blob: ImageBlob) -> ImageBlob {
        self.previewed(&blob).unwrap_or(blob)
    }

    /// [`Self::preview`], `None` when `blob` stays unchanged.
    fn previewed(&self, blob: &ImageBlob) -> Option<ImageBlob> {
        let shown = cms::with_active(Arc::clone(&self.through), || vectorcraft_render::with_ink_preview(blob, self.own));
        let previewed = fileio::preview_with_clip(shown.ok().flatten()?);
        #[cfg(test)]
        INK_PREVIEWS_MADE.set(INK_PREVIEWS_MADE.get() + 1);
        if let Some(preview) = &previewed.proxy {
            ink_previews().note((&blob.bytes, self.own), ColorsShown::of_inks(&self.through), preview);
        }
        Some(previewed)
    }

    /// The preview that a copy of a document stores for `blob`, a linked CMYK image the document shows
    /// this way: the one made of its file in these colors before, else one made now and kept for the
    /// next copies. `None` when it can't be made.
    fn stored_preview(&self, blob: &ImageBlob) -> Option<Arc<Vec<u8>>> {
        let made = ink_previews().reuse((&blob.bytes, self.own), &ColorsShown::of_inks(&self.through));
        made.or_else(|| {
            let preview = self.previewed(blob)?.proxy?;
            ink_previews().keep(&blob.bytes, &preview, InkPreviews::MOST_BYTES);
            Some(preview)
        })
    }
}

/// The previews made of the inks of linked CMYK images. A save takes the previews it stores from here,
/// and so does Data Recovery, which makes a copy of a document at every interval.
struct InkPreviews {
    /// Those of each file in memory, by the address of its bytes and by whether its inks show through
    /// the profile it embeds.
    files: BTreeMap<(usize, bool), FilePreviews>,
    /// How many `files` there are when the closed ones are next left out.
    most_files: usize,
    /// How many document copies have begun.
    copies: u64,
    /// The previews kept for document copies, keyed by the address of their bytes. Holding a preview
    /// keeps that address from being reused. Previews of earlier copies make room when space runs out.
    kept: BTreeMap<usize, KeptPreview>,
    /// The size of the `kept` ones together.
    kept_bytes: usize,
}

/// A preview kept in memory, with the file it was made of, which this does not keep.
struct KeptPreview {
    of: Weak<Vec<u8>>,
    preview: Arc<Vec<u8>>,
    /// The number of the last copy that stored this preview.
    copy: u64,
}

/// The previews made of one file, its inks shown one way. This keeps neither the file nor a preview in
/// memory.
struct FilePreviews {
    of: Weak<Vec<u8>>,
    /// Each with the color settings it was made in.
    made: Vec<(ColorsShown, Weak<Vec<u8>>)>,
}

impl InkPreviews {
    /// The most bytes of previews kept for copies of documents.
    const MOST_BYTES: usize = 64 << 20;
    /// The fewest files among which closed ones are looked for.
    const FEWEST_FILES: usize = 64;

    const fn new() -> Self {
        Self { files: BTreeMap::new(), most_files: Self::FEWEST_FILES, copies: 0, kept: BTreeMap::new(), kept_bytes: 0 }
    }

    /// Begins a copy of a document: the previews it does not store make room for those it does.
    fn begin_copy(&mut self) {
        self.copies += 1;
    }

    /// The key in `files` of a file's bytes, with whether its inks show through the profile it embeds.
    /// No other file can have the address while the entry is there.
    fn key((bytes, own): (&Arc<Vec<u8>>, bool)) -> (usize, bool) {
        (Arc::as_ptr(bytes) as usize, own)
    }

    /// The preview made of `file` in `colors`, while it is in memory.
    fn find(&self, file: (&Arc<Vec<u8>>, bool), colors: &ColorsShown) -> Option<Arc<Vec<u8>>> {
        let made = &self.files.get(&Self::key(file))?.made;
        made.iter().find(|(of, _)| of == colors).and_then(|(_, preview)| preview.upgrade())
    }

    /// Finds the preview for this copy and marks it as used if it is kept.
    fn reuse(&mut self, file: (&Arc<Vec<u8>>, bool), colors: &ColorsShown) -> Option<Arc<Vec<u8>>> {
        let preview = self.find(file, colors)?;
        if let Some(kept) = self.kept.get_mut(&(Arc::as_ptr(&preview) as usize)) {
            kept.copy = self.copies;
        }
        Some(preview)
    }

    /// Remembers that `preview` was made of `file` in `colors`.
    fn note(&mut self, file: (&Arc<Vec<u8>>, bool), colors: ColorsShown, preview: &Arc<Vec<u8>>) {
        if self.files.len() >= self.most_files {
            self.leave_out_closed();
        }
        let made = &mut self.files.entry(Self::key(file)).or_insert_with(|| FilePreviews { of: Arc::downgrade(file.0), made: vec![] }).made;
        made.retain(|(of, preview)| *of != colors && preview.strong_count() > 0);
        made.push((colors, Arc::downgrade(preview)));
    }

    /// Leaves out the files that are no longer in memory, with the previews kept of them.
    fn leave_out_closed(&mut self) {
        self.files.retain(|_, previews| previews.of.strong_count() > 0);
        self.most_files = (self.files.len() * 2).max(Self::FEWEST_FILES);
        self.kept.retain(|_, kept| kept.of.strong_count() > 0);
        self.kept_bytes = self.kept.values().map(|kept| kept.preview.len()).sum();
    }

    /// Keeps `preview`, made of the file `bytes` for a copy of a document, if it fits within `most`
    /// bytes. Previews of earlier copies make room first. If the document's previews exceed the
    /// limit, the next copy can reuse the same ones and remake only those that did not fit.
    fn keep(&mut self, bytes: &Arc<Vec<u8>>, preview: &Arc<Vec<u8>>, most: usize) {
        if self.kept_bytes.saturating_add(preview.len()) > most {
            self.kept.retain(|_, kept| kept.copy == self.copies);
            self.kept_bytes = self.kept.values().map(|kept| kept.preview.len()).sum();
        }
        if preview.len() > most.saturating_sub(self.kept_bytes) {
            return;
        }
        self.kept.insert(Arc::as_ptr(preview) as usize, KeptPreview { of: Arc::downgrade(bytes), preview: Arc::clone(preview), copy: self.copies });
        self.kept_bytes += preview.len();
    }
}

static INK_PREVIEWS: Mutex<InkPreviews> = Mutex::new(InkPreviews::new());

fn ink_previews() -> MutexGuard<'static, InkPreviews> {
    INK_PREVIEWS.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
thread_local! {
    /// How many previews this thread made of inks ([`ShownInks::previewed`]).
    static INK_PREVIEWS_MADE: Cell<usize> = const { Cell::new(0) };
}

/// `d` as a file that stores only the previews of its linked images holds it: its placed documents
/// with previews in its color settings ([`super::place::document::with_current_previews`]), and its
/// linked CMYK images with one in the colors they show in, for each way its objects show them
/// ([`with_image_previews_apart`]).
pub(crate) fn with_previews_apart(d: &Document) -> Cow<'_, Document> {
    let current = match super::place::document::with_current_previews(d) {
        Cow::Borrowed(d) => return with_image_previews_apart(d),
        Cow::Owned(current) => current,
    };
    let apart = match with_image_previews_apart(&current) {
        Cow::Borrowed(_) => None,
        Cow::Owned(apart) => Some(apart),
    };
    Cow::Owned(apart.unwrap_or(current))
}

/// `d` with the preview each of its linked CMYK images has in its colors
/// ([`ShownInks::stored_preview`]), and with an image for each way its objects show one
/// ([`store_both_ways`]). An image whose pixels `d` does not have stays as it is, and so does one that is
/// shown one way and whose preview can't be made.
fn with_image_previews_apart(d: &Document) -> Cow<'_, Document> {
    let previewed = |b: &ImageBlob| b.proxy.is_some() && !b.is_proxy() && shows_inks(b);
    let inked: BTreeMap<&str, &ImageBlob> = d.images.iter().filter(|(_, b)| previewed(b)).map(|(key, b)| (key.as_str(), b)).collect();
    if inked.is_empty() {
        return Cow::Borrowed(d);
    }
    ink_previews().begin_copy();
    let stored = with_brush_art(d);
    // By key: whether an object shows the image through the document's profile, and through its own.
    let mut shown: BTreeMap<&str, [bool; 2]> = BTreeMap::new();
    stored.visit_images(|n, im| {
        let own = n.extras().embedded_profile && d.color_mode != ColorMode::Cmyk;
        shown.entry(im.key.as_str()).or_default()[usize::from(own)] = true;
    });
    let linked = stored.linked_only_images();
    let inks = [false, true].map(|own| ShownInks::in_document(d, own));
    let mut out: Option<Document> = None;
    for (key, [plain, own]) in shown.into_iter().filter(|(key, _)| linked.contains(*key)) {
        let Some(&blob) = inked.get(key) else { continue };
        if plain && own {
            store_both_ways(&mut out, d, (key, blob), &inks);
        } else if let Some(preview) = inks[usize::from(own)].stored_preview(blob)
            && blob.proxy.as_ref() != Some(&preview)
        {
            let blob = ImageBlob { proxy: Some(preview), ..blob.clone() };
            out.get_or_insert_with(|| d.clone()).images.insert(key.to_owned(), blob);
        }
    }
    out.map_or(Cow::Borrowed(d), Cow::Owned)
}

/// Stores `blob`, CMYK image `key` of `d` that linked objects show both through the document's profile
/// and through the one its file embeds (`inks`, in that order), in `out`, the copy of `d`, with a
/// preview for each: the objects that show it through the embedded profile get a copy of the image, its
/// key with a copy number ([`matches_image_key`]). One whose previews are the same is stored once, and
/// one whose previews can't both be made, such as for lack of memory, is stored whole.
fn store_both_ways(out: &mut Option<Document>, d: &Document, (key, blob): (&str, &ImageBlob), inks: &[ShownInks; 2]) {
    let [plain, own] = inks.each_ref().map(|inks| ImageBlob { proxy: inks.stored_preview(blob), ..blob.clone() });
    if plain.proxy == own.proxy && plain.proxy.is_some() {
        if plain.proxy != blob.proxy {
            out.get_or_insert_with(|| d.clone()).images.insert(key.to_owned(), plain);
        }
        return;
    }
    let out = out.get_or_insert_with(|| d.clone());
    if plain.proxy.is_none() || own.proxy.is_none() {
        out.images.insert(key.to_owned(), ImageBlob { proxy: None, ..blob.clone() });
        return;
    }
    let Some(copy) = (2..).map(|n: u32| format!("{key} {n}")).find(|copy| !out.images.contains_key(copy)) else { return };
    out.images.insert(key.to_owned(), plain);
    out.images.insert(copy.clone(), own);
    editing_brush_art(out, |d| {
        d.edit_nodes_where(
            |n| matches!(&n.kind, NodeKind::Image(im) if im.key == key) && n.extras().embedded_profile,
            |n| {
                if let NodeKind::Image(im) = &mut n.kind {
                    im.key.clone_from(&copy);
                }
            },
        );
    });
}

/// The linked image file `bytes` (read from `path`, when there is one): a DCS file's plates, else its
/// image ([`super::place::dcs::raster`]), its colors made as `pixels` says ([`fileio::linked_colors`]);
/// an error when its pixels can't be read ([`readable`]). With `inks`, it has its preview, a CMYK
/// image's in the colors they show ([`ShownInks::preview`]); an image read to be embedded needs none.
/// A PNG or TIFF that Unembed wrote from a PSD or PSB file's image is read with the clipping path it
/// keeps ([`fileio::raster_image`]). An image that keeps its file's bytes holds `bytes` itself.
fn linked_image(bytes: &Arc<Vec<u8>>, path: Option<&str>, pixels: &LinkedPixels, inks: Option<&ShownInks>) -> Result<RasterImage> {
    colored_image(bytes, super::place::dcs::raster(bytes, path)?, pixels, inks)
}

/// The image file `bytes` (read from `path`), linked in a document that takes it in by `policies`, as
/// [`linked_image`] gives it, with what its link says of its colors and the note about the CMYK profile
/// it embeds ([`fileio::ImagePolicies::choose_linked_profile`]).
fn newly_linked_image(bytes: &Arc<Vec<u8>>, path: &str, policies: &fileio::ImagePolicies) -> Result<(RasterImage, LinkedPixels, Option<String>)> {
    let mut img = super::place::dcs::raster(bytes, Some(path))?;
    let pixels = policies.link_pixels(&img);
    let note = policies.choose_linked_profile(&mut img);
    let img = colored_image(bytes, img, &pixels, Some(&ShownInks::taken_in(policies)))?;
    Ok((img, pixels, note))
}

/// `img`, read from the file `bytes`, as [`linked_image`] gives it.
fn colored_image(bytes: &[u8], img: RasterImage, pixels: &LinkedPixels, inks: Option<&ShownInks>) -> Result<RasterImage> {
    let own_key = img.key.clone();
    let (mut img, note) = fileio::linked_colors(img, pixels)?;
    let note = note.filter(|note| fileio::keep_policy_note(note, img.note.as_slice()));
    if let Some(note) = &note {
        img.note = joined_image_notes(img.note.as_deref(), Some(note));
    }
    if let Some(inks) = inks {
        img.blob = inks.preview(img.blob);
    }
    // Pixels that were made again are known to be readable. A JPEG can get another profile without that.
    let made_again = img.key != own_key && img.blob.mime != "image/jpeg";
    let unread = img.blob.proxy.is_none() && !made_again && kept_unread(bytes);
    img.blob = readable(img.blob, unread, inks.is_some())?;
    img.gray = vectorcraft_import::freehand::is_gray(bytes);
    Ok(img)
}

fn joined_image_notes(first: Option<&str>, second: Option<&str>) -> Option<String> {
    match (first, second) {
        (Some(first), Some(second)) if first != second => Some(format!("{first}. {second}")),
        _ => first.or(second).map(str::to_owned),
    }
}

fn apply_plate_names(blob: ImageBlob, link: &LinkInfo) -> Result<ImageBlob> {
    Ok(rename_image_plates(&blob, &link.plate_names).map_err(|reason| EngineError::Other(format!("{}: {reason}", link.path)))?.unwrap_or(blob))
}

fn linked_image_key(content: String, link: &LinkInfo) -> String {
    if link.plate_names.is_empty() { content } else { format!("{content}-{}", hash_bytes(format!("{:?}", link.plate_names).as_bytes())) }
}

fn rename_link_image((mut link, mut img): FileRead) -> Result<FileRead> {
    if !link.plate_names.is_empty() {
        let spots = img.blob.spot_plates();
        link.absent_plates = link.plate_names.keys().filter(|from| !spots.iter().any(|(name, _)| name == *from)).cloned().collect();
        img.blob = apply_plate_names(img.blob, &link)?;
        img.key = linked_image_key(img.blob.content_key(), &link);
    }
    Ok((link, img))
}

/// The file read for a link: the link to it and its image.
type FileRead = (LinkInfo, RasterImage);

/// The images read in one operation, by the path of the file, the profile its inks show through in the
/// preview ([`ShownInks::own`], `None` without a preview made so) and how its colors are made, each with
/// the content hash of its file: groups whose image keys differ but whose file is the same share one
/// decoded image (and its encoded bytes) instead of each keeping a copy.
type ImageReads = BTreeMap<(String, Option<bool>, LinkedPixels), (String, RasterImage)>;

/// The file at `f` read for a link like `base` (its image decoded, or the one `reads` holds for
/// the same file content), its preview made as `inks` shows it ([`linked_image`]).
fn read_image(f: &mut Found, base: &LinkInfo, inks: Option<&ShownInks>, reads: &mut ImageReads) -> Result<FileRead> {
    let bytes = f.read()?;
    let hash = f.bytes_hash(&bytes);
    let read_as = (f.path.clone(), inks.map(|inks| inks.own), base.pixels.clone());
    let img = match reads.get(&read_as) {
        Some((h, img)) if *h == hash => img.clone(),
        _ => {
            let img = linked_image(&bytes, Some(&f.path), &base.pixels, inks)?;
            reads.insert(read_as, (hash.clone(), img.clone()));
            img
        }
    };
    Ok((f.link_hashed(hash, bytes.len() as u64, base), img))
}

/// A linked file read for the objects that show it.
enum Read {
    Image(FileRead),
    /// A VectorCraft document or a PDF or `.ai` file read for placed documents: the link to it and
    /// what they show.
    Document(LinkInfo, super::place::document::Source),
}

impl Read {
    fn with_plate_names(self) -> Result<Self> {
        match self {
            Self::Image(img) => rename_link_image(img).map(Self::Image),
            read => Ok(read),
        }
    }

    /// The file's content, with its preview.
    fn blob(&self) -> &ImageBlob {
        match self {
            Self::Image((_, img)) => &img.blob,
            Self::Document(_, src) => &src.blob,
        }
    }
}

/// Whether the file at `f` is an EPS file, whose art in its bounding box linked images can show only as
/// placed documents. A DCS file is read as an image, and a PostScript `.ai` or `.ait` file has an
/// artboard, which is not the box its link shows.
fn is_eps_document(f: &mut Found) -> bool {
    let eps = match &f.bytes {
        Some(bytes) => is_eps_postscript(&f.path, bytes),
        None => fileio::read_file_head(&f.path, fileio::importer::SNIFF_BYTES).is_ok_and(|head| is_eps_postscript(&f.path, &head)),
    };
    eps && !is_dcs_file(f)
}

/// Whether the file at `path`, which starts with `head`, is PostScript other than an `.ai` or `.ait`
/// file: an EPS file, or a DCS file.
fn is_eps_postscript(path: &str, head: &[u8]) -> bool {
    vectorcraft_pdf::is_postscript(head) && fileio::detect(path, head).is_none_or(|format| !matches!(format.id, "ai" | "ait"))
}

/// Images with a color mask or a Perspective Distort or Free Distort transformation stay images.
fn stays_image(n: &Node) -> bool {
    n.is_distorted_image() || Document::color_mask_of(n).is_some()
}

/// The groups that the file at `f` is read for in place of `g`: for an EPS file with mixed images,
/// read first for the images that can show it, then for those that stay images.
fn groups_to_read(f: &mut Found, g: Group) -> Vec<Group> {
    if g.images_only.is_empty() || g.images_only.len() == g.ids.len() || !is_eps_document(f) {
        return vec![g];
    }
    split_images(g)
}

/// The images of `g` that can show an EPS file as a placed document, and those that stay images.
fn split_images(g: Group) -> Vec<Group> {
    let images_only: BTreeSet<NodeId> = g.images_only.iter().copied().collect();
    let others = g.ids.iter().copied().filter(|id| !images_only.contains(id)).collect();
    vec![Group { ids: others, images_only: vec![], ..g.clone() }, Group { ids: g.images_only.clone(), copies: vec![], ..g }]
}

/// The file at `f` read for group `g` of `d`: its image, or the artboard or page `g` shows. Linked
/// images that can become placed documents show an EPS file as a placed document ([`groups_to_read`]).
/// Placed documents whose file is now a DCS file or another image file show its image.
fn read_for(d: &Document, f: &mut Found, g: &Group, cmd: &str, reads: &mut ImageReads) -> Result<Read> {
    if let Some(page) = read_page(f, g, cmd)? {
        return Ok(page);
    }
    read_image(f, &g.link, Some(&ShownInks::in_document(d, g.own_profile)), reads).map(Read::Image)
}

/// The artboard or page of the file at `f` that the placed documents of `g` show, or the art of an EPS
/// file that its images show from now on. `None` when the objects of `g` show the file as an image.
fn read_page(f: &mut Found, g: &Group, cmd: &str) -> Result<Option<Read>> {
    let shown = g.document.or_else(|| (g.images_only.is_empty() && is_eps_document(f)).then_some((false, PageBox::Crop)));
    let Some((bounding, page_box)) = shown else { return Ok(None) };
    if !f.has_room() {
        return Err(bad(cmd, format!("`{}`: {}", fileio::file_name(&f.path), super::place::document::no_room())));
    }
    if g.document.is_some() && is_dcs_file(f) {
        return Ok(None);
    }
    let bytes = f.read()?;
    if !super::place::document::is_document(&f.path, &bytes) {
        f.bytes = Some(bytes);
        return Ok(None);
    }
    let page = g.link.page.unwrap_or(1);
    let hash = f.bytes_hash(&bytes);
    let src = super::place::document::source_hashed(&f.path, &bytes, &hash, Some(&f.path), (page, bounding, page_box), cmd)?;
    let mut link = f.link_hashed(hash, bytes.len() as u64, &g.link);
    if g.document.is_none() {
        link.page = Some(page);
    }
    Ok(Some(Read::Document(link, src)))
}

/// Objects `ids` show what was read (see [`install_with`], [`install_document`]), and with `also`, the
/// objects outside the layer tree that show group `also`'s content (of placed documents, only those
/// with one of its `matched` links when it has them). The result names any color loss.
fn install_read(
    d: &mut Document,
    ids: &[NodeId],
    read: Read,
    force: Option<Preserve>,
    also: Option<&Group>,
) -> Result<Option<(String, &'static str)>> {
    let shown = also.map(Group::showing);
    let matched = also.and_then(|g| g.matched.as_deref());
    match read {
        Read::Image((mut link, img)) => {
            let convert = also.map_or_else(
                || ids.iter().any(|id| matches!(stored(d, *id).map(|n| &n.kind), Some(NodeKind::PlacedDocument(_)))),
                |g| g.document.is_some(),
            );
            let point_sizes = if convert {
                link.page = None;
                show_as_images(d, ids, shown.as_ref(), matched)
            } else {
                BTreeMap::new()
            };
            let loss = install_with(d, ids, (Some(&link), img), force, shown.as_ref(), &point_sizes, false)?;
            Ok(loss.map(|note| (link.path, note)))
        }
        Read::Document(link, src) => install_document(d, ids, &link, &src, force, shown.as_ref(), matched).map(|()| None),
    }
}

/// Is `n` a linked image (or, with `document`, a placed document) that shows `what`?
fn shows(n: &Node, what: &Showing, document: bool) -> bool {
    linked(n).is_some_and(|(link, key, shown)| {
        shown.is_some() == document
            && !what.left_out.contains(&n.id.0)
            && key == what.key
            && link.path == what.path
            && link.pixels == what.pixels
            && what.relatives.as_ref().is_none_or(|relatives| relatives.contains(&link.relative))
    })
}

/// The objects of `d` outside the layer tree that an update of `groups` reads again too, though it does not
/// name them: those that show the content of one ([`Group::showing`]).
fn shown_elsewhere<'a>(d: &Document, groups: impl Iterator<Item = &'a Group>) -> Vec<u64> {
    let mut by_content: BTreeMap<(&str, &str), Vec<(Showing, &Group)>> = BTreeMap::new();
    for g in groups {
        by_content.entry((&g.link.path, &g.key)).or_default().push((g.showing(), g));
    }
    let mut out = vec![];
    if by_content.is_empty() {
        return out;
    }
    with_brush_art(d).visit_stored(|n, place| {
        let Some((link, key, _)) = linked(n).filter(|_| !place.in_layers() && n.id.0 != 0) else { return };
        let leads = |g: &Group| g.document.is_none() || g.matched.as_ref().is_none_or(|links| links.contains(&stored_link(link)));
        let mut alike = by_content.get(&(link.path.as_str(), key)).into_iter().flatten();
        if alike.any(|(what, g)| shows(n, what, g.document.is_some()) && leads(g)) {
            out.push(n.id.0);
        }
    });
    out
}

/// Does `n`, an object outside the layer tree, take the image installed for `nested`, the ids there
/// ([`nested_ids`]), and for the objects that show `also`?
fn picks_nested_image(n: &Node, nested: &std::collections::HashSet<NodeId>, also: Option<&Showing>) -> bool {
    matches!(n.kind, NodeKind::Image(_)) && (nested.contains(&n.id) || also.is_some_and(|also| shows(n, also, false)))
}

/// The clipping path of `clip`: its room as a rectangle in its frame.
fn clip_shape((frame, room): Clip) -> PathData {
    shapes::rectangle(Rect::new(0.0, 0.0, room.0, room.1)).transformed(frame)
}

/// The clipping path an image's file draws it through, with the fill rule its clip group takes:
/// a DCS file's (nonzero) or a PSD or PSB file's (even-odd).
type FileClip = (PathData, FillRule);

/// The clipping path the file of image content `blob` draws it through, in its pixel space, as it
/// was kept when the file was read: a DCS file's ([`ImageBlob::separated_clip`]) or a PSD or PSB
/// file's ([`fileio::image_clip`]). While `blob` is a saved preview, the path is the one it keeps
/// ([`fileio::preview_with_clip`]).
fn file_clip(blob: &ImageBlob) -> Option<FileClip> {
    if let Some(path) = fileio::image_clip(blob) {
        return Some((path, FillRule::EvenOdd));
    }
    if let Some(path) = blob.separated_clip().or_else(|| fileio::preview_dcs_clip(blob)) {
        return Some((path, FillRule::NonZero));
    }
    None
}

/// What happens to the clip of an object a link update remakes.
enum ClipTo {
    /// It stays as it is.
    Keep,
    /// It is clipped to this path (Placement Options' clip): the clipping path of the clip group
    /// holding just it changes, else it goes into a new clip group.
    Path(PathData),
    /// It is clipped to this path, the clipping path its file draws it through, under its fill
    /// rule: as [`ClipTo::Path`], except that a plain group holding just it (as [`ClipTo::Off`]
    /// leaves one) becomes a clip group again.
    File(FileClip),
    /// It goes into a new clip group of this path, inside the clip group that holds it.
    Nest(FileClip),
    /// Placement Options clip it to `placement` while its file draws it through `file`: it is
    /// clipped to `file` as [`ClipTo::File`] clips it, and the clip group holding it is clipped to
    /// `placement` as [`ClipTo::Path`] clips an object. With no `file` (the new file lacks the
    /// clipping path of the clip group holding it), that group stays as [`ClipTo::Off`] leaves it,
    /// clipped to `placement`.
    Both { file: Option<FileClip>, placement: PathData },
    /// Placement Options clip it to `placement` while its file draws it through `file`, and the
    /// clip group holding just it is not its old file's: that clip group's clipping path becomes
    /// `placement`, and it goes into a new clip group of `file` inside it.
    BothInside { file: FileClip, placement: PathData },
    /// The clipping path of the clip group holding just it goes (its old file's clipping path,
    /// which its new file lacks): the group stays as a plain group of it, with its id, name,
    /// visibility and transparency.
    Off,
}

/// The clipping path, with its fill rule, of the clip group holding just object `id` of `d`, when
/// one holds it.
fn clip_path_of(d: &Document, id: NodeId) -> Option<(&PathData, FillRule)> {
    let g = d.node(d.parent_of(id)?)?;
    match &g.kind {
        NodeKind::Group { children, clip: true } => match lone_clip(children) {
            Some((_, c, o)) if o.id == id => match &c.kind {
                NodeKind::Path { path, rule, clipping: true, .. } => Some((path, *rule)),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

/// The clipping path of a clip group of `children` that holds just it and one object, with its
/// index and that object, when it is a path marked as one ([`vectorcraft_doc::clipping_path_in`]):
/// a clip group as [`clipping_path`] and [`new_clip_group`] make them.
pub(super) fn lone_clip(children: &[Arc<Node>]) -> Option<(usize, &Arc<Node>, &Arc<Node>)> {
    let [a, b] = children else { return None };
    let k = vectorcraft_doc::clipping_path_in(children)?;
    let (clip, object) = if k == 0 { (a, b) } else { (b, a) };
    matches!(clip.kind, NodeKind::Path { clipping: true, .. }).then_some((k, clip, object))
}

/// Do `a` and `b` have the same subpaths, each closed or open alike, and the same anchors, each
/// within a thousandth of a point?
fn same_path(a: &PathData, b: &PathData) -> bool {
    let near = |p: craft_geom::Point, q: craft_geom::Point| p.distance(q) < 1e-3;
    a.anchor_count() == b.anchor_count()
        && a.subpaths.len() == b.subpaths.len()
        && a.subpaths.iter().zip(&b.subpaths).all(|(x, y)| x.closed == y.closed)
        && a.anchors()
            .zip(b.anchors())
            .all(|((si, ai, x), (sj, aj, y))| si == sj && ai == aj && near(x.p, y.p) && near(x.h_in, y.h_in) && near(x.h_out, y.h_out))
}

/// The clip an image placed with `old_xf` takes when it shows `img`, read from a file, placed with
/// `new_xf`: Placement Options' clip `clip` when they clip it, and the clipping path the file
/// (DCS, PSD or PSB) draws `img` through, the file's clip group inside the placement's. When
/// neither clips it, a clip group holding just it whose clipping path `held` is its old file's
/// (`old_clip`, in the old pixels, under the fill rule its clip groups get) goes.
fn clip_to(
    old_xf: Affine,
    old_clip: Option<&FileClip>,
    clip: Option<Clip>,
    img: &RasterImage,
    new_xf: Affine,
    held: Option<(&PathData, FillRule)>,
) -> ClipTo {
    let old = old_clip.filter(|_| held.is_some()).map(|(path, rule)| (path.transformed(old_xf), *rule));
    let file = img.clip.as_ref().map(|(path, rule)| (path.transformed(new_xf), *rule));
    placed_clip_to(old.as_ref(), clip, file, held)
}

/// [`clip_to`] with the clipping paths of the old file (`old`) and of the new file (`file`) already
/// on the page.
fn placed_clip_to(old: Option<&FileClip>, clip: Option<Clip>, file: Option<FileClip>, held: Option<(&PathData, FillRule)>) -> ClipTo {
    // Whether the clip group holding just the image is the old file's: a clipping path whose fill
    // rule was changed in the document is not.
    let file_held = match (old, held) {
        (Some((old, old_rule)), Some((held, rule))) => rule == *old_rule && same_path(old, held),
        _ => false,
    };
    if let Some(clip) = clip {
        let placement = clip_shape(clip);
        return match file {
            Some(file) if held.is_some() && !file_held => ClipTo::BothInside { file, placement },
            file if file.is_some() || file_held => ClipTo::Both { file, placement },
            _ => ClipTo::Path(placement),
        };
    }
    match file {
        // A clipping mask made in the document stays, with the file's clip group inside it.
        Some(path) if held.is_some() && !file_held => ClipTo::Nest(path),
        Some(path) => ClipTo::File(path),
        None if file_held => ClipTo::Off,
        None => ClipTo::Keep,
    }
}

/// The object an object becomes, and what happens to its clip, given the clipping path of the clip
/// group holding just it ([`ClipTo`]).
type Remake<'a> = dyn FnMut(&Node, Option<(&PathData, FillRule)>) -> (Node, ClipTo) + 'a;

/// Remakes the linked objects outside the layer tree (in symbols, graph designs, patterns and
/// opacity masks, where [`Document::node`] does not find them) that `pick` holds for.
struct Nested<'a> {
    pick: &'a dyn Fn(&Node) -> bool,
    make: &'a mut Remake<'a>,
    /// The next node id for a clip group (taken from the document after the walk).
    next: u64,
}

impl Nested<'_> {
    /// Every root of `d`: the layers (whose own objects are left alone), then the art of symbols,
    /// graph designs and patterns, then [`Document::mounted_art`].
    fn run(self, d: &mut Document) {
        self.run_on(d, false);
    }

    fn run_in_layers(self, d: &mut Document) {
        self.run_on(d, true);
    }

    fn run_on(mut self, d: &mut Document, layers_too: bool) {
        let first = d.peek_next_id();
        self.next = first;
        for l in d.layers.iter_mut() {
            let _ = self.update(l, layers_too);
        }
        for root in d.symbols.iter_mut().map(|s| &mut s.art).chain(d.graph_designs.iter_mut().map(|g| &mut g.art)) {
            self.root(root);
        }
        for root in d.patterns.iter_mut().flat_map(|p| &mut p.art).chain(d.mounted_art.iter_mut().map(|(n, _)| n)) {
            self.root(root);
        }
        for _ in first..self.next {
            d.alloc_id();
        }
    }

    /// The art at a root outside the layer tree (a symbol's, graph design's or pattern's art, or
    /// mask art).
    fn root(&mut self, n: &mut Arc<Node>) {
        if !(self.pick)(n) {
            if let Some(placement) = self.update(n, true) {
                *n = self.wrap_root(Arc::clone(n), |this, root| Arc::new(this.clip_group(root, (placement, FillRule::NonZero))));
            }
            return;
        }
        let (new, clip) = (self.make)(n, None);
        let mut new = Arc::new(new);
        let _ = self.update(&mut new, true);
        *n = match clip {
            ClipTo::Path(path) => self.wrap_root(new, |this, root| Arc::new(this.clip_group(root, (path, FillRule::NonZero)))),
            ClipTo::File(file) | ClipTo::Nest(file) => self.wrap_root(new, |this, root| Arc::new(this.clip_group(root, file))),
            ClipTo::Both { file, placement } => self.wrap_root(new, |this, root| this.clip_both(root, file, placement)),
            ClipTo::BothInside { file, placement } => self.wrap_root(new, |this, root| this.clip_both(root, Some(file), placement)),
            ClipTo::Keep | ClipTo::Off => new,
        };
    }

    /// The outermost group takes the root's visibility. A forced draw of that group can still
    /// reach the original artwork through its new clip.
    fn wrap_root(&mut self, mut root: Arc<Node>, wrap: impl FnOnce(&mut Self, Arc<Node>) -> Arc<Node>) -> Arc<Node> {
        let visible = root.visible;
        Arc::make_mut(&mut root).visible = true;
        let mut group = wrap(self, root);
        Arc::make_mut(&mut group).visible = visible;
        group
    }

    /// `n` (outside the layer tree when `nested`) with the picked objects under it remade; it stays
    /// the same node when none is there, and only the nodes on the way to one are copied. The
    /// result is Placement Options' clip that `n` itself, now the clip group of a file's clipping
    /// path holding a picked object (or the plain group [`ClipTo::Off`] leaves), takes:
    /// the clipping path of the clip group holding just `n` becomes it, else `n` goes into a new
    /// clip group of it.
    #[must_use]
    fn update(&mut self, n: &mut Arc<Node>, nested: bool) -> Option<PathData> {
        let mask = n.extras().mask.as_ref().and_then(|m| {
            let mut art = Arc::clone(&m.art);
            self.root(&mut art);
            (!Arc::ptr_eq(&art, &m.art)).then_some(art)
        });
        let mut slots: Vec<(usize, Arc<Node>)> = vec![];
        // Apply geometry after the clipping path's recursive edits, including its opacity mask.
        let mut clip_geometry = None;
        // The object a clip group that loses its clipping path holds alone.
        let mut declipped = None;
        // The clipping path and object of a plain group holding just the object, which becomes a
        // clip group again.
        let mut reclipped = None;
        // Placement Options' clip for `n` itself.
        let mut around = None;
        if let Some(children) = n.children() {
            // A clip group holding just the object: its clipping path changes.
            let clip_path = match &n.kind {
                NodeKind::Group { clip: true, .. } => lone_clip(children).map(|(k, c, _)| (k, c)),
                _ => None,
            };
            let plain = matches!((&n.kind, &children[..]), (NodeKind::Group { clip: false, .. }, [_]));
            for (i, c) in children.iter().enumerate() {
                if !(nested && (self.pick)(c)) {
                    let mut new = Arc::clone(c);
                    match (self.update(&mut new, nested), clip_path) {
                        (None, _) if Arc::ptr_eq(&new, c) => {}
                        (None, _) => slots.push((i, new)),
                        (Some(placement), Some((k, _))) if i != k => {
                            clip_geometry = Some((k, placement, None));
                            slots.push((i, new));
                        }
                        (Some(placement), _) => slots.push((i, Arc::new(self.clip_group(new, (placement, FillRule::NonZero))))),
                    }
                    continue;
                }
                let held = clip_path.filter(|&(k, _)| i != k).and_then(|(_, p)| match &p.kind {
                    NodeKind::Path { path, rule, .. } => Some((path, *rule)),
                    _ => None,
                });
                let (new, clip) = (self.make)(c, held);
                let mut new = Arc::new(new);
                let _ = self.update(&mut new, true);
                match (clip, clip_path) {
                    (ClipTo::Keep, _) => slots.push((i, new)),
                    (ClipTo::Path(clip), Some((k, _))) if i != k => {
                        clip_geometry = Some((k, clip, None));
                        slots.push((i, new));
                    }
                    (ClipTo::File((clip, rule)), Some((k, _))) if i != k => {
                        clip_geometry = Some((k, clip, Some(rule)));
                        slots.push((i, new));
                    }
                    (ClipTo::File(clip), None) if plain => reclipped = Some((clip, new)),
                    (ClipTo::Path(clip), _) => {
                        let group = self.clip_group(new, (clip, FillRule::NonZero));
                        slots.push((i, Arc::new(group)));
                    }
                    (ClipTo::File(clip) | ClipTo::Nest(clip), _) => {
                        let group = self.clip_group(new, clip);
                        slots.push((i, Arc::new(group)));
                    }
                    (ClipTo::Off, Some((k, _))) if i != k => declipped = Some(new),
                    (ClipTo::Off, _) => slots.push((i, new)),
                    // The file's clip group stays `n`, and the placement's clip goes around it.
                    (ClipTo::Both { file: Some((file, rule)), placement }, Some((k, _))) if i != k => {
                        clip_geometry = Some((k, file, Some(rule)));
                        slots.push((i, new));
                        around = Some(placement);
                    }
                    (ClipTo::Both { file: Some(file), placement }, None) if plain => {
                        reclipped = Some((file, new));
                        around = Some(placement);
                    }
                    (ClipTo::Both { file: None, placement }, Some((k, _))) if i != k => {
                        declipped = Some(new);
                        around = Some(placement);
                    }
                    (ClipTo::BothInside { file, placement }, Some((k, _))) if i != k => {
                        let group = self.clip_group(new, file);
                        clip_geometry = Some((k, placement, None));
                        slots.push((i, Arc::new(group)));
                    }
                    (ClipTo::Both { file, placement }, _) => slots.push((i, self.clip_both(new, file, placement))),
                    (ClipTo::BothInside { file, placement }, _) => slots.push((i, self.clip_both(new, Some(file), placement))),
                }
            }
        }
        if mask.is_none() && slots.is_empty() && declipped.is_none() && reclipped.is_none() {
            return None;
        }
        let reclipped = reclipped.map(|(clip, object)| (Arc::new(self.clipping_path(clip)), object));
        let n = Arc::make_mut(n);
        if let (Some(art), Some(m)) = (mask, n.extras_if_any().and_then(|e| e.mask.as_mut())) {
            m.art = art;
        }
        // A plain group of just the object that becomes a clip group again.
        if let Some((path, object)) = reclipped {
            if let NodeKind::Group { children, clip } = &mut n.kind {
                (*children, *clip) = (vec![object, path], true);
            }
            return around;
        }
        // A clip group that stays as a plain group of just the object.
        if let Some(object) = declipped {
            if let NodeKind::Group { children, clip } = &mut n.kind {
                (*children, *clip) = (vec![object], false);
            }
            return around;
        }
        if let Some(children) = n.children_mut() {
            for (i, c) in slots {
                if let Some(slot) = children.get_mut(i) {
                    *slot = c;
                }
            }
            if let Some((k, geometry, rule)) = clip_geometry
                && let Some(path) = children.get_mut(k)
            {
                *path = with_clip(path, geometry, rule);
            }
        }
        around
    }

    /// A clip group of `placement` holding `object`, inside a clip group of `file` when there is a
    /// `file` ([`ClipTo::Both`] for an object no clip group holds yet).
    fn clip_both(&mut self, object: Arc<Node>, file: Option<FileClip>, placement: PathData) -> Arc<Node> {
        let object = match file {
            Some(file) => Arc::new(self.clip_group(object, file)),
            None => object,
        };
        Arc::new(self.clip_group(object, (placement, FillRule::NonZero)))
    }

    /// A clip group of `object` clipped to `clip` under its fill rule, as [`new_clip_group`] makes
    /// one in the layers. When the object is a clipping path, the group becomes it.
    fn clip_group(&mut self, mut object: Arc<Node>, clip: FileClip) -> Node {
        let path = self.clipping_path(clip);
        let group_id = NodeId(self.next);
        self.next += 1;
        let clips = object.is_clipping_path();
        if clips {
            Arc::make_mut(&mut object).set_clipping_path(false);
        }
        let mut group = Node::new(group_id, NodeKind::Group { children: vec![object, Arc::new(path)], clip: true });
        group.set_clipping_path(clips);
        group
    }

    /// A clipping path of `clip` under its fill rule, with the next node id.
    fn clipping_path(&mut self, (clip, rule): FileClip) -> Node {
        let id = NodeId(self.next);
        self.next += 1;
        clipping_path(id, clip, rule)
    }
}

/// Placed documents `ids` (in the layers or outside them) show `src`, read from the file `link`
/// points at, each placed as its Placement Options say (`force`: as that Preserve choice says,
/// whatever they say); with `also`, so do the placed documents outside the layer tree that show it,
/// of them only those whose link is in `matched` when it is given. Linked images among them become
/// placed documents first ([`show_as_documents`]).
fn install_document(
    d: &mut Document,
    ids: &[NodeId],
    link: &LinkInfo,
    src: &super::place::document::Source,
    force: Option<Preserve>,
    also: Option<&Showing>,
    matched: Option<&StoredLinks>,
) -> Result<()> {
    show_as_documents(d, ids, also, src.page_box)?;
    let mut clips = vec![];
    let (w, h) = (src.frame.width(), src.frame.height());
    let placed = |p: &PlacedDocument| {
        let o = PlacementOptions { preserve: force.unwrap_or(p.placement.preserve), ..p.placement };
        placed_xf(p.xf, (p.width, p.height), (1.0, 1.0), (w, h), (1.0, 1.0), o)
    };
    let nested = nested_ids(d, ids);
    let pick = |n: &Node| {
        let NodeKind::PlacedDocument(p) = &n.kind else { return false };
        let leads = || matched.is_none_or(|links| links.contains(&stored_link(&p.link)));
        nested.contains(&n.id) || also.is_some_and(|also| shows(n, also, true) && leads())
    };
    let given: std::collections::HashSet<NodeId> = ids.iter().copied().collect();
    let (key, shown) = super::place::document::own_key(d, src, link, |n| given.contains(&n.id) || pick(n));
    if also.is_some() || !nested.is_empty() {
        let mut make = |n: &Node, _: Option<(&PathData, FillRule)>| {
            let mut n = n.clone();
            let mut clip = ClipTo::Keep;
            if let NodeKind::PlacedDocument(p) = &mut n.kind {
                let (xf, c) = placed(p);
                (p.key, p.width, p.height, p.xf, p.link) = (key.clone(), w, h, xf, link.clone());
                clip = c.map_or(ClipTo::Keep, |c| ClipTo::Path(clip_shape(c)));
            }
            (n, clip)
        };
        Nested { pick: &pick, make: &mut make, next: 0 }.run(d);
    }
    for id in ids {
        let Some(NodeKind::PlacedDocument(p)) = d.node(*id).map(|n| &n.kind) else { continue };
        let (xf, clip) = placed(p);
        if let Some(n) = d.node_mut(*id)
            && let NodeKind::PlacedDocument(p) = &mut n.kind
        {
            let p: &mut PlacedDocument = p;
            (p.key, p.width, p.height, p.xf, p.link) = (key.clone(), w, h, xf, link.clone());
        }
        clips.extend(clip.map(|c| (*id, c)));
    }
    super::place::document::store(d, src, (&key, shown));
    if key != src.key {
        let mut own = None;
        with_brush_art(d).visit_placed(|_, p| {
            if own.is_none() && p.key == key {
                own = Some(p.clone());
            }
        });
        if let Some(own) = own {
            super::place::document::read_own(d, src, &own);
        }
    }
    clips.into_iter().try_for_each(|(id, clip)| clip_image(d, id, clip))
}

/// Points per pixel of the file image `key` of `d` shows, at the resolution it declares (72 ppi
/// when it declares none, or when only its preview is loaded).
fn file_pt(d: &Document, key: &str) -> (f64, f64) {
    super::place::pt_per_px(file_ppi(d, key))
}

/// The resolution the file image `key` of `d` shows declares (none while only its preview is
/// loaded).
fn file_ppi(d: &Document, key: &str) -> Option<(f64, f64)> {
    d.images.get(key).filter(|b| !b.is_proxy()).and_then(|b| fileio::ppi::resolution(&b.bytes))
}

/// Where the clip of an image goes: the old bounds' frame (bounds space to the document) and size.
type Clip = (Affine, (f64, f64));

/// The transform an image placed with `xf` showing `old` pixels (`old_pt`: points per pixel at
/// 100%) gives a new file of `new` pixels (`new_pt`), as Placement Options `o` say; and the clip
/// when `o.clip` and the new art overflows the old bounds. (A placed document's "pixels" are points,
/// one point each.)
fn placed_xf(xf: Affine, old: (f64, f64), old_pt: (f64, f64), new: (f64, f64), new_pt: (f64, f64), o: PlacementOptions) -> (Affine, Option<Clip>) {
    let (ow, oh, nw, nh) = (old.0, old.1, new.0.max(1e-9), new.1.max(1e-9));
    let [a, b, c, d, ..] = xf.as_coeffs();
    // The bounds' frame: the transform without its scale (rotation, reflection and position).
    let (su, sv) = (a.hypot(b), c.hypot(d));
    if o.preserve == Preserve::Bounds || su < 1e-12 || sv < 1e-12 {
        return (xf * Affine::scale_non_uniform(ow / nw, oh / nh), None);
    }
    let (frame, room) = match o.preserve {
        Preserve::FileDimensions => {
            let r = xf.transform_rect_bbox(Rect::new(0.0, 0.0, ow, oh));
            (Affine::translate(r.origin().to_vec2()), (r.width(), r.height()))
        }
        _ => (xf * Affine::scale_non_uniform(1.0 / su, 1.0 / sv), (ow * su, oh * sv)),
    };
    // The new file's size at 100% (pt), then as placed.
    let natural = (nw * new_pt.0, nh * new_pt.1);
    let size = match o.preserve {
        Preserve::Transforms => (natural.0 * su / old_pt.0, natural.1 * sv / old_pt.1),
        Preserve::Fit | Preserve::Fill => {
            let (kx, ky) = (room.0 / natural.0, room.1 / natural.1);
            let k = if o.preserve == Preserve::Fit { kx.min(ky) } else { kx.max(ky) };
            (natural.0 * k, natural.1 * k)
        }
        _ => natural,
    };
    let (fx, fy) = o.align.fractions();
    let at = Affine::translate(((room.0 - size.0) * fx, (room.1 - size.1) * fy));
    let over = size.0 > room.0 + 1e-6 || size.1 > room.1 + 1e-6;
    (frame * at * Affine::scale_non_uniform(size.0 / nw, size.1 / nh), (o.clip && over).then_some((frame, room)))
}

/// The clipping path of the clip group of `d` holding just object `id` becomes `path`, under fill
/// rule `rule` when one is given; false when no such clip group holds it.
fn set_clip_path(d: &mut Document, id: NodeId, path: PathData, rule: Option<FillRule>) -> bool {
    let clip_path = d.parent_of(id).and_then(|p| match &d.node(p)?.kind {
        NodeKind::Group { children, clip: true } => match lone_clip(children) {
            Some((_, c, im)) if im.id == id => Some(c.id),
            _ => None,
        },
        _ => None,
    });
    let Some(c) = clip_path else { return false };
    if let Some(Node { kind: NodeKind::Path { path: p, rule: r, .. }, .. }) = d.node_mut(c) {
        *p = path;
        *r = rule.unwrap_or(*r);
    }
    true
}

/// Clip image `id` of `d` to `room` in `frame`: the clipping path of the clip group holding just
/// it changes, else the image goes into a new clip group.
fn clip_image(d: &mut Document, id: NodeId, clip: Clip) -> Result<()> {
    clip_image_to(d, id, clip_shape(clip))
}

/// Clip object `id` of `d` to `path`: the clipping path of the clip group holding just it changes,
/// else it goes into a new clip group.
fn clip_image_to(d: &mut Document, id: NodeId, path: PathData) -> Result<()> {
    if set_clip_path(d, id, path.clone(), None) {
        return Ok(());
    }
    new_clip_group(d, id, (path, FillRule::NonZero))
}

/// Clip object `id` of `d` to `path`, the clipping path its file draws it through, under its fill
/// rule: the clipping path of the clip group holding just it changes, a plain group holding just it
/// (as [`unclip`] leaves one) becomes a clip group again, else it goes into a new clip group.
fn clip_file_to(d: &mut Document, id: NodeId, (path, rule): FileClip) -> Result<()> {
    if set_clip_path(d, id, path.clone(), Some(rule)) {
        return Ok(());
    }
    let plain = d.parent_of(id).filter(|g| match d.node(*g).map(|n| &n.kind) {
        Some(NodeKind::Group { children, clip: false }) => matches!(&children[..], [o] if o.id == id),
        _ => false,
    });
    let Some(g) = plain else { return new_clip_group(d, id, (path, rule)) };
    let clip = clipping_path(d.alloc_id(), path, rule);
    d.insert(Some(g), usize::MAX, clip)?;
    if let Some(Node { kind: NodeKind::Group { clip, .. }, .. }) = d.node_mut(g) {
        *clip = true;
    }
    Ok(())
}

/// Clipping path `path` (a node) with its path changed to `clip`, and its fill rule to `rule` when
/// one is given.
fn with_clip(path: &Node, clip: PathData, rule: Option<FillRule>) -> Arc<Node> {
    let mut path = Node::clone(path);
    if let NodeKind::Path { path: p, rule: r, .. } = &mut path.kind {
        *p = clip;
        *r = rule.unwrap_or(*r);
    }
    Arc::new(path)
}

/// A clipping path `id` of `path` under fill rule `rule`, unpainted.
fn clipping_path(id: NodeId, path: PathData, rule: FillRule) -> Node {
    let none = vectorcraft_color::Paint::None;
    let mut clip = Node::path(id, path, Appearance::basic(none.clone(), none, 0.0));
    if let NodeKind::Path { clipping, rule: r, .. } = &mut clip.kind {
        *clipping = true;
        *r = rule;
    }
    clip
}

/// Put object `id` of `d` into a new clip group of `path`, under its fill rule, where it is. When the
/// object is a clipping path, the group becomes it.
fn new_clip_group(d: &mut Document, id: NodeId, (path, rule): FileClip) -> Result<()> {
    let clip = clipping_path(d.alloc_id(), path, rule);
    let group = d.alloc_id();
    d.wrap(&[id], |mut children| {
        let mut clips = false;
        // The object is art in the new group.
        for child in children.iter_mut().filter(|child| child.is_clipping_path()) {
            clips = true;
            Arc::make_mut(child).set_clipping_path(false);
        }
        children.push(Arc::new(clip));
        let mut group = Node::new(group, NodeKind::Group { children, clip: true });
        group.set_clipping_path(clips);
        group
    })?;
    Ok(())
}

/// Image or placed document `id` shows the file at `path`, keeping the object's bounds (what an
/// image variable does on `dataset.select`): an image file as a linked image, and an EPS file, a PDF,
/// a `.ai` file or a VectorCraft document as a placed document ([`placed_page_of`]). A missing or
/// unreadable path is an error so the dataset application can skip that binding. `notes` gets the
/// reader and color policy notes, what the file leaves off ([`LinkColors::loss`]), and notes about
/// placed documents that do not show as they are. `refused` records why a document file cannot be read or shown,
/// including when the object can show only image files ([`stays_image`]).
pub(crate) fn set_image_from_path(
    d: &mut Document,
    id: NodeId,
    path: &str,
    doc_path: Option<&str>,
    notes: &mut ProfileNotes,
    refused: &mut ProfileNotes,
) -> Result<()> {
    const C: &str = "dataset.select";
    // A path stored in the document (a data set's value) is followed as its other stored paths
    // are: on this computer or the document's own share only, so choosing a data set can't make
    // the app connect to another computer.
    let path = fileio::document_path(path, doc_path).map_err(|r| EngineError::Other(format!("the image `{path}` isn't followed: {r}")))?;
    let (page, bounding, page_box) = placed_page_of(d, id, &path, doc_path)?;
    let refuse_document = |refused: &mut ProfileNotes, err: &EngineError| {
        let msg = match err {
            EngineError::Cancelled => return,
            EngineError::BadParams { msg, .. } | EngineError::Other(msg) => Cow::Borrowed(msg.as_str()),
            _ => Cow::Owned(err.to_string()),
        };
        let name = fileio::file_name(&path);
        let reason = msg
            .strip_prefix(format!("`{name}`: ").as_str())
            .or_else(|| msg.strip_prefix(format!("can't open `{name}`: ").as_str()))
            .unwrap_or(msg.as_ref());
        refused.add(&path, reason.to_owned());
    };
    #[cfg(not(target_arch = "wasm32"))]
    super::place::document::check_placed_file(&path, C).inspect_err(|err| {
        // Only a size refusal confirms the file is a placed document.
        if matches!(err, EngineError::BadParams { .. }) {
            refuse_document(refused, err);
        }
    })?;
    let bytes = fileio::share_file(read_file(&path)?);
    if super::place::document::is_document(&path, &bytes) {
        if d.node(id).is_some_and(stays_image) {
            let reason = "an image with a color mask, or changed by Perspective Distort or Free Distort, shows image files only";
            refused.add(&path, reason.to_owned());
            return Err(bad(C, reason));
        }
        let src = super::place::document::source(&path, &bytes, Some(&path), page, bounding, page_box, C)
            .inspect_err(|err| refuse_document(refused, err))?;
        let note = src.warnings.join("; ");
        let link = LinkInfo { page: Some(page), ..link_info(&path, &bytes) };
        install_read(d, &[id], Read::Document(link, src), Some(Preserve::Bounds), None)?;
        if let Some(NodeKind::PlacedDocument(p)) = d.node_mut(id).map(|n| &mut n.kind) {
            (p.bounding, p.page_box) = (bounding, page_box);
        }
        if !note.is_empty() {
            notes.add(&path, note);
        }
        return Ok(());
    }
    let policies = fileio::ImagePolicies::of(d);
    let (img, pixels, note) = newly_linked_image(&bytes, &path, &policies)?;
    let note = note
        .filter(|note| fileio::keep_policy_note(note, img.note.as_slice()))
        .or_else(|| LinkColors::of(&img, &spot_names(d)).first_loss(d, &[id]).map(str::to_owned));
    let note = joined_image_notes(img.note.as_deref(), note.as_deref());
    let link = LinkInfo { pixels, ..link_info(&path, &bytes) };
    install_read(d, &[id], Read::Image((link, img)), Some(Preserve::Bounds), None)?;
    if let Some(note) = note {
        notes.add(&path, note);
    }
    Ok(())
}

/// The page, whether the art's bounds are shown, and the page's box that object `id` shows of the
/// document at `path` when a data set gives it: what a placed document of that file shows already, also
/// through another name of the file, else the first page in its crop box. An error when `id` is neither
/// an image nor a placed document.
fn placed_page_of(d: &Document, id: NodeId, path: &str, doc_path: Option<&str>) -> Result<(u32, bool, PageBox)> {
    // A stored path that isn't followed is not looked at.
    let shows_it = |link: &LinkInfo| fileio::document_path(&link.path, doc_path).is_ok_and(|shown| fileio::same_file(&shown, path));
    match &d.node(id).ok_or(EngineError::NoNode(id))?.kind {
        NodeKind::PlacedDocument(p) if shows_it(&p.link) => Ok((p.page(), p.bounding, p.page_box)),
        NodeKind::PlacedDocument(_) | NodeKind::Image(_) => Ok((1, false, PageBox::Crop)),
        _ => Err(EngineError::Other(format!("node {} is not an image or a linked file", id.0))),
    }
}

/// The image files a command read, each once, with a note about an embedded CMYK profile
/// ([`fileio::ImagePolicies::choose_linked_profile`]) or color left off ([`LinkColors::loss`]).
#[derive(Default)]
pub(crate) struct ProfileNotes {
    /// Each file's path and note.
    notes: Vec<(String, String)>,
    files: fileio::KnownFiles,
    /// The bytes of the images that the notes are about, by the place of the note, or `None` for a file noted
    /// under another path that can't be told.
    images: BTreeMap<Option<usize>, Vec<Arc<Vec<u8>>>>,
    /// The image objects whose files were read without a note.
    unaffected: BTreeSet<NodeId>,
}

impl ProfileNotes {
    /// Add the file at `path` with its `note`, unless it is there already, also through another
    /// spelling of its path or another name of the file (a symbolic or hard link).
    fn add(&mut self, path: &str, note: String) {
        if !self.notes.iter().any(|(known, _)| known == path) && !self.files.contains(path.as_ref()) {
            self.files.add(path);
            self.notes.push((path.to_owned(), note));
        }
    }

    /// Remember that the note of the file at `path`, added before, maybe under another name of the file, is
    /// about images that show `bytes`.
    fn add_image(&mut self, path: &str, bytes: &Arc<Vec<u8>>) {
        let noted = |same: &dyn Fn(&str) -> bool| self.notes.iter().position(|(known, _)| same(known));
        let note = noted(&|known| known == path).or_else(|| noted(&|known| fileio::same_file(known, path)));
        let images = self.images.entry(note).or_default();
        if !images.iter().any(|known| Arc::ptr_eq(known, bytes)) {
            images.push(bytes.clone());
        }
    }

    /// The bytes of the images that each of [`Self::warnings`] is about. Those of a file whose note can't be
    /// told count for every warning.
    fn images_by_warning(&self) -> vectorcraft_doc::placed_document::ImageNotes {
        let mut images_of = vectorcraft_doc::placed_document::ImageNotes::new();
        for (note, warning) in self.warnings().into_iter().enumerate() {
            let images = [Some(note), None].into_iter().filter_map(|at| self.images.get(&at));
            images_of.entry(warning).or_default().extend(images.flatten().cloned());
        }
        // A note without a known image is not tied to any.
        images_of.retain(|_, images| !images.is_empty());
        images_of
    }

    /// The warnings for a reply: each file's name and its note. Files of one name in different
    /// folders are named by their paths, as far as a reply may show them ([`fileio::shown_path`]).
    pub(crate) fn warnings(&self) -> Vec<String> {
        let mut named: BTreeMap<String, usize> = BTreeMap::new();
        for (path, _) in &self.notes {
            *named.entry(fileio::file_name(path)).or_default() += 1;
        }
        let shown = |path: &str| {
            let name = fileio::file_name(path);
            if named.get(&name).is_some_and(|files| *files > 1) { fileio::shown_path(path).into_owned() } else { name }
        };
        self.notes.iter().map(|(path, note)| format!("{}: {note}", shown(path))).collect()
    }
}

/// The browser's Replace Image uses embedded bytes and the same Fit installer as a path-based replacement.
fn replace_embedded(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "links.replaceEmbedded";
    let ids = ids_param(p, "ids", C)?.filter(|ids| !ids.is_empty()).ok_or_else(|| bad(C, "give the image ids to replace"))?;
    let doc = &s.doc()?.doc;
    let mut seen = BTreeSet::new();
    for id in &ids {
        if !seen.insert(*id) {
            return Err(bad(C, format!("image {} is listed twice", id.0)));
        }
        if !doc.node(*id).is_some_and(|node| matches!(node.kind, NodeKind::Image(_))) {
            return Err(bad(C, format!("object {} is not an image", id.0)));
        }
    }
    let data = text_param(p, "dataBase64", C)?.ok_or_else(|| bad(C, "give dataBase64"))?;
    let bytes = fileio::share_file(vectorcraft_format::base64_decode(data).ok_or_else(|| bad(C, "bad dataBase64"))?);
    let (mut img, kept_colors) = fileio::ImagePolicies::of(doc).embedded(FileBytes::Shared(&bytes).raster_image()?)?;
    img.blob = readable_and_kept(img.blob, kept_unread(&bytes), false)?;
    img.gray = vectorcraft_import::freehand::is_gray(&bytes);
    let kept_colors = kept_colors.filter(|note| fileio::keep_policy_note(note, img.note.as_slice()));
    let loss = LinkColors::of(&img, &spot_names(doc)).first_loss(doc, &ids).map(str::to_owned);
    let warnings: Vec<String> = img.note.clone().into_iter().chain(kept_colors).chain(loss).collect();
    s.edit("Replace Image", |d, _| install_with(d, &ids, (None, img), Some(Preserve::Fit), None, &BTreeMap::new(), false).map(|_| ()))?;
    let mut out = json!({ "replaced": ids_json(&ids) });
    if !warnings.is_empty() {
        out["warnings"] = json!(warnings);
    }
    Ok(out)
}

/// Distorted image `n` shows the file read for `link` (`img`) and keeps its corners: the new pixels
/// fill them. Its transform is scaled to the new pixel size, so a reader that places it by the
/// transform still gives it its old size. Its Placement Options do not apply. The result is what
/// happens to its clip, as [`clip_to`] decides from the clipping path of the clip group holding
/// just it (`held`): the clipping paths of its old file (`old_clip`, in its old pixels) and of the
/// new file (`img.clip`, else the path kept in its stored PNG or TIFF, as Unembed writes it:
/// [`file_clip`]) are mapped to the page through its corners, anchors and handles alike, as a
/// distort maps a path's.
fn refill_distorted(
    n: &mut Node,
    old_clip: Option<&FileClip>,
    link: Option<&LinkInfo>,
    img: &RasterImage,
    held: Option<(&PathData, FillRule)>,
) -> ClipTo {
    let old = old_clip.filter(|_| held.is_some()).and_then(|(path, rule)| Some((warped(path, &n.image_map()?)?, *rule)));
    if let NodeKind::Image(im) = &mut n.kind {
        if (img.width, img.height) != (im.width, im.height) && img.width > 0 && img.height > 0 {
            im.xf *= Affine::scale_non_uniform(f64::from(im.width) / f64::from(img.width), f64::from(im.height) / f64::from(img.height));
        }
        (im.key, im.width, im.height, im.link) = (img.key.clone(), img.width, img.height, link.cloned());
    }
    show_as_read(n, img);
    let file = img.clip.clone().or_else(|| file_clip(&img.blob)).and_then(|(path, rule)| Some((warped(&path, &n.image_map()?)?, rule)));
    placed_clip_to(old.as_ref(), None, file, held)
}

/// Image object `n`, which shows `img` now, shows its inks through the profile Color Settings'
/// CMYK policy chose for `img`; without a choice, as it did.
fn show_as_read(n: &mut Node, img: &RasterImage) {
    if let Some(own) = img.embedded_profile {
        fileio::set_shown_profile(n, own);
    }
}

/// Is `n` a linked image with a color ([`vectorcraft_doc::NodeExtras::colorize`]) whose file has never
/// been read? Only the file tells whether its pixels take the color ([`LinkColors`]).
fn awaits_file_color(n: &Node) -> bool {
    let NodeKind::Image(im) = &n.kind else { return false };
    n.extras().colorize.is_some() && im.link.as_ref().is_some_and(|link| link.hash.is_none() && link.size.is_none())
}

/// The note for a gray image with an alpha channel that leaves off its color.
const REFUSED_COLOR: &str = "the color of a gray image with an alpha channel was left off";

/// The note for a gray file whose pixels are stored in RGB.
const GRAY_IN_RGB: &str = "the color or the see-through white of a gray image was left off";

/// The names that resolve to spot swatches, in the lookup order of [`Document::swatch`].
fn spot_names(d: &Document) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    d.swatches_iter()
        .chain(std::iter::once(vectorcraft_color::swatch::registration()))
        .filter(|&w| seen.insert(w.name.as_str()) && w.spot)
        .map(|w| w.name.clone())
        .collect()
}

/// Which colors that images were given before their file was read ([`awaits_file_color`]) stay on
/// them, now that it has been read as an image.
struct LinkColors<'a> {
    img: &'a RasterImage,
    /// The names of the document's spot swatches ([`spot_names`]).
    spots: &'a BTreeSet<String>,
    /// How the file stores its pixels when they are grayscale or 1-bit.
    source: Option<GraySource>,
}

impl<'a> LinkColors<'a> {
    fn of(img: &'a RasterImage, spots: &'a BTreeSet<String>) -> Self {
        Self { img, spots, source: img.blob.gray_source() }
    }

    /// The note for what the file leaves off of image `n`.
    fn loss(&self, n: &Node) -> Option<&'static str> {
        let paint = n.extras().colorize.as_deref()?;
        if self.source.is_some_and(|source| source.alpha) && !colorizes_transparency_with(paint, |name| self.spots.contains(name)) {
            Some(REFUSED_COLOR)
        } else if self.source.is_none()
            && self.img.gray
            && (!n.colorize_opaque()
                || !matches!(paint, Paint::Solid { color, swatch, .. }
                    if is_process_black(*color) && !swatch.as_ref().is_some_and(|name| self.spots.contains(name))))
        {
            Some(GRAY_IN_RGB)
        } else {
            None
        }
    }

    /// The first loss among the objects `ids` of `d` that await their file.
    fn first_loss(&self, d: &Document, ids: &[NodeId]) -> Option<&'static str> {
        ids.iter().filter_map(|id| stored(d, *id)).filter(|n| awaits_file_color(n)).find_map(|n| self.loss(n))
    }

    /// Image `n`, which `awaited` its file ([`awaits_file_color`]), keeps its color only when the file
    /// takes it. A gray image with an alpha channel falls back to black if it loses its color
    /// and its white is see-through. The result is the note for what was left off.
    fn settle(&self, n: &mut Node, awaited: bool) -> Option<&'static str> {
        if !awaited {
            return None;
        }
        let loss = self.loss(n);
        if loss.is_some() || self.source.is_none() {
            let black = loss == Some(REFUSED_COLOR) && !n.colorize_opaque();
            n.extras_mut().colorize = black.then(|| Box::new(Paint::solid(Color::BLACK)));
        }
        loss
    }
}

/// Images `restored` of `d`, each with what it was in the first read, have the color they had then,
/// also when a file read since took it off or changed it ([`LinkColors::settle`]).
fn give_back_colors(d: &mut Document, restored: &[(NodeId, &Node)]) {
    for (id, was) in restored {
        let color = &was.extras().colorize;
        if stored(d, *id).is_some_and(|n| matches!(n.kind, NodeKind::Image(_)) && n.extras().colorize != *color)
            && let Some(n) = d.stored_node_mut(*id)
        {
            n.extras_mut().colorize.clone_from(color);
        }
    }
}

/// The warnings for what the image files in `reads` leave off ([`LinkColors::loss`]), each file once.
fn refused_color_notes<'a>(d: &Document, reads: impl Iterator<Item = (&'a [NodeId], &'a Read)>) -> Vec<String> {
    let spots = spot_names(d);
    let mut notes = ProfileNotes::default();
    for (ids, read) in reads {
        let Read::Image((link, img)) = read else { continue };
        if let Some(loss) = LinkColors::of(img, &spots).first_loss(d, ids) {
            notes.add(&link.path, loss.to_owned());
        }
    }
    notes.warnings()
}

/// `path` with its anchors and handles mapped through `map` as a distort maps a path's points
/// (`xform::Projective::apply`): a point on the map's horizon is mapped as if a billionth in front
/// of it, and one past it to the far side. `None` when a point maps to no finite page point.
pub(super) fn warped(path: &PathData, map: &Homography) -> Option<PathData> {
    let [[a, b, c], [d, e, f], [g, h, i]] = map.0;
    let apply = |p: craft_geom::Point| {
        let w = g * p.x + h * p.y + i;
        let w = if w.abs() < 1e-9 { 1e-9_f64.copysign(w) } else { w };
        let q = craft_geom::Point::new((a * p.x + b * p.y + c) / w, (d * p.x + e * p.y + f) / w);
        q.is_finite().then_some(q)
    };
    let mut out = path.clone();
    for sp in &mut out.subpaths {
        for anchor in &mut sp.anchors {
            (anchor.p, anchor.h_in, anchor.h_out) = (apply(anchor.p)?, apply(anchor.h_in)?, apply(anchor.h_out)?);
        }
    }
    Some(out)
}

/// What Unembed (`unembed`) does with the clip `to` of an image whose clip group holding just it
/// has a clipping path (`held`): a clipping mask released, edited or made in the document stays as
/// it is, and only a clip group of the old file's own clipping path follows the file written.
fn unembed_clip(to: ClipTo, held: bool) -> ClipTo {
    match to {
        ClipTo::Nest(_) => ClipTo::Keep,
        ClipTo::File(_) if !held => ClipTo::Keep,
        to => to,
    }
}

/// Image objects `ids` (in the layers or outside them) show the pixels of `img`, with the link to
/// their file, if any, each placed as its Placement Options say (`force`: as that Preserve choice
/// says, whatever they say); with `also`, so do the images outside the layer tree that show it. With
/// `unembed`, each clip goes through [`unembed_clip`]. The result is the first color loss.
fn install_with(
    d: &mut Document,
    ids: &[NodeId],
    (link, img): (Option<&LinkInfo>, RasterImage),
    force: Option<Preserve>,
    also: Option<&Showing>,
    point_sizes: &BTreeMap<NodeId, (f64, f64)>,
    unembed: bool,
) -> Result<Option<&'static str>> {
    let keep = |to: ClipTo, held: bool| if unembed { unembed_clip(to, held) } else { to };
    let new_pt = super::place::pt_per_px(img.ppi);
    let source = img.blob.gray_source();
    let needs_spots = source.map_or(img.gray, |source| source.alpha);
    let spots = OnceCell::new();
    if needs_spots && ids.iter().filter_map(|id| d.node(*id)).any(awaits_file_color) {
        spots.get_or_init(|| spot_names(d));
    }
    let empty = BTreeSet::new();
    let mut loss = None;
    let mut clips = vec![];
    let nested = nested_ids(d, ids);
    if also.is_some() || !nested.is_empty() {
        let pick = |n: &Node| picks_nested_image(n, &nested, also);
        // The resolution of each content the images picked show, and the clipping path its file
        // drew it through, looked up once each.
        let mut old: BTreeMap<String, ((f64, f64), Option<FileClip>)> = BTreeMap::new();
        d.visit_stored(|n, _| {
            if let NodeKind::Image(im) = &n.kind
                && pick(n)
            {
                if needs_spots && awaits_file_color(n) {
                    spots.get_or_init(|| spot_names(d));
                }
                if !old.contains_key(&im.key) {
                    old.insert(im.key.clone(), (file_pt(d, &im.key), d.images.get(&im.key).and_then(file_clip)));
                }
            }
        });
        let colors = LinkColors { img: &img, spots: spots.get().unwrap_or(&empty), source };
        let mut make = |n: &Node, held: Option<(&PathData, FillRule)>| {
            let awaited = awaits_file_color(n);
            let mut n = n.clone();
            let mut clip = ClipTo::Keep;
            if n.is_distorted_image() {
                let old_clip = match &n.kind {
                    NodeKind::Image(im) => old.get(&im.key).and_then(|(_, clip)| clip.clone()),
                    _ => None,
                };
                let clip = refill_distorted(&mut n, old_clip.as_ref(), link, &img, held);
                loss = loss.or(colors.settle(&mut n, awaited));
                return (n, keep(clip, held.is_some()));
            }
            if let NodeKind::Image(im) = &mut n.kind {
                let o = PlacementOptions { preserve: force.unwrap_or(im.placement.preserve), ..im.placement };
                let size = |w: u32, h: u32| (w as f64, h as f64);
                let (old_pt, old_clip) = match old.get(&im.key) {
                    Some((pt, clip)) => (*pt, clip.as_ref()),
                    None => (super::place::pt_per_px(None), None),
                };
                let old_pt = point_sizes.get(&n.id).copied().unwrap_or(old_pt);
                let (xf, c) = placed_xf(im.xf, size(im.width, im.height), old_pt, size(img.width, img.height), new_pt, o);
                clip = keep(clip_to(im.xf, old_clip, c, &img, xf, held), held.is_some());
                (im.key, im.width, im.height, im.xf, im.link) = (img.key.clone(), img.width, img.height, xf, link.cloned());
                show_as_read(&mut n, &img);
                loss = loss.or(colors.settle(&mut n, awaited));
            }
            (n, clip)
        };
        Nested { pick: &pick, make: &mut make, next: 0 }.run(d);
    }
    let colors = LinkColors { img: &img, spots: spots.get().unwrap_or(&empty), source };
    for id in ids {
        let awaited = d.node(*id).is_some_and(awaits_file_color);
        if d.node(*id).is_some_and(Node::is_distorted_image) {
            let old_clip = match d.node(*id).map(|n| &n.kind) {
                Some(NodeKind::Image(im)) => d.images.get(&im.key).and_then(file_clip),
                _ => None,
            };
            let held = clip_path_of(d, *id).map(|(path, rule)| (path.clone(), rule));
            if let Some(n) = d.node_mut(*id) {
                let clip = refill_distorted(n, old_clip.as_ref(), link, &img, held.as_ref().map(|(path, rule)| (path, *rule)));
                loss = loss.or(colors.settle(n, awaited));
                clips.push((*id, keep(clip, held.is_some())));
            }
            continue;
        }
        let Some(NodeKind::Image(im)) = d.node(*id).map(|n| &n.kind) else { continue };
        let o = PlacementOptions { preserve: force.unwrap_or(im.placement.preserve), ..im.placement };
        let size = |w: u32, h: u32| (w as f64, h as f64);
        let old_pt = point_sizes.get(id).copied().unwrap_or_else(|| file_pt(d, &im.key));
        let (xf, clip) = placed_xf(im.xf, size(im.width, im.height), old_pt, size(img.width, img.height), new_pt, o);
        // Placement Options' clip, else the clipping path of a DCS file (read again with its
        // plates) or of a PSD or PSB file.
        let old_clip = d.images.get(&im.key).and_then(file_clip);
        let held = clip_path_of(d, *id);
        clips.push((*id, keep(clip_to(im.xf, old_clip.as_ref(), clip, &img, xf, held), held.is_some())));
        if let Some(n) = d.node_mut(*id)
            && let NodeKind::Image(im) = &mut n.kind
        {
            (im.key, im.width, im.height, im.xf, im.link) = (img.key.clone(), img.width, img.height, xf, link.cloned());
            show_as_read(n, &img);
            loss = loss.or(colors.settle(n, awaited));
        }
    }
    // A DCS file's spot plates print on spot swatches of their inks.
    super::place::dcs::add_spot_swatches(d, &img.blob.spot_plates());
    store_image(d, &img.key, img.blob, link.is_some());
    clips.into_iter().try_for_each(|(id, clip)| match clip {
        ClipTo::Keep => Ok(()),
        ClipTo::Path(path) => clip_image_to(d, id, path),
        ClipTo::File(file) => clip_file_to(d, id, file),
        ClipTo::Nest(file) => new_clip_group(d, id, file),
        ClipTo::Off => unclip(d, id),
        ClipTo::Both { file, placement } => {
            match file {
                Some(file) => clip_file_to(d, id, file)?,
                None => unclip(d, id)?,
            }
            // The file's clip group (or the plain group left of it) takes the placement's clip.
            let group = d.parent_of(id).ok_or(EngineError::NoNode(id))?;
            clip_image_to(d, group, placement)
        }
        ClipTo::BothInside { file, placement } => {
            clip_image_to(d, id, placement)?;
            new_clip_group(d, id, file)
        }
    })?;
    Ok(loss)
}

/// Take the clipping path of the clip group holding just object `id` of `d` away: the group stays
/// as a plain group of the object, with its id, name, visibility and transparency as they were.
fn unclip(d: &mut Document, id: NodeId) -> Result<()> {
    let Some((g, clip)) = d.parent_of(id).and_then(|g| match &d.node(g)?.kind {
        NodeKind::Group { children, clip: true } => match lone_clip(children) {
            Some((_, c, o)) if o.id == id => Some((g, c.id)),
            _ => None,
        },
        _ => None,
    }) else {
        return Ok(());
    };
    d.remove(clip)?;
    if let Some(Node { kind: NodeKind::Group { clip, .. }, .. }) = d.node_mut(g) {
        *clip = false;
    }
    Ok(())
}

/// Groups (of the document saved at `doc_path`) as `{name, path, ids}` rows (those with objects in
/// the layers), with `refused`: why the path isn't followed, when it isn't. `path` is left out
/// where [`path_shown`] says so.
fn rows<'a>(gs: impl Iterator<Item = &'a Group>, doc_path: Option<&str>) -> Vec<Value> {
    gs.filter(|g| !g.ids.is_empty())
        .map(|g| {
            let mut row = json!({ "name": g.link.name(), "ids": ids_json(&g.ids) });
            note_path(&mut row, "path", &g.link.path, doc_path);
            note_refused(&mut row, &g.link, doc_path);
            row
        })
        .collect()
}

/// May a reply to the caller asking now carry the link path `path` (of the document saved at
/// `doc_path`)? Always without read roots in force; with them, only when the file it names (a
/// relative path taken from the document's folder) lies inside them.
pub(crate) fn path_shown(path: &str, doc_path: Option<&str>) -> bool {
    crate::file_access::current().is_none() || fileio::document_path(path, doc_path).is_ok_and(|p| crate::file_access::check_read(&p).is_ok())
}

/// Is the linked JavaScript file `f` (of the document saved at `doc_path`) named by its file name
/// alone in a reply to the caller asking now? Only a path [`path_shown`] does not allow; a URL is
/// always shown as it is.
pub(crate) fn script_hidden(f: &str, doc_path: Option<&str>) -> bool {
    file_hidden(f, doc_path)
}

/// Is the file `path` (a link of the document saved at `doc_path`) one the caller asking now may
/// not be shown? Only a path [`path_shown`] does not allow; a URL ([`is_url`]) is not a file and is shown as it is.
pub(crate) fn file_hidden(path: &str, doc_path: Option<&str>) -> bool {
    !path_shown(path, doc_path) && !is_url(path)
}

/// Is `link`, a file a document links as a request gives it, a URL and not a file, on every system? A
/// `file:` URL names a file, and so does a path whose first name is a disk's (`Disk:Work:a.js`,
/// `Disk:Work/a.js`), which [`craft_docpath::classify`] calls a URL on Windows: a URL has `//` after its
/// scheme or a known scheme ([`names_url_scheme`]). An unlisted name without `//` (`acme:menu.js`) can't be
/// told from a disk's, so it counts as a file.
pub fn is_url(link: &str) -> bool {
    let link = link.trim();
    let scheme = link.split_once(':').is_some_and(|(_, rest)| rest.starts_with("//")) || names_url_scheme(link);
    scheme && craft_docpath::classify(link) == craft_docpath::PathKind::Url
}

/// Does an SVG of `d` (a document whose links are looked for from `base`) written for the caller
/// asking now name the file of a linked image that [`file_hidden`] keeps from it? An `<image>`
/// names its image's file with SVG Options › Images set to Link (`link`), and with Embed when the
/// document holds no pixels for the image. An image with a solid colorize paint whose pixels are
/// gray or missing names none: the SVG writes gray pixels colorized and leaves out an image
/// without pixels. The images of the art the SVG writes (opacity masks included) and of the
/// symbols, patterns and brushes that art uses, as Copy follows them, are checked: the SVG writes
/// no other resource. A placed document's images are those of the art the SVG draws for it, of the
/// brushes of its file that this art is drawn with, and of the symbols and patterns those use, also
/// when effects of `d` are applied already and only that art is left. Hidden
/// layers and objects are written only with SVG Options › hidden layers kept (`hidden`), in the
/// layers and in the symbols, patterns and graph designs alike, and template layers never. SVG Tiny
/// 1.2 (`tiny`) writes no opacity masks ([`svg_written`]). Always `false` without read roots in
/// force.
pub(crate) fn svg_names_hidden_image(d: &Document, base: LinkBase, link: bool, hidden: bool, tiny: bool) -> bool {
    if crate::file_access::current().is_none() {
        return false;
    }
    if !holds_placed_art(d) && !names_hidden_image(d, base, link) {
        return false;
    }
    // The writer draws placed documents' art with the pixels their files hold, and its strokes with
    // the brushes of those files.
    let scoped = vectorcraft_brush::with_placed_brushes(d);
    let (written, placed) = svg_written_with_placed(&scoped.with_placed_art(), hidden, tiny);
    names_hidden_image(&holding(written, placed), base, link)
}

/// Does `d` hold a placed document, in the art of its stored brushes too, or is it drawn with the
/// brushes of files that were placed in it and are mounted already?
fn holds_placed_art(d: &Document) -> bool {
    d.placed_resource_documents().next().is_some() || with_brush_art(d).has_placed()
}

/// The document of `written` to look for images in, with `placed`, the art of placed files that it is
/// drawn with, above its objects. The art keeps its ids, repeated ones too, so objects that share an
/// opacity mask still share it.
fn holding(mut written: super::clipboard::Clipboard, placed: Vec<Arc<Node>>) -> Document {
    let nodes = std::mem::take(&mut written.nodes);
    let symbols = std::mem::take(&mut written.symbols);
    let patterns = std::mem::take(&mut written.patterns);
    let graph_designs = std::mem::take(&mut written.graph_designs);
    let mut doc = written.to_document();
    doc.symbols = symbols;
    doc.patterns = patterns;
    doc.graph_designs = graph_designs;
    doc.layers.extend(nodes.into_iter().map(Arc::new));
    doc.layers.extend(placed);
    doc
}

/// Does an image of `d`, colorized or not, link a file that [`file_hidden`] keeps from the caller
/// asking now, or keep a relative path that names folders its path does not? For art taken from
/// placed files, whose relative paths start at the folders of those files; the links that `own`,
/// the document those files are placed in, has itself are left out.
fn links_hidden_image(d: &Document, own: &Document, base: LinkBase) -> bool {
    fn names(path: &str) -> impl Iterator<Item = &str> {
        path.split(['/', '\\']).filter(|name| !matches!(*name, "" | "."))
    }
    let more = |relative: &str, path: &str| {
        let kept: Vec<_> = names(relative).skip_while(|name| *name == "..").collect();
        !names(path).collect::<Vec<_>>().ends_with(&kept)
    };
    let hidden = |l: &LinkInfo| file_hidden(&l.path, base.doc) || l.relative.as_deref().is_some_and(|r| more(r, &l.path));
    let mut kept = BTreeSet::new();
    with_brush_art(own).visit_images(|_, im| kept.extend(im.link.as_ref().map(|l| (l.path.clone(), l.relative.clone()))));
    let mut found = false;
    with_brush_art(d).visit_images(|_, im| {
        found |= im.link.as_ref().is_some_and(|l| hidden(l) && !kept.contains(&(l.path.clone(), l.relative.clone())));
    });
    found
}

/// Does a native file of `d` in a version that has no placed documents name the file of an image
/// that the caller asking now may not be shown ([`links_hidden_image`])? It holds placed documents
/// as groups of their art ([`vectorcraft_format::placed_as_groups`]). The images of `d` itself are
/// those [`names_hidden_file`] checks. Always `false` without read roots in force.
pub(crate) fn placed_groups_name_hidden_image(d: &Document, base: LinkBase) -> bool {
    if crate::file_access::current().is_none() || !with_brush_art(d).has_placed() {
        return false;
    }
    let mut groups = d.clone();
    vectorcraft_format::placed_as_groups(&mut groups);
    links_hidden_image(&groups, d, base)
}

/// Does the copy of the art of `d` that a file carries for other apps name the file of an image that
/// the caller asking now may not be shown ([`links_hidden_image`]), in the art of a placed document?
/// That copy holds placed documents as their art, hidden objects included, with the links of the
/// images in it. An image in the symbols, patterns, brushes and opacity masks of that art counts
/// too, also where the copy holds its pixels alone. The images of `d` itself are those
/// [`names_hidden_file`] checks. Always `false` without read roots in force.
pub(crate) fn placed_art_names_hidden_image(d: &Document, base: LinkBase) -> bool {
    if crate::file_access::current().is_none() || !holds_placed_art(d) {
        return false;
    }
    let scoped = vectorcraft_brush::with_placed_brushes(d);
    let mounted = scoped.with_placed_art();
    let view = with_brush_art(&mounted);
    let mut art = vec![];
    view.visit_placed(|n, _| art.push(vectorcraft_render::effects::expand_live_deep(Some(&mounted), n)));
    let expanded = |n: &Node| Some(vectorcraft_render::effects::expand_live_deep(Some(&mounted), n));
    let (written, placed) = super::clipboard::Clipboard::gather_with_placed(&mounted, art, &expanded);
    links_hidden_image(&holding(written, placed), d, base)
}

/// The art and resources an SVG writes, from a document with its placed files already mounted and
/// their brushes named ([`vectorcraft_brush::with_placed_brushes`]). A symbol's art is written
/// whatever the visibility of its root ([`vectorcraft_doc::symbol_overrides::root_shown`]).
pub(crate) fn svg_written_art(d: &Document, hidden: bool, tiny: bool) -> super::clipboard::Clipboard {
    svg_written_with_placed(d, hidden, tiny).0
}

/// [`svg_written_art`], and the art of placed files that its objects are drawn with but don't hold:
/// that of the files' brushes, and of the placed documents inside live objects and brushes.
fn svg_written_with_placed(d: &Document, hidden: bool, tiny: bool) -> (super::clipboard::Clipboard, Vec<Arc<Node>>) {
    use super::clipboard::Clipboard;

    let masks = RefCell::new(ChangedMasks::default());
    let placed = |n: &Node| svg_written(d, n, hidden, tiny, &mut masks.borrow_mut());
    let art = d.layers.iter().filter_map(|l| placed(l)).collect();
    let (mut out, _) = Clipboard::gather_with_placed(d, art, &placed);
    let written = |n: &std::sync::Arc<Node>| {
        let empty = || Node::new(n.id, NodeKind::Group { children: vec![], clip: false });
        std::sync::Arc::new(placed(n).unwrap_or_else(empty))
    };
    for s in &mut out.symbols {
        s.art = written(&vectorcraft_doc::symbol_overrides::root_shown(&s.art));
    }
    for g in &mut out.graph_designs {
        g.art = written(&g.art);
    }
    for p in &mut out.patterns {
        p.art = p.art.iter().filter_map(|n| placed(n)).map(std::sync::Arc::new).collect();
    }
    // Named, as the written symbols don't hold the base symbol of a variant. The definitions are written
    // by now, so a mask they share with the objects is named once.
    let out = out.with_template_names().into_owned();
    // Followed again in the written art: the SVG leaves out a definition that only left out objects
    // use.
    let mut src = d.clone();
    src.symbols = out.symbols;
    src.graph_designs = out.graph_designs;
    src.patterns = out.patterns;
    Clipboard::gather_with_placed(&src, out.nodes, &placed)
}

/// [`svg_written_art`] of an SVG Tiny 1.2 file, before its raster effects become images and its
/// halftones dots. The file has no masks, but such an image, or such dots, are made from the masked
/// art inside their object: the opacity masks there stay, also those in the symbols, patterns and
/// graph designs that the object uses. The others go.
pub(crate) fn svg_tiny_source_art(d: &Document, hidden: bool) -> super::clipboard::Clipboard {
    use super::clipboard::Clipboard;

    // `bare`: outside those images, where the art of placed files has no masks either.
    let gather = |src: &Document, nodes: Vec<Node>, bare: bool| {
        let masks = RefCell::new(ChangedMasks::default());
        Clipboard::gather_with_placed(src, nodes, &|n| svg_written(d, n, hidden, bare, &mut masks.borrow_mut())).0
    };
    let masked = svg_written_art(d, hidden, false);
    let mut whole = d.clone();
    whole.symbols = masked.symbols;
    whole.patterns = masked.patterns;
    whole.graph_designs = masked.graph_designs;
    let baked = symbols_in_baked_art(&whole, &masked.nodes, hidden);
    let mut bare = whole.clone();
    let resources = |d: &mut Document, images: &mut Vec<Node>| {
        for s in &mut d.symbols {
            drop_masks_outside_images(&whole, hidden, baked.contains(&s.name), Arc::make_mut(&mut s.art), images);
        }
        let designs = d.graph_designs.iter_mut().map(|g| &mut g.art);
        for n in designs.chain(d.patterns.iter_mut().flat_map(|p| &mut p.art)) {
            drop_masks_outside_images(&whole, hidden, false, Arc::make_mut(n), images);
        }
    };
    resources(&mut bare, &mut vec![]);
    let (mut nodes, mut images) = (masked.nodes, vec![]);
    for n in &mut nodes {
        drop_masks_outside_images(&whole, hidden, false, n, &mut images);
    }
    // Only the images in the resources that the remaining art uses are written.
    let used = gather(&bare, nodes, true);
    let mut reached = whole.clone();
    reached.symbols = used.symbols;
    reached.patterns = used.patterns;
    reached.graph_designs = used.graph_designs;
    resources(&mut reached, &mut images);
    let drawn = gather(&whole, images, false);
    restore_definitions(&mut bare.symbols, drawn.symbols, |s| &s.name);
    restore_definitions(&mut bare.patterns, drawn.patterns, |p| &p.name);
    restore_definitions(&mut bare.graph_designs, drawn.graph_designs, |g| &g.name);
    gather(&bare, used.nodes, true)
}

/// Put each of `drawn` in the place of the definition in `all` that its name means.
fn restore_definitions<T>(all: &mut [T], drawn: Vec<T>, name: fn(&T) -> &str) {
    // A name means the first definition that has it, so that one goes into the map last.
    let mut drawn: BTreeMap<String, T> = drawn.into_iter().rev().map(|t| (name(&t).to_owned(), t)).collect();
    for t in all {
        if let Some(whole) = drawn.remove(name(t)) {
            *t = whole;
        }
    }
}

/// The symbols expanded in place by effects in the written art and the definitions it uses.
/// SVG Tiny only uses opacity masks inside images and halftones.
fn symbols_in_baked_art(d: &Document, nodes: &[Node], hidden: bool) -> BTreeSet<String> {
    use super::rasterfx::{bakes_whole, tiny_svg_image};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::swatches::{node_paints, override_paints};
    use vectorcraft_render::effects::addons::halftone::has_halftone;

    let mut pending: Vec<_> = nodes.iter().map(|n| (n, Some(false), false, false)).collect();
    let mut seen = BTreeSet::new();
    let mut symbols = BTreeSet::new();
    while let Some((n, baked, in_image, root)) = pending.pop() {
        if !(n.visible || hidden || root) || n.is_template() || !seen.insert((std::ptr::from_ref(n), baked, in_image, root)) {
            continue;
        }
        let prepared = baked.is_some();
        let baked = in_image || baked.is_some_and(|baked| baked || bakes_whole(n));
        let in_image = in_image || (prepared && (tiny_svg_image(d, n, baked) || has_halftone(n)));
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && let Some(definition) = d.symbol(symbol)
        {
            if baked || in_image {
                symbols.insert(symbol.to_owned());
            }
            pending.push((&definition.art, Some(baked), in_image, true));
        }
        let written = n.appearance.items.iter().map(vectorcraft_render::effects::paints).chain(std::iter::repeat(true));
        let paints = node_paints(n).zip(written).filter_map(|(paint, written)| written.then_some(paint));
        for paint in paints.chain(override_paints(n)) {
            if let Paint::Pattern { pattern, .. } = paint
                && let Some(tile) = d.pattern(pattern)
            {
                pending.extend(tile.art.iter().map(|part| (&**part, Some(in_image), in_image, false)));
            }
        }
        if let Some(graph) = &n.extras().graph {
            let designs = graph.design_names().filter_map(|name| d.graph_designs.iter().find(|g| g.name == name));
            pending.extend(designs.map(|g| (&*g.art, Some(baked), in_image, false)));
        }
        if in_image && let Some(mask) = n.extras().mask.as_ref().filter(|m| !m.disabled) {
            pending.push((&mask.art, Some(true), true, true));
        }
        // Unbaked construction members supply resource references, but their effects make no images.
        let prepares_children = baked || in_image || (prepared && matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }));
        let children = match &n.kind {
            NodeKind::Repeat(repeat) => repeat.repeated(),
            _ => n.children().map_or(&[][..], Vec::as_slice),
        };
        pending.extend(children.iter().map(|c| (&**c, prepares_children.then_some(baked), in_image, false)));
    }
    symbols
}

/// Take the opacity masks out of `n` (an object of `d`) and its members, except those inside an
/// object that SVG Tiny 1.2 preparation draws into an image or a halftone. Those objects are added
/// to `images`. `hidden`: the file keeps hidden layers and objects. `baked`: `n` is the art of a symbol
/// in [`symbols_in_baked_art`].
fn drop_masks_outside_images(d: &Document, hidden: bool, baked: bool, n: &mut Node, images: &mut Vec<Node>) {
    use vectorcraft_render::effects::addons::halftone::has_halftone;

    fn drop_in(d: &Document, hidden: bool, n: &mut Node, (shown, baked): (bool, bool), images: &mut Vec<Node>) {
        use super::rasterfx::{bakes_whole, tiny_svg_image, tiny_svg_paint_image};

        if n.extras().mask.is_some() {
            n.extras_mut().mask = None;
        }
        // Hidden objects that the file leaves out become no images. Their halftones are made.
        let shown = shown && (n.visible || hidden);
        let baked = baked || bakes_whole(n);
        // Preparation looks at hidden objects as shown ones.
        let visible = std::mem::replace(&mut n.visible, true);
        let image = shown && tiny_svg_image(d, n, baked);
        n.visible = visible;
        if has_halftone(n) || image {
            images.push(n.clone());
            return;
        }
        if shown {
            images.extend(tiny_svg_paint_image(d, n));
        }
        // Only layers and groups have members with images of their own here: a live object that holds
        // such a member is an image source as a whole ([`tiny_svg_image`]).
        let shown = shown && matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. });
        for c in n.children_mut().into_iter().flatten() {
            drop_in(d, hidden, Arc::make_mut(c), (shown, baked), images);
        }
    }
    drop_in(d, hidden, n, (true, baked), images);
}

/// `n` (an object of `d`) as the SVG writer writes it, or `None` when it writes none of it: a
/// hidden layer or object is left out unless `hidden`, a template layer's art always, a disabled
/// opacity mask's art, and with SVG Tiny 1.2 (`tiny`) every opacity mask's art. The root of an enabled
/// mask's art is written, and shown here, even when it is hidden. A placed document
/// is the art the writer draws for it. Only layers and groups lose members; other objects keep
/// theirs as they are. A hidden clipping path that is left out still clips, so it stays without what
/// it paints ([`super::fileio::keep_clip_outline`]). Objects that share an opacity mask share the
/// written one: `masks` holds those of a pass with the same `d`, `hidden` and `tiny`.
fn svg_written(d: &Document, n: &Node, hidden: bool, tiny: bool, masks: &mut ChangedMasks) -> Option<Node> {
    if !(n.visible || hidden) {
        return None;
    }
    if matches!(n.kind, NodeKind::PlacedDocument(_)) {
        return svg_written(d, &vectorcraft_render::effects::expand_live_deep(Some(d), n), hidden, tiny, masks);
    }
    let mut n = n.clone();
    let mask = n.extras().mask.as_deref().filter(|m| !m.disabled && !tiny).and_then(|m| {
        let art = masks.changed(&m.art, |_, masks| svg_written(d, &m.drawn_art(), hidden, tiny, masks).map(Arc::new))?;
        Some(Box::new(vectorcraft_doc::OpacityMask { art, ..m.clone() }))
    });
    if n.extras().mask.is_some() {
        n.extras_mut().mask = mask;
    }
    let clip_at = n.clipping_path_index();
    match &mut n.kind {
        NodeKind::Layer { template: true, children, .. } => children.clear(),
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
            let member = |(i, c): (usize, &std::sync::Arc<Node>)| {
                if clip_at == Some(i) && !c.visible && !hidden {
                    let mut outline = Node::clone(c);
                    super::fileio::keep_clip_outline(&mut outline);
                    return Some(outline);
                }
                svg_written(d, c, hidden, tiny, masks)
            };
            *children = children.iter().enumerate().filter_map(member).map(std::sync::Arc::new).collect();
        }
        _ => {}
    }
    Some(n)
}

/// [`svg_names_hidden_image`] for every image of `d`: in the layers, symbols, graph designs,
/// patterns, opacity masks and the art of the stored brushes, used or not.
fn names_hidden_image(d: &Document, base: LinkBase, link: bool) -> bool {
    let d = with_brush_art(d);
    let mut hidden = false;
    d.visit_images(|n, im| {
        if hidden {
            return;
        }
        let shown = d.shown_image(n, im);
        let Some(l) = &shown.link else { return };
        let blob = d.image_blob(&shown).filter(|b| !b.bytes.is_empty());
        // The SVG writes an image with a solid colorize paint as colorized pixels when they are
        // gray, and leaves it out when the document holds none of them.
        if matches!(n.extras().colorize.as_deref(), Some(vectorcraft_color::Paint::Solid { .. })) && blob.is_none_or(|b| b.gray_source().is_some()) {
            return;
        }
        let named = link || blob.is_none();
        hidden = named && file_hidden(&l.path, base.doc);
    });
    hidden
}

/// Does the native document an SVG of `d` (a document whose links are looked for from `base`)
/// carries with Preserve Editing Capabilities name a file that the caller asking now may not be
/// shown: the file of a linked image or placed document ([`file_hidden`]), the relative path kept
/// of one, which is followed from the file the document was read from and from the document's own
/// folder, or a data set's image? Links in the layers, symbols, graph designs, patterns, the pattern
/// being edited as it was before, opacity masks and the art of the stored brushes are all checked,
/// as [`with_hidden_paths_named`] checks them. A stored brush library that is not a list, or holds
/// an entry that does not read as a brush, counts as naming one: the native document carries it as
/// it is, and its links cannot be checked. Always `false` without read roots in force.
pub(crate) fn names_hidden_file(d: &Document, base: LinkBase) -> bool {
    if crate::file_access::current().is_none() {
        return false;
    }
    let unread = |list: &Vec<Value>| list.iter().any(|raw| vectorcraft_brush::Brush::from_json(raw.clone()).is_err());
    if d.unknown.get(vectorcraft_brush::DOC_KEY).is_some_and(|v| v.as_array().is_none_or(unread)) {
        return true;
    }
    let relative_hidden = |r: &str| [base.relative, base.doc].into_iter().any(|from| !path_shown(r, from));
    let hidden = |l: &LinkInfo| file_hidden(&l.path, base.doc) || l.relative.as_deref().is_some_and(relative_hidden);
    let image_hidden = |v: &DataValue| matches!(v, DataValue::Image(path) if file_hidden(path, base.doc));
    if d.variables.datasets.iter().any(|set| set.values.values().any(image_hidden)) {
        return true;
    }
    let mut d = with_brush_art(d);
    if let Some(original) = d.pattern_edit.as_ref().and_then(|e| e.original.clone()) {
        d.to_mut().patterns.push(original);
    }
    let mut found = false;
    d.visit_images(|_, im| found |= im.link.as_ref().is_some_and(hidden));
    d.visit_placed(|_, p| found |= hidden(&p.link));
    found
}

/// The linked JavaScript file `f` of the open document `st`, or of a document that is no longer open (`None`), as a
/// reply to the caller asking now may name it: as it is, or by its file name alone where [`script_hidden`] says so.
pub fn shown_script<'a>(st: Option<&crate::DocState>, f: &'a str) -> Cow<'a, str> {
    let doc_path = st.and_then(|st| LinkBase::of(st).doc);
    if script_hidden(f, doc_path) { Cow::Owned(LinkInfo::new(f).name().to_string()) } else { Cow::Borrowed(f) }
}

/// `row[key] = path` when [`path_shown`] says so; otherwise `row` has no `key`.
pub(crate) fn note_path(row: &mut Value, key: &str, path: &str, doc_path: Option<&str>) {
    if path_shown(path, doc_path) {
        row[key] = json!(path);
    } else if let Some(o) = row.as_object_mut() {
        o.remove(key);
    }
}

/// `row["refused"]`: why the path of `link` isn't followed, when it isn't ([`refused`]).
fn note_refused(row: &mut Value, link: &LinkInfo, doc_path: Option<&str>) {
    if let Some(r) = refused(link, doc_path) {
        row["refused"] = json!(r.to_string());
    }
}

fn ids_json(ids: &[NodeId]) -> Vec<u64> {
    ids.iter().map(|id| id.0).collect()
}

/// What [`resolve`] found when a document opened.
#[derive(Default)]
pub struct Resolved {
    /// `{name, path, ids}` of files that weren't found: their images show the preview.
    pub missing: Vec<Value>,
    /// Modified files left as they were (Update Links isn't Automatically).
    pub modified: Vec<Value>,
    /// Modified files read again (Update Links: Automatically).
    pub updated: Vec<Value>,
    /// The color settings the inks of each file went through, by its path, when some became RGB.
    pub(crate) inks: BTreeMap<String, InkSource>,
    /// What to warn of in the files read: placed documents, and files placed in them, no preview
    /// was made of ([`no_preview_notes`]), the notes of the files read, and the files left unread past
    /// the size limit they share ([`ReadRoom`]).
    pub warnings: Vec<String>,
    /// The paths of those files left unread, which the images that link to them have.
    pub(crate) left: BTreeSet<String>,
    /// The warnings of the files left unread that a placed document read here links to, by its file's path.
    pub(crate) nested_left: BTreeMap<String, Vec<String>>,
}

impl Resolved {
    /// The `document.open` result fields.
    pub fn to_json(&self) -> Value {
        json!({ "missingLinks": self.missing, "modifiedLinks": self.modified, "updatedLinks": self.updated })
    }

    /// Add `notes` to [`Self::warnings`], each once however many artboards or pages of its file are
    /// shown.
    fn warn(&mut self, notes: Vec<String>) {
        for note in notes {
            if !self.warnings.contains(&note) {
                self.warnings.push(note);
            }
        }
    }

    /// Adds `notes`, those of the file read at `path`, to [`Self::warnings`] and [`Self::nested_left`].
    pub(crate) fn warn_of_file(&mut self, path: &str, notes: Vec<String>) {
        let left: Vec<String> = notes.iter().filter(|w| says_left_unread(w)).cloned().collect();
        if !left.is_empty() {
            self.nested_left.insert(absolute_path(path), left);
        }
        self.warn(notes);
    }

    /// Adds `rows`, those of one file, to the list that `listing` names.
    fn list(&mut self, listing: Listing, rows: Vec<Value>) {
        match listing {
            Listing::Unlisted => {}
            Listing::Missing => self.missing.extend(rows),
            Listing::Modified => self.modified.extend(rows),
            Listing::Updated => self.updated.extend(rows),
        }
    }
}

/// The list of [`Resolved`] that a linked file goes in.
enum Listing {
    /// None: the objects show the file they keep a link to.
    Unlisted,
    Missing,
    Modified,
    Updated,
}

/// What an import's linked artwork still displays in place of its files.
#[derive(Clone, Copy, Default)]
pub(crate) struct ImportPreviews {
    /// The importer's no-preview placeholder.
    pub placeholder: bool,
    /// A preview saved in the file.
    pub preview: bool,
    /// The picture the file's page has.
    pub page_picture: bool,
}

/// What the linked artwork of `d`, just imported, still displays in place of its files.
/// Stored pattern, symbol, graph, mask and brush art count just as they do for link resolution.
pub(crate) fn linked_import_previews(d: &Document) -> ImportPreviews {
    let Some(placeholder) = vectorcraft_doc::links::missing_placeholder() else {
        return ImportPreviews { placeholder: true, preview: true, page_picture: true };
    };
    let view = with_brush_art(d);
    let mut shows = ImportPreviews::default();
    view.visit_stored(|n, _| {
        if !(shows.placeholder && shows.preview && shows.page_picture)
            && let Some((_, key, placed)) = linked(n)
            && let Some(blob) = view.images.get(key)
            && blob.is_proxy()
        {
            if placed.is_none() && vectorcraft_eps::is_page_picture(key) {
                shows.page_picture = true;
            } else if blob.bytes.as_slice() == placeholder.as_slice() {
                shows.placeholder = true;
            } else {
                shows.preview = true;
            }
        }
    });
    shows
}

/// The keys of the linked images of `d` that show a preview or a placeholder, their files not read,
/// wherever they are stored.
pub(crate) fn previewed_images(d: &Document) -> BTreeSet<String> {
    let view = with_brush_art(d);
    let mut keys = BTreeSet::new();
    view.visit_stored(|n, _| {
        if let Some((_, key, None)) = linked(n)
            && previewing(&view, key)
            && !keys.contains(key)
        {
            keys.insert(key.to_string());
        }
    });
    keys
}

/// The linked files of document `d`, just read and looking from `base`: those found unchanged are
/// read again (their images had the preview), modified ones are read again when `update`, links
/// found away from their path take the new path. A link nothing is known of whose image, or placed
/// document, shows a preview (a file another app wrote kept only that) was never read: its file is
/// read now, into the object's bounds, which isn't a change to report. A placed document whose
/// file's bytes are gone isn't showing a preview. Links in the art of the stored brushes count too,
/// and that art keeps the ids they are listed by. Nothing here is an undo step.
///
/// Inks of a file that can't be kept, such as those of a CMYK image with transparency, become RGB
/// through the active color settings: those of the document in front, or of the one being read or
/// drawn. That is the document a placed file's art joins or shows in. A document read to be one of
/// its own takes `resolve_in_own_colors`.
pub fn resolve(d: &mut Document, base: LinkBase, update: bool, low_res_proxy_eps: bool) -> Resolved {
    editing_brush_art(d, |d| resolve_links(d, base, update, low_res_proxy_eps, None))
}

/// [`resolve`] through the color settings `d` draws with, whatever document is in front. This thread
/// has the settings it had before once the files are read.
pub(crate) fn resolve_in_own_colors(d: &mut Document, base: LinkBase, update: bool, low_res_proxy_eps: bool) -> Resolved {
    resolve_with_first_read(d, base, update, low_res_proxy_eps, None)
}

/// The color settings a document read to be one of its own draws with: those of the profiles it is
/// assigned, else the working settings in force on this thread ([`cms::working`]).
pub(crate) fn own_colors(d: &Document) -> Arc<Cms> {
    match super::colormgmt::doc_profiles(d) {
        (None, None) => cms::working(),
        _ => super::colormgmt::doc_cms(d),
    }
}

/// Resolves links in the document's colors, treating substitutes for files gone since `first` as missing.
pub(crate) fn resolve_with_first_read(d: &mut Document, base: LinkBase, update: bool, low_res_proxy_eps: bool, first: Option<&Document>) -> Resolved {
    let own = own_colors(d);
    let first = first.map(with_brush_art);
    vectorcraft_color::cms::with_active(own, || editing_brush_art(d, |d| resolve_links(d, base, update, low_res_proxy_eps, first.as_deref())))
}

/// Runs `read`, which reads the linked file at `path`, and notes the color settings its inks went through
/// in `inks` when some became RGB.
fn noting_inks<R>(inks: &mut BTreeMap<String, InkSource>, path: &str, read: impl FnOnce() -> R) -> R {
    let (r, noted) = watch_inks_within(read);
    inks.extend(noted.map(|noted| (absolute_path(path), noted)));
    r
}

/// The linked image of `link`, `width` × `height` pixels, over the box of placed document `p`.
fn placed_image(p: &PlacedDocument, width: u32, height: u32, mut link: LinkInfo) -> Box<ImageObject> {
    let xf = p.xf * Affine::scale_non_uniform(p.width / f64::from(width), p.height / f64::from(height));
    link.page = None;
    Box::new(ImageObject { key: p.key.clone(), width, height, xf, link: Some(link), placement: p.placement, pixels: None })
}

/// Turns placed documents into images in the same boxes and returns their points per pixel: `ids`, and
/// those outside the layer tree that show `also`, of them only those whose link is in `matched` when
/// it is given.
fn show_as_images(d: &mut Document, ids: &[NodeId], also: Option<&Showing>, matched: Option<&StoredLinks>) -> BTreeMap<NodeId, (f64, f64)> {
    let mut point_sizes = BTreeMap::new();
    let mut convert = |n: &mut Node| {
        if let NodeKind::PlacedDocument(p) = &n.kind {
            let pixels = |points: f64| points.round().max(1.0) as u32;
            let (w, h) = (pixels(p.width), pixels(p.height));
            point_sizes.insert(n.id, (p.width / f64::from(w), p.height / f64::from(h)));
            n.kind = NodeKind::Image(placed_image(p, w, h, p.link.clone()));
        }
    };
    let nested = nested_ids(d, ids);
    if also.is_some() || !nested.is_empty() {
        let pick = |n: &Node| {
            let NodeKind::PlacedDocument(p) = &n.kind else { return false };
            let leads = || matched.is_none_or(|links| links.contains(&stored_link(&p.link)));
            nested.contains(&n.id) || also.is_some_and(|also| shows(n, also, true) && leads())
        };
        let mut make = |n: &Node, _: Option<(&PathData, FillRule)>| {
            let mut n = n.clone();
            convert(&mut n);
            (n, ClipTo::Keep)
        };
        Nested { pick: &pick, make: &mut make, next: 0 }.run(d);
    }
    for id in ids {
        if let Some(n) = d.node_mut(*id) {
            convert(n);
        }
    }
    point_sizes
}

/// Turns images into placed documents of their size at 100% that fill the same boxes, and show the box
/// `page_box` of a page: `ids`, and those outside the layer tree that show `also`. Placed documents and
/// images that can show only image files ([`stays_image`]) stay as they are. An image that its
/// old file's clipping path clips isn't clipped any more ([`ClipTo::Off`]).
fn show_as_documents(d: &mut Document, ids: &[NodeId], also: Option<&Showing>, page_box: PageBox) -> Result<()> {
    // The clipping path that each image content draws its image through, and its points per pixel.
    let mut old: BTreeMap<String, (Option<FileClip>, (f64, f64))> = BTreeMap::new();
    for id in ids {
        if let Some(NodeKind::Image(im)) = stored(d, *id).map(|n| &n.kind)
            && !old.contains_key(&im.key)
        {
            old.insert(im.key.clone(), (d.images.get(&im.key).and_then(file_clip), file_pt(d, &im.key)));
        }
    }
    if old.is_empty() {
        return Ok(());
    }
    let clip_now = |n: &Node, held: Option<(&PathData, FillRule)>| match &n.kind {
        NodeKind::Image(im) if !stays_image(n) => {
            let old = old.get(&im.key).and_then(|(clip, _)| clip.as_ref()).map(|(path, rule)| (path.transformed(im.xf), *rule));
            placed_clip_to(old.as_ref(), None, None, held)
        }
        _ => ClipTo::Keep,
    };
    let convert = |n: &mut Node| {
        if stays_image(n) {
            return;
        }
        if let NodeKind::Image(im) = &n.kind {
            let (x, y) = old.get(&im.key).map_or((1.0, 1.0), |(_, pt)| *pt);
            let placed = PlacedDocument {
                link: im.link.clone().unwrap_or_default(),
                key: im.key.clone(),
                bounding: false,
                page_box,
                width: f64::from(im.width) * x,
                height: f64::from(im.height) * y,
                xf: im.xf * Affine::scale_non_uniform(1.0 / x, 1.0 / y),
                placement: im.placement,
            };
            n.kind = NodeKind::PlacedDocument(Box::new(placed));
        }
    };
    let nested = nested_ids(d, ids);
    if also.is_some() || !nested.is_empty() {
        let pick = |n: &Node| picks_nested_image(n, &nested, also);
        let mut make = |n: &Node, held: Option<(&PathData, FillRule)>| {
            let clip = clip_now(n, held);
            let mut n = n.clone();
            convert(&mut n);
            (n, clip)
        };
        Nested { pick: &pick, make: &mut make, next: 0 }.run(d);
    }
    for id in ids {
        let Some(n) = d.node(*id) else { continue };
        let clip = clip_now(n, clip_path_of(d, *id));
        if let Some(n) = d.node_mut(*id) {
            convert(n);
        }
        if matches!(clip, ClipTo::Off) {
            unclip(d, *id)?;
        }
    }
    Ok(())
}

/// Whether the link has never been read and the objects show a preview.
fn is_unread(d: &Document, link: &LinkInfo, key: &str, placed: bool) -> bool {
    link.hash.is_none() && link.size.is_none() && d.images.get(key).map_or(!placed, ImageBlob::is_proxy)
}

/// Whether the first path is gone and the file at `path` has different content. `document` is the path
/// of the file that stores the link. A first path that [`fileio::document_path`] refuses counts as gone,
/// and the file system is not asked about it.
pub(crate) fn replaced_missing_file(first: &LinkInfo, path: &str, document: Option<&str>, differs: impl FnOnce() -> bool) -> bool {
    let there = || fileio::document_path(&first.path, document).is_ok_and(|first| file_stamp(&first).is_some());
    first.path != path && !there() && differs()
}

#[derive(Default)]
struct LinkReadNotes {
    profiles: ProfileNotes,
    colors: ProfileNotes,
}

/// The linked files read for one document that opens, or whose art is placed.
#[derive(Default)]
struct OpenReads {
    notes: LinkReadNotes,
    images: ImageReads,
    room: ReadRoom,
}

/// Reads the modified file `f` of the objects of `g`, or one that they have only a preview of because it
/// has never been read, and shows it.
fn read_modified(d: &mut Document, f: &mut Found, g: &Group, out: &mut Resolved, reads: &mut OpenReads) -> Listing {
    let unread = is_unread(d, &g.link, &g.key, g.document.is_some());
    let force = unread.then_some(Preserve::Bounds);
    let path = f.path.clone();
    let OpenReads { notes: read_notes, images, room } = reads;
    let read = noting_inks(&mut out.inks, &path, || read_for(d, f, g, "document.open", images));
    let installed = read.and_then(Read::with_plate_names).and_then(|read| {
        room.count(g, &f.path, read.blob());
        let profile = if unread { None } else { refreshed_profile_note(d, g, &read) };
        let profile = profile.map(|(path, note)| (path.to_owned(), note));
        let mut notes = spot_swatch_notes(d, std::iter::once(&read));
        notes.extend(file_notes(std::iter::once(&read)));
        notes.extend(new_document_notes(g.document.is_some(), &read));
        if let Some((path, note)) = install_read(d, &g.ids, read, force, Some(g))? {
            read_notes.colors.add(&path, note.to_owned());
        }
        if let Some((path, note)) = profile {
            read_notes.profiles.add(&path, note);
        }
        Ok(notes)
    });
    match installed {
        Ok(notes) => {
            out.warn_of_file(&path, notes);
            if unread { Listing::Unlisted } else { Listing::Updated }
        }
        Err(_) => Listing::Missing,
    }
}

/// Reads the file `f` again for the placed documents of `g`, whose bytes the document has lost. A file
/// that changed since it was compared with the link is a modified one, which is read when `update` is set.
fn read_lost_document(d: &mut Document, f: &mut Found, g: &Group, update: bool, out: &mut Resolved, reads: &mut OpenReads) -> Listing {
    // Use the same bytes that were checked against the hash.
    match f.holds_what_was_hashed() {
        Some(true) => {}
        Some(false) if update => return read_modified(d, f, g, out, reads),
        Some(false) => return Listing::Modified,
        None => return Listing::Missing,
    }
    let Ok(read) = read_for(d, f, g, "document.open", &mut reads.images) else { return Listing::Missing };
    reads.room.count(g, &f.path, read.blob());
    let notes = no_preview_notes(&read);
    match install_read(d, &g.ids, read, Some(Preserve::Bounds), Some(g)) {
        Ok(_) => {
            out.warn_of_file(&f.path, notes);
            Listing::Unlisted
        }
        Err(_) => Listing::Missing,
    }
}

/// Resolves `d`'s stored links. A substitute for a file read in `first` is reported as missing
/// before it can change the document or add an update row or profile warning. The files read share one size
/// limit ([`ReadRoom`]): one past it stays unread, with a warning that names it.
fn resolve_links(d: &mut Document, base: LinkBase, update: bool, low_res_proxy_eps: bool, first: Option<&Document>) -> Resolved {
    let _probes = ProbeReads::begin();
    let mut out = Resolved::default();
    let first_groups = first.map(|doc| groups(doc, None).into_iter().filter(|g| !stale(doc, g)).collect::<Vec<_>>());
    let first_links: BTreeMap<_, _> = first_groups.iter().flatten().flat_map(|g| g.ids.iter().map(move |id| (*id, g))).collect();
    // The image (with its preview), hash and size of each file read for a preview here, by path, by
    // whether its inks show through its own profile and by how its colors are made: images of other keys
    // linking to the same file share them, rather than each reading, decoding and keeping a copy of its
    // own.
    let mut read_images: BTreeMap<ReadAs, (ImageBlob, String, u64)> = BTreeMap::new();
    // Each file found away from its path or read again.
    let mut moved: Vec<MovedLink> = vec![];
    let groups = groups_by_file(d, None, base, |_| true);
    let previews: BTreeSet<_> = groups.iter().filter(|g| g.document.is_none() && previewing(d, &g.key)).map(|g| g.key.clone()).collect();
    let mut recovered = OpenImages::new(&groups, &previews);
    let mut reads = OpenReads { room: ReadRoom::of(d, &groups), ..OpenReads::default() };
    let mut groups = groups.into_iter();
    loop {
        // The caller discards the result on cancellation.
        if vectorcraft_doc::cancel::is_cancelled() {
            return out;
        }
        let Some(g) = groups.next() else { break };
        let row = rows(std::iter::once(&g), base.doc);
        let unread = is_unread(d, &g.link, &g.key, g.document.is_some());
        let eps_preview = keep_eps_preview(low_res_proxy_eps, &g, d);
        // Those that an earlier read of the document read. A placed document can show its saved preview there unread.
        let read_first = first.map_or_else(Vec::new, |doc| {
            let mut shown: Vec<&Group> = g.ids.iter().filter_map(|id| first_links.get(id).copied()).collect();
            shown.retain(|first| !is_unread(doc, &first.link, &first.key, first.document.is_some()));
            shown
        });
        let was_read = !read_first.is_empty();
        let (status, mut found) = match find_file(&g, base) {
            // Its bytes are compared only with those of an earlier read, after which the file can have changed again.
            Some(mut f) if (unread || (stale(d, &g) && !eps_preview)) && !reads.room.admits(&g, &f) => {
                let shows_it = was_read && all_show_file(read_first.into_iter(), &mut f);
                leave_unread(&g, &f, shows_it, was_read && !shows_it, row, &mut out, &mut reads.room);
                continue;
            }
            Some(f) => {
                let keep = (update || stale(d, &g)) && reads.room.admits(&g, &f);
                compare_file(&g, f, None, keep)
            }
            None => (Status::Missing, None),
        };
        if let Some(f) = &mut found
            && let Some(first) = g.ids.iter().find_map(|id| first_links.get(id))
        {
            let found_path = f.path.clone();
            if replaced_missing_file(&first.link, &found_path, base.doc, || {
                // Held, so that what is shown of the file is what was compared.
                if f.bytes.is_none() {
                    f.bytes = f.read().ok();
                }
                !first.link.hash.as_ref().zip(f.bytes.as_deref()).is_some_and(|(hash, bytes)| *hash == f.bytes_hash(bytes))
                    || compare_plate_files(&first.plate_files, &f.path, true) != PlateComparison::Unchanged
            }) {
                out.missing.extend(row);
                continue;
            }
        }
        match (status, found) {
            (Status::Missing, _) => out.missing.extend(row),
            (Status::Modified, Some(mut f)) if update || unread => {
                for g in groups_to_read(&mut f, g) {
                    let row = rows(std::iter::once(&g), base.doc);
                    if reads.room.admits(&g, &f) {
                        let listing = read_modified(d, &mut f, &g, &mut out, &mut reads);
                        out.list(listing, row);
                    } else {
                        let updated = all_show_file(g.ids.iter().filter_map(|id| first_links.get(id).copied()), &mut f);
                        leave_unread(&g, &f, updated, true, row, &mut out, &mut reads.room);
                    }
                }
            }
            (Status::Modified, _) => out.modified.extend(row),
            // A placed document keeps its file's bytes: only lost ones are read again.
            (Status::Ok, Some(mut f)) if g.document.is_some() && stale(d, &g) => {
                let listing = read_lost_document(d, &mut f, &g, update, &mut out, &mut reads);
                out.list(listing, row);
            }
            (Status::Ok, Some(mut f)) if g.document.is_some() => {
                let link = match (f.bytes.take(), f.hash.take()) {
                    (Some(bytes), _) => f.link(&bytes, &g.link),
                    (None, Some(hash)) => f.link_hashed(hash, f.size, &g.link),
                    (None, None) => f.moved(&g.link),
                };
                if link != g.link {
                    set_links(d, &g.ids, &link);
                    moved.push((g.showing(), true, link));
                }
            }
            (Status::Ok, Some(mut f)) => {
                let preview = previews.contains(&g.key);
                // A DCS file is read in full even with the proxy: its plates print and separate on
                // their own inks.
                let eps_preview = eps_preview && !is_dcs_file(&mut f);
                if preview && !eps_preview && !reads.room.admits(&g, &f) {
                    leave_unread(&g, &f, was_read, false, row, &mut out, &mut reads.room);
                    continue;
                }
                let read_as = g.read_as(&f.path);
                if let Some((blob, hash, size)) = read_images.get(&read_as).filter(|_| preview && !eps_preview).cloned() {
                    let Ok(blob) = apply_plate_names(blob, &g.link) else {
                        out.missing.extend(row);
                        continue;
                    };
                    let link = f.link_hashed(hash, size, &g.link);
                    recovered.store(d, g, blob, link, &mut moved);
                    continue;
                }
                // Read when the images show the preview, or when the file's details changed.
                let bytes = if (preview && !eps_preview) || f.bytes.is_some() { f.read().ok() } else { None };
                if preview && !eps_preview {
                    let inks = ShownInks::in_document(d, g.own_profile);
                    let mut read =
                        |b: &Arc<Vec<u8>>| noting_inks(&mut out.inks, &f.path, || linked_image(b, Some(&f.path), &g.link.pixels, Some(&inks)));
                    let Some((b, img)) = bytes.as_ref().and_then(|b| Some((b, read(b).ok()?))) else {
                        out.missing.extend(row);
                        continue;
                    };
                    add_image_note(&mut out.warnings, &g.link, &img);
                    reads.room.count(&g, &f.path, &img.blob);
                    let blob = img.blob;
                    read_images.insert(read_as, (blob.clone(), f.bytes_hash(b), b.len() as u64));
                    let Ok(blob) = apply_plate_names(blob, &g.link) else {
                        out.missing.extend(row);
                        continue;
                    };
                    let link = f.link(b, &g.link);
                    recovered.store(d, g, blob, link, &mut moved);
                    continue;
                } else if let Some(b) = d.images.get(&g.key).filter(|b| b.proxy.is_none()) {
                    // Linked before links kept a preview.
                    let b = ShownInks::in_document(d, g.own_profile).preview(b.clone());
                    let b = fileio::preview_with_clip(b.with_proxy());
                    d.images.insert(g.key.clone(), b);
                }
                // Found away from its path, or read again: the link follows.
                let link = match &bytes {
                    Some(b) => f.link(b, &g.link),
                    None => f.moved(&g.link),
                };
                if link != g.link {
                    set_links(d, &g.ids, &link);
                    moved.push((g.showing(), false, link));
                }
            }
            (Status::Ok, None) => {}
        }
    }
    recovered.finish(d, &mut moved);
    set_moved_links(d, moved);
    super::place::document::keep_folders_apart(d);
    // Color masks of images whose files were read again are made for the new pixels.
    super::refresh_color_masks(None, d);
    out.warn(reads.notes.profiles.warnings());
    out.warn(reads.notes.colors.warnings());
    reads.room.finish(d, &mut out);
    out
}

/// A preview shared by different color rules stays in place until all its links have been checked.
struct OpenImages {
    mixed: BTreeSet<String>,
    pending: Vec<(Group, ImageBlob, LinkInfo)>,
}

impl OpenImages {
    fn new(groups: &[Group], previews: &BTreeSet<String>) -> Self {
        let mut first = BTreeMap::new();
        let mut mixed = BTreeSet::new();
        for g in groups.iter().filter(|g| g.document.is_none() && previews.contains(&g.key)) {
            if *first.entry(&g.key).or_insert(&g.link.pixels) != &g.link.pixels {
                mixed.insert(g.key.clone());
            }
        }
        Self { mixed, pending: Vec::new() }
    }

    fn store(&mut self, d: &mut Document, group: Group, blob: ImageBlob, link: LinkInfo, moved: &mut Vec<MovedLink>) {
        if self.mixed.contains(&group.key) {
            self.pending.push((group, blob, link));
        } else {
            store_open_image(d, group, blob, link, false, moved);
        }
    }

    fn finish(self, d: &mut Document, moved: &mut Vec<MovedLink>) {
        if self.pending.is_empty() {
            return;
        }
        let mut recovered: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for (group, _, _) in &self.pending {
            recovered.entry((group.key.as_str(), group.link.path.as_str())).or_default().push(group.showing());
        }
        let mut unresolved: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
        d.visit_stored(|n, _| {
            if let Some((link, key, None)) = linked(n)
                && self.mixed.contains(key)
                && !recovered.get(&(key, link.path.as_str())).is_some_and(|shown| shown.iter().any(|what| shows(n, what, false)))
            {
                unresolved.entry(key.to_owned()).or_default().insert(link.pixels.clone());
            }
        });
        for (group, blob, link) in self.pending {
            let keep = unresolved.get(&group.key).is_some_and(|rules| rules.len() > 1 || !rules.contains(&group.link.pixels));
            store_open_image(d, group, blob, link, keep, moved);
        }
    }
}

fn store_open_image(d: &mut Document, mut group: Group, blob: ImageBlob, link: LinkInfo, keep: bool, moved: &mut Vec<MovedLink>) {
    if keep || d.images.get(&group.key).is_some_and(|old| !old.is_proxy() && old.bytes != blob.bytes) {
        let key = recovery_key(&blob, keep.then_some(group.key.as_str()), |key| d.images.get(key));
        let showing = group.showing();
        d.edit_nodes_where(
            |n| shows(n, &showing, false),
            |n| {
                if let NodeKind::Image(im) = &mut n.kind {
                    im.key.clone_from(&key);
                }
            },
        );
        group.key = key;
    }
    store_image(d, &group.key, blob, true);
    if link != group.link {
        set_links(d, &group.ids, &link);
        moved.push((group.showing(), false, link));
    }
}

/// Whether an earlier read had `shown`, the groups of its objects one by one, and all of them show the file `f`
/// as it is now ([`shows_file`]). Each group is compared once however many objects it has.
fn all_show_file<'a>(shown: impl Iterator<Item = &'a Group>, f: &mut Found) -> bool {
    let mut shown: Vec<&Group> = shown.collect();
    shown.dedup_by(|a, b| std::ptr::eq(*a, *b));
    !shown.is_empty() && shown.into_iter().all(|first| shows_file(first, f))
}

/// Whether the objects of `first`, those of an earlier read, show the file `f` and its plate files as they are
/// now. That read can have left a changed file unread too, or have read it before it changed again.
fn shows_file(first: &Group, f: &mut Found) -> bool {
    let same = match &f.hash {
        Some(hash) => first.link.hash.as_ref() == Some(hash),
        None => f.has_contents_of(&first.link) == Some(true),
    };
    same && compare_plate_files(&first.plate_files, &f.path, true) == PlateComparison::Unchanged
}

/// Leaves the file `f` of the objects of `g` unread for want of room ([`ReadRoom`]). Its `row` is listed as
/// modified when it is known to be (`modified`) or its size tells that it changed. With `was_read`, when an
/// earlier read of the document had the file, it is listed as missing, and [`give_back`] then restores what
/// that read showed.
fn leave_unread(g: &Group, f: &Found, was_read: bool, modified: bool, row: Vec<Value>, out: &mut Resolved, room: &mut ReadRoom) {
    if was_read {
        out.missing.extend(row);
        return;
    }
    if modified || g.link.size.is_some_and(|size| size != f.size) {
        out.modified.extend(row);
    }
    room.leave(g, f);
}

/// What the objects of a link showed, whether they are placed documents, and the link now.
type MovedLink = (Showing, bool, LinkInfo);

/// Updates links in symbols, graph designs, patterns and opacity masks by what their objects showed.
fn set_moved_links(d: &mut Document, moved: Vec<MovedLink>) {
    if !moved.is_empty() {
        let mut by_path: BTreeMap<String, Vec<MovedLink>> = BTreeMap::new();
        for of in moved {
            by_path.entry(of.0.path.clone()).or_default().push(of);
        }
        let new = |n: &Node| {
            let m = by_path.get(&linked(n)?.0.path)?;
            m.iter().find(|(what, document, _)| shows(n, what, *document)).map(|(_, _, new)| new)
        };
        let pick = |n: &Node| new(n).is_some();
        let mut make = |n: &Node, _: Option<(&PathData, FillRule)>| {
            let mut out = n.clone();
            if let (Some(link), Some(l)) = (new(n), link_mut(&mut out)) {
                *l = link.clone();
            }
            (out, ClipTo::Keep)
        };
        Nested { pick: &pick, make: &mut make, next: 0 }.run(d);
    }
}

/// The linked files that `d` has only a preview or a placeholder of, as [`resolve`] lists missing ones.
pub(crate) fn unread(d: &Document) -> Resolved {
    Resolved { missing: rows(groups(d, None).iter().filter(|g| previewing(d, &g.key)), None), ..Default::default() }
}

/// The path each linked image of `d` has, by the image's id: before [`resolve`], the one its file stores.
pub(crate) fn image_paths(d: &Document) -> Vec<(NodeId, String)> {
    let mut paths = vec![];
    d.visit_images(|n, im| paths.extend(im.link.as_ref().map(|link| (n.id, link.path.clone()))));
    paths
}

/// Restores the first read's content and link for the linked files in `links.missing`, and for those in
/// `links.modified` that show a preview in `d` or are placed documents that the first read gave other
/// content or another place. `source` gives candidate object IDs in `first` that name the same
/// file. When `laid_out_again` is true, each restored image fills its box in `d`, and an image is also
/// restored when its file is gone and `d` shows another file found elsewhere under its name;
/// `document` is the path of the file that stores the links ([`replaced_missing_file`]). When a
/// saved document is read again, changed files use the same placement rule as [`resolve_links`].
/// Removes the restored files' missing rows, including substitutes reported as missing by
/// [`resolve_with_first_read`], and returns the paths of the restored files.
pub(crate) fn give_back<I: IntoIterator<Item = NodeId>>(
    d: &mut Document,
    first: &Document,
    source: impl Fn(NodeId) -> I,
    links: &mut Resolved,
    laid_out_again: bool,
    document: Option<&str>,
) -> Vec<String> {
    let ids = |rows: &[Value]| -> std::collections::HashSet<u64> {
        rows.iter().filter_map(|row| row["ids"].as_array()).flatten().filter_map(Value::as_u64).collect()
    };
    let (missing, modified) = (ids(&links.missing), ids(&links.modified));
    if missing.is_empty() && modified.is_empty() && !laid_out_again {
        return vec![];
    }
    let holds = |ids: &std::collections::HashSet<u64>, g: &Group| g.ids.iter().any(|id| ids.contains(&id.0));
    // Whether `g`, of which `d` has content of its own, goes back to `was` of the first read.
    let replaced = |g: &Group, was: &Node| {
        let Some((link, key, _)) = linked(was) else { return false };
        if laid_out_again { replaced_missing_file(link, &g.link.path, document, || key != g.key) } else { key != g.key || *link != g.link }
    };
    editing_brush_art(d, |d| {
        let listed = |g: &Group| holds(&missing, g) || (holds(&modified, g) && (g.document.is_some() || previewing(d, &g.key)));
        let lost: Vec<Group> = groups_by_relative(d, None).into_iter().filter(|g| laid_out_again || listed(g)).collect();
        if lost.is_empty() {
            return vec![];
        }
        let first = &*with_brush_art(first);
        let mut read: std::collections::HashMap<NodeId, &Node> = Default::default();
        first.visit_stored(|n, _| {
            if linked(n).is_some_and(|(_, key, document)| read_blob(first, key, document.is_some()).is_some()) {
                read.entry(n.id).or_insert(n);
            }
        });
        let mut given = std::collections::HashSet::new();
        let mut paths = vec![];
        let mut moved = vec![];
        for g in &lost {
            let was = g.ids.iter().flat_map(|id| source(*id)).find_map(|id| read.get(&id).copied());
            let was = was.filter(|was| holds(&missing, g) || previewing(d, &g.key) || replaced(g, was));
            if let Some(was) = was.filter(|was| show_again(d, g, first, was, laid_out_again)) {
                given.extend(g.ids.iter().map(|id| id.0));
                // Images of one file can each have a color. A drawing read again gives them the ids they had.
                let same = |id: &NodeId| source(*id).into_iter().filter_map(|w| read.get(&w).copied()).min_by_key(|w| w.id != *id);
                let restored: Vec<_> = g.ids.iter().filter_map(|id| Some((*id, same(id)?))).collect();
                give_back_colors(d, &restored);
                if let Some((link, key, document)) = linked(was) {
                    paths.push(absolute_path(&link.path));
                    if key == g.key && *link != g.link {
                        set_links(d, &g.ids, link);
                        moved.push((g.showing(), document.is_some(), link.clone()));
                    }
                }
            }
        }
        if !paths.is_empty() {
            set_moved_links(d, moved);
            super::refresh_color_masks(None, d);
            // A row can also hold objects that find their file by another relative path: they stay missing.
            links.missing.retain_mut(|row| {
                let Some(Value::Array(ids)) = row.get_mut("ids") else { return true };
                let listed = ids.len();
                ids.retain(|id| id.as_u64().is_none_or(|id| !given.contains(&id)));
                listed == 0 || !ids.is_empty()
            });
        }
        paths
    })
}

/// The objects of group `g` of `d` show the file that object `was` of `first` shows, for
/// [`give_back`] → whether they do. A CMYK image gets a preview in the colors its inks show in `d`, and
/// each object keeps its choice of the profile they show through.
fn show_again(d: &mut Document, g: &Group, first: &Document, was: &Node, laid_out_again: bool) -> bool {
    let unread = is_unread(d, &g.link, &g.key, g.document.is_some());
    let force = (laid_out_again || unread).then_some(Preserve::Bounds);
    match &was.kind {
        NodeKind::Image(im) => {
            let (Some(link), Some(blob)) = (im.link.clone(), read_blob(first, &im.key, false).cloned()) else { return false };
            let blob = ShownInks::in_document(d, g.own_profile).preview(blob);
            if im.key == g.key && g.document.is_none() {
                store_image(d, &g.key, blob, true);
                return true;
            }
            let img = RasterImage {
                key: im.key.clone(),
                width: im.width,
                height: im.height,
                ppi: fileio::ppi::resolution(&blob.bytes),
                clip: file_clip(&blob),
                note: None,
                icc_left_out: false,
                untagged: false,
                embedded_profile: None,
                gray: false,
                blob,
            };
            install_read(d, &g.ids, Read::Image((link, img)), force, Some(g)).is_ok()
        }
        NodeKind::PlacedDocument(p) if g.document.is_some() || unread => {
            let Some(blob) = read_blob(first, &p.key, true).cloned() else { return false };
            if p.key == g.key {
                d.images.insert(p.key.clone(), blob);
                return true;
            }
            let src = super::place::document::Source::shown_by(p, blob, d.color_mode);
            install_document(d, &g.ids, &p.link, &src, force, Some(&g.showing()), None).is_ok()
        }
        _ => false,
    }
}

/// The link of linked object `n` (a linked image or a placed document) to change.
fn link_mut(n: &mut Node) -> Option<&mut LinkInfo> {
    match &mut n.kind {
        NodeKind::Image(im) => im.link.as_mut(),
        NodeKind::PlacedDocument(p) => Some(&mut p.link),
        _ => None,
    }
}

/// The DCS file `bytes` that a placed document links, read for output as an image of its plates.
pub(super) fn read_placed_plates(bytes: &Arc<Vec<u8>>, link: LinkInfo) -> Result<FileRead> {
    let img = linked_image(bytes, Some(&link.path), &link.pixels, None)?;
    rename_link_image((link, img))
}

/// Fit recovered plates to the placeholder's box in the output copy.
pub(super) fn use_placed_plates(d: &mut Document, key: &str, (link, img): FileRead) {
    let pick = |n: &Node| matches!(&n.kind, NodeKind::PlacedDocument(p) if p.key == key);
    editing_brush_art(d, |d| {
        let mut make = |n: &Node, held: Option<(&PathData, FillRule)>| {
            let mut out = n.clone();
            let NodeKind::PlacedDocument(p) = &n.kind else { return (out, ClipTo::Keep) };
            let im = placed_image(p, img.width, img.height, link.clone());
            let clip = clip_to(p.xf, None, None, &img, im.xf, held);
            out.kind = NodeKind::Image(im);
            (out, clip)
        };
        Nested { pick: &pick, make: &mut make, next: 0 }.run_in_layers(d);
        super::place::dcs::add_spot_swatches(d, &img.blob.spot_plates());
        d.images.insert(key.to_owned(), img.blob);
        super::refresh_color_masks(None, d);
    });
}

/// Retarget all instances sharing a recovered placed document's bytes in the output copy.
pub(super) fn use_placed_sources(d: &mut Document, sources: &BTreeMap<String, LinkInfo>) {
    if sources.is_empty() {
        return;
    }
    let pick = |n: &Node| {
        matches!(&n.kind, NodeKind::PlacedDocument(p) if sources.get(&p.key)
        .is_some_and(|link| *link != p.link))
    };
    let mut make = |n: &Node, _: Option<(&PathData, FillRule)>| {
        let mut out = n.clone();
        if let NodeKind::PlacedDocument(p) = &mut out.kind
            && let Some(link) = sources.get(&p.key)
        {
            p.link.clone_from(link);
        }
        (out, ClipTo::Keep)
    };
    editing_brush_art(d, |d| Nested { pick: &pick, make: &mut make, next: 0 }.run_in_layers(d));
}

/// Linked image objects (or placed documents) `ids`, in the layers or outside them, link to `link`.
fn set_links(d: &mut Document, ids: &[NodeId], link: &LinkInfo) {
    let nested = nested_ids(d, ids);
    for id in ids.iter().filter(|id| !nested.contains(id)) {
        if let Some(l) = d.node_mut(*id).and_then(link_mut) {
            *l = link.clone();
        }
    }
    if !nested.is_empty() {
        let pick = |n: &Node| nested.contains(&n.id) && linked(n).is_some();
        let mut make = |n: &Node, _: Option<(&PathData, FillRule)>| {
            let mut out = n.clone();
            if let Some(l) = link_mut(&mut out) {
                *l = link.clone();
            }
            (out, ClipTo::Keep)
        };
        Nested { pick: &pick, make: &mut make, next: 0 }.run(d);
    }
}

/// `link` as [`StoredLinks`] holds it.
fn stored_link(link: &LinkInfo) -> (String, Option<String>) {
    (link.path.clone(), link.relative.clone())
}

/// Whether `link` resolves to `path` within the caller's read scope. On Windows the letter case of
/// paths does not count ([`super::findfiles::same_path`]).
fn leads_to(st: &crate::DocState, link: &LinkInfo, path: &str) -> bool {
    let is_path = |place: String| super::findfiles::same_path(Path::new(&place), Path::new(path));
    let base = LinkBase::of(st);
    places(link, base).any(is_path) && as_caller(st, || located_path(link, base)).is_some_and(is_path)
}

/// The placements that store a path or resolve there.
#[derive(Default)]
struct PlacedTargets {
    /// Whether one of them resolves there from another stored path.
    found_elsewhere: bool,
    ids: Vec<NodeId>,
    links: StoredLinks,
}

/// The placements that store `path` or resolve there, with those in the art of symbol variants.
fn placed_targets(st: &crate::DocState, path: &str) -> PlacedTargets {
    let mut found = PlacedTargets::default();
    with_brush_art(&st.doc).visit_placed(|node, placed| {
        let stores = placed.link.path == path;
        if stores || leads_to(st, &placed.link, path) {
            found.found_elsewhere |= !stores;
            found.ids.push(node.id);
            found.links.insert(stored_link(&placed.link));
        }
    });
    found
}

/// Placed documents of the document saved at `path` (document `saved` of `s`) in the other open
/// documents, in the layers, symbols, graph designs, patterns, opacity masks and the art of the
/// stored brushes: refresh all matching placements ([`placed_targets`]) in a single Update Links
/// step per document. Placements of a missing artboard keep what they showed while the others update.
/// If the document refuses the update, all its placements keep what they showed. Returns one warning
/// per distinct reason per document. A missing file, or one outside the folders the caller, or else the
/// document's opener, may read ([`caller_roots`]), gives no warning.
pub(crate) fn refresh_placed(s: &mut Session, saved: u64, path: &str) -> Vec<String> {
    let path = absolute_path(path);
    let targets: Vec<_> = s
        .documents()
        .iter()
        .enumerate()
        .filter(|(_, st)| st.uid != saved)
        .filter_map(|(i, st)| {
            let found = placed_targets(st, &path);
            (!found.ids.is_empty()).then_some((i, found))
        })
        .collect();
    let mut warnings = vec![];
    if targets.is_empty() {
        return warnings;
    }
    // Each document is updated as the active one, through its own profiles, without switching
    // tools.
    let back = s.active;
    for (i, found) in targets {
        let roots = caller_roots(&s.documents()[i]);
        s.active = Some(i);
        s.sync_front_profiles();
        let mut reasons = vec![];
        let refreshed = crate::file_access::confine(roots.as_ref(), || {
            if crate::file_access::check_read(&path).is_err() {
                return Ok(());
            }
            if found.found_elsewhere {
                let matched = Some(Arc::new(found.links));
                update_where(s, Some(found.ids), None, matched, None, &mut reasons)
            } else {
                update_where(s, None, Some(&path), None, None, &mut reasons)
            }
            .map(drop)
        });
        reasons.extend(refreshed.err().map(update_files::reason));
        let title = s.documents()[i].title();
        let mut told = std::collections::HashSet::new();
        for reason in reasons.iter().filter(|reason| told.insert(*reason)) {
            warnings.push(format!("the open document “{title}” could not be updated to show this version of the file: {reason}"));
        }
    }
    s.active = back;
    s.sync_front_profiles();
    warnings
}

// ---------- relative paths ----------

/// `target` relative to folder `base` with `/` separators; `None` when they share no root (another
/// drive, or either is relative).
fn relative_path(target: &Path, base: &Path) -> Option<String> {
    let (t, b): (Vec<Component>, Vec<Component>) = (target.components().collect(), base.components().collect());
    if !matches!(t.first(), Some(Component::Prefix(_) | Component::RootDir)) {
        return None;
    }
    // Windows paths compare without case.
    let same = |x: &Component, y: &Component| if cfg!(windows) { x.as_os_str().eq_ignore_ascii_case(y.as_os_str()) } else { x == y };
    let common = t.iter().zip(&b).take_while(|(x, y)| same(x, y)).count();
    if common == 0 {
        return None;
    }
    let ups = std::iter::repeat_n(std::borrow::Cow::Borrowed(".."), b.len().saturating_sub(common));
    let rest = t.iter().skip(common).map(|c| c.as_os_str().to_string_lossy());
    Some(ups.chain(rest).collect::<Vec<std::borrow::Cow<str>>>().join("/"))
}

/// Returns the replacement absolute path, if any, and the relative path from `dir`.
fn paths_relative_to(link: &LinkInfo, base: LinkBase, dir: &Path) -> (Option<String>, Option<String>) {
    if let Some(f) = locate(link, base) {
        let relative = relative_path(Path::new(&f.path), dir);
        let moved = relative.is_none() && fileio::document_path(&link.path, base.doc).as_ref().ok() != Some(&f.path);
        return (moved.then_some(f.path), relative);
    }
    let target = match (base.relative, link.relative.as_deref()) {
        (Some(_), Some(rel)) => fileio::document_path(rel, base.relative).map_or_else(|_| PathBuf::from(&link.path), PathBuf::from),
        _ => PathBuf::from(&link.path),
    };
    (None, relative_path(&target, dir))
}

/// Returns a copy of `d` with link paths relative to the folder of `dest`, or `None` if no link
/// changes. Looks for each file from `base`. If the file is missing, uses the place named by its
/// stored relative path or its stored path. If the file is found at a different location and no
/// relative path is possible, stores the absolute path to the file. Updates links in layers,
/// symbols, graph designs, patterns, opacity masks and stored brush art.
pub fn with_relative_paths(d: &Document, base: LinkBase, dest: &str) -> Option<Document> {
    with_relative_paths_except(d, base, dest, &BTreeSet::new())
}

/// [`with_relative_paths`], which leaves the links at the places `kept` as they are.
pub(crate) fn with_relative_paths_except(d: &Document, base: LinkBase, dest: &str, kept: &BTreeSet<LinkPlace>) -> Option<Document> {
    let dest = absolute_path(dest);
    let dir = Path::new(&dest).parent()?;
    // Resolve each distinct pair of stored paths once.
    let key = link_place;
    let mut wanted = BTreeMap::new();
    let mut look = |l: &LinkInfo| {
        let place = key(l);
        if !kept.contains(&place) {
            wanted.entry(place).or_insert_with(|| paths_relative_to(l, base, dir));
        }
    };
    let view = with_brush_art(d);
    view.visit_images(|_, im| im.link.iter().for_each(&mut look));
    view.visit_placed(|_, p| look(&p.link));
    wanted.retain(|(_, stored), (path, rel)| path.is_some() || rel != stored);
    if wanted.is_empty() {
        return None;
    }
    let mut d = d.clone();
    editing_brush_art(&mut d, |d| {
        d.update_links_where(
            |l| wanted.contains_key(&key(l)),
            |l| {
                if let Some((path, relative)) = wanted.get(&key(l)) {
                    l.relative.clone_from(relative);
                    if let Some(path) = path {
                        l.path.clone_from(path);
                    }
                }
            },
        );
    });
    Some(d)
}

/// Sets each link of `d`, a copy of a document looking from `base`, to the path where that
/// document finds its file, and its relative path to it as that document's links have them, so
/// the copy finds the same files. Links in the layers, symbols, graph designs, patterns, opacity
/// masks and the art of the stored brushes are all set.
pub(crate) fn with_found_paths(d: &mut Document, base: LinkBase) {
    editing_brush_art(d, |d| set_found_paths(d, base));
}

/// [`with_found_paths`] in the art `d` stores.
fn set_found_paths(d: &mut Document, base: LinkBase) {
    // The new path and relative path of each link by what `locate` reads of it: its path, relative
    // path and name.
    type PathAndRelative = (String, Option<String>);
    let mut found: BTreeMap<PathAndRelative, Option<PathAndRelative>> = BTreeMap::new();
    let mut look = |l: &LinkInfo| {
        found.entry((l.path.clone(), l.relative.clone())).or_insert_with(|| {
            let moved = locate(l, base)?.moved(l);
            Some((moved.path, moved.relative))
        });
    };
    d.visit_images(|_, im| im.link.iter().for_each(&mut look));
    d.visit_placed(|_, p| look(&p.link));
    found.retain(|(path, _), f| f.as_ref().is_some_and(|(f, _)| f != path));
    if found.is_empty() {
        return;
    }
    d.update_links(|l| {
        if let Some(Some((path, relative))) = found.get(&(l.path.clone(), l.relative.clone())) {
            l.path = path.clone();
            l.relative = relative.clone();
        }
    });
}

/// Sets each relative link path of `d`, a document read from `base`, whose file is not found to
/// that path under `base`'s folder, so the link still looks for its file there once the art is
/// placed into a document in another folder. The path relative to the document is used only when
/// the primary path names no place on this system (`C:\art\file.tif` off Windows, for example).
/// An image that has never been read gets the [`anchored_key`] for its new path.
pub(crate) fn anchor_missing_relative(d: &mut Document, base: LinkBase) {
    if base.doc.is_none() {
        return;
    }
    editing_brush_art(d, |d| {
        let key = |l: &LinkInfo| (l.path.clone(), l.relative.clone());
        let mut anchored: BTreeMap<(String, Option<String>), String> = BTreeMap::new();
        let mut look = |l: &LinkInfo| {
            if Path::new(&l.path).is_relative()
                && !anchored.contains_key(&key(l))
                && locate(l, base).is_none()
                && let Some(path) = fileio::document_path(&l.path, base.doc)
                    .ok()
                    .or_else(|| l.relative.as_deref().and_then(|path| follow_from(path, base.relative, base.doc, fileio::document_path)))
            {
                anchored.insert(key(l), path);
            }
        };
        d.visit_images(|_, im| im.link.iter().for_each(&mut look));
        d.visit_placed(|_, p| look(&p.link));
        anchor_links(d, &anchored);
    });
}

/// Sets the path of each link of `d` in `anchored` to the path given there. An image that has never been
/// read gets the [`anchored_key`] for it, and a placed document the [`anchored_document_key`].
fn anchor_links(d: &mut Document, anchored: &BTreeMap<LinkPlace, String>) {
    if anchored.is_empty() {
        return;
    }
    let mut keys = BTreeMap::new();
    let mut documents: BTreeMap<ShownLink, String> = BTreeMap::new();
    d.visit_placed(|_, p| {
        let place = link_place(&p.link);
        if let Some(path) = anchored.get(&place)
            && let Some(blob) = d.images.get(&p.key)
            && let Some(new) = anchored_document_key(p, blob, path)
        {
            keys.insert(new.clone(), p.key.clone());
            documents.insert((place, p.key.clone()), new);
        }
    });
    let new_key = |p: &PlacedDocument| documents.get(&(link_place(&p.link), p.key.clone()));
    if !documents.is_empty() {
        d.edit_nodes_where(
            |n| matches!(&n.kind, NodeKind::PlacedDocument(p) if new_key(p).is_some()),
            |n| {
                if let NodeKind::PlacedDocument(p) = &mut n.kind
                    && let Some(new) = new_key(p)
                {
                    p.key.clone_from(new);
                }
            },
        );
    }
    d.update_images(
        |im| im.link.as_ref().is_some_and(|l| anchored.contains_key(&link_place(l))),
        |im| {
            let Some(link) = &mut im.link else { return };
            let Some(path) = anchored.get(&link_place(link)) else { return };
            if let Some(new) = anchored_key(&im.key, link, path) {
                keys.insert(new.clone(), std::mem::replace(&mut im.key, new));
            }
            link.path.clone_from(path);
        },
    );
    for (new, old) in keys {
        if let Some(blob) = d.images.get(&old).filter(|_| !d.images.contains_key(&new)).cloned() {
            d.images.insert(new, blob);
        }
    }
    // The placed documents.
    d.update_links(|l| {
        if let Some(path) = anchored.get(&link_place(l)) {
            l.path = path.clone();
        }
    });
}

/// `d`, a document saved at `doc_path`, as a reply to the caller asking now may show it: without
/// read roots in force, `d` itself; with them, a copy in which each link [`path_shown`] does not
/// allow names its file alone, without its relative path or the size and date kept of its file,
/// and each data set's image value and linked JavaScript file (`svg_scripts`) it does not allow
/// names its file alone too, while a JavaScript file given as a URL stays as it is. The folder Export
/// for Screens last wrote to is left out of the export settings when it is outside the read roots.
/// A link whose path is allowed but whose relative path leads outside the read roots loses its
/// relative path. Links in the layers, symbols, graph designs, patterns, the pattern being edited
/// as it was before, opacity masks and the art of the stored brushes are all checked. A stored
/// brush entry that does not read as a brush is left out of the copy, since its links cannot be
/// checked, and a stored brush library that is not a list becomes an empty one.
pub(crate) fn with_hidden_paths_named<'a>(d: &'a Document, base: LinkBase) -> Cow<'a, Document> {
    if crate::file_access::current().is_none() {
        return Cow::Borrowed(d);
    }
    let doc_path = base.doc;
    // A stored relative path is followed from the folder of the file the document was read from,
    // and a link is also looked for from the document's own folder: it is shown only when both
    // places it names are inside the read roots.
    let relative_hidden = |r: &str| [base.relative, base.doc].into_iter().any(|from| !path_shown(r, from));
    let mut d = d.clone();
    // The pattern being edited as it was before is checked as one more pattern, then put back.
    let original = d.pattern_edit.as_mut().and_then(|e| e.original.take());
    let edited = original.is_some();
    d.patterns.extend(original);
    // The art of each stored brush is checked as more layers, then put back.
    let stored = d.unknown.get(vectorcraft_brush::DOC_KEY).map(|v| v.as_array().cloned().unwrap_or_default());
    let mut brushes: Vec<vectorcraft_brush::Brush> =
        stored.iter().flatten().filter_map(|raw| vectorcraft_brush::Brush::from_json(raw.clone()).ok()).collect();
    let layers = d.layers.len();
    d.layers.extend(brushes.iter().flat_map(|b| b.art()).map(|n| Arc::new(n.clone())));
    d.update_links_where(
        |l| !path_shown(&l.path, base.doc) || l.relative.as_deref().is_some_and(relative_hidden),
        |l| {
            if path_shown(&l.path, base.doc) {
                l.relative = None;
            } else {
                let name = l.name().to_string();
                *l = LinkInfo { path: name, relative: None, modified: None, size: None, ..l.clone() };
            }
        },
    );
    let mut checked = d.layers.split_off(layers).into_iter();
    if edited && let (Some(def), Some(e)) = (d.patterns.pop(), d.pattern_edit.as_mut()) {
        e.original = Some(def);
    }
    if stored.is_some() {
        // Each brush is written as it reads, so fields it does not read are left out too.
        let mut kept = vec![];
        for b in &mut brushes {
            for (slot, art) in b.art_mut().into_iter().zip(&mut checked) {
                *slot = Arc::unwrap_or_clone(art);
            }
            kept.extend(serde_json::to_value(&*b).ok());
        }
        d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), Value::Array(kept));
    }
    if d.export_settings.get("folder").and_then(Value::as_str).is_some_and(|f| crate::file_access::check_read(f).is_err()) {
        d.export_settings.remove("folder");
    }
    let hidden = |v: &DataValue| matches!(v, DataValue::Image(path) if !path_shown(path, doc_path));
    if d.variables.datasets.iter().any(|set| set.values.values().any(hidden)) {
        for v in d.variables.datasets.iter_mut().flat_map(|set| set.values.values_mut()) {
            if hidden(&*v)
                && let DataValue::Image(path) = v
            {
                *path = LinkInfo::new(path.as_str()).name().to_string();
            }
        }
    }
    for f in d.svg_scripts.iter_mut().filter(|f| script_hidden(f, doc_path)) {
        *f = LinkInfo::new(f.as_str()).name().to_string();
    }
    Cow::Owned(d)
}

// ---------- commands ----------

fn check(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let ids = ids_param(p, "ids", "links.check")?;
    let _probes = ProbeReads::begin();
    let (mut missing, mut modified) = (0, 0);
    let mut links = vec![];
    for g in groups_by_file(&st.doc, ids.as_deref(), LinkBase::of(st), |_| true).iter().filter(|g| !g.ids.is_empty()) {
        let (status, found) = shown_status(&st.doc, g, LinkBase::of(st), None, &mut BTreeSet::new());
        missing += usize::from(status == Status::Missing);
        modified += usize::from(status == Status::Modified);
        let doc_path = LinkBase::of(st).doc;
        let mut row = json!({ "name": g.link.name(), "status": status.as_str(), "ids": ids_json(&g.ids) });
        note_path(&mut row, "path", &g.link.path, doc_path);
        note_refused(&mut row, &g.link, doc_path);
        if let Some(f) = found.filter(|f| f.path != g.link.path) {
            note_path(&mut row, "found", &f.path, doc_path);
        }
        if previewing(&st.doc, &g.key) {
            row["preview"] = json!(true);
        }
        links.push(row);
    }
    Ok(json!({ "links": links, "missing": missing, "modified": modified }))
}

fn update(s: &mut Session, p: &Value) -> Result<Value> {
    let ahead = s.update_hand_off.take();
    update_where(s, ids_param(p, "ids", update_files::CMD)?, None, None, ahead, &mut vec![])
}

/// Does an image read again for group `g` show its inks through the CMYK profile its file embeds?
/// Those are the group's objects and the ones outside the layer tree that show the same content
/// ([`install_with`]).
fn refreshed_image_uses_own_profile(d: &Document, g: &Group) -> bool {
    if g.ids.iter().any(|id| d.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Image(_)) && n.extras().embedded_profile)) {
        return true;
    }
    let nested = nested_ids(d, &g.ids);
    let also = g.showing();
    let mut own = false;
    d.visit_stored(|n, place| {
        own |= !place.in_layers() && n.extras().embedded_profile && picks_nested_image(n, &nested, Some(&also));
    });
    own
}

/// The path and the note of the file `read` again for group `g`, when an image of an RGB document
/// shows its inks through that file's CMYK profile and the profile can't convert. The images keep
/// that choice.
fn refreshed_profile_note<'a>(d: &Document, g: &Group, read: &'a Read) -> Option<(&'a str, String)> {
    if d.color_mode != ColorMode::Cmyk
        && let Read::Image((link, img)) = read
        && let Some(note) = fileio::unusable_profile_note(img)
        && refreshed_image_uses_own_profile(d, g)
    {
        Some((link.path.as_str(), note))
    } else {
        None
    }
}

/// Update Links in the active document of `s` for objects `ids` (default: the linked files that
/// changed or show their preview), or with `path`, for the placed documents of the file at `path`
/// whatever their status. The objects in symbols, graph designs, patterns and opacity masks that
/// show the same content are read again too, of the placed documents there only those with a link in
/// `matched` when it is given. The files that `ahead` holds are not read again. `unreadable` gets why
/// each file that is there could not be read ([`Updated::Unreadable`]).
fn update_where(
    s: &mut Session,
    ids: Option<Vec<NodeId>>,
    path: Option<&str>,
    matched: Option<Arc<StoredLinks>>,
    ahead: Option<UpdateRead>,
    unreadable: &mut Vec<String>,
) -> Result<Value> {
    let st = s.doc()?;
    let (mut reads, mut missing) = (vec![], vec![]);
    let mut warnings = vec![];
    let mut read_notes = LinkReadNotes::default();
    let mut image_reads = ImageReads::new();
    let _probes = ProbeReads::begin();
    let asked = ids.is_some() || path.is_some();
    let policies = fileio::ImagePolicies::of(&st.doc);
    let left_out = ahead.as_ref().map(UpdateRead::left_out).unwrap_or_default();
    let mut ahead = ahead.filter(|read| read.follows(st, &policies, ids.as_deref()));
    let included = |g: &Group| path.is_none_or(|p| g.document.is_some() && g.link.path == p);
    let places = match &mut ahead {
        Some(ahead) => ahead.take_places(),
        None => FilePlaces::find(&st.doc, ids.as_deref(), LinkBase::of(st), &included),
    };
    // The objects that already show their files as those are.
    let mut unchanged: Vec<Group> = vec![];
    for mut file in FileToUpdate::all(&st.doc, ids.as_deref(), &places, &policies, &included) {
        let updated = match ahead.as_mut().and_then(|ahead| ahead.take(&file)) {
            Some(updated) => updated,
            None => file.read(LinkBase::of(st), asked, &mut image_reads)?,
        };
        file.group.matched.clone_from(&matched);
        file.group.left_out.clone_from(&left_out);
        for (group, updated) in file.parts(updated.len()).into_iter().zip(updated) {
            match updated {
                Updated::Missing => missing.extend(ids_json(&group.ids)),
                Updated::Unreadable(why) => {
                    missing.extend(ids_json(&group.ids));
                    unreadable.push(why);
                }
                Updated::Unchanged => unchanged.push(group),
                Updated::Read(read) => reads.push((group, *read)),
                Updated::Refused(why) => warnings.push(why),
            }
        }
    }
    let updated: Vec<u64> = reads.iter().flat_map(|(g, _)| ids_json(&g.ids)).collect();
    // All the objects whose files were read, for a look that reads those files too meanwhile.
    let mut looked_at: BTreeSet<u64> = updated.iter().copied().chain(unchanged.iter().flat_map(|g| ids_json(&g.ids))).collect();
    if s.notes_newer_updates() {
        looked_at.extend(shown_elsewhere(&st.doc, reads.iter().map(|(g, _)| g).chain(&unchanged)));
    }
    warnings.extend(spot_swatch_notes(&st.doc, reads.iter().map(|(_, read)| read)));
    warnings.extend(file_notes(reads.iter().map(|(_, read)| read)));
    for note in reads.iter().flat_map(|(g, read)| new_document_notes(g.document.is_some(), read)) {
        if !warnings.contains(&note) {
            warnings.push(note);
        }
    }
    vectorcraft_doc::cancel::check()?;
    if !reads.is_empty() {
        let update = |d: &mut Document, _: &mut Selection| {
            editing_brush_art(d, |d| {
                let before = shown_files(d);
                for (g, read) in reads {
                    // What the reader noted of the profile is among the warnings already.
                    let left_out = if let Read::Image((_, img)) = &read { img.note.as_slice() } else { &[] };
                    let noted = refreshed_profile_note(d, &g, &read).filter(|(_, note)| fileio::keep_policy_note(note, left_out));
                    if let Some((path, note)) = noted {
                        read_notes.profiles.add(path, note);
                    }
                    if let Some((path, note)) = install_read(d, &g.ids, read, None, Some(&g))? {
                        read_notes.colors.add(&path, note.to_owned());
                    }
                }
                note_given(d, before, |_, _| true);
                Ok(())
            })
        };
        // The objects that show the files are often not selected.
        s.edit_with_unselected_geometry("Update Links", update, |()| updated.iter().copied().map(NodeId))?;
    }
    warnings.extend(read_notes.profiles.warnings());
    warnings.extend(read_notes.colors.warnings());
    clear_markers(s, &updated)?;
    s.note_newer_updates(looked_at.into_iter());
    let mut out = json!({ "updated": updated, "missing": missing });
    if !warnings.is_empty() {
        out["warnings"] = json!(warnings);
    }
    Ok(out)
}

/// `note` after the name of the file `link` names.
fn named_note(link: &LinkInfo, note: &str) -> String {
    let name = Path::new(&link.path).file_name().map_or_else(|| link.path.clone(), |n| n.to_string_lossy().into_owned());
    format!("{name}: {note}")
}

/// The notes of a placed document, and of the files placed in it, read without making a preview of
/// them, for want of memory ([`super::place::document::NO_PREVIEW_INKS`]), each after its file's
/// name, and those that name the files it links to that were left unread ([`says_left_unread`]).
fn no_preview_notes(read: &Read) -> Vec<String> {
    let Read::Document(link, src) = read else { return vec![] };
    let own = super::place::document::NO_PREVIEW_INKS;
    // The note of a file placed in the document has that file's name already.
    let named = |w: &String| if w == own { named_note(link, own) } else { w.clone() };
    src.warnings.iter().filter(|w| super::place::document::says_no_preview(w) || says_left_unread(w)).map(named).collect()
}

/// The notes of the images in `reads` that leave part of their file out ([`RasterImage::note`], a
/// `.pcraft` document read as its reduced preview) and of the placed documents no preview was
/// made of, those placed in them included ([`no_preview_notes`]), each after its file's name, once
/// per file.
fn file_notes<'a>(reads: impl Iterator<Item = &'a Read>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for read in reads {
        if let Read::Image((link, img)) = read {
            add_image_note(&mut out, link, img);
        }
        for note in no_preview_notes(read) {
            if !out.contains(&note) {
                out.push(note);
            }
        }
    }
    out
}

/// What of the EPS file isn't read when an image becomes a placed document, after the file's name.
/// [`file_notes`] has the rest.
fn new_document_notes(was_placed: bool, read: &Read) -> Vec<String> {
    let Read::Document(link, src) = read else { return vec![] };
    if was_placed {
        return vec![];
    }
    src.warnings.iter().filter(|w| !super::place::document::says_no_preview(w)).map(|w| named_note(link, w)).collect()
}

fn add_image_note(warnings: &mut Vec<String>, link: &LinkInfo, img: &RasterImage) {
    let Some(note) = &img.note else { return };
    let note = named_note(link, note);
    if !warnings.contains(&note) {
        warnings.push(note);
    }
}

/// The warnings for the spot plates of the DCS files in `reads` whose ink a swatch of `d` already
/// names in another color, or as a process color ([`super::place::dcs::swatch_notes`]), or that an
/// earlier file of `reads` adds as a spot swatch in another color, each once.
fn spot_swatch_notes<'a>(d: &Document, reads: impl Iterator<Item = &'a Read>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    // The spot swatches the reads add, in the order they are installed.
    let mut added: Vec<(String, [f32; 4])> = vec![];
    for read in reads {
        let Read::Image((_, img)) = read else { continue };
        let spots = img.blob.spot_plates();
        let mut notes = super::place::dcs::swatch_notes(d, &spots);
        for (name, cmyk) in spots.into_iter().filter(|(name, _)| d.swatch(name).is_none()) {
            match added.iter().find(|(n, _)| *n == name) {
                Some((_, first)) if first.iter().zip(cmyk).any(|(a, b)| (a - b).abs() >= 0.005) => {
                    notes.push(format!("the document's swatch `{name}` is kept: it is a different color"));
                }
                Some(_) => {}
                None => added.push((name, cmyk)),
            }
        }
        for note in notes {
            if !out.contains(&note) {
                out.push(note);
            }
        }
    }
    out
}

/// Which links `links.relink` points at the new file (the Replace choice of Relink).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    /// Each link its own file (`paths`).
    Each,
    /// The objects given or selected.
    Selected,
    /// Every stored object linked to the same file as one given or selected.
    All,
    /// The objects given or selected, then every other missing link whose file name is in the new
    /// file's folder.
    MissingInFolder,
}

impl Scope {
    fn from_id(id: &str) -> Option<Self> {
        match id {
            "each" => Some(Scope::Each),
            "selected" => Some(Scope::Selected),
            "all" => Some(Scope::All),
            "missingInFolder" => Some(Scope::MissingInFolder),
            _ => None,
        }
    }
}

/// The error for `scope` and `paths` given one without the other, or `paths` beside ids, path or
/// folder.
fn each_mismatch(cmd: &str) -> EngineError {
    bad(cmd, "scope each and paths go together: paths lists entries of ids and path, in place of ids, path and folder")
}

/// `links.relink {scope: "each", paths}`: each entry's ids with its absolute file, entries naming
/// one file merged. A malformed entry, an id in two entries or an empty list is an error.
fn each_paths(p: &Value, cmd: &str) -> Result<Vec<(Vec<NodeId>, String)>> {
    let entries = p.get("paths").and_then(Value::as_array).filter(|a| !a.is_empty()).ok_or_else(|| each_mismatch(cmd))?;
    let mut seen = BTreeSet::new();
    let mut out: Vec<(Vec<NodeId>, String)> = vec![];
    for (i, e) in entries.iter().enumerate() {
        let malformed = || bad(cmd, format!("paths entry {i} needs path and ids (object ids no other entry has)"));
        let path = e.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(malformed)?;
        let ids = e.get("ids").and_then(Value::as_array).filter(|a| !a.is_empty()).ok_or_else(malformed)?;
        let mut these = vec![];
        for v in ids {
            let id = v.as_u64().map(NodeId).filter(|id| seen.insert(*id)).ok_or_else(malformed)?;
            these.push(id);
        }
        let path = absolute_path(path);
        match out.iter_mut().find(|(_, p)| *p == path) {
            Some((ids, _)) => ids.extend(these),
            None => out.push((these, path)),
        }
    }
    Ok(out)
}

type PlateNames = BTreeMap<String, String>;
type RelinkImageGroups = BTreeMap<PlateNames, Vec<NodeId>>;

/// Adds to `warnings`, each once, the notes ([`new_document_notes`]) of the files in `reads` that
/// images of `d` show as placed documents from now on.
fn add_relinked_document_notes(warnings: &mut Vec<String>, d: &Document, reads: &[(Vec<NodeId>, Read)]) {
    let is_image = |id: &NodeId| matches!(stored(d, *id).map(|n| &n.kind), Some(NodeKind::Image(_)));
    for (_, read) in reads.iter().filter(|(ids, _)| ids.iter().any(is_image)) {
        for note in new_document_notes(false, read) {
            if !warnings.contains(&note) {
                warnings.push(note);
            }
        }
    }
}

/// The other stored objects of `doc`, looking from `base`, linked to the same files as `ids`, each once.
/// `there` tells whether a file is at a path. As in [`locate`], it is asked only about the [`places`] of
/// a link, so a link whose path is not followed and that has no file at another place counts as missing.
fn other_instances(doc: &Document, base: LinkBase, ids: &[NodeId], there: impl Fn(&str) -> bool) -> Vec<NodeId> {
    let mut files: BTreeMap<&str, BTreeMap<Option<String>, BTreeSet<Option<&str>>>> = BTreeMap::new();
    let mut found = Places::new();
    let mut find = |link: &LinkInfo| {
        found.entry((link.path.clone(), link.relative.clone())).or_insert_with(|| places(link, base).find(|path| there(path))).clone()
    };
    // A never-read source can have different stored paths when its file is still missing.
    let mut dropped = BTreeSet::new();
    for (link, key, _) in ids.iter().filter_map(|id| stored(doc, *id).and_then(linked)) {
        let source = unread_source(link, key);
        let place = find(link);
        dropped.extend(source.filter(|source| !source.is_empty() && place.is_none()));
        files.entry(&link.path).or_default().entry(place).or_default().insert(source);
    }
    let mut same_file = |link: &LinkInfo, key: &str| {
        let source = unread_source(link, key);
        source.is_some_and(|source| dropped.contains(source) && find(link).is_none())
            || files
                .get(link.path.as_str())
                .and_then(|places| places.get(&find(link)))
                .is_some_and(|sources| source.is_none() || sources.contains(&None) || sources.contains(&source))
    };
    let mut given: BTreeSet<NodeId> = ids.iter().copied().collect();
    let mut more = vec![];
    doc.visit_stored(|n, place| {
        if let Some((l, key, _)) = linked(n)
            && !doc.is_variant_art(place.root)
            && same_file(l, key)
            && n.id.0 != 0
            && given.insert(n.id)
        {
            more.push(n.id);
        }
    });
    more
}

/// How the new file takes the image's place this time (default: its Placement Options).
fn preserve_param(p: &Value, command: &str) -> Result<Option<Preserve>> {
    let Some(v) = recorded_text(p, "preserve", command)? else { return Ok(None) };
    let preserve = Preserve::from_id(v);
    preserve.map(Some).ok_or_else(|| bad(command, format!("preserve `{v}` is not transforms|bounds|fileDimensions|fit|fill")))
}

/// What `links.relink` does, decided before it reads a file.
struct RelinkPlan {
    preserve: Option<Preserve>,
    /// The folder the files are copied into, with copy.
    copy_to: Option<PathBuf>,
    /// The objects the call starts from, including those with no match in the folder.
    ids: Vec<NodeId>,
    /// The files to read, each with the objects that go to it.
    files: Vec<(Vec<NodeId>, String)>,
    /// The names of the files that aren't in the folder.
    not_found: Vec<String>,
    /// Whether each candidate path was found in the folder.
    folder_files: BTreeMap<String, bool>,
    /// Whether the files are the ones of the images' names in the folder that `folder` gives.
    by_folder: bool,
}

/// What `links.relink` with `p` does in the document of `st`, whose art is `doc` ([`with_brush_art`]).
/// Uses the folder results in `ahead` for paths it covers.
fn relink_plan(st: &crate::DocState, doc: &Document, p: &Value, ahead: Option<&RelinkRead>) -> Result<RelinkPlan> {
    const C: &str = "links.relink";
    let preserve = preserve_param(p, C)?;
    let scope = match p.get("scope").filter(|v| !v.is_null()) {
        None => Scope::Selected,
        Some(v) => v.as_str().and_then(Scope::from_id).ok_or_else(|| bad(C, format!("scope {v} is not each|selected|all|missingInFolder")))?,
    };
    // A null counts as left out.
    let text = |key: &str| if p[key].is_null() { Ok(None) } else { recorded_text(p, key, C) };
    let (path_param, folder_param) = (text("path")?, text("folder")?);
    match scope {
        Scope::Each if p.get("path").is_some() || folder_param.is_some() || p.get("ids").is_some() => return Err(each_mismatch(C)),
        Scope::Selected | Scope::All | Scope::MissingInFolder if p.get("paths").is_some() => return Err(each_mismatch(C)),
        Scope::MissingInFolder if folder_param.is_some() => {
            return Err(bad(C, "scope missingInFolder takes path: the folder of that file is searched for the other missing links"));
        }
        _ => {}
    }
    let each = if scope == Scope::Each { Some(each_paths(p, C)?) } else { None };
    // With copy: the saved document's folder, which the file is copied into.
    let copy_to = match (recorded_switch_or(p, "copy", false, C)?, path_param.is_some() || each.is_some()) {
        (false, _) => None,
        (true, false) => return Err(bad(C, "copy needs path: the file to copy into the document's folder")),
        (true, true) => {
            let doc = st.path.as_deref().map(absolute_path).ok_or_else(|| bad(C, "save the document first: copy puts the file in its folder"))?;
            // The document's path is not the client's: the error names it as the request may see it.
            let no_folder = || fileio::naming_in_error(bad(C, format!("{doc} has no folder")), &doc);
            Some(Path::new(&doc).parent().map(Path::to_path_buf).ok_or_else(no_folder)?)
        }
    };
    // An image or a placed document, with its link.
    let image = |id: &NodeId| {
        stored(doc, *id).and_then(|n| match &n.kind {
            NodeKind::Image(im) => Some(im.link.as_ref()),
            NodeKind::PlacedDocument(p) => Some(Some(&p.link)),
            _ => None,
        })
    };
    let mut ids: Vec<NodeId> = match (&each, ids_param(p, "ids", C)?) {
        (Some(each), _) => each.iter().flat_map(|(ids, _)| ids.iter().copied()).collect(),
        (None, Some(ids)) => ids,
        (None, None) => {
            let selected: Vec<NodeId> = st.selection.objects.iter().copied().filter(|id| image(id).is_some()).collect();
            match folder_param {
                Some(_) if selected.is_empty() => {
                    let groups = groups_by_file(&st.doc, None, LinkBase::of(st), |_| true);
                    groups.into_iter().filter(|g| probe(g, LinkBase::of(st)).0 == Status::Missing).flat_map(|g| g.ids).collect()
                }
                _ => selected,
            }
        }
    };
    if let Some(id) = ids.iter().find(|id| image(id).is_none()) {
        return Err(bad(C, format!("object {} is not an image or a linked file", id.0)));
    }
    if ids.is_empty() {
        return Err(bad(C, "select the images to relink, or pass ids"));
    }
    if scope == Scope::All {
        let more = other_instances(doc, LinkBase::of(st), &ids, |path| file_stamp(path).is_some());
        ids.extend(more);
    }
    if copy_to.is_some() && ids.iter().any(|id| matches!(stored(doc, *id).map(|n| &n.kind), Some(NodeKind::PlacedDocument(_)))) {
        return Err(bad(C, "copy takes images only: relink placed documents where their files are"));
    }
    let by_folder = folder_param.is_some() && path_param.is_none();
    let mut files: Vec<(Vec<NodeId>, String)> = vec![];
    let mut not_found = vec![];
    let mut folder_files = BTreeMap::new();
    let mut in_folder = |path: &str| {
        let look = || ahead.and_then(|read| read.folder_file(path)).unwrap_or_else(|| file_stamp(path).is_some());
        *folder_files.entry(path.to_owned()).or_insert_with(look)
    };
    match (each, path_param, folder_param) {
        (Some(each), _, _) => files = each,
        (None, Some(path), _) if scope == Scope::MissingInFolder => {
            let path = absolute_path(path);
            let given: BTreeSet<NodeId> = ids.iter().copied().collect();
            files.push((ids.clone(), path));
            missing_in_folder(st, &given, copy_to.is_some(), in_folder, &mut files, &mut not_found);
        }
        (None, Some(path), _) => files.push((ids.clone(), absolute_path(path))),
        (None, None, Some(dir)) => {
            // Each file found is checked again as it is read: a script may be allowed the file and not the folder.
            let roots = crate::file_access::current();
            roots.map_or(Ok(()), |roots| roots.check(dir, crate::file_access::Access::Read)).map_err(EngineError::Other)?;
            for &id in &ids {
                let Some(link) = image(&id).flatten() else { continue };
                let path = absolute_path(&Path::new(dir).join(link.name()).to_string_lossy());
                let found = in_folder(&path);
                match files.iter_mut().find(|(_, p)| *p == path) {
                    Some((ids, _)) => ids.push(id),
                    None if found => files.push((vec![id], path)),
                    None => not_found.push(link.name().to_string()),
                }
            }
        }
        (None, None, None) => return Err(bad(C, "give path (a file) or folder")),
    }
    Ok(RelinkPlan { preserve, copy_to, ids, files, not_found, folder_files, by_folder })
}

fn relink(s: &mut Session, p: &Value) -> Result<Value> {
    // What was read ahead stays for the other calls of the same operation.
    let ahead = s.relink_hand_off.take();
    let done = relink_with(s, p, ahead.as_ref());
    s.relink_hand_off = ahead;
    done
}

/// `links.relink` with `p`, which reads the files that `ahead` does not hold.
fn relink_with(s: &mut Session, p: &Value, ahead: Option<&RelinkRead>) -> Result<Value> {
    const C: &str = "links.relink";
    let st = s.doc()?;
    let doc = with_brush_art(&st.doc);
    let RelinkPlan { preserve, copy_to, files, mut not_found, .. } = relink_plan(st, &doc, p, ahead)?;
    // Every file is read and checked before any is copied. The policies say how a linked
    // image makes its colors from its file's pixels, and which profile its inks show through.
    let policies = fileio::ImagePolicies::of(&st.doc);
    let ahead = ahead.filter(|read| read.follows(&policies));
    let mut profile_notes = ProfileNotes::default();
    let mut checked = vec![];
    for (ids, path) in files {
        let target = RelinkTarget::new(&doc, &ids, &path, copy_to.is_some(), s.image_only.get().is_some());
        let read = ahead.and_then(|ahead| ahead.file(&target)).unwrap_or_else(|| target.read(&policies));
        let report = |failed: RelinkFailure| {
            if failed.not_an_image && s.image_only.get().is_some() {
                s.image_only.set(Some(false));
            }
            failed.error
        };
        let mut file = read.map_err(report)?;
        // Images show an image file, and an EPS file as documents; placed documents each show their
        // artboard or page of a document.
        let uses = target.uses(&doc, &ids, &file);
        file.check_image(&uses.images).map_err(report)?;
        let mut sources = vec![];
        for (page, ids) in uses.documents {
            let source = file.page(&page).cloned().ok_or_else(|| bad(C, format!("{path}: page {} was not read", page.0)))?;
            sources.push((page.0, ids, source.map_err(|failed| failed.error)?));
        }
        let image_reads = file.take_images(uses.images)?;
        let RelinkFile { link, bytes, profile_note, .. } = file;
        if !image_reads.is_empty()
            && let Some(note) = profile_note
        {
            profile_notes.add(&path, note);
        }
        checked.push((path, link, bytes.filter(|_| copy_to.is_some()), image_reads, sources));
    }
    let mut reads = vec![];
    let (mut copied, mut kept): (Vec<Value>, Vec<Value>) = (vec![], vec![]);
    for (path, link, bytes, images, sources) in checked {
        let link = match (&copy_to, bytes) {
            (Some(dir), Some(bytes)) => {
                let (to, new) = copy_or_remove(&path, &bytes, dir, &copied)?;
                let link = link_info(&to, &bytes);
                let pair = json!({ "from": path, "to": to });
                if new {
                    copied.push(pair)
                } else {
                    kept.push(pair)
                }
                link
            }
            _ => link,
        };
        for (ids, (mapped, img)) in images {
            let link = LinkInfo { plate_names: mapped.plate_names, absent_plates: mapped.absent_plates, pixels: mapped.pixels, ..link.clone() };
            reads.push((ids, Read::Image((link, img))));
        }
        for (page, ids, src) in sources {
            reads.push((ids, Read::Document(LinkInfo { page: Some(page), ..link.clone() }, src)));
        }
    }
    let relinked: Vec<u64> = reads.iter().flat_map(|(ids, _)| ids_json(ids)).collect();
    let unpreserved = preserve.and_then(|_| unpreserved_note(&doc, &reads));
    let refused_colors = refused_color_notes(&doc, reads.iter().map(|(ids, read)| (ids.as_slice(), read)));
    let mut warnings = spot_swatch_notes(&s.doc()?.doc, reads.iter().map(|(_, read)| read));
    warnings.extend(file_notes(reads.iter().map(|(_, read)| read)));
    add_relinked_document_notes(&mut warnings, &doc, &reads);
    drop(doc);
    warnings.extend(profile_notes.warnings());
    warnings.extend(unpreserved);
    warnings.extend(refused_colors);
    if !reads.is_empty() {
        let install = |d: &mut Document, _: &mut Selection| {
            editing_brush_art(d, |d| {
                let before = shown_files(d);
                reads.into_iter().try_for_each(|(ids, read)| install_read(d, &ids, read, preserve, None).map(|_| ()))?;
                note_given(d, before, |_, _| false);
                Ok(())
            })
        };
        s.edit_with_unselected_geometry("Relink", install, |()| relinked.iter().copied().map(NodeId)).inspect_err(|_| remove_copies(&copied))?;
    }
    not_found.sort();
    not_found.dedup();
    clear_markers(s, &relinked)?;
    s.note_newer_updates(relinked.iter().copied());
    let mut out = json!({ "relinked": relinked, "notFound": not_found });
    if !warnings.is_empty() {
        out["warnings"] = json!(warnings);
    }
    if copy_to.is_some() {
        // The copies are in the document's folder, which the client did not give.
        for pair in copied.iter_mut().chain(kept.iter_mut()) {
            if let Some(to) = pair.get("to").and_then(Value::as_str).map(str::to_string) {
                pair["to"] = json!(fileio::shown_path(&to));
            }
        }
        out["copied"] = json!(copied);
        out["kept"] = json!(kept);
    }
    Ok(out)
}

/// The warning that Relink's `preserve` was not applied to the images of `reads` changed by
/// Perspective Distort or Free Distort, which keep their corners, naming them; `None` when there
/// are none.
fn unpreserved_note(doc: &Document, reads: &[(Vec<NodeId>, Read)]) -> Option<String> {
    let ids: Vec<String> = reads
        .iter()
        .filter(|(_, read)| matches!(read, Read::Image(_)))
        .flat_map(|(ids, _)| ids)
        .filter(|id| stored(doc, **id).is_some_and(Node::is_distorted_image))
        .map(|id| id.0.to_string())
        .collect();
    match ids.as_slice() {
        [] => None,
        [id] => Some(format!("preserve was not applied to image {id}: an image changed by Perspective Distort or Free Distort keeps its corners")),
        _ => {
            let ids = ids.join(", ");
            Some(format!("preserve was not applied to images {ids}: an image changed by Perspective Distort or Free Distort keeps its corners"))
        }
    }
}

/// `links.relink {scope: "missingInFolder"}`: the other missing links of `st` (not `given`; only
/// images when `images_only`, as copy takes), each added to `files` with the file of its name in
/// the folder of the first file there; names not there, as `in_folder` tells of a path, go to
/// `not_found`.
fn missing_in_folder(
    st: &crate::DocState,
    given: &BTreeSet<NodeId>,
    images_only: bool,
    mut in_folder: impl FnMut(&str) -> bool,
    files: &mut Vec<(Vec<NodeId>, String)>,
    not_found: &mut Vec<String>,
) {
    let Some(dir) = files.first().and_then(|(_, p)| Path::new(p).parent()).map(Path::to_path_buf) else { return };
    for g in groups_by_file(&st.doc, None, LinkBase::of(st), |_| true).into_iter().filter(|g| !(images_only && g.document.is_some())) {
        let rest: Vec<NodeId> = g.ids.iter().copied().filter(|id| !given.contains(id)).collect();
        if rest.is_empty() || probe(&g, LinkBase::of(st)).0 != Status::Missing {
            continue;
        }
        let found = absolute_path(&dir.join(g.link.name()).to_string_lossy());
        match files.iter_mut().find(|(_, p)| *p == found) {
            Some((ids, _)) => ids.extend(rest),
            None if in_folder(&found) => files.push((rest, found)),
            None => not_found.push(g.link.name().to_string()),
        }
    }
}

/// [`copy_into_folder`]; when it fails, the copies `copied` (`{from, to}`) the same call made
/// before are removed, since nothing is relinked.
fn copy_or_remove(from: &str, bytes: &[u8], dir: &Path, copied: &[Value]) -> Result<(String, bool)> {
    copy_into_folder(from, bytes, dir).inspect_err(|_| remove_copies(copied))
}

/// Removes the copies `copied` (`{from, to}`) that a `links.relink {copy}` made and then failed.
fn remove_copies(copied: &[Value]) {
    for to in copied.iter().filter_map(|pair| pair.get("to").and_then(Value::as_str)) {
        let _ = std::fs::remove_file(to);
    }
}

/// `links.relink {copy}`: put the file at `from` (`bytes`, as just read) into the folder `dir`,
/// never replacing a file there ([`fileio::copy_new`]) → where it is now, and whether it was
/// copied (`false`: a file there with the same contents, of its name or a numbered one, is used).
#[cfg(not(target_arch = "wasm32"))]
fn copy_into_folder(from: &str, bytes: &[u8], dir: &Path) -> Result<(String, bool)> {
    use std::io::Write as _;
    use vectorcraft_doc::source::Source as FileSource;
    let source = Path::new(from);
    let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // Each name it takes is checked against the automation roots in force. The folder is the
    // document's, so a refusal names it and the file as the request may see them.
    let create = |to: &Path| {
        let to_text = to.to_string_lossy();
        crate::file_access::check_write(&to_text).map_err(|e| {
            let e = fileio::naming_in_error(EngineError::Other(e), &to_text);
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, e.to_string())
        })?;
        fileio::write_new_file_with(&to.to_string_lossy(), |f| f.write_all(bytes))
    };
    // A file there that automation may not read isn't taken for the same file.
    let same = |to: &Path, m: &std::fs::Metadata| {
        m.len() == bytes.len() as u64 && fileio::same_contents(&to.to_string_lossy(), FileSource::Borrowed(bytes)).unwrap_or(false)
    };
    // A name is looked up when it or the folder may be written or read. Reading is enough: the same file
    // there is used, which writes nothing.
    let may_look = |to: &Path| {
        [dir, to]
            .into_iter()
            .map(Path::to_string_lossy)
            .any(|path| crate::file_access::check_write_unguarded(&path).is_ok() || crate::file_access::check_read(&path).is_ok())
    };
    match fileio::copy_new(source, dir, may_look, create, same) {
        Ok(Some(fileio::Placed::Copied(to))) => Ok((to.to_string_lossy().into_owned(), true)),
        Ok(Some(fileio::Placed::Kept(to))) => Ok((to.to_string_lossy().into_owned(), false)),
        Ok(None) => Err(EngineError::Other(format!("every numbered name for {name} is taken in the document's folder"))),
        Err(e) => {
            let dir = dir.to_string_lossy();
            Err(fileio::naming_in_error(EngineError::Other(format!("{dir}: {e}")), &dir))
        }
    }
}

/// The web has no file system: nothing is copied.
#[cfg(target_arch = "wasm32")]
fn copy_into_folder(_: &str, _: &[u8], _: &Path) -> Result<(String, bool)> {
    Err(bad("links.relink", "copying a file isn't available on the web"))
}

// ---------- the Links panel ----------

/// Image object `id` of `d`, wherever it is stored.
fn image_of(d: &Document, id: NodeId) -> Option<&ImageObject> {
    match &stored(d, id)?.kind {
        NodeKind::Image(im) => Some(im),
        _ => None,
    }
}

/// The selected image objects of `st` that `keep` accepts.
fn selected_images(st: &crate::DocState, keep: impl Fn(&ImageObject) -> bool) -> Vec<NodeId> {
    st.selection.objects.iter().copied().filter(|id| image_of(&st.doc, *id).is_some_and(&keep)).collect()
}

/// `id` (looked up in `doc`, the document of `st` as [`with_brush_art`] gives it), else the first
/// selected image.
fn image_param(st: &crate::DocState, doc: &Document, p: &Value, cmd: &str) -> Result<NodeId> {
    let id = object_param(p, "id", cmd)?
        .or_else(|| selected_images(st, |_| true).first().copied())
        .ok_or_else(|| bad(cmd, "select an image, or pass id"))?;
    match image_of(doc, id) {
        Some(_) => Ok(id),
        None if stored(doc, id).is_none() => Err(crate::EngineError::NoNode(id)),
        None => Err(bad(cmd, format!("object {} is not an image", id.0))),
    }
}

/// The Placement Options of image or placed document `n`.
fn placement_mut(n: &mut Node) -> Option<&mut PlacementOptions> {
    match &mut n.kind {
        NodeKind::Image(im) => Some(&mut im.placement),
        NodeKind::PlacedDocument(p) => Some(&mut p.placement),
        _ => None,
    }
}

/// The Placement Options of image or placed document `id` of `d`, wherever it is stored.
fn placement_of(d: &Document, id: NodeId) -> Option<PlacementOptions> {
    match &stored(d, id)?.kind {
        NodeKind::Image(im) => Some(im.placement),
        NodeKind::PlacedDocument(p) => Some(p.placement),
        _ => None,
    }
}

/// `id` (looked up in `doc`, the document of `st` as [`with_brush_art`] gives it), else the first
/// selected image or placed document.
fn linked_param(st: &crate::DocState, doc: &Document, p: &Value, cmd: &str) -> Result<NodeId> {
    let first = || st.selection.objects.iter().copied().find(|id| placement_of(doc, *id).is_some());
    let id = object_param(p, "id", cmd)?.or_else(first).ok_or_else(|| bad(cmd, "select an image, or pass id"))?;
    match placement_of(doc, id) {
        Some(_) => Ok(id),
        None if stored(doc, id).is_none() => Err(crate::EngineError::NoNode(id)),
        None => Err(bad(cmd, format!("object {} is not an image or a linked file", id.0))),
    }
}

/// Per linked image or placed document of `st`, wherever it is stored (its copies in the art of symbol
/// variants too): its file's status, where it was found when away from its path, and whether the image
/// or placed document shows its preview (each file probed once).
pub(crate) fn statuses(st: &crate::DocState) -> BTreeMap<NodeId, (Status, Option<String>, bool)> {
    document_statuses(&st.doc, LinkBase::of(st), None, &mut BTreeSet::new())
}

/// [`statuses`] of the linked files of `doc` (a document looking from `base`), with `scanned` and `uncompared`
/// as [`shown_status`] takes them.
pub(super) fn document_statuses(
    doc: &Document,
    base: LinkBase<'_>,
    scanned: Option<Scanned<'_>>,
    uncompared: &mut BTreeSet<NodeId>,
) -> BTreeMap<NodeId, (Status, Option<String>, bool)> {
    let mut out = BTreeMap::new();
    for g in groups_by_file(doc, None, base, |_| true).iter().filter(|g| g.drawn_ids().next().is_some()) {
        let (status, found) = shown_status(doc, g, base, scanned, uncompared);
        let found = found.map(|f| f.path).filter(|p| *p != g.link.path);
        let preview = previewing(doc, &g.key);
        out.extend(g.drawn_ids().map(|id| (id, (status, found.clone(), preview))));
    }
    out
}

/// The objects of `doc` whose linked files have never been read ([`is_unread`]).
pub(super) fn unread_links(doc: &Document) -> BTreeSet<NodeId> {
    let groups = groups(doc, None);
    groups.iter().filter(|g| is_unread(doc, &g.link, &g.key, g.document.is_some())).flat_map(Group::drawn_ids).collect()
}

/// A linked separated image with fingerprints for some of its external plates.
#[derive(PartialEq)]
pub(crate) struct PlateLink {
    pub(crate) ids: Vec<NodeId>,
    pub(crate) link: LinkInfo,
    pub(crate) files: Vec<vectorcraft_doc::separated::PlateFile>,
}

/// The link fields that determine a content check. An unrelated document edit leaves these equal.
pub(crate) fn plate_links(doc: &Document) -> Vec<PlateLink> {
    groups_by_relative(doc, None)
        .into_iter()
        .filter(|g| g.drawn_ids().next().is_some() && g.plate_files.iter().any(|file| file.hash.is_some()))
        .map(|g| PlateLink { ids: g.drawn_ids().collect(), link: g.link, files: g.plate_files })
        .collect()
}

/// The plate bytes to check, counting a list again only when it differs from the last list
/// checked beside the same main file.
pub(crate) fn plate_bytes(links: &[PlateLink], base: LinkBase) -> u64 {
    let mut compared = BTreeMap::new();
    let mut bytes = 0u64;
    for g in links {
        let Some(main) = located_path(&g.link, base) else { continue };
        let files = g.files.as_slice();
        if compared.insert(main, files) == Some(files) {
            continue;
        }
        for file in files.iter().filter(|file| file.hash.is_some()) {
            bytes = bytes.saturating_add(file.size);
        }
    }
    bytes
}

#[derive(Clone, Default)]
pub(crate) struct PlateChecks {
    pub(crate) changed: BTreeSet<NodeId>,
    pub(crate) pending: BTreeSet<NodeId>,
}

/// Check external plate contents. The background worker can carry successful hashes through a retry.
pub(crate) fn check_plate_links(links: &[PlateLink], base: LinkBase, mut fingerprints: Option<&mut PlateFingerprints>) -> PlateChecks {
    let mut checks = PlateChecks::default();
    // The plates compared beside each file found: links with other relative paths can find one file.
    let mut compared: BTreeMap<String, (&[PlateFile], PlateComparison)> = BTreeMap::new();
    for g in links {
        let comparison = located_path(&g.link, base).map_or(PlateComparison::CouldNotRead, |main| match compared.get(&main) {
            Some((files, known)) if *files == g.files.as_slice() => *known,
            _ => {
                let comparison = compare_plate_files_with(&g.files, &main, true, fingerprints.as_deref_mut());
                compared.insert(main, (g.files.as_slice(), comparison));
                comparison
            }
        });
        match comparison {
            PlateComparison::Changed => checks.changed.extend(g.ids.iter().copied()),
            PlateComparison::CouldNotRead => checks.pending.extend(g.ids.iter().copied()),
            PlateComparison::Unchanged => {}
        }
    }
    checks
}

/// Missing placed objects, using the same file resolution as the Links panel. Hidden ones are
/// included: [`crate::DocState::marked_missing_links`] leaves out what is hidden when it is drawn, so
/// artwork shown later is marked without another scan. Also used on the link watch worker, away
/// from the UI thread.
pub(crate) fn missing_markers(doc: &Document, base: LinkBase) -> Vec<NodeId> {
    groups_by_file(doc, None, base, |_| true).iter().filter(|g| !g.ids.is_empty() && missing(g, base)).flat_map(|g| g.ids.iter().copied()).collect()
}

fn show_missing_links(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc_mut()?;
    let on = super::switch_or(p, "on", !st.show_missing_links, "view.showMissingLinks")?;
    // Never probes files here: a changed linked file is read in full to tell whether it still
    // matches, which would hold up the caller (the desktop UI thread) on a large or slow file.
    // Turning the overlay on leaves its markers unscanned; the link watch worker scans them
    // at once ([`Session::missing_link_scan_due`]) and the canvas repaints from its result.
    // `links.marked` stays the explicit, synchronous inspection. The web build has no worker
    // and no files to read: its app marks them in place ([`Session::mark_missing_links_in_place`]).
    if !on || !st.show_missing_links {
        st.missing_link_markers = None;
    }
    st.show_missing_links = on;
    Ok(json!({"on": on}))
}

fn marked(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc_mut()?;
    let ids = if st.show_missing_links { missing_markers(&st.doc, LinkBase::of(st)) } else { vec![] };
    let images: Vec<Value> = ids
        .iter()
        .filter(|id| st.doc.is_visible(**id))
        .filter_map(|id| {
            let b = st.doc.node(*id)?.geometric_bounds()?;
            Some(json!({"id": id.0, "bounds": [b.x0, b.y0, b.x1, b.y1]}))
        })
        .collect();
    // The canvas draws the markers the link watch finds with the read roots the document was
    // opened with ([`Session::start_link_scan`]). An answer found with other read roots stays the
    // caller's, as is one found by a script command, whose file-read gate the link watch does
    // not have.
    let same_roots = !crate::file_access::in_script_command()
        && match (crate::file_access::current(), &st.opened_by) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(&a, b) || a.same_reads(b),
            _ => false,
        };
    if same_roots {
        st.missing_link_markers = Some((st.doc.clone(), ids));
    }
    Ok(json!({"on": st.show_missing_links, "images": images}))
}

/// Successful repair clears its decoration even when the file's metadata is unchanged.
fn clear_markers(s: &mut Session, repaired: &[u64]) -> Result<()> {
    if !repaired.is_empty()
        && let Some((_, ids)) = &mut s.doc_mut()?.missing_link_markers
    {
        let repaired: std::collections::HashSet<_> = repaired.iter().copied().collect();
        ids.retain(|id| !repaired.contains(&id.0));
    }
    Ok(())
}

/// The format of the file image `im` of `d` shows: its link's extension, else its pixels' type.
fn format_label(d: &Document, im: &ImageObject) -> &'static str {
    if im.link.is_some() && d.images.get(&im.key).is_some_and(|b| b.is_separated() && !b.is_psd_separated()) {
        return "DCS";
    }
    im.link
        .as_ref()
        .and_then(|l| fileio::format_for_name(l.name()).or_else(|| fileio::readable_format_for_name(l.name())))
        .or_else(|| d.images.get(&im.key).and_then(|b| fileio::FORMATS.iter().find(|f| f.raster && f.mime == b.mime)))
        .map_or("Image", |f| f.label)
}

/// A placed document's `links.list` fields (of `d`): `format` (`VectorCraft`, the PDF or `.ai`
/// file's format, or for an EPS or PostScript file `EPS` or `PostScript`), `document: true` and its
/// artboard's or page's size (`pageWidth`, `pageHeight`, pt) instead of pixels. A PostScript `.ai`
/// is told by its stored bytes or, when a save kept only its preview, by its key.
fn document_row(d: &Document, p: &PlacedDocument) -> Value {
    use super::place::document::{POSTSCRIPT, is_postscript_ai_key};
    let postscript = d.images.get(&p.key).is_some_and(|b| b.mime == POSTSCRIPT) || is_postscript_ai_key(&p.key);
    let format = match fileio::format_for_name(p.link.name()) {
        Some(f) if matches!(f.id, "eps" | "ps") => f.label,
        _ if postscript => "PostScript",
        Some(f) if matches!(f.id, "pdf" | "ai" | "ait") => f.label,
        _ => "VectorCraft",
    };
    json!({ "format": format, "document": true, "pageWidth": p.width, "pageHeight": p.height })
}

/// The size in bytes of the file that link `l` (of `st`) names, as Link Info shows it: the file's
/// size now, else the size the document keeps of it when the caller may see its path.
fn link_file_size(st: &crate::DocState, l: &LinkInfo) -> Option<u64> {
    let doc_path = LinkBase::of(st).doc;
    let kept = l.size.filter(|_| path_shown(&l.path, doc_path));
    let roots = crate::file_access::current().or_else(|| st.opened_by.clone());
    let now = crate::file_access::confine(roots.as_ref(), || fileio::document_path(&l.path, doc_path).ok().as_deref().and_then(file_stamp));
    now.map(|s| s.0).or(kept)
}

/// Sort rank of a `links.list` status: missing, modified, ok, embedded.
fn status_rank(status: &str) -> usize {
    ["missing", "modified", "ok", "embedded"].iter().position(|s| *s == status).unwrap_or(4)
}

/// The DCS images in the layers of `d` that are transparent (themselves, or a group or layer that
/// holds them) or overlap an object that is, as Show DCS Transparency Interactions marks them.
fn dcs_transparency(d: &Document) -> BTreeSet<NodeId> {
    /// Each visible DCS image's id, bounds and whether it is transparent, and the bounds of each
    /// other visible object with its own transparency; bounds are cut to `clip`, the box that the
    /// clipping paths of the clip groups and layers holding the object clip to ([`Node::clip_box`]).
    fn walk(d: &Document, n: &Node, held: bool, clip: Option<Rect>, images: &mut Vec<(NodeId, Rect, bool)>, see_through: &mut Vec<Rect>) {
        if !n.visible {
            return;
        }
        let own = n.shows_own_transparency();
        // The part of the object that shows through `clip`; none when it is clipped away.
        let shown = n.geometric_bounds().and_then(|b| match clip {
            Some(c) => Some(c.intersect(b)).filter(|i| i.area() > 0.0),
            None => Some(b),
        });
        match &n.kind {
            NodeKind::Image(im) if d.images.get(&im.key).is_some_and(|b| b.is_separated() && !b.is_psd_separated()) => {
                if let Some(b) = shown {
                    images.push((n.id, b, held || own));
                    // A transparent DCS image is an object with its own transparency for the
                    // others it overlaps.
                    if own {
                        see_through.push(b);
                    }
                }
            }
            _ if own => see_through.extend(shown),
            _ => {}
        }
        let Some(children) = n.children() else { return };
        // A clip group's or clipping layer's clipping path clips its other members, and hides them
        // all when nothing in it clips.
        let clip = if n.clips() {
            let Some(c) = n.clipping_path().and_then(|c| c.clip_box(None)) else { return };
            Some(clip.map_or(c, |o| o.intersect(c)))
        } else {
            clip
        };
        for c in children {
            walk(d, c, held || own, clip, images, see_through);
        }
    }
    let (mut images, mut see_through) = (vec![], vec![]);
    for l in &d.layers {
        walk(d, l, false, None, &mut images, &mut see_through);
    }
    images
        .into_iter()
        .filter(|(_, b, transparent)| *transparent || see_through.iter().any(|t| t.intersect(*b).area() > 0.0))
        .map(|(id, ..)| id)
        .collect()
}

fn list(s: &mut Session, p: &Value) -> Result<Value> {
    list_scanned(s, p, None)
}

fn list_scanned(s: &Session, p: &Value, scanned: Option<Scanned>) -> Result<Value> {
    const C: &str = "links.list";
    let st = s.doc()?;
    let show = recorded_text(p, "show", C)?.unwrap_or("all");
    if !matches!(show, "all" | "missing" | "modified" | "embedded") {
        return Err(bad(C, format!("show `{show}`: all, missing, modified or embedded")));
    }
    let sort = recorded_text(p, "sort", C)?;
    if let Some(x) = sort.filter(|x| !matches!(*x, "name" | "kind" | "status" | "size")) {
        return Err(bad(C, format!("sort `{x}`: name, kind, status or size")));
    }
    let interactions = if switch_or(p, "dcsTransparency", false, C)? { dcs_transparency(&st.doc) } else { BTreeSet::new() };
    let statuses = document_statuses(&st.doc, LinkBase::of(st), scanned, &mut BTreeSet::new());
    // The file size of each listed row's link, read only to sort by size.
    let mut sizes: BTreeMap<u64, u64> = BTreeMap::new();
    // The layer tree's objects, top first as the Layers panel lists them, then the others in the
    // order they are stored (opacity-mask art, symbols, graph designs, patterns, the art of the
    // stored brushes), each once. The art of a symbol variant is its base symbol's.
    let doc = with_brush_art(&st.doc);
    let (mut objects, mut nested) = (vec![], vec![]);
    let mut seen = std::collections::HashSet::new();
    doc.visit_stored(|n, place| {
        let listed = matches!(n.kind, NodeKind::Image(_) | NodeKind::PlacedDocument(_)) && n.id.0 != 0 && !doc.is_variant_art(place.root);
        if listed && seen.insert(n.id) {
            if place.in_layers() { objects.push((n, place)) } else { nested.push((n, place)) }
        }
    });
    objects.reverse();
    objects.extend(nested);
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut rows = vec![];
    for (n, place) in objects {
        let (status, found, preview) = match statuses.get(&n.id) {
            Some((s, f, p)) => (s.as_str(), f.as_deref(), *p),
            None => ("embedded", None, false),
        };
        *counts.entry(status).or_default() += 1;
        if show != "all" && show != status {
            continue;
        }
        let (link, mut row) = match &n.kind {
            NodeKind::Image(im) => {
                let mut row = json!({ "format": format_label(&st.doc, im), "pixelWidth": im.width, "pixelHeight": im.height });
                // Only an image that could be past the decode allowance (at 16 bytes a pixel, the
                // most a decoder gives) has its header read for this.
                let large = im.width as u64 * im.height as u64 > fileio::MAX_RASTER_ALLOC / 16;
                if let Some(note) = st.doc.images.get(&im.key).filter(|_| large).and_then(|b| fileio::size_note(&b.bytes)) {
                    row["note"] = json!(note);
                }
                (im.link.as_ref(), row)
            }
            NodeKind::PlacedDocument(p) => (Some(&p.link), document_row(&doc, p)),
            _ => continue,
        };
        let name = link.map_or_else(|| n.display_name(), |l| l.name().to_string());
        if let Some(o) = row.as_object_mut() {
            o.insert("id".into(), json!(n.id.0));
            o.insert("name".into(), json!(name));
            o.insert("linked".into(), json!(link.is_some()));
            o.insert("status".into(), json!(status));
        }
        let doc_path = LinkBase::of(st).doc;
        if let Some(l) = link {
            if sort == Some("size")
                && let Some(size) = link_file_size(st, l)
            {
                sizes.insert(n.id.0, size);
            }
            note_path(&mut row, "path", &l.path, doc_path);
            if let Some(page) = l.page {
                row["page"] = json!(page);
            }
        }
        if let Some(f) = found {
            note_path(&mut row, "found", f, doc_path);
        }
        if preview {
            row["preview"] = json!(true);
        }
        if let Some(owner) = owner_json(&doc, place) {
            row["owner"] = owner;
        }
        if interactions.contains(&n.id) {
            row["dcsTransparency"] = json!(true);
        }
        rows.push(row);
    }
    let text = |r: &Value, k: &str| r[k].as_str().unwrap_or_default().to_lowercase();
    match sort {
        Some("name") => rows.sort_by_cached_key(|r| text(r, "name")),
        Some("kind") => rows.sort_by_cached_key(|r| (text(r, "format"), text(r, "name"))),
        Some("status") => rows.sort_by_cached_key(|r| (status_rank(r["status"].as_str().unwrap_or_default()), text(r, "name"))),
        // Smallest file first; rows without a file size (embedded images, a missing file whose
        // size the document does not keep) come last; equal sizes by name.
        Some("size") => rows.sort_by_cached_key(|r| {
            let size = r["id"].as_u64().and_then(|id| sizes.get(&id).copied());
            (size.is_none(), size.unwrap_or(0), text(r, "name"))
        }),
        _ => {}
    }
    let count = |k: &str| counts.get(k).copied().unwrap_or(0);
    Ok(json!({ "links": rows, "missing": count("missing"), "modified": count("modified"), "embedded": count("embedded") }))
}

fn go_to(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let doc = with_brush_art(&st.doc);
    let id = linked_param(st, &doc, p, "links.goTo")?;
    // An object in mask art, a definition or a stored brush's art has no place of its own on the
    // canvas: the selection is cleared, and the reply names what holds it.
    let owner = doc.stored_node(id).and_then(|(_, place)| owner_json(&doc, place));
    drop(doc);
    if let Some(owner) = owner {
        s.select(|_, sel| sel.set([]))?;
        return Ok(json!({ "id": id.0, "onCanvas": false, "owner": owner }));
    }
    let b = st.doc.node(id).and_then(Node::geometric_bounds).unwrap_or_default();
    s.select(|_, sel| sel.set([id]))?;
    Ok(json!({ "id": id.0, "bounds": [b.x0, b.y0, b.x1, b.y1], "onCanvas": true }))
}

const EMBED: &str = "links.embed";

/// The images of a `links.embed` that reads some of them from a file or converts them, with what reads
/// and converts them on any thread ahead of the command ([`Session::prepare_embed`]).
pub struct EmbedJob {
    /// Every object the command embeds, in order.
    ids: Vec<NodeId>,
    /// The linked ones, with the files they link to.
    links: EmbedLinks,
    name: String,
    shown: EmbedShown,
    policies: fileio::ImagePolicies,
}

/// What the linked images of an embed show in their document ([`EmbedRead::shown_in`]).
pub struct EmbedShown {
    /// The images the document shows with their own pixels, also those the policies leave as they
    /// are: they can change before the images are embedded.
    images: Vec<RasterImage>,
    /// The links of the images that show their preview.
    files: Vec<Group>,
    /// The files of the document its links are looked for from ([`LinkBase::of_files`]).
    path: Option<String>,
    links_from: Option<String>,
}

impl EmbedShown {
    /// What the objects of `groups` show in the document of `st`, whose art is `doc`
    /// ([`with_brush_art`]).
    fn of(st: &crate::DocState, doc: &Document, groups: Vec<Group>) -> Self {
        let (mut images, mut files) = (BTreeMap::new(), vec![]);
        for g in groups {
            if previewing(&st.doc, &g.key) {
                files.push(g);
            } else if !images.contains_key(&g.key)
                && let Some(img) = shown_image(&st.doc, doc, &g)
            {
                images.insert(g.key, img);
            }
        }
        Self { images: images.into_values().collect(), files, path: st.path.clone(), links_from: st.links_from.clone() }
    }
}

/// The file that `n` links to and what it shows of it.
fn shown_file(n: &Node) -> Option<ShownFile> {
    let (link, key, _) = linked(n)?;
    Some(ShownFile { path: link.path.clone(), hash: link.hash.clone(), key: key.to_owned() })
}

/// Are `a` and `b` files at the same path, which can be spelled differently?
fn same_file_path(a: &ShownFile, b: &ShownFile) -> bool {
    super::findfiles::same_path(Path::new(&a.path), Path::new(&b.path))
}

/// Are `a` and `b` files at the same path with the same content?
fn same_file(a: &ShownFile, b: &ShownFile) -> bool {
    same_file_path(a, b) && if a.hash.is_some() && b.hash.is_some() { a.hash == b.hash } else { a.key == b.key }
}

/// Every linked object of `d`, wherever it is stored, with the file it links to. An id that several
/// objects have gives the first one's, as [`stored`] finds it.
pub(crate) fn shown_files(d: &Document) -> BTreeMap<NodeId, ShownFile> {
    let mut files = BTreeMap::new();
    with_brush_art(d).visit_stored(|n, _| {
        if let Some(file) = shown_file(n) {
            files.entry(n.id).or_insert(file);
        }
    });
    files
}

/// After an edit of `d` changed the files of the links it had `before` ([`shown_files`]), notes
/// which links are new ([`Document::link_given`]): each one that has another file now, unless `again`
/// says that the edit read its first file again as the second.
pub(crate) fn note_given(d: &mut Document, mut before: BTreeMap<NodeId, ShownFile>, again: impl Fn(&ShownFile, &ShownFile) -> bool) {
    for (id, new) in shown_files(d) {
        match before.remove(&id) {
            Some(old) if same_file(&old, &new) => {}
            Some(old) if again(&old, &new) => {
                if d.link_given.get(id).is_none() {
                    d.link_given.set(id, LinkGiven::File(old));
                }
            }
            _ => d.link_given.set(id, LinkGiven::new()),
        }
    }
}

/// Gives `preview` the links that an edit made in `base`, which was `before`, for the objects that
/// show the same file in both: the same edit made links of its own in `preview`, and either document
/// can be the one that stays. Another object can have the id of one that only `base` holds.
pub(crate) fn share_new_links(preview: &mut Document, base: &Document, before: &Document) {
    let new = base.link_given.new_since(&before.link_given);
    if new.is_empty() {
        return;
    }
    let (in_base, in_preview) = (shown_files(base), shown_files(preview));
    for (id, link) in new {
        if in_base.get(&id).zip(in_preview.get(&id)).is_some_and(|(a, b)| same_file(a, b)) {
            preview.link_given.set(id, link);
        }
    }
}

/// [`note_given`] for a data set applied to `d`: an image given the path it already had is read
/// again, and one given another path has a new link.
pub(crate) fn note_dataset_given(d: &mut Document, before: BTreeMap<NodeId, ShownFile>) {
    note_given(d, before, same_file_path);
}

/// Notes that the objects linked to files in the subtree of object `id` of `d`, just placed or
/// linked, have new links ([`Document::link_given`]).
pub(crate) fn note_new_links(d: &mut Document, id: NodeId) {
    let mut ids = vec![];
    if let Some(n) = stored(d, id) {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| ids.extend(linked(n).map(|_| n.id)));
    }
    ids.into_iter().for_each(|id| d.link_given.set(id, LinkGiven::new()));
}

/// The link object `id` of a document was given: the one noted ([`Document::link_given`]), else the
/// link it holds. `None` when it links to no file. `doc` is the document's art ([`with_brush_art`]).
fn link_given(doc: &Document, id: NodeId) -> Option<LinkGiven> {
    let file = shown_file(stored(doc, id)?)?;
    Some(doc.link_given.get(id).cloned().unwrap_or(LinkGiven::File(file)))
}

/// Are `a` and `b` one link?
fn same_link(a: &LinkGiven, b: &LinkGiven) -> bool {
    match (a, b) {
        (LinkGiven::New(a), LinkGiven::New(b)) => a == b,
        (LinkGiven::File(a), LinkGiven::File(b)) => same_file(a, b),
        _ => false,
    }
}

/// Linked objects, such as those an [`EmbedJob`] embeds, each with the link it had when the job was made
/// or when [`Session::links_of`] was asked.
#[derive(Clone, Debug)]
pub struct EmbedLinks(Vec<(NodeId, LinkGiven)>);

impl EmbedLinks {
    /// The links of `ids` in the document's art (`doc`).
    fn of(doc: &Document, ids: impl Iterator<Item = NodeId>) -> Self {
        Self(ids.filter_map(|id| Some((id, link_given(doc, id)?))).collect())
    }

    /// How many linked objects the job embeds.
    pub fn count(&self) -> usize {
        self.0.len()
    }

    /// The objects that a document, whose art is `doc` ([`with_brush_art`]), links as it did when
    /// the job was made ([`Session::still_linked`]).
    fn left(&self, doc: &Document) -> Vec<NodeId> {
        self.0.iter().filter(|(id, given)| link_given(doc, *id).is_some_and(|now| same_link(&now, given))).map(|(id, _)| *id).collect()
    }

    /// The objects that still have their links in `st`.
    fn left_in(&self, st: &crate::DocState) -> Vec<NodeId> {
        self.left(&with_brush_art(&st.doc))
    }
}

/// What an [`EmbedJob`] read, for the `links.embed` that follows ([`Session::hand_in_embed`]).
pub struct EmbedRead {
    /// [`EmbedJob::links`].
    links: EmbedLinks,
    policies: fileio::ImagePolicies,
    files: FileReads,
    /// The files the links were looked for from ([`EmbedShown::path`] and [`EmbedShown::links_from`]).
    looked_from: (Option<String>, Option<String>),
    /// Each image, by its key, and as the policies take it into the document. An image read from its
    /// file and the same one stored in the document can differ in resolution or clipping path, and only
    /// one of two files with the same pixels can have had a profile left out.
    made: MadeImages,
}

/// [`EmbedRead::made`].
type MadeImages = BTreeMap<String, Vec<(RasterImage, EmbeddedImage)>>;

/// Read attempts for images that show their preview, keyed by [`Group::file_read`].
type FileReads = BTreeMap<FileOf, std::result::Result<ReadAhead, ()>>;

/// The stored link path, content key, optional stored relative path, and how the link makes the colors.
type FileOf = (String, String, Option<String>, LinkedPixels);

/// A file read ahead of the command that embeds its image.
struct ReadAhead {
    read: FileRead,
    /// The colors inks of its image have. `None` when none became RGB.
    inks: Option<fileio::InkColors>,
}

impl ReadAhead {
    /// Whether the image has the colors that a document with the color settings of `policies` takes it
    /// in with.
    fn follows(&self, policies: &fileio::ImagePolicies) -> bool {
        self.inks.as_ref().is_none_or(|inks| inks.follows(policies.color_settings()))
    }

    /// The file as [`read_ahead`] (`again`) reads it now, when inks of its image become other colors in
    /// the color settings of `policies`. One that can't be read again, or whose content changed since,
    /// keeps the image and the colors it has ([`fileio::InkColors::kept`]).
    fn for_policies(self, policies: &fileio::ImagePolicies, again: impl FnOnce() -> Option<Self>) -> Self {
        if self.follows(policies) {
            return self;
        }
        let now = policies.color_settings();
        let changed = self.inks.as_ref().is_some_and(|inks| inks.changed(now));
        let again = if changed { again() } else { None };
        let same_content = again.filter(|again| again.read.0.hash == self.read.0.hash);
        same_content.unwrap_or_else(|| Self { inks: self.inks.map(|inks| inks.kept(now)), read: self.read })
    }
}

/// The images [`read_ahead`] read in one operation, and the colors of the inks that became RGB in
/// them, by the path of their file and its content hash.
#[derive(Default)]
struct AheadReads {
    images: ImageReads,
    inks: BTreeMap<(String, Option<String>), fileio::InkColors>,
}

/// The file of group `g`, looked for from `base`, read ahead of an embed whose images `policies` take
/// in: inks that can't be kept become RGB in the document's color settings. `None` when it can't be
/// read, or its reading was canceled.
fn read_ahead(g: &Group, base: LinkBase, policies: &fileio::ImagePolicies, reads: &mut AheadReads) -> Option<ReadAhead> {
    let (Status::Ok | Status::Modified, Some(mut f)) = probe(g, base) else { return None };
    let (read, inks) = fileio::with_ink_colors(policies.color_settings(), || read_image(&mut f, &g.link, None, &mut reads.images));
    let read = read.ok()?;
    // A file that several groups show is decoded for the first of them only, unless it changes between
    // two of them.
    let content = (f.path, read.0.hash.clone());
    if let Some(inks) = inks {
        reads.inks.insert(content.clone(), inks);
    }
    let inks = reads.inks.get(&content).cloned();
    Some(ReadAhead { read, inks })
}

/// An image as Color Settings' policies take it into a document, with what they warn of
/// ([`fileio::ImagePolicies::embedded`]).
type EmbeddedImage = (RasterImage, Option<String>);

impl EmbedJob {
    /// Every object the command embeds.
    pub fn ids(&self) -> Vec<u64> {
        ids_json(&self.ids)
    }

    /// The linked objects the command embeds, with the files they link to ([`Session::still_linked`]).
    pub fn links(&self) -> &EmbedLinks {
        &self.links
    }

    /// The name of the image it embeds ("photo.tif"), or how many there are ("3 images").
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether Color Settings' policies can change the colors of the images. Otherwise the job only
    /// reads their files.
    pub fn converts(&self) -> bool {
        !self.policies.keep_all()
    }

    /// Read the files and convert the images. A file that can't be read is left for the command to
    /// report.
    pub fn read(self) -> Result<EmbedRead> {
        EmbedRead::make(self.links, self.policies, self.shown, FileReads::new(), MadeImages::new())
    }
}

impl EmbedRead {
    /// Reads and converts what `shown` holds, each image as `policies` take it into a document, with
    /// the converted pixels kept for the first frame that draws them ([`keep_pixels`]). A file read among
    /// `earlier_files` is read again only when inks of its image became RGB in color settings that give
    /// them other colors than the document's; it keeps the image and the colors it has when it can't be
    /// read again or its content changed since. An image among `earlier`, made for the same policies, is
    /// not converted again. Whatever else those two hold is dropped.
    fn make(
        links: EmbedLinks,
        policies: fileio::ImagePolicies,
        shown: EmbedShown,
        mut earlier_files: FileReads,
        earlier: MadeImages,
    ) -> Result<Self> {
        let (mut files, mut reads) = (FileReads::new(), AheadReads::default());
        let mut images = shown.images;
        let base = LinkBase::of_files(shown.path.as_deref(), shown.links_from.as_deref());
        for g in shown.files {
            crate::cancel::check()?;
            let of = g.file_read();
            let mut read_now = || read_ahead(&g, base, &policies, &mut reads);
            let read = match earlier_files.remove(&of).and_then(std::result::Result::ok) {
                Some(earlier) => Some(earlier.for_policies(&policies, read_now)),
                None => read_now(),
            };
            images.extend(read.iter().map(|ahead| &ahead.read.1).filter(|img| !img.blob.is_separated()).cloned());
            files.insert(of, read.ok_or(()));
        }
        crate::cancel::check()?;
        let mut made = MadeImages::new();
        for img in images {
            if made_of(&made, &img).is_none() {
                let embedded = match made_of(&earlier, &img) {
                    Some(embedded) => embedded,
                    None => {
                        let (converted, note) = policies.embedded(img.clone())?;
                        if converted.key != img.key {
                            keep_pixels(&converted.blob);
                        }
                        (converted, note)
                    }
                };
                made.entry(img.key.clone()).or_default().push((img, embedded));
            }
        }
        Ok(Self { links, policies, files, looked_from: (shown.path, shown.links_from), made })
    }

    /// Whether one of the objects still has its link in `st` ([`Session::still_linked`]).
    pub fn has_targets(&self, st: &crate::DocState) -> bool {
        !self.links.left_in(st).is_empty()
    }

    /// What the objects show in the document of `st` as it is now: Update Links reads a changed file
    /// again, and undoing it can show a preview again. An object that was given another link since is
    /// left out ([`Session::still_linked`]).
    pub fn shown_in(&self, st: &crate::DocState) -> EmbedShown {
        let doc = with_brush_art(&st.doc);
        let ids = self.links.left(&doc);
        EmbedShown::of(st, &doc, groups_by_relative(&st.doc, Some(&ids)).into_iter().filter(|g| g.document.is_none()).collect())
    }

    /// Whether every image and file `shown` holds was read. A file that couldn't be read counts while
    /// it would be looked for in the same places, not once the document is saved elsewhere: the command
    /// reports it.
    pub fn covers(&self, shown: &EmbedShown) -> bool {
        let same_base = self.looked_from.0 == shown.path && self.looked_from.1 == shown.links_from;
        let read = |g: &Group| self.files.get(&g.file_read()).is_some_and(|read| read.is_ok() || same_base);
        shown.images.iter().all(|img| self.made(img).is_some()) && shown.files.iter().all(read)
    }

    /// Whether the images are as `policies` take them into a document.
    pub fn follows(&self, policies: &fileio::ImagePolicies) -> bool {
        !self.policies.differ_from(policies) && !self.files.values().flatten().any(|read| !read.follows(policies))
    }

    /// The images and files `shown` holds and no others, as `policies` take them into a document, on
    /// any thread. Those read earlier are read again only for inks that become other colors; a file that
    /// couldn't be read is tried again.
    pub fn with_shown(self, policies: fileio::ImagePolicies, shown: EmbedShown) -> Result<Self> {
        let differ = self.policies.differ_from(&policies);
        let mut earlier = self.made;
        if differ {
            earlier.clear();
        }
        Self::make(self.links, policies, shown, self.files, earlier)
    }

    /// `img` as it was made, when it is one of the images.
    fn made(&self, img: &RasterImage) -> Option<EmbeddedImage> {
        made_of(&self.made, img)
    }
}

/// `img` as it is among `made`.
fn made_of(made: &MadeImages, img: &RasterImage) -> Option<EmbeddedImage> {
    let same = |own: &RasterImage| own.ppi == img.ppi && own.clip == img.clip && own.icc_left_out == img.icc_left_out;
    let own = made.get(&img.key)?.iter().find(|(own, _)| same(own));
    own.map(|(_, made)| {
        let (mut image, note) = made.clone();
        image.gray = img.gray;
        (image, note)
    })
}

/// The objects `links.embed` with `p` embeds in the document of `st`, whose art is `doc`
/// ([`with_brush_art`]).
fn embed_ids(st: &crate::DocState, doc: &Document, p: &Value) -> Result<Vec<NodeId>> {
    const C: &str = EMBED;
    let kind = |id: &NodeId| stored(doc, *id).map(|n| &n.kind);
    let linked = |id: &NodeId| match kind(id) {
        Some(NodeKind::Image(im)) => im.link.is_some(),
        Some(NodeKind::PlacedDocument(_)) => true,
        _ => false,
    };
    let ids = ids_param(p, "ids", C)?.unwrap_or_else(|| st.selection.objects.iter().copied().filter(linked).collect());
    if let Some(id) = ids.iter().find(|id| !matches!(kind(id), Some(NodeKind::Image(_) | NodeKind::PlacedDocument(_)))) {
        return Err(bad(C, format!("object {} is not an image or a placed document", id.0)));
    }
    if ids.is_empty() {
        return Err(bad(C, "select the linked images or placed documents, or pass ids"));
    }
    // A DCS file's plates print from its file.
    let separated = |id: &NodeId| match kind(id) {
        Some(NodeKind::Image(im)) => st.doc.images.get(&im.key).is_some_and(|b| b.is_separated() && !b.is_psd_separated()),
        _ => false,
    };
    if let Some(id) = ids.iter().find(|id| separated(id)) {
        return Err(bad(C, format!("object {}: {}", id.0, super::place::dcs::LINK_ONLY)));
    }
    Ok(ids)
}

/// The image group `g` of `d` shows with its own pixels, not its preview.
fn shown_image(d: &Document, doc: &Document, g: &Group) -> Option<RasterImage> {
    let blob = d.images.get(&g.key)?;
    let NodeKind::Image(im) = &stored(doc, *g.ids.first()?)?.kind else { return None };
    let clip = fileio::image_clip(blob).map(|path| (path, FillRule::EvenOdd));
    let ppi = fileio::ppi::resolution(&blob.bytes);
    Some(RasterImage {
        key: g.key.clone(),
        blob: blob.clone(),
        width: im.width,
        height: im.height,
        ppi,
        clip,
        note: None,
        icc_left_out: false,
        untagged: false,
        embedded_profile: None,
        gray: false,
    })
}

fn embed(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = EMBED;
    let handed = s.embed_hand_off.take();
    let st = s.doc()?;
    let doc = with_brush_art(&st.doc);
    let kind = |id: &NodeId| stored(&doc, *id).map(|n| &n.kind);
    let ids = embed_ids(st, &doc, p)?;
    // Placed documents become editable copies of their art: those whose file can be read.
    let (mut documents, mut missing) = (vec![], vec![]);
    for id in ids.iter().copied() {
        let Some(NodeKind::PlacedDocument(p)) = kind(&id) else { continue };
        let readable = st.doc.images.get(&p.key).is_some_and(|b| vectorcraft_doc::placed_document::full_bytes(p, b).is_some());
        if readable { documents.push(id) } else { missing.push(id) }
    }
    let ids: Vec<NodeId> = ids.into_iter().filter(|id| matches!(kind(id), Some(NodeKind::Image(_)))).collect();
    // Images showing their preview take their file's pixels first.
    let (mut done, mut reads) = (vec![], vec![]);
    // Color Settings' policies apply to the images embedded: the ones they change, by old key.
    let policies = fileio::ImagePolicies::of(&st.doc);
    let mut handed = handed.filter(|read| read.follows(&policies));
    let mut files = handed.as_mut().map(|read| std::mem::take(&mut read.files)).unwrap_or_default();
    let mut image_reads = ImageReads::new();
    let take_in = |img: RasterImage| match handed.as_ref().and_then(|read| read.made(&img)) {
        Some(made) => Ok(made),
        None => policies.embedded(img),
    };
    let (mut recolored, mut warnings) = (BTreeMap::new(), Vec::<String>::new());
    // The note of a CMYK image that keeps its pixels is about the profile its file embeds: each file is
    // named. The notes of the images the document holds, by key, name every file they are from.
    let (mut profile_notes, mut profile_note_of) = (ProfileNotes::default(), BTreeMap::<String, String>::new());
    // The colors the color masks of those images hide, in the numbers of their new pixels.
    let mut hidden = vec![];
    let hides = |ids: &[NodeId], blob: &ImageBlob| -> Vec<(NodeId, Vec<[u8; 3]>)> {
        let mask = |id: &NodeId| stored(&doc, *id).and_then(Document::color_mask_of).filter(|m| !m.colors.is_empty());
        // The policies read the colors as numbers of the pixels they change.
        let new = |m: &ColorMask| {
            let colors = super::mask_colors_in_numbers_of(&st.doc, blob, m).unwrap_or_else(|| m.colors.clone());
            policies.picked_colors(blob, &colors).unwrap_or(colors)
        };
        ids.iter().filter_map(|id| Some((*id, new(mask(id)?)))).collect()
    };
    for g in groups_by_relative(&st.doc, Some(&ids)) {
        if !previewing(&st.doc, &g.key) {
            if !recolored.contains_key(&g.key)
                && let Some(shown) = shown_image(&st.doc, &doc, &g)
            {
                let cmyk = shows_inks(&shown.blob);
                let (made, note) = take_in(shown)?;
                if cmyk && made.key == g.key {
                    profile_note_of.extend(note.map(|note| (g.key.clone(), note)));
                } else {
                    warnings.extend(note.filter(|note| !warnings.contains(note)));
                }
                recolored.insert(g.key.clone(), made);
            }
            if let Some(note) = profile_note_of.get(&g.key) {
                profile_notes.add(&g.link.path, note.clone());
            }
            // An image that keeps its own pixels keeps the colors its mask hides.
            if recolored.get(&g.key).is_some_and(|made| made.key != g.key)
                && let Some(blob) = st.doc.images.get(&g.key)
            {
                hidden.extend(hides(&g.ids, blob));
            }
            done.extend(g.ids);
            continue;
        }
        // What was read ahead of the command is not read again, nor is a file that couldn't be read
        // then: it is reported missing even when it can be read by now.
        let read = match files.remove(&g.file_read()) {
            Some(read) => read.ok().map(|ahead| {
                let note = ahead.inks.as_ref().and_then(fileio::InkColors::note);
                warnings.extend(note.filter(|note| !warnings.contains(note)));
                ahead.read
            }),
            None => match probe(&g, LinkBase::of(st)) {
                (Status::Ok | Status::Modified, Some(mut f)) => read_image(&mut f, &g.link, None, &mut image_reads).ok(),
                _ => None,
            },
        };
        let Some((link, img)) = read else {
            // A file whose reading was canceled is not missing.
            vectorcraft_doc::cancel::check()?;
            missing.extend(g.ids);
            continue;
        };
        // One showing its preview is a DCS file only its file tells.
        if img.blob.is_separated() && !img.blob.is_psd_separated() {
            return Err(bad(C, format!("object {}: {}", g.ids.first().map_or(0, |id| id.0), super::place::dcs::LINK_ONLY)));
        }
        // The reader's note is this file's own: another file with the same pixels can have none.
        let (own_key, own, left_out) = (img.key.clone(), img.blob.clone(), img.note.clone());
        let (img, note) = take_in(img)?;
        let note = note.filter(|note| fileio::keep_policy_note(note, left_out.as_slice()));
        if shows_inks(&own) && img.key == own_key {
            if let Some(note) = note {
                profile_notes.add(&link.path, note);
            }
        } else {
            warnings.extend(note.filter(|note| !warnings.contains(note)));
        }
        if img.key != own_key {
            hidden.extend(hides(&g.ids, &own));
        }
        match Read::Image((link, img)).with_plate_names() {
            Ok(read) => {
                done.extend(&g.ids);
                reads.push((g.ids, read));
            }
            Err(e) => {
                warnings.push(e.to_string());
                missing.extend(g.ids);
            }
        }
    }
    warnings.extend(spot_swatch_notes(&st.doc, reads.iter().map(|(_, read)| read)));
    warnings.extend(file_notes(reads.iter().map(|(_, read)| read)));
    warnings.extend(refused_color_notes(&doc, reads.iter().map(|(ids, read)| (ids.as_slice(), read))));
    drop(doc);
    // Placed documents whose art a fill or stroke of a group around them would paint.
    let mut left: Vec<NodeId> = vec![];
    let mut painted_over = false;
    if !done.is_empty() || !documents.is_empty() {
        s.edit("Embed", |d, _| {
            editing_brush_art(d, |d| {
                for (ids, read) in reads {
                    let Read::Image((_, img)) = read else { continue };
                    install_with(d, &ids, (None, img), Some(Preserve::Bounds), None, &BTreeMap::new(), false)?;
                }
                for id in &done {
                    if let Some(n) = d.stored_node_mut(*id)
                        && let NodeKind::Image(im) = &mut n.kind
                    {
                        im.link = None;
                        if let Some(img) = recolored.get(&im.key) {
                            im.key.clone_from(&img.key);
                            show_as_read(n, img);
                        }
                    }
                }
                for (id, colors) in hidden {
                    if let Some(n) = d.stored_node_mut(id) {
                        super::set_hidden_colors(n, colors);
                    }
                }
                for (old, img) in recolored {
                    if old != img.key {
                        store_image(d, &img.key, img.blob, false);
                    }
                }
                // A placed document in a clipping path keeps its frame as the clipping region.
                let reshaped: Vec<_> = documents.iter().copied().filter(|id| !d.stored_in_clipping_path(*id)).collect();
                let limit = vectorcraft_doc::live::max_generated();
                let kept = vectorcraft_flatten::own_paint::before_leaving(d, &reshaped, limit)?;
                painted_over = vectorcraft_flatten::own_paint::before_stored_targets(d, &reshaped, limit);
                (left, documents) = documents.iter().partition(|id| kept.contains(*id));
                if !left.is_empty() && documents.is_empty() && done.is_empty() {
                    return Err(EngineError::Other(super::expand::LEFT_AS_THEY_ARE.into()));
                }
                documents.iter().try_for_each(|id| super::place::document::expand(d, *id, &mut warnings, C))?;
                super::intertwine::check_placed(d, &documents, C)
            })
        })?;
    }
    done.extend(documents);
    warnings.extend(profile_notes.warnings());
    let mut out = json!({ "embedded": ids_json(&done), "missing": ids_json(&missing) });
    if !left.is_empty() {
        warnings.push(super::expand::LEFT_AS_THEY_ARE.into());
        out["leftLive"] = json!(ids_json(&left));
    }
    if painted_over {
        warnings.push(vectorcraft_flatten::own_paint::PAINTED_OVER.into());
    }
    if !warnings.is_empty() {
        out["warnings"] = json!(warnings);
    }
    Ok(out)
}

/// The raster formats Unembed writes, by extension.
const UNEMBED_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "tif", "tiff", "bmp"];

/// Embedded image `blob` re-encoded in the format of extension `ext` (JPEG without alpha or
/// metadata). The file carries the ICC profile the image embeds. GIF and BMP have no place for one,
/// so an image with a profile is converted from it to sRGB there, and so is a gray one in JPEG,
/// which is written in RGB. A `colorized` image keeps its numbers in every format: they are the
/// tints of its paint. A CMYK image keeps its inks in a TIFF; the other formats get the colors the
/// canvas shows, through the profile the image embeds with `cmyk_profile`
/// ([`vectorcraft_render::cmyk_rgba`]), with the image's resolution, EXIF and XMP but not that
/// profile. Where its inks can't be read whole, the pixels are the decoder's own, as on the canvas.
/// The pixels are as stored, and the file has no orientation that turns them.
fn convert_image(blob: &vectorcraft_doc::ImageBlob, ext: &str, colorized: bool, cmyk_profile: bool) -> std::result::Result<Vec<u8>, String> {
    use craft_image_codecs::{ChannelLayout, Format, Image, SampleType};

    let format = match ext.to_ascii_lowercase().as_str() {
        "png" => craft_image_codecs::Format::Png,
        "jpg" | "jpeg" => craft_image_codecs::Format::Jpeg,
        "gif" => craft_image_codecs::Format::Gif,
        "webp" => craft_image_codecs::Format::WebP,
        "tif" | "tiff" => craft_image_codecs::Format::Tiff,
        "bmp" => craft_image_codecs::Format::Bmp,
        _ => return Err(format!("can't write .{ext} images")),
    };
    let max_alloc = vectorcraft_doc::raster_allowance(&blob.bytes);
    let max_pixels = craft_image_codecs::Limits::default().max_pixels.max(max_alloc / 4);
    let limits = craft_image_codecs::Limits { max_width: u32::MAX, max_height: u32::MAX, max_pixels, max_alloc };
    let decoded = vectorcraft_doc::decode::decode_stored(&blob.bytes, &limits).map_err(|e| e.to_string());
    let shown = if format == Format::Tiff { None } else { vectorcraft_render::cmyk_rgba(blob, cmyk_profile).map_err(|e| e.to_string())? };
    let img = match shown {
        Some((width, height, rgba)) => {
            let mut img = Image::from_raw(width, height, ChannelLayout::Rgba, SampleType::U8, rgba).map_err(|e| e.to_string())?;
            img.meta.dpi = vectorcraft_doc::ppi::resolution(&blob.bytes).map(|(x, y)| (x as f32, y as f32));
            if let Ok(source) = decoded {
                (img.meta.exif, img.meta.xmp, img.meta.text) = (source.meta.exif, source.meta.xmp, source.meta.text);
            }
            img
        }
        None => decoded?,
    };
    let (width, height) = img.dimensions();
    let own = matches!(img.layout(), ChannelLayout::Rgb | ChannelLayout::Rgba);
    let converts = || !colorized && vectorcraft_doc::source_icc::source_profile(img.icc.as_deref(), own).is_some();
    // The pixels are converted from their 8-bit numbers, as [`converted_colors`] converts the colors of
    // the image's mask, so that each of those still matches every pixel it names.
    let raw = match format {
        Format::Jpeg => {
            let icc = img.icc.clone().filter(|icc| own && vectorcraft_doc::cmyk::valid_icc(icc, *b"RGB "));
            let rgba = if icc.is_some() || colorized { img.to_rgba8() } else { vectorcraft_doc::source_icc::shown_rgba8_by_number(&img) };
            let rgb: Vec<u8> = rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
            Image::from_raw(width, height, ChannelLayout::Rgb, SampleType::U8, rgb).map_err(|e| e.to_string())?.with_icc(icc)
        }
        Format::Gif | Format::Bmp if converts() => {
            let rgba = vectorcraft_doc::source_icc::shown_rgba8_by_number(&img);
            let px = rgba.as_chunks::<4>().0.iter();
            let (layout, samples) = match img.layout() {
                ChannelLayout::Gray => (ChannelLayout::Gray, px.map(|p| p[0]).collect()),
                ChannelLayout::GrayA => (ChannelLayout::GrayA, px.flat_map(|p| [p[0], p[3]]).collect()),
                ChannelLayout::Rgb => (ChannelLayout::Rgb, px.flat_map(|p| [p[0], p[1], p[2]]).collect()),
                _ => (ChannelLayout::Rgba, rgba),
            };
            Image::from_raw(width, height, layout, SampleType::U8, samples).map_err(|e| e.to_string())?
        }
        _ => img,
    };
    craft_image_codecs::encode(&raw, format, &craft_image_codecs::EncodeOptions::default()).map_err(|e| e.to_string())
}

/// The colors `colors` picked from the pixels of `blob`, in sRGB, for an image whose file `written`
/// ([`convert_image`]) holds those pixels converted from the profile `blob` embeds. `None` when the
/// pixels keep their numbers.
fn converted_colors(blob: &vectorcraft_doc::ImageBlob, written: &vectorcraft_doc::ImageBlob, colors: &[[u8; 3]]) -> Option<Vec<[u8; 3]>> {
    use vectorcraft_doc::source_icc::{Scratch, rgba_in_srgb, source_profile};

    if blob.is_cmyk() || blob.bytes == written.bytes {
        return None;
    }
    let read = |blob: &vectorcraft_doc::ImageBlob| {
        let (img, icc) = vectorcraft_doc::decode::decode_within(&blob.bytes, vectorcraft_doc::raster_allowance(&blob.bytes)).ok().flatten()?;
        Some((img.color().has_color(), icc))
    };
    let (color, icc) = read(blob)?;
    let profile = source_profile(icc.as_deref(), color)?;
    if read(written)?.1.is_some() {
        return None;
    }
    let mut scratch = Scratch::default();
    let shown = colors.iter().map(|&[r, g, b]| {
        // A gray profile converts only grays.
        if !color && (r != g || g != b) {
            return Some([r, g, b]);
        }
        let mut px = [[r, g, b, 255]];
        rgba_in_srgb(&mut px, &profile, !color, &mut scratch)?;
        let [[r, g, b, _]] = px;
        Some([r, g, b])
    });
    shown.collect()
}

/// The formats Unembed can name from a stored image's MIME type.
fn stored_formats() -> impl Iterator<Item = &'static fileio::Format> {
    fileio::FORMATS.iter().filter(|f| f.raster)
}

/// The extensions Unembed can add to a file name, including its PNG fallback.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn stored_extensions() -> impl Iterator<Item = &'static str> {
    stored_formats().filter_map(|f| f.extensions.first().copied()).chain(std::iter::once("png"))
}

/// The extension of the format embedded image `blob` is stored in (PNG for one Unembed doesn't
/// name).
fn stored_extension(blob: &vectorcraft_doc::ImageBlob) -> &'static str {
    stored_formats().find(|f| f.mime == blob.mime).and_then(|f| f.extensions.first().copied()).unwrap_or("png")
}

/// The bytes of embedded image `blob` in the format of extension `ext`: its own buffer when it is
/// stored in that format, else converted ([`convert_image`]). An image with an EXIF or TIFF
/// orientation, which the canvas does not turn by, gets a copy of its buffer without it
/// ([`vectorcraft_doc::decode::without_orientation`]).
fn unembed_bytes(blob: &vectorcraft_doc::ImageBlob, ext: &str, colorized: bool, cmyk_profile: bool) -> std::result::Result<Arc<Vec<u8>>, String> {
    let same = fileio::format(ext).is_some_and(|f| f.mime == blob.mime);
    if same {
        return Ok(vectorcraft_doc::decode::without_orientation(&blob.bytes).map_or_else(|| blob.bytes.clone(), fileio::share_file));
    }
    convert_image(blob, ext, colorized, cmyk_profile).map(fileio::share_file)
}

/// `path` with `.ext` added when it has no extension: the file Unembed writes for a `path` given.
fn with_unembed_extension(path: &str, ext: &str) -> String {
    if fileio::extension(path).is_empty() { format!("{path}.{ext}") } else { path.to_string() }
}

/// The file `links.unembed {id, path}` writes embedded image `id` of the active document to: `path`
/// with the extension of the format the image is stored in added when `path` has none. `None` when
/// `path` is blank or `id` is not an embedded image there.
pub fn unembed_path(s: &Session, id: u64, path: &str) -> Option<String> {
    if path.trim().is_empty() {
        return None;
    }
    let st = s.doc().ok()?;
    let doc = with_brush_art(&st.doc);
    let im = image_of(&doc, NodeId(id)).filter(|im| im.link.is_none())?;
    let blob = st.doc.images.get(&im.key)?;
    Some(with_unembed_extension(path, stored_extension(blob)))
}

fn unembed(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "links.unembed";
    let given = |k: &str| p.get(k).is_some_and(|v| !v.is_null());
    // `id` with `ids`, and `path` with `folder`, are refused, in a replayed step too.
    super::params::check_exclusive_keys(C, p)?;
    let ids = ids_param(p, "ids", C)?;
    if given("folder") || ids.as_ref().is_some_and(|ids| ids.len() != 1) {
        return unembed_to_folder(s, p, ids);
    }
    let st = s.doc()?;
    let doc = with_brush_art(&st.doc);
    // `ids` of one image is `id`.
    let id = match ids.as_deref() {
        Some(&[id]) => id,
        _ => image_param(st, &doc, p, C)?,
    };
    let n = stored(&doc, id).ok_or(crate::EngineError::NoNode(id))?;
    let im = image_of(&doc, id).ok_or_else(|| bad(C, format!("object {} is not an image", id.0)))?;
    if im.link.is_some() {
        return Err(bad(C, format!("image {} is linked already", id.0)));
    }
    let blob = st.doc.images.get(&im.key).filter(|b| !b.is_proxy()).ok_or_else(|| bad(C, "the image's pixels aren't in the document"))?;
    // As stored (PNG, JPEG, GIF, WebP, or TIFF for an image that keeps CMYK inks), unless the path names another format.
    let stored = stored_extension(blob);
    let path = str_param(p, "path");
    let ext = match path.map(fileio::extension) {
        _ if path.is_some_and(|path| path.trim().is_empty()) => {
            return Err(bad(C, "`path` is empty: give a file path, or leave it out for `dataBase64`"));
        }
        Some(e) if UNEMBED_EXTS.contains(&e.as_str()) => e,
        Some(e) if !e.is_empty() => return Err(bad(C, format!("can't write .{e} images: use .png, .jpg, .gif, .webp, .tif or .bmp"))),
        _ => stored.to_string(),
    };
    let colorized = n.extras().colorize.is_some();
    let bytes = unembed_bytes(blob, &ext, colorized, vectorcraft_render::shows_embedded_profile(&doc, n)).map_err(|e| bad(C, e))?;
    let Some(path) = path else {
        let name = n.display_name();
        let stem = Path::new(&name).file_stem().map_or_else(|| name.clone(), |s| s.to_string_lossy().into_owned());
        return Ok(json!({ "name": format!("{stem}.{ext}"), "dataBase64": vectorcraft_format::base64_encode(&bytes) }));
    };
    let path = absolute_path(&with_unembed_extension(path, &ext));
    // Read before writing: pixels that can't be read leave no file behind.
    let inks = ShownInks::in_document(&st.doc, n.extras().embedded_profile);
    let img = linked_image(&bytes, Some(&path), &LinkedPixels::File, Some(&inks))?;
    write_data_file(s, &path, &bytes, C)?;
    let link = link_info(&path, &bytes);
    // The colors the image's mask hides, in the numbers of the file's pixels. A colorized image
    // keeps its numbers.
    let hidden = Document::color_mask_of(n).filter(|m| !m.colors.is_empty()).map(|m| {
        let colors = super::mask_colors_in_numbers_of(&st.doc, blob, m).unwrap_or_else(|| m.colors.clone());
        let converted = if colorized { None } else { converted_colors(blob, &img.blob, &colors) };
        converted.unwrap_or(colors)
    });
    drop(doc);
    s.edit("Unembed", |d, _| {
        editing_brush_art(d, |d| {
            unembed_as(d, id, &link, img)?;
            if let Some(colors) = hidden
                && let Some(n) = d.stored_node_mut(id)
            {
                super::set_hidden_colors(n, colors);
            }
            Ok(())
        })
    })?;
    Ok(json!({ "id": id.0, "path": path }))
}

/// Embedded image `id` of `d` links to the file written for it (`link`), whose image is `img`.
fn unembed_as(d: &mut Document, id: NodeId, link: &LinkInfo, img: RasterImage) -> Result<()> {
    install_with(d, &[id], (Some(link), img), Some(Preserve::Bounds), None, &BTreeMap::new(), true)?;
    note_new_links(d, id);
    Ok(())
}

/// `links.unembed {ids?, folder}`: each embedded image of `ids` (`id` as `ids` of one; default: the
/// selected embedded images) written to a new file in `folder` as stored (as PNG when that format is not one of
/// VectorCraft's raster file formats) and linked to it, in one undo step. Linked images are skipped. When any image fails, the files written before it
/// are removed and the document does not change.
fn unembed_to_folder(s: &mut Session, p: &Value, ids: Option<Vec<NodeId>>) -> Result<Value> {
    const C: &str = "links.unembed";
    let folder = text_param(p, "folder", C)?.filter(|f| !f.is_empty()).ok_or_else(|| bad(C, "missing `folder`"))?;
    let ids = match ids {
        Some(ids) => Some(ids),
        None => object_param(p, "id", C)?.map(|id| vec![id]),
    };
    let st = s.doc()?;
    let doc = with_brush_art(&st.doc);
    let ids = ids.unwrap_or_else(|| selected_images(st, |im| im.link.is_none()));
    let mut seen = BTreeSet::new();
    if !ids.iter().all(|id| seen.insert(id.0)) {
        return Err(bad(C, "`ids` names an object twice"));
    }
    let (mut embedded, mut skipped) = (vec![], vec![]);
    for &id in &ids {
        let n = stored(&doc, id).ok_or(crate::EngineError::NoNode(id))?;
        let im = image_of(&doc, id).ok_or_else(|| bad(C, format!("object {} is not an image", id.0)))?;
        if im.link.is_some() {
            skipped.push(id);
            continue;
        }
        let blob = st.doc.images.get(&im.key).filter(|b| !b.is_proxy()).ok_or_else(|| bad(C, "the image's pixels aren't in the document"))?;
        let inks = ShownInks::in_document(&st.doc, n.extras().embedded_profile);
        embedded.push((id, n.display_name(), blob, inks, vectorcraft_render::shows_embedded_profile(&doc, n)));
    }
    match (embedded.is_empty(), skipped.first()) {
        (true, Some(id)) => return Err(bad(C, format!("image {} is linked already", id.0))),
        (true, None) => return Err(bad(C, "select an image")),
        _ => {}
    }
    let dir = absolute_path(folder);
    writable_folder(&dir)?;
    // One image at a time: its bytes are read before its file is written, so pixels that can't be
    // read leave no file behind.
    let mut written: Vec<String> = vec![];
    let mut reads = Vec::with_capacity(embedded.len());
    // Share written bytes among objects with the same buffer, MIME type, and profile setting.
    type FileKey<'a> = (*const Vec<u8>, &'a str, bool);
    let mut files: BTreeMap<FileKey<'_>, Arc<Vec<u8>>> = BTreeMap::new();
    let wrote = embedded.iter().try_for_each(|(id, name, blob, inks, profile)| {
        vectorcraft_doc::cancel::check()?;
        let ext = stored_extension(blob);
        let key = (Arc::as_ptr(&blob.bytes), blob.mime.as_str(), *profile);
        let bytes = if let Some(made) = files.get(&key) {
            Arc::clone(made)
        } else {
            // Its own format, or PNG: both keep the numbers and the profile.
            let made = unembed_bytes(blob, ext, true, *profile).map_err(|e| bad(C, e))?;
            files.insert(key, Arc::clone(&made));
            made
        };
        let name = format!("{}.{ext}", unembed_stem(name));
        let to = Path::new(&dir).join(&name);
        let img = linked_image(&bytes, Some(to.to_string_lossy().as_ref()), &LinkedPixels::File, Some(inks))?;
        let path = write_numbered(&dir, &name, &bytes)?;
        written.push(path.clone());
        reads.push((*id, (link_info(&path, &bytes), img)));
        Ok(())
    });
    let remove_written = |written: &[String]| {
        for path in written {
            let _ = std::fs::remove_file(path);
        }
    };
    if let Err(e) = wrote {
        remove_written(&written);
        return Err(e);
    }
    drop(doc);
    let done: Vec<Value> = reads.iter().map(|(id, (l, _))| json!({ "id": id.0, "path": l.path })).collect();
    let edited =
        s.edit("Unembed", |d, _| editing_brush_art(d, |d| reads.into_iter().try_for_each(|(id, (link, img))| unembed_as(d, id, &link, img))));
    if let Err(e) = edited {
        remove_written(&written);
        return Err(e);
    }
    Ok(json!({ "unembedded": done, "skipped": ids_json(&skipped) }))
}

/// The name Unembed gives image `name`'s file in a folder, before its extension: the name without
/// a folder part or extension, each character a file name can't hold on some system
/// (`/ \ : * ? " < > |` and control characters) as `_`, without leading spaces or trailing dots and
/// spaces, at most 150 bytes long, and `Image` when nothing is left. A name Windows keeps for a
/// device (`CON`, `NUL`, `COM1` …) gets `_` after it.
fn unembed_stem(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let stem = match base.rfind('.') {
        Some(i) if i > 0 => &base[..i],
        _ => base,
    };
    let mut clean = String::new();
    for c in stem.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }) {
        if clean.len() + c.len_utf8() > 150 {
            break;
        }
        clean.push(c);
    }
    let clean = clean.trim_start_matches(' ').trim_end_matches(['.', ' ']);
    if clean.is_empty() {
        return "Image".to_string();
    }
    let device = clean.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let numbered = |prefix: &str| device.strip_prefix(prefix).is_some_and(|d| d.len() == 1 && matches!(d.as_bytes().first(), Some(b'1'..=b'9')));
    if matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT") {
        format!("{clean}_")
    } else {
        clean.to_string()
    }
}

/// Folder `path` may take Unembed's files: inside the automation write roots, and a folder.
#[cfg(not(target_arch = "wasm32"))]
fn writable_folder(path: &str) -> Result<()> {
    crate::file_access::check_write(path).map_err(EngineError::Other)?;
    if !std::fs::metadata(path).is_ok_and(|m| m.is_dir()) {
        return Err(EngineError::Other(format!("{path} is not a folder")));
    }
    Ok(())
}

/// Write `bytes` to a new file named `name` in folder `dir`, never replacing a file there: `Name.ext`,
/// else `Name 2.ext` up to `Name 99.ext`, as [`fileio::copy_new`] names them → its path.
#[cfg(not(target_arch = "wasm32"))]
fn write_numbered(dir: &str, name: &str, bytes: &[u8]) -> Result<String> {
    use std::io::Write as _;
    let create = |to: &Path| {
        crate::file_access::check_write(&to.to_string_lossy()).map_err(|e| std::io::Error::new(std::io::ErrorKind::PermissionDenied, e))?;
        fileio::write_new_file_with(&to.to_string_lossy(), |f| f.write_all(bytes))
    };
    match fileio::copy_new(Path::new(name), Path::new(dir), |_| true, create, |_, _| false) {
        Ok(Some(fileio::Placed::Copied(to) | fileio::Placed::Kept(to))) => Ok(to.to_string_lossy().into_owned()),
        Ok(None) => Err(EngineError::Other(format!("every numbered name for {name} is taken in that folder"))),
        Err(e) => Err(EngineError::Other(format!("{dir}: {e}"))),
    }
}

/// The web has no folders to write to.
#[cfg(target_arch = "wasm32")]
fn writable_folder(_: &str) -> Result<()> {
    Err(EngineError::Other("no file system here".into()))
}

#[cfg(target_arch = "wasm32")]
fn write_numbered(_: &str, _: &str, _: &[u8]) -> Result<String> {
    Err(EngineError::Other("no file system here".into()))
}

/// Placement Options as `{preserve, align, clip}`.
fn placement_json(o: PlacementOptions) -> Value {
    json!({ "preserve": o.preserve.id(), "align": o.align.id(), "clip": o.clip })
}

/// Link Info's fields of the linked file `l` (of object `id` of `st`) into `out`.
fn file_fields(st: &crate::DocState, id: NodeId, l: &LinkInfo, out: &mut Value, scanned: Option<Scanned>) {
    // Whether the path is shown is judged for the caller asking, before the opener's roots apply.
    let shown = path_shown(&l.path, LinkBase::of(st).doc);
    // A confined caller reads within its own roots; anyone else within what the caller that
    // opened the document may read (never wider than the caller asking now).
    let roots = crate::file_access::current().or_else(|| st.opened_by.clone());
    crate::file_access::confine(roots.as_ref(), || file_fields_here(st, id, l, shown, out, scanned));
}

/// [`file_fields`]; without `shown`, the link's path (`path`, `link`) and folder (`location`)
/// and the size and date the document keeps of its file are left out.
fn file_fields_here(st: &crate::DocState, id: NodeId, l: &LinkInfo, shown: bool, out: &mut Value, scanned: Option<Scanned>) {
    let base = LinkBase::of(st);
    let status_of = |g: &Group| shown_status(&st.doc, g, base, scanned, &mut BTreeSet::new()).0;
    let status = groups(&st.doc, Some(&[id])).first().map_or(Status::Missing, status_of);
    let doc_path = base.doc;
    let path = fileio::document_path(&l.path, doc_path).ok();
    let stamp = path.as_deref().and_then(file_stamp);
    out["status"] = json!(status.as_str());
    note_refused(out, l, doc_path);
    if shown {
        out["path"] = json!(l.path);
        out["location"] = json!(l.folder());
    } else if let Some(o) = out.as_object_mut() {
        for k in ["path", "link", "location"] {
            o.remove(k);
        }
    }
    out["fileName"] = json!(l.name());
    let kept = |v: Option<u64>| v.filter(|_| shown);
    for (k, v) in [
        ("page", l.page.map(u64::from)),
        ("fileSize", stamp.map(|s| s.0).or(kept(l.size))),
        ("modified", stamp.and_then(|s| s.1).or(kept(l.modified))),
        ("created", path.as_deref().and_then(file_created)),
    ] {
        if let Some(v) = v {
            out[k] = json!(v);
        }
    }
}

/// Scale (% of 100%, given points per unit at 100%) and counter-clockwise rotation of `xf`.
fn scale_rotation(xf: Affine, (px, py): (f64, f64)) -> (Value, Value) {
    let [a, b, c, d, ..] = xf.as_coeffs();
    // Counter-clockwise on the page (y points down). Adding 0 turns -0 into 0.
    (json!([a.hypot(b) / px * 100.0, c.hypot(d) / py * 100.0]), json!((-b).atan2(a).to_degrees() + 0.0))
}

/// Link Info of placed document `id` (looked up in `doc`, the document of `st` as
/// [`with_brush_art`] gives it).
fn placed_info(st: &crate::DocState, doc: &Document, id: NodeId, metadata_only: bool, scanned: Option<Scanned>) -> Result<Value> {
    let n = stored(doc, id).ok_or(crate::EngineError::NoNode(id))?;
    let NodeKind::PlacedDocument(pl) = &n.kind else { return Err(bad("links.info", format!("object {} is not a placed document", id.0))) };
    let mut out = document_row(doc, pl);
    if metadata_only {
        out["id"] = json!(id.0);
        out["fileName"] = json!(pl.link.name());
        if let Some(page) = pl.link.page {
            out["page"] = json!(page);
        }
        return Ok(out);
    }
    let size = n.geometric_bounds().unwrap_or_default();
    let (scale, rotation) = scale_rotation(pl.xf, (1.0, 1.0));
    let fields = [
        ("id", json!(id.0)),
        ("name", json!(n.display_name())),
        ("linked", json!(true)),
        ("link", json!(pl.link.path)),
        ("width", json!(size.width())),
        ("height", json!(size.height())),
        ("scale", scale),
        ("rotation", rotation),
        ("placement", placement_json(pl.placement)),
    ];
    if let Some(o) = out.as_object_mut() {
        o.extend(fields.into_iter().map(|(k, v)| (k.to_string(), v)));
    }
    file_fields(st, id, &pl.link, &mut out, scanned);
    Ok(out)
}

fn info(s: &mut Session, p: &Value) -> Result<Value> {
    info_scanned(s, p, None)
}

fn info_scanned(s: &mut Session, p: &Value, scanned: Option<Scanned>) -> Result<Value> {
    const C: &str = "links.info";
    let metadata_only = match p.get("metadataOnly") {
        None => false,
        Some(v) => v.as_bool().ok_or_else(|| bad(C, "`metadataOnly` must be true or false"))?,
    };
    let id = {
        let st = s.doc()?;
        let doc = with_brush_art(&st.doc);
        let id = linked_param(st, &doc, p, C)?;
        if image_of(&doc, id).is_none() {
            return placed_info(st, &doc, id, metadata_only, scanned);
        }
        if metadata_only {
            return Err(bad(C, "`metadataOnly` requires a placed document"));
        }
        id
    };
    let mut out = super::place::image_info(s, &json!({ "id": id.0 }))?;
    let st = s.doc()?;
    let doc = with_brush_art(&st.doc);
    let im = image_of(&doc, id).ok_or_else(|| bad(C, format!("object {} is not an image", id.0)))?;
    let (px, py) = file_pt(&st.doc, &im.key);
    out["effectivePpi"] = out["ppi"].take();
    out["ppi"] = json!([72.0 / px, 72.0 / py]);
    // A distorted image is measured at its middle, as its effective resolution is.
    let xf = stored(&doc, id).and_then(vectorcraft_doc::image_quad::nearest_affine).unwrap_or(im.xf);
    (out["scale"], out["rotation"]) = scale_rotation(xf, (px, py));
    out["format"] = json!(format_label(&st.doc, im));
    out["placement"] = placement_json(im.placement);
    out["status"] = json!("embedded");
    if let Some(l) = &im.link {
        file_fields(st, id, l, &mut out, scanned);
    }
    Ok(out)
}

impl Session {
    /// What reads and converts the images `links.embed` with `p` embeds in the active document ahead
    /// of the command, on any thread. `None` when each of them shows its file's own pixels and Color
    /// Settings' policies change none, and when the command would refuse `p`: it then runs at once.
    pub fn prepare_embed(&self, p: &Value) -> Option<EmbedJob> {
        let st = self.active()?;
        let policies = fileio::ImagePolicies::of(&st.doc);
        let doc = with_brush_art(&st.doc);
        let ids = embed_ids(st, &doc, p).ok()?;
        let images: Vec<Group> = groups_by_relative(&st.doc, Some(&ids)).into_iter().filter(|g| g.document.is_none()).collect();
        if !images.iter().any(|g| previewing(&st.doc, &g.key) || st.doc.images.get(&g.key).is_some_and(|blob| policies.rewrites(blob))) {
            return None;
        }
        // `names`: the names of the files, by path.
        let mut names: BTreeMap<String, String> = images.iter().map(|g| (g.link.path.clone(), g.link.name().to_owned())).collect();
        let name = match names.len() {
            0 => return None,
            1 => names.pop_first()?.1,
            n => format!("{n} images"),
        };
        let links = EmbedLinks::of(&doc, ids.iter().copied());
        let shown = EmbedShown::of(st, &doc, images);
        Some(EmbedJob { ids, links, name, shown, policies })
    }

    /// The objects `links.embed` with `p` embeds in the active document as it is now. `None` when the
    /// command would refuse `p`.
    pub fn embed_targets(&self, p: &Value) -> Option<Vec<u64>> {
        let st = self.active()?;
        Some(ids_json(&embed_ids(st, &with_brush_art(&st.doc), p).ok()?))
    }

    /// The objects of `links` ([`EmbedJob::links`]) that the active document still links to the file
    /// they were linked to when the job was made, also where Update Link found that file moved or
    /// changed, or undo took such an update back. One relinked to a file at another path, or to the
    /// same path after its file changed, is left out, also once it is relinked to the first file; it
    /// counts again only when the relink is undone.
    pub fn still_linked(&self, links: &EmbedLinks) -> Vec<u64> {
        self.active().map_or_else(Vec::new, |st| ids_json(&links.left_in(st)))
    }

    /// The links that the objects `ids` of the active document have now.
    pub fn links_of(&self, ids: &[Value]) -> EmbedLinks {
        let Some(st) = self.active() else { return EmbedLinks(vec![]) };
        let ids = ids.iter().filter_map(Value::as_u64).map(NodeId);
        EmbedLinks::of(&with_brush_art(&st.doc), ids)
    }

    /// The objects of `links` that were deleted or linked to other files since ([`Self::still_linked`]).
    pub fn links_lost(&self, links: &EmbedLinks) -> BTreeSet<u64> {
        let still: BTreeSet<u64> = self.still_linked(links).into_iter().collect();
        links.0.iter().map(|(id, _)| id.0).filter(|id| !still.contains(id)).collect()
    }

    /// Give the next `links.embed` the images an [`EmbedJob`] read, which it then neither reads nor
    /// converts again while the color settings are those they were made for. It reports the files the
    /// job couldn't read missing, without looking for them again. `None` drops what was given and not
    /// used.
    pub fn hand_in_embed(&mut self, read: Option<EmbedRead>) {
        self.embed_hand_off = read;
    }

    /// The file that image or placed document `id` of the active document links to, at the place
    /// where `links.info` finds it now, which can differ from the stored path. `None` for an object
    /// without a link, and when no file is found that the caller may read.
    pub fn linked_file(&self, id: u64) -> Option<String> {
        let st = self.active()?;
        let doc = with_brush_art(&st.doc);
        let (link, ..) = linked(stored(&doc, NodeId(id))?)?;
        as_caller(st, || located_path(link, LinkBase::of(st)))
    }

    /// [`Self::linked_file`], and `None` too for a file that can't be read.
    pub fn readable_linked_file(&self, id: u64) -> Option<String> {
        let st = self.active()?;
        self.linked_file(id).filter(|path| as_caller(st, || fileio::read_file_head(path, 1).is_ok()))
    }

    /// Whether Edit Original can open the file of `link`, a link of the active document: it is found
    /// ([`Self::linked_file`]) and can be read.
    pub fn edit_original_file_exists(&self, link: &LinkInfo) -> bool {
        self.active()
            .is_some_and(|st| as_caller(st, || located_path(link, LinkBase::of(st)).is_some_and(|path| fileio::read_file_head(&path, 1).is_ok())))
    }

    /// List links for a desktop view using the link watch worker's content checks. Reads no linked file.
    pub fn links_view_list(&mut self, p: &Value) -> Result<Value> {
        self.link_checks_requested = true;
        let contents = self.link_contents();
        let empty = BTreeSet::new();
        let plates = self.plate_checks_for_links().map_or(&empty, |checks| &checks.changed);
        list_scanned(self, p, Some(Scanned { plates, contents: Some(contents.as_ref()) }))
    }

    /// Inspect a link for a desktop view using the link watch worker's content checks. Reads no linked file.
    pub fn links_view_info(&mut self, p: &Value) -> Result<Value> {
        self.link_checks_requested = true;
        let contents = self.link_contents();
        let plates = self.plate_checks_for_links().map(|checks| checks.changed.clone()).unwrap_or_default();
        info_scanned(self, p, Some(Scanned { plates: &plates, contents: Some(contents.as_ref()) }))
    }

    /// What the link watch's worker last found of the active document's linked files.
    pub(crate) fn link_contents(&self) -> Arc<LinkContents> {
        self.active().map_or_else(Default::default, |st| Arc::clone(&st.link_contents))
    }

    fn plate_checks_for_links(&self) -> Option<&PlateChecks> {
        self.scanned_plate_links().or_else(|| self.scanned_plate_links_after_edit(&plate_links(&self.active()?.doc)))
    }
}

fn placement_options(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "links.placementOptions";
    let st = s.doc()?;
    let doc = with_brush_art(&st.doc);
    let ids =
        ids_param(p, "ids", C)?.unwrap_or_else(|| st.selection.objects.iter().copied().filter(|id| placement_of(&doc, *id).is_some()).collect());
    let mut placements = Vec::with_capacity(ids.len());
    for id in &ids {
        placements.push(placement_of(&doc, *id).ok_or_else(|| bad(C, format!("object {} is not an image or a linked file", id.0)))?);
    }
    if ids.is_empty() {
        return Err(bad(C, "select the images, or pass ids"));
    }
    let choice = |k: &str| -> Result<Option<&str>> {
        match p.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => v.as_str().map(Some).ok_or_else(|| bad(C, format!("{k} must be a string"))),
        }
    };
    let unknown = |k: &str, v: &str| bad(C, format!("{k} `{v}` is not one of the choices"));
    let preserve = choice("preserve")?.map(|v| Preserve::from_id(v).ok_or_else(|| unknown("preserve", v))).transpose()?;
    let align = choice("align")?.map(|v| Align::from_id(v).ok_or_else(|| unknown("align", v))).transpose()?;
    let clip = match p.get("clip") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_bool().ok_or_else(|| bad(C, "clip must be true or false"))?),
    };
    let first = placements.first().copied().unwrap_or_default();
    drop(doc);
    if preserve.is_none() && align.is_none() && clip.is_none() {
        let mut r = json!({ "ids": ids_json(&ids), "placement": placement_json(first) });
        let options = [
            ("preserve", placements.iter().any(|o| o.preserve != first.preserve)),
            ("align", placements.iter().any(|o| o.align != first.align)),
            ("clip", placements.iter().any(|o| o.clip != first.clip)),
        ];
        let mixed: Vec<&str> = options.into_iter().filter(|(_, differs)| *differs).map(|(name, _)| name).collect();
        if !mixed.is_empty() {
            r["mixed"] = json!(mixed);
        }
        return Ok(r);
    }
    let set = |o: &mut PlacementOptions| {
        o.preserve = preserve.unwrap_or(o.preserve);
        o.align = align.unwrap_or(o.align);
        o.clip = clip.unwrap_or(o.clip);
    };
    s.edit("Placement Options", |d, _| {
        editing_brush_art(d, |d| {
            for id in &ids {
                if let Some(o) = d.stored_node_mut(*id).and_then(placement_mut) {
                    set(o);
                }
            }
        });
        Ok(())
    })?;
    let mut shown = first;
    set(&mut shown);
    Ok(json!({ "ids": ids_json(&ids), "placement": placement_json(shown) }))
}

/// Test seam: hold the probe of one linked path until the test releases it, so a test can
/// tell whether a command returned before the probe finished, and on which thread it ran.
#[cfg(test)]
pub(crate) mod probe_gate {
    use std::sync::{Arc, Condvar, Mutex, PoisonError};
    use std::time::Duration;

    /// A gated path: (open, entered on thread named, finished), and the condition signalling
    /// each change.
    #[derive(Default)]
    pub struct Gate {
        state: Mutex<(bool, Option<String>, bool)>,
        changed: Condvar,
    }

    static GATES: Mutex<Vec<(String, Arc<Gate>)>> = Mutex::new(Vec::new());

    impl Gate {
        /// Gate probes of the link stored as `path` until [`Gate::open`].
        pub fn close(path: &str) -> Arc<Gate> {
            let g = Arc::new(Gate::default());
            GATES.lock().unwrap_or_else(PoisonError::into_inner).push((path.to_string(), g.clone()));
            g
        }
        pub fn open(&self) {
            self.state.lock().unwrap_or_else(PoisonError::into_inner).0 = true;
            self.changed.notify_all();
        }
        /// The name of the thread that entered the probe, waiting up to `limit` for one.
        pub fn entered(&self, limit: Duration) -> Option<String> {
            let s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let (s, _) = self.changed.wait_timeout_while(s, limit, |s| s.1.is_none()).unwrap_or_else(PoisonError::into_inner);
            s.1.clone()
        }
        pub fn finished(&self) -> bool {
            self.state.lock().unwrap_or_else(PoisonError::into_inner).2
        }
    }

    /// Called at the start of every probe: blocks while `path` is gated and closed (at most
    /// ten seconds, so a regression fails the test instead of hanging it).
    pub(super) fn hold(path: &str) {
        let gate = GATES.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|(p, _)| p == path).map(|(_, g)| g.clone());
        let Some(g) = gate else { return };
        let mut s = g.state.lock().unwrap_or_else(PoisonError::into_inner);
        s.1 = Some(std::thread::current().name().unwrap_or("").to_string());
        g.changed.notify_all();
        let (mut s, _) = g.changed.wait_timeout_while(s, Duration::from_secs(10), |s| !s.0).unwrap_or_else(PoisonError::into_inner);
        s.2 = true;
        g.changed.notify_all();
    }

    /// Stop gating `path`.
    pub fn remove(path: &str) {
        GATES.lock().unwrap_or_else(PoisonError::into_inner).retain(|(p, _)| p != path);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use vectorcraft_testkit::pdf::{PdfPage, pdf};

    use super::*;
    use crate::tests::links::{Folder, RED, png, session, write};

    /// Check, update (including a worker's read ahead), and reopen each compare/read one physical
    /// file for its differently keyed pages, without a scope supplied by the test.
    #[test]
    fn link_operations_share_the_read_of_changed_pdf_pages() {
        let dir = Folder::new("shared-page-reads");
        let path = dir.file("pages.pdf");
        let pages = |ink| pdf(&[PdfPage::new(100.0, 50.0, ink), PdfPage::new(120.0, 50.0, ink)], None);
        let old = pages("0 g 0 0 10 10 re f");
        let new = pages("1 g 0 0 10 10 re f");
        assert_eq!(old.len(), new.len(), "a size comparison alone must not tell of the change");
        write(&path, &old);
        set_time(&path, 1_000_000_000, 0);
        let mut s = session();
        let mut place = |page| {
            let placed = s.execute("file.place", &json!({"path": path, "link": true, "page": page})).unwrap();
            NodeId(placed["ids"][0].as_u64().unwrap())
        };
        let ids = [place(1), place(2)];
        // The second page has an old stored path and finds the same file beside the document.
        let doc_path = dir.file("doc.vectorcraft");
        let st = s.doc_mut().unwrap();
        st.path = Some(doc_path.clone());
        let NodeKind::PlacedDocument(placed) = &mut Arc::make_mut(&mut st.doc).node_mut(ids[1]).unwrap().kind else {
            panic!("a placed page");
        };
        placed.link.path = dir.file("gone/pages.pdf");
        placed.link.relative = None;
        let original = Document::clone(&st.doc);
        assert_eq!(groups(&original, None).len(), 2);
        write(&path, &new);
        set_time(&path, 1_000_000_010, 0);

        let read_once = |operation: &str| assert_eq!(PROBE_READS.replace(0), 1, "{operation} must read one file");
        PROBE_READS.set(0);
        for _ in 0..2 {
            let check = s.execute("links.check", &json!({})).unwrap();
            assert_eq!((check["modified"].as_u64(), check["missing"].as_u64()), (Some(2), Some(0)), "{check}");
            read_once("Check Links");
        }
        let check_pages = |doc: &Document| {
            for (index, id) in ids.iter().enumerate() {
                let (link, key, _) = linked(doc.node(*id).unwrap()).unwrap();
                assert_eq!(link.page, Some(index as u32 + 1));
                assert_eq!(link.hash.as_deref(), Some(hash_bytes(&new).as_str()));
                assert_eq!(doc.images[key].bytes.as_slice(), new.as_slice());
            }
        };

        // Worker read-ahead has its own thread-local scope; the update consumes those results.
        let job = s.prepare_update(&json!({})).unwrap();
        let read = std::thread::spawn(move || {
            PROBE_READS.set(0);
            let read = job.read().unwrap();
            assert_eq!(PROBE_READS.get(), 1, "worker must read one file");
            read
        })
        .join()
        .unwrap();
        s.hand_in_update(Some(read));
        let updated = s.execute("links.update", &json!({})).unwrap();
        assert_eq!(updated["updated"].as_array().unwrap().len(), 2, "{updated}");
        assert_eq!(PROBE_READS.get(), 0, "update must consume the read-ahead");
        check_pages(&s.doc().unwrap().doc);

        // Exercise the command itself with no read-ahead or caller-created scope.
        s.doc_mut().unwrap().doc = Arc::new(original.clone());
        let updated = s.execute("links.update", &json!({})).unwrap();
        assert_eq!(updated["updated"].as_array().unwrap().len(), 2, "{updated}");
        read_once("Update Links");
        check_pages(&s.doc().unwrap().doc);

        // The resolve step used when opening a document must also share the reads.
        let mut reopened = original;
        let resolved = resolve(&mut reopened, LinkBase::file(Some(&doc_path)), true, false);
        assert_eq!((resolved.updated.len(), resolved.missing.len()), (2, 0), "resolve both pages");
        read_once("Resolve Links");
        check_pages(&reopened);
    }

    /// An interleaved update of unchanged pages does not read their files again when a later group
    /// has evicted the temporary bytes but the operation still knows the fingerprints.
    #[test]
    fn updating_interleaved_unchanged_pages_reads_each_file_once() {
        let dir = Folder::new("interleaved-page-reads");
        let paths = [dir.file("one.pdf"), dir.file("two.pdf")];
        for (path, ink) in paths.iter().zip(["0 g 0 0 10 10 re f", "1 g 0 0 10 10 re f"]) {
            write(path, &pdf(&[PdfPage::new(100.0, 50.0, ink), PdfPage::new(120.0, 50.0, ink)], None));
            set_time(path, 1_000_000_000, 0);
        }
        let mut s = session();
        for page in [1, 2] {
            for path in &paths {
                s.execute("file.place", &json!({"path": path, "link": true, "page": page})).unwrap();
            }
        }
        let groups = groups(&s.doc().unwrap().doc, None);
        assert_eq!(groups.len(), 4);
        assert_eq!(groups[0].link.path, groups[2].link.path);
        assert_eq!(groups[1].link.path, groups[3].link.path);
        assert_ne!(groups[0].link.path, groups[1].link.path);
        for path in &paths {
            // A new time but identical content makes each group's comparison use the file hash.
            set_time(path, 1_000_000_010, 0);
        }
        PROBE_READS.set(0);
        let updated = s.execute("links.update", &json!({})).unwrap();
        assert_eq!(updated["updated"], json!([]), "{updated}");
        assert_eq!(updated["missing"], json!([]), "{updated}");
        assert_eq!(PROBE_READS.get(), 2, "each of the two files is read once, not once per page");
    }

    /// A hash-only comparison of an unchanged file refreshes both pages' metadata, including one
    /// found by its name beside the document rather than at its original path.
    #[test]
    fn unchanged_linked_pages_refresh_both_stamps_from_one_fingerprint() {
        let dir = Folder::new("shared-page-stamps");
        let path = dir.file("pages.pdf");
        let bytes = pdf(&[PdfPage::new(100.0, 50.0, "0 g 0 0 10 10 re f"), PdfPage::new(120.0, 50.0, "0 g 0 0 10 10 re f")], None);
        write(&path, &bytes);
        set_time(&path, 1_000_000_000, 0);
        let mut s = session();
        let mut place = |page| {
            let placed = s.execute("file.place", &json!({"path": path, "link": true, "page": page})).unwrap();
            NodeId(placed["ids"][0].as_u64().unwrap())
        };
        let ids = [place(1), place(2)];
        let doc_path = dir.file("doc.vectorcraft");
        let mut doc = Document::clone(&s.doc().unwrap().doc);
        for (i, id) in ids.iter().enumerate() {
            let NodeKind::PlacedDocument(p) = &mut doc.node_mut(*id).unwrap().kind else { panic!("a placed page") };
            p.link.modified = None;
            p.link.size = None;
            if i == 1 {
                p.link.path = dir.file("gone/pages.pdf");
                p.link.relative = None;
            }
        }
        let expected = found_at(path.clone()).unwrap();
        assert!(expected.settled.is_some());
        PROBE_READS.set(0);
        let resolved = resolve(&mut doc, LinkBase::file(Some(&doc_path)), false, false);
        assert!(resolved.updated.is_empty() && resolved.missing.is_empty() && resolved.modified.is_empty());
        assert_eq!(PROBE_READS.get(), 1, "both unchanged pages take one streamed fingerprint");
        for id in ids {
            let (link, _, _) = linked(doc.node(id).unwrap()).unwrap();
            assert_eq!((link.size, link.modified, link.hash.as_deref()), (Some(expected.size), expected.settled, Some(hash_bytes(&bytes).as_str())));
            assert_eq!(link.path, expected.path);
        }
    }

    #[test]
    fn a_probe_scope_does_not_reuse_reads_under_a_tighter_limit_or_after_replacement() {
        let dir = Folder::new("probe-stamp");
        let path = dir.file("page.pdf");
        write(&path, b"first");
        set_time(&path, 1_000_000_000, 0);
        let link = link_info(&path, b"first");
        let _outer = ProbeReads::begin();
        let mut first = found_at(path.clone()).unwrap();
        assert_eq!(first.read().unwrap().as_slice(), b"first");
        assert_eq!(first.has_contents_of(&link), Some(true));
        fileio::with_read_limit(4, || {
            let _nested = ProbeReads::begin();
            let mut limited = found_at(path.clone()).unwrap();
            assert!(limited.read().is_err());
            assert_eq!(limited.has_contents_of(&link), None);
        });
        // Dropping the nested scope leaves the outer scope's fingerprint of the original file.
        PROBE_READS.set(0);
        let mut again = found_at(path.clone()).unwrap();
        assert_eq!(again.has_contents_of(&link), Some(true));
        assert_eq!(PROBE_READS.get(), 0, "the original fingerprint is still cached");
        // A new file with the same size (but a different exact timestamp) is not the cached one.
        write(&path, b"other");
        set_time(&path, 1_000_000_010, 0);
        let mut next = found_at(path.clone()).unwrap();
        assert_eq!(next.has_contents_of(&link), Some(false));
        assert_eq!(next.read().unwrap().as_slice(), b"other");
    }

    /// A caller that may read no file sees a linked script by its file name, also where the path starts with a disk's
    /// name, and with no document open. A URL stays as it is.
    #[test]
    fn a_linked_script_on_a_named_disk_is_shown_by_its_file_name() {
        let none = crate::file_access::AutomationRoots::none();
        crate::file_access::confine(Some(&none), || {
            for path in ["Studio:/Clients/menu.js", "Studio:Clients:menu.js", "Studio:Clients/menu.js", "/Clients/menu.js"] {
                assert_eq!(shown_script(None, path), "menu.js", "{path}");
            }
            for url in ["https://example.com/lib/menu.js", "data:text/javascript,go()"] {
                assert_eq!(shown_script(None, url), url);
            }
        });
    }

    /// SVG Tiny 1.2 has no opacity masks. An object with a raster effect in a Repeat that a symbol holds
    /// becomes an image, made through its mask, with and without an effect around the instance that makes the
    /// export apply everything in it. The art that the warnings look at keeps the mask.
    #[test]
    fn svg_tiny_source_art_keeps_the_masks_of_images_in_a_symbol_with_a_baked_instance() {
        use vectorcraft_doc::{Effect, OpacityMask, RepeatSpec, Symbol};

        let effect = |id: &str, params: Value| Effect { id: id.into(), params, visible: true };
        let moved = || effect("distort.transform", json!({"moveH": 10}));
        // Effects on the instance, its group or the outer instance. An effected instance can also
        // be in the mask of a vector object or of an object drawn into an image.
        for (effected, mask_image) in [
            ([false; 3], None),
            ([true, false, false], None),
            ([false, true, false], None),
            ([false, false, true], None),
            ([false; 3], Some(false)),
            ([false; 3], Some(true)),
        ] {
            let mut d = Document::new(200.0, 200.0);
            let mut square = |side: f64| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Appearance::default_art());
            let (mut member, mask) = (square(40.0), square(20.0));
            member.appearance.effects.push(effect("blur.radial", json!({"amount": 4, "quality": "draft"})));
            let member = member.with_mask(Some(Box::new(OpacityMask::new(mask, true))));
            let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(member)], 0.0, 0.0)));
            d.symbols.push(Symbol { name: "Inner".into(), art: Arc::new(repeat), dynamic: false });
            let mut instance = |symbol: &str| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
            let (mut inner, mut outer) = (instance("Inner"), instance("Outer"));
            if effected[0] {
                inner.appearance.effects.push(moved());
            }
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
            if effected[1] {
                group.appearance.effects.push(moved());
            }
            if effected[2] {
                outer.appearance.effects.push(moved());
            }
            d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(group), dynamic: false });
            d.insert(Some(d.layers[0].id), 0, outer).unwrap();
            if let Some(image) = mask_image {
                let mut art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: Affine::IDENTITY });
                art.appearance.effects.push(moved());
                d.symbols.push(Symbol { name: "Mask".into(), art: Arc::new(art), dynamic: false });
                let mask = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mask".into(), xf: Affine::IDENTITY });
                let path = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
                let mut masked = Node::path(d.alloc_id(), path, Appearance::default_art());
                if image {
                    masked.appearance.effects.push(effect("blur.radial", json!({"amount": 4, "quality": "draft"})));
                }
                let masked = masked.with_mask(Some(Box::new(OpacityMask::new(mask, true))));
                d.insert(Some(d.layers[0].id), 1, masked).unwrap();
            }

            let written = svg_tiny_source_art(&d, false);

            let symbol = written.symbols.iter().find(|s| s.name == "Inner").unwrap();
            let mut masks = 0;
            symbol.art.walk(&mut |n| masks += usize::from(n.extras().mask.is_some()));
            assert_eq!(masks, 1, "{effected:?}, mask on image: {mask_image:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_moved_link_keeps_its_found_path_when_the_destination_is_on_another_drive() {
        let dir = Folder::new("link-cross-drive");
        let photo = dir.file("photo.png");
        write(&photo, b"linked file");
        let doc = dir.file("art.vectorcraft");
        let base = LinkBase::file(Some(&doc));
        let mut link = LinkInfo::new(dir.file("old.png"));
        link.relative = Some("photo.png".into());
        let found = fileio::document_path("photo.png", Some(&doc)).unwrap();
        let source = Path::new(&found);
        // The destination is only used for path arithmetic.
        let dest = if relative_path(source, Path::new(r"C:\copy")).is_some() { r"D:\copy" } else { r"C:\copy" };
        assert_eq!(paths_relative_to(&link, base, Path::new(dest)), (Some(found.clone()), None));
        assert_eq!(paths_relative_to(&link, base, source.parent().unwrap()), (None, Some("photo.png".into())));
        link.path = found;
        assert_eq!(paths_relative_to(&link, base, Path::new(dest)), (None, None));
    }

    /// Unembed keeps an image's RGB profile in the formats that hold one, and writes the colors the
    /// image shows, in sRGB, in the ones that don't.
    #[test]
    fn unembed_keeps_the_profile_or_the_colors_it_shows() {
        use craft_image_codecs::{ChannelLayout, Format, Image, encode};
        use vectorcraft_color::cms;
        let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
        let numbers = [200u8, 40, 90, 255].repeat(64);
        let img = Image::from_u8(8, 8, ChannelLayout::Rgba, numbers.clone()).unwrap().with_icc(Some(icc.clone()));
        let shown = vectorcraft_doc::source_icc::shown_rgba8(&img);
        assert!(shown[0].abs_diff(numbers[0]) > 8 || shown[1].abs_diff(numbers[1]) > 8 || shown[2].abs_diff(numbers[2]) > 8, "{:?}", &shown[..4]);
        let source = vectorcraft_doc::ImageBlob::png(encode(&img, Format::Png, &Default::default()).unwrap());
        let written = |ext: &str| craft_image_codecs::decode(&convert_image(&source, ext, false, false).unwrap()).unwrap();
        for ext in ["png", "tif", "webp", "jpg"] {
            let out = written(ext);
            assert_eq!(out.icc.as_deref(), Some(&icc[..]), "{ext}");
            for (got, want) in out.to_rgba8().iter().zip(&numbers) {
                assert!(got.abs_diff(*want) <= 4, "{ext}: {got} != {want}");
            }
        }
        for ext in ["gif", "bmp"] {
            let out = written(ext);
            assert_eq!(out.icc, None, "{ext}");
            for (got, want) in out.to_rgba8().iter().zip(&shown) {
                assert!(got.abs_diff(*want) <= 4, "{ext}: {got} != {want}");
            }
        }
    }

    /// Unembed to BMP keeps the channels of the image it converts, and a colorized image keeps its
    /// numbers, the tints of its paint.
    #[test]
    fn unembed_keeps_the_layout_and_a_colorized_images_numbers() {
        use craft_image_codecs::{ChannelLayout, Format, Image, encode};
        use vectorcraft_color::cms;
        let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
        let img = Image::from_u8(8, 8, ChannelLayout::Rgb, [200u8, 40, 90].repeat(64)).unwrap().with_icc(Some(icc));
        let source = vectorcraft_doc::ImageBlob::png(encode(&img, Format::Png, &Default::default()).unwrap());
        let [converted, kept] =
            [false, true].map(|colorized| craft_image_codecs::decode(&convert_image(&source, "bmp", colorized, false).unwrap()).unwrap());
        assert_eq!(converted.layout(), ChannelLayout::Rgb);
        assert!(converted.to_rgba8()[0].abs_diff(200) > 4, "{:?}", &converted.to_rgba8()[..4]);
        assert_eq!(kept.to_rgba8()[..4], [200, 40, 90, 255]);
    }

    /// Unembed writes an image with an EXIF orientation as the canvas draws it, by its stored pixels
    /// and without the orientation, in its own format as in another one.
    #[test]
    fn unembed_writes_an_oriented_image_as_stored() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, encode};
        use image::ImageEncoder as _;
        let rgb: Vec<u8> = (0..16 * 8).flat_map(|i| if i % 16 < 8 { [0; 3] } else { [255; 3] }).collect();
        // A little-endian EXIF block with one entry: Orientation 6, a quarter turn.
        let exif = [b"II".as_slice(), &[0x2a, 0, 8, 0, 0, 0, 1, 0], &[0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0], &[0; 4]].concat();
        let mut tagged_png = Vec::new();
        let mut enc = image::codecs::png::PngEncoder::new(&mut tagged_png);
        enc.set_exif_metadata(exif.clone()).unwrap();
        enc.write_image(&rgb, 16, 8, image::ExtendedColorType::Rgb8).unwrap();
        let jpeg = encode(&Image::from_u8(16, 8, ChannelLayout::Rgb, rgb).unwrap(), Format::Jpeg, &EncodeOptions::default()).unwrap();
        let segment = [b"Exif\0\0".as_slice(), &exif].concat();
        let tagged_jpeg = [&jpeg[..2], &[0xff, 0xe1, 0, segment.len() as u8 + 2], &segment, &jpeg[2..]].concat();
        for (mime, file, exts) in [("image/png", tagged_png, ["png", "tif"]), ("image/jpeg", tagged_jpeg, ["jpg", "png"])] {
            let blob = ImageBlob::new(mime, file);
            assert!(vectorcraft_doc::cmyk::exif_orientation(&blob.bytes).is_some(), "{mime}");
            for ext in exts {
                let bytes = unembed_bytes(&blob, ext, false, false).unwrap();
                assert_eq!(vectorcraft_doc::cmyk::exif_orientation(&bytes), None, "{mime} as {ext}");
                let written = craft_image_codecs::decode(&bytes).unwrap();
                let px = written.to_rgba8();
                assert_eq!(written.dimensions(), (16, 8), "{mime} as {ext}");
                assert!(px[0] < 60 && px[15 * 4] > 200, "{mime} as {ext}: dark on the left");
            }
        }
    }

    #[test]
    fn unembed_to_folder_writes_each_format_for_shared_bytes() {
        use craft_image_codecs::{ChannelLayout, Format, Image, detect, encode};

        let folder = Folder::new("unembed-shared-bytes");
        let mut s = session();
        let image = Image::from_u8(8, 8, ChannelLayout::Rgb, [200, 40, 90].repeat(64)).unwrap();
        let jpeg = encode(&image, Format::Jpeg, &Default::default()).unwrap();
        let exif = [b"II".as_slice(), &[0x2a, 0, 8, 0, 0, 0, 1, 0], &[0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0], &[0; 4]].concat();
        let segment = [b"Exif\0\0".as_slice(), &exif].concat();
        let tagged_jpeg = [&jpeg[..2], &[0xff, 0xe1, 0, segment.len() as u8 + 2], &segment, &jpeg[2..]].concat();
        let jpeg = ImageBlob::new("image/jpeg", tagged_jpeg);
        let ids = s
            .edit("Add embedded images", |d, _| {
                let layer = d.default_layer();
                Ok([("first", "image/jpeg"), ("second", "image/jpg"), ("third", "image/jpeg")].map(|(key, mime)| {
                    let mut blob = jpeg.clone();
                    blob.mime = mime.into();
                    d.images.insert(key.into(), blob);
                    let image = ImageObject {
                        key: key.into(),
                        width: 8,
                        height: 8,
                        xf: Affine::IDENTITY,
                        link: None,
                        placement: PlacementOptions::default(),
                        pixels: None,
                    };
                    let id = d.alloc_id();
                    d.insert(layer, 0, Node::new(id, NodeKind::Image(Box::new(image)))).unwrap();
                    id.0
                }))
            })
            .unwrap();

        let result = s.execute("links.unembed", &json!({"ids": ids, "folder": folder.0.to_str().unwrap()})).unwrap();
        let files = result["unembedded"].as_array().unwrap();
        assert_eq!(files.len(), 3);
        let mut paths = BTreeSet::new();
        for ((file, id), format) in files.iter().zip(ids).zip([Format::Jpeg, Format::Png, Format::Jpeg]) {
            assert_eq!(file["id"], id);
            let path = file["path"].as_str().unwrap();
            assert!(paths.insert(path), "duplicate path: {path}");
            let bytes = std::fs::read(path).unwrap();
            assert_eq!(detect(&bytes), Some(format), "{path}");
            assert_eq!(vectorcraft_doc::cmyk::exif_orientation(&bytes), None, "{path}");
        }
    }

    #[test]
    fn nested_relink_preserves_both_clip_geometry_and_opacity_mask_edits() {
        let rect = |width| shapes::rectangle(Rect::new(0.0, 0.0, width, 20.0));
        let path = |id, width| Node::path(NodeId(id), rect(width), Appearance::default_art());
        let mut clip = clipping_path(NodeId(2), rect(20.0), FillRule::NonZero);
        clip.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(path(3, 10.0), false)));
        for mask_first in [false, true] {
            let mut children = vec![Arc::new(path(1, 20.0)), Arc::new(clip.clone())];
            if mask_first {
                children.reverse();
            }
            let mut group = Arc::new(Node::new(NodeId(4), NodeKind::Group { children, clip: true }));
            let pick = |n: &Node| matches!(n.id.0, 1 | 3);
            let mut make = |n: &Node, _: Option<(&PathData, FillRule)>| match n.id.0 {
                1 => (n.clone(), ClipTo::File((rect(30.0), FillRule::EvenOdd))),
                _ => (path(3, 15.0), ClipTo::Keep),
            };
            Nested { pick: &pick, make: &mut make, next: 5 }.root(&mut group);
            let clip = group.clipping_path().unwrap();
            assert_eq!(clip.path_data(), Some(&rect(30.0)));
            let mask = clip.extras().mask.as_ref().unwrap();
            assert_eq!(mask.art.path_data(), Some(&rect(15.0)));
        }
    }

    /// A clipping path that its file's clipping path and its Placement Options both clip goes on
    /// clipping, in the outer of the two new clip groups.
    #[test]
    fn a_clipping_path_put_in_two_clip_groups_goes_on_clipping() {
        let rect = |width| shapes::rectangle(Rect::new(0.0, 0.0, width, 20.0));
        let mut d = Document::new(100.0, 100.0);
        let art = Node::path(d.alloc_id(), rect(50.0), Appearance::default_art());
        let mut mask = Node::path(d.alloc_id(), rect(40.0), Appearance::default_art());
        mask.set_clipping_path(true);
        let (art_id, mask_id, outer) = (art.id, mask.id, d.alloc_id());
        let clip = Node::new(outer, NodeKind::Group { children: vec![Arc::new(art), Arc::new(mask)], clip: true });
        d.insert(Some(d.layers[0].id), 0, clip).unwrap();

        new_clip_group(&mut d, mask_id, (rect(30.0), FillRule::EvenOdd)).unwrap();
        let file = d.parent_of(mask_id).unwrap();
        new_clip_group(&mut d, file, (rect(20.0), FillRule::NonZero)).unwrap();
        let placement = d.parent_of(file).unwrap();
        let clip = d.node(outer).unwrap();
        assert_eq!(clip.children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), [art_id, placement]);
        assert_eq!(clip.clipping_path().map(|c| c.id), Some(placement));
        assert!(!d.node(file).unwrap().is_clipping_path() && !d.node(mask_id).unwrap().is_clipping_path());
    }

    #[test]
    fn link_times_are_trusted_only_after_the_settle_interval() {
        let _clock = test_clock::at(10_000);
        assert_eq!(settled(Some(8_000)), Some(8_000));
        assert_eq!(settled(Some(8_001)), None);
        assert_eq!(settled(Some(10_001)), None);
        assert_eq!(settled(None), None);
        {
            let _nested = test_clock::at(20_000);
            assert_eq!(settled(Some(10_001)), Some(10_001));
        }
        assert_eq!(settled(Some(10_001)), None, "the previous clock is restored");
    }

    #[test]
    fn a_link_keeps_a_settled_time_only_for_the_bytes_size() {
        let dir = Folder::new("link-info-size");
        let path = dir.file("pic.png");
        let bytes = png(40, 20, RED);
        write(&path, &bytes);
        crate::tests::links::settle(&path);
        let _clock = test_clock::at(1_700_000_010_000);
        assert!(link_info(&path, &bytes).modified.is_some());
        assert_eq!(link_info(&path, &bytes[..bytes.len() - 1]).modified, None);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(link_info(&path, &bytes).modified, None);
    }

    fn set_time(path: &str, seconds: u64, micros: u64) {
        use std::time::{Duration, UNIX_EPOCH};
        let time = UNIX_EPOCH + Duration::from_secs(seconds) + Duration::from_micros(micros);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
    }

    #[test]
    fn a_found_link_uses_the_size_read_when_the_file_grows() {
        let dir = Folder::new("found-link-size");
        let path = dir.file("pic.png");
        write(&path, b"first");
        set_time(&path, 1_000_000_000, 0);
        let _clock = test_clock::at(1_000_000_010_000);
        let mut found = found_at(path.clone()).unwrap();
        assert_eq!((found.size, found.settled), (5, Some(1_000_000_000_000)));

        write(&path, b"longer");
        let bytes = found.read().unwrap();
        let link = found.link(&bytes, &LinkInfo::new(path));
        assert_eq!((link.size, link.modified), (Some(6), None));
    }

    /// An image whose file is replaced between the look at it and the read links to what was read.
    #[test]
    fn an_image_read_links_to_the_size_of_the_bytes_it_was_read_from() {
        let dir = Folder::new("image-link-size");
        let path = dir.file("pic.png");
        write(&path, b"first");
        set_time(&path, 1_000_000_000, 0);
        let _clock = test_clock::at(1_000_000_010_000);
        let mut found = found_at(path.clone()).unwrap();
        assert_eq!((found.size, found.settled), (5, Some(1_000_000_000_000)));

        let bytes = png(40, 20, RED);
        write(&path, &bytes);
        let (link, img) = read_image(&mut found, &LinkInfo::new(path), None, &mut ImageReads::new()).unwrap();
        assert_eq!((img.width, img.height), (40, 20));
        assert_eq!((link.size, link.modified, link.hash), (Some(bytes.len() as u64), None, Some(hash_bytes(&bytes))));
    }

    /// The bytes of a placed document are lost, and its file changes after it was compared with the link:
    /// it is a modified file, updated or listed as one.
    #[test]
    fn a_lost_document_whose_file_changes_after_the_check_counts_as_modified() {
        let dir = Folder::new("lost-then-replaced");
        let path = dir.file("page.pdf");
        let page = |width| pdf(&[PdfPage::new(width, 50.0, "0 g 0 0 10 10 re f")], None);
        write(&path, &page(100.0));
        let mut s = session();
        s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
        let mut placed = Document::clone(&s.doc().unwrap().doc);
        let g = groups(&placed, None).remove(0);
        placed.images.remove(&g.key);
        assert!(g.document.is_some() && stale(&placed, &g));

        for (update, listed, width) in [(false, [0, 1, 0], 100.0), (true, [0, 0, 1], 700.0)] {
            write(&path, &page(100.0));
            let mut d = placed.clone();
            let mut file = found_at(path.clone()).unwrap();
            assert_eq!(file.has_contents_of(&g.link), Some(true));
            write(&path, &page(700.0));
            let mut out = Resolved::default();
            let listing = read_lost_document(&mut d, &mut file, &g, update, &mut out, &mut OpenReads::default());
            out.list(listing, rows(std::iter::once(&g), None));
            assert_eq!([&out.missing, &out.modified, &out.updated].map(Vec::len), listed, "update {update}");
            let link = linked(d.node(g.ids[0]).unwrap()).unwrap().0;
            assert_eq!(link.hash, Some(hash_bytes(&page(width))), "update {update}");
        }
    }

    /// The artwork of a placed document is recovered from the contents that its link was compared with.
    #[test]
    fn a_file_replaced_after_its_hash_was_taken_is_told_from_the_one_hashed() {
        let dir = Folder::new("link-hash-then-read");
        let path = dir.file("card.pdf");
        write(&path, b"first");
        let link = link_info(&path, b"first");
        let hashed = || {
            let mut file = found_at(path.clone()).unwrap();
            assert_eq!((file.has_contents_of(&link), file.bytes.is_none()), (Some(true), true));
            file
        };
        let mut kept = hashed();
        assert_eq!(kept.holds_what_was_hashed(), Some(true));
        assert_eq!(kept.read().unwrap().as_slice(), b"first");
        let (mut replaced, mut gone) = (hashed(), hashed());
        write(&path, b"other");
        assert_eq!(replaced.holds_what_was_hashed(), Some(false));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(gone.holds_what_was_hashed(), None);
    }

    /// A placed document's file past the limit of one read is not read without the free memory for it. What is
    /// held already, and a file where that memory isn't known, are.
    #[test]
    fn a_large_document_file_is_read_only_into_free_memory() {
        use super::super::place::document::MAX_FILE;
        use vectorcraft_doc::source::with_free;

        let dir = Folder::new("link-large-room");
        let path = dir.file("card.pdf");
        write(&path, b"first");
        let link = link_info(&path, b"first");
        let hashed = || {
            let mut file = found_at(path.clone()).unwrap();
            assert_eq!(file.has_contents_of(&link), Some(true));
            // As if it were that long: only its size is looked at.
            file.size = MAX_FILE as u64 + 1;
            file
        };
        let held = |free| with_free(free, None, || hashed().holds_what_was_hashed());
        assert_eq!([held(Some(0)), held(Some(u64::MAX))], [None, Some(true)]);
        let mut file = hashed();
        file.bytes = Some(Arc::new(b"first".to_vec()));
        assert_eq!(with_free(Some(0), None, || file.holds_what_was_hashed()), Some(true));
        let mut small = hashed();
        small.size = 5;
        assert_eq!(with_free(Some(0), None, || small.holds_what_was_hashed()), Some(true));
    }

    /// The timestamp-only comparison of a previous file leaves a temporary buffer in the cache.
    /// Neither admission check for the next file should measure free memory while that buffer is held.
    #[test]
    fn an_unchanged_file_releases_its_temporary_bytes_before_admitting_the_next_link() {
        use super::super::place::document::MAX_FILE;
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

        let dir = Folder::new("link-probe-room");
        let paths = [dir.file("first.pdf"), dir.file("second.pdf")];
        let page = |ink| pdf(&[PdfPage::new(100.0, 50.0, ink)], None);
        let old = page("0 g 0 0 10 10 re f");
        let new = page("1 g 0 0 10 10 re f");
        let mut s = session();
        for path in &paths {
            write(path, &old);
            set_time(path, 1_000_000_000, 0);
            s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
        }
        set_time(&paths[0], 1_000_000_010, 0);
        write(&paths[1], &new);
        set_time(&paths[1], 1_000_000_010, 0);
        let doc = &s.doc().unwrap().doc;
        let groups = groups(doc, None);
        let first = groups.iter().find(|g| g.link.path == paths[0]).unwrap();
        let second = groups.iter().find(|g| g.link.path == paths[1]).unwrap();
        let scope = ProbeReads::begin();
        let retain_first = || {
            let (status, found) = probe_with_bytes(first, LinkBase::default(), true);
            assert!(status == Status::Ok, "the first file has not changed its contents");
            let retained = Arc::downgrade(&found.unwrap().bytes.unwrap());
            assert!(retained.upgrade().is_some(), "only the cache now holds the temporary read");
            retained
        };
        // Simulate the next file being past the ordinary size limit, without allocating hundreds
        // of megabytes. The free-memory budget fits just this file and the normal reserve.
        let mut large = found_at(paths[1].clone()).unwrap();
        large.size = MAX_FILE as u64 + 1;
        let free = Some(SPARE_MEMORY + large.size);

        let prior = retain_first();
        assert!(with_free(free, None, || large.has_room()));
        assert!(prior.upgrade().is_none(), "the placed-document room check must release the previous buffer before reading");
        assert!(ProbeReads::hash(ProbeReads::key(&found_at(paths[0].clone()).unwrap()).as_ref()).is_some());

        // The other admission path needs a fresh temporary read, not the fingerprint retained
        // by the first scope's successful comparison.
        drop(scope);
        let _scope = ProbeReads::begin();
        let prior = retain_first();
        let room = ReadRoom::of(doc, &groups);
        assert!(with_limit(0, || with_free(free, None, || room.admits(second, &large))));
        assert!(prior.upgrade().is_none(), "the document-open room check must also release that buffer");

        // Both checks have dropped the transient bytes, not the first file's remembered fingerprint.
        assert!(ProbeReads::hash(ProbeReads::key(&found_at(paths[0].clone()).unwrap()).as_ref()).is_some());
        let id = second.ids[0];
        let updated = s.execute("links.update", &json!({})).unwrap();
        assert_eq!(updated["updated"], json!([id.0]), "{updated}");
        let (link, _, _) = linked(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
        assert_eq!(link.hash.as_deref(), Some(hash_bytes(&new).as_str()));
    }

    /// Failing the speculative full-buffer read must preserve the streamed comparison and
    /// the actual update's read error rather than marking an unchanged link as missing.
    #[test]
    fn a_failed_early_buffer_read_still_compares_the_placed_file_on_disk() {
        let dir = Folder::new("link-buffer-failure");
        let path = dir.file("page.pdf");
        let page = |ink| pdf(&[PdfPage::new(100.0, 50.0, ink)], None);
        let old = page("0 g 0 0 10 10 re f");
        let new = page("1 g 0 0 10 10 re f");
        assert_eq!(old.len(), new.len());
        write(&path, &old);
        set_time(&path, 1_000_000_000, 0);
        let mut s = session();
        let placed = s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
        let id = placed["ids"][0].as_u64().unwrap();
        set_time(&path, 1_000_000_010, 0);

        struct Restore;
        impl Drop for Restore {
            fn drop(&mut self) {
                FAILED_BUFFER_READS.set(None);
            }
        }
        FAILED_BUFFER_READS.set(Some(0));
        let _restore = Restore;
        let mut doc = Document::clone(&s.doc().unwrap().doc);
        let resolved = resolve(&mut doc, LinkBase::default(), true, false);
        assert_eq!((resolved.missing.len(), resolved.modified.len(), resolved.updated.len()), (0, 0, 0));
        let unchanged = s.execute("links.update", &json!({})).unwrap();
        assert_eq!(unchanged, json!({"updated": [], "missing": []}));
        assert_eq!(FAILED_BUFFER_READS.get(), Some(2), "both routes tried the early full-buffer read");

        // A changed file still reaches the actual update read, whose error must be available to
        // the caller. Merely returning Missing from the early comparison would lose this reason.
        write(&path, &new);
        set_time(&path, 1_000_000_020, 0);
        let mut unreadable = vec![];
        let changed = update_where(&mut s, None, None, None, None, &mut unreadable).unwrap();
        assert_eq!(changed["missing"], json!([id]));
        assert_eq!(changed["updated"], json!([]));
        assert_eq!(unreadable.len(), 1);
        assert!(unreadable[0].contains(&SourceError::Memory.to_string()), "{unreadable:?}");
        assert_eq!(FAILED_BUFFER_READS.get(), Some(4), "comparison and actual read each failed");
    }

    /// Each placed page keeps its preview, but shared file bytes must not exhaust the read room.
    #[test]
    fn read_room_counts_shared_source_once_and_each_page_preview() {
        let dir = Folder::new("link-shared-room");
        let path = dir.file("pages.pdf");
        let next = dir.file("next.pdf");
        let page = || PdfPage::new(100.0, 50.0, "0 g 0 0 10 10 re f");
        write(&path, &pdf(&[page(), page()], None));
        write(&next, &pdf(&[page()], None));
        let mut s = session();
        for (file, page) in [(&path, 1), (&path, 2), (&next, 1)] {
            s.execute("file.place", &json!({"path": file, "link": true, "page": page})).unwrap();
        }
        let doc = &s.doc().unwrap().doc;
        let groups = groups(doc, None);
        let pages: Vec<_> = groups.iter().filter(|g| g.link.path == path).collect();
        assert_eq!(pages.len(), 2);
        let next_group = groups.iter().find(|g| g.link.path == next).unwrap();
        let file = found_at(next.clone()).unwrap();

        let mut first = doc.images[&pages[0].key].clone();
        first.proxy = Some(Arc::new(vec![0; 17]));
        let mut second = first.clone();
        second.proxy = Some(Arc::new(vec![0; 19]));
        assert!(Arc::ptr_eq(&first.bytes, &second.bytes));

        let mut room = ReadRoom::of(doc, &groups);
        room.count(pages[0], &path, &first);
        room.count(pages[1], &path, &second);
        let exactly = first.bytes.len() as u64 + 17 + 19 + file.size;
        // With no extra free memory, the remaining read fits exactly only if the source is
        // charged once and both previews are charged.
        with_limit(exactly, || assert!(room.admits(next_group, &file)));
        with_limit(exactly - 1, || assert!(!room.admits(next_group, &file)));

        // Equal contents in a different allocation still occupy additional memory.
        second.bytes = Arc::new(first.bytes.as_ref().clone());
        let mut room = ReadRoom::of(doc, &groups);
        room.count(pages[0], &path, &first);
        room.count(pages[1], &path, &second);
        with_limit(exactly, || assert!(!room.admits(next_group, &file)));
        with_limit(exactly + first.bytes.len() as u64, || assert!(room.admits(next_group, &file)));
    }

    /// The cache already holds the file of the unchanged page; the modified page can reuse that
    /// buffer even when the shared read limit is exhausted and only the reserve remains free.
    #[test]
    fn opening_a_document_reuses_retained_bytes_when_only_the_memory_reserve_remains() {
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

        let dir = Folder::new("link-cached-room");
        let path = dir.file("pages.pdf");
        let pages = |ink| pdf(&[PdfPage::new(100.0, 50.0, ink), PdfPage::new(120.0, 50.0, ink)], None);
        let old = pages("0 g 0 0 10 10 re f");
        let new = pages("1 g 0 0 10 10 re f");
        write(&path, &old);
        set_time(&path, 1_000_000_000, 0);
        let mut s = session();
        let modified = s.execute("file.place", &json!({"path": path, "link": true, "page": 2})).unwrap();
        let modified_id = NodeId(modified["ids"][0].as_u64().unwrap());
        write(&path, &new);
        set_time(&path, 1_000_000_010, 0);
        let unchanged = s.execute("file.place", &json!({"path": path, "link": true, "page": 1})).unwrap();
        let unchanged_id = NodeId(unchanged["ids"][0].as_u64().unwrap());
        // Both links must compare their contents, not take the timestamp fast path.
        set_time(&path, 1_000_000_020, 0);

        let mut doc = Document::clone(&s.doc().unwrap().doc);
        let groups = groups(&doc, None);
        let matching = groups.iter().find(|g| g.ids.contains(&unchanged_id)).unwrap();
        let changed = groups.iter().find(|g| g.ids.contains(&modified_id)).unwrap();
        let _scope = ProbeReads::begin();
        // Simulate the first page's timestamp-only comparison before the remaining free memory
        // falls to the reserve. Only the cache retains the source buffer from this read.
        let (status, found) = probe_with_bytes(matching, LinkBase::default(), true);
        assert!(status == Status::Ok);
        let retained = Arc::downgrade(&found.unwrap().bytes.unwrap());
        assert!(retained.upgrade().is_some());

        let room = ReadRoom::of(&doc, &groups);
        let file = found_at(path.clone()).unwrap();
        with_limit(0, || {
            assert!(!with_free(Some(SPARE_MEMORY - 1), None, || room.admits(changed, &file)), "the reserve must still be respected");
            assert!(with_free(Some(SPARE_MEMORY), None, || room.admits(changed, &file)), "cached source needs no additional file buffer");
            PROBE_READS.set(0);
            let resolved = with_free(Some(SPARE_MEMORY), None, || resolve(&mut doc, LinkBase::default(), true, false));
            assert_eq!((resolved.updated.len(), resolved.modified.len(), resolved.missing.len()), (1, 0, 0));
            assert_eq!(PROBE_READS.get(), 0, "opening uses the buffer already compared");
        });
        let (link, key, _) = linked(doc.node(modified_id).unwrap()).unwrap();
        assert_eq!(link.hash.as_deref(), Some(hash_bytes(&new).as_str()));
        assert_eq!(doc.images[key].bytes.as_slice(), new.as_slice());
    }

    /// Placement keeps a settled time while the file matches the read stamp.
    #[test]
    fn a_file_placed_from_bytes_read_earlier_keeps_only_the_time_of_that_read() {
        let dir = Folder::new("link-read-earlier");
        let page = pdf(&[PdfPage::new(100.0, 50.0, "0 g 0 0 10 10 re f")], None);
        let _clock = test_clock::at(1_700_000_010_000);
        for (name, bytes) in [("pic.png", png(40, 20, RED)), ("page.pdf", page)] {
            let path = dir.file(name);
            write(&path, &bytes);
            set_time(&path, 1_700_000_000, 0);
            let time = |stamp| {
                let mut s = session();
                let job = s.prepare_place(&json!({"path": path, "link": true})).unwrap();
                let read = job.with_bytes(fileio::share_file(bytes.clone())).read_when(stamp).read().unwrap();
                s.place_read(read).unwrap();
                let st = s.doc().unwrap();
                linked(st.doc.node(st.selection.objects[0]).unwrap()).unwrap().0.modified
            };
            let stamp = crate::SourceFile::stamp_of(&path);
            assert_eq!(time(stamp), Some(1_700_000_000_000), "{name}: the file as it was read");
            assert_eq!(time(None), None, "{name}: it isn't known when it was read");
            let fresh = {
                let _early = test_clock::at(1_700_000_001_000);
                crate::SourceFile::stamp_of(&path)
            };
            assert_eq!(time(fresh), None, "{name}: read before its time settled");
            // The same size, as a replacement by another program can have.
            set_time(&path, 1_700_000_000, 500);
            // Coarse filesystems can round away the change.
            if crate::SourceFile::stamp_of(&path) != stamp {
                assert_eq!(time(stamp), None, "{name}: replaced within a millisecond");
            }
            set_time(&path, 1_700_000_005, 0);
            assert_eq!(time(stamp), None, "{name}: replaced since the read");
            assert_eq!(time(crate::SourceFile::stamp_of(&path)), Some(1_700_000_005_000), "{name}: read again");
        }
    }

    /// Opening linked pages reports changes since the file was read.
    #[test]
    fn pages_opened_linked_keep_only_the_time_of_the_read() {
        let dir = Folder::new("pages-read-earlier");
        let path = dir.file("pages.pdf");
        let bytes = fileio::share_file(pdf(&[PdfPage::new(100.0, 50.0, ""), PdfPage::new(200.0, 50.0, "")], None));
        write(&path, &bytes);
        set_time(&path, 1_700_000_000, 0);
        let _clock = test_clock::at(1_700_000_010_000);
        let times = |stamp| {
            let params = json!({"linkPages": true});
            let from = fileio::ReadFrom { path: Some(path.clone()), stamp };
            let file = fileio::read_stamped_for_open(&path, (&bytes).into(), from, &params, false, false, false).unwrap();
            let mut s = Session::new();
            let opened = fileio::open_read(&mut s, file).unwrap();
            let doc = &s.doc().unwrap().doc;
            let pages = doc.layers.iter().flat_map(|layer| layer.children().cloned().unwrap_or_default());
            let times: Vec<_> = pages.map(|page| linked(&page).unwrap().0.modified).collect();
            (times, opened["modifiedLinks"].as_array().unwrap().len())
        };
        let stamp = crate::SourceFile::stamp_of(&path);
        assert_eq!(times(stamp), (vec![Some(1_700_000_000_000); 2], 0));
        let other = pdf(&[PdfPage::new(100.0, 50.0, ""), PdfPage::new(700.0, 50.0, "")], None);
        assert_eq!(other.len(), bytes.len(), "only the time and the content differ");
        write(&path, &other);
        set_time(&path, 1_700_000_000, 500);
        if crate::SourceFile::stamp_of(&path) != stamp {
            assert_eq!(times(stamp), (vec![None; 2], 2), "replaced within a millisecond");
        }
        set_time(&path, 1_700_000_005, 0);
        assert_eq!(times(stamp), (vec![None; 2], 2), "replaced since the read: the open reports both pages");
    }

    #[test]
    fn the_case_of_a_dropped_path_counts_unless_its_system_ignores_it() {
        let key = |path: &str| dropped_path_key(&hash_bytes(b"preview"), path);
        for (one, other, same) in [
            ("Disk:Art:logo.tif", "disk:art:logo.tif", true),
            (r"C:\Art\logo.tif", r"c:\art\logo.tif", true),
            ("C:/Art/logo.tif", r"c:\art\logo.tif", true),
            (r"C:\one\logo.tif", r"C:\two\logo.tif", false),
            ("//server/Art/logo.tif", "//server/art/logo.tif", false),
            (r"Art\logo.tif", r"art\logo.tif", false),
        ] {
            assert_eq!(key(one) == key(other), same, "{one} and {other}");
        }
    }

    /// Relink looks for the missing files of one drawing only at paths the document's links follow. A
    /// link to a file on another computer counts as missing unless the file is beside the document.
    #[test]
    fn links_to_the_same_missing_file_are_looked_for_at_followed_paths_only() {
        let dir = Folder::new("same-missing-file");
        let (file, doc_path) = (dir.file("pictures/logo.png"), dir.file("art.vectorcraft"));
        let folder = Path::new(&doc_path).parent().unwrap();
        let mut d = Document::new(100.0, 100.0);
        let layer = d.default_layer();
        let key = dropped_path_key(&hash_bytes(b"preview"), "Disk:art:logo.png");
        let [given, refused, local] = ["//server.invalid/one/logo.png", "//server.invalid/two/logo.png", file.as_str()].map(|path| {
            let im = ImageObject {
                key: key.clone(),
                width: 40,
                height: 20,
                xf: Affine::IDENTITY,
                link: Some(LinkInfo::new(path)),
                placement: Default::default(),
                pixels: None,
            };
            let id = d.alloc_id();
            d.insert(layer, 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
            id
        });
        // The one file that is there, and the other links to the same missing file as the first.
        for (there, same) in [
            (None, BTreeSet::from([refused, local])),
            (Some(folder.join("pictures/logo.png")), BTreeSet::from([refused])),
            (Some(folder.join("logo.png")), BTreeSet::new()),
        ] {
            let asked = RefCell::new(vec![]);
            let more = other_instances(&d, LinkBase::file(Some(&doc_path)), &[given], |path| {
                asked.borrow_mut().push(path.to_owned());
                there.as_deref() == Some(Path::new(path))
            });
            let asked = asked.into_inner();
            assert!(!asked.is_empty());
            assert_eq!(asked.iter().find(|path| !Path::new(path).starts_with(folder)), None, "{asked:?}");
            assert_eq!(more.into_iter().collect::<BTreeSet<_>>(), same, "{there:?} is there");
        }
    }

    /// A drawing opened on one system can keep a path that only another system finds.
    #[test]
    fn output_takes_the_file_at_a_path_another_system_did_not_know() {
        let dir = Folder::new("output-other-system");
        let path = dir.file("logo.png");
        write(&path, &png(4, 2, RED));
        let link = LinkInfo::new(&path);
        let preview = Arc::new(vectorcraft_doc::links::see_through_placeholder().unwrap());
        let key = |stored: &str| dropped_path_key(&hash_bytes(&preview), stored);
        for (key, unread) in [(key(&path), true), (key(&dir.file("other.png")), false)] {
            let file = found_at(path.clone()).unwrap();
            let read = recover_output_image(&key, &link, file, Some(&preview), OutputImageCheck::VerifyOriginal, &mut OutputImageCache::new());
            assert_eq!(read.map(|image| image.unread), unread.then_some(true), "{key}");
        }
    }

    /// Two placed drawings each link to a missing `logo.png` of their own, by its name or by a path that
    /// this system does not know. Once the files are there, each picture outputs its own.
    #[test]
    fn output_takes_the_file_beside_each_placed_drawing() {
        let dir = Folder::new("output-anchored");
        let preview = Arc::new(vectorcraft_doc::links::see_through_placeholder().unwrap());
        let hash = hash_bytes(&preview);
        for made in [format!("{hash}-{}", hash_bytes(b"logo.png")), dropped_path_key(&hash, "Disk:art:logo.png")] {
            let [one, two] = ["one", "two"].map(|folder| {
                let path = dir.file(&format!("{folder}-logo.png"));
                let mut d = Document::new(100.0, 100.0);
                let layer = d.default_layer();
                d.images.insert(made.clone(), ImageBlob { proxy: Some(preview.clone()), bytes: preview.clone(), ..ImageBlob::png(vec![]) });
                let im = ImageObject {
                    key: made.clone(),
                    width: 40,
                    height: 20,
                    xf: Affine::IDENTITY,
                    link: Some(LinkInfo { relative: Some("logo.png".into()), ..LinkInfo::new("logo.png") }),
                    placement: Default::default(),
                    pixels: None,
                };
                let id = d.alloc_id();
                d.insert(layer, 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
                anchor_missing_relative(&mut d, LinkBase::file(Some(&dir.file(&format!("{folder}/mark.fh9")))));
                let mut found = vec![];
                d.visit_images(|_, im| found.push(im.clone()));
                let [im] = found.as_slice() else { panic!("{} images", found.len()) };
                assert_eq!(d.images[&im.key].bytes, preview);
                let link = im.link.clone().unwrap();
                assert!(Path::new(&link.path).ends_with(format!("{folder}/logo.png")), "{}", link.path);
                write(&path, &png(4, 2, RED));
                for check in [OutputImageCheck::Original, OutputImageCheck::VerifyOriginal] {
                    let file = found_at(path.clone()).unwrap();
                    let read = recover_output_image(&im.key, &link, file, Some(&preview), check, &mut OutputImageCache::new());
                    assert_eq!(read.map(|image| image.unread), Some(true), "{}", im.key);
                }
                im.key.clone()
            });
            assert_ne!(one, two, "each picture has a stored image of its own");
            assert_eq!(dropped_path(&one), dropped_path(&made));
            assert_eq!(dropped_path(&two), dropped_path(&made));
        }
    }

    /// A placed document whose file has never been read has a key made of its preview and its link's path.
    #[test]
    fn a_never_read_placed_document_gets_the_key_for_the_path_its_link_is_moved_to() {
        let preview = Arc::new(b"preview".to_vec());
        let key = |link: &LinkInfo| key_for(&unread_preview_key(link, &preview).unwrap(), 3, false, PageBox::Crop);
        let link = LinkInfo { page: Some(3), ..LinkInfo::new("art/page.pdf") };
        let made = format!("{} 2", key(&link));
        let mut d = Document::new(100.0, 100.0);
        let layer = d.default_layer();
        d.images.insert(made.clone(), ImageBlob { proxy: Some(preview.clone()), bytes: preview.clone(), ..ImageBlob::png(vec![]) });
        let placed = PlacedDocument {
            link: link.clone(),
            key: made,
            bounding: false,
            page_box: PageBox::Crop,
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: PlacementOptions::default(),
        };
        let id = d.alloc_id();
        d.insert(layer, 0, Node::new(id, NodeKind::PlacedDocument(Box::new(placed)))).unwrap();

        anchor_links(&mut d, &BTreeMap::from([(link_place(&link), "/drawings/art/page.pdf".to_string())]));
        let NodeKind::PlacedDocument(p) = &d.node(id).unwrap().kind else { panic!("not a placed document") };
        let moved = LinkInfo { path: "/drawings/art/page.pdf".into(), ..link };
        assert_eq!((&p.link, &p.key), (&moved, &format!("{} 2", key(&moved))));
        assert_eq!(d.images[&p.key].bytes, preview);
    }

    #[test]
    fn output_rechecks_a_read_failure_with_an_unchanged_stamp() {
        let dir = Folder::new("output-temporary-read-failure");
        let path = dir.file("outer.vectorcraft");
        write(&path, b"placement bytes");
        let ((), mut files) = OutputFiles::capture(|| {
            watch_output_file(&path);
            // Model a sharing violation while the file's metadata remains readable.
            watch_output_read_failure(&path, super::super::place::document::MAX_FILE as u64);
        });
        std::fs::remove_file(&path).unwrap();
        files.assume_current_stamps();
        assert!(!files.changed(true), "a still-unreadable file does not invalidate the cache");
        write(&path, b"placement bytes");
        files.assume_current_stamps();
        assert!(!files.changed(false));
        assert!(files.changed(true), "the saved read failure is retried");
    }

    #[test]
    fn output_retries_a_file_there_was_no_memory_for_once_there_is() {
        let dir = Folder::new("output-no-memory");
        let path = dir.file("plate");
        write(&path, b"plate");
        let ((), files) = OutputFiles::capture(|| {
            watch_output_file(&path);
            watch_output_without_memory(&path);
        });
        let changed = |free| vectorcraft_doc::source::with_free(free, None, || files.changed(true));
        assert_eq!([Some(0), Some(1 << 40)].map(changed), [false, true]);
    }

    /// A large linked document with unchanged metadata can be retried once it fits in free memory.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn output_retries_large_linked_documents_when_memory_allows() {
        use super::super::place::document::MAX_FILE;
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

        let dir = Folder::new("output-memory-read-failure");
        let path = dir.file("large.vectorcraft");
        let max_size = MAX_FILE as u64;
        std::fs::File::create(&path).unwrap().set_len(max_size + 1).unwrap();
        let ((), files) = OutputFiles::capture(|| {
            watch_output_file(&path);
            watch_output_read_failure(&path, max_size);
        });
        let size = fileio::file_stamp(&path).unwrap().0;
        with_free(Some(0), None, || {
            assert!(!can_retry_output_read(size, max_size));
            assert!(!files.changed(true));
        });
        // Check eligibility without hashing the sparse file.
        assert!(with_free(Some(SPARE_MEMORY + size), None, || can_retry_output_read(size, max_size)));
        // A file with a limit of its own keeps it.
        assert!(!with_free(Some(SPARE_MEMORY + size), None, || can_retry_output_read(size, 4)));
    }

    /// Shrinking a file into the read allowance makes it eligible even with its current stamp.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn output_does_not_retry_oversized_failed_reads() {
        use vectorcraft_doc::source::with_free;

        let dir = Folder::new("output-oversized-read-failure");
        let path = dir.file("linked.vectorcraft");
        let max_size = super::super::place::document::MAX_FILE as u64;
        std::fs::File::create(&path).unwrap().set_len(max_size + 1).unwrap();
        let ((), mut files) = OutputFiles::capture(|| {
            watch_output_file(&path);
            watch_output_read_failure(&path, max_size);
        });
        assert!(!with_free(Some(0), None, || files.changed(true)));
        write(&path, b"art");
        files.assume_current_stamps();
        assert!(files.changed(true), "shrinking the file makes it eligible for preparation again");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn output_checks_plate_contents_even_with_unchanged_metadata() {
        let dir = Folder::new("output-plate-content");
        let path = dir.file("black.eps");
        write(&path, b"old artwork");
        let ((), mut files) = OutputFiles::capture(|| {
            watch_output_file(&path);
            watch_output_hash(&path, 11, || hash_bytes(b"old artwork"));
        });
        assert!(!files.changed(true));
        write(&path, b"new artwork");
        // Exercise the Windows case even on a filesystem that changes its inode timestamp.
        files.stamps.insert(path.clone(), output_file_stamp(&path));
        assert!(!files.changed(false));
        assert!(files.changed(true), "forced verification sees the changed plate");
        write(&path, b"old artwork");
        files.stamps.insert(path.clone(), output_file_stamp(&path));
        assert!(!files.changed(true), "restoring the old plate is not a content change");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn output_notices_a_file_that_replaces_one_of_its_size_and_times() {
        let dir = Folder::new("output-replaced-file");
        let (path, new) = (dir.file("black.eps"), dir.file("black.new"));
        write(&path, b"old artwork");
        write(&new, b"new artwork");
        let ((), files) = OutputFiles::capture(|| watch_output_file(&path));
        assert!(!files.changed(false));
        let meta = std::fs::metadata(&path).unwrap();
        let times = std::fs::FileTimes::new().set_modified(meta.modified().unwrap());
        #[cfg(windows)]
        let times = std::os::windows::fs::FileTimesExt::set_created(times, meta.created().unwrap());
        std::fs::File::options().write(true).open(&new).unwrap().set_times(times).unwrap();
        std::fs::rename(&new, &path).unwrap();
        assert!(files.changed(false));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn output_checks_recovered_main_files_even_with_unchanged_metadata() {
        use crate::tests::links::{open, place, save, session};

        let dir = Folder::new("output-recovered-file-content");
        let card = dir.file("card.vectorcraft");
        let photo = dir.file("photo.png");
        let job = dir.file("job.vectorcraft");
        let pixels = png(600, 300, RED);
        write(&photo, &pixels);
        let mut s = session();
        place(&mut s, &photo);
        save(&mut s, &card);
        let card_bytes = std::fs::read(&card).unwrap();
        let mut s = session();
        place(&mut s, &card);
        save(&mut s, &job);
        std::fs::remove_file(&card).unwrap();
        std::fs::remove_file(&photo).unwrap();
        open(&mut s, &job);
        write(&card, &card_bytes);
        write(&photo, &pixels);

        let st = s.doc().unwrap();
        let (_, mut files) = OutputFiles::capture(|| super::super::place::document::full_print_documents(&st.doc, &st.doc, LinkBase::of(st)));
        assert!(!files.changed(true), "the prepared artwork still matches its sources");
        let mut missed = vec![];
        for (path, bytes) in [(&photo, &pixels), (&card, &card_bytes)] {
            let mut changed = bytes.clone();
            changed[0] ^= 1;
            write(path, &changed);
            // Windows can keep the same timestamps after a same-size rewrite.
            files.stamps.insert(path.clone(), output_file_stamp(path));
            assert!(!files.changed(false), "polling only checks metadata");
            if !files.changed(true) {
                missed.push(path);
            }
            write(path, bytes);
            files.stamps.insert(path.clone(), output_file_stamp(path));
            assert!(!files.changed(true), "restoring the original bytes makes the preview valid");
        }
        std::fs::remove_file(&photo).unwrap();
        files.stamps.insert(photo.clone(), None);
        assert!(missed.is_empty() && files.changed(true), "missed rewrites: {missed:?}; a failed read must also invalidate the preview");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn output_checks_rejected_placement_copies_for_same_metadata_repairs() {
        use crate::tests::links::{place, save, session};

        let dir = Folder::new("output-rejected-placement-copy");
        let card = dir.file("primary/card.vectorcraft");
        let copy = dir.file("backup/card.vectorcraft");
        let photo = dir.file("primary/photo.png");
        let pixels = png(600, 300, RED);
        write(&photo, &pixels);
        let mut source = session();
        place(&mut source, &photo);
        save(&mut source, &card);
        let original = std::fs::read(&card).unwrap();
        write(&copy, &original);
        std::fs::remove_file(&photo).unwrap();
        write(&dir.file("backup/photo.png"), &pixels);

        let mut job = session();
        job.execute("file.place", &json!({"path": card, "at": [200, 150]})).unwrap();
        let hidden = job.execute("layer.new", &json!({"top": true})).unwrap()["id"].clone();
        job.execute("layer.setCurrent", &json!({"id": hidden})).unwrap();
        let duplicate = job.execute("file.place", &json!({"path": copy, "at": [200, 150]})).unwrap();
        let duplicate = NodeId(duplicate["ids"][0].as_u64().unwrap());
        job.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
        let mut rejected = original.clone();
        rejected[0] ^= 1;
        write(&copy, &rejected);

        let warning = "linked image output as its preview";
        let print = |job: &mut Session| job.execute("file.print", &json!({})).unwrap()["warnings"].to_string();
        assert!(print(&mut job).contains(warning), "the rejected copy cannot supply the nested image");
        let (_, mut files) = OutputFiles::capture(|| {
            let st = job.doc().unwrap();
            drop(super::super::place::document::full_print_documents(&st.doc, &st.doc, LinkBase::of(st)));
        });
        let node = job.doc().unwrap().doc.node(duplicate).unwrap();
        let NodeKind::PlacedDocument(placement) = &node.kind else { panic!("expected the copied placement") };
        let (rejected, mut callback_files) = OutputFiles::capture(|| super::super::place::document::read_file_again(placement));
        assert!(rejected.is_none(), "the reader also rejects the changed main file");
        assert!(!files.changed(true), "the rejected bytes still match the preview dependency");
        write(&copy, &original);
        files.stamps.insert(copy.clone(), output_file_stamp(&copy));
        assert!(!files.changed(false), "the repaired copy kept the tracked metadata");
        assert!(!print(&mut job).contains(warning), "the repaired copy supplies the nested image");
        assert!(files.changed(true), "submission must see the same-metadata repair");
        callback_files.stamps.insert(copy.clone(), output_file_stamp(&copy));
        assert!(!callback_files.changed(false) && callback_files.changed(true), "the direct reader must also track a same-metadata repair");
    }

    #[test]
    fn svg_href_reuses_read_results_even_when_decoding_fails() {
        let dir = Folder::new("svg-href-read-result");
        let path = dir.file("photo.png");
        let link = LinkInfo::new(path.clone());
        let bytes = b"not a readable image format";
        write(&path, bytes);
        let mut cache = OutputImageCache::new();
        cache.svg_reads = Some(BTreeMap::new());
        assert!(cache.cached(&mut found_at(path.clone()).unwrap()).is_none());
        std::fs::remove_file(&path).unwrap();
        assert_eq!(readable_svg_href(&link, LinkBase::default(), &mut cache), Some((path.clone(), hash_bytes(bytes))));

        let mut fresh = OutputImageCache::new();
        fresh.svg_reads = Some(BTreeMap::new());
        assert_eq!(readable_svg_href(&link, LinkBase::default(), &mut fresh), None);
        write(&path, bytes);
        assert_eq!(readable_svg_href(&link, LinkBase::default(), &mut fresh), None, "a failed read is also reused during the pass");

        let checks = SvgLinkChecks::default();
        let mut next_export = OutputImageCache::for_art(OutputArt::AllWithReadableLinks(&checks));
        assert_eq!(readable_svg_href(&link, LinkBase::default(), &mut next_export), Some((path, hash_bytes(bytes))));
    }

    #[test]
    fn output_groups_reuse_a_decoded_candidate_but_verify_their_own_keys() {
        let dir = Folder::new("shared-output-candidate");
        let path = dir.file("photo.png");
        write(&path, &png(40, 20, RED));
        let mut cache = OutputImageCache::new();
        let file = || found_at(path.clone()).unwrap();
        let first = cache.cached(&mut file()).unwrap();
        let link = LinkInfo::new(path.clone());
        assert!(read_output_image("wrong-key", &link, file(), None, OutputImageCheck::Alternate, &mut cache).is_none());
        let key = first.image.blob.content_key();
        let found = read_output_image(&key, &link, file(), None, OutputImageCheck::Alternate, &mut cache).unwrap();
        assert_eq!(found.image.blob.content_key(), key);
        assert!(Arc::ptr_eq(&first, &cache.cached(&mut file()).unwrap()));
    }

    /// A file found away from its stored path is the source when its bytes hash as the link's do,
    /// though its pixels were stored under another key; one with other bytes isn't.
    #[test]
    fn output_takes_an_alternate_file_with_the_links_hash() {
        let dir = Folder::new("output-alternate-hash");
        let path = dir.file("photo.png");
        let bytes = png(40, 20, RED);
        write(&path, &bytes);
        let mut cache = OutputImageCache::new();
        let mut read = |hash: String| {
            let link = LinkInfo { hash: Some(hash), ..LinkInfo::new(path.clone()) };
            read_output_image("img0123456789abcdef", &link, found_at(path.clone()).unwrap(), None, OutputImageCheck::Alternate, &mut cache)
        };
        assert_eq!(read(hash_bytes(&bytes)).unwrap().image.key, "img0123456789abcdef");
        assert!(read(hash_bytes(b"another file")).is_none());
    }

    /// An image key that no test file's pixels have, as one stored under an older conversion.
    const OLD_KEY: &str = "img0123456789abcdef";

    /// A document of linked images that share [`OLD_KEY`] and a 4 × 2 preview: one of the file at each
    /// path in `dir`, recording the hash of the bytes given with it. The last one is searched first.
    fn linked_under_old_key(dir: &Folder, links: &[(&str, &[u8])]) -> Document {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.default_layer();
        let preview = Arc::new(png(4, 2, RED));
        d.images.insert(OLD_KEY.into(), ImageBlob { proxy: Some(preview.clone()), bytes: preview, ..ImageBlob::png(vec![]) });
        for (name, bytes) in links {
            let link = LinkInfo { hash: Some(hash_bytes(bytes)), ..LinkInfo::new(dir.file(name)) };
            let im = ImageObject {
                key: OLD_KEY.into(),
                width: 40,
                height: 20,
                xf: Affine::IDENTITY,
                link: Some(link),
                placement: Default::default(),
                pixels: None,
            };
            let id = d.alloc_id();
            d.insert(layer, 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
        }
        d
    }

    /// A DCS file in place is verified against its own link's hash for an SVG href, though it can't
    /// stand for the other link that shares its key.
    #[test]
    fn a_shared_key_does_not_count_against_the_svg_href_of_a_dcs_file() {
        let dir = Folder::new("svg-shared-key");
        let bytes = crate::tests::dcs::two_plates();
        let path = dir.file("two.eps");
        write(&path, &bytes);
        let d = linked_under_old_key(&dir, &[("two.eps", &bytes), ("missing.eps", b"another file")]);
        let checks = SvgLinkChecks::default();
        let art = OutputArt::AllWithReadableLinks(&checks);
        let mut cache = OutputImageCache::for_art(art);
        let base = dir.file("art.vectorcraft");
        let (out, _) = output_linked_images_with_cache(&d, &d, LinkBase::file(Some(&base)), false, art, OutputSearch::All, &mut cache);
        assert!(out.images[OLD_KEY].is_proxy(), "the two links record different files");
        let checked = cache.svg_plate_checks.iter().find(|((_, (href, ..)), _)| *href == path).map(|(_, verified)| *verified);
        assert_eq!(checked, Some(true));
    }

    /// Links that share an image key stored under an older conversion take a moved file only when all
    /// of them record its bytes, those of the exported art and not of the rest of the document. When
    /// they record different files, one can't stand for the other, and they keep the preview, with a
    /// warning. A link whose own file is where it was keeps its path.
    #[test]
    fn output_takes_a_moved_file_only_when_every_link_of_its_key_records_it() {
        let dir = Folder::new("output-shared-key");
        let (one, two) = (png(40, 20, RED), png(40, 20, [0, 0, 255]));
        write(&dir.file("one.png"), &one);
        write(&dir.file("two.png"), &two);
        let base = dir.file("art.vectorcraft");
        let linked = |links: &[(&str, &[u8])]| linked_under_old_key(&dir, links);
        let output = |d: &Document, sources: &Document| {
            let (out, warnings) = full_linked_images(d, sources, LinkBase::file(Some(&base)));
            let mut paths = vec![];
            out.visit_images(|_, im| paths.extend(im.link.as_ref().map(|link| link.path.clone())));
            paths.sort();
            (out.images[OLD_KEY].bytes.to_vec(), warnings.len(), paths)
        };
        let same = linked(&[("moved/one.png", &one), ("moved/two.png", &one)]);
        let (bytes, warnings, _) = output(&same, &same);
        assert!(bytes == one && warnings == 0, "both record the file that is found");
        let mixed = linked(&[("moved/one.png", &one), ("moved/two.png", &two)]);
        let (bytes, warnings, _) = output(&mixed, &mixed);
        assert!(bytes == png(4, 2, RED) && warnings == 1, "they record different files");
        let in_place = linked(&[("one.png", &one), ("two.png", &two)]);
        let (_, warnings, paths) = output(&in_place, &in_place);
        assert_eq!((warnings, paths), (0, vec![dir.file("one.png"), dir.file("two.png")]), "each keeps its own path");
        std::fs::remove_file(dir.file("two.png")).unwrap();
        let (bytes, warnings, _) = output(&linked(&[("moved/two.png", &two)]), &mixed);
        assert!(bytes == png(4, 2, RED) && warnings == 1, "the file of a link that isn't exported");
    }

    #[test]
    fn groups_of_one_file_share_one_decoded_image() {
        let dir = Folder::new("shared-read");
        let path = dir.file("pic.png");
        write(&path, &png(40, 20, RED));
        let (mut reads, base) = (ImageReads::new(), LinkInfo::new(path.clone()));
        let mut read = || read_image(&mut found_at(path.clone()).unwrap(), &base, None, &mut reads).unwrap().1;
        let (a, b) = (read(), read());
        assert!(Arc::ptr_eq(&a.blob.bytes, &b.blob.bytes), "one retained copy of the bytes");
        // A changed file is decoded again.
        write(&path, &png(40, 20, [1, 2, 3]));
        let c = read();
        assert!(!Arc::ptr_eq(&a.blob.bytes, &c.blob.bytes));
    }

    /// The image or placed document read for a link keeps the buffer its file was read into.
    #[test]
    fn what_is_read_for_a_link_keeps_the_files_buffer() {
        let dir = Folder::new("kept-buffer");
        let (picture, card) = (dir.file("pic.png"), dir.file("card.vectorcraft"));
        write(&picture, &png(40, 20, RED));
        write(&card, &vectorcraft_format::save_file(&Document::new(40.0, 20.0)));
        let mut d = Document::new(100.0, 100.0);
        let layer = d.default_layer();
        let image = ImageObject {
            key: "pic".into(),
            width: 40,
            height: 20,
            xf: Affine::IDENTITY,
            link: Some(LinkInfo::new(picture)),
            placement: PlacementOptions::default(),
            pixels: None,
        };
        let placed = PlacedDocument {
            link: LinkInfo { page: Some(1), ..LinkInfo::new(card) },
            key: "card".into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: PlacementOptions::default(),
        };
        for kind in [NodeKind::Image(Box::new(image)), NodeKind::PlacedDocument(Box::new(placed))] {
            let id = d.alloc_id();
            d.insert(layer, 0, Node::new(id, kind)).unwrap();
        }
        let groups = groups(&d, None);
        assert_eq!(groups.len(), 2);
        for g in groups {
            let mut found = found_at(g.link.path.clone()).unwrap();
            // A placed document is not read when it is longer than there is free memory for.
            if g.document.is_some() {
                use super::super::place::document::{MAX_FILE, no_room};
                let size = std::mem::replace(&mut found.size, MAX_FILE as u64 + 1);
                let mut reads = ImageReads::new();
                let (read, seen) = fileio::touched(|| {
                    vectorcraft_doc::source::with_free(Some(0), None, || read_for(&d, &mut found, &g, "links.update", &mut reads))
                });
                let error = read.err().unwrap().to_string();
                assert!(error.contains(&no_room()), "{error}");
                assert!(!seen.contains(&found.path), "the file is refused before probing it");
                found.size = size;
            }
            let bytes = found.read().unwrap();
            found.bytes = Some(bytes.clone());
            let kept = match read_for(&d, &mut found, &g, "links.update", &mut ImageReads::new()).unwrap() {
                Read::Image((_, img)) => img.blob.bytes,
                Read::Document(_, source) => source.blob.bytes,
            };
            assert!(Arc::ptr_eq(&kept, &bytes), "{}", g.link.path);
        }
    }

    /// The pixels the document holds stand for a missing file in a package, and an embedded image is
    /// written in its own format, without a copy of them.
    #[test]
    fn a_document_shares_the_pixels_it_holds() {
        let dir = Folder::new("held-pixels");
        let mut d = Document::new(100.0, 100.0);
        let (id, layer) = (d.alloc_id(), d.default_layer());
        let image = ImageObject {
            key: "pic".into(),
            width: 40,
            height: 20,
            xf: Affine::IDENTITY,
            link: Some(LinkInfo::new(dir.file("gone.png"))),
            placement: PlacementOptions::default(),
            pixels: None,
        };
        d.insert(layer, 0, Node::new(id, NodeKind::Image(Box::new(image)))).unwrap();
        d.images.insert("pic".into(), ImageBlob::png(png(40, 20, RED)));
        let blob = &d.images["pic"];
        let files = linked_files(&d, LinkBase::default());
        let [file] = files.as_slice() else { panic!("one linked file") };
        assert_eq!(file.found_path, None);
        assert!(file.read().is_some_and(|bytes| Arc::ptr_eq(&bytes, &blob.bytes)));
        assert!(Arc::ptr_eq(&unembed_bytes(blob, "png", false, false).unwrap(), &blob.bytes));
    }

    /// Links to files missing at one path are one file when the document holds the same bytes for them,
    /// under one key or several (as pages of a file have), or keeps the hash of those bytes. Other bytes
    /// are another file.
    #[test]
    fn missing_files_are_told_apart_by_the_bytes_held() {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.default_layer();
        let (red, blue) = (png(40, 20, RED), png(40, 20, [0, 0, 255]));
        let mut preview = ImageBlob::png(png(20, 10, RED));
        preview.proxy = Some(preview.bytes.clone());
        // A preview is met before the bytes it is of, and one after them.
        let shown = [
            ("preview", preview.clone(), Some(hash_bytes(&red))),
            ("one", ImageBlob::png(red.clone()), None),
            ("two", ImageBlob::png(red.clone()), None),
            ("other", ImageBlob::png(blue.clone()), None),
            ("small", preview, Some(hash_bytes(&red))),
        ];
        for (key, blob, hash) in shown {
            let image = ImageObject {
                key: key.into(),
                width: 40,
                height: 20,
                xf: Affine::IDENTITY,
                link: Some(LinkInfo { relative: Some(format!("{key}/gone.png")), hash, ..LinkInfo::new("/no/such/gone.png".to_string()) }),
                placement: PlacementOptions::default(),
                pixels: None,
            };
            let id = d.alloc_id();
            d.insert(layer, 0, Node::new(id, NodeKind::Image(Box::new(image)))).unwrap();
            d.images.insert(key.into(), blob);
        }
        let files = linked_files(&d, LinkBase::default());
        let mut read: Vec<_> = files
            .iter()
            .map(|file| {
                let mut relatives: Vec<_> = file.links.iter().filter_map(|((_, relative), _)| relative.as_deref()).collect();
                relatives.sort_unstable();
                (relatives, file.read().unwrap().to_vec())
            })
            .collect();
        read.sort_by(|a, b| a.0.cmp(&b.0));
        let same = vec!["one/gone.png", "preview/gone.png", "small/gone.png", "two/gone.png"];
        assert_eq!(read, [(same, red), (vec!["other/gone.png"], blue)]);
    }

    /// The colors of inks that became RGB are those of the content they were read from: groups that show
    /// the same content share them, and a file that changes between two groups to one without inks has
    /// none.
    #[test]
    fn ink_colors_belong_to_the_content_a_group_reads() {
        use vectorcraft_color::cms::{Cms, ColorSettings, GENERIC_CMYK};
        use vectorcraft_render::encode::tiff::{ByteOrder, Compression, Image, Layout, Photometric, write as tiff};
        let dir = Folder::new("ink-colors-content");
        let path = dir.file("pic.tif");
        let data = [0u8, 128, 0, 200, 128].repeat(16);
        let image = Image { width: 4, height: 4, data: &data, photometric: Photometric::Separated, samples: 5, bits: 8, alpha: true };
        let inks = tiff(&image, &Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi: 72.0, icc: None, xmp: None }).unwrap();
        let cms = Cms::new(&ColorSettings { cmyk: GENERIC_CMYK.into(), ..Default::default() }).unwrap();
        let policies = fileio::ImagePolicies::with(Arc::new(cms));
        let d = linked_under_old_key(&dir, &[("pic.tif", &inks)]);
        let group = &groups(&d, None)[0];
        let mut reads = AheadReads::default();
        let mut has_inks = |bytes: &[u8]| {
            write(&path, bytes);
            read_ahead(group, LinkBase::file(None), &policies, &mut reads).unwrap().inks.is_some()
        };
        assert!(has_inks(&inks), "decoded");
        assert!(has_inks(&inks), "the image of the first read");
        assert!(!has_inks(&png(4, 4, RED)), "a file without inks");
        assert!(has_inks(&inks), "decoded again");
    }

    /// A file read ahead of an embed is read again for other color settings only while it holds the
    /// content that was read: when another program has replaced it since, the embed keeps the image it
    /// read, with the colors that image had and the note about them.
    #[test]
    fn an_embed_keeps_the_file_it_read_when_the_file_is_replaced_before_its_inks_change_color() {
        use vectorcraft_color::cms::{Cms, ColorSettings, DEVICE_CMYK, GENERIC_CMYK};
        use vectorcraft_render::encode::tiff::{ByteOrder, Compression, Image, Layout, Photometric, write as tiff};
        let dir = Folder::new("ink-colors-replaced");
        let path = dir.file("pic.tif");
        let inks = |width: u32, height: u32| {
            let data = [0u8, 128, 0, 200, 128].repeat((width * height) as usize);
            let image = Image { width, height, data: &data, photometric: Photometric::Separated, samples: 5, bits: 8, alpha: true };
            tiff(&image, &Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi: 72.0, icc: None, xmp: None }).unwrap()
        };
        let policies =
            |cmyk: &str| fileio::ImagePolicies::with(Arc::new(Cms::new(&ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap()));
        let first = inks(4, 4);
        write(&path, &first);
        let d = linked_under_old_key(&dir, &[("pic.tif", &first)]);
        let shown = || EmbedShown { images: vec![], files: groups(&d, None), path: None, links_from: None };
        // Whether the note is given, and the size and the content of the image embedded.
        let embedded = |read: &EmbedRead| {
            let ahead = read.files.values().next().unwrap().as_ref().unwrap();
            let (link, img) = &ahead.read;
            let noted = ahead.inks.as_ref().and_then(fileio::InkColors::note).is_some();
            (noted, (img.width, img.height), link.hash.clone(), img.blob.bytes.clone())
        };
        let ahead = || EmbedRead::make(EmbedLinks(vec![]), policies(GENERIC_CMYK), shown(), FileReads::new(), MadeImages::new()).unwrap();
        let read = ahead();
        let before = embedded(&read);
        let device = policies(DEVICE_CMYK);
        assert!(!read.follows(&device), "the inks have other colors there");

        // A file with inks, and one without.
        for other in [inks(2, 8), png(40, 20, RED)] {
            write(&path, &first);
            let read = ahead();
            write(&path, &other);
            let read = read.with_shown(policies(DEVICE_CMYK), shown()).unwrap();
            assert!(read.files.values().flatten().all(|ahead| ahead.follows(&device)), "not tried again");
            let (noted, size, hash, bytes) = embedded(&read);
            assert!(noted, "the image keeps its old colors, and the note tells it");
            assert_eq!((size, hash), (before.1, before.2.clone()), "the file that was read");
            assert!(bytes == before.3, "the pixels that were read");
        }

        write(&path, &first);
        let read = ahead().with_shown(policies(DEVICE_CMYK), shown()).unwrap();
        let (noted, size, _, bytes) = embedded(&read);
        assert_eq!((noted, size), (false, before.1), "the same file is read again");
        assert!(bytes != before.3, "with the colors of its inks there");
    }

    #[test]
    fn renamed_dcs_preview_verifies_the_final_plates_after_another_rename() {
        let mut original = super::super::place::dcs::raster(&crate::tests::dcs::two_plates(), None).unwrap().blob;
        original.proxy = Some(Arc::new(png(1, 1, RED)));
        let mut link = LinkInfo::new("pic.eps");
        let ink = "PANTONE 185 C";
        link.plate_names.insert(ink.into(), "Ink 2".into());
        let first = apply_plate_names(original.clone(), &link).unwrap();
        let stored = linked_image_key(first.content_key(), &link);
        let twice = rename_image_plates(&first, &BTreeMap::from([("Ink 2".into(), "Ink 3".into())])).unwrap().unwrap();
        let preview = twice.proxy.as_ref().unwrap().as_slice();

        link.plate_names.insert(ink.into(), "Ink 3".into());
        let candidate = apply_plate_names(original.clone(), &link).unwrap();
        assert!(matches_output_image(&stored, &link, &original, &candidate, Some(preview)));
        link.plate_names.insert(ink.into(), "Ink 2".into());
        assert!(!matches_output_image(&stored, &link, &original, &first, Some(preview)));
    }

    /// Links with different relative paths have distinct read-ahead keys. A surviving link keeps
    /// its key when the other link is removed.
    #[test]
    fn a_file_read_ahead_is_not_another_links_file_once_its_link_is_gone() {
        let mut d = Document::new(612.0, 792.0);
        let layer = d.default_layer();
        let [plain, relative] = [None, Some("art/pic.png".to_string())].map(|relative| {
            let im = ImageObject {
                key: "pic".into(),
                width: 1,
                height: 1,
                xf: Affine::IDENTITY,
                link: Some(LinkInfo { relative, ..LinkInfo::new("/gone/pic.png") }),
                placement: Default::default(),
                pixels: None,
            };
            let id = d.alloc_id();
            d.insert(layer, 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
            id
        });
        let files = |d: &Document, id: NodeId| groups_by_relative(d, Some(&[id])).iter().map(Group::file_read).collect::<Vec<_>>();
        let read = files(&d, plain);
        assert_eq!(read.len(), 1);
        let surviving = files(&d, relative);
        assert_eq!(surviving.len(), 1);
        assert_ne!(surviving, read);
        d.remove(plain).unwrap();
        assert_eq!(files(&d, relative), surviving);
    }

    /// Identical plate lists beside one file count once until the list changes.
    #[test]
    fn plate_bytes_counts_the_plates_beside_one_file_once() {
        let dir = Folder::new("plate-bytes");
        for file in ["pic.eps", "other/pic.eps"] {
            write(&dir.file(file), b"%!PS");
        }
        let link = |relative: &str| PlateLink {
            ids: vec![],
            link: LinkInfo { relative: Some(relative.into()), ..LinkInfo::new(r"\\192.0.2.1\share\pic.eps") },
            files: vec![PlateFile { name: "pic.C".into(), size: 100, modified: 0, hash: Some("plate".into()) }],
        };
        let doc = dir.file("doc.vectorcraft");
        let base = LinkBase::file(Some(&doc));
        assert_eq!(plate_bytes(&[link("pic.eps"), link("gone/pic.eps")], base), 100, "the second is found by its name");
        assert_eq!(plate_bytes(&[link("pic.eps"), link("other/pic.eps")], base), 200);
        let more = || {
            let mut more = link("gone/pic.eps");
            more.files.push(PlateFile { name: "pic.M".into(), size: 50, modified: 0, hash: Some("magenta".into()) });
            more
        };
        assert_eq!(plate_bytes(&[link("pic.eps"), more()], base), 250);
        assert_eq!(plate_bytes(&[link("pic.eps"), more(), link("pic.eps")], base), 350);
    }

    #[test]
    fn plate_checks_use_each_links_recorded_plate_size() {
        let dir = Folder::new("plate-checks");
        write(&dir.file("pic.eps"), b"%!PS");
        let plate_path = dir.file("pic.C");
        write(&plate_path, b"%!PS");
        let (_, modified) = file_stamp(&plate_path).unwrap();
        let hash = vectorcraft_doc::links::hash_bytes(b"%!PS");
        let link = |id, relative: &str, size| PlateLink {
            ids: vec![NodeId(id)],
            link: LinkInfo { relative: Some(relative.into()), ..LinkInfo::new(r"\\192.0.2.1\share\pic.eps") },
            files: vec![PlateFile { name: "pic.C".into(), size, modified: modified.unwrap_or(0), hash: Some(hash.clone()) }],
        };
        let doc = dir.file("doc.vectorcraft");
        let base = LinkBase::file(Some(&doc));
        let links = [link(1, "pic.eps", 4), link(2, "a/pic.eps", 4), link(3, "b/pic.eps", 5), link(4, "c/pic.eps", 5)];
        let checks = check_plate_links(&links[..3], base, None);
        assert_eq!(checks.changed, BTreeSet::from([NodeId(3)]));
        assert_eq!(checks.pending, BTreeSet::new());

        let [first, second, third, equal] = links;
        let checks = check_plate_links(&[third, equal, first, second], base, None);
        assert_eq!(checks.changed, BTreeSet::from([NodeId(3), NodeId(4)]));
        assert_eq!(checks.pending, BTreeSet::new());
    }

    /// Many objects of one file and content that each keep a relative path of their own make one
    /// group, which lists every other relative path once, in the order the objects are stored.
    #[test]
    fn a_group_lists_each_other_relative_path_once_in_stored_order() {
        let mut d = Document::new(612.0, 792.0);
        let layer = d.default_layer();
        let relatives: Vec<String> = (0..2_000).map(|i| format!("art/{}/pic.png", i % 1_000)).collect();
        for r in &relatives {
            let link = LinkInfo { relative: Some(r.clone()), ..LinkInfo::new("/art/pic.png") };
            let im = ImageObject {
                key: "pic".into(),
                width: 1,
                height: 1,
                xf: Affine::IDENTITY,
                link: Some(link),
                placement: Default::default(),
                pixels: None,
            };
            let id = d.alloc_id();
            d.insert(layer, 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
        }
        let groups = groups(&d, None);
        assert_eq!(groups.len(), 1);
        let g = &groups[0];
        assert_eq!(g.ids.len(), 2_000);
        // Objects inserted at index 0 are stored last to first.
        let first = g.link.relative.clone();
        let mut expected: Vec<Option<String>> = vec![];
        for r in relatives.iter().rev().cloned().map(Some) {
            if r != first && !expected.contains(&r) {
                expected.push(r);
            }
        }
        assert_eq!(expected.len(), 999);
        assert_eq!(g.other_relatives, expected);
    }

    #[test]
    fn unembed_names_a_file_after_the_image_with_only_characters_a_file_name_holds() {
        for (name, stem) in [
            ("photo.png", "photo"),
            ("Image", "Image"),
            ("../../etc/passwd", "passwd"),
            ("C:\\art\\logo.tif", "logo"),
            ("a:b*c?d\"e<f>g|h", "a_b_c_d_e_f_g_h"),
            ("tab\there", "tab_here"),
            ("  name. .png", "name"),
            ("..", "Image"),
            ("", "Image"),
            (".hidden", ".hidden"),
            ("CON.png", "CON_"),
            ("lpt1", "lpt1_"),
            ("COM0", "COM0"),
            ("console", "console"),
        ] {
            assert_eq!(unembed_stem(name), stem, "{name:?}");
        }
        let accents = "é".repeat(200);
        assert_eq!(unembed_stem(&accents), "é".repeat(75));
        assert_eq!(unembed_stem(&format!("a{accents}")), format!("a{}", "é".repeat(74)));
    }

    /// The art an SVG writes, and the document its images are looked for in, have one copy of an opacity
    /// mask that objects of the layers and of a pattern share, without the hidden object in it.
    #[test]
    fn the_written_art_of_an_svg_shares_the_opacity_masks_the_objects_share() {
        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let mut out_of_sight = square(101);
        out_of_sight.visible = false;
        let art = Node::group(NodeId(100), vec![Arc::new(out_of_sight), Arc::new(square(102))]);
        let mask = vectorcraft_doc::OpacityMask::new(art, true);
        let masked = |id| square(id).with_mask(Some(Box::new(mask.clone())));
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        for id in 200..203 {
            d.insert(Some(layer), usize::MAX, masked(id)).unwrap();
        }
        d.patterns.push(vectorcraft_doc::PatternDef::new("Marks", vec![Arc::new(masked(210)), Arc::new(masked(211))]));
        let mut filled = square(203);
        filled.appearance = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Marks"), vectorcraft_color::Paint::None, 0.0).into();
        d.insert(Some(layer), usize::MAX, filled).unwrap();

        let art_of = |n: &Node| n.extras().mask.as_deref().map(|m| m.art.clone());
        let check = |layers: Vec<&Node>, patterns: &[vectorcraft_doc::PatternDef], members: &[u64]| {
            let objects = layers.iter().filter_map(|l| l.children()).flatten();
            let arts: Vec<_> = objects.chain(patterns.iter().flat_map(|p| &p.art)).filter_map(|n| art_of(n)).collect();
            assert_eq!(arts.len(), 5);
            assert_eq!(arts.iter().filter(|a| Arc::ptr_eq(a, &arts[0])).count(), 5);
            let ids: Vec<u64> = arts[0].children().unwrap().iter().map(|c| c.id.0).collect();
            assert_eq!(ids, members);
        };
        for (hidden, members) in [(false, &[102][..]), (true, &[101, 102][..])] {
            let (written, placed) = svg_written_with_placed(&d, hidden, false);
            assert!(placed.is_empty());
            check(written.nodes.iter().collect(), &written.patterns, members);
            let doc = holding(written, placed);
            check(doc.layers.iter().map(|l| &**l).collect(), &doc.patterns, members);
        }
        let tiny = svg_written_art(&d, false, true);
        assert_eq!(tiny.nodes[0].children().unwrap().iter().filter(|n| n.extras().mask.is_none()).count(), 4);
    }

    /// The template source in an opacity mask that objects of the layers and of a pattern share gets its name
    /// once the definitions are written, so the written objects have one named mask.
    #[test]
    fn a_template_source_in_a_shared_mask_is_named_after_the_svg_art_is_written() {
        use vectorcraft_doc::{RepeatKind, RepeatSpec, Symbol, SymbolVariant};

        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let instance = Node::new(NodeId(100), NodeKind::SymbolInstance { symbol: "Changed".into(), xf: Affine::IDENTITY });
        let mut repeat = RepeatSpec::repeater(vec![Arc::new(instance)], Arc::new(square(101)));
        let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("expected a Repeater") };
        grid.geometry = vectorcraft_doc::repeater::RepeaterGeometry::Template;
        let mask = vectorcraft_doc::OpacityMask::new(Node::new(NodeId(102), NodeKind::Repeat(repeat)), true);
        let masked = |id| square(id).with_mask(Some(Box::new(mask.clone())));

        let mut d = Document::new(100.0, 100.0);
        d.symbols = [("Card", 110), ("Changed", 111)].map(|(name, id)| Symbol { name: name.into(), art: Arc::new(square(id)), dynamic: true }).into();
        d.set_symbol_variant("Changed", Some(&SymbolVariant { of: "Card".into(), swaps: vec![] }));
        d.patterns.push(vectorcraft_doc::PatternDef::new("Marks", vec![Arc::new(masked(210)), Arc::new(masked(211))]));
        let mut filled = square(203);
        filled.appearance = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Marks"), vectorcraft_color::Paint::None, 0.0).into();
        let layer = d.layers[0].id;
        for object in [masked(200), masked(201), filled] {
            d.insert(Some(layer), usize::MAX, object).unwrap();
        }

        let (written, _) = svg_written_with_placed(&d, false, false);
        let objects = written.nodes[0].children().unwrap().iter().chain(&written.patterns[0].art);
        let arts: Vec<&Arc<Node>> = objects.filter_map(|n| n.extras().mask.as_deref()).map(|m| &m.art).collect();
        assert_eq!(arts.len(), 4);
        assert_eq!(arts.iter().filter(|art| Arc::ptr_eq(art, arts[0])).count(), 4);
        let NodeKind::Repeat(named) = &arts[0].kind else { panic!("expected a Repeater") };
        assert_eq!(named.source[0].name.as_deref(), Some("Card"));
    }

    /// A document assigned a CMYK profile with an object for each of `through_own`, which all link to one
    /// file of `ink`. The file embeds an uncoated CMYK profile, and `through_own` says whether the
    /// object shows the ink through that profile. The image has a preview through `document_profile`.
    fn linked_ink(through_own: &[bool], ink: [u8; 4], document_profile: &str) -> Document {
        use vectorcraft_render::encode::tiff::{ByteOrder, Compression, Image, Layout, Photometric, write};

        let side = vectorcraft_doc::links::PROXY_SIZE + 1;
        let data = ink.repeat((side * side) as usize);
        let image = Image { width: side, height: side, data: &data, photometric: Photometric::Separated, samples: 4, bits: 8, alpha: false };
        let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        let layout = Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi: 72.0, icc: Some(&icc), xmp: None };
        let blob = ImageBlob::new("image/tiff", write(&image, &layout).unwrap());

        let mut d = Document::new(300.0, 300.0);
        d.color_profiles.cmyk = Some(document_profile.into());
        let blob = ShownInks::in_document(&d, false).preview(blob);
        d.images.insert("inks".into(), blob);
        for &through_own in through_own {
            let object = ImageObject {
                key: "inks".into(),
                width: side,
                height: side,
                xf: Affine::IDENTITY,
                link: Some(LinkInfo::new("inks.tif")),
                placement: Default::default(),
                pixels: None,
            };
            let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(object)));
            n.extras_mut().embedded_profile = through_own;
            d.insert(Some(d.layers[0].id), 0, n).unwrap();
        }
        d
    }

    /// The previews a copy of `d` stores, and how many of them were made for the copy.
    fn stored_previews(d: &Document) -> (Vec<Arc<Vec<u8>>>, usize) {
        let before = INK_PREVIEWS_MADE.get();
        let previews = with_previews_apart(d).images.values().map(|b| b.proxy.clone().expect("a preview")).collect();
        (previews, INK_PREVIEWS_MADE.get() - before)
    }

    /// A CMYK image linked through the document's profile and through its own gets its two previews
    /// once for all copies of the document, and new ones when the document's profile changes. A copy
    /// made from the kept previews is the same as the first.
    #[test]
    fn copies_of_a_document_share_the_two_previews_of_a_linked_image() {
        let mut d = linked_ink(&[false, true], [0, 255, 0, 0], cms::FOGRA51_CMYK);
        let (first, made) = stored_previews(&d);
        assert_eq!((first.len(), made), (2, 1), "the one the file was read with, and one through its own profile");
        assert_ne!(first[0], first[1], "the profiles show the ink in different colors");
        assert_eq!(stored_previews(&d), (first.clone(), 0), "the next copy");

        d.color_profiles.cmyk = Some(cms::DEVICE_CMYK.into());
        let (other, made) = stored_previews(&d);
        assert_eq!((other.len(), made), (2, 2), "another profile of the document");
        assert_ne!(other, first);
    }

    /// An image that objects show both through the document's profile and through its own is stored whole
    /// when one of its two previews can't be made, here for lack of memory.
    #[test]
    fn a_copy_keeps_full_inks_when_only_one_of_two_previews_is_available() {
        let d = linked_ink(&[false, true], [0, 255, 0, 0], cms::FOGRA51_CMYK);
        let blob = &d.images["inks"];
        let open = blob.proxy.as_ref().expect("a preview through the document's profile");
        let copy = vectorcraft_doc::cmyk::with_image_room(1024, || {
            assert_eq!(ShownInks::in_document(&d, false).stored_preview(blob).as_ref(), Some(open));
            assert_eq!(ShownInks::in_document(&d, true).stored_preview(blob), None);
            with_previews_apart(&d)
        });
        assert_eq!(copy.images.len(), 1);
        assert_eq!(copy.images["inks"].proxy, None);
        assert_eq!(copy.images["inks"].bytes, blob.bytes);
        let mut keys = Vec::new();
        copy.visit_images(|_, im| keys.push(im.key.as_str()));
        assert_eq!(keys, ["inks", "inks"]);
    }

    /// An image whose two previews are the same, here one without ink, is stored once with that preview.
    #[test]
    fn a_copy_shares_one_image_when_both_ink_previews_are_identical() {
        let mut d = linked_ink(&[false, true], [0; 4], cms::FOGRA52_CMYK);
        let blob = &d.images["inks"];
        let open = blob.proxy.as_ref().expect("a preview through the document's profile");
        assert_eq!(ShownInks::in_document(&d, true).stored_preview(blob).as_ref(), Some(open));
        let copy = with_previews_apart(&d);
        assert_eq!(copy.images.len(), 1);
        assert_eq!(copy.images["inks"].proxy.as_ref(), Some(open));
        let mut keys = Vec::new();
        copy.visit_images(|_, im| keys.push(im.key.as_str()));
        assert_eq!(keys, ["inks", "inks"]);

        let open = Arc::clone(open);
        d.images.get_mut("inks").unwrap().proxy = Some(Arc::new(b"other colors".to_vec()));
        let copy = with_previews_apart(&d);
        assert_eq!(copy.images.len(), 1);
        assert_eq!(copy.images["inks"].proxy.as_ref(), Some(&open));
        let mut keys = Vec::new();
        copy.visit_images(|_, im| keys.push(im.key.as_str()));
        assert_eq!(keys, ["inks", "inks"]);
    }

    /// A copy of a document stores a linked CMYK image with a preview in the colors its ink shows in the
    /// document: the one the file was read with, or one made once for all copies after another profile is
    /// assigned, the object shows the ink through the file's own profile or the document becomes a CMYK
    /// one. The open document keeps the preview it has.
    #[test]
    fn a_copy_of_a_document_stores_a_linked_preview_in_its_present_colors() {
        let mut d = linked_ink(&[false], [0, 255, 0, 0], cms::FOGRA51_CMYK);
        let id = d.layers[0].children().unwrap()[0].id;
        let open = d.images["inks"].proxy.clone();
        let check = |d: &Document, profile: &str, made: usize, case: &str| {
            let (previews, count) = stored_previews(d);
            assert_eq!((previews.len(), count), (1, made), "{case}");
            let got = ::image::load_from_memory(&previews[0]).unwrap().to_rgb8().get_pixel(9, 9).0;
            let want = cms::for_document(None, Some(profile)).cmyk_to_srgb([0.0, 1.0, 0.0, 0.0], false).map(|v| v * 255.0);
            let near = got.iter().zip(want).all(|(got, want)| (f32::from(*got) - want).abs() <= 3.0);
            assert!(near, "{case}: {got:?}, not {want:?}");
            assert_eq!(stored_previews(d), (previews, 0), "{case}: the next copy");
            assert!(d.images["inks"].proxy == open, "{case}: the open document's");
        };
        check(&d, cms::FOGRA51_CMYK, 0, "as the file was read");
        d.color_profiles.cmyk = Some(cms::DEVICE_CMYK.into());
        check(&d, cms::DEVICE_CMYK, 1, "another profile assigned");
        d.node_mut(id).unwrap().extras_mut().embedded_profile = true;
        check(&d, cms::FOGRA52_CMYK, 1, "through the file's own profile");
        d.color_mode = ColorMode::Cmyk;
        check(&d, cms::DEVICE_CMYK, 0, "a CMYK document, which shows it through its own");

        // An ink that can't be read, here for lack of memory, leaves a copy the preview of the document.
        d.color_profiles.cmyk = Some(cms::GENERIC_CMYK.into());
        let unread = vectorcraft_doc::cmyk::with_image_room(1024, || stored_previews(&d));
        assert_eq!(unread, (vec![open.clone().unwrap()], 0));
        check(&d, cms::GENERIC_CMYK, 1, "the ink read again");
    }

    /// Repeated copies reuse the previews that fit. The previews of earlier copies make room for
    /// another document. A preview an open document holds is found whatever is kept, and closed files
    /// are pruned.
    #[test]
    fn previews_kept_for_copies_have_a_limit() {
        let colors = ColorsShown::of_inks(&Cms::default());
        let file = || Arc::new(Vec::new());
        let preview = || Arc::new(vec![0; 40]);
        let mut previews = InkPreviews::new();
        let (open_file, open_preview) = (file(), preview());
        previews.note((&open_file, false), colors.clone(), &open_preview);
        let (first, second) = ([file(), file(), file()], [file(), file(), file()]);
        let copy = |previews: &mut InkPreviews, files: &[Arc<Vec<u8>>; 3]| -> [bool; 3] {
            previews.begin_copy();
            let found = files.each_ref().map(|bytes| {
                if previews.reuse((bytes, false), &colors).is_some() {
                    return true;
                }
                let made = preview();
                previews.note((bytes, false), colors.clone(), &made);
                previews.keep(bytes, &made, 100);
                false
            });
            assert_eq!(previews.kept_bytes, 80);
            found
        };
        assert_eq!(copy(&mut previews, &first), [false; 3]);
        assert_eq!(copy(&mut previews, &first), [true, true, false]);
        assert_eq!(copy(&mut previews, &second), [false; 3]);
        assert_eq!(copy(&mut previews, &second), [true, true, false]);
        assert_eq!(copy(&mut previews, &first), [false; 3]);
        assert_eq!(previews.reuse((&open_file, false), &colors).as_ref(), Some(&open_preview));
        assert!(previews.reuse((&open_file, true), &colors).is_none(), "its inks through the file's own profile");

        for _ in 0..1000 {
            let (bytes, made) = (file(), preview());
            previews.note((&bytes, false), colors.clone(), &made);
            previews.keep(&bytes, &made, usize::MAX);
        }
        assert!(previews.files.len() <= InkPreviews::FEWEST_FILES && previews.kept.len() <= InkPreviews::FEWEST_FILES);
        assert_eq!(previews.kept_bytes, previews.kept.values().map(|kept| kept.preview.len()).sum::<usize>());
        assert_eq!(previews.reuse((&open_file, false), &colors).as_ref(), Some(&open_preview));
    }

    /// A clipping path mapped through a distorted image's corners keeps the points that lie on or
    /// past the map's horizon, each mapped as a distort maps a path's point.
    #[test]
    fn points_past_the_horizon_are_mapped_as_a_distort_maps_them() {
        use craft_geom::{Anchor, Point, SubPath};
        // w = 1 + x / 100: the horizon is the line x = -100.
        let map = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.01, 0.0, 1.0]]);
        let (at, handle, on) = (Point::new(0.0, 0.0), Point::new(-200.0, 0.0), Point::new(-100.0, 5.0));
        assert!(map.apply(handle).is_none() && map.apply(on).is_none());
        let path = PathData::new(vec![SubPath::new(vec![Anchor::smooth(at, handle), Anchor::corner(on)], false)]);
        let out = warped(&path, &map).expect("a path");
        let (first, second) = (out.subpaths[0].anchors[0], out.subpaths[0].anchors[1]);
        assert_eq!((first.p, first.h_in), (at, Point::new(200.0 / 3.0, 0.0)));
        // w = -1: the handle maps to the far side.
        assert_eq!(first.h_out, Point::new(200.0, 0.0));
        // w = 0 is taken as a billionth.
        assert!(second.p.is_finite() && (second.p.x.abs() - 1e11).abs() < 1.0 && (second.p.y.abs() - 5e9).abs() < 1.0, "{:?}", second.p);
    }
}
