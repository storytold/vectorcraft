//! Images past the memory one image may take: where they are drawn larger than the copy of reduced
//! size, the tiles in view are read from the file ([`crate::paint::drawn_in_tiles`]).

use std::collections::BTreeSet;

use vectorcraft_doc::{ImageBlob, ImageObject};
use vectorcraft_effects::ColorMap;

use super::{
    Affine, Arc, Area, Document, Frame, HashMap, ImageLevel, Ink, Node, NodeKind, Pixmap, Rect, Renderer, Shape, Shown, Window, blob_key_with,
    frame_image_tint, grey_pixmap, image_mip, image_tint, images, lookup, mip_level, opaque_mip, reduced_opaque, shown_key, shown_pixmap,
    shows_embedded, visible_tiles,
};
use crate::ink;
use crate::paint::{DecodeMark, InkTile, Tiled, decode_ink_tiles, decode_room, decode_tiles};

/// How the pixels of an image are shown.
#[derive(Clone, Copy)]
pub(super) struct Look<'a> {
    /// Its inks show through the profile it embeds.
    pub embedded: bool,
    /// In greyscale, as the outline view shows them.
    pub grey: bool,
    /// Colorized.
    pub tint: Option<&'a images::Tint>,
}

/// The file of an image object's pixels.
struct FileImage<'a> {
    blob: &'a ImageBlob,
    /// The key of its decoded pixels, recolored when the object's are.
    key: images::ImageKey,
    /// Their size once decoded.
    size: Option<(u16, u16)>,
    /// The image's color adjustments in the order they are applied.
    recolor: Vec<Arc<ColorMap>>,
}

impl FileImage<'_> {
    /// Its sizes when it is kept at reduced size and read in tiles. `None` for any other image, and
    /// for one that was decoded at the size of `im`.
    fn tiled(&self, im: &ImageObject) -> Option<Tiled> {
        if self.size.is_some_and(|(w, h)| (u32::from(w), u32::from(h)) == (im.width, im.height)) {
            return None;
        }
        crate::paint::tiled_sizes(&self.blob.bytes)
    }

    /// The key of tile (`col`, `row`) of the file's pixels halved `mip` times, colorized with `early`
    /// before that.
    fn tile_key(&self, early: Option<&images::Tint>, mip: u8, (col, row): (u32, u32)) -> images::ImageKey {
        images::ImageKey { tint: early.cloned(), mip, tile: Some((col as u16, row as u16)), own_grid: true, ..self.key.clone() }
    }

    /// Whether the frame paints a CMYK image shown with `look` from its inks rather than from the pixels
    /// they show, so that the inks of its tiles are kept too.
    fn paints_inks(&self, f: &Frame, sizes: Tiled, look: Look) -> bool {
        sizes.inks
            && !look.grey
            && look.tint.is_none()
            && f.ink.base() != Ink::BlackCoverage
            && ink::shows_own_inks(&self.key)
            && (f.plates.is_some() || ink::ink_key(&self.key, f.ink) != self.key)
    }

    /// Tile `tile` of the file's pixels halved `mip` times, colorized with `early`, when the store holds
    /// it, `with_inks` when it holds its inks too.
    fn kept_tile(&self, early: Option<&images::Tint>, (mip, tile): (u8, (u32, u32)), with_inks: bool) -> Option<KeptTile> {
        let key = self.tile_key(early, mip, tile);
        let inks = if with_inks { Some(lookup(&ink::raw_key(&key), true)?) } else { None };
        Some(KeptTile { shown: lookup(&key, true)?, inks })
    }

    /// Read the tiles `missing` from the file in one pass, colorized with `early`, and keep them, `with_inks`
    /// with their inks. `None` when they can't be read.
    fn read(&self, sizes: Tiled, missing: &[(u8, (u32, u32))], early: Option<&images::Tint>, with_inks: bool) -> Option<Vec<KeptTile>> {
        let bytes = &self.blob.bytes;
        let made: Vec<InkTile> = if sizes.inks {
            let lut = ink::key_lut(&self.key)?;
            let size = images::blob_id(self.blob).size;
            let made = decode_ink_tiles(bytes, missing, (&self.recolor, early), &lut, with_inks, size.is_some())?;
            if size.is_none()
                && let (Ok(w), Ok(h)) = (u16::try_from(sizes.reduced.0), u16::try_from(sizes.reduced.1))
            {
                images::remember_size(self.blob, (w, h));
            }
            made
        } else {
            decode_tiles(bytes, missing, &self.recolor, early)?.into_iter().map(|shown| InkTile { shown, inks: None }).collect()
        };
        let keep = |(&(mip, tile), made): (&(u8, (u32, u32)), InkTile)| {
            let key = self.tile_key(early, mip, tile);
            let inks = made.inks.map(|pm| images::store().insert(ink::raw_key(&key), Arc::new(pm)));
            KeptTile { shown: images::store().insert(key, Arc::new(made.shown)), inks }
        };
        Some(missing.iter().zip(made).map(keep).collect())
    }
}

/// A tile of a file while it is drawn. The store keeps the pixels that something else holds.
struct KeptTile {
    shown: Arc<Pixmap>,
    /// The inks behind them ([`ink::raw_key`]).
    inks: Option<Arc<Pixmap>>,
}

