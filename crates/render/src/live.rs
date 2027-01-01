//! Live objects in the renderer.
//!
//! Blends and envelopes are evaluated by `vectorcraft_doc::live` (through
//! `vectorcraft_effects::expand_live`, as the exporters do) and the resulting objects cached by
//! `Arc` identity of the live node and by the inputs from outside it that [`resources_key`] hashes:
//! the symbols, patterns and placed files it shows, the fonts for type, the plug-ins for plug-in
//! effects, and the color settings (so the steps keep
//! stable `Arc`s and hit the geometry cache frame after frame, and editing a symbol redraws an
//! envelope around an instance of it). What the walk behind that key found is kept with the node
//! and with the document's symbols and patterns as the walk read them ([`Walk`]). A later frame
//! makes the key from what was kept while the node and the document's symbols and patterns stay
//! the same. A walk that found a placed file, or an image whose own fills or strokes follow its
//! pixels, is not kept.
//! Gradient meshes are tessellated into many small solid-colour quads (vello
//! has no mesh shading), with the density chosen from the on-screen patch size; each quad is
//! grown by half a device pixel along its edges so neighbours overlap and no antialiasing seams
//! show. The quads are made again when the color settings change.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Weak};

use craft_geom::{Affine, BezPath, Point, Vec2};
use vectorcraft_doc::live::{GradientMesh, MeshQuad};
use vectorcraft_doc::placed_document::ReadDocument;
use vectorcraft_doc::swatches::{node_paints, override_paints};
use vectorcraft_doc::{Document, Node, NodeKind, SymbolBoxes};
use vello_cpu::RenderContext;
use vello_cpu::peniko;

use crate::blobs::{plain_image, shape_masked_image, white_shape_mask};
use crate::effects::Sides;
use crate::effects::stroke::{note_lobe_fallback, with_lobe_fallback};
use crate::fx::DocInputs;
use crate::lru::{self, FrameCache};
use crate::node_checks::{HeldThreeD, ThreeDDefinitions, drawn_through_art, has_three_d};
use crate::proof::Separation;
use crate::{Frame, Renderer};

type Expanded = Arc<Vec<Arc<Node>>>;
type Quads = Arc<Vec<MeshQuad>>;
/// An evaluation's [`resources_key`], with the frame's [`DocInputs`] and weak references to the
/// reads of the placed files shown. While they are kept, no other value takes an address the key
/// hashed: the [`DocInputs`] hold the symbol and pattern art and the color settings weakly.
pub(crate) type Found = (u64, Arc<DocInputs>, Vec<Weak<ReadDocument>>);
/// A mesh node, its quads, and the [`DocInputs`] whose color settings colored them.
type MeshEntry = (Arc<Node>, Quads, Arc<DocInputs>);
/// A node, held weakly (the reference keeps its allocation, so no other node gets its address),
/// what the walk of [`resources_key`] found in it, and the frame's [`DocInputs`] the walk read
/// the symbols and patterns of.
type Walk = (Weak<Node>, Walked, Arc<DocInputs>);
/// Art in its own colors, that art on the visible plates, and what they depend on.
/// The [`DocInputs`] are those whose symbols and patterns told which objects in the art are drawn
/// through 3D art, when it shows any ([`HeldThreeD::reads_definitions`]).
type Separated = (Arc<Node>, Arc<Node>, Arc<Separation>, Option<Arc<DocInputs>>);
/// A piece of a mesh-warped image, a scale step, and the sides it stops at
/// ([`Renderer::widened_piece`]).
type WidenedKey = (usize, usize, Option<Sides>);
/// The images of a knockout group, held weakly (the reference keeps their allocation, so no other
/// images get its address, but their pieces and outlines are freed when [`LiveCache::warp_images`]
/// drops them), and the sides each of their pieces stops at.
type WarpEdges = (Weak<WarpImages>, Arc<Vec<Sides>>);

/// The pieces of mesh-warped images in a knockout group ([`Renderer::warp_images`]).
pub(crate) struct WarpImages {
    pieces: Vec<Arc<Node>>,
    /// The image each piece is cut from ([`crate::effects::warp_piece_images`]).
    pub(crate) image_of: Vec<Option<usize>>,
    /// The area that the pieces of each image show together ([`crate::effects::warp_pieces_outline`]).
    pub(crate) outlines: Vec<BezPath>,
    /// The area that the pieces of each image knock out together, their whole triangles, where that is
    /// more than they show: the frame of the image cuts one of them.
    shapes: Vec<Option<BezPath>>,
}

impl WarpImages {
    pub(crate) fn new(pieces: Vec<Arc<Node>>) -> Self {
        let image_of = crate::effects::warp_piece_images(&pieces);
        let mut images: Vec<Vec<&Arc<Node>>> = vec![vec![]; image_of.iter().flatten().max().map_or(0, |last| last + 1)];
        for (c, image) in pieces.iter().zip(&image_of) {
            if let Some(image) = image.and_then(|i| images.get_mut(i)) {
                image.push(c);
            }
        }
        let (outlines, shapes) = images
            .into_iter()
            .map(|image| {
                let shown: Vec<(&Node, bool)> = image.into_iter().map(|c| (&**c, fills_triangle(c))).collect();
                let cut = shown.iter().any(|(_, whole)| !whole);
                let shape = cut.then(|| crate::effects::warp_pieces_outline(shown.iter().map(|(c, _)| (*c, true))));
                (crate::effects::warp_pieces_outline(shown), shape)
            })
            .unzip();
        Self { pieces, image_of, outlines, shapes }
    }

    /// The area that the pieces of image `image` knock out together.
    pub(crate) fn shape(&self, image: usize) -> Option<&BezPath> {
        self.shapes.get(image)?.as_ref().or_else(|| self.outlines.get(image))
    }

    fn bytes(&self) -> usize {
        self.outlines.iter().chain(self.shapes.iter().flatten()).map(lru::path_bytes).sum::<usize>()
            + self.pieces.iter().map(|c| lru::node_bytes(c)).sum::<usize>()
    }
}

/// How many device pixels a piece of a mesh-warped image is spread past its triangle: a pixel's
/// diagonal, so a piece that touches a pixel fills it however the view is turned.
const SPREAD: f64 = std::f64::consts::SQRT_2;

/// The scale step of `f`'s view for the pieces of mesh-warped images, a quarter of a doubling each,
/// and the points that at least one device pixel covers at it. `None` for a view that shows nothing.
fn pixel_step(f: &Frame) -> Option<(usize, f64)> {
    let scale = f.view.determinant().abs() / vectorcraft_doc::image_quad::max_stretch(f.view);
    if !(scale.is_finite() && scale > 0.0) {
        return None;
    }
    let step = (scale.log2() * 4.0).floor().clamp(-256.0, 256.0);
    Some(((step + 256.0) as usize, (-step / 4.0).exp2()))
}

/// The furthest that [`Renderer::widened_piece`] makes a piece of a mesh-warped image reach past its
/// triangle in frame `f`, in points.
pub(crate) fn warp_run_spread(f: &Frame) -> f64 {
    pixel_step(f).map_or(0.0, |(_, pixel)| SPREAD * pixel)
}

/// Is piece `c` of a mesh-warped image nothing but its image painted into its triangle, by a clip
/// group or by a white opacity mask, at full opacity in Normal mode?
pub(crate) fn painted_straight(c: &Node) -> bool {
    let Some(image) = c.warp_piece_image() else { return false };
    let NodeKind::Image(im) = &image.kind else { return false };
    match (c.extras().mask.as_deref(), c.children().map(Vec::as_slice)) {
        (Some(m), None) => white_shape_mask(m) && shape_masked_image(c, im, None),
        (None, Some([_, _])) => {
            let plain = c.visible && c.has_default_transparency() && c.appearance.items.is_empty() && c.appearance.effects.is_empty();
            plain && plain_image(image, im, None)
        }
        _ => false,
    }
}

/// Is the image of piece `c` of a mesh-warped image ([`painted_straight`]) painted into its whole
/// triangle where that reaches past the image's frame? It is drawn alone as [`plain_image`] and
/// [`shape_masked_image`] say: otherwise the frame cuts it.
fn fills_triangle(c: &Node) -> bool {
    let (Some(image), Some(triangle)) = (c.warp_piece_image(), c.knockout_outline().and_then(|o| o.path_data())) else { return false };
    let NodeKind::Image(im) = &image.kind else { return false };
    let triangle = triangle.to_bezpath();
    if c.extras().mask.is_some() { shape_masked_image(c, im, Some(&triangle)) } else { plain_image(image, im, Some(&triangle)) }
}

/// Pieces of mesh-warped images as a file holds them so that they draw as on the canvas: those of
/// one image that follow each other in a group that `outlines` of that image clips.
pub struct JoinedPieces {
    /// For each piece, its image (an index into [`Self::outlines`]) and the piece reaching past its
    /// triangle. `None` for a piece drawn on its own.
    pub pieces: Vec<Option<(usize, Node)>>,
    /// The area that the pieces of each image show together.
    pub outlines: Vec<BezPath>,
}

