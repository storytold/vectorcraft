//! Photoshop-style raster effects (Effect › Artistic › Colored Pencil, Cutout, Dry Brush, Film Grain, Fresco, Neon Glow, Paint Daubs, Plastic Wrap and
//! Poster Edges, Rough Pastels, Smudge Stick, Sponge and Watercolor, Blur › Radial Blur and Smart Blur, Brush Strokes › Accented Edges, Angled Strokes,
//! Crosshatch, Dark Strokes, Ink Outlines, Spatter, Sprayed Strokes and Sumi-e, Distort › Diffuse
//! Glow, Glass and Ocean Ripple, Pixelate › Color Halftone, Crystallize, Mezzotint and Pointillize,
//! Sharpen › Unsharp Mask, Sketch › Bas Relief, Chalk & Charcoal, Charcoal, Chrome, Conté Crayon, Graphic Pen, Halftone Pattern,
//! Note Paper, Photocopy, Plaster, Reticulation, Stamp, Torn Edges and Water Paper, Stylize ›
//! Glowing Edges, Texture
//! › Craquelure, Grain, Mosaic Tiles, Patchwork, Stained Glass and Texturizer, and Video ›
//! De-Interlace and NTSC Colors): filters over premultiplied RGBA8 pixels.
//!
//! - Every distance is in document units (points) and becomes pixels through the raster's
//!   [`PixelSpace::px`], so an effect looks the same at any zoom and at any Document Raster Effects
//!   Settings resolution (as Gaussian Blur's radius does).
//! - The work per pixel is bounded whatever the parameters: blurs are box approximations whose
//!   cost doesn't grow with the radius, and sample counts come from the effect's quality.
//! - Beyond the raster's edges is transparency.

mod along;
mod artistic;
mod blur;
mod brushstrokes;
mod canvas;
mod cutout;
mod distort;
mod drawn;
mod edges;
mod loaded;
mod paint;
mod paper;
mod patches;
mod pixelate;
mod plaster;
mod sharpen;
mod sketch;
mod sketch_ink;
mod sketch_relief;
mod strokegrid;
mod texture;
mod video;

use std::f64::consts::{PI, TAU};

use craft_geom::{Affine, Point, Rect, Vec2};
use serde_json::Value;

use crate::util::{flag, num, text};

pub use artistic::{PAINT_DAUB_BRUSH_TYPES, PaintDaubBrush};
pub use blur::{SMART_BLUR_MODES, SmartBlurMode};
pub use brushstrokes::{STROKE_DIRECTIONS, StrokeDirection};
pub use distort::{GLASS_TEXTURES, GLASS_TEXTURES_LOADED, GlassTexture};
pub use loaded::{LOADED, LoadedTexture, TEXTURE_IMAGE, texture};
pub use pixelate::{MEZZOTINT_TYPES, Mezzotint};
pub use sketch::{HALFTONE_TYPES, HalftonePattern};
pub use texture::{GRAIN_TYPES, Grain, LIGHT_DIRECTIONS, Light, TEXTURES, TEXTURES_LOADED, Texture};

/// The Photoshop-style effect ids (all raster effects, see [`crate::is_raster`]).
pub const PIXEL_EFFECTS: [&str; 56] = [
    "artistic.coloredPencil",
    "artistic.cutout",
    "artistic.dryBrush",
    "artistic.filmGrain",
    "artistic.fresco",
    "artistic.neonGlow",
    "artistic.paintDaubs",
    "artistic.paletteKnife",
    "artistic.plasticWrap",
    "artistic.posterEdges",
    "artistic.roughPastels",
    "artistic.smudgeStick",
    "artistic.sponge",
    "artistic.underpainting",
    "artistic.watercolor",
    "blur.radial",
    "blur.smart",
    "brushStrokes.accentedEdges",
    "brushStrokes.angledStrokes",
    "brushStrokes.crosshatch",
    "brushStrokes.darkStrokes",
    "brushStrokes.inkOutlines",
    "brushStrokes.spatter",
    "brushStrokes.sprayedStrokes",
    "brushStrokes.sumiE",
    "distort.diffuseGlow",
    "distort.glass",
    "distort.oceanRipple",
    "pixelate.colorHalftone",
    "pixelate.crystallize",
    "pixelate.mezzotint",
    "pixelate.pointillize",
    "sharpen.unsharpMask",
    "sketch.basRelief",
    "sketch.chalkCharcoal",
    "sketch.charcoal",
    "sketch.chrome",
    "sketch.conteCrayon",
    "sketch.graphicPen",
    "sketch.halftonePattern",
    "sketch.notePaper",
    "sketch.photocopy",
    "sketch.plaster",
    "sketch.reticulation",
    "sketch.stamp",
    "sketch.tornEdges",
    "sketch.waterPaper",
    "stylize.glowingEdges",
    "texture.craquelure",
    "texture.grain",
    "texture.mosaicTiles",
    "texture.patchwork",
    "texture.stainedGlass",
    "texture.texturizer",
    "video.deinterlace",
    "video.ntscColors",
];

/// A Photoshop-style raster effect with its parameters read and clamped to their ranges. Lengths
/// are in document units.
#[derive(Clone, Debug, PartialEq)]
pub enum PixelFx {
    /// Artistic › Colored Pencil: crossed pencil lines over the object's edges, in bands that widen
    /// with `width` (1..24), and its busy areas, hiding as much of the gray paper as `pressure`
    /// (0..15) says; `paper` (0..50) is the paper's brightness, and `basis` turns the lines.
    ColoredPencil { width: f64, pressure: f64, paper: f64, basis: Affine },
    /// Artistic › Cutout: a flat piece for each area of one of `levels` (2..8) tones, with outlines
    /// as simple as `simplicity` (0..10) and as faithful as `fidelity` (1..3) say.
    Cutout { levels: f64, simplicity: f64, fidelity: f64 },
    /// Artistic › Dry Brush: small flat dabs with crisp borders; `size` (1..10) is the brush width,
    /// `detail` (0..10) how much detail is kept, `texture` (1..3) how strong the dabs' colours are.
    DryBrush { size: f64, detail: f64, texture: f64 },
    /// Artistic › Film Grain: each point mixed with a random tone as strongly as `grain` (0..20)
    /// says, the object's lightest tones lightened by `intensity` (0..10) over a range that
    /// `highlight` (0..20) widens.
    FilmGrain { grain: f64, highlight: f64, intensity: f64 },
    /// Artistic › Fresco: coarse dabs on dark plaster, the tones spread to black and white; the dabs
    /// widen with `brush_size` (1..10) and narrow with `brush_detail` (0..10), and `texture` (1..3)
    /// darkens busy areas and the rims of shapes beside lighter ones.
    Fresco { brush_size: f64, brush_detail: f64, texture: f64 },
    /// Artistic › Smudge Stick: the darker tones smudged into the lighter ones along short
    /// diagonal strokes `stroke` (0..10) long, the object's lightest tones lightened by `intensity`
    /// (0..10) over a range that `highlight` (0..20) widens, with the strokes turned by `basis`.
    SmudgeStick { stroke: f64, highlight: f64, intensity: f64, basis: Affine },
    /// Artistic › Sponge: flat blobs of a lighter and a darker tone, contrasting as `definition`
    /// (0..25) says, larger and darker with `brush` (0..10) and simpler with `smoothness` (1..15).
    Sponge { brush: f64, definition: f64, smoothness: f64 },
    /// Artistic › Watercolor: flat washes with dark borders and flecks, larger the smaller `detail` (1..14)
    /// is, the shadows deepened by `shadow` (0..10), and tide lines as strong as `texture` (1..3).
    Watercolor { detail: f64, shadow: f64, texture: u32 },
    /// Artistic › Neon Glow: the object in grays, with `colour` (straight RGB, 0..1) glowing in the
    /// light areas around darker ones (`size` 0 or above) or in the dark areas (below 0), spread by
    /// |`size`| (-24..24), as bright as `brightness` (0..50).
    NeonGlow { size: f64, brightness: f64, colour: [f32; 3] },
    /// Artistic › Paint Daubs: thick dabs `size` (1..50) points wide, sharpened by `sharpness`
    /// (0..40), with brush `kind`.
    PaintDaubs { size: f64, sharpness: f64, kind: PaintDaubBrush },
    /// Artistic › Palette Knife: flat patches about `stroke_size` (1..50) points wide;
    /// `stroke_detail` (1..3) keeps more of their outlines' detail when higher; `softness` (0..10)
    /// blurs them.
    PaletteKnife { stroke_size: f64, stroke_detail: f64, softness: f64 },
    /// Artistic › Plastic Wrap: highlights as strong as `highlight` (0..20) on a film that bulges
    /// over flat areas and folds over busy ones; `detail` (0..15) lets fainter edges shape it, and
    /// `smoothness` (1..15) widens its folds.
    PlasticWrap { highlight: f64, detail: f64, smoothness: f64 },
    /// Artistic › Poster Edges: tones posterized in 2^(`posterization` + 1) steps (0..6) with black
    /// lines on the edges, as thick as `thickness` (0..10) says and over fainter edges the higher
    /// `intensity` (0..10) is.
    PosterEdges { thickness: f64, intensity: f64, posterization: f64 },
    /// Artistic › Underpainting: colors laid in with a brush as wide as `brush_size` (0..40) says,
    /// with a `texture` surface (`scaling`, `relief`, `light`, `invert`) showing where they change,
    /// as strongly as `texture_coverage` (0..40) says and turned by `basis`.
    Underpainting { brush_size: f64, texture_coverage: f64, texture: Texture, scaling: f64, relief: f64, light: Light, invert: bool, basis: Affine },
    /// Artistic › Rough Pastels: colors dragged in diagonal strokes `length` (0..40) long, contrasting
    /// as `detail` (1..20) says, into the hollows of a [`Texture`] surface (a loaded one included)
    /// scaled by `scaling` (0.5..2), in relief as strong as `relief` (0..50) and lit from `light`;
    /// `invert` turns the surface's heights over, and `basis` turns the strokes and the surface.
    RoughPastels { length: f64, detail: f64, texture: Texture, scaling: f64, relief: f64, light: Light, invert: bool, basis: Affine },
    /// Blur › Radial Blur around its Blur Center, `center` (0..1 across and down the object's
    /// bounds; (0.5, 0.5) the object's centre): along arcs (spin, an arc of `amount`°) or along
    /// rays (zoom, the content scaled by up to about ±`amount`/2 %), averaging 4, 16 or 32 samples
    /// a pixel at 4 (Draft), 6 (Good) or 8 (Best) `passes`, which leaves a fine grain.
    RadialBlur { amount: f64, zoom: bool, passes: u32, center: [f64; 2] },
    /// Blur › Smart Blur (Normal mode): the colors blurred over about `radius` where they differ by
    /// less than the blur limit, within the object's outline; more `samples` (5, 7 or 9) blur
    /// it more often.
    /// Above 25, the blur limit grows more slowly at 5 times the square root of `threshold`
    /// (50 levels at 100), while edge modes compare with the full `threshold`.
    /// The Edge Only `mode` draws the edges that `threshold` and `radius` find (`blur::smart_edges`)
    /// in white on black, and Overlay Edge draws them in white over the Normal result.
    SmartBlur { radius: f64, threshold: f64, samples: u32, mode: SmartBlurMode },
    /// Brush Strokes › Accented Edges: the edges, about `width` (1..14) wide, accented towards
    /// white chalk or black ink as `brightness` (0..50) says; `smoothness` (1..15) softens them.
    AccentedEdges { width: f64, brightness: f64, smoothness: f64 },
    /// Brush Strokes › Angled Strokes: diagonal strokes `length` long, the light areas' and the
    /// dark areas' going opposite ways, split as `balance` (0..100) says, as crisp as `sharpness`
    /// (0..10), with its intrinsic axes carried by `basis`.
    AngledStrokes { balance: f64, length: f64, sharpness: f64, basis: Affine },
    /// Brush Strokes › Crosshatch: pencil hatching `length` long along both diagonals, as crisp
    /// as `sharpness` (0..20), in `strength` (1..3) passes, with its diagonals carried by `basis`.
    Crosshatch { length: f64, sharpness: f64, strength: u32, basis: Affine },
    /// Brush Strokes › Dark Strokes: short strokes towards black in the dark areas, long ones
    /// towards white in the light areas, split by `balance` (0..10), as dark as `black` (0..10)
    /// and as light as `white` (0..10), with the diagonals they run along carried by `basis`.
    DarkStrokes { balance: f64, black: f64, white: f64, basis: Affine },
    /// Brush Strokes › Ink Outlines: pen-and-ink outlines and strokes `length` long, the shadows
    /// darkened by `dark` (0..50) and the highlights lightened by `light` (0..50), with the
    /// diagonals the strokes run along carried by `basis`.
    InkOutlines { length: f64, dark: f64, light: f64, basis: Affine },
    /// Brush Strokes › Spatter: a spatter airbrush spraying within `radius` (0..25), its grains as
    /// smooth as `smoothness` (1..15).
    Spatter { radius: f64, smoothness: f64 },
    /// Brush Strokes › Sprayed Strokes: sprayed strokes `length` long along `direction`, scattered
    /// as `radius` (0..25) says.
    SprayedStrokes { length: f64, radius: f64, direction: StrokeDirection },
    /// Brush Strokes › Sumi-e: wet black brush strokes `width` (3..15) across on rice paper, as
    /// loaded as `pressure` (0..15) says, with `contrast` (0..40) and the diagonal they run along
    /// carried by `basis`.
    SumiE { width: f64, pressure: f64, contrast: f64, basis: Affine },
    /// Distort › Diffuse Glow: a wide glow turns the light areas white, from a brightness that
    /// `glow` (0..20) lowers and `clear` (0..20) raises, roughened by grain as strong as
    /// `graininess` (0..10).
    DiffuseGlow { graininess: f64, glow: f64, clear: f64 },
    /// Distort › Glass: the object seen through a `texture` surface (a built-in one, or an image
    /// the user loaded) scaled by `scaling` (0.5..2), bent by `distortion` (0..20), smoothed by
    /// `smoothness` (1..15), its heights turned over when `invert`, with the surface turned by
    /// `basis`. The object keeps its outline.
    Glass { distortion: f64, smoothness: f64, texture: GlassTexture, scaling: f64, invert: bool, basis: Affine },
    /// Distort › Ocean Ripple: patches of the object under ripples of `size` (1..15) take their
    /// colors from as far away as `magnitude` (0..20) says, with the ripples turned by `basis`. The
    /// object keeps its outline.
    OceanRipple { size: f64, magnitude: f64, basis: Affine },
    /// Sharpen › Unsharp Mask: colours pushed away from a Gaussian blur of σ = `radius` by `amount`
    /// (1 = 100 %), where they differ from it by at least `threshold` levels.
    UnsharpMask { amount: f64, radius: f64, threshold: f64 },
    /// Sketch › Chalk & Charcoal: white chalk in light areas and black charcoal in dark ones, in
    /// diagonal strokes on mid-gray paper; `chalk` and `charcoal` (0..20) set how much, `pressure`
    /// (0..5) the stroke weight and `basis` turns the strokes.
    ChalkCharcoal { chalk: f64, charcoal: f64, pressure: f64, basis: Affine },
    /// Sketch › Chrome: the tones as a polished surface that mirrors the object, with finer relief
    /// the higher `detail` (0..10) is, evened by `smoothness` (0..10).
    Chrome { detail: f64, smoothness: f64 },
    /// Sketch › Conté Crayon: dark areas in a black crayon, light areas in a white one, on mid-gray
    /// paper; `foreground` and `background` (0..20) set how far each crayon reaches into the
    /// midtones, and the paper is a `texture` surface scaled by `scaling` (0.5..2) that breaks both
    /// up as strongly as `relief` (0..50) says, lit from `light`, its heights turned over when
    /// `invert`. `basis` turns the paper.
    ConteCrayon { foreground: f64, background: f64, texture: Texture, scaling: f64, relief: f64, light: Light, invert: bool, basis: Affine },
    /// Sketch › Graphic Pen: fine black ink lines on white paper along `direction`, broken into
    /// longer strokes the higher `length` (1..15) is; `balance` (0..100) sets how much of the tone
    /// range takes ink.
    GraphicPen { length: f64, balance: f64, direction: StrokeDirection },
    /// Sketch › Halftone Pattern: the tones in grays under a soft `kind` screen, coarser the higher
    /// `size` (1..12) is, both hardened by `contrast` (0..50; 50 is pure black and white), with the
    /// screen turned by `basis`.
    HalftonePattern { size: f64, contrast: f64, kind: HalftonePattern, basis: Affine },
    /// Sketch › Note Paper: two grays of grainy paper, split at `balance` (0..50), roughened by
    /// `graininess` (0..10) and embossed as strongly as `relief` (0..50) says, with the paper and its
    /// light turned by `basis`.
    NotePaper { balance: f64, graininess: f64, relief: f64, basis: Affine },
    /// Sketch › Bas Relief: low relief lit from `light`, keeping the finer features as `detail`
    /// (1..15) says and rounded by `smoothness` (1..15).
    BasRelief { detail: f64, smoothness: f64, light: Light },
    /// Sketch › Charcoal: dark detailed areas hatched along both diagonals, as fine as `detail`
    /// (0..5) says, and lines along edges that rise to the right. Above 1, `thickness` (1..7) adds
    /// outlines inside dark flat areas, broader the higher it is; `balance` (0..100) sets how far into the lights the charcoal reaches.
    /// `basis` turns the hatching and the edges that get lines.
    Charcoal { thickness: f64, detail: f64, balance: f64, basis: Affine },
    /// Sketch › Photocopy: ink where a pixel is darker than its surroundings, which `detail`
    /// (1..24) widens, as dense as `darkness` (1..50) says.
    Photocopy { detail: f64, darkness: f64 },
    /// Sketch › Stamp: solid black and white, printing black as much as `balance` (0..50) says,
    /// its shapes rounded by `smoothness` (1..50).
    Stamp { balance: f64, smoothness: f64 },
    /// Sketch › Plaster: gray plaster lit from `light`, with tones below `image_balance` (1..50)
    /// standing up as black shapes, simplified by `smoothness` (1..15).
    Plaster { image_balance: f64, smoothness: f64, light: Light },
    /// Sketch › Reticulation: a clumped gray grain over dark shadows and light highlights. More of
    /// the midtones turn light the higher `density` (0..50) is; `foreground` (0..50) darkens the
    /// shadows and `background` (0..50) lightens the highlights.
    Reticulation { density: f64, foreground: f64, background: f64 },
    /// Sketch › Torn Edges: black and white with ragged edges, split at `image_balance` (0..50);
    /// `smoothness` (0..15) narrows the ragged edges and `contrast` (0..20) hardens them.
    TornEdges { image_balance: f64, smoothness: f64, contrast: f64 },
    /// Sketch › Water Paper: colors blend on damp paper and the dark ones creep along its
    /// horizontal and vertical fibers, as far as `fiber_length` (3..50) says; `brightness` and
    /// `contrast` (0..100; 50 leaves them) adjust the result, and `basis` turns the fibers.
    WaterPaper { fiber_length: f64, brightness: f64, contrast: f64, basis: Affine },
    /// Stylize › Glowing Edges: lines `width` (1..14) wide where a color channel changes, as bright
    /// as the change times `brightness` / 2, on black, with details smaller than `smoothness`
    /// smoothed away first.
    GlowingEdges { width: f64, brightness: f64, smoothness: f64 },
    /// Pixelate › Color Halftone: each colour channel screened at its angle (`angles`° of channels
    /// 1 to 4) into dots of up to `max_radius` pixels of the Document Raster Effects resolution
    /// ([`PixelSpace::line`] each), whose area follows the channel's strength.
    ColorHalftone { max_radius: f64, angles: [f64; 4] },
    /// Pixelate › Crystallize: polygons of solid color around random points about 0.7 `cell` apart,
    /// within the object's outline.
    Crystallize { cell: f64 },
    /// Pixelate › Mezzotint: every colour channel fully on or off against one random pattern, which
    /// `basis` turns.
    Mezzotint { kind: Mezzotint, basis: Affine },
    /// Pixelate › Pointillize: closely packed random dots `cell` across of the object's colours,
    /// each a little off, on a white canvas.
    Pointillize { cell: f64 },
    /// Texture › Craquelure: relief plaster lit from the top, cracks about `spacing` apart, as deep
    /// as `depth` (0..10) and as light as `brightness` (0..10). `basis` turns the cracks and the light.
    Craquelure { spacing: f64, depth: f64, brightness: f64, basis: Affine },
    /// Texture › Grain: noise of `kind` as strong as `intensity` (0..100), the image's contrast
    /// set by `contrast` (0..100, 50 leaves it), with the noise turned by `basis`.
    Grain { intensity: f64, contrast: f64, kind: Grain, basis: Affine },
    /// Texture › Mosaic Tiles: rough square tiles `tile` across with sunken grout `grout` wide
    /// (1..15), lightened by `lighten` (0..10), in relief lit from the top. `basis` turns the tiles and
    /// the light.
    MosaicTiles { tile: f64, grout: f64, lighten: f64, basis: Affine },
    /// Texture › Patchwork: squares `square` + 5 points across of the brightened colour around their
    /// centres, lit from the top as strongly as `relief` (0..25). `basis` turns the squares and the
    /// light.
    Patchwork { square: f64, relief: f64, basis: Affine },
    /// Texture › Stained Glass: panes about 2 `cell` across, leaded in black 0.8 `border` (1..20)
    /// wide, lit at the center by `light` (0..10), within the object's outline. `basis` turns the
    /// panes.
    StainedGlass { cell: f64, border: f64, light: f64, basis: Affine },
    /// Texture › Texturizer: a `texture` surface scaled by `scaling` (0.5..2), in relief as strong
    /// as `relief` (0..50), lit from `light`, its heights turned over when `invert`, with its
    /// surface axes carried by `basis`.
    Texturizer { texture: Texture, scaling: f64, relief: f64, light: Light, invert: bool, basis: Affine },
    /// Video › De-Interlace: the odd (or `even`) field lines made again from the others, by
    /// duplication or, with `interpolate`, by averaging. `basis` turns the lines.
    DeInterlace { even: bool, interpolate: bool, basis: Affine },
    /// Video › NTSC Colors: colors too saturated for a television signal darkened until they fit.
    NtscColors,
    /// Effect › SVG Filters: an SVG `<filter>` element run on the pixels.
    Svg(crate::svg_filter::SvgFilterFx),
}