/// An opaque tint is applied to the file's pixels before they are averaged, any other to the tiles.
fn early_tint(tint: Option<&images::Tint>) -> Option<&images::Tint> {
    tint.filter(|t| t.paper.is_some())
}

/// The bytes of `w` × `h` pixels.
fn pixel_bytes((w, h): (u32, u32)) -> u64 {
    u64::from(w) * u64::from(h) * 4
}

/// Returns the bytes of one tile, including partial tiles at the edges of a mip.
fn tile_bytes(level: ImageLevel, (col, row): (u32, u32)) -> u64 {
    pixel_bytes(Window::of_tiles([col; 2], [row; 2], level).size)
}

/// How many times the file's pixels of image `im` are halved to draw it through `m` (unit square →
/// device pixels), never without `mips`, and the part of them in view. `None` where the copy of
/// reduced size is as fine as the device pixels, and for a tiny area.
fn file_window(f: &Frame, sizes: Tiled, (im, area): (&ImageObject, Option<Area>), (m, mips): (Affine, bool)) -> Option<(u8, Window)> {
    let ((w, h), (rw, rh)) = (sizes.size, sizes.reduced);
    let level = mip_level(m, w, h);
    if (u64::from(rw) << level) >= u64::from(w) && (u64::from(rh) << level) >= u64::from(h) {
        return None;
    }
    let mip = if mips { level } else { 0 };
    let window = visible_tiles(f, im, area, ImageLevel::new((w, h), mip)).filter(|window| !window.tiny)?;
    let most = u32::from(u16::MAX);
    let fits = window.size.0 <= most && window.size.1 <= most && window.cols[1] <= most && window.rows[1] <= most;
    fits.then_some((mip, window))
}

/// Returns the bytes needed for the window and any source tiles the frame has yet to hold.
fn window_bytes(window: &Window, tiles_held: bool) -> u64 {
    let tiles = if tiles_held { 0 } else { pixel_bytes(Window::of_tiles(window.cols, window.rows, window.level).size) };
    tiles + pixel_bytes(window.size)
}

/// `window` put together from its tiles `tiles`, counted among the pixels that the frame holds.
fn put_together(window: &Window, tiles: impl IntoIterator<Item = ((u32, u32), Arc<Pixmap>)>) -> Shown {
    let mut out = window.pixmap();
    for (tile, pm) in tiles {
        window.paste(&mut out, &pm, tile);
    }
    let pm = Arc::new(out);
    images::store().note_window(&pm);
    Shown { pm, level: window.level, at: window.at }
}

/// The key of the pixels made of those kept as `key` to show them with `look`.
fn look_key(f: &Frame, key: images::ImageKey, look: Look) -> images::ImageKey {
    if look.grey { images::ImageKey { grey: true, ..key } } else { shown_key(f, key, false, look.tint.cloned()) }
}

/// Image pixels `pm` (kept as `key`) shown with `look`, kept as [`look_key`].
fn look_pixmap(f: &Frame, key: images::ImageKey, pm: Arc<Pixmap>, look: Look, blob: &ImageBlob) -> Option<Arc<Pixmap>> {
    if look.grey { Some(grey_pixmap(key, &pm, true).1) } else { shown_pixmap(f, key, pm, false, look.tint.cloned(), Some(blob)) }
}

/// The extra pixmaps held at once while one file tile is converted.
fn tile_conversion_copies(f: &Frame, look: Look) -> u64 {
    if look.grey {
        return 1;
    }
    if let Some(tint) = look.tint {
        return u64::from(tint.paper.is_none());
    }
    let copies = match f.ink {
        Ink::Display | Ink::RichBlack | Ink::Proofed(_) => 0,
        Ink::Cmy | Ink::K => 2,
        _ => 1,
    };
    copies.max(u64::from(f.plates.is_some()) + u64::from(copies > 0))
}

/// A failed preview stops tile reads after a cancel or a permanent decode failure.
fn preview_blocks_tiles(content: &str, keep: impl FnOnce() -> bool) -> bool {
    !keep() && (vectorcraft_doc::cancel::is_cancelled() || images::store().is_undecodable(content))
}

/// The most pixels of a side of the copy [`Renderer::keep_preview`] keeps.
const PREVIEW: f64 = 2048.0;

/// Returns the transform that fits the reduced copy inside the preview size.
fn preview_view((w, h): (f64, f64)) -> Affine {
    let scale = PREVIEW / w.max(h);
    Affine::scale_non_uniform(w * scale, h * scale)
}

/// Checks whether the frame can keep a missing reduced copy for the current look.
fn wants_preview(f: &Frame, file: &FileImage, sizes: Tiled, look: Look) -> bool {
    if f.opts.kept_images_only || !f.opts.image_mips || sizes.copy_bytes.saturating_add(256 * 3 * 4) > decode_room() {
        return false;
    }
    let (w, h) = file.size.map_or(sizes.reduced, |(w, h)| (u32::from(w), u32::from(h)));
    let mip = mip_level(preview_view((f64::from(w), f64::from(h))), w, h);
    let key = look_key(f, images::ImageKey { mip, ..file.key.clone() }, look);
    !images::store().contains(&key)
}