/// The pieces of mesh-warped images `pieces`, a group's members in paint order, each reaching
/// `reach` points past its triangle ([`crate::effects::spread_warp_piece`]). An image is joined only
/// when each of its pieces, clipped by its shape alone, paints that shape whole: pieces that opacity
/// masks cut and those of an image whose pixels are small beside `reach` stop at the image's frame,
/// and an outline over them would draw the image's outer edge too light. A piece the warp squeezed
/// to a line stays with the pieces around it, unless other art was added to it, which the outline
/// would cut. A hidden piece is no part of the outline.
pub fn joined_warp_pieces(pieces: &[Arc<Node>], reach: f64) -> JoinedPieces {
    let WarpImages { pieces: shown, image_of, outlines, .. } = WarpImages::new(pieces.iter().filter(|c| c.visible).cloned().collect());
    let within = crate::effects::warp_pieces_edge_over(&shown, &image_of, reach);
    let mut whole = vec![true; outlines.len()];
    let mut before = None;
    let mut joined: Vec<Option<(usize, Node)>> = Vec::with_capacity(shown.len());
    for ((c, image), within) in shown.iter().zip(&image_of).zip(within) {
        if painted_straight(c) && crate::effects::collapsed_warp_piece(c) {
            joined.push(before.map(|image| (image, Node::clone(c))));
            continue;
        }
        let wide = image.filter(|_| painted_straight(c)).zip(crate::effects::spread_warp_piece(c, reach, within));
        if let Some((image, wide)) = &wide
            && !fills_triangle(wide)
            && let Some(whole) = whole.get_mut(*image)
        {
            *whole = false;
        }
        before = wide.as_ref().map(|(image, _)| *image);
        joined.push(wide);
    }
    let mut joined = joined.into_iter().map(|piece| piece.filter(|(image, _)| whole.get(*image).is_some_and(|whole| *whole)));
    let pieces = pieces.iter().map(|c| if c.visible { joined.next().flatten() } else { None }).collect();
    JoinedPieces { pieces, outlines }
}

/// Per-renderer cache of evaluated live objects: (live node, its evaluation, [`Found`], whether a
/// trimmed stroke fell back to keeping its lobes), a
/// [`MeshEntry`] per mesh node and subdivision level, and a [`Walk`] per node whose key
/// [`Renderer::live_found`] found without finding a placed file or an image whose own fills or
/// strokes follow its pixels.
pub(crate) struct LiveCache {
    pub(crate) expanded: FrameCache<usize, (Arc<Node>, Expanded, Found, bool)>,
    meshes: FrameCache<(usize, usize, bool), MeshEntry>,
    walks: FrameCache<usize, Walk>,
    /// A distorted image's art by node and scale step ([`Renderer::distorted_art`]).
    distorted: FrameCache<(usize, usize), (Arc<Node>, Arc<Node>)>,
    /// The 3D effects held in the objects [`Renderer::separates_art`] looked into.
    three_d: FrameCache<usize, (Weak<Node>, Arc<HeldThreeD>)>,
    /// Art in its own colors, and that art on the visible plates ([`Renderer::separated_arts`]).
    separated: FrameCache<usize, Separated>,
    /// The frame (`stamp`) and document (address) that [`Renderer::separation`] last read the images
    /// of, and their hash.
    pub(crate) images: Option<((u64, usize), u64)>,
    /// The wider piece drawn for each piece of a mesh-warped image, by node, scale step and the
    /// sides it stops at ([`Renderer::widened_piece`]).
    pub(crate) widened: FrameCache<WidenedKey, (Arc<Node>, Arc<Node>)>,
    /// The mesh-warped images of knockout groups, by the first piece in each group
    /// ([`Renderer::warp_images`]).
    pub(crate) warp_images: FrameCache<usize, Arc<WarpImages>>,
    /// The sides those images' pieces stop at, by the first piece in the group and scale step
    /// ([`Renderer::warp_edges`]).
    pub(crate) warp_edges: FrameCache<(usize, usize), WarpEdges>,
    /// How many live objects [`Renderer::live_expanded`] evaluated and how many meshes
    /// [`Renderer::mesh_quads`] tessellated.
    #[cfg(test)]
    pub(crate) evaluated: usize,
    /// How many walks [`Renderer::live_found`] made.
    #[cfg(test)]
    pub(crate) walked: usize,
}

impl Default for LiveCache {
    fn default() -> Self {
        Self {
            expanded: FrameCache::new(lru::made_budget(lru::LIVE_BUDGET), 256),
            meshes: FrameCache::new(lru::MESH_BUDGET, 256),
            walks: FrameCache::new(lru::WALK_BUDGET, 256),
            distorted: FrameCache::new(lru::made_budget(lru::LIVE_BUDGET), 256),
            three_d: FrameCache::new(lru::WALK_BUDGET, 256),
            separated: FrameCache::new(lru::made_budget(lru::LIVE_BUDGET), 256),
            images: None,
            widened: FrameCache::new(lru::made_budget(lru::LIVE_BUDGET), 256),
            warp_images: FrameCache::new(lru::made_budget(lru::LIVE_BUDGET), 8),
            warp_edges: FrameCache::new(lru::made_budget(lru::LIVE_BUDGET), 8),
            #[cfg(test)]
            evaluated: 0,
            #[cfg(test)]
            walked: 0,
        }
    }
}

impl LiveCache {
    /// Drop all kept evaluations.
    pub(crate) fn clear(&mut self) {
        self.expanded.clear();
        self.meshes.clear();
        self.walks.clear();
        self.distorted.clear();
        self.three_d.clear();
        self.separated.clear();
        self.widened.clear();
        self.warp_images.clear();
        self.warp_edges.clear();
    }

    /// End of frame `stamp` (see [`FrameCache::sweep`] and [`FrameCache::sweep_late`]).
    pub(crate) fn sweep(&mut self, stamp: u64) {
        self.expanded.sweep_late(stamp);
        self.meshes.sweep(stamp);
        self.walks.sweep(stamp);
        self.distorted.sweep(stamp);
        self.three_d.sweep(stamp);
        self.separated.sweep(stamp);
        self.widened.sweep(stamp);
        self.warp_images.sweep(stamp);
        self.warp_edges.sweep(stamp);
    }

    /// A cache whose evaluations take at most `budget` bytes.
    #[cfg(test)]
    pub(crate) fn with_budget(budget: usize) -> Self {
        Self { expanded: FrameCache::new(budget, 256), ..Default::default() }
    }
}

/// One level of evaluation of a live node (blend steps, envelope result with type outlined run by
/// run, mesh → flat pieces) without a document (symbol instances and pattern tiles in envelopes
/// stay as they are). Non-live nodes return themselves.
pub fn expand_live(n: &Node) -> Vec<Node> {
    crate::effects::expand_live(None, n)
}

/// What the evaluation of `n` (a live node, or an object whose effect art the renderer keeps with
/// its inputs, see [`Renderer::live_found`]) reads from the document, placed files,
/// the fonts, the plug-ins and the color settings, hashed: the art of the symbols, the tilings of
/// the patterns, the reads of the placed files it shows and the document's pixels for the images
/// whose own fills or strokes follow them ([`hash_resources`]), the font
/// generation ([`vectorcraft_text::FontDb::generation`]) when it shows type or a placed file, the
/// plug-in revision ([`crate::effects::plugin_revision`]) and `names` (the hash of the document's
/// swatch and pattern names, [`DocInputs`]) when it shows an object with a plug-in effect or a
/// placed file (whose art is not walked and can have plug-in effects), since a
/// plug-in that paints its pieces ([`crate::effects::has_painted_plugin_effect`]) draws them only
/// while the swatches and patterns they name are in the document, and the color settings (`cms`,
/// their address). Art is hashed by the addresses of its `Arc`s, which copies of the document
/// share: a copy of the document has the same key. It also returns weak references to the reads
/// found, and what the walk found ([`Walked`]) when it found no placed file and no such image.
/// Symbols are found by name in `symbols`.
fn resources_key(symbols: &SymbolBoxes, cms: usize, names: u64, n: &Node) -> (u64, Vec<Weak<ReadDocument>>, Option<Walked>) {
    let mut h = DefaultHasher::new();
    let mut shown = Shown::default();
    hash_resources(symbols, [n], &mut shown, &mut h);
    let walked = Walked { hash: h.finish(), text: shown.text, plugins: shown.plugins };
    (walked.key(cms, names, symbols.document().raster_ppi().to_bits()), shown.reads, (!shown.placed && !shown.pixels).then_some(walked))
}

/// What [`hash_resources`] found in a node: the hash of what it walked, whether it found type or
/// a placed file, and whether it found an object with a visible plug-in effect or a placed file.
#[derive(Clone, Copy)]
struct Walked {
    hash: u64,
    text: bool,
    plugins: bool,
}

impl Walked {
    /// The [`resources_key`] of the node walked: the walk's hash, the layout inputs (fonts and
    /// hyphenation exceptions, [`vectorcraft_text::layout_inputs`]) when it found type or a placed
    /// file, the plug-in revision and the hash of the document's swatch and pattern
    /// names (`names`) when it found a plug-in effect or a placed file, the color settings `cms` and the document's
    /// raster resolution `raster_ppi`. Whether a plug-in paints its pieces depends on the plug-ins
    /// installed, so the names count for every plug-in effect.
    fn key(self, cms: usize, names: u64, raster_ppi: u64) -> u64 {
        let mut h = DefaultHasher::new();
        self.hash.hash(&mut h);
        if self.text {
            vectorcraft_text::layout_inputs().hash(&mut h);
        }
        if self.plugins {
            crate::effects::plugin_revision().hash(&mut h);
            names.hash(&mut h);
        }
        cms.hash(&mut h);
        raster_ppi.hash(&mut h);
        h.finish()
    }
}

/// What [`hash_resources`] has found so far.
#[derive(Default)]
struct Shown {
    /// The addresses of the pattern definitions and the symbol art walked.
    seen: Vec<usize>,
    /// Whether type or a placed file was found.
    text: bool,
    /// Whether a placed file was found.
    placed: bool,
    /// Whether an image whose own fills or strokes follow its pixels was found
    /// ([`crate::effects::follows_image_pixels`]): the document's pixels for it can change while
    /// the walk's symbols and patterns stay the same.
    pixels: bool,
    /// Whether an object with a visible plug-in effect, or a placed file, was found.
    plugins: bool,
    /// Weak references to the reads of the placed files found.
    reads: Vec<Weak<ReadDocument>>,
}

