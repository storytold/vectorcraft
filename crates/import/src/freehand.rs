//! FreeHand drawings (`.fh*`, and FreeHand templates `.ft*`): pages, layers, paths, text and
//! placed images from `vectorcraft-freehand`, mapped to editable VectorCraft art. The file is
//! never written back.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hasher as _};
use std::rc::Rc;
use std::sync::Arc;

use kurbo::{Affine, BezPath, Point, Rect, Vec2};
use vectorcraft_color::{Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::appearance::{Appearance, AppearanceItem, ArrowAlign, Arrowhead, CustomArrowhead, Dash, FillLayer, StrokeLayer};
use vectorcraft_doc::geom::{FillRule, PathData, shapes};
use vectorcraft_doc::links::{
    MISSING_SIDE, PROXY_MIME, dropped_path_key, hash_bytes, on_windows_drive, relative_stored_path, see_through_placeholder, unread_key,
};
use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
use vectorcraft_doc::pattern::{MAX_TILE_DEPTH, add_pattern};
use vectorcraft_doc::source::{Chunks, Source, SourceError, free_memory, need_memory};
use vectorcraft_doc::swatches::colorizes_transparency;
use vectorcraft_doc::text::{CHAR_SPACING, CharStyle, INLINE_MAX_SCALE, InlineArt, MAX_AKI, TextKind, TextObject, TextRun};
use vectorcraft_doc::{Artboard, Document, ImageBlob, ImageObject, Knockout, LayerColor, LinkInfo, Node, NodeKind, PatternDef, Symbol, cancel};
use vectorcraft_freehand::{self as fh, Fill, Item, Path as FhPath, Rgba, Stroke};

use super::load::{err, header_layout, is_raster_image, png_with_clip, raster_image_shared};
use super::ppi::png_chunks;
use super::{pcxread, psdread, pxrread, tgaread};
use crate::Result;
use crate::blend_depth::{UNBLENDED, unblend_deep};
use crate::load::{kept_unread, readable_and_kept};

mod dots;

/// Bytes the images of each chunk of a drawing ([`fh::CHUNK_BYTES`]) may take together, decoded as RGBA.
/// A small file can name many highly compressed images.
const IMAGE_BYTES: u64 = 2 * vectorcraft_doc::MAX_RASTER_ALLOC;

/// Maximum width and horizontal offset of inline art, in multiples of the type size.
const INLINE_MAX_HORIZONTAL_SCALE: f64 = 1000.0;

/// Patterns the tile fills of each chunk of a drawing may make. Each painted shape looks its pattern up by
/// name.
const MAX_PATTERNS: usize = 10_000;

/// About the memory that an object of the document takes, without its path points.
const NODE_BYTES: u64 = 2_000;

/// About the memory that a segment of a path takes in the document.
const SEGMENT_BYTES: u64 = 100;

/// About the memory that a dash or a gradient stop takes in the document.
const PAINT_BYTES: u64 = 100;

/// Bytes for a document text run before its strings.
const RUN_BYTES: u64 = size_of::<TextRun>() as u64;

/// The drawing of a FreeHand file, with its warnings.
pub fn import(bytes: &[u8]) -> Result<(Document, Vec<String>)> {
    import_source(Source::Borrowed(bytes))
}

/// [`import`] of a file that can be on disk. Its compressed records are decompressed as they are
/// read, so the file is not held beside them. The caller ends with [`Source::finish`], also after an
/// error, which tells whether the file changed during the read.
///
/// The limits hold for each chunk of the file, so a file has no limit of its own. Where the free memory
/// isn't known, as in the web app, every file is one chunk.
pub fn import_source(file: Source<'_>) -> Result<(Document, Vec<String>)> {
    import_within(file, fh::Limits::default(), fh::CHUNK_BYTES)
}

/// Whether the import goes on and `bytes` more fit in memory. Free memory that can no longer be read is
/// a refusal.
fn may_take(bytes: u64) -> bool {
    !cancel::is_cancelled() && (bytes == 0 || need_memory(bytes).is_ok())
}

/// [`import_source`] with `limits` for each chunk of `chunk` bytes.
fn import_within(file: Source<'_>, limits: fh::Limits, chunk: u64) -> Result<(Document, Vec<String>)> {
    let known = free_memory().is_some();
    let chunks = if known { Chunks::of(file.len(), chunk) } else { Chunks::default() };
    // One chunk is read without its memory being asked for where that isn't known.
    let more_memory: fn(u64) -> bool = if known { may_take } else { |_| !cancel::is_cancelled() };
    // A file past the size of one chunk's limit asks for all its memory.
    let unasked = if file.len() > limits.max_input as u64 { 0 } else { limits.unasked };
    let limits = fh::Limits { unasked, more_memory, ..limits.for_chunks(chunks.count(1)) };
    let read = match file {
        Source::File(_) => fh::read_parts(file.head(), file.len(), |at| file.reader(at), limits),
        Source::Borrowed(_) | Source::Shared(_) => fh::read(file.head(), limits),
    };
    // A canceled read ends as a cancel and not as an error of the file.
    cancel::check()?;
    let failed = |e: fh::Error| if e.is_memory() { SourceError::Memory.into() } else { err(e.to_string()) };
    let drawn = read.map_err(failed)?;
    let mut b = Builder {
        image_bytes: chunks.most(IMAGE_BYTES),
        max_patterns: chunks.count(MAX_PATTERNS),
        room: fh::Room::new(&limits),
        ..Builder::new(Document::new(612.0, 792.0))
    };
    b.document(&drawn);
    cancel::check()?;
    b.room.check().map_err(failed)?;
    b.doc.limit_depth_noting(&mut b.warnings);
    let mut warnings: Vec<String> = drawn.warnings.iter().map(|w| format!("FreeHand: {w}.")).collect();
    warnings.extend(b.warnings.iter().map(|w| format!("FreeHand: {w}.")));
    Ok((b.doc, warnings))
}

struct Builder {
    doc: Document,
    warnings: Vec<String>,
    layer: u8,
    /// Stored images by the address of their file's bytes, or why one was left out. Each entry holds
    /// its file, so no other file can take the address.
    images: HashMap<usize, (Arc<Vec<u8>>, StoreResult)>,
    /// What is left of [`IMAGE_BYTES`] for each chunk.
    image_bytes: u64,
    /// [`MAX_PATTERNS`] for each chunk.
    max_patterns: usize,
    /// The memory the document takes. After a refusal no more art is made, and the import fails.
    room: fh::Room,
    /// What every linked image shows until its file is read, and the hash of it.
    placeholder: Option<(Arc<Vec<u8>>, String)>,
    /// The patterns made so far by the address of their tile. Each entry holds its tile, so no other
    /// tile can take the address.
    patterns: HashMap<usize, Pattern>,
    /// The most patterns nested in the art read since the last tile was started.
    pattern_levels: u32,
    /// Tiles whose art is read now. Each one has a place in `max_patterns`.
    open_patterns: usize,
    /// Arrowheads by the address of their art, `None` for one that was left off. Each entry holds its
    /// art, so no other art can take the address.
    arrows: HashMap<usize, (Arc<fh::Arrowhead>, Option<Arrowhead>)>,
    /// Art in lines of text by the address of the shape, `None` for unusable art.
    /// Each entry holds its shape, so no other shape can take the address.
    shapes: HashMap<usize, (Arc<fh::TextShape>, Option<Rc<ShapeArt>>)>,
    /// One address in `shapes` per [`Print`].
    shape_prints: HashMap<u64, usize>,
}

struct ShapeArt {
    node: Arc<Node>,
    bounds: Rect,
    /// The symbol's name, set when the first run that can use the art adds the symbol.
    symbol: OnceCell<String>,
    /// The most patterns nested in the art.
    pattern_levels: u32,
}

/// Hashes the full debug text of a shape, with stored image files and tiles represented by size and address.
struct Print(DefaultHasher);

impl Print {
    fn of(shape: &fh::TextShape) -> u64 {
        let mut print = Self(DefaultHasher::new());
        let _ = write!(print, "{shape:?}");
        print.0.finish()
    }
}

impl std::fmt::Write for Print {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.0.write(text.as_bytes());
        Ok(())
    }
}

/// About the memory that the document takes for the dashes and the gradient stops of `path`.
fn paint_bytes(path: &FhPath) -> u64 {
    let dashes = path.stroke.as_ref().map_or(0, |stroke| stroke.dash.len());
    let stops = match &path.fill {
        Fill::Linear { stops, .. } | Fill::Radial { stops, .. } => stops.len(),
        Fill::None | Fill::Solid(_) | Fill::Tile { .. } => 0,
    };
    PAINT_BYTES * (dashes + stops) as u64
}

/// Whether the link to a file at `path` keeps that path: a local one that can name a file on a current
/// system. A classic Mac OS path gives way to the file name.
fn keeps_path(path: &str) -> bool {
    craft_docpath::is_local(path) && vectorcraft_doc::links::path_separators(path) != [':']
}

/// About the memory that the document takes for `item`, without the objects in it.
fn node_bytes(item: &Item) -> u64 {
    let (path, objects) = match item {
        Item::Path(path) => (path, 1),
        // Each part of a compound path is an object, and a clipping path is one in its group.
        Item::Compound(path) | Item::ClipGroup { clip: path, .. } => (path, 1 + path.subpaths.len() as u64),
        Item::Text(text) => {
            let runs: u64 = text.runs.iter().map(|run| RUN_BYTES + run.text.len() as u64 + run.font.len() as u64).sum();
            let segments = text.path.as_ref().map_or(0, |path| path.cubics.len() as u64);
            return NODE_BYTES + runs + SEGMENT_BYTES * segments;
        }
        Item::Image(fh::Image { file: fh::ImageFile::Linked(file), .. }) => {
            // A link keeps its path, and with it the path from the drawing's folder or else the file name.
            let path = file.path.as_deref().filter(|path| keeps_path(path)).unwrap_or(&file.name);
            let relative = relative_stored_path(path).map_or(file.name.len(), |relative| relative.len());
            return NODE_BYTES + (path.len() + relative) as u64;
        }
        _ => return NODE_BYTES,
    };
    let segments: u64 = path.subpaths.iter().map(|sub| sub.cubics.len() as u64).sum();
    NODE_BYTES * objects + SEGMENT_BYTES * segments + paint_bytes(path)
}

/// What a tile became.
struct Pattern {
    _tile: Arc<fh::Tile>,
    /// `None` when the tile was left out.
    name: Option<String>,
    /// How many patterns are nested in it, itself included.
    levels: u32,
}

/// A decoded image file, or why it was left out.
type StoreResult = std::result::Result<Stored, &'static str>;

/// A decoded image file.
#[derive(Clone)]
struct Stored {
    key: String,
    /// The picture, which the document holds once an instance of it is placed.
    blob: ImageBlob,
    width: u32,
    height: u32,
    /// From the picture as it is shown to the picture as the file stores it, both in a unit square.
    turn: Affine,
    color: PictureColor,
    /// A black-and-white picture, whose box can be that of its dots. Its instances share it.
    bilevel: Option<Rc<dots::Bilevel>>,
}

/// Which colors the drawing can give a stored picture.
#[derive(Clone, Copy)]
enum PictureColor {
    /// None: it is a color picture and keeps its own colors.
    Own,
    /// Any color: it is black-and-white or gray.
    Any,
    /// Black or white: it is gray with an alpha channel.
    BlackOrWhite,
    /// None: it is gray, but is not stored as a grayscale image.
    UnavailableGray,
}

impl Builder {
    fn new(doc: Document) -> Self {
        Self {
            doc,
            warnings: Vec::new(),
            layer: 0,
            images: HashMap::new(),
            image_bytes: IMAGE_BYTES,
            max_patterns: MAX_PATTERNS,
            room: fh::Room::new(&fh::Limits::default()),
            placeholder: None,
            patterns: HashMap::new(),
            pattern_levels: 0,
            open_patterns: 0,
            arrows: HashMap::new(),
            shapes: HashMap::new(),
            shape_prints: HashMap::new(),
        }
    }

    fn warn(&mut self, w: &str) {
        if !self.warnings.iter().any(|x| x == w) {
            self.warnings.push(w.to_string());
        }
    }

    fn document(&mut self, drawn: &fh::Document) {
        let names: u64 = drawn.layers.iter().map(|layer| layer.name.len() as u64).sum();
        // A refusal ends the import, so nothing is made after it.
        if self.room.take(NODE_BYTES * (drawn.pages.len() + drawn.layers.len()) as u64 + names).is_err() {
            return;
        }
        let pages = if drawn.pages.is_empty() { vec![fh::Page { x: 0.0, y: 0.0, width: 612.0, height: 792.0 }] } else { drawn.pages.clone() };
        // The allocator advances the document high-water mark on every call, even during collect.
        self.doc.artboards = pages
            .iter()
            .enumerate()
            .filter(|(_, p)| p.width.is_finite() && p.height.is_finite() && p.width > 0.0 && p.height > 0.0)
            .map(|(i, p)| Artboard {
                id: self.doc.next_artboard_id_above(None),
                name: format!("Page {}", i + 1),
                rect: Rect::new(p.x, p.y, p.x + p.width, p.y + p.height),
                locked: false,
                show_center_mark: false,
                show_cross_hairs: false,
                show_video_safe_areas: false,
                video_ruler_pixel_aspect_ratio: 1.0,
                color: None,
                guide_label: None,
            })
            .collect();
        if self.doc.artboards.is_empty() {
            self.doc.artboards = Document::new(612.0, 792.0).artboards;
            self.warn("the file had no page with a size; a US Letter page was used");
        }
        self.doc.recenter_canvas();
        self.doc.layers = drawn
            .layers
            .iter()
            .map(|layer| {
                let kids = layer.items.iter().filter_map(|item| self.item(item)).collect();
                self.layer_node(&layer.name, kids, layer.visible, layer.locked)
            })
            .collect();
        if self.room.check().is_err() {
            return;
        }
        if self.doc.layers.is_empty() {
            let empty = self.layer_node("Layer 1", Vec::new(), true, false);
            self.doc.layers.push(empty);
        }
        // This import copies no objects into its blends.
        let mut deep = unblend_deep(&mut self.doc.layers, 1, &mut HashSet::new());
        for pattern in &mut self.doc.patterns {
            deep |= unblend_deep(&mut pattern.art, 1, &mut HashSet::new());
        }
        if deep {
            self.warn(UNBLENDED);
        }
    }

    fn layer_node(&mut self, name: &str, children: Vec<Arc<Node>>, visible: bool, locked: bool) -> Arc<Node> {
        let id = self.doc.alloc_id();
        self.layer = self.layer.wrapping_add(1);
        let label = if name.is_empty() { format!("Layer {}", self.layer) } else { name.to_string() };
        let mut n = Node::layer(id, &label, LayerColor::Preset(self.layer % 9));
        n.visible = visible;
        n.locked = locked;
        if let Some(c) = n.children_mut() {
            *c = children;
        }
        Arc::new(n)
    }