/// The tiles read from the file of a mesh-warped image for its pieces ([`Renderer::read_warp_tiles`]).
pub(crate) struct WarpTiles {
    /// [`FileImage::key`].
    key: images::ImageKey,
    sizes: Tiled,
    /// Holds the tiles until the pieces are drawn. A failed prepass stores `None`.
    held: Option<Vec<Arc<Pixmap>>>,
}

/// A tile of an image's file: how many times the image is halved, and the tile's row and column.
type FileTile = (u8, u32, u32);

/// The column and row of a tile of a [`Window`], and its pixels as the frame shows them once they are kept.
type WindowTile = ((u32, u32), Option<Arc<Pixmap>>);

/// An image that pieces of mesh-warped images show, while the tiles in view of its file are found.
struct WantedTiles {
    im: ImageObject,
    embedded: bool,
    /// `None` for an image not read in tiles.
    sizes: Option<Tiled>,
    /// The tiles for each tint applied as they are read ([`early_tint`]).
    tiles: Vec<(Option<images::Tint>, BTreeSet<FileTile>)>,
    /// The tint of the first piece.
    tint: Option<images::Tint>,
}

impl WantedTiles {
    /// Whether these are the pixels of `im`, its inks shown as `embedded` says.
    fn shows(&self, im: &ImageObject, embedded: bool) -> bool {
        let own = |im: &ImageObject| im.pixels.as_ref().map(Arc::as_ptr);
        self.embedded == embedded && self.im.key == im.key && own(&self.im) == own(im)
    }

    /// The tiles read with `early`.
    fn tinted(&mut self, early: Option<&images::Tint>) -> Option<&mut BTreeSet<FileTile>> {
        let at = self.tiles.iter().position(|(tint, _)| tint.as_ref() == early).unwrap_or_else(|| {
            self.tiles.push((early.cloned(), BTreeSet::new()));
            self.tiles.len() - 1
        });
        self.tiles.get_mut(at).map(|(_, tiles)| tiles)
    }
}

/// An image of a stack as it is drawn.
pub(super) struct StackPart<'a> {
    /// Identifies the stack and the image's place in it.
    pub stack: &'a crate::stacked::Stack,
    /// Holds the image with the pixels being drawn, which can differ from the node's own image.
    pub im: &'a ImageObject,
    /// All that shows of the image, when it is known.
    pub area: Option<Area<'a>>,
    /// Its inks show through the profile it embeds.
    pub embedded: bool,
}

/// How an image of a stack is drawn ([`Renderer::stack_shown`]).
#[derive(Default)]
pub(super) struct StackShown {
    /// The pixels made for the stack.
    pub made: Option<Shown>,
    /// It keeps hard pixels.
    pub hard: bool,
    /// It draws its own pixels.
    pub own: bool,
}

/// The images of a stack and their files, `None` for a stack that isn't read in tiles.
pub(crate) type FoundStack = (Arc<[Arc<Node>]>, Option<Arc<StackFiles>>);

/// The files of a stack's images, bottom first, all read in tiles, of one size and none of them CMYK.
pub(crate) struct StackFiles {
    /// [`crate::stacked::Stack::id`].
    id: usize,
    size: (u32, u32),
    files: Vec<crate::paint::StackFile>,
    tints: Vec<images::Tint>,
    keys: crate::stacked::StackKeys,
}

impl StackFiles {
    /// The key of tile (`col`, `row`) at mip `mip` of the stack's image `at`, colorized.
    fn tile_key(&self, at: usize, mip: u8, (col, row): (u32, u32)) -> Option<images::ImageKey> {
        let key = self.keys.mip_key(at, self.tints.get(at)?.clone(), mip)?;
        Some(images::ImageKey { tile: Some((col as u16, row as u16)), ..key })
    }
}

impl Renderer {
    /// Finds the file that supplies the image's pixels and the adjustments applied to them.
    fn file_image<'a>(&self, doc: &'a Document, im: &'a ImageObject, embedded: bool) -> Option<FileImage<'a>> {
        let (mut source, mut blob) = (im.key.as_str(), doc.image_blob(im));
        let (mut adjust, mut recolor) = (None, Vec::new());
        // A chain longer than the adjustment table must repeat a key.
        while blob.is_none() && recolor.len() < self.adjusts.len() {
            let (inner, hash, map) = self.adjusts.get(source)?;
            adjust.get_or_insert(*hash);
            recolor.push(map.clone());
            source = inner;
            blob = doc.images.get(source);
        }
        let blob = blob?;
        recolor.reverse();
        let (key, _, size) = blob_key_with(blob, embedded);
        Some(FileImage { blob, key: images::ImageKey { adjust, ..key }, size, recolor })
    }