/// Hash into `h` what the evaluation of `art` reads from the document and from placed files: the
/// tilings ([`crate::pattern::hash_tiling`]) of the patterns in the paints of its objects
/// ([`node_paints`]) and in those dynamic symbol instances keep ([`override_paints`]), the address
/// of the art of each symbol that an instance, an inline graphic of type or a 3D effect
/// ([`mapped_symbols`]) shows with its 9-slice guides and natural size, and the address of the read
/// of each placed file that [`vectorcraft_doc::PlacedDocument::art_in`] shows (none before the file is read), what
/// the names of its resources start with, the mounted reads of its nested files, whether one of its
/// files could not be read ([`crate::placed_document::holds_unreadable`]), its brush scope, and
/// whether that art is the crossed box
/// ([`vectorcraft_doc::placed_document::Crossed`]), and the address of the document's pixels for each image whose
/// own fills or strokes follow them ([`crate::effects::follows_image_pixels`]). The work list starts
/// with the nodes in `art` and grows with the opacity-mask, pattern and symbol art they show. Each
/// pattern and each shared symbol art is walked once ([`first_seen`]). Placement metadata is hashed
/// for each symbol reference. `shown` records the type, placed files, reads, such images and plug-in
/// effects found, counting a placed file as one that can hold plug-in effects. Symbols are found by
/// name in `symbols`. Placed files are read again when the active color settings require it, then
/// their resources are mounted together ([`hash_placed_files`]).
fn hash_resources<'a>(symbols: &SymbolBoxes<'a>, art: impl IntoIterator<Item = &'a Node>, shown: &mut Shown, h: &mut DefaultHasher) {
    let doc = symbols.document();
    let mut todo: Vec<_> = art.into_iter().collect();
    let mut files = vec![];
    while let Some(node) = todo.pop() {
        node.walk(&mut |c| {
            shown.plugins |= crate::effects::has_plugin_effect(c);
            let runs = match &c.kind {
                NodeKind::Text(t) => t.runs.as_slice(),
                _ => &[],
            };
            for paint in node_paints(c).chain(override_paints(c)) {
                if let vectorcraft_color::Paint::Pattern { pattern, .. } = paint
                    && let Some(def) = doc.pattern(pattern)
                    && first_seen(&mut shown.seen, std::ptr::from_ref(def) as usize)
                {
                    crate::pattern::hash_tiling(def, h);
                    todo.extend(def.art.iter().map(|a| &**a));
                }
            }
            let instance = match &c.kind {
                NodeKind::SymbolInstance { symbol, .. } => Some(symbol.as_str()),
                _ => None,
            };
            let mapped = mapped_symbols(c);
            let inline = runs.iter().filter_map(|r| Some(r.inline.as_ref()?.symbol.as_str()));
            for symbol in instance.into_iter().chain(inline).chain(mapped.iter().map(String::as_str)) {
                let found = symbols.symbol(symbol);
                // Two names that share one art, of which one or the other has a symbol, show it in
                // different places.
                found.is_some().hash(h);
                if let Some(s) = found {
                    (Arc::as_ptr(&s.art) as usize).hash(h);
                    // Names that share the same art can place it differently.
                    doc.symbol_nine_slice(symbol).map(|g| [g.left, g.top, g.right, g.bottom].map(f64::to_bits)).hash(h);
                    doc.symbol_natural_xf(symbol).as_coeffs().map(f64::to_bits).hash(h);
                    if first_seen(&mut shown.seen, Arc::as_ptr(&s.art) as usize) {
                        todo.push(&s.art);
                    }
                }
            }
            match &c.kind {
                NodeKind::PlacedDocument(p) => files.push(&**p),
                NodeKind::Text(_) => shown.text = true,
                // The address of the pixels the document holds for the image, which Update Link
                // replaces under the same key ([`DocInputs`] holds them weakly).
                NodeKind::Image(im) if crate::effects::follows_image_pixels(c) => {
                    doc.images.get(&im.key).map(|b| Arc::as_ptr(&b.bytes) as usize).hash(h);
                    shown.pixels = true;
                }
                _ => {}
            }
            if let Some(m) = c.extras().mask.as_deref() {
                todo.push(&m.art);
            }
        });
    }
    hash_placed_files(symbols, &files, shown, h);
}

/// Hash the reads of the placed `files` for [`hash_resources`]. All of them are read again where the
/// color settings need it before their resources are mounted, so that they are mounted once.
fn hash_placed_files(symbols: &SymbolBoxes, files: &[&vectorcraft_doc::PlacedDocument], shown: &mut Shown, h: &mut DefaultHasher) {
    if files.is_empty() {
        return;
    }
    let doc = symbols.document();
    for p in files {
        // A prepared document draws the reads it holds.
        if !doc.prepared_placement(&p.key) {
            vectorcraft_doc::placed_document::read_in_active_colors(p, doc.images.get(&p.key));
        }
    }
    // The art is the crossed box instead in some Outline frames.
    vectorcraft_doc::placed_document::crossed().hash(h);
    let mounted = symbols.placed_resources();
    let effective = mounted.as_deref().unwrap_or(doc);
    for p in files {
        let (read, scoped_brushes) = p.art_read(Some(doc));
        read.as_ref().map(|r| (Arc::as_ptr(r) as usize, scoped_brushes)).hash(h);
        // Any file that its art holds, however deep, shows once it can be read.
        crate::placed_document::holds_unreadable(p).hash(h);
        shown.reads.extend(read.as_ref().map(Arc::downgrade));
        read.as_ref().map(|r| effective.placed_prefix_of(&p.key, r)).hash(h);
        for (key, read) in effective.nested_resource_reads(&p.key) {
            key.hash(h);
            read.as_ref().map(|r| Arc::as_ptr(r) as usize).hash(h);
            shown.reads.extend(read.as_ref().map(Arc::downgrade));
        }
    }
    // Their art, which is not walked, can hold type and plug-in effects.
    shown.text = true;
    shown.plugins = true;
    shown.placed = true;
}

/// Mount the resources for art that shows a placed document, refreshing placed-file reads for the
/// active color settings when requested.
pub(crate) fn placed_resources_for_art(symbols: &SymbolBoxes, a: &Node, refresh: bool) -> Option<Arc<vectorcraft_doc::Document>> {
    if crate::effects::shows_placed_document(symbols, a) {
        if refresh {
            refresh_placed_files(symbols, [a]);
        }
        symbols.placed_resources()
    } else {
        None
    }
}

/// Refresh the placed files shown by `art` for the active color settings before mounting their
/// resources once.
pub(crate) fn refresh_placed_files<'a>(symbols: &SymbolBoxes<'a>, art: impl IntoIterator<Item = &'a Node>) {
    if !vectorcraft_doc::placed_document::crossed() {
        hash_resources(symbols, art, &mut Shown::default(), &mut DefaultHasher::new());
    }
}

/// The symbols that the 3D effects of `n`, and of the type path of type `n`, map onto their faces.
pub(crate) fn mapped_symbols(n: &Node) -> Vec<String> {
    let mut names = crate::effects::graphic_symbols(n);
    if let NodeKind::Text(t) = &n.kind
        && let Some(paint) = t.type_path_paint.as_deref()
    {
        names.extend(crate::effects::appearance_graphic_symbols(paint));
    }
    names
}

/// Is `address` not in `seen` yet? It is added when it isn't.
fn first_seen(seen: &mut Vec<usize>, address: usize) -> bool {
    let first = !seen.contains(&address);
    if first {
        seen.push(address);
    }
    first
}

/// Subdivisions per patch for a patch about `size_px` device pixels across.
fn mesh_level(m: &GradientMesh, bounds_px: f64) -> usize {
    let per = bounds_px / (m.rows.max(m.cols).max(1) as f64);
    ((per / 5.0).ceil() as usize).clamp(2, 32)
}

/// The most pixels a gradient mesh is rasterized into at once ([`draw_mesh_raster`]); a larger
/// one is drawn quad by quad. The buffer is clipped to the frame; at 4 MP it holds at most 16 MB
/// of pixels per mesh and frame.
const MESH_RASTER_MAX_PIXELS: usize = 4 << 20;

/// The widest and tallest a gradient mesh's outline is in device pixels for [`draw_mesh_raster`]
/// to flatten it (about 16.7 million pixels, far past any buffer it fills).
const MESH_OUTLINE_MAX_EXTENT: f64 = (1u32 << 24) as f64;