    fn item(&mut self, item: &Item) -> Option<Arc<Node>> {
        self.room.take(node_bytes(item)).ok()?;
        match item {
            Item::Group(kids) => {
                let children: Vec<_> = kids.iter().filter_map(|k| self.item(k)).collect();
                Some(Arc::new(Node::new(self.doc.alloc_id(), NodeKind::Group { children, clip: false })))
            }
            Item::ClipGroup { clip, children } => {
                let art: Vec<_> = children.iter().filter_map(|k| self.item(k)).collect();
                if !art.iter().any(|n| holds_art(n)) {
                    // Nothing is left to clip. The shape opens as the path or compound path it is, with
                    // its own paint.
                    return Some(if clip.subpaths.len() > 1 { self.compound(clip) } else { self.path_node(clip, false) });
                }
                // A clipping path paints its fill under the art it clips and its stroke over it.
                let mut nodes = vec![self.path_node(clip, true)];
                nodes.extend(art);
                Some(Arc::new(Node::new(self.doc.alloc_id(), NodeKind::Group { children: nodes, clip: true })))
            }
            Item::Blend { ends, steps } => {
                // The reader blends only paths and groups of paths, and each of those makes a node.
                let children = ends.iter().filter_map(|end| self.item(end)).collect();
                let spec = BlendSpec { spacing: BlendSpacing::Steps(*steps), ..BlendSpec::default() };
                let mut blend = Node::new(self.doc.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) });
                // As in a new blend, translucent steps do not show through each other.
                blend.knockout = Knockout::On;
                Some(Arc::new(blend))
            }
            Item::Compound(path) => Some(self.compound(path)),
            Item::Path(path) => Some(self.path_node(path, false)),
            Item::Text(text) => self.text(text),
            Item::Image(image) => self.image(image),
        }
    }

    /// A placed image, embedded or linked as in the drawing, or a warning that says why it was left out.
    fn image(&mut self, image: &fh::Image) -> Option<Arc<Node>> {
        self.image_node(image).inspect_err(|why| self.warn(why)).ok()
    }

    fn image_node(&mut self, image: &fh::Image) -> std::result::Result<Arc<Node>, &'static str> {
        const OUTSIDE: &str = "a placed image outside the drawing area was left out";
        // From a unit square to the parallelogram the file places the picture in. This is checked
        // first, so an image outside is not stored and takes nothing from the allowance.
        let place = Affine::new([image.right[0], image.right[1], image.down[0], image.down[1], image.origin[0], image.origin[1]]);
        if !in_drawing_area(place) {
            return Err(OUTSIDE);
        }
        let bytes = match &image.file {
            fh::ImageFile::Stored(bytes) => bytes,
            fh::ImageFile::Linked(file) => return self.linked_node(file, place, image),
        };
        // Instances of one image file share the stored image and what was read from it.
        let file = bytes.as_ptr() as usize;
        let Stored { key, blob, width, height, turn, color: picture_color, bilevel } = match self.images.get(&file) {
            Some((_, stored)) => stored.clone(),
            None => {
                let stored = self.store(bytes);
                self.images.insert(file, (Arc::clone(bytes), stored.clone()));
                stored
            }
        }?;
        // The pixel grid fills that parallelogram, or its dots do and the white border lies around it.
        let part = bilevel.map_or(Ok(None), |picture| picture.boxed_part(image.size, &blob, (width, height), turn, &mut self.room));
        let part = part.inspect_err(|why| self.warn(why)).unwrap_or(None);
        let place = part.map_or(place, |part| place * unit_square_of(part));
        if part.is_some() && !in_drawing_area(place) {
            return Err(OUTSIDE);
        }
        self.doc.images.entry(key.clone()).or_insert(blob);
        let (w, h) = (f64::from(width.max(1)), f64::from(height.max(1)));
        let xf = place * turn * Affine::scale_non_uniform(1.0 / w, 1.0 / h);
        let object = ImageObject { key, width, height, xf, link: None, placement: Default::default(), pixels: None };
        let mut node = Node::new(self.doc.alloc_id(), NodeKind::Image(Box::new(object)));
        match picture_color {
            PictureColor::Any => self.colorize(&mut node, image, false),
            PictureColor::BlackOrWhite => self.colorize(&mut node, image, true),
            PictureColor::UnavailableGray if image.transparent || image.color.is_some_and(|c| color(c) != Color::BLACK) => {
                self.warn("the color or the see-through white of a gray image was left off");
            }
            _ => {}
        }
        Ok(Arc::new(node))
    }

    /// Draw `node`, a black-and-white or gray picture, in the color the drawing gives it. Its white is
    /// see-through or solid, as the drawing says. `alpha` says that its pixels have an alpha channel.
    fn colorize(&mut self, node: &mut Node, image: &fh::Image, alpha: bool) {
        let given = image.color.map(|c| Paint::solid(color(c)));
        let taken = given.clone().filter(|paint| !alpha || colorizes_transparency(&self.doc, paint));
        if taken != given {
            self.warn("the color of a gray image with an alpha channel was left off");
        }
        // Without a color the picture is black, which only see-through white needs a paint for.
        let paint = taken.or_else(|| image.transparent.then(|| Paint::solid(Color::BLACK)));
        let mut extras = node.extras_mut();
        extras.colorize = paint.map(Box::new);
        // Kept without a color too, for the color Fill gives the picture later.
        extras.colorize_opaque = !image.transparent;
    }

    /// An image linked to `file` that fills the unit square under `place`. It shows a placeholder, with
    /// the art under it visible, until vectorcraft-engine's `cmd::links::resolve` reads the file, which
    /// keeps the image's corners.
    fn linked_node(&mut self, file: &fh::LinkedFile, place: Affine, image: &fh::Image) -> std::result::Result<Arc<Node>, &'static str> {
        let (bytes, hash) = match &self.placeholder {
            Some(made) => made.clone(),
            None => {
                let bytes = see_through_placeholder().ok_or("linked images were left out")?;
                let hash = hash_bytes(&bytes);
                self.placeholder.insert((Arc::new(bytes), hash)).clone()
            }
        };
        let (path, key) = match file.path.as_deref() {
            Some(path) if !keeps_path(path) => (file.name.as_str(), dropped_path_key(&hash, path)),
            // Placing the drawing replaces such a path on another system.
            Some(path) if on_windows_drive(path) && !cfg!(windows) => (path, dropped_path_key(&hash, path)),
            path => {
                let path = path.unwrap_or(&file.name);
                (path, unread_key(&hash, path))
            }
        };
        if !self.doc.images.contains_key(&key) {
            let blob = ImageBlob { mime: PROXY_MIME.into(), bytes: bytes.clone(), proxy: Some(bytes), file_font: Default::default() };
            self.doc.images.insert(key.clone(), blob);
        }
        let xf = place * Affine::scale(1.0 / f64::from(MISSING_SIDE));
        // The file is looked for in the drawing's folder too: at a path from there, or else by its name.
        let relative = relative_stored_path(path).or_else(|| Some(file.name.clone()));
        let link = Some(LinkInfo { relative, ..LinkInfo::new(path) });
        let object = ImageObject { key, width: MISSING_SIDE, height: MISSING_SIDE, xf, link, placement: Default::default(), pixels: None };
        let mut node = Node::new(self.doc.alloc_id(), NodeKind::Image(Box::new(object)));
        // The placeholder does not show the color. `cmd::links` takes it off when the file turns out
        // not to be black-and-white or gray.
        self.colorize(&mut node, image, false);
        Ok(Arc::new(node))
    }

    /// `file` decoded within what is left of [`IMAGE_BYTES`].
    fn store(&mut self, file: &Arc<Vec<u8>>) -> StoreResult {
        const PAST_LIMIT: &str = "placed images past the safety limit were left out";
        const DAMAGED: &str = "a placed image that is damaged or in a format that could not be read was left out";
        // A header can declare sides whose product does not fit.
        let rgba = |w: u32, h: u32| (u64::from(w) * u64::from(h)).saturating_mul(4);
        let left = self.image_bytes;
        // A GIF's first frame can be larger than the screen its header gives, and is decoded whole.
        let frame = gif_first_frame(file).map_or(0, |(w, h)| rgba(w, h));
        let header = header_layout(file);
        let known = header.map(|(_, w, h, _)| rgba(w, h).max(frame));
        let own_size = || psdread::size(file).or_else(|| tgaread::size(file)).or_else(|| pxrread::size(file));
        let declared = known.or_else(|| own_size().map(|(w, h)| rgba(w, h)));
        if left == 0 || declared.is_some_and(|bytes| bytes > left) {
            return Err(PAST_LIMIT);
        }
        // The picture can be decoded, unless it is past the limit of one image, and stored as another
        // file. Its samples can take more than one byte. A refusal ends the import.
        let samples = header.map_or(0, |(_, w, h, per_pixel)| (u64::from(w) * u64::from(h)).saturating_mul(per_pixel));
        let decoded = Some(samples.max(declared.unwrap_or(0))).filter(|bytes| *bytes <= vectorcraft_doc::raster_allowance(file));
        self.room.take(decoded.unwrap_or(0)).map_err(|_| PAST_LIMIT)?;
        let read = raster_image_shared(file).and_then(|mut r| {
            r.blob = readable_and_kept(r.blob, kept_unread(file), false)?;
            Ok(r)
        });
        // A picture too large to decode whole was not checked above. The renderer reads some of them
        // at a reduced size.
        let unchecked = read.as_ref().ok().map(|r| &r.blob).filter(|blob| kept_unread(file) && blob.exceeds_decode_limit());
        let undrawable = unchecked.is_some_and(|blob| vectorcraft_render::reduced_size(&blob.bytes).is_none());
        let used = match (&read, known) {
            // A picture this large is refused before it is decoded.
            (Err(_), Some(bytes)) if bytes > vectorcraft_doc::raster_allowance(file) => 0,
            (Ok(_), Some(_)) if undrawable => 0,
            (_, Some(bytes)) => bytes,
            (Ok(r), None) => rgba(r.width, r.height),
            // How far the decoder got is not known. A small share stops a drawing full of such
            // files and leaves room for the good ones.
            (Err(_), None) if is_raster_image(file) => IMAGE_BYTES / 64,
            (Err(_), None) => 0,
        };
        self.image_bytes = left.saturating_sub(used);
        // The other formats give their size only once decoded. That work counts, so a drawing full
        // of pictures past the limit does not decode every one.
        if read.is_ok() && (used > left || undrawable) {
            return Err(PAST_LIMIT);
        }
        if unchecked.is_some_and(|blob| !vectorcraft_render::image_decodable(blob)) {
            return Err(DAMAGED);
        }
        let mut r = read.map_err(|_| DAMAGED)?;
        // What the picture leaves out of its file, as Place says it.
        if let Some(note) = &r.note {
            self.warn(note);
        }
        let gray = is_gray(file);
        let mut gray_source = gray.then(|| r.blob.gray_source()).flatten();
        // A palette of grays and a gray PSD are stored as RGB. Fill colors only the pixels of a
        // grayscale image, so the picture is stored again as one, unless that would lose the frames
        // of an animation.
        if gray
            && gray_source.is_none()
            && craft_image_codecs::has_unretained_source_data(&r.blob.bytes).is_ok_and(|more| !more)
            && let Some(blob) = r.blob.rgba().and_then(|shown| r.blob.map_gray(shown, shown_level))
        {
            (r.width, r.height) = vectorcraft_doc::header_size(&blob.bytes).unwrap_or((r.width, r.height));
            (r.key, r.blob) = (blob.content_key(), blob);
            // The new PNG keeps the clipping path of a PSD, as the one it replaces did.
            let clip = r.clip.take().map(|(path, _)| path);
            r = png_with_clip(r, clip);
            gray_source = r.blob.gray_source();
        }
        let color = match gray_source {
            Some(source) if source.alpha => PictureColor::BlackOrWhite,
            Some(_) => PictureColor::Any,
            None if gray => PictureColor::UnavailableGray,
            None => PictureColor::Own,
        };
        let blob = if let Some(blob) = self.doc.images.get(&r.key) {
            blob.clone()
        } else {
            self.room.take(r.blob.bytes.len() as u64).map_err(|_| PAST_LIMIT)?;
            r.blob
        };
        let bilevel = if gray { dots::Bilevel::of(file).map(Rc::new) } else { None };
        Ok(Stored { key: r.key, blob, width: r.width, height: r.height, turn: stored_turn(file), color, bilevel })
    }

    /// `path` with its paint, as the clipping path of a clip group when `clipping` is set.
    fn path_node(&mut self, path: &FhPath, clipping: bool) -> Arc<Node> {
        let rule = if path.even_odd { FillRule::EvenOdd } else { FillRule::NonZero };
        let data = path_data(path);
        let bounds = data.bounds();
        let mut n = Node::new(self.doc.alloc_id(), NodeKind::Path { path: data, rule, live: None, clipping, guide: false });
        n.appearance = self.appearance(path, bounds).into();
        Arc::new(n)
    }

    fn compound(&mut self, path: &FhPath) -> Arc<Node> {
        let rule = if path.even_odd { FillRule::EvenOdd } else { FillRule::NonZero };
        let data = path_data(path);
        let mut children = Vec::new();
        for sub in &path.subpaths {
            let one = FhPath { subpaths: vec![sub.clone()], even_odd: path.even_odd, fill: Fill::None, stroke: None };
            let child = path_data(&one);
            children.push(Arc::new(Node::new(self.doc.alloc_id(), NodeKind::Path { path: child, rule, live: None, clipping: false, guide: false })));
        }
        let mut n = Node::new(self.doc.alloc_id(), NodeKind::Compound { children, rule });
        n.appearance = self.appearance(path, data.bounds()).into();
        Arc::new(n)
    }

    fn appearance(&mut self, path: &FhPath, bounds: Option<Rect>) -> Appearance {
        let bounds = bounds.unwrap_or(Rect::new(0.0, 0.0, 1.0, 1.0));
        let mut items = Vec::new();
        if let Some((paint, opacity)) = self.fill(&path.fill, bounds) {
            let mut layer = FillLayer::new(paint);
            layer.opacity = opacity;
            items.push(AppearanceItem::Fill(layer));
        }
        if let Some(stroke) = &path.stroke
            && let Some(layer) = self.stroke(stroke)
        {
            items.push(AppearanceItem::Stroke(layer));
        }
        Appearance { items, ..Appearance::default() }
    }

    fn fill(&mut self, fill: &Fill, bounds: Rect) -> Option<(Paint, f32)> {
        match fill {
            Fill::None => None,
            Fill::Solid(c) => Some((Paint::solid(color(*c)), c.a.clamp(0.0, 1.0) as f32)),
            Fill::Linear { angle, start, end, stops } => {
                let kind = GradientKind::Linear;
                let geom = GradientGeom { start: Point::new(start[0], start[1]), end: Point::new(end[0], end[1]), aspect: 1.0, focal: None };
                Some((gradient(kind, stops, geom, *angle), 1.0))
            }
            Fill::Radial { cx, cy, stops } => {
                let kind = GradientKind::Radial;
                let centre = Point::new(bounds.x0 + *cx * bounds.width(), bounds.y0 + *cy * bounds.height());
                let radius = bounds.width().max(bounds.height()) / 2.0;
                let geom = GradientGeom { start: centre, end: centre + Vec2::new(radius.max(0.0), 0.0), aspect: 1.0, focal: None };
                Some((gradient(kind, stops, geom, 0.0), 1.0))
            }
            Fill::Tile { tile, xf } => Some((Paint::Pattern { pattern: self.pattern(tile)?, xf: Affine::new(*xf) }, 1.0)),
        }
    }

    /// The name of the pattern with the art of `tile`, which every shape filled with it shares, or
    /// `None` after a warning that says why the shape is left unfilled.
    fn pattern(&mut self, tile: &Arc<fh::Tile>) -> Option<String> {
        let key = Arc::as_ptr(tile) as usize;
        if let Some(made) = self.patterns.get(&key) {
            self.pattern_levels = self.pattern_levels.max(made.levels);
            return made.name.clone();
        }
        // This is checked before the art is read, so that a tile without a pattern takes nothing from
        // the images' allowance. A tile inside another one does not take the place of that one.
        if self.doc.patterns.len() + self.open_patterns >= self.max_patterns {
            self.warn("tile fills past the safety limit were left unfilled");
            return None;
        }
        let around = std::mem::replace(&mut self.pattern_levels, 0);
        self.open_patterns += 1;
        let art: Vec<_> = tile.items.iter().filter_map(|item| self.item(item)).collect();
        self.open_patterns -= 1;
        let levels = self.pattern_levels + 1;
        self.pattern_levels = around.max(levels);
        if levels > MAX_TILE_DEPTH {
            self.warn("tile fills nested more than 4 deep show the innermost ones in one color");
        }
        let name = if art.iter().all(|n| draws_nothing(n)) {
            self.warn("a tile fill whose art could not be read was left unfilled");
            None
        } else {
            let name = format!("Pattern {}", self.doc.patterns.len() + 1);
            let mut def = PatternDef::new(&name, art);
            let [left, top, right, bottom] = tile.bounds;
            def.tile = Rect::new(left, top, right, bottom);
            add_pattern(&mut self.doc, def);
            Some(name)
        };
        let made = Pattern { _tile: Arc::clone(tile), name: name.clone(), levels };
        self.patterns.insert(key, made);
        name
    }

    fn stroke(&mut self, stroke: &Stroke) -> Option<StrokeLayer> {
        if !stroke.width.is_finite() {
            self.warn("a stroke with a non-finite weight was left off");
            return None;
        }
        let mut layer = StrokeLayer::new(Paint::solid(color(stroke.color)), stroke.width);
        layer.opacity = stroke.color.a.clamp(0.0, 1.0) as f32;
        if stroke.dash.len() >= 2 {
            layer.dash = Some(Dash { pattern: stroke.dash.clone(), offset: 0.0, align_corners: false });
        }
        layer.start_arrow = stroke.start_arrow.as_ref().and_then(|head| self.arrowhead(head));
        layer.end_arrow = stroke.end_arrow.as_ref().and_then(|head| self.arrowhead(head));
        // The line keeps its full length, and the heads stand past its ends.
        layer.arrow_align = ArrowAlign::Extend;
        layer.keep_in_range();
        if layer.width > 0.0 && layer.width < StrokeLayer::LEAST_ARROW_WEIGHT && (layer.start_arrow.is_some() || layer.end_arrow.is_some()) {
            self.warn("arrowheads on lines thinner than 0.25 pt were drawn as large as on a line of 0.25 pt");
        }
        Some(layer)
    }

    /// `head` as a custom arrowhead, or a warning when it is past the limits of one. Strokes that share
    /// the art share the arrowhead.
    fn arrowhead(&mut self, head: &Arc<fh::Arrowhead>) -> Option<Arrowhead> {
        let address = Arc::as_ptr(head) as usize;
        if let Some((_, made)) = self.arrows.get(&address) {
            return made.clone();
        }
        self.room.take(SEGMENT_BYTES * head.outline.cubics.len() as u64).ok()?;
        let made = custom_head(format!("Arrowhead {}", self.arrows.len() + 1), head);
        if made.is_none() {
            self.warn("an arrowhead that is too large or has too many points was left off");
        }
        self.arrows.insert(address, (Arc::clone(head), made.clone()));
        made
    }

    fn text(&mut self, text: &fh::Text) -> Option<Arc<Node>> {
        let mut runs = Vec::with_capacity(text.runs.len());
        for run in &text.runs {
            match &run.shape {
                Some(shape) => runs.extend(self.shape_run(run, shape)),
                None => runs.push(TextRun::new(run.text.clone(), style_of(run, &mut self.doc.unresolved_fonts))),
            }
        }
        let first = runs.first()?;
        let mut obj = TextObject::point(Point::new(text.x, text.y), &first.text, first.style.clone());
        let [a, b, c, d] = text.axes;
        obj.xf = Affine::new([a, b, c, d, text.x, text.y]);
        obj.runs = runs;
        if let Some(line) = &text.path {
            let line = FhPath { subpaths: vec![line.clone()], even_odd: false, fill: Fill::None, stroke: None };
            obj.kind = TextKind::OnPath { path: path_data(&line), start: 0.0, end: None };
        } else if let Some([right, down]) = text.baseline {
            // The box is too low for the lines of many fonts, which would hide the text.
            obj.xf *= Affine::translate((right, down));
        } else if text.width > 0.5 && text.height > 0.5 && text.width.is_finite() && text.height.is_finite() {
            obj.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, text.width, text.height)) };
        }
        Some(Arc::new(Node::new(self.doc.alloc_id(), NodeKind::Text(Box::new(obj)))))
    }

    /// `shape` as an inline graphic in the style of `run`: its baseline on the baseline of the text,
    /// at the size and with the room that the type size gives it.
    fn shape_run(&mut self, run: &fh::TextRun, shape: &Arc<fh::TextShape>) -> Option<TextRun> {
        let mut style = style_of(run, &mut self.doc.unresolved_fonts);
        let Some((art, bounds)) = self.shape_symbol(shape, &style) else {
            self.warn("shapes in a line of text that could not be drawn were left out");
            return None;
        };
        // The text moves on by the space before the art, the art's own width and the tracking.
        let em = 1000.0 / shape.height;
        let before = bounds.x0 * em;
        style.aki_left = before.clamp(0.0, MAX_AKI);
        // A hundredth of the type size, which the edge of a thin stroke stays within.
        if (style.aki_left - before).abs() > 10.0 {
            self.warn("some shapes in a line of text start left of their place or far to its right and were moved");
        }
        let room = (shape.width - bounds.width()) * em - style.aki_left;
        style.tracking = room.clamp(*CHAR_SPACING.start(), *CHAR_SPACING.end());
        if style.tracking != room {
            self.warn("the space after some shapes in a line of text is past the tracking limits and was changed");
        }
        Some(TextRun::inline(art, style))
    }

    /// Seat the shape in the run and register its symbol when the placement fits.
    fn shape_symbol(&mut self, shape: &Arc<fh::TextShape>, style: &CharStyle) -> Option<(InlineArt, Rect)> {
        let drawn = self.shape_art(shape)?;
        let bounds = drawn.bounds;
        let mut art = InlineArt { scale: bounds.height() / shape.height, bounds: Some(bounds), ..InlineArt::new(String::new()) };
        seat(&mut art, style);
        if art.safe_shift() != art.baseline_shift {
            return None;
        }
        art.symbol = drawn
            .symbol
            .get_or_init(|| {
                let name = format!("{SHAPE_SYMBOL}{}", self.doc.symbols.len() + 1);
                self.doc.symbols.push(Symbol { name: name.clone(), art: drawn.node.clone(), dynamic: false });
                name
            })
            .clone();
        // Text in a tile nests the patterns of its shapes in the pattern of the tile.
        self.pattern_levels = self.pattern_levels.max(drawn.pattern_levels);
        Some((art, bounds))
    }

    /// Find or build the art of a shape. Shapes with the same print and art share it.
    fn shape_art(&mut self, shape: &Arc<fh::TextShape>) -> Option<Rc<ShapeArt>> {
        let address = Arc::as_ptr(shape) as usize;
        if let Some((_, made)) = self.shapes.get(&address) {
            return made.clone();
        }
        let print = Print::of(shape);
        let other = *self.shape_prints.entry(print).or_insert(address);
        let made = match self.shapes.get(&other) {
            Some((other, made)) if other == shape => made.clone(),
            _ => self.draw_shape(shape).map(Rc::new),
        };
        self.shapes.insert(address, (Arc::clone(shape), made.clone()));
        made
    }

    /// Build the symbol art if it draws something and fits the scale limits.
    fn draw_shape(&mut self, shape: &fh::TextShape) -> Option<ShapeArt> {
        let around = std::mem::replace(&mut self.pattern_levels, 0);
        let mut nodes: Vec<_> = shape.items.iter().filter_map(|item| self.item(item)).collect();
        let pattern_levels = std::mem::replace(&mut self.pattern_levels, around);
        if unblend_deep(&mut nodes, 1, &mut HashSet::new()) {
            self.warn(UNBLENDED);
        }
        let art = match nodes.pop() {
            Some(only) if nodes.is_empty() => only,
            last => {
                nodes.extend(last);
                Arc::new(Node::new(self.doc.alloc_id(), NodeKind::Group { children: nodes, clip: false }))
            }
        };
        if draws_nothing(&art) {
            return None;
        }
        let bounds = art.visual_bounds().filter(|b| {
            b.is_finite()
                && b.height() > 1e-9
                && b.height() / shape.height <= INLINE_MAX_SCALE
                && b.width() / shape.height <= INLINE_MAX_HORIZONTAL_SCALE
                && b.x0.abs() / shape.height <= INLINE_MAX_HORIZONTAL_SCALE
        })?;
        Some(ShapeArt { node: art, bounds, symbol: OnceCell::new(), pattern_levels })
    }
}