/// What a raster's colour channels hold, for the filters that treat them apart (Color Halftone
/// screens each channel, Mezzotint thresholds each).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Channels {
    /// Red, green and blue light.
    #[default]
    Rgb,
    /// Screen colours of a CMYK document: treated as its cyan, magenta, yellow and black inks.
    Cmyk,
    /// The complemented C, M and Y inks (a CMYK document drawn ink plane by ink plane).
    CmyPlane,
    /// The complemented K ink, as a grey.
    KPlane,
}

/// Where a raster's pixels lie in the document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PixelSpace {
    /// Pixel coordinates (x right, y down, (0, 0) the top-left corner of the first pixel) →
    /// document coordinates.
    pub to_doc: Affine,
    /// The size of a pixel in document units.
    pub px: f64,
    /// The object's centre (document coordinates): where Radial Blur blurs around by default, and
    /// where the Pixelate filters' patterns are anchored (so they move with the object).
    pub center: Point,
    /// The width and height of the object's bounds (document units), centred on `center`: Radial
    /// Blur's Blur Center lies at a share of them. They can hold room that nothing paints, such as
    /// the room for the farthest miter of a stroke.
    pub size: Vec2,
    /// The object's painted bounds (document units), the box of what it paints. The filters that
    /// choose tones by their shares of the object, lay paper under it or draw along its sides go by
    /// these. `None`: `size` around `center`.
    pub painted: Option<Rect>,
    /// What the colour channels hold.
    pub channels: Channels,
    /// The height of a line of the document's raster grid (document units: 72 / Document Raster
    /// Effects Settings › Resolution), the fields De-Interlace works on.
    pub line: f64,
    /// How far the corners of the object's bounds lie from its centre (document units).
    pub extent: f64,
}

/// The part of a raster that art covers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArtBounds {
    /// The bounds of the art (document units).
    pub rect: Rect,
    /// Whether a pixel that the edge of the art cuts holds the share of the paint that it covers. Art
    /// drawn without anti-aliasing paints all of such a pixel or none of it.
    pub soft: bool,
}

impl PixelSpace {
    /// This space with the object's painted bounds as its `center` and `size`. A pattern keeps its
    /// place by the space itself.
    fn on_paint(&self) -> PixelSpace {
        let Some(painted) = self.painted.filter(|b| b.is_finite()) else { return *self };
        PixelSpace { center: painted.center(), size: painted.size().to_vec2(), ..*self }
    }

    /// This space with the document turned back by `basis` ([`pattern_turn`]) about the object's
    /// centre, so that a pattern laid out in it lies in the document as `basis` carries it. The
    /// space itself when the result has no finite inverse.
    fn carried(&self, basis: Affine) -> PixelSpace {
        if basis == Affine::IDENTITY {
            return *self;
        }
        let c = self.center.to_vec2();
        let to_doc = Affine::translate(c) * basis.inverse() * Affine::translate(-c) * self.to_doc;
        if to_doc.is_finite() && to_doc.inverse().is_finite() { PixelSpace { to_doc, ..*self } } else { *self }
    }

    /// [`carried`](Self::carried) for the lines of the document's raster grid. Quarter and half turns
    /// and reflections along the page's axes or diagonals take the lines to rows or columns of the
    /// grid, the nearest ones to where they lie when turned about the object's centre. Of two equally
    /// near, the one taken doesn't depend on rounding errors in the centre.
    fn carried_lines(&self, basis: Affine) -> PixelSpace {
        let turned = self.carried(basis);
        if basis == Affine::IDENTITY || !basis.as_coeffs()[..4].contains(&0.0) {
            return turned;
        }
        // How far from a line the turn leaves the page's origin, a corner of the grid.
        let origin = self.center - basis.inverse() * self.center;
        let nearest = (origin.y / self.line - 1e-6).round() * self.line;
        PixelSpace { to_doc: Affine::translate((0.0, nearest - origin.y)) * turned.to_doc, ..turned }
    }
}

/// Color Halftone's screen angle parameters with their defaults (degrees).
const SCREEN_ANGLES: [(&str, f64); 4] = [("channel1", 108.0), ("channel2", 162.0), ("channel3", 90.0), ("channel4", 45.0)];