    /// What shows of image `im`, drawn through `m` (unit square → device pixels), when it is kept at
    /// reduced size ([`crate::paint::drawn_in_tiles`]) and drawn larger than that: the tiles in view of
    /// its file's own pixels, with `mips` halved as [`mip_level`] says, each kept on its own. Those that
    /// aren't kept are read from the file in one pass unless the prepass already looked at the image
    /// ([`Self::read_warp_tiles`]). Returns `None` to draw the reduced copy instead: for any
    /// other image, where that copy is as fine as the device pixels, for a tiny area, when there is no
    /// room for the tiles or they can't be read, and with [`RenderOptions::kept_images_only`] when one of
    /// them isn't kept. `Some(None)` after a cancel or when the preview read finds an undecodable image.
    ///
    /// [`RenderOptions::kept_images_only`]: crate::RenderOptions::kept_images_only
    pub(super) fn file_tiles(
        &mut self,
        f: &Frame,
        (im, area): (&ImageObject, Option<Area>),
        look: Look,
        (m, mips): (Affine, bool),
        piece: bool,
    ) -> Option<Option<Shown>> {
        let file = self.file_image(f.doc, im, look.embedded)?;
        let prepass = piece.then(|| self.warp_tiles.iter().rfind(|read| read.key == file.key)).flatten();
        let sizes = match prepass {
            Some(read) => {
                read.held.as_ref()?;
                read.sizes
            }
            None => file.tiled(im)?,
        };
        let prepassed = prepass.is_some();
        let tiles_held = prepassed && !f.opts.kept_images_only;
        let (mip, window) = file_window(f, sizes, (im, area), (m, mips))?;
        if window_bytes(&window, tiles_held) > decode_room() || images::store().is_undecodable(&file.key.content) {
            return None;
        }
        let keep = !f.opts.kept_images_only;
        let previews = !prepassed && wants_preview(f, &file, sizes, look);
        let preview_failures = previews.then(DecodeMark::now);
        if previews && preview_blocks_tiles(&file.key.content, || self.keep_preview(f, im, look, file.blob)) {
            return Some(None);
        }
        let early = early_tint(look.tint);
        let mut tiles: Vec<_> = window.tiles().map(|tile| (tile, lookup(&look_key(f, file.tile_key(early, mip, tile), look), keep))).collect();
        if tiles.iter().any(|(_, shown)| shown.is_none()) {
            if !keep {
                return None;
            }
            match read_tiles(f, (&file, sizes), look, (mip, &window), &mut tiles, tiles_held) {
                Some(()) => {}
                None => return (!prepassed && vectorcraft_doc::cancel::is_cancelled()).then_some(None),
            }
        }
        let tiles = tiles.into_iter().map(|(tile, shown)| Some((tile, shown?))).collect::<Option<Vec<_>>>()?;
        let shown = put_together(&window, tiles);
        if let Some(failures) = preview_failures {
            failures.restore();
        }
        Some(Some(shown))
    }

    /// Keep image `im` (its file `blob`) at reduced size, and a copy of that at most [`PREVIEW`] pixels a
    /// side as the frame shows it, for the frames that draw only kept images ([`Self::nearest_kept`])
    /// until the tiles in their view are read. Whether the image could be decoded.
    fn keep_preview(&mut self, f: &Frame, im: &ImageObject, look: Look, blob: &ImageBlob) -> bool {
        let opaque = look.tint.and_then(|t| reduced_opaque(f.doc, im, look.embedded, t));
        let late = look.tint.filter(|_| opaque.is_none());
        let own = im.pixels.as_deref();
        let Some((key, pm)) = opaque.unwrap_or_else(|| self.image_pixmap(f.doc, &im.key, own, look.embedded, look.grey, true)) else {
            return false;
        };
        let view = preview_view((f64::from(pm.width()), f64::from(pm.height())));
        let level = mip_level(view, pm.width(), pm.height());
        if level > 0
            && let Some(tint) = early_tint(late)
        {
            return opaque_mip(key, pm, tint.clone(), level, None).is_some();
        }
        let drawn = key.tint.is_some();
        let (key, pm) = image_mip(key, pm, view);
        if !drawn {
            let _kept = shown_pixmap(f, key, pm, look.grey, late.cloned(), Some(blob));
        }
        true
    }

    /// Whether all pixels of image `im`, drawn from tiles of its file ([`Self::file_tiles`]), are black
    /// and white once colorized ([`crate::paint::rows_bilevel`]), worked out once and kept as
    /// [`Self::image_bilevel`] keeps it. A frame that draws only kept pixels uses a kept answer, else
    /// `false`.
    pub(super) fn file_bilevel(&self, f: &Frame, im: &ImageObject, embedded: bool, preserved_stencil: bool) -> bool {
        let Some(file) = self.file_image(f.doc, im, embedded) else { return false };
        let key = images::ImageKey { own_grid: true, tint: preserved_stencil.then_some(images::Tint::OPAQUE), ..file.key };
        let kept = images::store().kept_bilevel(&key);
        if kept.is_some() || f.opts.kept_images_only {
            return kept.unwrap_or(false);
        }
        let stencil = if preserved_stencil { crate::paint::Stencil::Opaque } else { crate::paint::Stencil::Coverage };
        let lut = ink::key_lut(&key);
        let Some(bilevel) = crate::paint::rows_bilevel(&file.blob.bytes, &file.recolor, stencil, lut.as_deref()) else { return false };
        images::store().keep_bilevel(key, bilevel);
        bilevel
    }

    /// The pixels that finding whether image `im` of a stack is black and white reads, when it is one
    /// whose file is read in tiles: its copy of reduced size has other colors.
    pub(super) fn stack_file_pixels(&self, doc: &Document, im: &ImageObject, embedded: bool) -> Option<u64> {
        let (w, h) = self.file_image(doc, im, embedded)?.tiled(im)?.size;
        Some(u64::from(w) * u64::from(h))
    }