/// Draw a tessellated gradient mesh as one image: its quads are filled into a pixel buffer of the
/// mesh's on-screen box by scanline (each pixel takes the quad its centre is in, so neighbouring
/// quads meet without seams or overlap, and is shaded between the quad's corner colours, so the
/// colour changes smoothly instead of in steps), and the buffer is drawn through the mesh's outline, which
/// antialiases the outer edge. The outline is grown by half a device pixel ([`grown_outline`]), as
/// the quads drawn one by one are: a page of meshes laid edge to edge would otherwise show the
/// background through each shared, antialiased edge. Drawing every quad as a path of its own costs a
/// path's setup per quad: a page of thousands of meshes made millions of them at print size (minutes), where this
/// costs about one write per covered pixel. → false (nothing drawn) when the box is too large for
/// one buffer, so the caller draws the quads. An image drawn is counted in the context of `r`.
fn draw_mesh_raster(r: &mut Renderer, ctx: &mut RenderContext, f: &Frame, m: &GradientMesh, quads: &[MeshQuad], alpha: f32) -> bool {
    let outline = m.outline().to_bezpath();
    let dev = f.view.transform_rect_bbox(craft_geom::Shape::bounding_box(&outline));
    // The outline is flattened whole in device pixels ([`grown_outline`]): one far past any
    // buffer would make more segments than memory holds, so the caller draws the quads.
    if ![dev.x0, dev.y0, dev.x1, dev.y1].iter().all(|v| v.is_finite())
        || dev.width() > MESH_OUTLINE_MAX_EXTENT
        || dev.height() > MESH_OUTLINE_MAX_EXTENT
    {
        return false;
    }
    let (cw, ch) = (f64::from(ctx.width()), f64::from(ctx.height()));
    let (x0, y0) = ((dev.x0.floor() - 2.0).max(0.0), (dev.y0.floor() - 2.0).max(0.0));
    let (x1, y1) = ((dev.x1.ceil() + 2.0).min(cw), (dev.y1.ceil() + 2.0).min(ch));
    if x1 <= x0 || y1 <= y0 {
        // Off the context: nothing to draw.
        return true;
    }
    let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
    if w * h > MESH_RASTER_MAX_PIXELS || w > usize::from(u16::MAX) || h > usize::from(u16::MAX) {
        return false;
    }
    let clear = vello_cpu::color::PremulRgba8 { r: 0, g: 0, b: 0, a: 0 };
    let mut px = vec![clear; w * h];
    let mut filled = vec![false; w * h];
    let to_buffer = Affine::translate((-x0, -y0)) * f.view;
    for q in quads {
        // A fully transparent corner still shades toward clear, so the edge fill below leaves it clear.
        let corners = q.corners.map(|(color, opacity)| {
            let c = if opacity > 0.0 { f.ink.color(&color, opacity * alpha).premultiply().to_rgba8() } else { clear };
            [c.r, c.g, c.b, c.a].map(f32::from)
        });
        fill_quad(&mut px, &mut filled, w, h, q.pts.map(|p| to_buffer * p), corners);
    }
    // Twice: the grown edge samples pixels up to about a pixel and a half out from the quads.
    let filled = spread_to_edges(&mut px, filled, w, h);
    spread_to_edges(&mut px, filled, w, h);
    let pm = Arc::new(vello_cpu::Pixmap::from_parts(px, w as u16, h as u16));
    ctx.set_transform(Affine::translate((x0, y0)));
    // The last paint set can leave one: that of a pattern, or of a gradient drawn as pixels.
    ctx.reset_paint_transform();
    ctx.set_paint(vello_cpu::Image { image: vello_cpu::ImageSource::Pixmap(pm), sampler: peniko::ImageSampler::default() });
    let grown = grown_outline(&(Affine::translate((-x0, -y0)) * f.view * outline), 0.5);
    ctx.fill_path(&grown);
    r.count_image(ctx, Affine::translate((x0, y0)), &grown);
    ctx.set_transform(Affine::IDENTITY);
    true
}

/// `path` (device pixels) flattened and each closed subpath moved out by `grow` along its edges'
/// normals (mitred, the mitre capped at twice `grow`), so one fill covers the outline and a band
/// around it once: filling the outline and stroking it as well would paint a translucent mesh's
/// edge twice, a darker line.
fn grown_outline(path: &BezPath, grow: f64) -> BezPath {
    let mut out = BezPath::new();
    for r in crate::thin::polygons(path.iter(), 0.1) {
        let (area, _) = crate::thin::measured(&r);
        crate::thin::push_grown(&mut out, &r, if area > 0.0 { 1.0 } else { -1.0 }, grow);
    }
    out
}

/// Fill the pixels of the `w`×`h` buffer whose centres are inside quad `p` (buffer pixels, even-odd
/// so a twisted quad is filled as drawn) with `c`, and mark them `filled`.
fn fill_quad(px: &mut [vello_cpu::color::PremulRgba8], filled: &mut [bool], w: usize, h: usize, p: [Point; 4], c: [[f32; 4]; 4]) {
    if !p.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
        return;
    }
    let (min_y, max_y) = p.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), q| (a.min(q.y), b.max(q.y)));
    let first = (min_y - 0.5).ceil().max(0.0) as usize;
    let last = ((max_y - 0.5).ceil().max(0.0) as usize).min(h);
    for y in first..last {
        let yc = y as f64 + 0.5;
        let mut xs = [0.0f64; 4];
        let mut n = 0;
        for i in 0..4 {
            let (a, b) = (p[i], p[(i + 1) % 4]);
            if (a.y <= yc) != (b.y <= yc) {
                xs[n] = a.x + (yc - a.y) * (b.x - a.x) / (b.y - a.y);
                n += 1;
            }
        }
        let xs = &mut xs[..n];
        xs.sort_by(f64::total_cmp);
        for [a, b] in xs.as_chunks::<2>().0 {
            let from = (a - 0.5).ceil().clamp(0.0, w as f64) as usize;
            let to = (b - 0.5).ceil().clamp(0.0, w as f64) as usize;
            let row = y * w;
            for ((x, d), k) in (from..)
                .zip(px.get_mut(row + from..row + to).unwrap_or_default().iter_mut())
                .zip(filled.get_mut(row + from..row + to).unwrap_or_default())
            {
                *d = shade(p, &c, Point::new(x as f64 + 0.5, yc));
                *k = true;
            }
        }
    }
}

/// The colour at `q` in quad `p` with corner colours `c` (premultiplied, 0–255): the corners'
/// colours mixed by `q`'s barycentric weights in the quad's triangle 0-1-2 or 0-2-3, whichever
/// holds it. A tessellated quad is a few pixels across, so the split along its diagonal doesn't show.
fn shade(p: [Point; 4], c: &[[f32; 4]; 4], q: Point) -> vello_cpu::color::PremulRgba8 {
    let weights = |a: Point, b: Point, d: Point| -> Option<[f64; 3]> {
        let det = (b.x - a.x) * (d.y - a.y) - (d.x - a.x) * (b.y - a.y);
        if det.abs() < 1e-12 {
            return None;
        }
        let wb = ((q.x - a.x) * (d.y - a.y) - (d.x - a.x) * (q.y - a.y)) / det;
        let wd = ((b.x - a.x) * (q.y - a.y) - (q.x - a.x) * (b.y - a.y)) / det;
        Some([1.0 - wb - wd, wb, wd])
    };
    let inside = |w: &[f64; 3]| w.iter().all(|w| *w >= -1e-6);
    let first = weights(p[0], p[1], p[2]).map(|w| (w, [0, 1, 2]));
    let second = weights(p[0], p[2], p[3]).map(|w| (w, [0, 2, 3]));
    // The triangle holding `q`, else (at the quad's edge, or a folded quad) the nearer one.
    let pick = match (first, second) {
        (Some(a), _) if inside(&a.0) => Some(a),
        (_, Some(b)) if inside(&b.0) => Some(b),
        (Some(a), Some(b)) => Some(if a.0.iter().fold(0.0f64, |m, w| m.min(*w)) >= b.0.iter().fold(0.0f64, |m, w| m.min(*w)) { a } else { b }),
        (a, b) => a.or(b),
    };
    let mix = match pick {
        Some((w, idx)) => {
            let w = w.map(|w| w.clamp(0.0, 1.0));
            let sum = w.iter().sum::<f64>().max(1e-12);
            std::array::from_fn(|ch| (0..3).map(|k| c[idx[k]][ch] * (w[k] / sum) as f32).sum::<f32>())
        }
        None => std::array::from_fn(|ch| c.iter().map(|corner| corner[ch]).sum::<f32>() / 4.0),
    };
    let [r, g, b, a] = mix.map(|v| v.round().clamp(0.0, 255.0) as u8);
    vello_cpu::color::PremulRgba8 { r: r.min(a), g: g.min(a), b: b.min(a), a }
}

/// Give each pixel no quad covered the colour of a covered neighbour: the outline's antialiased
/// edge samples pixels whose centres fall just outside the quads, which would otherwise fade it.
/// → the pixels covered now (the given ones and those just given a colour).
fn spread_to_edges(px: &mut [vello_cpu::color::PremulRgba8], filled: Vec<bool>, w: usize, h: usize) -> Vec<bool> {
    let mut now = filled.clone();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if filled.get(i).copied().unwrap_or(true) {
                continue;
            }
            let near = [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)];
            if let Some(j) = near.into_iter().flatten().find(|j| filled.get(*j).copied().unwrap_or(false))
                && let Some(c) = px.get(j).copied()
                && let Some(d) = px.get_mut(i)
            {
                *d = c;
                if let Some(k) = now.get_mut(i) {
                    *k = true;
                }
            }
        }
    }
    now
}

impl Renderer {
    /// The [`resources_key`] of `n` in the document of `symbols`, with the frame's [`DocInputs`]
    /// ([`Found`]): `n` is a live node, or an object with effects whose art ([`Renderer::fx_art`])
    /// can be made from evaluated live objects, type, symbol art or colors shaded through the color
    /// settings. The key is made from the [`Walk`] kept for `n` while the document's symbols and
    /// patterns are those it read; `n` is walked again when they changed, and in every frame when
    /// the walk found a placed file or an image whose own fills or strokes follow its pixels.
    pub(crate) fn live_found(&mut self, symbols: &SymbolBoxes, n: &Arc<Node>) -> Found {
        let inputs = self.doc_inputs(symbols.document());
        let at = Arc::as_ptr(n) as usize;
        if let Some((node, walked, read)) = self.live.walks.get(&at, self.stamp)
            && std::ptr::eq(node.as_ptr(), Arc::as_ptr(n))
            && read.same_art(&inputs)
        {
            return (walked.key(inputs.cms, inputs.names, inputs.raster_ppi), inputs, vec![]);
        }
        #[cfg(test)]
        {
            self.live.walked += 1;
        }
        let (key, reads, walked) = resources_key(symbols, inputs.cms, inputs.names, n);
        if let Some(walked) = walked {
            // The bytes count the key and the entry, and the node's allocation that the weak
            // reference keeps.
            let bytes = size_of::<(usize, Walk, Node)>();
            self.live.walks.insert(at, (Arc::downgrade(n), walked, inputs.clone()), bytes, self.stamp);
        }
        (key, inputs, reads)
    }

