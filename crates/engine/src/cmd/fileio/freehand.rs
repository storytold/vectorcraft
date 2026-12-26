//! FreeHand drawings (`.fh*`, and FreeHand templates `.ft*`): pages, layers, paths, text and
//! placed images from `vectorcraft-freehand`, mapped to editable VectorCraft art. The file is
//! never written back.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hasher as _};
use std::rc::Rc;
use std::sync::Arc;

use kurbo::{Affine, BezPath, Point, Rect, Vec2};
use vectorcraft_color::{Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::appearance::{Appearance, AppearanceItem, ArrowAlign, Arrowhead, CustomArrowhead, Dash, FillLayer, StrokeLayer};
use vectorcraft_doc::geom::{FillRule, PathData, shapes};
use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
use vectorcraft_doc::text::{CHAR_SPACING, CharStyle, INLINE_MAX_SCALE, InlineArt, MAX_AKI, TextKind, TextObject, TextRun};
use vectorcraft_doc::{Artboard, Document, ImageObject, Knockout, LayerColor, MAX_DEPTH, Node, NodeKind, Symbol};
use vectorcraft_freehand::{self as fh, Fill, Item, Path as FhPath, Rgba, Stroke};

use super::load::{err, header_layout, is_raster_image, raster_image_shared};
use super::{psdread, tgaread};
use crate::Result;
use crate::cmd::links::{kept_unread, readable_and_kept};

/// Bytes the images of one drawing may take together, decoded as RGBA. A small file can name
/// many highly compressed images.
const IMAGE_BYTES: u64 = 2 * vectorcraft_doc::MAX_RASTER_ALLOC;

/// Maximum width and horizontal offset of inline art, in multiples of the type size.
const INLINE_MAX_HORIZONTAL_SCALE: f64 = 1000.0;

pub(super) fn import(bytes: &[u8]) -> Result<(Document, Vec<String>)> {
    let drawn = fh::read(bytes, fh::Limits::default()).map_err(|e| err(e.to_string()))?;
    let mut b = Builder::new(Document::new(612.0, 792.0));
    b.document(&drawn);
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
    /// What is left of [`IMAGE_BYTES`].
    image_bytes: u64,
    /// Placed images and shapes in text left out so far.
    art_lost: usize,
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
}

/// Hashes the full debug text of a shape, with image files represented by size and address.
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

/// A decoded image file, or why it was left out.
type StoreResult = std::result::Result<Stored, &'static str>;

/// A decoded image file.
#[derive(Clone)]
struct Stored {
    key: String,
    width: u32,
    height: u32,
    /// From the picture as it is shown to the picture as the file stores it, both in a unit square.
    turn: Affine,
    /// Whether the file is black-and-white or gray, so that the drawing can give it a color.
    gray: bool,
}

impl Builder {
    fn new(doc: Document) -> Self {
        Self {
            doc,
            warnings: Vec::new(),
            layer: 0,
            images: HashMap::new(),
            image_bytes: IMAGE_BYTES,
            art_lost: 0,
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
        self.doc.layers = drawn
            .layers
            .iter()
            .map(|layer| {
                let kids = layer.items.iter().filter_map(|item| self.item(item)).collect();
                self.layer_node(&layer.name, kids, layer.visible, layer.locked)
            })
            .collect();
        if self.doc.layers.is_empty() {
            let empty = self.layer_node("Layer 1", Vec::new(), true, false);
            self.doc.layers.push(empty);
        }
        if unblend_deep(&mut self.doc.layers, 1) {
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
        match item {
            Item::Group(kids) => {
                let children: Vec<_> = kids.iter().filter_map(|k| self.item(k)).collect();
                Some(Arc::new(Node::new(self.doc.alloc_id(), NodeKind::Group { children, clip: false })))
            }
            Item::ClipGroup { clip, children } => {
                let lost = self.art_lost;
                let mut nodes = Vec::new();
                nodes.push(self.path_node(clip, true, false));
                nodes.extend(children.iter().filter_map(|k| self.item(k)));
                if self.art_lost > lost && nodes.iter().all(|n| draws_nothing(n)) {
                    // The clip path shows its own paint when lost art leaves nothing to draw.
                    return Some(self.path_node(clip, false, true));
                }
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
            Item::Path(path) => Some(self.path_node(path, false, true)),
            Item::Text(text) => self.text(text),
            Item::Image(image) => self.image(image),
        }
    }

    /// A placed image, embedded, or a warning that says why it was left out.
    fn image(&mut self, image: &fh::Image) -> Option<Arc<Node>> {
        let node = self.image_node(image);
        node.map_err(|why| {
            self.art_lost += 1;
            self.warn(why);
        })
        .ok()
    }

    fn image_node(&mut self, image: &fh::Image) -> std::result::Result<Arc<Node>, &'static str> {
        // From a unit square to the parallelogram the file places the picture in. This is checked
        // first, so an image outside is not stored and takes nothing from the allowance.
        let place = Affine::new([image.right[0], image.right[1], image.down[0], image.down[1], image.origin[0], image.origin[1]]);
        if !in_drawing_area(place) {
            return Err("a placed image outside the drawing area was left out");
        }
        // Instances of one image file share the stored image, which is decoded once.
        let file = image.file.as_ptr() as usize;
        let Stored { key, width, height, turn, gray } = match self.images.get(&file) {
            Some((_, stored)) => stored.clone(),
            None => {
                let stored = self.store(&image.file);
                self.images.insert(file, (Arc::clone(&image.file), stored.clone()));
                stored
            }
        }?;
        // The pixel grid fills that parallelogram.
        let (w, h) = (f64::from(width.max(1)), f64::from(height.max(1)));
        let xf = place * turn * Affine::scale_non_uniform(1.0 / w, 1.0 / h);
        if gray && image.color.is_some_and(|c| c.r > 0.0 || c.g > 0.0 || c.b > 0.0) {
            self.warn("the color of a black-and-white or gray image was left off");
        }
        let object = ImageObject { key, width, height, xf, link: None, placement: Default::default(), pixels: None };
        Ok(Arc::new(Node::new(self.doc.alloc_id(), NodeKind::Image(Box::new(object)))))
    }

    /// `file` decoded into the document's images, within what is left of [`IMAGE_BYTES`].
    fn store(&mut self, file: &Arc<Vec<u8>>) -> StoreResult {
        const PAST_LIMIT: &str = "placed images past the safety limit were left out";
        const DAMAGED: &str = "a placed image that is damaged or in a format that could not be read was left out";
        // A header can declare sides whose product does not fit.
        let rgba = |w: u32, h: u32| (u64::from(w) * u64::from(h)).saturating_mul(4);
        let left = self.image_bytes;
        // A GIF's first frame can be larger than the screen its header gives, and is decoded whole.
        let frame = gif_first_frame(file).map_or(0, |(w, h)| rgba(w, h));
        let known = header_layout(file).map(|(_, w, h, _)| rgba(w, h).max(frame));
        let declared = known.or_else(|| psdread::size(file).or_else(|| tgaread::size(file)).map(|(w, h)| rgba(w, h)));
        if left == 0 || declared.is_some_and(|bytes| bytes > left) {
            return Err(PAST_LIMIT);
        }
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
            (Err(_), Some(bytes)) if bytes > vectorcraft_doc::MAX_RASTER_ALLOC => 0,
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
        let r = read.map_err(|_| DAMAGED)?;
        // What the picture leaves out of its file, as Place says it.
        if let Some(note) = &r.note {
            self.warn(note);
        }
        self.doc.images.entry(r.key.clone()).or_insert(r.blob);
        Ok(Stored { key: r.key, width: r.width, height: r.height, turn: stored_turn(file), gray: is_gray(file) })
    }

    fn path_node(&mut self, path: &FhPath, clipping: bool, painted: bool) -> Arc<Node> {
        let rule = if path.even_odd { FillRule::EvenOdd } else { FillRule::NonZero };
        let data = path_data(path);
        let mut n = Node::new(self.doc.alloc_id(), NodeKind::Path { path: data.clone(), rule, live: None, clipping, guide: false });
        if painted {
            n.appearance = self.appearance(path, data.bounds()).into();
        }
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
        }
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
            self.art_lost += 1;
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
                let name = format!("Text shape {}", self.doc.symbols.len() + 1);
                self.doc.symbols.push(Symbol { name: name.clone(), art: drawn.node.clone(), dynamic: false });
                name
            })
            .clone();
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
        let mut nodes: Vec<_> = shape.items.iter().filter_map(|item| self.item(item)).collect();
        if unblend_deep(&mut nodes, 1) {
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
        Some(ShapeArt { node: art, bounds, symbol: OnceCell::new() })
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

/// Put the shapes in the lines of text of `doc`, a FreeHand drawing just read, back on the baseline
/// after its fonts were loaded.
pub(super) fn seat_shapes(doc: &mut Document) {
    for layer in &mut doc.layers {
        crate::session::each_text_where(layer, &mut |text| text.runs.iter().any(|run| run.inline.is_some()), &mut |text| {
            text.runs.iter_mut().for_each(seat_shape);
        });
    }
}

/// Put the shape that `run` of a FreeHand drawing holds, if any, back on the baseline after the run
/// got another font.
pub(crate) fn seat_shape(run: &mut TextRun) {
    if let Some(art) = &mut run.inline {
        seat(art, &run.style);
    }
}

/// The warning for the blends that [`unblend_deep`] takes apart.
const UNBLENDED: &str = "blends nested too deep were drawn without their steps";

/// Put the objects of a blend in `nodes` (each `depth` deep) in its place when they reach past
/// [`MAX_DEPTH`]. That gives them back the level the blend takes, so that the depth limit
/// ([`Document::limit_depth`]) merges no more than it would without the blend. Returns whether
/// there was such a blend.
fn unblend_deep(nodes: &mut Vec<Arc<Node>>, depth: usize) -> bool {
    let mut found = false;
    let mut kept = Vec::with_capacity(nodes.len());
    for mut n in std::mem::take(nodes) {
        if let NodeKind::Blend { children, .. } = &n.kind
            && depth + levels(&n) > MAX_DEPTH + 1
        {
            kept.extend(children.iter().cloned());
            found = true;
            continue;
        }
        if n.children().is_some()
            && let Some(children) = Arc::make_mut(&mut n).children_mut()
        {
            found |= unblend_deep(children, depth + 1);
        }
        kept.push(n);
    }
    *nodes = kept;
    found
}

/// How many levels of objects `n` has: 1 without objects in it.
fn levels(n: &Node) -> usize {
    1 + n.children().into_iter().flatten().map(|n| levels(n)).max().unwrap_or(0)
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

/// Whether the picture's header says it is black-and-white or gray, or gives it a palette of grays.
fn is_gray(file: &[u8]) -> bool {
    use craft_image_codecs::RasterColorType as T;
    if psdread::is_psd(file) {
        return psdread::is_gray(file);
    }
    let Some(info) = craft_image_codecs::inspect_raster(file).ok().flatten() else { return false };
    match info.palette {
        Some(palette) if !palette.is_empty() => palette.iter().all(|[r, g, b]| r == g && g == b),
        _ if info.color_type == T::Indexed => tiff_color_map_is_gray(file).unwrap_or(false),
        _ => matches!(info.color_type, T::Bitmap | T::Gray | T::GrayAlpha),
    }
}

/// Whether every entry of a TIFF's ColorMap is a gray, on the page that is shown. `None` when it
/// has no ColorMap that can be read.
fn tiff_color_map_is_gray(file: &[u8]) -> Option<bool> {
    use tiff::tags::{IfdPointer, Tag};
    let info = craft_image_codecs::tiff_info(file).ok()?;
    let page = info.pages.get(info.default_page()?)?;
    let mut decoder = tiff::decoder::Decoder::new(std::io::Cursor::new(file)).ok()?;
    let directory = decoder.read_directory(IfdPointer(page.ifd_offset)).ok()?;
    // Three values for each index of at most 16 bits; a longer map is not read.
    let values = directory.get(Tag::ColorMap)?.count();
    if values == 0 || !values.is_multiple_of(3) || values > 3 << 16 {
        return None;
    }
    // All the reds, then the greens, then the blues.
    let map = decoder.read_directory_tags(&directory).find_tag_unsigned_vec::<u16>(Tag::ColorMap).ok()??;
    let (reds, others) = map.split_at_checked(map.len() / 3)?;
    let (greens, blues) = others.split_at_checked(reds.len())?;
    Some(reds == greens && greens == blues)
}

/// The family and style of the font a FreeHand file names `name`, in the style `requested`.
pub(crate) fn freehand_font(name: &str, requested: &str) -> (String, String) {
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
    use super::*;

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
            let text = fh::Text { x: 0.0, y: 0.0, width: 0.0, height: 0.0, axes: [1.0, 0.0, 0.0, 1.0], runs, path: None };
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

    /// The state of a drawing opened before the installed fonts were read: its type has the name the
    /// file gives the font, and its shapes stand where another font puts them. `measured`: whether the
    /// shapes have their bounds, which they do not in a recovered document.
    #[test]
    fn shapes_in_text_are_on_the_baseline_once_the_font_is_found() {
        use crate::session::each_text_where;
        use vectorcraft_freehand::synth::{ShapeDamage, shapes_in_text_of};

        const MONO: &str = "JetBrainsMono-Regular";
        for measured in [true, false] {
            let (mut doc, _) = import(&shapes_in_text_of(MONO, 9, false, ShapeDamage::None)).unwrap();
            doc.unresolved_fonts.insert((MONO.into(), "Regular".into()));
            each_text_where(&mut doc.layers[0], &mut |_| true, &mut |text| {
                for run in &mut text.runs {
                    (run.style.font_family, run.style.font_style) = (MONO.into(), "Regular".into());
                    if let Some(art) = &mut run.inline {
                        art.baseline_shift += 3.0;
                        art.bounds = art.bounds.filter(|_| measured);
                    }
                }
            });
            assert!(crate::Session::resolve_fonts_if_read(&mut doc));
            let mut bottoms = Vec::new();
            each_text_where(&mut doc.layers[0], &mut |_| true, &mut |text| {
                assert_eq!(text.runs[0].style.font_family, "JetBrains Mono");
                let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text);
                bottoms.extend(laid.inlines.iter().map(|art| text.xf.transform_rect_bbox(art.bounds).y1));
            });
            assert!(bottoms.len() == 2 && bottoms.iter().all(|y| (y - 116.0).abs() < 0.01), "{measured}: {bottoms:?}");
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
        let text = fh::Text { x: 0.0, y: 0.0, width, height, axes: [1.0, 0.0, 0.0, 1.0], runs, path: None };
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
        fh::Image { origin: [10.0, 20.0], right: [30.0, 0.0], down: [0.0, 20.0], color: None, file: Arc::new(file.to_vec()) }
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
            assert_eq!(Arc::ptr_eq(&blob.bytes, &picture.file), shared, "{name}");
            assert_eq!(blob.mime, "image/png", "{name}");
        }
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
        // The path beside the image has no paint, so it does not count as art.
        let unpainted = FhPath { fill: Fill::None, ..square(red) };
        let art = |file: &[u8]| Item::Group(vec![Item::Image(placed(file)), Item::Path(unpainted.clone())]);
        let filled = |file: &[u8]| Item::ClipGroup { clip: square(red), children: vec![art(file)] };
        let mut builder = Builder::new(Document::new(100.0, 80.0));

        let node = builder.item(&filled(b"not an image file")).unwrap();
        assert!(matches!(node.kind, NodeKind::Path { clipping: false, .. }), "{:?}", node.kind);
        let [AppearanceItem::Fill(fill)] = node.appearance.items.as_slice() else { panic!("{:?}", node.appearance) };
        assert_eq!(fill.paint, Paint::solid(color(red)));
        assert_eq!(builder.warnings, ["a placed image that is damaged or in a format that could not be read was left out"]);

        let node = builder.item(&filled(&png([0, 0, 255]))).unwrap();
        let NodeKind::Group { children, clip: true } = &node.kind else { panic!("{:?}", node.kind) };
        let [shape, _] = children.as_slice() else { panic!("{children:?}") };
        assert!(shape.appearance.items.is_empty(), "the image takes the place of the fill");
        assert_eq!(builder.warnings.len(), 1);
    }

    #[test]
    fn a_clip_path_keeps_its_fill_when_its_only_child_loses_its_text_shape() {
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        let shape = Arc::new(fh::TextShape { items: vec![Item::Path(inline_square(0.0))], width: 10.0, height: 0.05 });
        let run = fh::TextRun { text: "\u{FFFC}".into(), font: String::new(), size: 20.0, color: red, shape: Some(shape) };
        let text = fh::Text { x: 0.0, y: 0.0, width: 0.0, height: 0.0, axes: [1.0, 0.0, 0.0, 1.0], runs: vec![run], path: None };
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
            let own = [matches!(n.kind, NodeKind::Blend { .. }), matches!(n.kind, NodeKind::Compound { .. }) && !draws_nothing(n)];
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

    #[test]
    fn an_unpainted_blend_beside_a_lost_image_leaves_the_shapes_fill() {
        let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        let filled = |fill: Fill| {
            let end = || Item::Path(FhPath { fill: fill.clone(), ..square(red) });
            let blend = Item::Blend { ends: Box::new([end(), end()]), steps: 2 };
            Item::ClipGroup { clip: square(red), children: vec![Item::Image(placed(b"not an image file")), blend] }
        };
        let mut builder = Builder::new(Document::new(100.0, 80.0));
        let node = builder.item(&filled(Fill::None)).unwrap();
        assert!(matches!(node.kind, NodeKind::Path { .. }), "{:?}", node.kind);
        let node = builder.item(&filled(Fill::Solid(red))).unwrap();
        assert!(matches!(node.kind, NodeKind::Group { clip: true, .. }), "{:?}", node.kind);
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

    #[test]
    fn pictures_no_signature_probe_sizes_stop_at_the_allowance() {
        // A gray Targa file of 4 by 2 pixels.
        let targa = [[0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 2, 0, 8, 0].as_slice(), &[90; 8]].concat();
        // A Pixar picture of 4 by 2 pixels in one tile, which holds no data.
        let mut pixar = vec![0; 520];
        pixar[..2].copy_from_slice(&[0x80, 0xe8]);
        for (at, value) in [(416, 2), (418, 4), (420, 2), (422, 4), (424, 14)] {
            pixar[at] = value;
        }
        // One decoded before its size is known counts even when it is then left out. A Targa file has
        // no signature, and is told by its header.
        for (name, file, sides, spent) in [("psd", psd(1, &[]), None, 0), ("targa", targa, Some((4, 2)), 0), ("pixar", pixar, None, 31)] {
            assert_eq!(header_layout(&file).map(|(_, w, h, _)| (w, h)), sides, "{name}");
            for (allowance, kept, left) in [(31, false, 31 - spent), (32, true, 0), (40, true, 8)] {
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

    #[test]
    fn a_color_on_a_gray_picture_is_named_in_a_warning() {
        let gray = encoded(image::GrayImage::from_pixel(4, 2, image::Luma([90])).into(), image::ImageFormat::Png);
        let palette = |palette: &[[u8; 3]]| craft_image_codecs::encode_bmp_indexed(4, 2, &[0, 1, 0, 1, 1, 0, 1, 0], palette).unwrap();
        let gray_palette = palette(&[[40; 3], [90; 3], [200; 3]]);
        let two_colors = palette(&[[200, 0, 0], [0, 0, 200]]);
        let (grays, colors) = (color_map([40; 3], [90; 3]), color_map([200, 0, 0], [0, 0, 200]));
        let bytes = |map: &[u16]| map.iter().map(|v| v.to_be_bytes()[0]).collect::<Vec<_>>();
        let red = Some(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
        let black = Some(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 });
        for (file, color, warned) in [
            (&gray, red, true),
            (&gray, black, false),
            (&gray, None, false),
            (&gray_palette, red, true),
            (&two_colors, red, false),
            (&png([200, 10, 10]), red, false),
            (&tiff_with_map(&grays), red, true),
            (&tiff_with_map(&colors), red, false),
            (&psd(1, &[]), red, true),
            (&psd(2, &bytes(&grays)), red, true),
            (&psd(2, &bytes(&colors)), red, false),
        ] {
            let mut builder = Builder::new(Document::new(100.0, 80.0));
            assert!(builder.image(&fh::Image { color, ..placed(file) }).is_some());
            let warnings = if warned { vec!["the color of a black-and-white or gray image was left off"] } else { vec![] };
            assert_eq!(builder.warnings, warnings, "{color:?}");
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