/// Effect `id`'s parameters `p` (defaults merged in) as a [`PixelFx`]; `None` for other effects.
pub(crate) fn parse(id: &str, p: &Value) -> Option<PixelFx> {
    let quality = |levels: [(&str, u32); 3], default: u32| {
        let q = text(p, "quality", "");
        levels.iter().find(|(name, _)| name.eq_ignore_ascii_case(q)).map_or(default, |(_, v)| *v)
    };
    Some(match id {
        "artistic.coloredPencil" => PixelFx::ColoredPencil {
            width: num(p, "pencilWidth", 4.0).clamp(1.0, 24.0),
            pressure: num(p, "strokePressure", 8.0).clamp(0.0, 15.0),
            paper: num(p, "paperBrightness", 25.0).clamp(0.0, 50.0),
            basis: pattern_turn(p),
        },
        "artistic.cutout" => PixelFx::Cutout {
            levels: num(p, "levels", 4.0).round().clamp(2.0, 8.0),
            simplicity: num(p, "edgeSimplicity", 4.0).clamp(0.0, 10.0),
            fidelity: num(p, "edgeFidelity", 2.0).round().clamp(1.0, 3.0),
        },
        "artistic.dryBrush" => PixelFx::DryBrush {
            size: num(p, "brushSize", 2.0).clamp(1.0, 10.0),
            detail: num(p, "brushDetail", 8.0).clamp(0.0, 10.0),
            texture: num(p, "texture", 1.0).round().clamp(1.0, 3.0),
        },
        "artistic.neonGlow" => PixelFx::NeonGlow {
            size: num(p, "glowSize", 5.0).clamp(-24.0, 24.0),
            brightness: num(p, "glowBrightness", 15.0).clamp(0.0, 50.0),
            colour: crate::raster::color_param(p, vectorcraft_doc::color::Color::rgb(0.0, 0.0, 1.0)).to_rgb(),
        },
        "artistic.paletteKnife" => PixelFx::PaletteKnife {
            stroke_size: num(p, "strokeSize", 25.0).clamp(1.0, 50.0),
            stroke_detail: num(p, "strokeDetail", 3.0).clamp(1.0, 3.0),
            softness: num(p, "softness", 0.0).clamp(0.0, 10.0),
        },
        "artistic.posterEdges" => PixelFx::PosterEdges {
            thickness: num(p, "edgeThickness", 2.0).clamp(0.0, 10.0),
            intensity: num(p, "edgeIntensity", 1.0).clamp(0.0, 10.0),
            posterization: num(p, "posterization", 2.0).round().clamp(0.0, 6.0),
        },
        "artistic.filmGrain" => PixelFx::FilmGrain {
            grain: num(p, "grain", 4.0).clamp(0.0, 20.0),
            highlight: num(p, "highlightArea", 0.0).clamp(0.0, 20.0),
            intensity: num(p, "intensity", 10.0).clamp(0.0, 10.0),
        },
        "artistic.underpainting" => PixelFx::Underpainting {
            brush_size: num(p, "brushSize", 6.0).clamp(0.0, 40.0),
            texture_coverage: num(p, "textureCoverage", 16.0).clamp(0.0, 40.0),
            texture: Texture::parse(text(p, "texture", "canvas")),
            scaling: num(p, "scaling", 100.0).clamp(50.0, 200.0) / 100.0,
            relief: num(p, "relief", 4.0).clamp(0.0, 50.0),
            light: Light::parse(text(p, "lightDirection", "top")),
            invert: flag(p, "invert", false),
            basis: pattern_turn(p),
        },
        "artistic.roughPastels" => PixelFx::RoughPastels {
            length: num(p, "strokeLength", 6.0).clamp(0.0, 40.0),
            detail: num(p, "strokeDetail", 4.0).clamp(1.0, 20.0),
            texture: Texture::parse_with(text(p, "texture", "canvas"), p.get(TEXTURE_IMAGE).and_then(Value::as_str)),
            scaling: num(p, "scaling", 100.0).clamp(50.0, 200.0) / 100.0,
            relief: num(p, "relief", 20.0).clamp(0.0, 50.0),
            light: Light::parse(text(p, "lightDirection", "bottom")),
            invert: flag(p, "invert", false),
            basis: pattern_turn(p),
        },
        "artistic.fresco" => PixelFx::Fresco {
            brush_size: num(p, "brushSize", 2.0).clamp(1.0, 10.0),
            brush_detail: num(p, "brushDetail", 8.0).clamp(0.0, 10.0),
            texture: num(p, "texture", 1.0).round().clamp(1.0, 3.0),
        },
        "artistic.smudgeStick" => PixelFx::SmudgeStick {
            stroke: num(p, "strokeLength", 2.0).clamp(0.0, 10.0),
            highlight: num(p, "highlightArea", 0.0).clamp(0.0, 20.0),
            intensity: num(p, "intensity", 10.0).clamp(0.0, 10.0),
            basis: pattern_turn(p),
        },
        "artistic.sponge" => PixelFx::Sponge {
            brush: num(p, "brushSize", 2.0).clamp(0.0, 10.0),
            definition: num(p, "definition", 12.0).clamp(0.0, 25.0),
            smoothness: num(p, "smoothness", 5.0).clamp(1.0, 15.0),
        },
        "artistic.watercolor" => PixelFx::Watercolor {
            detail: num(p, "brushDetail", 9.0).clamp(1.0, 14.0),
            shadow: num(p, "shadowIntensity", 1.0).clamp(0.0, 10.0),
            texture: num(p, "texture", 1.0).clamp(1.0, 3.0).round() as u32,
        },
        "artistic.paintDaubs" => PixelFx::PaintDaubs {
            size: num(p, "brushSize", 8.0).clamp(1.0, 50.0),
            sharpness: num(p, "sharpness", 7.0).clamp(0.0, 40.0),
            kind: PaintDaubBrush::parse(text(p, "brushType", "simple")),
        },
        "artistic.plasticWrap" => PixelFx::PlasticWrap {
            highlight: num(p, "highlightStrength", 15.0).clamp(0.0, 20.0),
            detail: num(p, "detail", 9.0).clamp(0.0, 15.0),
            smoothness: num(p, "smoothness", 7.0).clamp(1.0, 15.0),
        },
        "blur.radial" => PixelFx::RadialBlur {
            amount: num(p, "amount", 10.0).clamp(1.0, 100.0),
            zoom: text(p, "method", "spin").eq_ignore_ascii_case("zoom"),
            passes: quality([("draft", 4), ("good", 6), ("best", 8)], 6),
            center: [num(p, "centerX", 0.5).clamp(0.0, 1.0), num(p, "centerY", 0.5).clamp(0.0, 1.0)],
        },
        "blur.smart" => PixelFx::SmartBlur {
            radius: num(p, "radius", 3.0).clamp(0.1, 100.0),
            threshold: num(p, "threshold", 25.0).clamp(0.1, 100.0),
            samples: quality([("low", 5), ("medium", 7), ("high", 9)], 7),
            mode: SmartBlurMode::parse(text(p, "blurMode", "normal")),
        },
        "brushStrokes.accentedEdges" => PixelFx::AccentedEdges {
            width: num(p, "edgeWidth", 2.0).clamp(1.0, 14.0),
            brightness: num(p, "edgeBrightness", 38.0).clamp(0.0, 50.0),
            smoothness: num(p, "smoothness", 5.0).clamp(1.0, 15.0),
        },
        "brushStrokes.angledStrokes" => PixelFx::AngledStrokes {
            balance: num(p, "directionBalance", 50.0).clamp(0.0, 100.0),
            length: num(p, "strokeLength", 15.0).clamp(3.0, 50.0),
            sharpness: num(p, "sharpness", 3.0).clamp(0.0, 10.0),
            basis: texture_basis(p),
        },
        "brushStrokes.crosshatch" => PixelFx::Crosshatch {
            length: num(p, "strokeLength", 9.0).clamp(3.0, 50.0),
            sharpness: num(p, "sharpness", 6.0).clamp(0.0, 20.0),
            strength: num(p, "strength", 1.0).clamp(1.0, 3.0).round() as u32,
            basis: texture_basis(p),
        },
        "brushStrokes.darkStrokes" => PixelFx::DarkStrokes {
            balance: num(p, "balance", 5.0).clamp(0.0, 10.0),
            black: num(p, "blackIntensity", 6.0).clamp(0.0, 10.0),
            white: num(p, "whiteIntensity", 2.0).clamp(0.0, 10.0),
            basis: texture_basis(p),
        },
        "brushStrokes.inkOutlines" => PixelFx::InkOutlines {
            length: num(p, "strokeLength", 4.0).clamp(1.0, 50.0),
            dark: num(p, "darkIntensity", 20.0).clamp(0.0, 50.0),
            light: num(p, "lightIntensity", 10.0).clamp(0.0, 50.0),
            basis: texture_basis(p),
        },
        "brushStrokes.spatter" => {
            PixelFx::Spatter { radius: num(p, "sprayRadius", 10.0).clamp(0.0, 25.0), smoothness: num(p, "smoothness", 5.0).clamp(1.0, 15.0) }
        }
        "brushStrokes.sprayedStrokes" => PixelFx::SprayedStrokes {
            length: num(p, "strokeLength", 12.0).clamp(0.0, 20.0),
            radius: num(p, "sprayRadius", 7.0).clamp(0.0, 25.0),
            direction: StrokeDirection::parse(text(p, "strokeDirection", "rightDiagonal")),
        },
        "brushStrokes.sumiE" => PixelFx::SumiE {
            width: num(p, "strokeWidth", 10.0).clamp(3.0, 15.0),
            pressure: num(p, "strokePressure", 2.0).clamp(0.0, 15.0),
            contrast: num(p, "contrast", 16.0).clamp(0.0, 40.0),
            basis: texture_basis(p),
        },
        "distort.diffuseGlow" => PixelFx::DiffuseGlow {
            graininess: num(p, "graininess", 6.0).clamp(0.0, 10.0),
            glow: num(p, "glowAmount", 10.0).clamp(0.0, 20.0),
            clear: num(p, "clearAmount", 15.0).clamp(0.0, 20.0),
        },
        "distort.glass" => PixelFx::Glass {
            distortion: num(p, "distortion", 5.0).clamp(0.0, 20.0),
            smoothness: num(p, "smoothness", 3.0).clamp(1.0, 15.0),
            texture: GlassTexture::parse_with(text(p, "texture", "frosted"), p.get(TEXTURE_IMAGE).and_then(Value::as_str)),
            scaling: num(p, "scaling", 100.0).clamp(50.0, 200.0) / 100.0,
            invert: flag(p, "invert", false),
            basis: pattern_turn(p),
        },
        "distort.oceanRipple" => PixelFx::OceanRipple {
            size: num(p, "rippleSize", 9.0).clamp(1.0, 15.0),
            magnitude: num(p, "rippleMagnitude", 9.0).clamp(0.0, 20.0),
            basis: pattern_turn(p),
        },
        "sharpen.unsharpMask" => PixelFx::UnsharpMask {
            amount: num(p, "amount", 50.0).clamp(1.0, 500.0) / 100.0,
            radius: num(p, "radius", 1.0).clamp(0.1, 250.0),
            threshold: num(p, "threshold", 0.0).clamp(0.0, 255.0),
        },
        "sketch.chalkCharcoal" => PixelFx::ChalkCharcoal {
            chalk: num(p, "chalkArea", 6.0).clamp(0.0, 20.0),
            charcoal: num(p, "charcoalArea", 6.0).clamp(0.0, 20.0),
            pressure: num(p, "strokePressure", 1.0).clamp(0.0, 5.0),
            basis: pattern_turn(p),
        },
        "sketch.chrome" => PixelFx::Chrome { detail: num(p, "detail", 4.0).clamp(0.0, 10.0), smoothness: num(p, "smoothness", 7.0).clamp(0.0, 10.0) },
        "sketch.conteCrayon" => PixelFx::ConteCrayon {
            foreground: num(p, "foregroundLevel", 11.0).clamp(0.0, 20.0),
            background: num(p, "backgroundLevel", 7.0).clamp(0.0, 20.0),
            texture: Texture::parse(text(p, "texture", "canvas")),
            scaling: num(p, "scaling", 100.0).clamp(50.0, 200.0) / 100.0,
            relief: num(p, "relief", 4.0).clamp(0.0, 50.0),
            light: Light::parse(text(p, "lightDirection", "top")),
            invert: flag(p, "invert", false),
            basis: pattern_turn(p),
        },
        "sketch.graphicPen" => PixelFx::GraphicPen {
            length: num(p, "strokeLength", 15.0).clamp(1.0, 15.0),
            balance: num(p, "lightDarkBalance", 50.0).clamp(0.0, 100.0),
            direction: StrokeDirection::parse(text(p, "strokeDirection", "rightDiagonal")),
        },
        "sketch.halftonePattern" => PixelFx::HalftonePattern {
            size: num(p, "size", 1.0).clamp(1.0, 12.0),
            contrast: num(p, "contrast", 5.0).clamp(0.0, 50.0),
            kind: HalftonePattern::parse(text(p, "patternType", "dot")),
            basis: pattern_turn(p),
        },
        "sketch.notePaper" => PixelFx::NotePaper {
            balance: num(p, "imageBalance", 25.0).clamp(0.0, 50.0),
            graininess: num(p, "graininess", 10.0).clamp(0.0, 10.0),
            relief: num(p, "relief", 11.0).clamp(0.0, 50.0),
            basis: pattern_turn(p),
        },
        "sketch.basRelief" => PixelFx::BasRelief {
            detail: num(p, "detail", 13.0).clamp(1.0, 15.0),
            smoothness: num(p, "smoothness", 3.0).clamp(1.0, 15.0),
            light: Light::parse(text(p, "lightDirection", "bottom")),
        },
        "sketch.charcoal" => PixelFx::Charcoal {
            thickness: num(p, "thickness", 1.0).clamp(1.0, 7.0),
            detail: num(p, "detail", 5.0).clamp(0.0, 5.0),
            balance: num(p, "lightDarkBalance", 50.0).clamp(0.0, 100.0),
            basis: pattern_turn(p),
        },
        "sketch.photocopy" => {
            PixelFx::Photocopy { detail: num(p, "detail", 7.0).clamp(1.0, 24.0), darkness: num(p, "darkness", 8.0).clamp(1.0, 50.0) }
        }
        "sketch.stamp" => {
            PixelFx::Stamp { balance: num(p, "lightDarkBalance", 25.0).clamp(0.0, 50.0), smoothness: num(p, "smoothness", 5.0).clamp(1.0, 50.0) }
        }
        "sketch.plaster" => PixelFx::Plaster {
            image_balance: num(p, "imageBalance", 20.0).clamp(1.0, 50.0),
            smoothness: num(p, "smoothness", 2.0).clamp(1.0, 15.0),
            light: Light::parse(text(p, "lightDirection", "top")),
        },
        "sketch.reticulation" => PixelFx::Reticulation {
            density: num(p, "density", 12.0).clamp(0.0, 50.0),
            foreground: num(p, "foregroundLevel", 40.0).clamp(0.0, 50.0),
            background: num(p, "backgroundLevel", 5.0).clamp(0.0, 50.0),
        },
        "sketch.tornEdges" => PixelFx::TornEdges {
            image_balance: num(p, "imageBalance", 25.0).clamp(0.0, 50.0),
            smoothness: num(p, "smoothness", 11.0).clamp(0.0, 15.0),
            contrast: num(p, "contrast", 17.0).clamp(0.0, 20.0),
        },
        "sketch.waterPaper" => PixelFx::WaterPaper {
            fiber_length: num(p, "fiberLength", 15.0).clamp(3.0, 50.0),
            brightness: num(p, "brightness", 60.0).clamp(0.0, 100.0),
            contrast: num(p, "contrast", 80.0).clamp(0.0, 100.0),
            basis: pattern_turn(p),
        },
        "stylize.glowingEdges" => PixelFx::GlowingEdges {
            width: num(p, "edgeWidth", 2.0).clamp(1.0, 14.0),
            brightness: num(p, "edgeBrightness", 6.0).clamp(0.0, 20.0),
            smoothness: num(p, "smoothness", 5.0).clamp(1.0, 15.0),
        },
        "pixelate.colorHalftone" => PixelFx::ColorHalftone {
            max_radius: num(p, "maxRadius", 8.0).clamp(4.0, 127.0),
            angles: SCREEN_ANGLES.map(|(k, d)| num(p, k, d).clamp(-360.0, 360.0)),
        },
        "pixelate.crystallize" => PixelFx::Crystallize { cell: num(p, "cellSize", 10.0).clamp(3.0, 300.0) },
        "pixelate.mezzotint" => PixelFx::Mezzotint { kind: Mezzotint::parse(text(p, "type", "fineDots")), basis: pattern_turn(p) },
        "pixelate.pointillize" => PixelFx::Pointillize { cell: num(p, "cellSize", 5.0).clamp(3.0, 300.0) },
        "texture.craquelure" => PixelFx::Craquelure {
            spacing: num(p, "crackSpacing", 15.0).clamp(2.0, 100.0),
            depth: num(p, "crackDepth", 6.0).clamp(0.0, 10.0),
            brightness: num(p, "crackBrightness", 9.0).clamp(0.0, 10.0),
            basis: pattern_turn(p),
        },
        "texture.grain" => PixelFx::Grain {
            intensity: num(p, "intensity", 40.0).clamp(0.0, 100.0),
            contrast: num(p, "contrast", 50.0).clamp(0.0, 100.0),
            kind: Grain::parse(text(p, "grainType", "regular")),
            basis: pattern_turn(p),
        },
        "texture.mosaicTiles" => PixelFx::MosaicTiles {
            tile: TILE_SIZE.drawn(p),
            grout: GROUT_WIDTH.drawn(p),
            lighten: num(p, "lightenGrout", 9.0).clamp(0.0, 10.0),
            basis: pattern_turn(p),
        },
        "texture.patchwork" => {
            let (least, most) = SQUARE_SIZE.limits;
            PixelFx::Patchwork {
                square: SQUARE_SIZE.drawn(p).clamp(least, most),
                relief: num(p, "relief", 8.0).clamp(0.0, 25.0),
                basis: pattern_turn(p),
            }
        }
        "texture.stainedGlass" => PixelFx::StainedGlass {
            cell: num(p, "cellSize", 10.0).clamp(2.0, 50.0),
            border: num(p, "borderThickness", 4.0).clamp(1.0, 20.0),
            light: num(p, "lightIntensity", 3.0).clamp(0.0, 10.0),
            basis: pattern_turn(p),
        },
        "texture.texturizer" => PixelFx::Texturizer {
            texture: Texture::parse_with(text(p, "texture", "canvas"), p.get(TEXTURE_IMAGE).and_then(Value::as_str)),
            scaling: num(p, "scaling", 100.0).clamp(50.0, 200.0) / 100.0,
            relief: num(p, "relief", 4.0).clamp(0.0, 50.0),
            light: Light::parse(text(p, "lightDirection", "top")),
            invert: flag(p, "invert", false),
            basis: texture_basis(p),
        },
        "video.deinterlace" => PixelFx::DeInterlace {
            even: text(p, "eliminate", "odd").eq_ignore_ascii_case("even"),
            interpolate: text(p, "create", "duplication").eq_ignore_ascii_case("interpolation"),
            basis: pattern_turn(p),
        },
        "video.ntscColors" => PixelFx::NtscColors,
        crate::SVG_FILTER => PixelFx::Svg(crate::svg_filter::SvgFilterFx::parse(p)?),
        _ => return None,
    })
}