    /// The objects live object `a`, or group or layer `a` with a Pathfinder effect, draws: its
    /// Pathfinder result, else its evaluation, kept with `cache` while `a` and what it reads from
    /// outside it stay the same.
    pub(crate) fn live_expanded(&mut self, symbols: &SymbolBoxes, a: &Arc<Node>, cache: bool) -> Expanded {
        let key = Arc::as_ptr(a) as usize;
        let cache = cache && !crate::effects::requires_complete_outlines();
        // An evaluation the cache does not keep is made without the key, so the copy that
        // `draw_live_node` makes is not walked.
        let resources = cache.then(|| self.live_found(symbols, a));
        if let Some(resources) = &resources
            && let Some(e) = self.live.expanded.get(&key, self.stamp)
            && Arc::ptr_eq(&e.0, a)
            && e.2.0 == resources.0
        {
            if e.3 {
                note_lobe_fallback();
            }
            return e.1.clone();
        }
        #[cfg(test)]
        {
            self.live.evaluated += 1;
        }
        let placed = placed_resources_for_art(symbols, a, resources.is_none());
        let doc = placed.as_deref().unwrap_or(symbols.document());
        let hook = |c: &Node| crate::effects::outline_object(Some(doc), c);
        let expand = || match crate::effects::pathfinder_children(Some(doc), a, Some(&hook)) {
            Some(children) => Arc::new(children),
            None => Arc::new(crate::effects::expand_live_for_drawing(Some(doc), a).into_iter().map(Arc::new).collect()),
        };
        let ((v, fallback), solids) = crate::effects::counting_three_d_members(|| with_lobe_fallback(expand));
        self.stats.three_d_built += solids;
        if let Some(resources) = resources {
            let bytes = size_of::<Expanded>() + v.iter().map(|n| lru::node_bytes(n)).sum::<usize>();
            self.live.expanded.insert(key, (a.clone(), v.clone(), resources, fallback), bytes, self.stamp);
        }
        v
    }

    /// What [`Self::live_expanded`] last made of `a`, when it is still kept. Nothing is evaluated.
    pub(crate) fn kept_copies(&mut self, a: &Arc<Node>) -> Option<Expanded> {
        let (node, copies, ..) = self.live.expanded.get(&(Arc::as_ptr(a) as usize), self.stamp)?;
        Arc::ptr_eq(node, a).then(|| copies.clone())
    }

    /// Whether frame `f` of Separations Preview draws `a` in its own colors and separates the art
    /// made from it: `a` has a 3D effect, or is drawn through art that holds one, in it, in the
    /// symbols it shows or in the pattern tiles that an envelope makes part of that art.
    /// [`crate::proof::prepare`] keeps the colors of the same objects. What a walk of `a` found is
    /// kept with `cache`.
    pub(crate) fn separates_art(&mut self, f: &Frame, a: &Arc<Node>, cache: bool) -> bool {
        if f.opts.proof.as_ref().is_none_or(|p| p.separations.is_none()) {
            return false;
        }
        if has_three_d(a) {
            return true;
        }
        if !drawn_through_art(a) {
            return false;
        }
        let key = Arc::as_ptr(a) as usize;
        let kept = self.live.three_d.get(&key, self.stamp).filter(|e| std::ptr::eq(e.0.as_ptr(), Arc::as_ptr(a))).map(|e| e.1.clone());
        let held = kept.unwrap_or_else(|| {
            let held = Arc::new(HeldThreeD::of(a));
            if cache {
                // The weak reference keeps the node's allocation.
                self.live.three_d.insert(key, (Arc::downgrade(a), held.clone()), held.bytes() + size_of::<Node>(), self.stamp);
            }
            held
        });
        held.alone().unwrap_or_else(|| self.doc_inputs(f.doc).three_d(f.doc).held_by(&held))
    }

    /// What the plates of art made in the inks of `doc` depend on in frame `f` ([`Separation::of`]).
    /// The images of the frame's own document are read once a frame.
    pub(crate) fn separation(&mut self, f: &Frame, doc: &Document) -> Option<Separation> {
        Separation::of(doc, f.opts, || {
            let state = || crate::proof::images_state(&doc.images);
            if !std::ptr::eq(doc, f.doc) {
                // Another document may be dropped, and its address used again, before the frame ends.
                return state();
            }
            let at = (self.stamp, std::ptr::from_ref(doc) as usize);
            match self.live.images {
                Some((seen, images)) if seen == at => images,
                _ => self.live.images.insert((at, state())).1,
            }
        })
    }

    /// `arts`, made from an object in its own colors ([`Self::separates_art`]), on the visible plates
    /// of frame `f`, with the inks of `doc` ([`crate::proof::generated_three_d`]), and whether each
    /// was kept, with `cache`, for the next frames.
    pub(crate) fn separated_arts(&mut self, f: &Frame, doc: &Document, arts: &[Arc<Node>], cache: bool) -> (Vec<Arc<Node>>, bool) {
        let Some(separation) = self.separation(f, doc).map(Arc::new) else { return (arts.to_vec(), cache) };
        let mut all = cache;
        let mut other_definitions = None;
        let mut discard_white = None;
        let made = arts
            .iter()
            .map(|art| {
                let key = Arc::as_ptr(art) as usize;
                if let Some(made) = self.kept_separated_art(f, art, &separation, cache) {
                    return made;
                }
                let reads_definitions = HeldThreeD::of(art).reads_definitions();
                let same_doc = std::ptr::eq(doc, f.doc);
                let read = (reads_definitions && (same_doc || cache)).then(|| {
                    let inputs = self.doc_inputs(f.doc);
                    inputs.three_d(f.doc);
                    inputs
                });
                let definitions = if !reads_definitions {
                    None
                } else if same_doc {
                    read.as_ref().map(|inputs| inputs.three_d(f.doc))
                } else {
                    Some(&*other_definitions.get_or_insert_with(|| ThreeDDefinitions::of(doc)))
                };
                let discard_white = discard_white.get_or_insert_with(|| vectorcraft_doc::overprint::DiscardWhite::of(doc));
                let made = crate::proof::generated_three_d(doc, discard_white, f.opts, art, false, definitions);
                if cache {
                    let bytes = lru::node_bytes(art) + lru::node_bytes(&made);
                    all &= self.live.separated.insert(key, (art.clone(), made.clone(), separation.clone(), read), bytes, self.stamp);
                }
                made
            })
            .collect();
        (made, all)
    }

    /// Get the separated art if its source, plates and definitions still agree.
    fn kept_separated_art(&mut self, f: &Frame, art: &Arc<Node>, separation: &Separation, cache: bool) -> Option<Arc<Node>> {
        let key = Arc::as_ptr(art) as usize;
        if !cache {
            return None;
        }
        let (source, made, by, read) = self.live.separated.get(&key, self.stamp)?;
        if !Arc::ptr_eq(source, art) || **by != *separation {
            return None;
        }
        let made = made.clone();
        let Some(read) = read.clone() else { return Some(made) };
        let inputs = self.doc_inputs(f.doc);
        if !read.same_three_d(&inputs, f.doc) {
            return None;
        }
        if !Arc::ptr_eq(&read, &inputs)
            && let Some((_, _, _, snapshot)) = self.live.separated.peek_mut(&key)
        {
            *snapshot = Some(inputs);
        }
        Some(made)
    }

    /// Distorted image `a`'s art for drawing through `view`
    /// ([`vectorcraft_doc::image_quad::distorted_art_at`] at the view's largest stretch, rounded to
    /// a quarter of an octave), kept with `cache` while the node stays the same. `None` when `a` is
    /// not a distorted image.
    pub(crate) fn distorted_art(&mut self, a: &Arc<Node>, view: Affine, cache: bool) -> Option<Arc<Node>> {
        let scale = vectorcraft_doc::image_quad::max_stretch(view);
        let step = if scale.is_finite() && scale > 0.0 { (scale.log2() * 4.0).round().clamp(-256.0, 256.0) } else { 0.0 };
        let key = (Arc::as_ptr(a) as usize, (step + 256.0) as usize);
        if cache
            && let Some(e) = self.live.distorted.get(&key, self.stamp)
            && Arc::ptr_eq(&e.0, a)
        {
            return Some(e.1.clone());
        }
        let density = vectorcraft_doc::image_quad::Density::at_scale((step / 4.0).exp2());
        let art = Arc::new(vectorcraft_doc::image_quad::distorted_art_at(a, density)?);
        if cache {
            self.live.distorted.insert(key, (a.clone(), art.clone()), lru::node_bytes(&art), self.stamp);
        }
        Some(art)
    }