/// Shift `art`, a shape of the drawing in a run of `style`, so that its baseline (y = 0) is on the
/// baseline of the text. The layout centers it on the middle of the capitals of the run's font.
fn seat(art: &mut InlineArt, style: &CharStyle) {
    let Some(bounds) = art.bounds.filter(|b| b.height() > 0.0) else { return };
    // The face that the layout measures the graphic with, also when the font is missing.
    let fonts = vectorcraft_text::FontDb::global();
    let face = fonts.style_face(style).or_else(|| fonts.face_covering('a'));
    let cap = face.map_or(0.7, |f| f.cap_height() / f.units_per_em()) * style.size;
    art.baseline_shift = -bounds.center().y * art.scale * style.size / bounds.height() - cap / 2.0;
}

/// Starts the names of the symbols of shapes in text. A copy placed in another document can get a
/// number after its name.
const SHAPE_SYMBOL: &str = "Text shape ";

/// Put the shape that `run` of a FreeHand drawing holds, if any, back on the baseline after the run
/// got another font. Other inline graphics, such as a picture placed with a text, keep their place.
pub fn seat_shape(run: &mut TextRun) {
    if let Some(art) = run.inline.as_mut().filter(|art| art.symbol.starts_with(SHAPE_SYMBOL)) {
        seat(art, &run.style);
    }
}

/// Whether `n` is anything but a group with nothing in it, or with only such groups. An image that
/// was left out can leave one behind.
fn holds_art(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Group { children, .. } => children.iter().any(|n| holds_art(n)),
        _ => true,
    }
}

/// How far inside the coordinate limit a placed picture has to end, in points. Dividing by the pixel
/// size rounds the matrix, which moves an edge by less than this.
const EDGE_ROUNDING: f64 = 1e-6;

/// Whether the unit square placed by `place` is within the coordinate limit, with room for rounding.
fn in_drawing_area(place: Affine) -> bool {
    let limit = crate::MAX_COORD - EDGE_ROUNDING;
    let corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)].map(|(x, y)| place * Point::new(x, y));
    corners.iter().all(|p| p.x.abs() <= limit && p.y.abs() <= limit)
}

/// Takes `part` of the unit square to the whole of it.
fn unit_square_of(part: Rect) -> Affine {
    Affine::scale_non_uniform(1.0 / part.width(), 1.0 / part.height()) * Affine::translate(-part.origin().to_vec2())
}

/// Whether `n` is a path without paint, or a group or blend with nothing to draw in it.
fn draws_nothing(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => n.appearance.items.is_empty(),
        NodeKind::Group { children, .. } | NodeKind::Blend { children, .. } => children.iter().all(|n| draws_nothing(n)),
        _ => false,
    }
}

/// From a unit square of the picture as [`raster_image`] turns it (a photo's orientation tag) to
/// one of the picture as the file stores it. The drawing's box is taken as the stored picture's.
fn stored_turn(file: &[u8]) -> Affine {
    use craft_image_codecs::Format as F;
    let turned = matches!(craft_image_codecs::detect(file), Some(F::Png | F::Jpeg | F::Gif | F::WebP | F::Tiff));
    let tag = turned.then(|| vectorcraft_doc::cmyk::exif_orientation(file)).flatten().map_or(1, |o| o.to_exif());
    Affine::new(match tag {
        2 => [-1.0, 0.0, 0.0, 1.0, 1.0, 0.0],
        3 => [-1.0, 0.0, 0.0, -1.0, 1.0, 1.0],
        4 => [1.0, 0.0, 0.0, -1.0, 0.0, 1.0],
        5 => [0.0, 1.0, 1.0, 0.0, 0.0, 0.0],
        6 => [0.0, -1.0, 1.0, 0.0, 0.0, 1.0],
        7 => [0.0, -1.0, -1.0, 0.0, 1.0, 1.0],
        8 => [0.0, 1.0, -1.0, 0.0, 1.0, 0.0],
        _ => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    })
}

/// The width and height of the first frame of a GIF, from its image descriptor. `None` for another
/// format and for a GIF whose blocks do not lead to a frame.
fn gif_first_frame(file: &[u8]) -> Option<(u32, u32)> {
    if craft_image_codecs::detect(file) != Some(craft_image_codecs::Format::Gif) {
        return None;
    }
    // The file header, the screen and its color table.
    let flags = *file.get(10)?;
    let mut at = 13 + if flags & 0x80 == 0 { 0 } else { 3 << ((flags & 7) + 1) };
    // Extensions, each a chain of blocks that ends with an empty one.
    while *file.get(at)? == 0x21 {
        at += 2;
        loop {
            let size = usize::from(*file.get(at)?);
            at += 1 + size;
            if size == 0 {
                break;
            }
        }
    }
    let descriptor = file.get(at..at + 9).filter(|d| d[0] == 0x2c)?;
    let side = |at: usize| u32::from(u16::from_le_bytes([descriptor[at], descriptor[at + 1]]));
    Some((side(5), side(7)))
}

/// The gray level of a shown pixel, its Rec. 709 luma as in [`ImageBlob::coverage`]. A color profile
/// can tint the grays of a palette.
fn shown_level(rgb: [u8; 3]) -> u8 {
    let [r, g, b] = rgb.map(f32::from);
    (0.2126 * r + 0.7152 * g + 0.0722 * b).round() as u8
}

/// Whether the picture's header says it is black-and-white or gray, or gives it a palette of grays.
pub fn is_gray(file: &[u8]) -> bool {
    use craft_image_codecs::RasterColorType as T;
    if psdread::is_psd(file) {
        return psdread::is_gray(file);
    }
    if pxrread::is_pxr(file) {
        return pxrread::is_gray(file);
    }
    let Some(info) = craft_image_codecs::inspect_raster(file).ok().flatten() else {
        // The readers of these two formats look at them in this order.
        return if tgaread::is_targa(file) {
            tgaread::is_gray(file) || targa_color_map_is_gray(file)
        } else {
            pcxread::is_pcx(file) && pcxread::is_gray(Source::Borrowed(file)).unwrap_or(false)
        };
    };
    match info.palette {
        Some(palette) if !palette.is_empty() => palette.iter().all(|[r, g, b]| r == g && g == b),
        _ if info.color_type == T::Indexed => png_palette_is_gray(file).or_else(|| tiff_color_map_is_gray(file)).unwrap_or(false),
        _ => matches!(info.color_type, T::Bitmap | T::Gray | T::GrayAlpha),
    }
}

/// Whether a Targa file has a color map of grays only.
fn targa_color_map_is_gray(file: &[u8]) -> bool {
    let [id_len, 1, 1 | 9, o0, o1, l0, l1, bits @ (15 | 16 | 24 | 32), ..] = *file else { return false };
    let origin = u16::from_le_bytes([o0, o1]);
    let len = u16::from_le_bytes([l0, l1]);
    // The origin is the first index, not an offset into the file.
    if len == 0 || origin.checked_add(len - 1).is_none() {
        return false;
    }
    let start = 18 + usize::from(id_len);
    let size = usize::from(bits).div_ceil(8);
    let Some(map) = file.get(start..start + usize::from(len) * size) else { return false };
    map.chunks_exact(size).all(|entry| match *entry {
        [lo, hi] => {
            let bgr = u16::from_le_bytes([lo, hi]);
            let (b, g, r) = (bgr & 31, (bgr >> 5) & 31, (bgr >> 10) & 31);
            r == g && g == b
        }
        [b, g, r, ..] => r == g && g == b,
        _ => false,
    })
}

/// Whether every entry of a PNG's palette is a gray, partly see-through ones included. `None` when
/// the file is not a PNG or has no palette.
fn png_palette_is_gray(file: &[u8]) -> Option<bool> {
    if !file.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let (_, palette) = png_chunks(file).take_while(|(ty, _)| *ty != b"IDAT").find(|(ty, _)| *ty == b"PLTE")?;
    Some(palette.as_chunks::<3>().0.iter().all(|[r, g, b]| r == g && g == b))
}

/// Whether every entry of a TIFF's ColorMap is a gray, on the page that is shown. `None` when it
/// has no ColorMap that can be read.
fn tiff_color_map_is_gray(file: &[u8]) -> Option<bool> {
    use tiff::tags::Tag;
    let mut decoder = tiff::decoder::Decoder::new(vectorcraft_doc::cmyk::shown_image(file)?).ok()?;
    let mut directory = decoder.image_ifd();
    // Three values for each index of at most 16 bits; a longer map is not read.
    let values = directory.find_entry(Tag::ColorMap)?.count();
    if values == 0 || !values.is_multiple_of(3) || values > 3 << 16 {
        return None;
    }
    // All the reds, then the greens, then the blues.
    let map = directory.find_tag_unsigned_vec::<u16>(Tag::ColorMap).ok()??;
    let (reds, others) = map.split_at_checked(map.len() / 3)?;
    let (greens, blues) = others.split_at_checked(reds.len())?;
    Some(reds == greens && greens == blues)
}

/// The family and style of the font a FreeHand file names `name`, in the style `requested`.
pub fn freehand_font(name: &str, requested: &str) -> (String, String) {
    let fonts = vectorcraft_text::FontDb::global();
    fonts.by_postscript_name(name).unwrap_or_else(|| fonts.canonical(name, requested))
}

/// The style of `run`. While its font can't be looked up among the installed fonts, it keeps the
/// name the file gives it, noted in `unresolved` ([`Document::unresolved_fonts`]).
fn style_of(run: &fh::TextRun, unresolved: &mut BTreeSet<(String, String)>) -> CharStyle {
    let mut style = CharStyle::default();
    if !run.font.is_empty() {
        // FreeHand stores the family name for this face. Its upright style is Light.
        let requested_style = if run.font.eq_ignore_ascii_case("BookmanITC Lt BT") { "Light" } else { &style.font_style };
        (style.font_family, style.font_style) = if vectorcraft_text::FontDb::global().answers_without_installed() {
            let name = (run.font.clone(), requested_style.to_string());
            unresolved.insert(name.clone());
            name
        } else {
            freehand_font(&run.font, requested_style)
        };
    }
    if run.size.is_finite() && run.size > 0.0 {
        style.size = run.size;
    }
    style.fill = Paint::solid(color(run.color));
    style
}

fn color(c: Rgba) -> Color {
    let f = |v: f64| if v.is_finite() { v.clamp(0.0, 1.0) as f32 } else { 0.0 };
    Color::Rgb { r: f(c.r), g: f(c.g), b: f(c.b) }
}

fn gradient(kind: GradientKind, stops: &[fh::Stop], geom: GradientGeom, angle: f64) -> Paint {
    let stops = stops
        .iter()
        .filter(|s| s.offset.is_finite())
        .map(|s| {
            let mut stop = GradientStop::new(s.offset.clamp(0.0, 1.0) as f32, color(s.color));
            stop.opacity = s.color.a.clamp(0.0, 1.0) as f32;
            stop
        })
        .collect();
    let mut paint = GradientPaint::new(Gradient::new(kind, stops));
    paint.angle = angle;
    paint.geom = Some(geom);
    Paint::Gradient(Box::new(paint))
}

/// `head` as a custom arrowhead whose line stops at the art's 0, 0. `None` past the limits of
/// [`CustomArrowhead::fits`].
fn custom_head(name: String, head: &fh::Arrowhead) -> Option<Arrowhead> {
    let art = path_data(&FhPath { subpaths: vec![head.outline.clone()], even_odd: false, fill: Fill::None, stroke: None });
    // A custom head is measured back from its tip. Art that ends before the end of the line has its
    // tip there, since a stop cannot be past the tip.
    let tip = art.bounds()?.x1.max(0.0);
    let outline = art.transformed(Affine::new([-1.0, 0.0, 0.0, 1.0, tip, 0.0]));
    if !CustomArrowhead::fits(&outline) {
        return None;
    }
    let head = CustomArrowhead::new(name, outline).with_stop(tip);
    head.stop.is_some().then(|| Arrowhead::Custom(Arc::new(head)))
}