impl PixelFx {
    /// Whether the effect paints only where its input has pixels, so a transparent input stays
    /// transparent. An SVG filter can paint without any, as one with an `feFlood` does.
    pub(crate) fn needs_paint(&self) -> bool {
        !matches!(self, PixelFx::Svg(_))
    }

    /// How far beyond `bounds` (the content's, document units) the effect can paint.
    pub fn outset(&self, bounds: Rect) -> f64 {
        match *self {
            // A rotated corner reaches the circle about the Blur Center through the farthest corner.
            PixelFx::RadialBlur { zoom: false, center, .. } => {
                let (far, near) = blur::center_reach(bounds, center);
                (far - near).max(0.0)
            }
            PixelFx::RadialBlur { amount, zoom: true, center, .. } => blur::center_reach(bounds, center).0 * (blur::zoom_extent(amount).exp() - 1.0),
            // These keep the object's coverage.
            PixelFx::SmartBlur { .. } | PixelFx::Crystallize { .. } | PixelFx::StainedGlass { .. } => 0.0,
            // The Brush Strokes filters keep the object's shape.
            PixelFx::AccentedEdges { .. }
            | PixelFx::AngledStrokes { .. }
            | PixelFx::Crosshatch { .. }
            | PixelFx::DarkStrokes { .. }
            | PixelFx::InkOutlines { .. }
            | PixelFx::Spatter { .. }
            | PixelFx::SprayedStrokes { .. }
            | PixelFx::SumiE { .. } => 0.0,
            // These four keep the object's coverage.
            PixelFx::DiffuseGlow { .. } | PixelFx::Glass { .. } | PixelFx::OceanRipple { .. } | PixelFx::GlowingEdges { .. } => 0.0,
            PixelFx::UnsharpMask { .. }
            | PixelFx::ChalkCharcoal { .. }
            | PixelFx::Chrome { .. }
            | PixelFx::ConteCrayon { .. }
            | PixelFx::GraphicPen { .. }
            | PixelFx::HalftonePattern { .. }
            | PixelFx::NotePaper { .. }
            | PixelFx::Plaster { .. }
            | PixelFx::Reticulation { .. }
            | PixelFx::TornEdges { .. }
            | PixelFx::WaterPaper { .. } => 0.0,
            PixelFx::BasRelief { .. } | PixelFx::Charcoal { .. } | PixelFx::Photocopy { .. } | PixelFx::Stamp { .. } => 0.0,
            // These keep the object's coverage.
            PixelFx::SmudgeStick { .. }
            | PixelFx::Sponge { .. }
            | PixelFx::Watercolor { .. }
            | PixelFx::PaintDaubs { .. }
            | PixelFx::PaletteKnife { .. } => 0.0,
            PixelFx::FilmGrain { .. }
            | PixelFx::ColoredPencil { .. }
            | PixelFx::Fresco { .. }
            | PixelFx::Cutout { .. }
            | PixelFx::DryBrush { .. }
            | PixelFx::NeonGlow { .. }
            | PixelFx::PlasticWrap { .. }
            | PixelFx::PosterEdges { .. }
            | PixelFx::RoughPastels { .. }
            | PixelFx::Underpainting { .. }
            | PixelFx::ColorHalftone { .. }
            | PixelFx::Mezzotint { .. }
            | PixelFx::Craquelure { .. }
            | PixelFx::Grain { .. }
            | PixelFx::MosaicTiles { .. }
            | PixelFx::Patchwork { .. }
            | PixelFx::Pointillize { .. }
            | PixelFx::Texturizer { .. }
            | PixelFx::DeInterlace { .. }
            | PixelFx::NtscColors => 0.0,
            PixelFx::Svg(ref f) => f.outset(bounds),
        }
    }

    /// How far (document units) the effect carries the colors of content that covers `bounds`, with
    /// lines of the raster grid `line` apart: past it, as the blurs and SVG filters do
    /// ([`Self::outset`]), or within the object's shape. The filters that take their colors or tones
    /// from all of the object carry them across it.
    pub fn carries(&self, bounds: Rect, line: f64) -> f64 {
        let whole = bounds.width().max(bounds.height()).max(0.0);
        match *self {
            PixelFx::RadialBlur { amount, zoom: false, center, .. } => {
                let (far, _) = blur::center_reach(bounds, center);
                blur::spin_chord(far, amount).max(self.outset(bounds))
            }
            PixelFx::RadialBlur { zoom: true, .. } | PixelFx::Svg(_) => self.outset(bounds),
            // The flat colors of Cutout's pieces, the tones that Fresco and Watercolor spread by how much
            // of the object has them, and the places that Chrome mirrors.
            PixelFx::Cutout { .. } | PixelFx::Fresco { .. } | PixelFx::Watercolor { .. } | PixelFx::Chrome { .. } => whole,
            // The tones that turn black and white, or that Intensity lightens, depend on how much of the
            // object has them.
            PixelFx::DarkStrokes { .. } | PixelFx::InkOutlines { .. } | PixelFx::SumiE { .. } => whole,
            PixelFx::SmudgeStick { intensity, .. } | PixelFx::FilmGrain { intensity, .. } if intensity > 0.0 => whole,
            PixelFx::SmudgeStick { stroke, .. } => paint::smudge_reach(stroke),
            PixelFx::BasRelief { detail, smoothness, .. } => sketch_relief::relief_carry(detail, smoothness),
            PixelFx::NotePaper { .. } => sketch_relief::NEAR,
            PixelFx::Plaster { smoothness, .. } => sketch_relief::plaster_carry(smoothness),
            PixelFx::TornEdges { smoothness, .. } => sketch_relief::torn_carry(smoothness),
            // These change each pixel by itself.
            PixelFx::FilmGrain { .. } | PixelFx::Mezzotint { .. } | PixelFx::Grain { .. } | PixelFx::Texturizer { .. } | PixelFx::NtscColors => 0.0,
            PixelFx::ChalkCharcoal { .. } => sketch::chalk_carry(),
            PixelFx::HalftonePattern { size, .. } => 3.0 * sketch::halftone_soft(size),
            PixelFx::WaterPaper { fiber_length, .. } => sketch::water_carry(fiber_length),
            PixelFx::ConteCrayon { .. } => 3.0 * sketch::CONTE_SOFT,
            PixelFx::GraphicPen { .. } => 3.0 * brushstrokes::PEN_SURROUNDINGS,
            PixelFx::Reticulation { .. } => sketch::reticulation_carry(),
            PixelFx::Charcoal { thickness, detail, .. } => sketch_ink::charcoal_carry(thickness, detail),
            PixelFx::Photocopy { detail, .. } => 3.0 * sketch_ink::copy_surroundings(detail),
            // Without depth there are neither cracks nor relief.
            PixelFx::Craquelure { depth, .. } if depth <= 0.0 => 0.0,
            PixelFx::AccentedEdges { .. }
            | PixelFx::AngledStrokes { .. }
            | PixelFx::ColoredPencil { .. }
            | PixelFx::Crosshatch { .. }
            | PixelFx::NeonGlow { .. }
            | PixelFx::PlasticWrap { .. }
            | PixelFx::PosterEdges { .. }
            | PixelFx::RoughPastels { .. }
            | PixelFx::Spatter { .. }
            | PixelFx::SprayedStrokes { .. }
            | PixelFx::Stamp { .. }
            | PixelFx::Underpainting { .. }
            | PixelFx::DiffuseGlow { .. }
            | PixelFx::Glass { .. }
            | PixelFx::OceanRipple { .. }
            | PixelFx::GlowingEdges { .. }
            | PixelFx::UnsharpMask { .. }
            | PixelFx::SmartBlur { .. }
            | PixelFx::Crystallize { .. }
            | PixelFx::Pointillize { .. }
            | PixelFx::Patchwork { .. }
            | PixelFx::StainedGlass { .. }
            | PixelFx::Craquelure { .. }
            | PixelFx::Sponge { .. }
            | PixelFx::PaintDaubs { .. }
            | PixelFx::PaletteKnife { .. }
            | PixelFx::DryBrush { .. }
            | PixelFx::ColorHalftone { .. }
            | PixelFx::MosaicTiles { .. }
            | PixelFx::DeInterlace { .. } => self.reach(line).unwrap_or(0.0),
        }
    }