    /// Piece `c` of a mesh-warped image as it is drawn in frame `f`, kept while the node stays the
    /// same. `None` for an object drawn as it is. The view's smallest stretch is rounded down to a
    /// quarter of an octave.
    ///
    /// The piece reaches at least a device pixel past its triangle, inside the image's own frame
    /// ([`crate::effects::widened_warp_piece`]). With `within`, for [`Self::draw_warp_pieces`], it
    /// reaches at least a device pixel's diagonal and past the sides of the frame that `within` does
    /// not name ([`crate::effects::spread_warp_piece`]), so a piece that touches a pixel fills it
    /// however the view is turned.
    pub(crate) fn widened_piece(&mut self, f: &Frame, c: &Arc<Node>, within: Option<Sides>) -> Option<Arc<Node>> {
        if f.opts.outline || !c.extras().warp_piece {
            return None;
        }
        let (step, pixel) = pixel_step(f)?;
        let key = (Arc::as_ptr(c) as usize, step, within);
        if let Some(e) = self.live.widened.get(&key, self.stamp)
            && Arc::ptr_eq(&e.0, c)
        {
            return Some(e.1.clone());
        }
        let piece = match within {
            Some(sides) => crate::effects::spread_warp_piece(c, SPREAD * pixel, sides)?,
            None => crate::effects::widened_warp_piece(c, pixel)?,
        };
        let piece = Arc::new(piece);
        self.live.widened.insert(key, (c.clone(), piece.clone()), lru::node_bytes(&piece), self.stamp);
        Some(piece)
    }

    /// How far [`Self::widened_piece`] makes the piece being drawn in frame `f` reach past its
    /// triangle, in points.
    pub(crate) fn piece_spread(&self, f: &Frame) -> f64 {
        let pixels = if self.in_warp_run { SPREAD } else { 1.0 };
        pixel_step(f).map_or(0.0, |(_, pixel)| pixels * pixel)
    }

    /// What `pieces`, the warp pieces of a knockout group in paint order, show together, kept while
    /// they stay the same. `None` without a piece.
    pub(crate) fn warp_images(&mut self, pieces: Vec<Arc<Node>>) -> Option<Arc<WarpImages>> {
        let key = Arc::as_ptr(pieces.first()?) as usize;
        if let Some(kept) = self.live.warp_images.get(&key, self.stamp)
            && kept.pieces.len() == pieces.len()
            && kept.pieces.iter().zip(&pieces).all(|(a, b)| Arc::ptr_eq(a, b))
        {
            return Some(kept.clone());
        }
        let images = Arc::new(WarpImages::new(pieces));
        self.live.warp_images.insert(key, images.clone(), images.bytes(), self.stamp);
        Some(images)
    }

    /// The sides of its image that each of the pieces of `images` stops at in frame `f`
    /// ([`crate::effects::warp_pieces_edge_over`]), kept for each scale step.
    pub(crate) fn warp_edges(&mut self, f: &Frame, images: &Arc<WarpImages>) -> Option<Arc<Vec<Sides>>> {
        let (step, pixel) = pixel_step(f)?;
        let key = (Arc::as_ptr(images.pieces.first()?) as usize, step);
        if let Some(kept) = self.live.warp_edges.get(&key, self.stamp)
            && std::ptr::eq(kept.0.as_ptr(), Arc::as_ptr(images))
        {
            return Some(kept.1.clone());
        }
        let sides = Arc::new(crate::effects::warp_pieces_edge_over(&images.pieces, &images.image_of, SPREAD * pixel));
        // The weak reference keeps the allocation of the images, without their pieces and outlines.
        let bytes = size_of::<WarpEdges>() + size_of::<WarpImages>() + sides.len() * size_of::<Sides>();
        self.live.warp_edges.insert(key, (Arc::downgrade(images), sides.clone()), bytes, self.stamp);
        Some(sides)
    }

    /// The quads of mesh `a` (`m`) at subdivision `level`, kept while the node and the color
    /// settings that colored them ([`GradientMesh::color_at`]) stay the same.
    fn mesh_quads(&mut self, f: &Frame, a: &Arc<Node>, m: &GradientMesh, level: usize, cache: bool) -> Arc<Vec<MeshQuad>> {
        let key = (Arc::as_ptr(a) as usize, level, f.opts.coverage_opacity);
        let inputs = self.doc_inputs(f.doc);
        if cache
            && let Some(e) = self.live.meshes.get(&key, self.stamp)
            && Arc::ptr_eq(&e.0, a)
            && e.2.cms == inputs.cms
        {
            return e.1.clone();
        }
        #[cfg(test)]
        {
            self.live.evaluated += 1;
        }
        let q = Arc::new(m.quads(level));
        if cache {
            let bytes = q.len() * size_of::<MeshQuad>();
            self.live.meshes.insert(key, (a.clone(), q.clone(), inputs), bytes, self.stamp);
        }
        q
    }

    /// Draw a live node reached through the tree walk (handles its transparency group).
    pub(crate) fn draw_live(&mut self, ctx: &mut RenderContext, f: &Frame, a: &Arc<Node>) {
        let (opacity, blend) = self.object_composite(f, a);
        // A knockout blend's steps knock each other out, as in the exports (opaque ones can't show it).
        let knockout =
            !f.opts.outline && matches!(a.kind, NodeKind::Blend { .. }) && a.knockout.resolve(self.knockout) && self.steps_show_knockout(f, a);
        let enclosing = std::mem::replace(&mut self.knockout, knockout);
        if !f.opts.outline && (opacity < 1.0 || blend != vectorcraft_color::BlendMode::Normal || a.isolate || knockout) {
            let blends = self.object_blends(f.symbols, a);
            let editor_marks = f.editor_probe.is_some() && !f.neutral_editor_marks && crate::proof::raster_can_hold_editor_marks(f, a);
            let bounds = if blends || editor_marks { self.offscreen_bounds_of(f, a) } else { None };
            let comp = crate::group::Composite { blend, editor_marks, opacity, isolated: a.isolate, blends, bounds, ..Default::default() };
            self.group(ctx, f, comp, &mut |r, c, fr| r.draw_live_body(c, fr, a, true));
        } else {
            self.draw_live_body(ctx, f, a, true);
        }
        self.knockout = enclosing;
        self.stats.drawn += 1;
    }

    /// Whether the steps of blend object `a`, as the live cache keeps them, show that they knock each
    /// other out. Opaque steps can't.
    pub(crate) fn steps_show_knockout(&mut self, f: &Frame, a: &Arc<Node>) -> bool {
        let symbols = if self.separates_art(f, a, true) { f.unseparated.unwrap_or(f.symbols) } else { f.symbols };
        vectorcraft_doc::live::steps_knockout_shows(&self.live_expanded(symbols, a, true))
    }

    /// Evaluate live art and separate it after evaluation when it needs its source colors.
    fn live_art_for_plates(&mut self, f: &Frame, a: &Arc<Node>, cache: bool) -> (Expanded, bool) {
        let separated = !f.opts.outline && self.separates_art(f, a, cache);
        let symbols = if separated { f.unseparated.unwrap_or(f.symbols) } else { f.symbols };
        let mut items = self.live_expanded(symbols, a, cache);
        // An evaluation the cache did not keep is made again in the next frame.
        let mut kept = cache && self.live.expanded.get(&(Arc::as_ptr(a) as usize), self.stamp).is_some_and(|e| Arc::ptr_eq(&e.1, &items));
        if separated {
            let placed = crate::placed_document::shown_resources(symbols, a);
            let (made, all) = self.separated_arts(f, placed.as_deref().unwrap_or(f.doc), &items, kept);
            (items, kept) = (Arc::new(made), all);
        }
        (items, kept)
    }

    /// Draw the evaluated content of a live node (no transparency group).
    pub(crate) fn draw_live_body(&mut self, ctx: &mut RenderContext, f: &Frame, a: &Arc<Node>, cache: bool) {
        match &a.kind {
            NodeKind::PlacedDocument(p) => self.draw_placed(ctx, f, a, p),
            NodeKind::Mesh(m) => self.draw_mesh(ctx, f, a, m, cache),
            // Outline mode draws a distorted image's frame through its corners, not the pieces it
            // is drawn with.
            NodeKind::Image(_) if f.opts.outline => self.draw_distorted_frame(ctx, f, a, cache),
            // A distorted image's mesh is cut for the view's scale.
            NodeKind::Image(_) => {
                if let Some(art) = self.distorted_art(a, f.view, cache) {
                    self.draw_arc(ctx, f, &art);
                }
            }
            NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Repeat(_)
            | NodeKind::Intertwine { .. }
            | NodeKind::Group { .. }
            | NodeKind::Layer { .. } => {
                // Outline view evaluates the object from sources without their effects.
                let plain = self.sources_plain_in(self.outline_for(f, a), a);
                let a = plain.as_ref().unwrap_or(a);
                let type_outer = self.outline_type_ids.len();
                // In Outline view, a copy whose converted type is marked as such is made, and
                // evaluated, again each frame.
                let retagged = if f.opts.outline { crate::fx::outline_type_art(f.symbols, a, &mut self.outline_type_ids) } else { None };
                let (a, cache) = retagged.as_ref().map_or((a, cache), |r| (r, false));
                let (items, kept) = self.live_art_for_plates(f, a, cache);
                let outer = self.made_again;
                self.made_again = outer || !kept;
                self.with_placed_resources(f, a, |r, f| {
                    r.drawing_made_art(|r| {
                        // The flag holds while this blend is drawn (see `draw_live`). A blend without a
                        // kept evaluation has it with opaque steps too (see `can_show_knockout`).
                        if r.knockout && matches!(a.kind, NodeKind::Blend { .. }) && vectorcraft_doc::live::steps_knockout_shows(&items) {
                            r.draw_knockout(ctx, f, &items);
                            if !kept {
                                items.iter().for_each(|c| r.forget_made(c));
                            }
                        } else {
                            for c in items.iter() {
                                r.draw_arc(ctx, f, c);
                                if !kept {
                                    r.forget_made(c);
                                }
                            }
                        }
                    });
                });
                self.made_again = outer;
                self.ask_for_placed_files(f, a, &items);
                self.outline_type_ids.truncate(type_outer);
            }
            _ => {}
        }
    }