    /// Whether the file's pixels of image `im` of a stack are black and white once colorized, with a
    /// binary opacity too when it is `opaque` ([`images::bilevel`]), and how many pixels were read to find
    /// that. `None` when they can't be read now.
    pub(super) fn stack_file_bilevel(&self, doc: &Document, im: &ImageObject, embedded: bool, opaque: bool) -> (Option<bool>, u64) {
        let Some(file) = self.file_image(doc, im, embedded) else { return (None, 0) };
        let stencil = if opaque { crate::paint::Stencil::Binary } else { crate::paint::Stencil::Coverage };
        let (lut, mut rows) = (ink::key_lut(&file.key), 0);
        let bilevel = crate::paint::counted_rows_bilevel(&file.blob.bytes, &file.recolor, stencil, lut.as_deref(), &mut rows);
        (bilevel, file.tiled(im).map_or(0, |sizes| rows * u64::from(sizes.size.0)))
    }

    /// Read the tiles in view of the files that `pieces`, the members of a group, show as pieces of
    /// mesh-warped images: for each file in one pass, where drawing the pieces one after the other would
    /// read it once for each. They are held until the caller cuts [`Self::warp_tiles`] back to the
    /// length returned. The pieces of an image whose tiles don't all fit draw its copy of reduced size.
    /// Without `clipped`, each piece draws all of its image, as the outline view shows a clip group.
    pub(crate) fn read_warp_tiles(&mut self, f: &Frame, pieces: &[Arc<Node>], clipped: bool) -> usize {
        let before = self.warp_tiles.len();
        if f.opts.outline && !self.shows_outline_images(f) {
            return before;
        }
        let mut wanted: Vec<WantedTiles> = Vec::new();
        for piece in pieces.iter().filter(|c| c.extras().warp_piece && !crate::node_checks::left_out(f.opts, f.doc, c)) {
            let _none = self.want_tiles(f, piece, clipped, &mut wanted);
        }
        for image in wanted {
            if let Some(sizes) = image.sizes
                && let Some(file) = self.file_image(f.doc, &image.im, image.embedded)
            {
                let held = self.read_wanted(f, &image, &file, sizes);
                self.warp_tiles.push(WarpTiles { key: file.key, sizes, held });
            }
        }
        before
    }