    /// How far (document units) from a pixel the content that decides it lies, with lines of the
    /// raster grid `line` apart ([`PixelSpace::line`]); `None` when that is anywhere in the object
    /// (Radial Blur, the filters that turn a share of the object's tones black or white, and those
    /// that measure where the object ends). It holds for pixels up to a point in size: larger ones
    /// reach farther, as the filters read whole pixels. A step narrower than a pixel reads the
    /// adjacent pixel beyond this distance ([`super::RasterFx::narrow_step_extra`]).
    pub fn reach(&self, line: f64) -> Option<f64> {
        match *self {
            PixelFx::RadialBlur { .. } => None,
            // Which tones they lighten depends on how much of the whole object has them.
            PixelFx::SmudgeStick { intensity, .. } | PixelFx::FilmGrain { intensity, .. } if intensity > 0.0 => None,
            PixelFx::SmartBlur { radius, samples, mode, .. } => {
                let (blur, edges) = (blur::smart_reach(radius, samples), blur::edge_reach(radius, samples));
                Some(match mode {
                    SmartBlurMode::Normal => blur,
                    SmartBlurMode::EdgeOnly => edges,
                    SmartBlurMode::OverlayEdge => blur.max(edges),
                })
            }
            PixelFx::SmudgeStick { stroke, .. } => Some(paint::smudge_reach(stroke)),
            PixelFx::Sponge { brush, smoothness, .. } => Some(paint::sponge_reach(brush, smoothness)),
            PixelFx::AccentedEdges { width, smoothness, .. } => Some(brushstrokes::accent_reach(width, smoothness)),
            PixelFx::PaletteKnife { stroke_size, stroke_detail, softness } => {
                Some(artistic::palette_knife_reach(stroke_size, stroke_detail, softness))
            }
            // The strokes, and the softened tones that choose them.
            PixelFx::AngledStrokes { length, .. } => Some(brushstrokes::diagonal_reach(length, 1)),
            PixelFx::RoughPastels { length, .. } => Some(drawn::rough_pastels_reach(length)),
            PixelFx::Crosshatch { length, strength, .. } => Some(brushstrokes::crosshatch_reach(length, strength)),
            // Which tones turn black and white depends on how much of the whole object has them.
            PixelFx::DarkStrokes { .. } | PixelFx::InkOutlines { .. } | PixelFx::SumiE { .. } => None,
            PixelFx::Spatter { radius, .. } => Some(brushstrokes::spatter_reach(radius)),
            PixelFx::SprayedStrokes { radius, .. } => Some(brushstrokes::spray_reach(radius)),
            PixelFx::DiffuseGlow { glow, .. } => Some(if glow > 0.0 { 3.0 * distort::GLOW_SPREAD } else { 0.0 }),
            PixelFx::Glass { distortion, .. } => Some(distort::glass_shift(distortion)),
            // As far as the ripples shift each way at once.
            PixelFx::OceanRipple { size, magnitude, .. } => Some(std::f64::consts::SQRT_2 * distort::ripple_shift(size, magnitude)),
            PixelFx::GlowingEdges { width, smoothness, .. } => Some(edges::glow_reach(width, smoothness)),
            PixelFx::UnsharpMask { radius, .. } => Some(3.0 * radius),
            PixelFx::Stamp { smoothness, .. } => Some(sketch_ink::stamp_reach(smoothness)),
            // The cells around the pixel's, and the cells around theirs.
            // (Without a usable grid there are no dots: see `pixelate::color_halftone`.)
            PixelFx::ColorHalftone { max_radius, .. } => {
                Some(3.0 * std::f64::consts::SQRT_2 * max_radius * line).filter(|d| d.is_finite()).or(Some(0.0))
            }
            // The points of the crystals or panes, and the softened color around them.
            PixelFx::Crystallize { cell } => Some(pixelate::crystallize_reach(cell)),
            PixelFx::StainedGlass { cell, .. } => Some(texture::glass_reach(cell)),
            PixelFx::ColoredPencil { width, .. } => Some(drawn::colored_pencil_reach(width)),
            PixelFx::PlasticWrap { smoothness, .. } => Some(drawn::plastic_wrap_reach(smoothness)),
            PixelFx::FilmGrain { .. } | PixelFx::Mezzotint { .. } => Some(0.0),
            PixelFx::DryBrush { size, detail, .. } => Some(artistic::dry_brush_reach(size, detail)),
            PixelFx::PaintDaubs { size, kind, .. } => Some(artistic::paint_daub_reach(size, kind)),
            // Cutout's pieces and the tones Fresco and Watercolor spread come from the whole object.
            // The Sketch filters but Stamp measure where the object ends.
            PixelFx::Cutout { .. }
            | PixelFx::Fresco { .. }
            | PixelFx::Watercolor { .. }
            | PixelFx::BasRelief { .. }
            | PixelFx::ChalkCharcoal { .. }
            | PixelFx::Charcoal { .. }
            | PixelFx::Chrome { .. }
            | PixelFx::ConteCrayon { .. }
            | PixelFx::GraphicPen { .. }
            | PixelFx::HalftonePattern { .. }
            | PixelFx::NotePaper { .. }
            | PixelFx::Photocopy { .. }
            | PixelFx::Plaster { .. }
            | PixelFx::Reticulation { .. }
            | PixelFx::TornEdges { .. }
            | PixelFx::WaterPaper { .. } => None,
            // The softened tones around the pixel.
            PixelFx::NeonGlow { size, .. } => Some(drawn::neon_glow_reach(size)),
            PixelFx::PosterEdges { thickness, .. } => Some(drawn::poster_edges_reach(thickness)),
            // The brush, and the colors it leaves out.
            PixelFx::Underpainting { brush_size, .. } => Some(drawn::underpainting_reach(brush_size)),
            // The dots' points, and the softened colour around them.
            PixelFx::Pointillize { cell } => Some(pixelate::pointillize_reach(cell)),
            // The softened tones around the pixel, and the slope of the surface there.
            PixelFx::Craquelure { spacing, .. } => Some(plaster::craquelure_reach(spacing)),
            PixelFx::MosaicTiles { .. } => Some(plaster::RELIEF_REACH),
            PixelFx::Grain { .. } | PixelFx::Texturizer { .. } => Some(0.0),
            // The centres of the squares above and below, and the softened colour around them.
            PixelFx::Patchwork { square, .. } => Some(plaster::patchwork_reach(square)),
            // The lines on either side, as far as their middle.
            PixelFx::DeInterlace { .. } => Some(2.0 * line.min(video::MAX_LINE)),
            PixelFx::NtscColors => Some(0.0),
            // A filter's object bounding box is the whole object's.
            PixelFx::Svg(_) => None,
        }
    }

    /// How far (document units) each step looks where the effect reads around a pixel what an earlier
    /// step made, or reads its blurred colors some way off. [`Self::reach`] holds them all, for pixels
    /// narrower than each. Empty for the effects with one step or none.
    pub(crate) fn steps(&self) -> Vec<f64> {
        match *self {
            PixelFx::Craquelure { spacing, .. } => plaster::craquelure_steps(spacing).to_vec(),
            // The pixels that tell where an outline runs, and the rounding of up to four windows to
            // whole pixels, a quarter of a pixel each.
            PixelFx::DryBrush { .. } | PixelFx::PaletteKnife { .. } | PixelFx::Sponge { .. } => vec![brushstrokes::MARGIN; 2],
            // The neighbors that sharpen the dabs too.
            PixelFx::PaintDaubs { .. } => vec![brushstrokes::MARGIN; 3],
            // The pixels that tell where an outline runs, those that join a thin mark, and the rounding
            // of a stroke, and of the window that clears specks, to whole pixels.
            PixelFx::SmudgeStick { .. } => vec![brushstrokes::MARGIN; 3],
            PixelFx::Stamp { smoothness, .. } => sketch_ink::stamp_steps(smoothness).to_vec(),
            PixelFx::NeonGlow { size, .. } => drawn::neon_glow_steps(size).to_vec(),
            PixelFx::PosterEdges { .. } => drawn::poster_edges_steps().to_vec(),
            PixelFx::ColoredPencil { width, .. } => drawn::colored_pencil_steps(width).to_vec(),
            PixelFx::PlasticWrap { smoothness, .. } => drawn::plastic_wrap_steps(smoothness).to_vec(),
            PixelFx::Underpainting { .. } => drawn::underpainting_steps().to_vec(),
            PixelFx::Pointillize { .. } | PixelFx::Crystallize { .. } | PixelFx::StainedGlass { .. } => vec![pixelate::CELL_SOFT],
            _ => vec![],
        }
    }

    /// How many pixels, on top of [`Self::reach`] or [`Self::carries`], the effect looks across
    /// whatever their size: the neighboring cells of the Brush Strokes filters and the finest marks
    /// of the Sketch filters are pixels where a pixel is wider than a point, as in a view zoomed out.
    /// Glowing Edges' lines read a further pixel in part, and Glass, Ocean Ripple, Crystallize,
    /// Pointillize, Stained Glass and Patchwork take the pixel that holds a point, whose center lies up
    /// to half a pixel farther each way. The softenings and slopes of the other Sketch filters take in
    /// the pixels beside a pixel ([`sketch_relief::SOFT_PIXELS`]). Glowing Edges and Diffuse Glow work on
    /// tones that the coverage a few pixels away decides ([`paper::TONE_PIXELS`]). Spin and zoom
    /// Radial Blur use bilinear interpolation, which reads pixel centers up to one pixel farther
    /// along each axis (√2 pixels diagonally).
    pub fn pixels_around(&self) -> f64 {
        match *self {
            PixelFx::RadialBlur { amount, .. } if amount > 0.0 => std::f64::consts::SQRT_2,
            PixelFx::Crystallize { .. } | PixelFx::Pointillize { .. } | PixelFx::StainedGlass { .. } | PixelFx::Patchwork { .. } => {
                std::f64::consts::FRAC_1_SQRT_2
            }
            PixelFx::GlowingEdges { .. } => 1.0 + paper::TONE_PIXELS,
            PixelFx::DiffuseGlow { glow, .. } if glow > 0.0 => paper::TONE_PIXELS,
            PixelFx::Glass { distortion, .. } if distortion > 0.0 => std::f64::consts::FRAC_1_SQRT_2,
            PixelFx::OceanRipple { magnitude, .. } if magnitude > 0.0 => std::f64::consts::FRAC_1_SQRT_2,
            PixelFx::BasRelief { .. } => sketch_relief::RELIEF_PIXELS,
            PixelFx::NotePaper { .. } => sketch_relief::PAPER_PIXELS,
            PixelFx::Plaster { .. } => sketch_relief::PLASTER_PIXELS,
            PixelFx::TornEdges { .. }
            | PixelFx::HalftonePattern { .. }
            | PixelFx::ConteCrayon { .. }
            | PixelFx::GraphicPen { .. }
            | PixelFx::Photocopy { .. } => sketch_relief::SOFT_PIXELS,
            PixelFx::Reticulation { .. } => sketch::MEDIAN_MARKS,
            // The tones spread by a mark before the strokes are drawn.
            PixelFx::ChalkCharcoal { .. } => 1.0 + sketch::MARKS_AROUND,
            PixelFx::Charcoal { .. } | PixelFx::WaterPaper { .. } => sketch::MARKS_AROUND,
            PixelFx::AccentedEdges { .. } => brushstrokes::ACCENT_CELLS,
            PixelFx::AngledStrokes { .. } => brushstrokes::diagonal_cells(1),
            PixelFx::Crosshatch { strength, .. } => brushstrokes::diagonal_cells(strength),
            PixelFx::DarkStrokes { .. } => brushstrokes::diagonal_cells(1),
            PixelFx::InkOutlines { .. } | PixelFx::SumiE { .. } => brushstrokes::INK_CELLS,
            PixelFx::Spatter { .. } | PixelFx::SprayedStrokes { .. } => brushstrokes::SCATTER_CELLS,
            _ => 0.0,
        }
    }

    /// Run the effect on `data`, `w` × `h` premultiplied RGBA8 pixels lying in the document as
    /// `space` says, of art that fills them. Does nothing when the sizes don't match.
    pub fn apply(&self, data: &mut [u8], w: usize, h: usize, space: &PixelSpace) {
        self.apply_to(data, (w, h), space, None);
    }

    /// [`Self::apply`] for art that covers `bounds` (document units) of the pixels, where a border of
    /// empty ones can lie around it: De-Interlace takes no line from outside them.
    pub fn apply_to(&self, data: &mut [u8], (w, h): (usize, usize), space: &PixelSpace, bounds: Option<ArtBounds>) {
        if let PixelFx::Svg(f) = self {
            return f.apply(data, w, h, space);
        }
        let Some(px) = pixels(data, w, h) else { return };
        let to_px = |len: f64| len / space.px.max(1e-9);
        match *self {
            PixelFx::ColoredPencil { width, pressure, paper, basis } => drawn::colored_pencil(px, w, h, space, (width, pressure, paper), basis),
            PixelFx::Cutout { levels, simplicity, fidelity } => cutout::cutout(px, w, h, space, levels, simplicity, fidelity),
            PixelFx::DryBrush { size, detail, texture } => artistic::dry_brush(px, w, h, space, size, detail, texture),
            PixelFx::FilmGrain { grain, highlight, intensity } => artistic::film_grain(px, w, h, space, grain, highlight, intensity),
            PixelFx::Fresco { brush_size, brush_detail, texture } => artistic::fresco(px, w, h, space, brush_size, brush_detail, texture),
            PixelFx::SmudgeStick { stroke, highlight, intensity, basis } => {
                paint::smudge_stick(px, w, h, space, (stroke, highlight, intensity), basis);
            }
            PixelFx::Sponge { brush, definition, smoothness } => paint::sponge(px, w, h, space, brush, definition, smoothness),
            PixelFx::Watercolor { detail, shadow, texture } => paint::watercolor(px, w, h, space, detail, shadow, texture),
            PixelFx::PaintDaubs { size, sharpness, kind } => artistic::paint_daubs(px, w, h, space, size, sharpness, kind),
            PixelFx::PlasticWrap { highlight, detail, smoothness } => drawn::plastic_wrap(px, w, h, space, highlight, detail, smoothness),
            PixelFx::NeonGlow { size, brightness, colour } => drawn::neon_glow(px, w, h, space, size, brightness, colour),
            PixelFx::PaletteKnife { stroke_size, stroke_detail, softness } => {
                artistic::palette_knife(px, w, h, space, stroke_size, stroke_detail, softness)
            }
            PixelFx::PosterEdges { thickness, intensity, posterization } => drawn::poster_edges(px, w, h, space, thickness, intensity, posterization),
            PixelFx::Underpainting { brush_size, texture_coverage, ref texture, scaling, relief, light, invert, basis } => {
                let surface = drawn::Surface { texture, scaling, relief, light, invert, turn: basis };
                drawn::underpainting(px, w, h, space, brush_size, texture_coverage, &surface);
            }
            PixelFx::RoughPastels { length, detail, ref texture, scaling, relief, light, invert, basis } => {
                let surface = drawn::Surface { texture, scaling, relief, light, invert, turn: basis };
                drawn::rough_pastels(px, w, h, space, (length, detail), &surface);
            }
            PixelFx::RadialBlur { amount, zoom, passes, center } => blur::radial(px, w, h, space, amount, zoom, passes, center),
            PixelFx::SmartBlur { radius, threshold, samples, mode: SmartBlurMode::Normal } => {
                blur::smart(px, w, h, space.px.max(1e-9), radius, threshold, samples)
            }
            PixelFx::SmartBlur { radius, threshold, samples, mode } => {
                blur::smart_edges(px, w, h, space.px.max(1e-9), radius, threshold, samples, mode == SmartBlurMode::OverlayEdge)
            }
            PixelFx::AccentedEdges { width, brightness, smoothness } => brushstrokes::accented_edges(px, w, h, space, width, brightness, smoothness),
            PixelFx::AngledStrokes { balance, length, sharpness, basis } => {
                brushstrokes::angled_strokes(px, w, h, space, (balance, length, sharpness), diagonals(basis));
            }
            PixelFx::Crosshatch { length, sharpness, strength, basis } => {
                brushstrokes::crosshatch(px, w, h, space, (length, sharpness, strength), diagonals(basis));
            }
            PixelFx::DarkStrokes { balance, black, white, basis } => {
                brushstrokes::dark_strokes(px, w, h, space, (balance, black, white), diagonals(basis));
            }
            PixelFx::InkOutlines { length, dark, light, basis } => {
                brushstrokes::ink_outlines(px, w, h, space, (length, dark, light), diagonals(basis));
            }
            PixelFx::Spatter { radius, smoothness } => brushstrokes::spatter(px, w, h, space, radius, smoothness),
            PixelFx::SprayedStrokes { length, radius, direction } => brushstrokes::sprayed_strokes(px, w, h, space, length, radius, direction),
            PixelFx::SumiE { width, pressure, contrast, basis } => {
                let [right, _] = diagonals(basis);
                brushstrokes::sumi_e(px, w, h, space, (width, pressure, contrast), right);
            }
            PixelFx::DiffuseGlow { graininess, glow, clear } => distort::diffuse_glow(px, w, h, space, graininess, glow, clear),
            PixelFx::Glass { distortion, smoothness, ref texture, scaling, invert, basis } => {
                distort::glass(px, w, h, &space.carried(basis), distortion, smoothness, texture, scaling, invert);
            }
            PixelFx::OceanRipple { size, magnitude, basis } => distort::ocean_ripple(px, w, h, space, size, magnitude, basis),
            PixelFx::UnsharpMask { amount, radius, threshold } => sharpen::unsharp(px, w, h, amount, to_px(radius), threshold),
            PixelFx::ChalkCharcoal { chalk, charcoal, pressure, basis } => {
                sketch::chalk_charcoal(px, w, h, &space.carried(basis), chalk, charcoal, pressure);
            }
            PixelFx::Chrome { detail, smoothness } => sketch_relief::chrome(px, w, h, space, detail, smoothness),
            PixelFx::ConteCrayon { foreground, background, ref texture, scaling, relief, light, invert, basis } => {
                let toward = turned_back(basis, light.toward());
                sketch::conte_crayon(px, w, h, &space.carried(basis), foreground, background, texture, scaling, relief, toward, invert);
            }
            PixelFx::GraphicPen { length, balance, direction } => brushstrokes::graphic_pen(px, w, h, space, length, balance, direction),
            PixelFx::HalftonePattern { size, contrast, kind, basis } => {
                sketch::halftone_pattern(px, w, h, &space.carried(basis), size, contrast, kind);
            }
            PixelFx::NotePaper { balance, graininess, relief, basis } => {
                sketch_relief::note_paper(px, w, h, &space.carried(basis), balance, graininess, relief);
            }
            PixelFx::BasRelief { detail, smoothness, light } => sketch_relief::bas_relief(px, w, h, space, detail, smoothness, light),
            PixelFx::Charcoal { thickness, detail, balance, basis } => {
                sketch_ink::charcoal(px, w, h, &space.carried(basis), thickness, detail, balance);
            }
            PixelFx::Photocopy { detail, darkness } => sketch_ink::photocopy(px, w, h, space, detail, darkness),
            PixelFx::Stamp { balance, smoothness } => sketch_ink::stamp(px, w, h, space, balance, smoothness),
            PixelFx::Plaster { image_balance, smoothness, light } => sketch_relief::plaster(px, w, h, space, image_balance, smoothness, light),
            PixelFx::Reticulation { density, foreground, background } => sketch::reticulation(px, w, h, space, density, foreground, background),
            PixelFx::TornEdges { image_balance, smoothness, contrast } => {
                sketch_relief::torn_edges(px, w, h, space, image_balance, smoothness, contrast)
            }
            PixelFx::WaterPaper { fiber_length, brightness, contrast, basis } => {
                sketch::water_paper(px, w, h, &space.carried(basis), fiber_length, brightness, contrast);
            }
            PixelFx::GlowingEdges { width, brightness, smoothness } => edges::glow(px, w, h, space, width, brightness, smoothness),
            PixelFx::ColorHalftone { max_radius, angles } => pixelate::color_halftone(px, w, h, space, max_radius, angles),
            PixelFx::Crystallize { cell } => pixelate::crystallize(px, w, h, space, cell),
            PixelFx::Mezzotint { kind, basis } => pixelate::mezzotint(px, w, h, &space.carried(basis), kind),
            PixelFx::Pointillize { cell } => pixelate::pointillize(px, w, h, space, cell),
            PixelFx::Craquelure { spacing, depth, brightness, basis } => {
                plaster::craquelure(px, w, h, &space.carried(basis), spacing, depth, brightness);
            }
            PixelFx::Grain { intensity, contrast, kind, basis } => texture::grain(px, w, h, &space.carried(basis), intensity, contrast, kind),
            PixelFx::MosaicTiles { tile, grout, lighten, basis } => plaster::mosaic_tiles(px, w, h, &space.carried(basis), tile, grout, lighten),
            PixelFx::Patchwork { square, relief, basis } => plaster::patchwork(px, w, h, &space.carried(basis), square, relief),
            PixelFx::StainedGlass { cell, border, light, basis } => texture::stained_glass(px, w, h, space, (cell, border, light), basis),
            PixelFx::Texturizer { ref texture, scaling, relief, light, invert, basis } => {
                texture::texturizer_with_basis(px, w, h, space, texture, (scaling, relief, light, invert), basis)
            }
            PixelFx::DeInterlace { even, interpolate, basis } => {
                let object = bounds.map(|b| (space.to_doc, b));
                video::deinterlace(px, (w, h), &space.carried_lines(basis), object, even, interpolate);
            }
            PixelFx::NtscColors => video::ntsc(px),
            PixelFx::Svg(_) => {}
        }
    }
}