    fn draw_mesh(&mut self, ctx: &mut RenderContext, f: &Frame, a: &Arc<Node>, m: &GradientMesh, cache: bool) {
        if !m.is_valid() {
            return;
        }
        // A cropped mesh may lose a covered neighbor that supplied a color at its fringe.
        if f.reject_patch() {
            return;
        }
        if f.opts.outline {
            let bp = m.lines().to_bezpath();
            self.hairline(ctx, f, &bp, [0, 0, 0, 255]);
            return;
        }
        let Some(b) = m.bounds() else { return };
        let level = mesh_level(m, b.width().max(b.height()) / f.px.max(1e-12));
        let normalized = f.opts.coverage_opacity.then(|| {
            let mut mesh = m.clone();
            vectorcraft_doc::coverage::normalize_mesh(&mut mesh);
            mesh
        });
        let m = normalized.as_ref().unwrap_or(m);
        let quads = self.mesh_quads(f, a, m, level, cache);
        self.count_drawn(quads.len() as u64);
        ctx.set_fill_rule(peniko::Fill::NonZero);
        let alpha = self.alpha;
        if draw_mesh_raster(self, ctx, f, m, &quads, alpha) {
            ctx.set_transform(f.view);
            return;
        }
        self.stats.view_sized += 1;
        ctx.set_transform(f.view);
        // Where a patch narrows to slivers, many quads share each pixel, each covering a little of it: their edges
        // composite to part coverage, and hard edges drop each one. An opaque patch is backed by its own outline in
        // its middle colour, one path that covers fully, so the background can't show through.
        for r in 0..m.rows as usize {
            for c in 0..m.cols as usize {
                if [m.idx(r, c), m.idx(r, c + 1), m.idx(r + 1, c), m.idx(r + 1, c + 1)].iter().any(|&i| m.points[i].opacity < 1.0) {
                    continue;
                }
                let (top, right, bottom, left) = (m.edge_u(r, c), m.edge_v(r, c + 1), m.edge_u(r + 1, c), m.edge_v(r, c));
                let mut bp = BezPath::new();
                bp.move_to(top.p0);
                bp.curve_to(top.p1, top.p2, top.p3);
                bp.curve_to(right.p1, right.p2, right.p3);
                bp.curve_to(bottom.p2, bottom.p1, bottom.p0);
                bp.curve_to(left.p2, left.p1, left.p0);
                bp.close_path();
                ctx.set_paint(f.ink.color(&m.color_at(r, c, 0.5, 0.5).0, alpha));
                ctx.fill_path(&bp);
            }
        }
        let grow = f.px * 0.5;
        for q in quads.iter() {
            if q.opacity <= 0.0 {
                continue;
            }
            let mut bp = BezPath::new();
            for (i, p) in q.pts.iter().enumerate() {
                // Out along both edges at the corner, so thin quads grow across too.
                let d: Vec2 = [q.pts[(i + 3) % 4], q.pts[(i + 1) % 4]]
                    .iter()
                    .map(|n| *p - *n)
                    .filter(|e| e.hypot() > 1e-12)
                    .map(|e| e / e.hypot())
                    .fold(Vec2::ZERO, |a, e| a + e);
                let p2 = *p + d * grow;
                if i == 0 {
                    bp.move_to(p2);
                } else {
                    bp.line_to(p2);
                }
            }
            bp.close_path();
            ctx.set_paint(f.ink.color(&q.color, q.opacity * alpha));
            ctx.fill_path(&bp);
        }
    }