    /// Add the tiles in view that `piece`, a piece of a mesh-warped image, shows of its image's file to
    /// `wanted`: those under the piece, or with `clipped` off all of the image's. `None` when it shows none.
    fn want_tiles(&self, f: &Frame, piece: &Node, clipped: bool, wanted: &mut Vec<WantedTiles>) -> Option<()> {
        let image = piece.warp_piece_image().filter(|image| !crate::node_checks::left_out(f.opts, f.doc, image))?;
        let NodeKind::Image(im) = &image.kind else { return None };
        let im = f.doc.shown_image(image, im);
        let extras = image.extras();
        let embedded = shows_embedded(f.doc, extras);
        let at = wanted.iter().position(|image| image.shows(&im, embedded)).unwrap_or_else(|| {
            let sizes = self.file_image(f.doc, &im, embedded).and_then(|file| file.tiled(&im));
            wanted.push(WantedTiles { im: ImageObject::clone(&im), embedded, sizes, tiles: Vec::new(), tint: None });
            wanted.len() - 1
        });
        let image_tiles = wanted.get_mut(at)?;
        let sizes = image_tiles.sizes?;
        let spread = if clipped { crate::live::warp_run_spread(f) } else { 0.0 };
        let reach = if clipped {
            piece.knockout_outline()?.path_data()?.to_bezpath().bounding_box().inflate(spread, spread)
        } else {
            im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height)))
        };
        if !reach.overlaps(f.visible) {
            return None;
        }
        // As [`Self::draw_image_in`] draws the piece, whose tint the outline view leaves out.
        let tint = if f.opts.outline { None } else { frame_image_tint(f, image) };
        let mips = f.opts.image_mips && !(extras.pixelated && f.opts.hard_image_masks);
        let m = f.view * im.xf * Affine::scale_non_uniform(f64::from(im.width), f64::from(im.height));
        let path = reach.to_path(0.1);
        let (mip, window) = file_window(f, sizes, (&im, clipped.then_some(Area { path: &path, spread })), (m, mips))?;
        image_tiles.tinted(early_tint(tint.as_ref()))?.extend(window.tiles().map(|(col, row)| (mip, row, col)));
        image_tiles.tint = image_tiles.tint.take().or(tint);
        Some(())
    }

    /// The tiles of `wanted`, those the store doesn't hold read from the file in one pass for each tint.
    /// `None` when they don't fit or can't be read. With [`crate::RenderOptions::kept_images_only`]
    /// nothing is read.
    fn read_wanted(&mut self, f: &Frame, wanted: &WantedTiles, file: &FileImage, sizes: Tiled) -> Option<Vec<Arc<Pixmap>>> {
        if wanted.tiles.is_empty() {
            return None;
        }
        if f.opts.kept_images_only {
            return Some(Vec::new());
        }
        if images::store().is_undecodable(&file.key.content) {
            return None;
        }
        let look = Look { embedded: wanted.embedded, grey: f.opts.outline, tint: wanted.tint.as_ref() };
        let previews = wants_preview(f, file, sizes, look);
        let preview_failures = previews.then(DecodeMark::now);
        if previews && preview_blocks_tiles(&file.key.content, || self.keep_preview(f, &wanted.im, look, file.blob)) {
            return None;
        }
        let mut held = Vec::new();
        for (early, tiles) in &wanted.tiles {
            let early = early.as_ref();
            // Other pieces than the first may not be colorized.
            let with_inks = file.paints_inks(f, sizes, Look { tint: early, ..look });
            let mut hold = |tile: KeptTile| held.extend(std::iter::once(tile.shown).chain(tile.inks));
            let mut missing = Vec::new();
            for &(mip, row, col) in tiles {
                match file.kept_tile(early, (mip, (col, row)), with_inks) {
                    Some(tile) => hold(tile),
                    None => missing.push((mip, (col, row))),
                }
            }
            if missing.is_empty() {
                continue;
            }
            // The pieces are drawn from windows of about as many pixels.
            let bytes: u64 = missing.iter().map(|&(mip, tile)| tile_bytes(ImageLevel::new(sizes.size, mip), tile)).sum();
            let copies = if with_inks { 3 } else { 2 };
            if bytes.saturating_mul(copies) > decode_room() || !takes_recolored(file.recolor.len(), sizes.size, &missing) {
                return None;
            }
            file.read(sizes, &missing, early, with_inks)?.into_iter().for_each(hold);
        }
        if let Some(failures) = preview_failures {
            failures.restore();
        }
        Some(held)
    }

    /// How `part`, colorized with `tint`, is drawn through `m` (unit square → device pixels) in its stack:
    /// from the tiles in view of the files of the stack's images where they are shrunk but larger than
    /// their copies of reduced size ([`Self::stacked_tiles`]), else from [`Self::stacked_pixmap`], or with
    /// its own pixels where they are drawn `at_size` or larger.
    pub(super) fn stack_shown(&mut self, f: &Frame, part: &StackPart, tint: images::Tint, m: Affine, at_size: bool) -> StackShown {
        let tiled = self.stacked_tiles(f, part, &tint, m);
        if part.stack.at + 1 == part.stack.members.len() {
            self.stack_tiles.retain(|(stack, _)| *stack != part.stack.id());
        }
        match tiled {
            Some(made) => StackShown { made, ..Default::default() },
            None if at_size => StackShown { made: None, hard: self.stack_bilevel(f, part.stack), own: true },
            None => StackShown { made: self.stacked_pixmap(f, part.stack, tint, m), ..Default::default() },
        }
    }

    /// Draws the stack member from the visible tiles of its file. Missing tiles are made for all
    /// members in one pass. Returns `None` to use the reduced copies, which the members above then use
    /// too. Returns `Some(None)` when the render is canceled, the stack budget is exhausted, or a frame
    /// that draws only made stacks needs a missing tile.
    fn stacked_tiles(&mut self, f: &Frame, part: &StackPart, tint: &images::Tint, m: Affine) -> Option<Option<Shown>> {
        let file = self.file_image(f.doc, part.im, part.embedded)?;
        let sizes = file.tiled(part.im)?;
        let (mip, window) = file_window(f, sizes, (part.im, part.area), (m, true)).filter(|(mip, _)| *mip > 0)?;
        let stack = self.stack_files(f, part.stack, tint)?;
        let Some(made) = self.hold_stack_tiles(f, part.stack.at, &stack, (mip, &window)) else {
            self.stack_files = Some((part.stack.members.clone(), None));
            self.stack_tiles.retain(|(id, _)| *id != stack.id);
            return None;
        };
        let Some(made) = made else { return Some(None) };
        if made || part.stack.at == 0 {
            self.keep_stack_previews(f, part.stack, &stack.tints, m);
        } else {
            self.keep_stack_preview(f, part.im, &file, sizes, Look { embedded: part.embedded, grey: false, tint: Some(tint) });
        }
        let tile_of = |tile| Some((tile, lookup(&stack.tile_key(part.stack.at, mip, tile)?, !f.opts.kept_images_only)?));
        let tiles = window.tiles().map(tile_of).collect::<Option<Vec<_>>>()?;
        Some(Some(put_together(&window, tiles)))
    }

    /// Holds the tiles of `window` at mip `mip` for the member `at` of `stack`, and for the bottom member
    /// those of all members, until the stack is drawn ([`Self::stack_tiles`]). Returns whether some were
    /// made. Returns `None` when there is no room for them beside the windows of the members still to
    /// draw, and `Some(None)` as [`Self::stacked_tiles`] does.
    fn hold_stack_tiles(&mut self, f: &Frame, at: usize, stack: &StackFiles, (mip, window): (u8, &Window)) -> Option<Option<bool>> {
        let count = stack.files.len();
        let members = if at == 0 { 0..count } else { at..at + 1 };
        let mut missing = Vec::new();
        for tile in window.tiles() {
            let mut whole = true;
            for member in members.clone() {
                match lookup(&stack.tile_key(member, mip, tile)?, !f.opts.kept_images_only) {
                    Some(pm) => self.stack_tiles.push((stack.id, pm)),
                    None => whole = false,
                }
            }
            if !whole {
                missing.push(tile);
            }
        }
        if self.made_stacks_only && !missing.is_empty() {
            self.stats.stacks_deferred += 1;
            return Some(None);
        }
        let windows = pixel_bytes(window.size).saturating_mul(count.saturating_sub(at) as u64);
        let room = decode_room().checked_sub(windows)?;
        if missing.is_empty() {
            return Some(Some(false));
        }
        if f.opts.kept_images_only {
            return None;
        }
        Some(self.make_stack_tiles(stack, (mip, &missing), room)?.map(|()| true))
    }

    /// Keeps individual reduced previews and a mip made from them for the stack.
    fn keep_stack_previews(&mut self, f: &Frame, stack: &crate::stacked::Stack, tints: &[images::Tint], m: Affine) {
        if f.opts.kept_images_only || self.made_stacks_only {
            return;
        }
        for node in stack.members.iter() {
            if let NodeKind::Image(im) = &node.kind {
                let im = f.doc.shown_image(node, im);
                let embedded = shows_embedded(f.doc, node.extras());
                let tint = frame_image_tint(f, node);
                if let Some(file) = self.file_image(f.doc, &im, embedded)
                    && let Some(sizes) = file.tiled(&im)
                {
                    self.keep_stack_preview(f, &im, &file, sizes, Look { embedded, grey: false, tint: tint.as_ref() });
                }
            }
        }
        let _kept = self.keep_reduced_stack(f, stack, tints, m);
    }

    /// Makes a stack mip from cached reduced copies in one pass.
    fn keep_reduced_stack(&mut self, f: &Frame, stack: &crate::stacked::Stack, tints: &[images::Tint], m: Affine) -> Option<()> {
        let keys = self.stack_keys(f.doc, stack)?;
        let &(_, (w, h)) = keys.own.get(stack.at)?;
        let level = mip_level(m, w, h).max(1);
        let mip_keys = tints.iter().enumerate().map(|(at, tint)| keys.mip_key(at, tint.clone(), level)).collect::<Option<Vec<_>>>()?;
        let store = images::store();
        if mip_keys.iter().all(|key| store.contains(key)) {
            return Some(());
        }
        let mut sampling = tints.to_vec();
        let pixels = keys
            .own
            .iter()
            .zip(&mut sampling)
            .map(|((own, _), tint)| {
                let mut key = own.clone();
                key.tint = tint.paper.is_some().then(|| tint.clone());
                tint.direct = key.tint.is_some();
                store.peek(&key)
            })
            .collect::<Option<Vec<_>>>()?;
        drop(store);
        let pixels_per_image = u64::from(w) * u64::from(h);
        let work = pixels_per_image * pixels.len() as u64;
        if self.stack_work.saturating_add(work) > self.stack_budget
            || vectorcraft_doc::cancel::is_cancelled()
            || images::StackSums::bytes(pixels.len() as u64, level, (u32::from(w), u32::from(h))) > decode_room()
            || !self.charge_stack_work(work)
        {
            return None;
        }
        for (key, pm) in mip_keys.into_iter().zip(images::stacked(&pixels, &sampling, level)?) {
            images::store().keep(key, Arc::new(pm));
        }
        Some(())
    }

    /// Keeps a stack member's reduced copy without counting a failed preview against the tiles.
    fn keep_stack_preview(&mut self, f: &Frame, im: &ImageObject, file: &FileImage, sizes: Tiled, look: Look) {
        if !self.made_stacks_only && wants_preview(f, file, sizes, look) {
            let failures = DecodeMark::now();
            let _kept = self.keep_preview(f, im, look, file.blob);
            failures.restore();
        }
    }

    /// Make the tiles `missing` of each image of `stack` at mip `mip` in one pass over their files. They are
    /// held until the stack is drawn, in case the store drops some for the others ([`Self::stack_tiles`]).
    /// `None` when there is no `room` for them or they can't be read, `Some(None)` after a cancel and past
    /// the frame's budget ([`Self::charge_stack_work`]).
    fn make_stack_tiles(&mut self, stack: &StackFiles, (mip, missing): (u8, &[(u32, u32)]), room: u64) -> Option<Option<()>> {
        let level = ImageLevel::new(stack.size, mip);
        let bytes: u64 = missing.iter().map(|&tile| tile_bytes(level, tile)).sum();
        if bytes.saturating_mul(stack.files.len() as u64) > room || !crate::paint::stack_tiles_fit(&stack.files, mip, missing) {
            return None;
        }
        let known = crate::paint::stack_places(&stack.files);
        if !self.charge_stack_work(crate::paint::stack_pixels_read(&known, stack.size, mip, missing)?) {
            self.stats.stacks_deferred += 1;
            return Some(None);
        }
        let of_file: Vec<_> = missing.iter().map(|tile| (mip, *tile)).collect();
        if !stack.files.iter().all(|file| takes_recolored(file.recolor.len(), stack.size, &of_file)) {
            return None;
        }
        let Some(made) = crate::paint::decode_stack_tiles(&stack.files, &known, &stack.tints, mip, missing) else {
            return vectorcraft_doc::cancel::is_cancelled().then_some(None);
        };
        for (tile, of_images) in missing.iter().zip(made) {
            for (at, pm) in of_images.into_iter().enumerate() {
                let pm = images::store().insert(stack.tile_key(at, mip, *tile)?, Arc::new(pm));
                self.stack_tiles.push((stack.id, pm));
            }
        }
        Some(Some(()))
    }

    /// The files of `stack`'s images, when each is read in tiles, none is CMYK, all are of one size and this frame
    /// colorizes the image drawn with `tint` in the stack too. They are found once for all its images.
    fn stack_files(&mut self, f: &Frame, stack: &crate::stacked::Stack, tint: &images::Tint) -> Option<Arc<StackFiles>> {
        let tinted = |files: &StackFiles| files.tints.get(stack.at) == Some(tint);
        if let Some((members, files)) = &self.stack_files
            && Arc::ptr_eq(members, &stack.members)
            && files.as_ref().is_none_or(|files| tinted(files))
        {
            return files.clone();
        }
        let files = self.find_stack_files(f, stack).map(Arc::new);
        self.stack_files = Some((stack.members.clone(), files.clone()));
        files.filter(|files| tinted(files))
    }

    /// [`Self::stack_files`], worked out.
    fn find_stack_files(&self, f: &Frame, stack: &crate::stacked::Stack) -> Option<StackFiles> {
        let (mut files, mut tints, mut own) = (Vec::new(), Vec::new(), Vec::new());
        let mut size = None;
        for n in stack.members.iter() {
            let NodeKind::Image(im) = &n.kind else { return None };
            let shown = f.doc.shown_image(n, im);
            let file = self.file_image(f.doc, &shown, shows_embedded(f.doc, n.extras()))?;
            let read = file.tiled(&shown).filter(|sizes| !sizes.inks)?.size;
            if *size.get_or_insert(read) != read {
                return None;
            }
            tints.push(image_tint(f.doc, n, f.ink, f.opts.proof.as_ref())?);
            files.push(crate::paint::StackFile { bytes: file.blob.bytes.clone(), recolor: file.recolor });
            // As [`Self::stacked_pixmap`] names them.
            let tint = n.colorize_opaque().then_some(images::Tint::OPAQUE);
            own.push((images::ImageKey { tint, own_grid: true, ..file.key }, file.size.unwrap_or_default()));
        }
        Some(StackFiles { id: stack.id(), size: size?, files, tints, keys: crate::stacked::StackKeys::new(own) })
    }
}