/// The entry of `all` whose value in `table` (the same order) is `value`, any case; `default`
/// otherwise.
fn pick<T: Clone>(table: &[(&str, &str)], all: &[T], value: &str, default: T) -> T {
    table.iter().zip(all).find(|((_, v), _)| v.eq_ignore_ascii_case(value)).map_or(default, |(_, t)| t.clone())
}

/// The shortest that a direction's unit vector may become under a Transform effect and still give
/// a direction ([`turned_directions`]).
const MIN_TURNED: f64 = 1e-9;

/// How close (radians) two directions' angles to a turned direction must be to count as equally
/// near ([`nearest`]).
const TIE: f64 = 1e-9;

/// The intrinsic texture frame kept when geometry effects are expanded.
pub(crate) const TEXTURE_BASIS: &str = "_textureBasis";

/// The filters whose pattern or strokes a Transform effect listed after them carries, in the texture
/// frame they keep ([`TEXTURE_BASIS`]).
pub const TEXTURE_BASIS_EFFECTS: [&str; 25] = [
    "artistic.coloredPencil",
    "artistic.roughPastels",
    "artistic.smudgeStick",
    "artistic.underpainting",
    "brushStrokes.angledStrokes",
    "brushStrokes.crosshatch",
    "brushStrokes.darkStrokes",
    "brushStrokes.inkOutlines",
    "brushStrokes.sumiE",
    "distort.glass",
    "distort.oceanRipple",
    "pixelate.mezzotint",
    "sketch.chalkCharcoal",
    "sketch.charcoal",
    "sketch.conteCrayon",
    "sketch.halftonePattern",
    "sketch.notePaper",
    "sketch.waterPaper",
    "texture.craquelure",
    "texture.grain",
    "texture.mosaicTiles",
    "texture.patchwork",
    "texture.stainedGlass",
    "texture.texturizer",
    "video.deinterlace",
];

/// The sizes that scaling an object with its effects took past their ranges, by parameter: it tells
/// them from sizes out of range that someone typed ([`ScaledSize::drawn`]).
const SCALED: &str = "_scaled";

/// A size that scaling an object with its effects can take past the range the effect documents.
struct ScaledSize {
    key: &'static str,
    default: f64,
    range: (f64, f64),
    /// How much longer than the size what it draws is. The whole of it scales.
    extra: f64,
    /// The least and the greatest size painted, however far scaling reached.
    limits: (f64, f64),
}

const UNLIMITED: (f64, f64) = (f64::NEG_INFINITY, f64::INFINITY);
const TILE_SIZE: ScaledSize = ScaledSize { key: "tileSize", default: 12.0, range: (2.0, 100.0), extra: 0.0, limits: UNLIMITED };
const GROUT_WIDTH: ScaledSize = ScaledSize { key: "groutWidth", default: 3.0, range: (1.0, 15.0), extra: 0.0, limits: UNLIMITED };
const SQUARE_SIZE: ScaledSize = ScaledSize {
    key: "squareSize",
    default: 4.0,
    range: (0.0, 10.0),
    extra: plaster::PATCH_EXTRA,
    limits: (*plaster::PATCH_SIZES.start(), *plaster::PATCH_SIZES.end()),
};

fn scaled_sizes(id: &str) -> &'static [ScaledSize] {
    match id {
        "texture.mosaicTiles" => &[TILE_SIZE, GROUT_WIDTH],
        "texture.patchwork" => &[SQUARE_SIZE],
        _ => &[],
    }
}

impl ScaledSize {
    fn scale(&self, v: f64, s: f64) -> f64 {
        (v + self.extra) * s - self.extra
    }

    /// The least and the greatest size that parameters `p` take: the range's ends, or the size that scaling reached
    /// where that lies further out (at most a thousand times either way).
    fn reach(&self, p: &Value) -> (f64, f64) {
        let (lo, hi) = self.range;
        let reached = p.get(SCALED).and_then(|m| m.get(self.key)).and_then(Value::as_f64);
        reached.map_or((lo, hi), |v| {
            let v = v.clamp(self.scale(lo, 1e-3), self.scale(hi, 1e3));
            (lo.min(v), hi.max(v))
        })
    }

    /// The size that parameters `p` draw: the one they give, held to their [`reach`](Self::reach).
    fn drawn(&self, p: &Value) -> f64 {
        let (from, to) = self.reach(p);
        num(p, self.key, self.default).clamp(from, to)
    }
}

/// The range in points that effect `id` with parameters `params` draws its distance `key` within: the documented one
/// ([`crate::length_range`]), widened to the size that scaling the object with its effects reached. `None` for a
/// distance documented without a range.
pub fn drawn_length_range(id: &str, key: &str, params: &Value) -> Option<std::ops::RangeInclusive<f64>> {
    let Some(size) = scaled_sizes(id).iter().find(|size| size.key == key) else { return crate::length_range(id, key) };
    let ((from, to), (least, most)) = (size.reach(params), size.limits);
    Some(from.max(least)..=to.min(most))
}

/// Distance `v` of parameter `key` of effect `id`, scaled by `s`.
pub(crate) fn scale_length(id: &str, key: &str, v: f64, s: f64) -> f64 {
    scaled_sizes(id).iter().find(|size| size.key == key).map_or(v * s, |size| size.scale(v, s))
}

/// Keep in `p`, the parameters of effect `id` scaled by `s`, how far past their ranges this took
/// the sizes that the parameters `before` drew.
pub(crate) fn keep_scaled(id: &str, before: &Value, p: &mut Value, s: f64) {
    let sizes = scaled_sizes(id);
    let Some(p) = p.as_object_mut().filter(|_| !sizes.is_empty()) else { return };
    let mut past = serde_json::Map::new();
    for size in sizes {
        let (v, (lo, hi)) = (size.scale(size.drawn(before), s), size.range);
        // Scaled back to an end of the range but for rounding, a size is in range.
        if v.is_finite() && !(lo - 1e-9..=hi + 1e-9).contains(&v) {
            past.insert(size.key.into(), serde_json::json!(v));
        }
    }
    if past.is_empty() {
        p.remove(SCALED);
    } else {
        p.insert(SCALED.into(), Value::Object(past));
    }
}

/// Can `v` be the `_scaled` of effect `id`: an object of numbers for the sizes that the effect
/// draws past their ranges once they are scaled? `None` for an effect without such sizes.
pub fn valid_scaled(id: &str, v: &Value) -> Option<bool> {
    let sizes = scaled_sizes(id);
    let valid = |m: &serde_json::Map<String, Value>| m.iter().all(|(k, v)| v.is_number() && sizes.iter().any(|size| size.key == k));
    (!sizes.is_empty()).then(|| v.as_object().is_some_and(valid))
}

/// Read a stored texture frame: four finite linear coefficients with a finite inverse.
/// Rendering and command validation use the same rule for saved effect parameters.
pub fn valid_texture_basis(value: &Value) -> Option<Affine> {
    let [a, b, c, d] = value.as_array()?.as_slice() else { return None };
    let (a, b, c, d) = (a.as_f64()?, b.as_f64()?, c.as_f64()?, d.as_f64()?);
    let basis = Affine::new([a, b, c, d, 0.0, 0.0]);
    (basis.is_finite() && basis.inverse().is_finite()).then_some(basis)
}

fn texture_basis(p: &Value) -> Affine {
    p.get(TEXTURE_BASIS).and_then(valid_texture_basis).unwrap_or(Affine::IDENTITY)
}

/// The turn, or the turn and reflection, nearest to the stored texture frame ([`texture_basis`]).
/// It scales and skews nothing, as the sizes of a filter's pattern are its parameters' to set. The
/// rounding error of a quarter or half turn is taken out, so a row or column of pixels stays on
/// one line of the pattern.
fn pattern_turn(p: &Value) -> Affine {
    let basis = texture_basis(p);
    // Dividing by the largest coefficient can take a small one to 0, so the sign comes first.
    let flip = if basis.determinant() < 0.0 { -1.0 } else { 1.0 };
    let [a, b, c, d, _, _] = basis.as_coeffs();
    let most = [b, c, d].into_iter().fold(a.abs(), |m, v| m.max(v.abs()));
    let [a, b, c, d] = [a, b, c, d].map(|v| v / most);
    let (x, y) = (a + flip * d, b - flip * c);
    let length = x.hypot(y);
    let [x, y] = [x / length, y / length].map(|v| if v.abs() < 1e-12 { 0.0 } else { v });
    let turn = Affine::new([x, y, -flip * y, flip * x, 0.0, 0.0]);
    if turn.is_finite() { turn } else { Affine::IDENTITY }
}

/// Direction `v` of the page in the frame that `turn` ([`pattern_turn`]) carries.
fn turned_back(turn: Affine, v: Vec2) -> Vec2 {
    if turn == Affine::IDENTITY { v } else { (turn.inverse() * v.to_point()).to_vec2() }
}

/// The diagonals of the Brush Strokes filters, right and left, as `basis` carries them.
fn diagonals(basis: Affine) -> [Vec2; 2] {
    let axes = [brushstrokes::RIGHT, brushstrokes::LEFT];
    if basis == Affine::IDENTITY { axes } else { axes.map(|v| texture_axis(basis, v)) }
}

/// Carry texture axes through the Transform. A uniform scale keeps the existing length and
/// scaling options in charge of size. Baked effects retain the frame when the Transform is removed.
/// The frame keeps an uneven scale, which the filters that only turn leave out when they draw
/// ([`pattern_turn`]), so frames carried through several Transforms compose.
fn turned_texture_basis(id: &str, p: &Value, a: Affine) -> Option<(&'static str, Value)> {
    if !TEXTURE_BASIS_EFFECTS.contains(&id) || a == Affine::IDENTITY {
        return None;
    }
    let scale = a.determinant().abs().sqrt();
    if !(scale.is_finite() && scale > MIN_TURNED) {
        return None;
    }
    let basis = Affine::scale(1.0 / scale) * a * texture_basis(p);
    let [a, b, c, d, _, _] = basis.as_coeffs();
    (basis.is_finite() && basis.inverse().is_finite()).then(|| (TEXTURE_BASIS, serde_json::json!([a, b, c, d])))
}