    /// Draw a live node that [`Self::draw_content`] reached without its kept `Arc`
    /// ([`Self::live_root`]): the node of a thumbnail ([`Self::render_node_thumbnail_with`]), symbol
    /// art placed again in every frame, color glyph art, and brush art that the brush cache did not
    /// keep. It evaluates a copy of the node and does not use the live cache.
    pub(crate) fn draw_live_node(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node) {
        let a = Arc::new(n.clone());
        self.draw_live_body(ctx, f, &a, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::Document;

    #[test]
    fn placing_the_same_read_with_scoped_brushes_changes_the_live_cache_key() {
        use vectorcraft_doc::placed_document::{PageBox, prime};
        use vectorcraft_doc::{Appearance, ImageBlob, LinkInfo, NodeId, PlacedDocument};
        let frame = Rect::new(0.0, 0.0, 20.0, 20.0);
        let placement = PlacedDocument {
            link: LinkInfo::new("brush-scope.vectorcraft"),
            key: "live-cache-brush-scope".into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: frame.width(),
            height: frame.height(),
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let mut stroke = vectorcraft_doc::StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 2.0);
        stroke.brush = Some("3 pt. Round".into());
        let appearance = Appearance { items: vec![vectorcraft_doc::AppearanceItem::Stroke(stroke)], ..Default::default() };
        let art = Node::path(NodeId(1), craft_geom::shapes::rectangle(frame), appearance);
        let mut doc = Document::new(20.0, 20.0);
        let blob = ImageBlob::new("application/json", vec![3, 2, 1]);
        prime(&placement, blob.bytes.clone(), (doc.clone(), art, frame));
        doc.images.insert(placement.key.clone(), blob);
        doc.mount_placed_resources([placement.clone()]);
        let mut scoped = doc.clone();
        vectorcraft_brush::scope_placed_brushes(&mut scoped);
        let n = Node::new(NodeId(2), NodeKind::PlacedDocument(Box::new(placement)));
        assert_ne!(resources_key(&doc.symbol_boxes(), 0, 0, &n).0, resources_key(&scoped.symbol_boxes(), 0, 0, &n).0);
    }

    /// Kept art names a placed file's resources, so it is made again when the document gets or loses
    /// a symbol of its own under those names, which gives the file's a number.
    #[test]
    fn a_symbol_of_the_document_under_a_placed_files_names_changes_the_live_cache_key() {
        use vectorcraft_doc::placed_document::{PageBox, prime};
        use vectorcraft_doc::{ImageBlob, LinkInfo, NodeId, PlacedDocument};
        let frame = Rect::new(0.0, 0.0, 20.0, 20.0);
        let placement = PlacedDocument {
            link: LinkInfo::new("own-names.vectorcraft"),
            key: "live-cache-own-names".into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: frame.width(),
            height: frame.height(),
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let mut file = Document::new(20.0, 20.0);
        file.symbols.push(Symbol { name: "Star".into(), art: Arc::new(Node::group(NodeId(1), vec![])), dynamic: false });
        let art = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Star".into(), xf: Affine::IDENTITY });
        let mut doc = Document::new(20.0, 20.0);
        let blob = ImageBlob::new("application/json", b"live-cache-own-names".to_vec());
        prime(&placement, blob.bytes.clone(), (file, art, frame));
        doc.images.insert(placement.key.clone(), blob);
        let mut taken = doc.clone();
        let own = Symbol { name: "placed:live-cache-own-names/Star".into(), art: Arc::new(Node::group(NodeId(4), vec![])), dynamic: false };
        taken.symbols.push(own);
        let n = Node::new(NodeId(2), NodeKind::PlacedDocument(Box::new(placement)));
        let key = |doc: &Document| resources_key(&doc.symbol_boxes(), 0, 0, &n).0;
        assert_eq!(key(&doc), key(&doc.clone()));
        assert_ne!(key(&doc), key(&taken));
    }

    /// A mesh is drawn whole above art whose paint has a transform of its own, which the drawing context
    /// keeps after that art.
    #[test]
    fn a_mesh_is_whole_above_a_pattern_and_gradients_drawn_as_pixels() {
        use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
        use vectorcraft_doc::{Appearance, NodeId, PatternDef};

        let square = |r: Rect, paint: Paint| Node::path(NodeId(0), craft_geom::shapes::rectangle(r), Appearance::basic(paint, Paint::None, 0.0));
        let gradient = |kind: GradientKind, dither: bool| {
            let stops = vec![GradientStop::new(0.0, Color::rgb(0.0, 0.0, 1.0)), GradientStop::new(1.0, Color::rgb(0.0, 1.0, 0.0))];
            Paint::Gradient(Box::new(GradientPaint::new(Gradient { dither, ..Gradient::new(kind, stops) })))
        };
        let below = [
            ("a pattern", Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY }),
            ("a diamond gradient", gradient(GradientKind::Diamond, false)),
            ("a conic gradient", gradient(GradientKind::Conic, false)),
            ("a dithered gradient", gradient(GradientKind::Linear, true)),
        ];
        let mut wrong = vec![];
        for (what, paint) in below {
            for opacity in [1.0, 0.5] {
                let mut d = Document::new(100.0, 100.0);
                let tile = square(Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
                d.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
                let mut mesh =
                    GradientMesh::from_surface(2, 2, &|u, v| Point::new(50.0 + 40.0 * u, 50.0 + 40.0 * v), &|_, _| Color::rgb(1.0, 0.0, 0.0));
                mesh.points.iter_mut().for_each(|p| p.opacity = opacity);
                let mesh = Node::new(NodeId(0), NodeKind::Mesh(mesh));
                for (i, mut n) in [square(Rect::new(5.0, 5.0, 45.0, 45.0), paint.clone()), mesh].into_iter().enumerate() {
                    n.id = d.alloc_id();
                    d.insert(d.default_layer(), i, n).unwrap();
                }
                for scale in [1.0, 4.0] {
                    let drawn = Renderer::new().render_region(&d, Rect::new(0.0, 0.0, 100.0, 100.0), scale, true);
                    let pixel = |x: f64, y: f64| {
                        let at = ((y * scale) as usize * drawn.width as usize + (x * scale) as usize) * 4;
                        [drawn.pixels[at], drawn.pixels[at + 1], drawn.pixels[at + 2]]
                    };
                    let other = (255.0 * (1.0 - opacity)).round() as i32;
                    for (x, y) in [(52.5, 52.5), (70.5, 70.5), (87.5, 52.5), (52.5, 87.5), (87.5, 87.5)] {
                        let [r, g, b] = pixel(x, y).map(i32::from);
                        if r < 253 || (g - other).abs() > 2 || (b - other).abs() > 2 {
                            wrong.push(format!("above {what}, opacity {opacity}, scale {scale}: {:?} at ({x}, {y})", [r, g, b]));
                        }
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_mesh_patch_of_slivers_leaves_no_holes_with_hard_edges() {
        // GUARDS: patches that narrow to slivers (here fanning out from nearly one point) draw as many sub-pixel quads;
        // with hard edges each was dropped below half coverage, leaving holes through the mesh.
        use vectorcraft_doc::live::MeshPoint;
        let point = |x: f64, y: f64, handles: [(f64, f64); 4]| {
            let color = vectorcraft_color::Color::rgb(0.7, 0.8, 0.9);
            MeshPoint::new(craft_geom::Point::new(x, y), color, 1.0, handles.map(|(x, y)| Vec2::new(x, y)))
        };
        let rows = [
            ((100.0, 60.0), (84.0, 46.0)),
            ((98.5, 60.0), (60.0, 51.0)),
            ((97.8, 60.0), (42.0, 52.0)),
            ((70.0, 59.0), (28.0, 51.5)),
            ((15.0, 56.0), (12.0, 55.0)),
        ];
        let mut points = vec![];
        for (i, &((x0, y0), (x1, y1))) in rows.iter().enumerate() {
            let along = if i < 3 { 5.0 } else { 20.0 };
            points.push(point(x0, y0, [((x1 - x0) * 0.35, (y1 - y0) * 0.1), (0.0, 0.0), (-along, 0.0), (if i > 0 { 5.0 } else { 0.0 }, 0.0)]));
            points.push(point(x1, y1, [(0.0, 0.0), ((x0 - x1) * 0.35, (y0 - y1) * 0.6), (-8.0, 0.5), (8.0, -0.5)]));
        }
        let mut d = Document::new(110.0, 30.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::new(id, NodeKind::Mesh(GradientMesh { rows: 4, cols: 1, points }))).unwrap();
        let view = Affine::scale(4.0) * Affine::translate((0.0, -40.0));
        let draw = |anti_alias| crate::Renderer::new().render(&d, 440, 120, view, &crate::RenderOptions { anti_alias, ..Default::default() });
        let (smooth, hard) = (draw(crate::AntiAlias::Art), draw(crate::AntiAlias::None));
        let holes =
            (0..120).flat_map(|y| (0..440).map(move |x| (x, y))).filter(|&(x, y)| smooth.pixel(x, y)[3] >= 200 && hard.pixel(x, y)[3] == 0).count();
        assert!(holes < 60, "{holes} pixels the smooth render covers are empty with hard edges");
    }

    /// A quad is shaded between its corner colours: across a quad running from black on the left to
    /// white on the right, each column is lighter than the one before (no flat step), the left and
    /// right edges are near their corners' colours, and a column's pixels are alike.
    #[test]
    fn a_quad_shades_smoothly_between_its_corner_colours() {
        let (w, h) = (40, 10);
        let clear = vello_cpu::color::PremulRgba8 { r: 0, g: 0, b: 0, a: 0 };
        let mut px = vec![clear; w * h];
        let mut filled = vec![false; w * h];
        let (black, white) = ([0.0, 0.0, 0.0, 255.0], [255.0, 255.0, 255.0, 255.0]);
        let pts = [Point::new(0.0, 0.0), Point::new(40.0, 0.0), Point::new(40.0, 10.0), Point::new(0.0, 10.0)];
        fill_quad(&mut px, &mut filled, w, h, pts, [black, white, white, black]);
        let at = |x: usize, y: usize| px[y * w + x].r;
        for y in 0..h {
            for x in 1..w {
                assert!(at(x, y) > at(x - 1, y), "column {x} row {y}: {} after {}", at(x, y), at(x - 1, y));
            }
            assert!(at(0, y) < 8 && at(w - 1, y) > 247, "row {y}: {} to {}", at(0, y), at(w - 1, y));
        }
        for x in 0..w {
            assert!(at(x, 0).abs_diff(at(x, h - 1)) <= 1, "column {x}: {} vs {}", at(x, 0), at(x, h - 1));
        }
    }

    /// Quads that share edges fill every pixel of their union once: no gap, no overlap.
    #[test]
    fn quads_meeting_edge_to_edge_fill_their_union_once() {
        let (w, h) = (20, 20);
        let clear = vello_cpu::color::PremulRgba8 { r: 0, g: 0, b: 0, a: 0 };
        let red = [[255.0, 0.0, 0.0, 255.0]; 4];
        let mut px = vec![clear; w * h];
        let mut count = vec![0u8; w * h];
        // A 2×2 grid over (2.3, 2.7)–(17.6, 16.2) with an inner corner off the pixel grid.
        let xs = [2.3, 9.71, 17.6];
        let ys = [2.7, 8.35, 16.2];
        for j in 0..2 {
            for i in 0..2 {
                let pts = [Point::new(xs[i], ys[j]), Point::new(xs[i + 1], ys[j]), Point::new(xs[i + 1], ys[j + 1]), Point::new(xs[i], ys[j + 1])];
                let mut mine = vec![false; w * h];
                fill_quad(&mut px, &mut mine, w, h, pts, red);
                for (c, m) in count.iter_mut().zip(&mine) {
                    *c += u8::from(*m);
                }
            }
        }
        for y in 0..h {
            for x in 0..w {
                let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                let inside = (2.3..17.6).contains(&cx) && (2.7..16.2).contains(&cy);
                assert_eq!(count[y * w + x], u8::from(inside), "pixel {x},{y}");
            }
        }
        let filled: Vec<bool> = count.iter().map(|c| *c > 0).collect();
        let filled = spread_to_edges(&mut px, filled, w, h);
        assert_eq!(px[2 * w + 2].a, 255, "the pixel outside the corner takes its neighbour's colour");
        assert_eq!(px[2 * w + 1].a, 0, "one pass reaches one pixel out");
        spread_to_edges(&mut px, filled, w, h);
        assert_eq!(px[2 * w + 1].a, 255, "a second pass reaches the next one, which the grown outline samples");
    }

    /// A grown square covers half a pixel more on every side, whichever way it winds.
    #[test]
    fn an_outline_grows_by_half_a_pixel_both_ways_round() {
        for square in [craft_geom::shapes::rectangle(Rect::new(2.0, 3.0, 10.0, 8.0)).to_bezpath(), {
            let mut p = BezPath::new();
            p.move_to((2.0, 3.0));
            p.line_to((2.0, 8.0));
            p.line_to((10.0, 8.0));
            p.line_to((10.0, 3.0));
            p.close_path();
            p
        }] {
            let b = craft_geom::Shape::bounding_box(&grown_outline(&square, 0.5));
            assert!((b.x0 - 1.5).abs() < 1e-6 && (b.y0 - 2.5).abs() < 1e-6, "{b:?}");
            assert!((b.x1 - 10.5).abs() < 1e-6 && (b.y1 - 8.5).abs() < 1e-6, "{b:?}");
        }
    }
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_doc::{Appearance, EnvelopeKind, Symbol};

    /// The key of an envelope around the first of 5,000 symbols, each showing the next, is found on
    /// a 256 KiB stack, and it changes when the last symbol's art changes.
    #[test]
    fn a_long_chain_of_symbols_is_walked_on_a_small_stack() {
        const N: usize = 5_000;
        let mut d = Document::new(100.0, 100.0);
        let square = |d: &mut Document| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        for k in 0..N {
            let art = match k + 1 < N {
                true => Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: format!("S{}", k + 1), xf: Affine::IDENTITY }),
                false => square(&mut d),
            };
            d.symbols.push(Symbol { dynamic: false, name: format!("S{k}"), art: Arc::new(art) });
        }
        let first = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S0".into(), xf: Affine::IDENTITY });
        let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 30.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(first)],
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        };
        let envelope = Node::new(d.alloc_id(), envelope);
        let key = |d: &Document| {
            std::thread::scope(|s| {
                std::thread::Builder::new()
                    .stack_size(256 << 10)
                    .spawn_scoped(s, || resources_key(&d.symbol_boxes(), 0, 0, &envelope).0)
                    .unwrap()
                    .join()
                    .unwrap()
            })
        };
        let before = key(&d);
        let last = square(&mut d);
        d.symbols[N - 1].art = Arc::new(last);
        assert_ne!(key(&d), before, "the last symbol's art is hashed");
    }

    /// The key of an envelope around instances of symbols `A`, `B` and `C`, where `A` and `C` show
    /// the same art, changes when `C` is given the art of `B`.
    #[test]
    fn every_symbol_instance_hashes_its_art() {
        let mut d = Document::new(100.0, 100.0);
        let square = |d: &mut Document, x: f64| {
            Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default()))
        };
        let (x, y) = (square(&mut d, 0.0), square(&mut d, 20.0));
        for (name, art) in [("A", &x), ("B", &y), ("C", &x)] {
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: art.clone() });
        }
        let content = ["A", "B", "C"].map(|s| Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: s.into(), xf: Affine::IDENTITY })));
        let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 30.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        let envelope = NodeKind::Envelope {
            content: content.to_vec(),
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        };
        let envelope = Node::new(d.alloc_id(), envelope);
        let before = resources_key(&d.symbol_boxes(), 0, 0, &envelope).0;
        d.symbols[2].art = y.clone();
        assert_ne!(resources_key(&d.symbol_boxes(), 0, 0, &envelope).0, before, "the art of every instance is hashed");
    }
}