fn path_data(path: &FhPath) -> PathData {
    let mut bp = BezPath::new();
    for sub in &path.subpaths {
        if !sub.start[0].is_finite() || !sub.start[1].is_finite() {
            continue;
        }
        bp.move_to(Point::new(sub.start[0], sub.start[1]));
        for seg in &sub.cubics {
            let [c1, c2, end] = *seg;
            if ![c1[0], c1[1], c2[0], c2[1], end[0], end[1]].iter().all(|v| v.is_finite()) {
                continue;
            }
            let (c1, c2, end) = (Point::new(c1[0], c1[1]), Point::new(c2[0], c2[1]), Point::new(end[0], end[1]));
            if c1 == c2 && c2 == end {
                bp.line_to(end);
            } else {
                bp.curve_to(c1, c2, end);
            }
        }
        if sub.closed {
            bp.close_path();
        }
    }
    PathData::from_bezpath(&bp)
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::MAX_DEPTH;

    use super::super::tests_psdread;
    use super::*;

    /// 60 paths of three nodes. No limit for one chunk leaves room for all of them.
    fn many_paths() -> (Vec<u8>, fh::Limits) {
        let limits = fh::Limits { max_input: 2_000, max_records: 30, max_nodes: 60, max_items: 50, ..fh::Limits::default() };
        (fh::synth::many_paths(60, 3), limits)
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_drawing_of_several_chunks_opens_like_one_without_limits() {
        use vectorcraft_doc::source::{OpenFile, with_free};
        let (mut file, limits) = many_paths();
        // Bytes after the drawing are not read, and give the file a length of seven chunks.
        assert!(file.len() < 7_000);
        file.resize(7_000, 0);
        let whole = import(&file).unwrap();
        assert_eq!(whole.0.layers[0].children().map(Vec::len), Some(60));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large.fh11");
        std::fs::write(&path, &file).unwrap();
        let on_disk = OpenFile::open(&path).unwrap();
        for source in [Source::Borrowed(&file), Source::File(&on_disk)] {
            let of = |chunk| with_free(Some(8 << 30), None, || import_within(source, limits, chunk));
            assert_eq!(of(1_000).unwrap(), whole, "seven chunks");
            assert!(of(7_000).is_err(), "one chunk");
            assert!(import_within(source, limits, 1_000).is_err(), "free memory that isn't known makes one chunk");
        }
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_drawing_that_does_not_fit_in_memory_says_so() {
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};
        let (file, _) = many_paths();
        let limits = fh::Limits { unasked: 0, ..fh::Limits::default() };
        let of = |free| with_free(Some(free), None, || import_within(Source::Borrowed(&file), limits, fh::CHUNK_BYTES));
        assert_eq!(of(SPARE_MEMORY).unwrap_err().to_string(), SourceError::Memory.to_string());
        assert!(of(8 << 30).is_ok());
    }

    #[test]
    fn a_document_past_the_memory_ends_without_more_art() {
        let (file, _) = many_paths();
        let drawing = fh::read(&file, fh::Limits::default()).unwrap();
        let with = |unasked| {
            let limits = fh::Limits { unasked, more_memory: |_| false, ..fh::Limits::default() };
            let mut builder = Builder { room: fh::Room::new(&limits), ..Builder::new(Document::new(100.0, 80.0)) };
            builder.document(&drawing);
            assert!(builder.room.check().unwrap_err().is_memory());
            builder.doc
        };
        let names: usize = drawing.layers.iter().map(|layer| layer.name.len()).sum();
        let bare = NODE_BYTES * (drawing.pages.len() + drawing.layers.len()) as u64 + names as u64;
        assert_eq!(with(bare + 10 * (NODE_BYTES + SEGMENT_BYTES * 3)).layers[0].children().map(Vec::len), Some(10));
        assert_eq!(with(bare - 1).layers, Document::new(100.0, 80.0).layers, "no layer is made");
    }

    /// Dashes and gradient stops are copied into the document for each path.
    #[test]
    fn the_paint_of_a_path_counts_for_its_memory() {
        let black = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
        let plain = FhPath { subpaths: vec![], even_odd: false, fill: Fill::None, stroke: None };
        let stroke = Stroke { color: black, width: 1.0, dash: vec![2.0; 3], start_arrow: None, end_arrow: None };
        let stops = vec![fh::Stop { offset: 0.0, color: black }; 2];
        let painted = FhPath { fill: Fill::Radial { cx: 0.5, cy: 0.5, stops }, stroke: Some(stroke), ..plain.clone() };
        assert_eq!(node_bytes(&Item::Path(plain)), NODE_BYTES);
        assert_eq!(node_bytes(&Item::Path(painted)), NODE_BYTES + 5 * PAINT_BYTES);
    }

    /// A text node and a linked image pay for the data they copy into the document.
    #[test]
    fn text_and_linked_image_data_are_charged_before_building_nodes() {
        let run = fh::TextRun { text: "Ink".into(), font: "Times".into(), size: 12.0, color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, shape: None };
        let line = fh::Subpath { start: [0.0, 0.0], cubics: vec![[[10.0, 0.0]; 3]], closed: false };
        let text_bytes = RUN_BYTES + run.text.len() as u64 + run.font.len() as u64 + SEGMENT_BYTES;
        let text = Item::Text(fh::Text {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
            axes: [1.0, 0.0, 0.0, 1.0],
            runs: vec![run],
            path: Some(line),
            baseline: None,
        });
        let (name, path) = ("logo.tif", "/art/logo.tif");
        let image = Item::Image(linked(name, Some(path)));
        for (item, extra) in [(text, text_bytes), (image, (name.len() + path.len()) as u64)] {
            let limits = fh::Limits { unasked: NODE_BYTES + extra - 1, more_memory: |_| false, ..fh::Limits::default() };
            let mut builder = Builder { room: fh::Room::new(&limits), ..Builder::new(Document::new(100.0, 80.0)) };
            assert!(builder.item(&item).is_none());
            assert!(builder.room.check().unwrap_err().is_memory());
        }
    }

    #[test]
    fn a_canceled_read_takes_no_more_memory() {
        let token = cancel::CancelToken::new();
        let asked = |bytes| vectorcraft_doc::source::with_free(Some(8 << 30), None, || cancel::scope(&token, None, || may_take(bytes)));
        assert!(asked(0) && asked(1));
        token.cancel();
        assert!(!asked(0) && !asked(1));
    }

    #[test]
    fn imported_artboards_and_the_next_new_board_have_distinct_ids() {
        let page = fh::Page { x: 0.0, y: 0.0, width: 100.0, height: 80.0 };
        let drawing = fh::Document { pages: vec![page; 4], layers: vec![], warnings: vec![] };
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        builder.document(&drawing);
        let mut ids: std::collections::HashSet<_> = builder.doc.artboards.iter().map(|board| board.id).collect();
        assert_eq!(ids.len(), drawing.pages.len());
        assert!(ids.insert(builder.doc.next_artboard_id()));
    }

    #[test]
    fn imported_far_pages_recenter_drawing_area() {
        let pages = vec![fh::Page { x: 0.0, y: 0.0, width: 600.0, height: 800.0 }, fh::Page { x: 20_000.0, y: 0.0, width: 600.0, height: 800.0 }];
        let drawing = fh::Document { pages, layers: vec![], warnings: vec![] };
        let mut builder = Builder::new(Document::new(612.0, 792.0));
        builder.document(&drawing);
        assert!(builder.doc.is_large_canvas());
        assert_eq!(builder.doc.canvas_center, Some(builder.doc.artboards_center()));
        assert_eq!(builder.doc.artboards.len(), 2);
        assert!(builder.doc.artboards.iter().all(|b| builder.doc.artboard_fits_drawing_area(b.rect)));
    }

    /// The art is 10 by 10 points and drawn at twice its size.
    #[test]
    fn a_shape_in_text_keeps_its_place_and_its_room_within_the_limits_of_spacing() {
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        for (x, width, warning) in [(3.0, 18.0, None), (-3.0, 18.0, Some("were moved")), (3.0, 1000.0, Some("tracking limits"))] {
            let corners = [[x + 10.0, -10.0], [x + 10.0, 0.0], [x, 0.0]].map(|p| [p; 3]).to_vec();
            let square = FhPath {
                subpaths: vec![fh::Subpath { start: [x, -10.0], cubics: corners, closed: true }],
                even_odd: false,
                fill: Fill::Solid(red),
                stroke: None,
            };
            let shape = Arc::new(fh::TextShape { items: vec![Item::Path(square)], width, height: 20.0 });
            let run = |text: &str, shape| fh::TextRun { text: text.into(), font: String::new(), size: 40.0, color: red, shape };
            let runs = vec![run("\u{FFFC}", Some(shape)), run("i", None)];
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            let text = fh::Text { x: 0.0, y: 0.0, width: 0.0, height: 0.0, axes: [1.0, 0.0, 0.0, 1.0], runs, path: None, baseline: None };
            let node = builder.text(&text).unwrap();
            let NodeKind::Text(text) = &node.kind else { panic!("{node:?}") };
            let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text);
            let [art] = laid.inlines.as_slice() else { panic!("{}", laid.inlines.len()) };
            let corner = (art.bounds.x0, art.bounds.y1);
            assert!((corner.0 - 2.0 * f64::max(x, 0.0)).abs() < 1e-6 && corner.1.abs() < 1e-6, "{corner:?}");
            assert_eq!(builder.warnings.len(), usize::from(warning.is_some()), "{:?}", builder.warnings);
            assert!(warning.is_none_or(|part| builder.warnings[0].contains(part)), "{:?}", builder.warnings);
            if width == 18.0 {
                let next = laid.glyphs.iter().find(|g| g.run == 1).expect("the letter");
                assert!((next.xf.translation().x - 36.0).abs() < 1e-6, "{:?}", next.xf);
            }
        }
    }

    /// Two copies of each of 20 shapes that have the same width and height.
    #[test]
    fn shapes_of_one_size_in_text_share_a_symbol_only_when_they_are_the_same() {
        let fill = Fill::Solid(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        let mut made = vec![vec![]; 2];
        for names in &mut made {
            for corner in 1..=20 {
                let cubics = [[f64::from(corner), -10.0], [30.0, 0.0]].map(|p| [p; 3]).to_vec();
                let subpaths = vec![fh::Subpath { start: [0.0, 0.0], cubics, closed: true }];
                let path = FhPath { subpaths, even_odd: false, fill: fill.clone(), stroke: None };
                let shape = Arc::new(fh::TextShape { items: vec![Item::Path(path)], width: 30.0, height: 20.0 });
                names.push(builder.shape_symbol(&shape, &CharStyle::default()).unwrap().0.symbol);
            }
        }
        assert_eq!(made[0], made[1]);
        assert_eq!(builder.doc.symbols.len(), 20);
    }

    fn inline_square(bottom: f64) -> FhPath {
        let top = bottom - 10.0;
        let cubics = [[10.0, top], [10.0, bottom], [0.0, bottom]].map(|p| [p; 3]).to_vec();
        FhPath {
            subpaths: vec![fh::Subpath { start: [0.0, top], cubics, closed: true }],
            even_odd: false,
            fill: Fill::Solid(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }),
            stroke: None,
        }
    }

    #[test]
    fn a_shape_too_wide_or_too_far_from_its_place_is_left_out() {
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        for (x, width, fits) in [(0.0, 21_000.0, false), (-21_000.0, 10.0, false), (21_000.0, 10.0, false), (0.0, 10.0, true)] {
            let cubics = [[x + width, -10.0], [x + width, 0.0], [x, 0.0]].map(|p| [p; 3]).to_vec();
            let path = FhPath { subpaths: vec![fh::Subpath { start: [x, -10.0], cubics, closed: true }], ..inline_square(0.0) };
            let shape = fh::TextShape { items: vec![Item::Path(path)], width, height: 20.0 };
            assert_eq!(builder.draw_shape(&shape).is_some(), fits, "{x}, {width}");
        }
    }

    #[test]
    fn a_shape_past_the_baseline_shift_limit_leaves_no_symbol() {
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        let shape = Arc::new(fh::TextShape { items: vec![Item::Path(inline_square(-99_995.0))], width: 10.0, height: 20.0 });
        let mut run =
            fh::TextRun { text: "\u{FFFC}".into(), font: String::new(), size: 21.0, color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, shape: None };
        assert!(builder.shape_run(&run, &shape).is_none());
        assert!(builder.doc.symbols.is_empty());
        assert_eq!(builder.warnings, ["shapes in a line of text that could not be drawn were left out"]);

        run.size = 20.0;
        let art = builder.shape_run(&run, &shape).unwrap().inline.unwrap();
        assert_eq!(art.safe_shift(), art.baseline_shift);
        assert_eq!(builder.doc.symbols.len(), 1);
        assert_eq!(art.symbol, builder.doc.symbols[0].name);
    }

    #[test]
    fn a_shape_in_boxed_text_stands_on_the_second_baseline() {
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        let shape = Arc::new(fh::TextShape { items: vec![Item::Path(inline_square(0.0))], width: 12.0, height: 20.0 });
        let black = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
        let run = |text: &str, shape| fh::TextRun { text: text.into(), font: String::new(), size: 20.0, color: black, shape };
        let (width, height) = (100.0, 80.0);
        let runs = vec![run("a\n", None), run("\u{FFFC}", Some(shape)), run("b", None)];
        let text = fh::Text { x: 0.0, y: 0.0, width, height, axes: [1.0, 0.0, 0.0, 1.0], runs, path: None, baseline: None };
        let node = builder.text(&text).unwrap();
        let NodeKind::Text(text) = &node.kind else { panic!("{node:?}") };
        let TextKind::Area { frame } = &text.kind else { panic!("{text:?}") };
        assert_eq!(frame.bounds(), Some(Rect::new(0.0, 0.0, width, height)));

        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text);
        let [art] = laid.inlines.as_slice() else { panic!("{}", laid.inlines.len()) };
        let first = laid.glyphs.iter().find(|g| g.run == 0 && g.byte == 0).unwrap();
        let second = laid.glyphs.iter().find(|g| g.run == 2).unwrap();
        assert_eq!((first.line, second.line), (0, 1));
        assert!((art.bounds.y1 - second.origin.y).abs() < 1e-6);
        assert!(art.bounds.y1 > first.origin.y);
    }

    fn encoded(image: image::DynamicImage, format: image::ImageFormat) -> Vec<u8> {
        let mut file = Vec::new();
        image.write_to(&mut std::io::Cursor::new(&mut file), format).unwrap();
        file
    }

    /// A 4 by 2 pixel PNG in one color.
    fn png(color: [u8; 3]) -> Vec<u8> {
        encoded(image::RgbImage::from_pixel(4, 2, image::Rgb(color)).into(), image::ImageFormat::Png)
    }

    fn placed(file: &[u8]) -> fh::Image {
        let file = fh::ImageFile::Stored(Arc::new(file.to_vec()));
        fh::Image { origin: [10.0, 20.0], right: [30.0, 0.0], down: [0.0, 20.0], size: [30.0, 20.0], color: None, transparent: false, file }
    }

    fn linked(name: &str, path: Option<&str>) -> fh::Image {
        let file = fh::LinkedFile { name: name.into(), path: path.map(Into::into) };
        fh::Image { file: fh::ImageFile::Linked(file), ..placed(b"") }
    }

    #[test]
    fn a_linked_image_keeps_the_path_of_a_file_on_this_computer_only() {
        for (path, kept) in [
            (Some("/Users/ann/art/logo.tif"), "/Users/ann/art/logo.tif"),
            (Some(r"C:\art\logo.tif"), r"C:\art\logo.tif"),
            (Some("Disk:art:logo.tif"), "logo.tif"),
            (Some(r"\\server\art\logo.tif"), "logo.tif"),
            (Some("//server/art/logo.tif"), "logo.tif"),
            (Some(r"\\.\pipe\logo.tif"), "logo.tif"),
            (Some("https://example.com/logo.tif"), "logo.tif"),
            (None, "logo.tif"),
        ] {
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            let node = builder.image(&linked("logo.tif", path)).unwrap();
            let NodeKind::Image(image) = &node.kind else { panic!("{:?}", node.kind) };
            let link = image.link.as_ref().unwrap();
            assert_eq!((link.path.as_str(), link.relative.as_deref()), (kept, Some("logo.tif")), "{path:?}");
            assert!(builder.warnings.is_empty(), "{:?}", builder.warnings);
        }
    }

    #[test]
    fn a_linked_image_in_a_folder_beside_the_drawing_keeps_that_folder() {
        for path in ["images/logo.tif", r"images\logo.tif"] {
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            let node = builder.image(&linked("logo.tif", Some(path))).unwrap();
            let NodeKind::Image(image) = &node.kind else { panic!("{:?}", node.kind) };
            let link = image.link.as_ref().unwrap();
            assert_eq!((link.path.as_str(), link.relative.as_deref()), (path, Some("images/logo.tif")));
        }
    }

    #[test]
    fn a_linked_image_is_charged_for_both_of_its_stored_paths() {
        let paths = [None, Some("/art/logo.tif"), Some(r"C:\art\logo.tif"), Some("images/logo.tif"), Some(r"images\logo.tif")];
        let not_kept = [Some("Disk:art:logo.tif"), Some("https:art/logo.tif")];
        for path in paths.into_iter().chain(not_kept) {
            let image = linked("logo.tif", path);
            let node = Builder::new(Document::new(100.0, 80.0)).image(&image).unwrap();
            let NodeKind::Image(object) = &node.kind else { panic!("{:?}", node.kind) };
            let link = object.link.as_ref().unwrap();
            let stored = link.path.len() + link.relative.as_ref().unwrap().len();
            assert_eq!(node_bytes(&Item::Image(image)), NODE_BYTES + stored as u64, "{path:?}");
        }
    }

    #[test]
    fn linked_images_with_different_dropped_paths_keep_distinct_keys() {
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        let nodes =
            ["Disk:one:logo.tif", "Disk:two:logo.tif", "Disk:one:logo.tif"].map(|path| builder.image(&linked("logo.tif", Some(path))).unwrap());
        let [first, second, repeated] = nodes.each_ref().map(|node| {
            let NodeKind::Image(image) = &node.kind else { panic!("{:?}", node.kind) };
            image
        });
        assert_eq!(first.link.as_ref().unwrap().path, second.link.as_ref().unwrap().path);
        assert_ne!(first.key, second.key);
        assert_eq!(first.key, repeated.key);
    }

    /// The placeholder of a missing file is art, so the shape around it still clips it.
    #[test]
    fn a_shape_clips_the_linked_image_inside_it_and_keeps_its_own_fill() {
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        let picture = Item::Group(vec![Item::Image(linked("logo.tif", None))]);
        let node = builder.item(&Item::ClipGroup { clip: square(red), children: vec![picture] }).unwrap();
        let NodeKind::Group { children, clip: true } = &node.kind else { panic!("{:?}", node.kind) };
        let [shape, _] = children.as_slice() else { panic!("{children:?}") };
        assert!(matches!(shape.kind, NodeKind::Path { clipping: true, .. }), "{:?}", shape.kind);
        let [AppearanceItem::Fill(fill)] = shape.appearance.items.as_slice() else { panic!("{:?}", shape.appearance) };
        assert_eq!(fill.paint, Paint::solid(color(red)));
        // The fill shows between the lines of the placeholder.
        let [blob] = builder.doc.images.values().collect::<Vec<_>>()[..] else { panic!("one stored image") };
        let shown = image::load_from_memory(&blob.bytes).unwrap().into_rgba8();
        assert_eq!(shown.get_pixel(MISSING_SIDE / 2, MISSING_SIDE / 4)[3], 0);
    }

    #[test]
    fn a_linked_image_keeps_the_color_and_see_through_white_for_its_file() {
        for (given, transparent, kept) in [
            (None, false, None),
            (Some(BLACK), false, Some(BLACK)),
            (Some(RED), false, Some(RED)),
            (None, true, Some(BLACK)),
            (Some(RED), true, Some(RED)),
        ] {
            let case = format!("{given:?}, transparent {transparent}");
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            let node = builder.image(&fh::Image { color: given, transparent, ..linked("logo.tif", None) }).unwrap();
            assert_eq!(node.extras().colorize.as_deref(), kept.map(|c| Paint::solid(color(c))).as_ref(), "{case}");
            assert_eq!(node.extras().colorize_opaque, !transparent, "{case}");
            assert!(builder.warnings.is_empty(), "{case}: {:?}", builder.warnings);
            let NodeKind::Image(picture) = &node.kind else { panic!("{:?}", node.kind) };
            assert!(!builder.doc.images[&picture.key].takes_colorize(), "{case}: the placeholder keeps its own look");
        }
    }

    /// A PNG is stored as it is, in the buffer the reader joined it in. A BMP becomes a PNG, in a
    /// buffer of its own.
    #[test]
    fn a_placed_png_keeps_the_buffer_it_was_read_into() {
        let bmp = encoded(image::RgbImage::from_pixel(4, 2, image::Rgb([1, 2, 3])).into(), image::ImageFormat::Bmp);
        for (name, file, shared) in [("png", png([1, 2, 3]), true), ("bmp", bmp, false)] {
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            let picture = placed(&file);
            assert!(builder.image(&picture).is_some(), "{name}: {:?}", builder.warnings);
            let [blob] = builder.doc.images.values().collect::<Vec<_>>()[..] else { panic!("{name}: one stored image") };
            let fh::ImageFile::Stored(read) = &picture.file else { panic!("{name}: a stored file") };
            assert_eq!(Arc::ptr_eq(&blob.bytes, read), shared, "{name}");
            assert_eq!(blob.mime, "image/png", "{name}");
        }
    }

    /// A Pixar picture is charged by the size its header gives before it is decoded.
    #[test]
    fn a_pixar_picture_needs_the_memory_for_its_pixels() {
        // One tile of 64 × 32 RGB pixels, which the file leaves out: they are black.
        let mut file = vec![0x80, 0xe8, 0, 0];
        file.resize(416, 0);
        file.extend([32u16, 64, 32, 64, 14, 0, 0, 1].map(u16::to_le_bytes).concat());
        file.resize(512 + 8, 0);
        assert_eq!(pxrread::size(&file), Some((64, 32)));
        assert_eq!((pxrread::size(&file[..419]), pxrread::size(b"8BPS")), (None, None));
        let pixels = 64 * 32 * 4;
        let read = |unasked| {
            let limits = fh::Limits { unasked, more_memory: |_| false, ..fh::Limits::default() };
            let mut builder = Builder { room: fh::Room::new(&limits), ..Builder::new(Document::new(100.0, 80.0)) };
            let placed = builder.image(&placed(&file)).is_some();
            (placed, builder.room.check().is_err_and(|e| e.is_memory()))
        };
        // The stored PNG of one color needs far less than its pixels do.
        assert_eq!((read(2 * pixels), read(pixels - 1)), ((true, false), (false, true)));
    }

    #[test]
    fn arrowheads_on_lines_too_thin_for_them_give_a_warning() {
        let head = fh::Subpath { start: [-1.0, -2.0], cubics: vec![[[4.0, 0.0]; 3], [[-1.0, 2.0]; 3]], closed: true };
        let head = Arc::new(fh::Arrowhead { outline: head });
        // Nothing is drawn on a line without a width.
        for (width, warns) in [(0.0, false), (0.1, true), (0.25, false)] {
            let stroke =
                Stroke { color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, width, dash: Vec::new(), start_arrow: None, end_arrow: Some(head.clone()) };
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            let layer = builder.stroke(&stroke).unwrap();
            assert!(layer.start_arrow.is_none() && layer.end_arrow.is_some(), "{width}");
            assert_eq!(builder.warnings.iter().any(|w| w.contains("thinner than 0.25 pt")), warns, "{width}: {:?}", builder.warnings);
        }
        let limits = fh::Limits { unasked: SEGMENT_BYTES, more_memory: |_| false, ..fh::Limits::default() };
        let mut builder = Builder { room: fh::Room::new(&limits), ..Builder::new(Document::new(100.0, 80.0)) };
        assert!(builder.arrowhead(&head).is_none());
        assert!(builder.room.check().unwrap_err().is_memory());
    }

    /// The FreeHand reader leaves such a head off already. One that gets here is not put in the document.
    #[test]
    fn an_arrowhead_past_the_document_limits_leaves_its_line_plain() {
        let head = fh::Subpath { start: [-1.0, -2.0], cubics: vec![[[80.0, 0.0]; 3], [[-1.0, 2.0]; 3]], closed: true };
        let end_arrow = Some(Arc::new(fh::Arrowhead { outline: head }));
        let stroke = Stroke { color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, width: 1.0, dash: Vec::new(), start_arrow: None, end_arrow };
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        assert_eq!(builder.stroke(&stroke).unwrap().end_arrow, None);
        assert!(builder.warnings.iter().any(|w| w.contains("too large or has too many points")), "{:?}", builder.warnings);
    }

    fn square(fill: Rgba) -> FhPath {
        let line = |x: f64, y: f64| [[x, y]; 3];
        let sides = vec![line(50.0, 0.0), line(50.0, 50.0), line(0.0, 50.0)];
        FhPath {
            subpaths: vec![fh::Subpath { start: [0.0, 0.0], cubics: sides, closed: true }],
            even_odd: false,
            fill: Fill::Solid(fill),
            stroke: None,
        }
    }

    #[test]
    fn a_shape_keeps_its_fill_when_the_image_inside_it_is_left_out() {
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        let filled = |file: &[u8]| Item::ClipGroup { clip: square(red), children: vec![Item::Image(placed(file))] };
        let mut builder = Builder::new(Document::new(100.0, 80.0));

        let node = builder.item(&filled(b"not an image file")).unwrap();
        assert!(matches!(node.kind, NodeKind::Path { clipping: false, .. }), "{:?}", node.kind);
        let [AppearanceItem::Fill(fill)] = node.appearance.items.as_slice() else { panic!("{:?}", node.appearance) };
        assert_eq!(fill.paint, Paint::solid(color(red)));
        assert_eq!(builder.warnings, ["a placed image that is damaged or in a format that could not be read was left out"]);

        let node = builder.item(&filled(&png([0, 0, 255]))).unwrap();
        let NodeKind::Group { children, clip: true } = &node.kind else { panic!("{:?}", node.kind) };
        let [shape, image] = children.as_slice() else { panic!("{children:?}") };
        assert!(matches!(image.kind, NodeKind::Image(_)), "{:?}", image.kind);
        assert!(matches!(shape.kind, NodeKind::Path { clipping: true, .. }), "{:?}", shape.kind);
        let [AppearanceItem::Fill(fill)] = shape.appearance.items.as_slice() else { panic!("{:?}", shape.appearance) };
        assert_eq!(fill.paint, Paint::solid(color(red)), "the shape keeps its fill under the image");
        assert_eq!(builder.warnings.len(), 1);
    }

    /// A red square with a hole, filled by the even-odd rule and with a blue stroke 2 pt wide.
    fn framed() -> FhPath {
        let mut path = square(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
        let line = |x: f64, y: f64| [[x, y]; 3];
        path.subpaths.push(fh::Subpath { start: [10.0, 10.0], cubics: vec![line(40.0, 10.0), line(40.0, 40.0), line(10.0, 40.0)], closed: true });
        path.even_odd = true;
        let blue = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };
        path.stroke = Some(Stroke { color: blue, width: 2.0, dash: Vec::new(), start_arrow: None, end_arrow: None });
        path
    }

    /// `node` is the path of [`framed`] with its paint: a clipping path when `clips` is set, else a
    /// compound path.
    fn assert_framed(node: &Node, clips: bool) {
        match &node.kind {
            NodeKind::Path { path, rule: FillRule::EvenOdd, clipping: true, .. } if clips => assert_eq!(path.subpaths.len(), 2),
            NodeKind::Compound { children, rule: FillRule::EvenOdd } if !clips => assert_eq!(children.len(), 2),
            other => panic!("clips {clips}: {other:?}"),
        }
        let [AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)] = node.appearance.items.as_slice() else { panic!("{:?}", node.appearance) };
        assert_eq!(fill.paint, Paint::solid(color(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 })));
        assert_eq!((&stroke.paint, stroke.width), (&Paint::solid(color(Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 })), 2.0));
    }

    #[test]
    fn a_shape_with_art_inside_keeps_its_own_fill_and_stroke() {
        let green = Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 };
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        let node = builder.item(&Item::ClipGroup { clip: framed(), children: vec![Item::Path(square(green))] }).unwrap();
        let NodeKind::Group { children, clip: true } = &node.kind else { panic!("{:?}", node.kind) };
        let [shape, art] = children.as_slice() else { panic!("{children:?}") };
        assert_framed(shape, true);
        let [AppearanceItem::Fill(fill)] = art.appearance.items.as_slice() else { panic!("{:?}", art.appearance) };
        assert_eq!(fill.paint, Paint::solid(color(green)));

        // A shape without paint of its own only clips.
        let unpainted = FhPath { fill: Fill::None, ..square(green) };
        let node = builder.item(&Item::ClipGroup { clip: unpainted, children: vec![Item::Path(square(green))] }).unwrap();
        let NodeKind::Group { children, clip: true } = &node.kind else { panic!("{:?}", node.kind) };
        assert!(children[0].appearance.items.is_empty(), "{:?}", children[0].appearance);
        assert!(builder.warnings.is_empty(), "{:?}", builder.warnings);
    }

    fn tiled(items: Vec<Item>) -> FhPath {
        let tile = Arc::new(fh::Tile { items, bounds: [0.0, 0.0, 50.0, 50.0] });
        FhPath { fill: Fill::Tile { tile, xf: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] }, ..square(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }) }
    }

    /// The pattern `node` is filled with.
    fn pattern_of(node: &Node) -> Option<&str> {
        match node.appearance.items.as_slice() {
            [AppearanceItem::Fill(FillLayer { paint: Paint::Pattern { pattern, .. }, .. })] => Some(pattern),
            _ => None,
        }
    }

    #[test]
    fn shapes_with_one_tile_share_its_pattern() {
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        let shape = Item::Path(tiled(vec![Item::Path(square(red))]));
        let other = Item::Path(tiled(vec![Item::Path(square(red))]));
        let nodes = [&shape, &shape.clone(), &other].map(|item| builder.item(item).unwrap());
        assert_eq!(nodes.each_ref().map(|n| pattern_of(n)), [Some("Pattern 1"), Some("Pattern 1"), Some("Pattern 2")]);
        assert_eq!(builder.doc.patterns.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Pattern 1", "Pattern 2"]);
        assert!(builder.warnings.is_empty(), "{:?}", builder.warnings);
    }

    #[test]
    fn a_shape_with_nothing_inside_it_opens_as_a_plain_shape_with_its_paint() {
        let lost = || Item::Image(placed(b"not an image file"));
        let empty = || Item::Group(Vec::new());
        for children in [
            vec![],
            vec![empty()],
            vec![lost()],
            vec![lost(), empty()],
            vec![Item::Group(vec![lost()])],
            vec![Item::Group(vec![Item::Group(vec![lost()]), empty()])],
        ] {
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            let node = builder.item(&Item::ClipGroup { clip: framed(), children }).unwrap();
            assert_framed(&node, false);
        }
    }

    #[test]
    fn a_tile_past_the_pattern_limit_leaves_its_shape_unfilled_with_a_warning() {
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        builder.doc.patterns = vec![PatternDef::new("Taken", Vec::new()); MAX_PATTERNS - 1];
        let mut open = || builder.item(&Item::Path(tiled(vec![Item::Path(square(red))]))).unwrap();
        assert_eq!(pattern_of(&open()), Some("Pattern 10000"));
        assert!(open().appearance.items.is_empty(), "there is no room for another pattern");
        assert_eq!(builder.warnings, ["tile fills past the safety limit were left unfilled"]);
    }

    #[test]
    fn a_tile_past_the_pattern_limit_does_not_store_its_images() {
        let shape = Item::Path(tiled(vec![Item::Image(placed(&png([0, 0, 255])))]));
        for (taken, stored) in [(MAX_PATTERNS - 1, 1), (MAX_PATTERNS, 0)] {
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            builder.doc.patterns = vec![PatternDef::new("Taken", Vec::new()); taken];
            assert_eq!(pattern_of(&builder.item(&shape).unwrap()).is_some(), stored == 1, "{taken}");
            assert_eq!(builder.doc.images.len(), stored, "{taken}");
            assert_eq!(builder.image_bytes == IMAGE_BYTES, stored == 0, "{taken}: only a drawn picture takes from the allowance");
        }
    }

    #[test]
    fn objects_beside_a_lost_image_stay_inside_the_shape() {
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        let unpainted = FhPath { fill: Fill::None, ..square(red) };
        let stroke = Stroke { color: red, width: 0.0, dash: Vec::new(), start_arrow: None, end_arrow: None };
        let stroked = FhPath { stroke: Some(stroke), ..unpainted.clone() };
        let blend = Item::Blend { ends: Box::new([Item::Path(unpainted.clone()), Item::Path(unpainted.clone())]), steps: 2 };
        for object in [Item::Path(unpainted.clone()), Item::Path(stroked), blend, Item::Group(vec![Item::Path(unpainted)])] {
            let item = Item::ClipGroup { clip: square(red), children: vec![Item::Image(placed(b"not an image file")), object.clone()] };
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            let node = builder.item(&item).unwrap();
            let NodeKind::Group { children, clip: true } = &node.kind else { panic!("{:?}", node.kind) };
            let [shape, art] = children.as_slice() else { panic!("{children:?}") };
            assert!(matches!(shape.kind, NodeKind::Path { clipping: true, .. }), "{:?}", shape.kind);
            let [AppearanceItem::Fill(fill)] = shape.appearance.items.as_slice() else { panic!("{:?}", shape.appearance) };
            assert_eq!(fill.paint, Paint::solid(color(red)));
            match (object, &art.kind) {
                (Item::Path(path), NodeKind::Path { clipping: false, .. }) => {
                    let strokes = art.appearance.items.iter().filter(|i| matches!(i, AppearanceItem::Stroke(_))).count();
                    assert_eq!(strokes, usize::from(path.stroke.is_some()));
                }
                (Item::Blend { .. }, NodeKind::Blend { children, .. }) => assert_eq!(children.len(), 2, "{children:?}"),
                (Item::Group(_), NodeKind::Group { children, clip: false }) => assert_eq!(children.len(), 1, "{children:?}"),
                (object, kind) => panic!("unexpected node for {object:?}: {kind:?}"),
            }
        }
    }

    #[test]
    fn the_last_pattern_goes_to_the_tile_on_the_shape_and_not_to_one_inside_it() {
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        let inner = Item::Path(tiled(vec![Item::Path(square(red))]));
        let outer = Item::Path(tiled(vec![Item::Path(square(red)), inner]));
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        builder.doc.patterns = vec![PatternDef::new("Taken", Vec::new()); MAX_PATTERNS - 1];
        assert_eq!(pattern_of(&builder.item(&outer).unwrap()), Some("Pattern 10000"));
        let [solid, inner] = builder.doc.patterns[MAX_PATTERNS - 1].art.as_slice() else { panic!("two squares") };
        assert_eq!((solid.appearance.items.len(), inner.appearance.items.len()), (1, 0), "the inner tile had no room");
        assert_eq!(builder.warnings, ["tile fills past the safety limit were left unfilled"]);
    }

    #[test]
    fn a_shape_keeps_its_fill_each_time_a_tile_in_it_loses_its_image() {
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        let inside = Item::Path(tiled(vec![Item::Image(placed(b"not an image file"))]));
        let filled = Item::ClipGroup { clip: square(red), children: vec![inside] };
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        for turn in ["first", "second"] {
            let node = builder.item(&filled).unwrap();
            let NodeKind::Group { children, clip: true } = &node.kind else { panic!("{turn}: {:?}", node.kind) };
            let painted: Vec<_> = children.iter().map(|n| n.appearance.items.len()).collect();
            assert_eq!(painted, [1, 0], "{turn}: the shape keeps its fill, and the one inside it is unfilled");
        }
        assert!(builder.doc.patterns.is_empty(), "{:?}", builder.doc.patterns);
        assert!(builder.warnings.iter().any(|w| w == "a tile fill whose art could not be read was left unfilled"), "{:?}", builder.warnings);
    }

    #[test]
    fn tiles_nested_deeper_than_they_are_drawn_give_a_warning() {
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        let nested = |levels: u32| (0..levels).fold(Item::Path(square(red)), |art, _| Item::Path(tiled(vec![art])));
        let limit = MAX_TILE_DEPTH;
        for (levels, warnings) in [(limit, 0), (limit + 1, 1)] {
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            assert!(builder.item(&nested(levels)).is_some());
            assert_eq!(builder.warnings.len(), warnings, "{levels}: {:?}", builder.warnings);
            assert_eq!(builder.doc.patterns.len(), levels as usize, "{levels}");
        }
    }

    #[test]
    fn a_clip_path_keeps_its_fill_when_its_only_child_loses_its_text_shape() {
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        let shape = Arc::new(fh::TextShape { items: vec![Item::Path(inline_square(0.0))], width: 10.0, height: 0.05 });
        let run = fh::TextRun { text: "\u{FFFC}".into(), font: String::new(), size: 20.0, color: red, shape: Some(shape) };
        let text = fh::Text { x: 0.0, y: 0.0, width: 0.0, height: 0.0, axes: [1.0, 0.0, 0.0, 1.0], runs: vec![run], path: None, baseline: None };
        let item = Item::ClipGroup { clip: square(red), children: vec![Item::Text(text)] };
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        let node = builder.item(&item).unwrap();
        assert!(matches!(node.kind, NodeKind::Path { clipping: false, .. }), "{:?}", node.kind);
        let [AppearanceItem::Fill(fill)] = node.appearance.items.as_slice() else { panic!("{:?}", node.appearance) };
        assert_eq!(fill.paint, Paint::solid(color(red)));
    }

    #[test]
    fn a_blend_too_deep_to_keep_leaves_its_objects_in_its_place() {
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        let square = || square(red);
        /// How many blends and how many painted compound paths `n` holds.
        fn held(n: &Node) -> [usize; 2] {
            let own = [matches!(n.kind, NodeKind::Blend { .. }), matches!(n.kind, NodeKind::Compound { .. }) && !n.appearance.items.is_empty()];
            n.children().into_iter().flatten().map(|n| held(n)).fold(own.map(usize::from), |a, b| [a[0] + b[0], a[1] + b[1]])
        }
        // Under `above` groups, a blend of two compound paths that are in `inside` groups each. With
        // the layer, the blend, the compound paths and the paths in them, that makes four levels more
        // than there are groups.
        let open = |above: usize, inside: usize| {
            let grouped = |item: Item, times: usize| (0..times).fold(item, |item, _| Item::Group(vec![item]));
            let end = || {
                let mut path = square();
                path.subpaths.extend(square().subpaths);
                grouped(Item::Compound(path), inside)
            };
            let items = vec![grouped(Item::Blend { ends: Box::new([end(), end()]), steps: 3 }, above)];
            let layer = fh::Layer { name: "art".into(), visible: true, locked: false, items };
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            builder.document(&fh::Document { pages: vec![], layers: vec![layer], warnings: vec![] });
            let warned = builder.warnings.iter().any(|w| w == "blends nested too deep were drawn without their steps");
            let merged = builder.doc.limit_depth();
            (held(&builder.doc.layers[0]), warned, merged)
        };
        for inside in [0, 1, 2] {
            let fits = MAX_DEPTH - 4 - inside;
            assert_eq!(open(fits, inside), ([1, 2], false, false), "{inside}");
            // One level more has room for the compound paths, but not for the blend around them.
            assert_eq!(open(fits + 1, inside), ([0, 2], true, false), "{inside}");
        }
    }

    /// Text that is only `shape`.
    fn text_of(shape: fh::TextShape) -> Item {
        let run = fh::TextRun {
            text: "\u{FFFC}".into(),
            font: String::new(),
            size: 20.0,
            color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
            shape: Some(Arc::new(shape)),
        };
        let axes = [1.0, 0.0, 0.0, 1.0];
        Item::Text(fh::Text { x: 0.0, y: 0.0, width: 0.0, height: 0.0, axes, runs: vec![run], path: None, baseline: None })
    }

    #[test]
    fn the_tiles_of_a_shape_in_the_text_of_a_tile_count_as_nested_each_time_it_is_drawn() {
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        let filled = (0..MAX_TILE_DEPTH).fold(Item::Path(inline_square(0.0)), |art, _| Item::Path(tiled(vec![art])));
        let text = text_of(fh::TextShape { items: vec![filled], width: 60.0, height: 60.0 });
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        assert!(builder.item(&text).is_some());
        assert!(builder.warnings.is_empty(), "{:?}", builder.warnings);
        let around = Item::Path(tiled(vec![Item::Path(square(red)), text]));
        assert!(builder.item(&around).is_some());
        assert_eq!(builder.warnings, ["tile fills nested more than 4 deep show the innermost ones in one color"]);
        assert_eq!(builder.doc.symbols.len(), 1);
    }

    /// Each tile fills two shapes in the next one, so the art has 2 to the power of 40 squares.
    #[test]
    fn shapes_in_text_with_the_same_shared_tiles_are_compared_without_drawing_each_copy() {
        let filled = (0..40).fold(Item::Path(inline_square(0.0)), |art, _| {
            let shape = Item::Path(tiled(vec![art]));
            Item::Group(vec![shape.clone(), shape])
        });
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        for _ in 0..2 {
            assert!(builder.item(&text_of(fh::TextShape { items: vec![filled.clone()], width: 60.0, height: 60.0 })).is_some());
        }
        assert_eq!((builder.doc.symbols.len(), builder.doc.patterns.len()), (1, 40));
    }

    #[test]
    fn text_with_a_stored_baseline_opens_at_a_point_on_it() {
        let run = fh::TextRun { text: "Ink".into(), font: String::new(), size: 20.0, color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, shape: None };
        let boxed = |baseline| fh::Text {
            x: 10.0,
            y: 20.0,
            width: 60.0,
            height: 20.0,
            axes: [2.0, 0.0, 0.0, 3.0],
            runs: vec![run.clone()],
            path: None,
            baseline,
        };
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        for (baseline, at) in [(None, (10.0, 20.0)), (Some([1.0, 15.0]), (12.0, 65.0))] {
            let node = builder.text(&boxed(baseline)).unwrap();
            let NodeKind::Text(text) = &node.kind else { panic!("{node:?}") };
            assert_eq!(matches!(text.kind, TextKind::Point), baseline.is_some(), "{:?}", text.kind);
            assert_eq!(text.xf.translation(), Vec2::from(at));
        }
    }

    #[test]
    fn a_blend_too_deep_in_a_tile_leaves_its_objects_in_its_place() {
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        fn blends(n: &Node) -> usize {
            usize::from(matches!(n.kind, NodeKind::Blend { .. })) + n.children().into_iter().flatten().map(|n| blends(n)).sum::<usize>()
        }
        // The tile holds `above` groups in each other, then the blend, then its two paths.
        for (above, kept) in [(MAX_DEPTH - 2, 1), (MAX_DEPTH - 1, 0)] {
            let blend = Item::Blend { ends: Box::new([Item::Path(square(red)), Item::Path(square(red))]), steps: 3 };
            let art = (0..above).fold(blend, |item, _| Item::Group(vec![item]));
            let layer = fh::Layer { name: "art".into(), visible: true, locked: false, items: vec![Item::Path(tiled(vec![art]))] };
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            builder.document(&fh::Document { pages: vec![], layers: vec![layer], warnings: vec![] });
            let [pattern] = builder.doc.patterns.as_slice() else { panic!("{:?}", builder.doc.patterns) };
            assert_eq!(pattern.art.iter().map(|n| blends(n)).sum::<usize>(), kept, "{above}");
            let warned = builder.warnings.iter().any(|w| w == "blends nested too deep were drawn without their steps");
            assert_eq!(warned, kept == 0, "{above}");
        }
    }

    #[test]
    fn a_damaged_picture_is_left_out_with_a_warning() {
        let whole = png([9, 9, 9]);
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        // The header and its size are still there.
        assert!(builder.image(&placed(&whole[..whole.len() / 2])).is_none());
        assert_eq!(builder.warnings, ["a placed image that is damaged or in a format that could not be read was left out"]);
        assert!(builder.doc.images.is_empty());
        // A file cut off before its size takes a small share of the allowance, and one with too
        // large a size, which is not decoded, takes none.
        let left = builder.image_bytes;
        assert!(builder.image(&placed(&[0xff, 0xd8, 0xff, 0xe0])).is_none());
        assert_eq!(builder.image_bytes, left - IMAGE_BYTES / 64);
        let mut huge = craft_image_codecs::encode_bmp_indexed(4, 2, &[0; 8], &[[0; 3]]).unwrap();
        let side = if cfg!(target_arch = "wasm32") { 13_000i32 } else { 26_000 };
        huge[18..22].copy_from_slice(&side.to_le_bytes());
        huge[22..26].copy_from_slice(&side.to_le_bytes());
        assert!(builder.image(&placed(&huge)).is_none());
        assert_eq!(builder.image_bytes, left - IMAGE_BYTES / 64);
        // A PSD cut off in its samples takes the small share too.
        let short = psd(1, &[]);
        assert!(builder.image(&placed(&short[..short.len() - 1])).is_none());
        assert_eq!(builder.image_bytes, left - 2 * (IMAGE_BYTES / 64));
        assert!(builder.image(&placed(&whole)).is_some());
    }

    /// A PNG of `width` by `height` pixels, cut off at the start of its pixels. `format` holds the
    /// last header bytes: the bit depth, the color type, two zeros and whether it is interlaced.
    fn cut_png(width: u32, height: u32, format: [u8; 5]) -> Vec<u8> {
        let size = [width.to_be_bytes(), height.to_be_bytes()].concat();
        let header = [b"IHDR".as_slice(), &size, &format].concat();
        let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
        for chunk in [header.as_slice(), b"IDAT\x78\x9c", b"IEND"] {
            let mut crc = flate2::Crc::new();
            crc.update(chunk);
            file.extend(u32::try_from(chunk.len() - 4).unwrap().to_be_bytes());
            file.extend(chunk);
            file.extend(crc.sum().to_be_bytes());
        }
        file
    }

    #[test]
    fn a_damaged_picture_too_large_to_decode_whole_is_left_out() {
        // One column past what may be decoded whole. Pictures this large are read a row at a time.
        let height = 1024;
        let width = u32::try_from(vectorcraft_doc::MAX_RASTER_ALLOC / 4 / u64::from(height)).unwrap() + 1;
        let size = u64::from(width) * u64::from(height) * 4;
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        let filled = |file: &[u8]| Item::ClipGroup { clip: square(red), children: vec![Item::Image(placed(file))] };
        let cut = cut_png(width, height, [1, 0, 0, 0, 0]);

        // Without room to read it now, nothing says that it is damaged. Its size alone does not
        // leave it out.
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        let node = vectorcraft_render::with_decode_room(0, || builder.item(&filled(&cut))).unwrap();
        assert!(matches!(node.kind, NodeKind::Group { clip: true, .. }), "{:?}", node.kind);
        assert_eq!((builder.warnings.len(), builder.doc.images.len()), (0, 1));

        let mut builder = Builder::new(Document::new(100.0, 80.0));
        let node = builder.item(&filled(&cut)).unwrap();
        assert!(matches!(node.kind, NodeKind::Path { clipping: false, .. }), "{:?}", node.kind);
        assert_eq!(node.appearance.items.len(), 1, "the shape keeps its fill");
        assert_eq!(builder.warnings, ["a placed image that is damaged or in a format that could not be read was left out"]);
        assert!(builder.doc.images.is_empty());
        // Reading its rows is work that counts.
        assert_eq!(builder.image_bytes, IMAGE_BYTES - size);

        // An interlaced picture is not read a row at a time, so one with more RGB samples than may
        // be decoded is never drawn. It is not decoded, and takes nothing.
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        assert!(builder.image(&placed(&cut_png(width / 2 * 3, height, [8, 2, 0, 0, 1]))).is_none());
        assert_eq!(builder.warnings, ["placed images past the safety limit were left out"]);
        assert_eq!((builder.image_bytes, builder.doc.images.len()), (IMAGE_BYTES, 0));
    }

    #[test]
    fn images_past_the_drawings_allowance_are_left_out() {
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        // One 4 by 2 picture takes 32 bytes.
        builder.image_bytes = 40;
        let first = placed(&png([1, 2, 3]));
        assert!(builder.image(&first).is_some());
        assert!(builder.image(&placed(&png([4, 5, 6]))).is_none());
        assert_eq!(builder.warnings, ["placed images past the safety limit were left out"]);
        assert!(builder.image(&first).is_some(), "a stored picture is not counted again");
        assert_eq!((builder.image_bytes, builder.doc.images.len()), (8, 1));
    }

    #[test]
    fn a_gif_takes_as_much_as_its_first_frame() {
        let whole = encoded(image::RgbaImage::from_pixel(4, 2, image::Rgba([9, 9, 9, 255])).into(), image::ImageFormat::Gif);
        // The header says 1 by 1 pixel; the frame keeps its 4 by 2.
        let mut small_screen = whole.clone();
        for at in [6, 8] {
            small_screen[at..at + 2].copy_from_slice(&1u16.to_le_bytes());
        }
        // A second frame, which is not decoded, is cut off in its header.
        let mut broken_end = small_screen.clone();
        *broken_end.last_mut().unwrap() = 0x2c;
        for (name, gif) in [("whole", whole), ("small screen", small_screen), ("broken end", broken_end)] {
            assert_eq!(gif_first_frame(&gif), Some((4, 2)), "{name}");
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            builder.image_bytes = 31;
            assert!(builder.image(&placed(&gif)).is_none(), "{name}");
            assert_eq!(builder.warnings, ["placed images past the safety limit were left out"], "{name}");
            assert_eq!(builder.image_bytes, 31, "{name}: it is not decoded");
        }
        assert_eq!(gif_first_frame(&png([9, 9, 9])), None);
    }

    #[test]
    fn a_gray_gif_takes_a_color_only_when_it_has_one_frame() {
        let frame = |gray| image::Frame::new(image::RgbaImage::from_pixel(4, 2, image::Rgba([gray, gray, gray, 255])));
        let gif = |frames| {
            let mut file = Vec::new();
            image::codecs::gif::GifEncoder::new(&mut file).encode_frames(frames).unwrap();
            file
        };
        let still = gif(vec![frame(90)]);
        let animated = gif(vec![frame(90), frame(180)]);
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        let node = builder.image(&fh::Image { color: Some(RED), ..placed(&still) }).unwrap();
        let NodeKind::Image(picture) = &node.kind else { panic!("{:?}", node.kind) };
        assert!(builder.doc.images[&picture.key].gray_source().is_some());
        assert_eq!(node.extras().colorize.as_deref(), Some(&Paint::solid(color(RED))));
        assert!(builder.warnings.is_empty());

        for given in [None, Some(BLACK), Some(RED)] {
            for transparent in [false, true] {
                let mut builder = Builder::new(Document::new(100.0, 80.0));
                let image = fh::Image { color: given, transparent, ..placed(&animated) };
                for _ in 0..2 {
                    let node = builder.image(&image).unwrap();
                    let NodeKind::Image(picture) = &node.kind else { panic!("{:?}", node.kind) };
                    assert_eq!(builder.doc.images[&picture.key].bytes.as_slice(), animated.as_slice());
                    assert!(node.extras().colorize.is_none());
                    assert!(!node.extras().colorize_opaque);
                }
                let warnings =
                    if transparent || given == Some(RED) { vec!["the color or the see-through white of a gray image was left off"] } else { vec![] };
                assert_eq!(builder.warnings, warnings, "{given:?}, transparent {transparent}");
            }
        }
    }

    #[test]
    fn an_image_outside_the_drawing_area_is_not_stored_or_counted() {
        let far = crate::MAX_COORD * 2.0;
        let inside = placed(&png([1, 2, 3]));
        for outside in [
            fh::Image { origin: [far, 0.0], ..inside.clone() },
            fh::Image { right: [0.0, -far], ..inside.clone() },
            fh::Image { down: [far, 0.0], ..inside.clone() },
            fh::Image { origin: [0.0, f64::NAN], ..inside.clone() },
        ] {
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            // One 4 by 2 picture takes 32 bytes.
            builder.image_bytes = 32;
            assert!(builder.image(&outside).is_none(), "{outside:?}");
            assert_eq!(builder.warnings, ["a placed image outside the drawing area was left out"]);
            assert_eq!((builder.image_bytes, builder.doc.images.len()), (32, 0), "{outside:?}");
            assert!(builder.image(&placed(&png([4, 5, 6]))).is_some(), "the next picture has the whole allowance");
        }
    }

    /// A 15th of the limit, times 15, rounds to just past it, so a picture that ends at the limit is
    /// left out before it is stored.
    #[test]
    fn an_image_edge_that_can_round_past_the_limit_is_left_out_before_it_is_stored() {
        let file = encoded(image::RgbImage::from_pixel(15, 2, image::Rgb([1, 2, 3])).into(), image::ImageFormat::Png);
        let ending_at = |edge: f64| fh::Image { origin: [0.0, 0.0], right: [edge, 0.0], ..placed(&file) };
        let mut builder = Builder::new(Document::new(100.0, 80.0));

        assert!(builder.image(&ending_at(crate::MAX_COORD)).is_none());
        assert_eq!(builder.warnings, ["a placed image outside the drawing area was left out"]);
        assert_eq!((builder.image_bytes, builder.doc.images.len()), (IMAGE_BYTES, 0));

        let node = builder.image(&ending_at(crate::MAX_COORD - 2.0 * EDGE_ROUNDING)).unwrap();
        let NodeKind::Image(picture) = &node.kind else { panic!("{:?}", node.kind) };
        let far = picture.xf * Point::new(15.0, 2.0);
        assert!(far.x <= crate::MAX_COORD && crate::MAX_COORD - far.x < 3.0 * EDGE_ROUNDING, "{far:?}");
        assert_eq!(builder.warnings.len(), 1);
    }

    /// A 4 by 2 pixel PSD in color mode `mode` (1 gray, 2 indexed) whose eight samples are 0 and 1.
    fn psd(mode: u8, palette: &[u8]) -> Vec<u8> {
        let header = [0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 4, 0, 8, 0, mode];
        let palette_size = u32::try_from(palette.len()).unwrap().to_be_bytes();
        // No resources, no layers, uncompressed samples.
        [b"8BPS".as_slice(), &header, &palette_size, palette, &[0; 10], &[0, 1, 0, 1, 1, 0, 1, 0]].concat()
    }

    /// A gray Targa file of 4 by 2 pixels.
    fn gray_targa() -> Vec<u8> {
        [[0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 2, 0, 8, 0].as_slice(), &[90; 8]].concat()
    }

    #[test]
    fn pictures_no_signature_probe_sizes_stop_at_the_allowance() {
        // A Pixar picture of 4 by 2 pixels in one tile, which holds no data.
        let mut pixar = vec![0; 520];
        pixar[..2].copy_from_slice(&[0x80, 0xe8]);
        for (at, value) in [(416, 2), (418, 4), (420, 2), (422, 4), (424, 14)] {
            pixar[at] = value;
        }
        // Their own headers give the size, so one past the allowance isn't decoded and takes nothing of
        // it. A Targa file has no signature, and is told by its header.
        for (name, file, sides) in [("psd", psd(1, &[]), None), ("targa", gray_targa(), Some((4, 2))), ("pixar", pixar, None)] {
            assert_eq!(header_layout(&file).map(|(_, w, h, _)| (w, h)), sides, "{name}");
            for (allowance, kept, left) in [(31, false, 31), (32, true, 0), (40, true, 8)] {
                let mut builder = Builder::new(Document::new(100.0, 80.0));
                builder.image_bytes = allowance;
                assert_eq!(builder.image(&placed(&file)).is_some(), kept, "{name} {allowance}");
                let warnings = if kept { vec![] } else { vec!["placed images past the safety limit were left out"] };
                assert_eq!(builder.warnings, warnings, "{name} {allowance}");
                assert_eq!((builder.image_bytes, builder.doc.images.len()), (left, usize::from(kept)), "{name} {allowance}");
            }
        }
    }

    #[test]
    fn a_picture_read_without_all_of_its_file_is_named_in_a_warning() {
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        // Color mode 7 is Multichannel, whose plates are read as one picture.
        assert!(builder.image(&placed(&psd(7, &[]))).is_some());
        assert_eq!(builder.warnings, [psdread::MULTICHANNEL_NOTE]);
    }

    #[test]
    fn a_picture_with_sides_past_any_size_is_left_out() {
        // Four bytes for each of 2^62 pixels is one past the largest 64-bit number.
        let mut file = png([1, 2, 3]);
        for at in [16, 20] {
            file[at..at + 4].copy_from_slice(&(1u32 << 31).to_be_bytes());
        }
        assert_eq!(header_layout(&file).map(|(_, w, h, _)| (w, h)), Some((1 << 31, 1 << 31)));
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        assert!(builder.image(&placed(&file)).is_none());
        assert_eq!(builder.warnings, ["placed images past the safety limit were left out"]);
        assert_eq!((builder.image_bytes, builder.doc.images.len()), (IMAGE_BYTES, 0));
    }

    /// A TIFF of 4 by 2 pixels with the color map `map` (16-bit values, every red first), after a
    /// thumbnail page with a map of two colors.
    fn tiff_with_map(map: &[u16]) -> Vec<u8> {
        use tiff::tags::Tag;
        let mut file = std::io::Cursor::new(Vec::new());
        let mut encoder = tiff::encoder::TiffEncoder::new(&mut file).unwrap();
        for (thumbnail, map) in [(1u32, color_map([200, 0, 0], [0, 0, 200]).as_slice()), (0, map)] {
            let mut page = encoder.new_image::<tiff::encoder::colortype::Gray8>(4, 2).unwrap();
            page.encoder().write_tag(Tag::NewSubfileType, thumbnail).unwrap();
            page.encoder().write_tag(Tag::PhotometricInterpretation, 3u16).unwrap();
            page.encoder().write_tag(Tag::ColorMap, map).unwrap();
            page.write_data(&[0, 1, 0, 1, 1, 0, 1, 0]).unwrap();
        }
        file.into_inner()
    }

    /// A color map of 256 entries, the first two `a` and `b` and the rest black.
    fn color_map(a: [u8; 3], b: [u8; 3]) -> Vec<u16> {
        let mut map = vec![0; 768];
        for channel in 0..3 {
            map[channel * 256] = u16::from(a[channel]) * 257;
            map[channel * 256 + 1] = u16::from(b[channel]) * 257;
        }
        map
    }

    const RED: Rgba = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    const BLACK: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };

    #[test]
    fn a_gray_picture_takes_the_color_of_the_drawing() {
        let gray = encoded(image::GrayImage::from_pixel(4, 2, image::Luma([90])).into(), image::ImageFormat::Png);
        let palette = |palette: &[[u8; 3]]| craft_image_codecs::encode_bmp_indexed(4, 2, &[0, 1, 0, 1, 1, 0, 1, 0], palette).unwrap();
        let gray_palette = palette(&[[40; 3], [90; 3], [200; 3]]);
        let two_colors = palette(&[[200, 0, 0], [0, 0, 200]]);
        let (grays, colors) = (color_map([40; 3], [90; 3]), color_map([200, 0, 0], [0, 0, 200]));
        let bytes = |map: &[u16]| map.iter().map(|v| v.to_be_bytes()[0]).collect::<Vec<_>>();
        // A PCX file of 4 by 2 gray pixels: 8 bits in one plane, 4 bytes a line, no palette.
        let mut pcx = vec![0; 128];
        pcx[..12].copy_from_slice(&[0x0a, 5, 1, 8, 0, 0, 0, 0, 3, 0, 1, 0]);
        pcx[65..67].copy_from_slice(&[1, 4]);
        pcx.extend([90; 8]);
        // A 4 by 2 pixel Targa with an ID and a two-entry BGR map starting at index 7.
        let targa = |second: [u8; 3]| {
            let mut file = vec![1, 1, 1, 7, 0, 2, 0, 24, 0, 0, 0, 0, 4, 0, 2, 0, 8, 0, b'A', 40, 40, 40];
            file.extend(second);
            file.extend([7, 8, 7, 8, 8, 7, 8, 7]);
            file
        };
        let mut tagged_psd = psd(1, &[]);
        let profile = tests_psdread::icc_resource(&tests_psdread::gray_profile(&[461]));
        let size = u32::try_from(profile.len()).unwrap().to_be_bytes();
        tagged_psd.splice(30..34, [size.as_slice(), &profile].concat());
        for (name, file, takes) in [
            ("gray png", &gray, true),
            ("gray palette", &gray_palette, true),
            ("two colors", &two_colors, false),
            ("rgb png", &png([200, 10, 10]), false),
            ("gray color map", &tiff_with_map(&grays), true),
            ("color map", &tiff_with_map(&colors), false),
            ("gray psd", &psd(1, &[]), true),
            ("gray psd with a profile", &tagged_psd, true),
            ("gray palette psd", &psd(2, &bytes(&grays)), true),
            ("color palette psd", &psd(2, &bytes(&colors)), false),
            ("gray targa", &gray_targa(), true),
            ("gray color map targa", &targa([90; 3]), true),
            ("color map targa", &targa([90, 90, 200]), false),
            ("gray pcx", &pcx, true),
        ] {
            for (given, transparent, drawn) in [
                (Some(RED), true, Some(RED)),
                (Some(RED), false, Some(RED)),
                (Some(BLACK), false, Some(BLACK)),
                (None, true, Some(BLACK)),
                (None, false, None),
            ] {
                let case = format!("{name}, {given:?}, transparent {transparent}");
                let mut builder = Builder::new(Document::new(100.0, 80.0));
                let node = builder.image(&fh::Image { color: given, transparent, ..placed(file) }).unwrap();
                assert!(builder.warnings.is_empty(), "{case}: {:?}", builder.warnings);
                let paint = drawn.filter(|_| takes).map(|c| Paint::solid(color(c)));
                assert_eq!(node.extras().colorize.as_deref(), paint.as_ref(), "{case}");
                // Set without a color too, so that a color given with Fill leaves the white solid.
                assert_eq!(node.extras().colorize_opaque, takes && !transparent, "{case}");
                let NodeKind::Image(picture) = &node.kind else { panic!("{:?}", node.kind) };
                // Fill can change the color of the pictures that take one.
                assert_eq!(builder.doc.images[&picture.key].gray_source().is_some(), takes, "{case}");
                let corner = picture.xf * Point::new(f64::from(picture.width), f64::from(picture.height));
                assert!(corner.distance(Point::new(40.0, 40.0)) < 1e-9, "{case}: {corner:?}");
            }
        }
    }

    #[test]
    fn a_shown_gray_keeps_its_level_and_a_tint_gives_its_luma() {
        assert!((0..=255).all(|level| shown_level([level; 3]) == level));
        assert_eq!([[255, 0, 0], [0, 255, 0], [0, 0, 255]].map(shown_level), [54, 182, 18]);
    }

    /// A 4 by 2 pixel PNG with a palette of half see-through black and solid white.
    fn png_with_a_partly_clear_palette() -> Vec<u8> {
        let levels = image::GrayImage::from_fn(4, 2, |x, _| image::Luma([u8::from(x % 2 == 1)]));
        let mut file = encoded(levels.into(), image::ImageFormat::Png);
        // The gray levels become palette entries.
        file[25] = 3;
        let crc = crc32fast::hash(&file[12..29]).to_be_bytes();
        file[29..33].copy_from_slice(&crc);
        file.splice(33..33, [png_chunk(b"PLTE", &[0, 0, 0, 255, 255, 255]), png_chunk(b"tRNS", &[128, 255])].concat());
        file
    }

    fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let body = [kind.as_slice(), data].concat();
        let size = u32::try_from(data.len()).unwrap().to_be_bytes();
        [size.as_slice(), &body, &crc32fast::hash(&body).to_be_bytes()].concat()
    }

    #[test]
    fn an_animated_png_with_a_gray_palette_keeps_its_file() {
        let mut file = png_with_a_partly_clear_palette();
        // Two frames, of which the file holds the first.
        let control = png_chunk(b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0]);
        let mut frame = [0; 26];
        frame[4..8].copy_from_slice(&4u32.to_be_bytes());
        frame[8..12].copy_from_slice(&2u32.to_be_bytes());
        frame[21] = 1;
        file.splice(33..33, [control, png_chunk(b"fcTL", &frame)].concat());
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        let node = builder.image(&fh::Image { color: Some(RED), ..placed(&file) }).unwrap();
        let NodeKind::Image(picture) = &node.kind else { panic!("{:?}", node.kind) };
        assert_eq!(builder.doc.images[&picture.key].bytes.as_slice(), file.as_slice());
        assert!(node.extras().colorize.is_none());
        assert_eq!(builder.warnings, ["the color or the see-through white of a gray image was left off"]);
    }

    /// Fill takes only black, white and spot colors on gray pixels with an alpha channel. The import
    /// links no spot color, so it takes black and white.
    #[test]
    fn a_gray_picture_with_an_alpha_channel_takes_black_and_warns_of_another_color() {
        let gray_alpha = encoded(image::GrayAlphaImage::from_pixel(4, 2, image::LumaA([90, 128])).into(), image::ImageFormat::Png);
        for (name, file) in [("gray and alpha", gray_alpha), ("palette", png_with_a_partly_clear_palette())] {
            for (given, transparent, black, warned) in
                [(RED, true, true, true), (RED, false, false, true), (BLACK, true, true, false), (BLACK, false, true, false)]
            {
                let case = format!("{name}, {given:?}, transparent {transparent}");
                let mut builder = Builder::new(Document::new(100.0, 80.0));
                let node = builder.image(&fh::Image { color: Some(given), transparent, ..placed(&file) }).unwrap();
                let paint = black.then(|| Paint::solid(Color::BLACK));
                assert_eq!(node.extras().colorize.as_deref(), paint.as_ref(), "{case}");
                assert_eq!(node.extras().colorize_opaque, !transparent, "{case}");
                let warnings = if warned { vec!["the color of a gray image with an alpha channel was left off"] } else { vec![] };
                assert_eq!(builder.warnings, warnings, "{case}");
            }
        }
    }

    #[test]
    fn a_gray_psd_keeps_its_clipping_path() {
        // A resource block with a name of one letter or none, and data of an even size.
        let resource = |id: u16, name: [u8; 2], data: &[u8]| {
            [b"8BIM".as_slice(), &id.to_be_bytes(), &name, &u32::try_from(data.len()).unwrap().to_be_bytes(), data].concat()
        };
        let record = |kind: u16, body: &[u8]| {
            let mut record = [kind.to_be_bytes().as_slice(), body].concat();
            record.resize(26, 0);
            record
        };
        // The corners of a triangle, down and then across, as 8.24 fixed-point parts of the sides.
        let knot = |down: u32, across: u32| record(2, &[(down << 24).to_be_bytes(), (across << 24).to_be_bytes()].concat().repeat(3));
        let path = [record(0, &[0, 3]), knot(0, 0), knot(0, 1), knot(1, 0)].concat();
        let resources = [resource(2000, [1, b'A'], &path), resource(2999, [0, 0], &[1, b'A', 0, 0, 0, 0, 0, 0])].concat();
        let mut file = psd(1, &[]);
        let size = u32::try_from(resources.len()).unwrap().to_be_bytes();
        file.splice(30..34, [size.as_slice(), &resources].concat());
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        let node = builder.image(&placed(&file)).unwrap();
        let NodeKind::Image(picture) = &node.kind else { panic!("{:?}", node.kind) };
        let blob = &builder.doc.images[&picture.key];
        assert!(blob.gray_source().is_some());
        let clip = super::super::load::png_clip(&blob.bytes).unwrap();
        let corners: Vec<_> = clip.anchors().map(|(_, _, anchor)| (anchor.p.x, anchor.p.y)).collect();
        assert_eq!(corners, [(0.0, 0.0), (4.0, 0.0), (0.0, 2.0)]);
    }

    /// A TIFF of 4 by 2 pixels, one bit each, whose left half is black. White is stored as 0.
    fn one_bit_tiff() -> Vec<u8> {
        let mut file = b"II*\0\x08\0\0\0\x09\0".to_vec();
        // Width, height, bits, compression, photometric, strip offset, samples, rows in a strip and
        // the bytes of the strip, each one short.
        for (tag, value) in [(256u16, 4u16), (257, 2), (258, 1), (259, 1), (262, 0), (273, 122), (277, 1), (278, 2), (279, 2)] {
            for part in [tag, 3, 1, 0, value, 0] {
                file.extend(part.to_le_bytes());
            }
        }
        file.extend([0; 4]);
        file.extend([0b1100_0000; 2]);
        file
    }

    /// A white picture of [`BORDERED`] pixels with one black rectangle.
    struct Bordered {
        /// The sides of the black rectangle: left, top, right and bottom.
        dots: [usize; 4],
        /// 1, or 8 for a gray picture.
        bits: u16,
        /// 0 when white is stored as 0, 1 when black is, and 3 for a color map with black first.
        photometric: u16,
        orientation: u16,
        /// Pixels per inch across and down. `None` gives a resolution without a unit.
        ppi: Option<[u16; 2]>,
    }

    const BORDERED: [usize; 2] = [56, 40];

    /// 20 by 30 black pixels in the white border.
    const OFF_CENTER: Bordered = Bordered { dots: [11, 3, 31, 33], bits: 1, photometric: 0, orientation: 1, ppi: Some([100, 200]) };

    impl Bordered {
        fn tiff(&self) -> Vec<u8> {
            let ([w, h], [left, top, right, bottom], bits) = (BORDERED, self.dots, usize::from(self.bits));
            let short = |n: usize| u16::try_from(n).unwrap();
            let row = w * bits / 8;
            let mut file = b"II*\0\x08\0\0\0\x0e\0".to_vec();
            // Tag, type (3 a short, 5 a fraction), count and value: width, height, bits, compression,
            // photometric, strip offset, orientation, samples, rows in a strip, bytes in it, the
            // resolution, its unit and the color map, which only photometric 3 uses.
            let unit = if self.ppi.is_some() { 2 } else { 1 };
            for (tag, kind, count, value) in [
                (256u16, 3u16, 1u16, short(w)),
                (257, 3, 1, short(h)),
                (258, 3, 1, self.bits),
                (259, 3, 1, 1),
                (262, 3, 1, self.photometric),
                (273, 3, 1, 210),
                (274, 3, 1, self.orientation),
                (277, 3, 1, 1),
                (278, 3, 1, short(h)),
                (279, 3, 1, short(row * h)),
                (282, 5, 1, 182),
                (283, 5, 1, 190),
                (296, 3, 1, unit),
                (320, 3, 6, 198),
            ] {
                for part in [tag, kind, count, 0, value, 0] {
                    file.extend(part.to_le_bytes());
                }
            }
            file.extend([0; 4]);
            for ppi in self.ppi.unwrap_or([100, 200]) {
                file.extend(u32::from(ppi).to_le_bytes());
                file.extend(1u32.to_le_bytes());
            }
            // Black and white, as the reds, the greens and the blues of the two.
            file.extend([[0u8, 0, 0xff, 0xff]; 3].concat());
            assert_eq!(file.len(), 210);
            let white = if self.photometric == 0 { 0 } else { 0xff };
            let mut strip = vec![white; row * h];
            for (x, y) in (top..bottom).flat_map(|y| (left..right).map(move |x| (x, y))) {
                let at = x * bits;
                strip[y * row + at / 8] ^= if bits == 1 { 0x80 >> (at % 8) } else { 0xff };
            }
            file.extend(strip);
            file
        }

        /// The picture in a box of `pixels` pixels at its resolution, placed by `origin`, `right` and `down`.
        fn boxed(&self, pixels: [f64; 2], origin: [f64; 2], right: [f64; 2], down: [f64; 2]) -> fh::Image {
            let [x, y] = [100.0, 200.0];
            fh::Image { origin, right, down, size: [pixels[0] * 72.0 / x, pixels[1] * 72.0 / y], ..placed(&self.tiff()) }
        }
    }

    /// Asserts that `part` (left, top, right, bottom) of the pixels of `node` fills the box of `image`.
    fn assert_part_fills_the_box(node: &Node, part: [f64; 4], image: &fh::Image, note: &str) {
        let NodeKind::Image(shown) = &node.kind else { panic!("{note}: {:?}", node.kind) };
        let [left, top, right, bottom] = part;
        let origin = Point::from((image.origin[0], image.origin[1]));
        let sides = [Vec2::ZERO, Vec2::new(image.right[0], image.right[1]), Vec2::new(image.down[0], image.down[1])];
        for (pixel, side) in [(left, top), (right, top), (left, bottom)].into_iter().zip(sides) {
            let at = shown.xf * Point::from(pixel);
            assert!((at - (origin + side)).hypot() < 1e-3, "{note}: pixel {pixel:?} is at {at:?} and not at {:?}", origin + side);
        }
    }

    /// The box of a black-and-white picture is that of its dots, so the white border lies around it,
    /// however the picture is turned, mirrored or skewed.
    #[test]
    fn the_dots_of_a_black_and_white_picture_fill_its_box() {
        for photometric in [0, 1, 3] {
            let picture = Bordered { photometric, ..OFF_CENTER };
            for (right, down) in [([30.0, 0.0], [0.0, 20.0]), ([-30.0, 0.0], [0.0, 20.0]), ([0.0, -30.0], [20.0, 0.0]), ([30.0, 5.0], [-4.0, 20.0])] {
                let image = picture.boxed([20.0, 30.0], [40.0, 35.0], right, down);
                let mut builder = Builder::new(Document::new(100.0, 80.0));
                let node = builder.image(&image).unwrap();
                assert_part_fills_the_box(&node, [11.0, 3.0, 31.0, 33.0], &image, &format!("photometric {photometric}, {right:?}, {down:?}"));
                assert!(builder.warnings.is_empty(), "{:?}", builder.warnings);
            }
        }
    }

    /// A 1-bit PCX with one black pixel in the middle of a white border.
    fn bordered_pcx() -> Vec<u8> {
        let mut pcx = vec![0; 128];
        pcx[..16].copy_from_slice(&[0x0a, 5, 1, 1, 0, 0, 0, 0, 2, 0, 2, 0, 72, 0, 72, 0]);
        pcx[19..22].fill(255);
        pcx[65] = 1;
        pcx[66] = 2;
        pcx.extend_from_slice(&[0xc1, 0xe0, 0, 0xa0, 0, 0xc1, 0xe0, 0]);
        pcx
    }

    #[test]
    fn the_dots_of_a_bilevel_bmp_and_pcx_fill_their_boxes() {
        let mut bmp =
            craft_image_codecs::encode_bmp_indexed_with_dpi(3, 3, &[1, 1, 1, 1, 0, 1, 1, 1, 1], &[[0; 3], [255; 3]], Some((72.0, 72.0))).unwrap();
        let offset = u32::from_le_bytes(bmp[10..14].try_into().unwrap()) as usize;
        bmp[28..30].copy_from_slice(&1u16.to_le_bytes());
        bmp[offset..].copy_from_slice(&[0xe0, 0, 0, 0, 0xa0, 0, 0, 0, 0xe0, 0, 0, 0]);

        for (format, file) in [("BMP", bmp), ("PCX", bordered_pcx())] {
            let image = fh::Image { size: [1.0, 1.0], ..placed(&file) };
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            let node = builder.image(&image).unwrap();
            assert_part_fills_the_box(&node, [1.0, 1.0, 2.0, 2.0], &image, format);
            assert!(builder.warnings.is_empty(), "{format}: {:?}", builder.warnings);
        }
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_stored_picture_with_unknown_dots_fills_its_box_and_warns() {
        let image = fh::Image { size: [1.0, 1.0], ..placed(&bordered_pcx()) };
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        // Two rows fit the decode limit, so the PCX is stored in bands and the dot scan is refused.
        let node =
            vectorcraft_doc::source::with_free(Some(1 << 40), None, || vectorcraft_doc::with_max_raster_alloc(24, || builder.image(&image))).unwrap();
        assert_part_fills_the_box(&node, [0.0, 0.0, 3.0, 3.0], &image, "stored picture");
        assert_eq!(builder.doc.images.len(), 1);
        assert_eq!(builder.warnings, ["the black dots of a black-and-white image could not be found, so it can be out of place"]);
    }

    /// The box can end with the byte of the last column. A box of the whole picture, or of neither, holds
    /// the whole picture, as does one of a gray picture or of a picture without a resolution or dots.
    #[test]
    fn the_size_of_the_box_says_which_pixels_fill_it() {
        let whole = [0.0, 0.0, 56.0, 40.0];
        let edges = Bordered { dots: [0, 0, 56, 40], ..OFF_CENTER };
        let blank = Bordered { dots: [0; 4], ..OFF_CENTER };
        let gray = Bordered { bits: 8, photometric: 1, ..OFF_CENTER };
        let no_unit = Bordered { ppi: None, ..OFF_CENTER };
        for (note, picture, pixels, part) in [
            ("to the end of a byte", &OFF_CENTER, [21.0, 30.0], [11.0, 3.0, 32.0, 33.0]),
            ("the whole picture", &OFF_CENTER, [56.0, 40.0], whole),
            ("another size", &OFF_CENTER, [25.0, 35.0], whole),
            ("dots at every edge", &edges, [56.0, 40.0], whole),
            ("no dots", &blank, [20.0, 30.0], whole),
            ("gray", &gray, [20.0, 30.0], whole),
            ("no resolution", &no_unit, [20.0, 30.0], whole),
        ] {
            let image = picture.boxed(pixels, [40.0, 35.0], [30.0, 0.0], [0.0, 20.0]);
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            assert_part_fills_the_box(&builder.image(&image).unwrap(), part, &image, note);
        }
    }

    /// Two instances of one picture share its pixels, and each has its own box.
    #[test]
    fn each_instance_of_a_black_and_white_picture_has_its_own_box() {
        let dots = OFF_CENTER.boxed([20.0, 30.0], [40.0, 35.0], [30.0, 0.0], [0.0, 20.0]);
        let whole = fh::Image { size: [56.0 * 0.72, 40.0 * 0.36], ..dots.clone() };
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        for (image, part) in [(&dots, [11.0, 3.0, 31.0, 33.0]), (&whole, [0.0, 0.0, 56.0, 40.0]), (&dots, [11.0, 3.0, 31.0, 33.0])] {
            assert_part_fills_the_box(&builder.image(image).unwrap(), part, image, "instance");
        }
        let second = OFF_CENTER.boxed([20.0, 30.0], [40.0, 35.0], [30.0, 0.0], [0.0, 20.0]);
        assert!(builder.image(&second).is_some());
        assert_eq!(builder.images.len(), 2);
        assert_eq!(builder.doc.images.len(), 1);
        for (_, stored) in builder.images.values() {
            let stored = stored.as_ref().unwrap();
            assert!(Arc::ptr_eq(&stored.blob.bytes, &builder.doc.images[&stored.key].bytes));
        }
    }

    /// The box is measured on the picture as the file stores it, before its orientation tag turns it.
    #[test]
    fn the_dots_of_a_turned_black_and_white_picture_fill_its_box() {
        // The shown pixel of a stored one: mirrored for tag 2, and turned a quarter to the right for tag 6.
        for orientation in [2, 6] {
            let shown = |x: f64, y: f64| if orientation == 2 { (56.0 - x, y) } else { (40.0 - y, x) };
            let picture = Bordered { orientation, ..OFF_CENTER };
            let image = picture.boxed([20.0, 30.0], [40.0, 35.0], [30.0, 0.0], [0.0, 20.0]);
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            let node = builder.image(&image).unwrap();
            let NodeKind::Image(object) = &node.kind else { panic!("{:?}", node.kind) };
            for (stored, on_page) in [((11.0, 3.0), (40.0, 35.0)), ((31.0, 3.0), (70.0, 35.0)), ((11.0, 33.0), (40.0, 55.0))] {
                let at = object.xf * Point::from(shown(stored.0, stored.1));
                assert!((at - Point::from(on_page)).hypot() < 1e-3, "tag {orientation}: {stored:?} is at {at:?} and not at {on_page:?}");
            }
        }
    }

    /// The white border of a picture is art too, so a picture whose border passes the limit is left out.
    #[test]
    fn a_picture_whose_white_border_passes_the_limit_is_left_out() {
        let at = |x: f64| OFF_CENTER.boxed([20.0, 30.0], [x, 35.0], [30.0, 0.0], [0.0, 20.0]);
        // The border takes 25 columns of 1.5 pt to the right of the box.
        for (from_limit, kept) in [(70.0, 1), (60.0, 0)] {
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            assert_eq!(usize::from(builder.image(&at(crate::MAX_COORD - from_limit)).is_some()), kept, "{from_limit}");
            assert_eq!(builder.doc.images.len(), kept, "{from_limit}: a picture left out is not stored");
            let left_out = "a placed image outside the drawing area was left out";
            assert_eq!(builder.warnings, vec![left_out; 1 - kept], "{from_limit}");
        }
    }

    /// The box of a drawing goes through the reader with its size.
    #[test]
    fn a_drawing_with_a_bordered_picture_opens_with_its_dots_in_the_box() {
        // The box of the drawing is 40 by 30 pt, which is 40 by 30 dots here.
        let picture = Bordered { dots: [7, 4, 47, 34], ppi: Some([72, 72]), ..OFF_CENTER };
        for version in [8, 9, 10, 11] {
            let (doc, warnings) = import(&fh::synth::placed_image_with(&picture.tiff(), version, true)).unwrap();
            assert!(warnings.is_empty(), "version {version}: {warnings:?}");
            let NodeKind::Image(shown) = &doc.layers[0].children().unwrap()[0].kind else { panic!("version {version}: an image") };
            // The picture is turned a quarter to the left, with its top-left corner at 50, 170.
            for (pixel, on_page) in [((7.0, 4.0), (50.0, 170.0)), ((47.0, 4.0), (50.0, 130.0)), ((7.0, 34.0), (80.0, 170.0))] {
                let at = shown.xf * Point::from(pixel);
                assert!((at - Point::from(on_page)).hypot() < 1e-3, "version {version}: {pixel:?} is at {at:?} and not at {on_page:?}");
            }
        }
    }

    #[test]
    fn a_black_and_white_picture_shows_the_art_below_through_its_white() {
        let blue = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };
        for (transparent, below) in [(true, [0, 0, 255, 255]), (false, [255; 4])] {
            let picture = fh::Image { color: Some(RED), transparent, ..placed(&one_bit_tiff()) };
            let items = vec![Item::Path(square(blue)), Item::Image(picture)];
            let layer = fh::Layer { name: "Ink".into(), visible: true, locked: false, items };
            let page = fh::Page { x: 0.0, y: 0.0, width: 50.0, height: 50.0 };
            let mut builder = Builder::new(Document::new(50.0, 50.0));
            builder.document(&fh::Document { pages: vec![page], layers: vec![layer], warnings: vec![] });
            assert!(builder.warnings.is_empty(), "{:?}", builder.warnings);
            let shown = vectorcraft_render::Renderer::new().render_region(&builder.doc, Rect::new(0.0, 0.0, 50.0, 50.0), 1.0, true).to_straight();
            let at = |x: usize, y: usize| &shown[(y * 50 + x) * 4..][..4];
            // The picture is 30 by 20 pt, 10 pt from the left and 20 pt from the top.
            assert_eq!(at(12, 30), [255, 0, 0, 255], "transparent {transparent}: black takes the color");
            assert_eq!(at(38, 30), below, "transparent {transparent}: white");
            assert_eq!(at(5, 30), [0, 0, 255, 255], "transparent {transparent}: beside the picture");
        }
    }

    #[test]
    fn a_drawing_with_a_see_through_picture_opens_with_it_see_through() {
        for transparent in [false, true] {
            let (doc, warnings) = import(&fh::synth::placed_image_with(&one_bit_tiff(), 9, transparent)).unwrap();
            assert!(warnings.is_empty(), "{warnings:?}");
            let picture = &doc.layers[0].children().unwrap()[0];
            assert!(matches!(picture.kind, NodeKind::Image(_)), "{:?}", picture.kind);
            let black = Paint::solid(Color::BLACK);
            assert_eq!(picture.extras().colorize.as_deref(), transparent.then_some(&black), "transparent {transparent}");
        }
    }

    /// The box in the drawing holds the picture as the file stores it, so a photo's orientation
    /// tag does not turn or stretch it there.
    #[test]
    fn a_photo_with_an_orientation_tag_fills_its_box_as_stored() {
        // Red at the top left, green at the top right, blue at the bottom left.
        let photo = image::RgbImage::from_fn(48, 32, |x, y| match (x / 16, y / 16) {
            (0, 0) => image::Rgb([220, 0, 0]),
            (2, 0) => image::Rgb([0, 220, 0]),
            (0, 1) => image::Rgb([0, 0, 220]),
            _ => image::Rgb([255, 255, 255]),
        });
        let jpg = encoded(photo.into(), image::ImageFormat::Jpeg);
        for tag in 1..=8u16 {
            let exif = [b"Exif\0\0".as_slice(), &super::super::tests::exif_block(tag, (72, 72))].concat();
            let size = u16::try_from(exif.len() + 2).unwrap().to_be_bytes();
            let file = [&jpg[..2], &[0xff, 0xe1], &size, &exif, &jpg[2..]].concat();
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            let node = builder.image(&placed(&file)).unwrap();
            let NodeKind::Image(shown) = &node.kind else { panic!("{:?}", node.kind) };
            let pixels = image::load_from_memory(&builder.doc.images[&shown.key].bytes).unwrap().into_rgb8();
            // The middle of each colored block of the 30 by 20 box, 48 by 32 pixels as stored.
            for (at, channel) in [((15.0, 25.0), 0), ((35.0, 25.0), 1), ((15.0, 35.0), 2)] {
                let p = shown.xf.inverse() * Point::from(at);
                let pixel = pixels.get_pixel(p.x as u32, p.y as u32).0;
                assert!((0..3).all(|c| (pixel[c] > 150) == (c == channel)), "tag {tag} at {at:?}: {pixel:?}");
            }
        }
    }
}