/// The parameters of pixel filter `id` (params `p`, defaults not merged in) that set a direction
/// on the page, as `a` turns them: `a` is the linear part of a Transform effect listed after the
/// filter, which turns, reflects and scales what the filter paints. A light direction or stroke
/// direction becomes the one nearest to where `a` takes it, the one clockwise of it when two are
/// equally near ([`snapped`]); `later` is the map the filter still goes through when it is drawn,
/// after `a`. Color Halftone's screen angles (degrees counterclockwise from the page's horizontal)
/// turn with `a`, from 0 up to 360. The filters of [`TEXTURE_BASIS_EFFECTS`] carry their pattern's
/// own axes. A direction that `a` takes to no direction (a zero scale) stays as it is.
pub(crate) fn turned_directions(id: &str, p: &Value, a: Affine, later: Affine) -> Vec<(&'static str, Value)> {
    enum Kind {
        Light(&'static str),
        Stroke,
        Screens,
    }
    let basis = turned_texture_basis(id, p, a);
    let kind = match id {
        "artistic.roughPastels" | "sketch.basRelief" => Kind::Light("bottom"),
        "artistic.underpainting" | "sketch.conteCrayon" | "sketch.plaster" | "texture.texturizer" => Kind::Light("top"),
        "brushStrokes.sprayedStrokes" | "sketch.graphicPen" => Kind::Stroke,
        "pixelate.colorHalftone" => Kind::Screens,
        _ => return basis.into_iter().collect(),
    };
    let p = crate::merged_params(id, p);
    let mut turned = match kind {
        Kind::Light(default) => {
            let light = Light::parse(text(&p, "lightDirection", default));
            snapped(&Light::ALL, Light::toward, light, a, later, false)
                .and_then(|t| name_of(&LIGHT_DIRECTIONS, &Light::ALL, t))
                .map(|name| vec![("lightDirection", Value::from(name))])
                .unwrap_or_default()
        }
        Kind::Stroke => {
            let direction = StrokeDirection::parse(text(&p, "strokeDirection", "rightDiagonal"));
            snapped(&StrokeDirection::ALL, StrokeDirection::along, direction, a, later, true)
                .and_then(|t| name_of(&STROKE_DIRECTIONS, &StrokeDirection::ALL, t))
                .map(|name| vec![("strokeDirection", Value::from(name))])
                .unwrap_or_default()
        }
        // A screen at θ° runs along (cos θ, −sin θ) on the page (y down).
        Kind::Screens => SCREEN_ANGLES
            .iter()
            .filter_map(|&(key, default)| {
                let t = num(&p, key, default).clamp(-360.0, 360.0).to_radians();
                let v = mapped(a, Vec2::new(t.cos(), -t.sin()))?;
                let degrees = ((-v.y).atan2(v.x).to_degrees() * 1e6).round() / 1e6;
                Some((key, Value::from(degrees.rem_euclid(360.0) + 0.0)))
            })
            .collect(),
    };
    turned.extend(basis);
    turned
}

/// Normalize a stored texture direction without an absolute length cutoff. Normalize finite
/// mapped vectors by their largest component, preserving tiny axes after cancellation. If mapping
/// overflows, rescale the coefficients first. A malformed or collapsed axis keeps its direction.
fn texture_axis(basis: Affine, v: Vec2) -> Vec2 {
    let [a, b, c, d, _, _] = basis.as_coeffs();
    let u = Vec2::new(a * v.x + c * v.y, b * v.x + d * v.y);
    let u = if u.is_finite() {
        let scale = u.x.abs().max(u.y.abs());
        Vec2::new(u.x / scale, u.y / scale)
    } else {
        let scale = a.abs().max(b.abs()).max(c.abs()).max(d.abs());
        Vec2::new((a / scale) * v.x + (c / scale) * v.y, (b / scale) * v.x + (d / scale) * v.y)
    };
    let length = u.hypot();
    if u.is_finite() && length > 0.0 { u / length } else { v }
}

/// Where the linear part of `a` takes direction `v`; `None` when it takes it to no direction.
fn mapped(a: Affine, v: Vec2) -> Option<Vec2> {
    let w = (a * v.to_point()) - (a * Point::ORIGIN);
    (w.is_finite() && w.hypot() > MIN_TURNED).then_some(w)
}

/// The entry of `all` to store for `from` (directions `dir`) once `a` turns it: the one nearest to
/// where `a` takes it ([`nearest`]). When the stored entry is still to be mapped by `later` and
/// rounded again as it is drawn, it is the entry nearest to that among those that `later` takes to
/// the entry nearest to where `later` after `a` takes `from`, so that the drawn direction is
/// rounded once. `None` when `a` takes `from` to no direction.
fn snapped<T: Copy + PartialEq>(all: &[T], dir: fn(T) -> Vec2, from: T, a: Affine, later: Affine, axis: bool) -> Option<T> {
    let v = mapped(a, dir(from))?;
    let turned = nearest(all, dir, v, axis)?;
    if later == Affine::IDENTITY {
        return Some(turned);
    }
    let Some(target) = mapped(later * a, dir(from)).and_then(|w| nearest(all, dir, w, axis)) else { return Some(turned) };
    let fits: Vec<T> = all.iter().copied().filter(|&t| mapped(later, dir(t)).and_then(|w| nearest(all, dir, w, axis)) == Some(target)).collect();
    nearest(&fits, dir, v, axis).or(Some(turned))
}

/// The entry of `all` whose direction (`dir`, page axes with y down) is nearest to `v` by angle,
/// a direction and its opposite counting as the same with `axis`. Of two equally near, the one
/// clockwise of `v` on the page.
fn nearest<T: Copy>(all: &[T], dir: impl Fn(T) -> Vec2, v: Vec2, axis: bool) -> Option<T> {
    let period = if axis { PI } else { TAU };
    let at = v.atan2();
    let mut best: Option<(T, f64)> = None;
    for &t in all {
        // How far clockwise of `v` the entry lies, within half a period either way.
        let d = (dir(t).atan2() - at).rem_euclid(period);
        let d = if d > period / 2.0 { d - period } else { d };
        let better = match best {
            None => true,
            Some((_, b)) => d.abs() < b.abs() - TIE || (d.abs() <= b.abs() + TIE && d > b),
        };
        if better {
            best = Some((t, d));
        }
    }
    best.map(|(t, _)| t)
}

/// The value in `table` of entry `t` of `all` (the same order).
fn name_of<T: PartialEq>(table: &[(&'static str, &'static str)], all: &[T], t: T) -> Option<&'static str> {
    table.iter().zip(all).find(|(_, u)| **u == t).map(|((_, v), _)| *v)
}

/// `data` as `w` × `h` RGBA pixels, `None` when it isn't that size (or is empty).
fn pixels(data: &mut [u8], w: usize, h: usize) -> Option<&mut [[u8; 4]]> {
    let (px, rest) = data.as_chunks_mut::<4>();
    (w > 0 && h > 0 && rest.is_empty() && w.checked_mul(h) == Some(px.len())).then_some(px)
}

/// The largest box radius the blurs use: wider boxes look the same on any raster we make.
const MAX_BOX: usize = 1 << 17;

/// The passes along each axis that approximate a Gaussian.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Gauss {
    /// One pass that takes this share of each of the two pixels beside a pixel and the rest of the
    /// pixel itself.
    Near(f64),
    /// Three box passes of these radii.
    Boxes([usize; 3]),
}

impl Gauss {
    /// The narrowest Gaussian (σ in pixels) that is drawn. A black pixel with white pixels on all
    /// four sides gains less than half an 8-bit level when blurred in linear light, where a small
    /// share of white shows most.
    const NARROWEST: f64 = 1.0 / 128.0;

    /// The passes for a Gaussian of `sigma` pixels; `None` when it is narrower than
    /// [`Self::NARROWEST`] or isn't a finite number. Up to the width of a box of three pixels, the
    /// narrowest that whole radii make, the shares of the pixels give the blur its variance.
    fn of(sigma: f64) -> Option<Self> {
        if !sigma.is_finite() || sigma < Self::NARROWEST {
            return None;
        }
        let variance = sigma * sigma;
        Some(if variance < 2.0 / 3.0 { Self::Near(variance / 2.0) } else { Self::Boxes(gauss_boxes(sigma)) })
    }

    /// How many pixels away the passes along an axis carry a pixel's value.
    fn spread(self) -> usize {
        match self {
            Self::Near(_) => 1,
            Self::Boxes(radii) => radii.iter().sum(),
        }
    }
}

/// Radii of three box blurs approximating a Gaussian of `sigma` pixels. The radii are all zero up
/// to a sigma of about 0.58 pixels. [`Gauss::of`] gives the passes for any width.
fn gauss_boxes(sigma: f64) -> [usize; 3] {
    let sigma = if sigma.is_finite() { sigma.clamp(0.0, MAX_BOX as f64 / 2.0) } else { 0.0 };
    let n = 3.0;
    let w_ideal = (12.0 * sigma * sigma / n + 1.0).sqrt();
    let mut wl = w_ideal.floor() as i64;
    if wl % 2 == 0 {
        wl -= 1;
    }
    let wu = wl + 2;
    let m_ideal = (12.0 * sigma * sigma - n * (wl * wl) as f64 - 4.0 * n * wl as f64 - 3.0 * n) / (-4.0 * wl as f64 - 4.0);
    let m = m_ideal.round() as i64;
    let r = |i: i64| ((((if i < m { wl } else { wu }) - 1) / 2).max(0) as usize).min(MAX_BOX);
    [r(0), r(1), r(2)]
}

/// One horizontal box blur of radius `r` over the rows of `w` values of a plane (running sum,
/// zero past the ends).
fn box_plane(src: &[f32], dst: &mut [f32], w: usize, r: usize) {
    if r == 0 {
        dst.copy_from_slice(src);
        return;
    }
    let norm = 1.0 / (2 * r + 1) as f32;
    for (row, out) in src.chunks_exact(w).zip(dst.chunks_exact_mut(w)) {
        let mut acc: f32 = row.iter().take(r + 1).sum();
        for (x, o) in out.iter_mut().enumerate() {
            *o = acc * norm;
            if let Some(v) = row.get(x + r + 1) {
                acc += v;
            }
            if let Some(v) = x.checked_sub(r).and_then(|i| row.get(i)) {
                acc -= v;
            }
        }
    }
}

/// The pass of [`Gauss::Near`] over the rows of `w` values of a plane, `side` the share of each
/// neighbor. Past its ends a row goes on in its end values when `held`, else in zeros.
fn near_plane(src: &[f32], dst: &mut [f32], w: usize, side: f64, held: bool) {
    let side = side as f32;
    for (row, out) in src.chunks_exact(w).zip(dst.chunks_exact_mut(w)) {
        for (x, (&v, o)) in row.iter().zip(out).enumerate() {
            let past = if held { v } else { 0.0 };
            let before = x.checked_sub(1).and_then(|i| row.get(i)).copied().unwrap_or(past);
            let after = row.get(x + 1).copied().unwrap_or(past);
            *o = v + side * (before + after - 2.0 * v);
        }
    }
}

fn transpose<T: Copy>(src: &[T], dst: &mut [T], w: usize, h: usize) {
    for (y, row) in src.chunks_exact(w).enumerate().take(h) {
        for (x, v) in row.iter().enumerate() {
            if let Some(d) = dst.get_mut(x * h + y) {
                *d = *v;
            }
        }
    }
}

/// Gaussian-blur a `w` × `h` plane of values in place, using zero past the edges. On each axis, a
/// narrow blur mixes each value with its two neighbors in one pass. A wider blur uses three box
/// passes. Does nothing when the sizes don't match.
pub fn blur_plane(a: &mut Vec<f32>, w: usize, h: usize, sigma: f64) {
    if w == 0 || h == 0 || w.checked_mul(h) != Some(a.len()) {
        return;
    }
    let Some(gauss) = Gauss::of(sigma) else { return };
    let mut tmp = vec![0.0; a.len()];
    for (len, other) in [(w, h), (h, w)] {
        match gauss {
            Gauss::Near(side) => {
                near_plane(a, &mut tmp, len, side, false);
                std::mem::swap(a, &mut tmp);
            }
            Gauss::Boxes(boxes) => {
                for r in boxes {
                    box_plane(a, &mut tmp, len, r);
                    std::mem::swap(a, &mut tmp);
                }
            }
        }
        transpose(a, &mut tmp, len, other);
        std::mem::swap(a, &mut tmp);
    }
}

/// Grow a `w` × `h` plane by `radius` pixels each way, the box of SVG's feMorphology: each value
/// becomes the largest within the radius. A fractional radius blends the two whole radii around
/// it, so a silhouette grows smoothly as the raster scales. Does nothing for a radius of zero or
/// less, or when the sizes don't match.
pub fn dilate_plane(a: &mut Vec<f32>, w: usize, h: usize, radius: f64) {
    if radius.is_nan() || radius <= 0.0 || w == 0 || h == 0 || w.checked_mul(h) != Some(a.len()) {
        return;
    }
    let radius = radius.min(MAX_BOX as f64);
    let whole = radius.floor() as usize;
    let frac = (radius - whole as f64) as f32;
    let mut tmp = vec![0.0; a.len()];
    for (len, other) in [(w, h), (h, w)] {
        max_plane(a, &mut tmp, len, whole, frac);
        std::mem::swap(a, &mut tmp);
        transpose(a, &mut tmp, len, other);
        std::mem::swap(a, &mut tmp);
    }
}

/// One horizontal pass of [`dilate_plane`] over the rows of `w` values of a plane: the largest
/// value within `whole`, blended by `frac` towards the largest within `whole + 1`.
fn max_plane(src: &[f32], dst: &mut [f32], w: usize, whole: usize, frac: f32) {
    let (mut inner, mut ring) = (vec![0.0f32; w], vec![0.0f32; w]);
    for (row, out) in src.chunks_exact(w).zip(dst.chunks_exact_mut(w)) {
        window_max(row, whole, &mut inner);
        window_max(row, whole + 1, &mut ring);
        for ((o, i), r) in out.iter_mut().zip(&inner).zip(&ring) {
            *o = i + (r - i) * frac;
        }
    }
}

/// For each `x`, the largest of `row[x - radius..=x + radius]` (cut at the row's ends) into `out`,
/// in time linear in the row (a sliding window, not a scan of the window for each `x`).
fn window_max(row: &[f32], radius: usize, out: &mut [f32]) {
    use std::collections::VecDeque;
    // Indices of the window's values that can still be its largest, falling in value.
    let mut keep: VecDeque<usize> = VecDeque::new();
    let mut next = 0;
    for (x, o) in out.iter_mut().enumerate().take(row.len()) {
        let hi = x.saturating_add(radius).min(row.len().saturating_sub(1));
        while next <= hi {
            let v = row[next];
            while keep.back().is_some_and(|&b| row[b] <= v) {
                keep.pop_back();
            }
            keep.push_back(next);
            next += 1;
        }
        let lo = x.saturating_sub(radius);
        while keep.front().is_some_and(|&f| f < lo) {
            keep.pop_front();
        }
        *o = keep.front().map_or(row[x], |&f| row[f]);
    }
}