/// Charges each adjustment for the source pixels under the tiles before averaging.
fn takes_recolored(adjustments: usize, size: (u32, u32), tiles: &[(u8, (u32, u32))]) -> bool {
    if adjustments == 0 {
        return true;
    }
    let span = |at: u32, mip: u8, side: u32| {
        let long = u64::from(images::TILE) << mip;
        u64::from(side).saturating_sub(u64::from(at) * long).min(long)
    };
    let pixels = tiles.iter().map(|(mip, (col, row))| span(*col, *mip, size.0) * span(*row, *mip, size.1)).sum();
    (0..adjustments).all(|_| vectorcraft_effects::render_allowance::take_image(pixels))
}

/// Fills in the window's missing tiles from the file unless the warp prepass already holds them.
/// Returns `None` when a tile cannot be read or there is no room.
fn read_tiles(
    f: &Frame,
    (file, sizes): (&FileImage, Tiled),
    look: Look,
    (mip, window): (u8, &Window),
    tiles: &mut [WindowTile],
    tiles_held: bool,
) -> Option<()> {
    let early = early_tint(look.tint);
    let whole = Window::of_tiles(window.cols, window.rows, window.level).size;
    let largest = pixel_bytes((whole.0.min(images::TILE), whole.1.min(images::TILE)));
    let copies = tile_conversion_copies(f, look);
    let converted = if tiles_held && copies > 0 {
        let outputs: u64 = tiles.iter().filter(|(_, shown)| shown.is_none()).map(|(tile, _)| tile_bytes(window.level, *tile)).sum();
        outputs + largest * (copies - 1)
    } else {
        largest * copies
    };
    let with_inks = file.paints_inks(f, sizes, look);
    let inks = if with_inks && !tiles_held { pixel_bytes(whole) } else { 0 };
    let converted = converted.saturating_add(inks);
    let room = decode_room();
    let window_cost = window_bytes(window, tiles_held);
    if converted > room.saturating_sub(window_cost) || tiles_held && window_cost > room {
        return None;
    }
    // Held here until they are drawn, in case the store drops some for the others.
    let mut read: HashMap<(u32, u32), KeptTile> = HashMap::new();
    let mut missing = Vec::new();
    for (tile, _) in tiles.iter().filter(|(_, shown)| shown.is_none()) {
        match file.kept_tile(early, (mip, *tile), with_inks) {
            Some(kept) => {
                read.insert(*tile, kept);
            }
            None => missing.push((mip, *tile)),
        }
    }
    if !missing.is_empty() {
        if tiles_held || !takes_recolored(file.recolor.len(), sizes.size, &missing) {
            return None;
        }
        let made = file.read(sizes, &missing, early, with_inks)?;
        read.extend(missing.into_iter().map(|(_, tile)| tile).zip(made));
    }
    for (tile, shown) in tiles.iter_mut().filter(|(_, shown)| shown.is_none()) {
        // Its inks are held until its pixels are made of them.
        let KeptTile { shown: pm, inks: _inks } = read.remove(tile)?;
        *shown = if early.is_some() { Some(pm) } else { look_pixmap(f, file.tile_key(None, mip, *tile), pm, look, file.blob) };
    }
    Some(())
}