/// Premultiplied RGBA at 16 bits (×257): blurs and averages that keep their tones.
pub(super) type Px16 = [u16; 4];

pub(super) fn to16(px: &[[u8; 4]]) -> Vec<Px16> {
    px.iter().map(|p| p.map(|v| v as u16 * 257)).collect()
}

/// The `w` × `h` pixels `px` with `margin` clear ones on each side, so that a blur keeps what it
/// spreads past them.
fn with_margin<T: Copy + Default>(px: &[[T; 4]], w: usize, h: usize, margin: usize) -> Vec<[T; 4]> {
    let wide = w + 2 * margin;
    let mut out = vec![[T::default(); 4]; wide * (h + 2 * margin)];
    if w > 0 {
        for (row, line) in px.chunks_exact(w).zip(out.chunks_exact_mut(wide).skip(margin)).take(h) {
            for (p, o) in row.iter().zip(line.iter_mut().skip(margin)) {
                *o = *p;
            }
        }
    }
    out
}

pub(super) fn to8(v: u16) -> u8 {
    ((v as u32 + 128) / 257).min(255) as u8
}

fn add(acc: &mut [u64; 4], p: &Px16) {
    for (a, v) in acc.iter_mut().zip(p) {
        *a += *v as u64;
    }
}

fn sub(acc: &mut [u64; 4], p: &Px16) {
    for (a, v) in acc.iter_mut().zip(p) {
        *a = a.saturating_sub(*v as u64);
    }
}

fn mean(acc: &[u64; 4], n: u64) -> Px16 {
    acc.map(|a| ((a + n / 2) / n.max(1)).min(65535) as u16)
}

/// One box blur of radius `r` along the rows of `w` pixels (transparent past the ends).
fn box_rows(src: &[Px16], dst: &mut [Px16], w: usize, r: usize) {
    let n = 2 * r as u64 + 1;
    for (row, out) in src.chunks_exact(w).zip(dst.chunks_exact_mut(w)) {
        let mut acc = [0u64; 4];
        row.iter().take(r + 1).for_each(|p| add(&mut acc, p));
        for (x, o) in out.iter_mut().enumerate() {
            *o = mean(&acc, n);
            if let Some(p) = row.get(x + r + 1) {
                add(&mut acc, p);
            }
            if let Some(p) = x.checked_sub(r).and_then(|i| row.get(i)) {
                sub(&mut acc, p);
            }
        }
    }
}

/// One box blur of radius `r` down the columns of `w`-wide rows (transparent past the ends), row
/// by row with a running sum per column.
fn box_cols(src: &[Px16], dst: &mut [Px16], w: usize, r: usize) {
    let n = 2 * r as u64 + 1;
    let rows = src.chunks_exact(w);
    let mut acc = vec![[0u64; 4]; w];
    let add_row = |acc: &mut [[u64; 4]], row: &[Px16]| acc.iter_mut().zip(row).for_each(|(a, p)| add(a, p));
    rows.clone().take(r + 1).for_each(|row| add_row(&mut acc, row));
    for (y, out) in dst.chunks_exact_mut(w).enumerate() {
        for (o, a) in out.iter_mut().zip(&acc) {
            *o = mean(a, n);
        }
        if let Some(row) = rows.clone().nth(y + r + 1) {
            add_row(&mut acc, row);
        }
        if let Some(row) = y.checked_sub(r).and_then(|i| rows.clone().nth(i)) {
            acc.iter_mut().zip(row).for_each(|(a, p)| sub(a, p));
        }
    }
}

/// `p` with the share `side` (in 65536ths) of each of its neighbors `before` and `after`,
/// transparent where there is none.
fn near(p: &Px16, before: Option<&Px16>, after: Option<&Px16>, side: u64) -> Px16 {
    let [before, after] = [before, after].map(|q| q.copied().unwrap_or_default());
    std::array::from_fn(|c| {
        let sum = u64::from(p[c]) * (65536 - 2 * side) + side * (u64::from(before[c]) + u64::from(after[c]));
        ((sum + 32768) >> 16) as u16
    })
}

/// The pass of [`Gauss::Near`] along the rows of `w` pixels ([`near`]).
fn near_rows(src: &[Px16], dst: &mut [Px16], w: usize, side: u64) {
    for (row, out) in src.chunks_exact(w).zip(dst.chunks_exact_mut(w)) {
        for (x, (p, o)) in row.iter().zip(out).enumerate() {
            *o = near(p, x.checked_sub(1).and_then(|i| row.get(i)), row.get(x + 1), side);
        }
    }
}

/// The pass of [`Gauss::Near`] down the columns of `w`-wide rows ([`near`]).
fn near_cols(src: &[Px16], dst: &mut [Px16], w: usize, side: u64) {
    let src = &src[..src.len() - src.len() % w];
    for (i, (p, o)) in src.iter().zip(dst).enumerate() {
        *o = near(p, i.checked_sub(w).and_then(|i| src.get(i)), src.get(i + w), side);
    }
}

/// Gaussian-blur `w`-wide rows of premultiplied pixels in place (σ = `sigma` pixels, [`Gauss`],
/// transparent past the edges).
pub(super) fn gaussian(px: &mut [Px16], w: usize, sigma: f64) {
    if w == 0 {
        return;
    }
    let Some(gauss) = Gauss::of(sigma) else { return };
    let mut tmp = vec![[0u16; 4]; px.len()];
    match gauss {
        Gauss::Near(side) => {
            let side = (side * 65536.0).round() as u64;
            near_rows(px, &mut tmp, w, side);
            near_cols(&tmp, px, w, side);
        }
        Gauss::Boxes([a, b, c]) => {
            // Three horizontal then three vertical passes, alternating the two buffers.
            box_rows(px, &mut tmp, w, a);
            box_rows(&tmp, px, w, b);
            box_rows(px, &mut tmp, w, c);
            box_cols(&tmp, px, w, a);
            box_cols(px, &mut tmp, w, b);
            box_cols(&tmp, px, w, c);
        }
    }
    // The passes visit only whole rows. The old scratch copies zeroed any partial tail.
    let end = px.len() - px.len() % w;
    px[end..].fill([0; 4]);
}

/// The blur of the silhouette in Feather's wide fade ([`wide_feather_fade`]): its σ in radii.
pub const WIDE_FEATHER_BLUR: f64 = 1.07;
/// The blurred silhouette coverage at which its multiplier is zero, before the depth factor.
pub const WIDE_FEATHER_CLEAR: f64 = 0.29;
/// The increase above [`WIDE_FEATHER_CLEAR`] at which the blurred silhouette multiplier reaches one.
pub const WIDE_FEATHER_RANGE: f64 = 0.572;

/// How many pixels inside the shape each pixel of `coverage` lies, a `w` × `h` mask of how much of
/// each pixel the shape covers; `None` for a pixel outside it. No depths when the grid is too small
/// or too large to measure.
fn depths(coverage: &[u8], w: usize, h: usize) -> Option<impl Iterator<Item = Option<f64>>> {
    if coverage.len() != w.checked_mul(h)? {
        return None;
    }
    // Only a clear pixel is outside: a pixel the outline crosses is partly inside, however little
    // it covers, so a silhouette thinner than a pixel keeps its ink.
    let outside: Vec<bool> = coverage.iter().map(|&a| a == 0).collect();
    let d2 = vectorcraft_trace::squared_distances(&outside, w, h)?;
    Some(coverage.iter().zip(d2).map(|(&a, d2)| {
        // The covered part of the pixel ends its coverage past the edge of the nearest clear
        // pixel, whose centre is a pixel away; it fades as the middle of that part does.
        let cover = f64::from(a) / 255.0;
        (a != 0).then(|| f64::from(d2).sqrt() - 1.0 + cover / 2.0)
    }))
}

/// Feather's fade over `coverage`, a `w` × `h` mask of how much of each pixel the shape covers:
/// how much of each pixel's art to keep, by how far inside the shape it is, eased from none on the
/// outline to all of it `radius` pixels in, and none outside. The art already holds the coverage,
/// so the fade doesn't. `None` when the grid is too small or too large to measure.
pub fn feather_fade(coverage: &[u8], w: usize, h: usize, radius: f64) -> Option<Vec<u8>> {
    let radius = radius.max(0.5);
    let fade = |depth: f64| {
        let t = (depth / radius).clamp(0.0, 1.0);
        (255.0 * t * t * (3.0 - 2.0 * t)).round() as u8
    };
    Some(depths(coverage, w, h)?.map(|depth| depth.map_or(0, fade)).collect())
}

/// Feather's wide fade over `coverage`, as [`feather_fade`] takes and gives it: none of the art is
/// kept on the outline, and it rises fastest there. A blur of the silhouette is multiplied in, so
/// corners and narrow parts keep less than a straight side does at the same depth, and the inside of
/// a notch keeps more. A straight side keeps all of the art about 1.2 `radius` in. The curve
/// approximates the soft masks that `.ai` files store for Feather. For a `radius` under half a
/// pixel, [`feather_fade`] preserves partially covered pixels without the silhouette multiplier.
pub fn wide_feather_fade(coverage: &[u8], w: usize, h: usize, radius: f64) -> Option<Vec<u8>> {
    /// How deep the rise from the outline goes, in radii.
    const DEPTH: f64 = 0.87;

    if radius < 0.5 {
        return feather_fade(coverage, w, h, radius);
    }
    let depths = depths(coverage, w, h)?;
    let mut soft: Vec<Px16> = coverage.iter().map(|&a| [0, 0, 0, u16::from(a) * 257]).collect();
    gaussian(&mut soft, w, WIDE_FEATHER_BLUR * radius);
    let fade = |depth: f64, soft: u16| {
        let t = (depth / (DEPTH * radius)).clamp(0.0, 1.0);
        let around = ((f64::from(soft) / 65535.0 - WIDE_FEATHER_CLEAR) / WIDE_FEATHER_RANGE).max(0.0);
        (255.0 * (t * (2.0 - t) * around).min(1.0)).round() as u8
    };
    Some(depths.zip(&soft).map(|(depth, soft)| depth.map_or(0, |depth| fade(depth, soft[3]))).collect())
}

/// Gaussian-blur `data`, `w` × `h` premultiplied RGBA8 pixels, in place (σ = `sigma` pixels). Does
/// nothing when the sizes don't match.
pub fn gaussian_rgba(data: &mut [u8], w: usize, h: usize, sigma: f64) {
    if let Some(px) = pixels(data, w, h)
        && Gauss::of(sigma).is_some()
    {
        let mut wide = to16(px);
        gaussian(&mut wide, w, sigma);
        for (p, q) in px.iter_mut().zip(&wide) {
            *p = q.map(to8);
        }
    }
}

/// [`gaussian_rgba`] with the colours mixed in linear light: decoded from sRGB before the blur
/// and encoded again after it (Filter Effects 1 §16, `color-interpolation-filters: linearRGB`,
/// <https://www.w3.org/TR/filter-effects-1/#ColorInterpolationFiltersProperty>). The blur runs on
/// 16-bit values, so dark linear tones keep their steps.
pub fn gaussian_rgba_linear(data: &mut [u8], w: usize, h: usize, sigma: f64) {
    use vectorcraft_doc::color::cms::lab::{linear_to_srgb, srgb_to_linear};
    if let Some(px) = pixels(data, w, h)
        && Gauss::of(sigma).is_some()
    {
        // Each colour is unpremultiplied, decoded (by table) and premultiplied again.
        let decode: Vec<f32> = (0..=255u8).map(|v| srgb_to_linear(f32::from(v) / 255.0)).collect();
        let mut wide: Vec<Px16> = px
            .iter()
            .map(|p| {
                let a = f32::from(p[3]) / 255.0;
                let lin = |v: u8| {
                    if p[3] == 0 {
                        return 0;
                    }
                    let straight = (f32::from(v) / f32::from(p[3]) * 255.0).round().clamp(0.0, 255.0) as usize;
                    (decode.get(straight).copied().unwrap_or(0.0) * a * 65535.0).round().clamp(0.0, 65535.0) as u16
                };
                [lin(p[0]), lin(p[1]), lin(p[2]), u16::from(p[3]) * 257]
            })
            .collect();
        gaussian(&mut wide, w, sigma);
        for (p, q) in px.iter_mut().zip(&wide) {
            let a = to8(q[3]);
            let alpha = f32::from(q[3]) / 65535.0;
            let enc = |v: u16| {
                if alpha <= 0.0 {
                    return 0;
                }
                let straight = (f32::from(v) / 65535.0 / alpha).clamp(0.0, 1.0);
                (linear_to_srgb(straight) * f32::from(a)).round().clamp(0.0, f32::from(a)) as u8
            };
            *p = [enc(q[0]), enc(q[1]), enc(q[2]), a];
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_artistic;
#[cfg(test)]
mod tests_brush;
#[cfg(test)]
mod tests_cells;
#[cfg(test)]
mod tests_distort;
#[cfg(test)]
mod tests_drawn;
#[cfg(test)]
mod tests_flat;
#[cfg(test)]
mod tests_ink;
#[cfg(test)]
mod tests_paint;
#[cfg(test)]
mod tests_patches;
#[cfg(test)]
mod tests_plaster;
#[cfg(test)]
mod tests_relief;
#[cfg(test)]
mod tests_sketch;

#[cfg(test)]
mod window_max_tests {
    use super::window_max;

    #[test]
    fn the_sliding_maximum_matches_a_scan_of_each_window() {
        let row: Vec<f32> = (0..40u32).map(|i| ((i * 7919) % 31) as f32).collect();
        for radius in [0, 1, 2, 5, 39, 100] {
            let mut out = vec![0.0; row.len()];
            window_max(&row, radius, &mut out);
            for (x, got) in out.iter().enumerate() {
                let (lo, hi) = (x.saturating_sub(radius), (x + radius).min(row.len() - 1));
                let want = row[lo..=hi].iter().copied().fold(f32::MIN, f32::max);
                assert_eq!(*got, want, "radius {radius} at {x}");
            }
        }
    }
}
