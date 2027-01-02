//! Where `file.place` puts the vector art of a file, as far as it is known when the file is read. The reader
//! keeps art beyond the infinite canvas when this placement brings it onto the destination canvas
//! ([`Document::bring_within_a_canvas_to_place`]), so it measures the objects, their frame and the transform
//! that the placement uses.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, Size};
use vectorcraft_doc::{Document, Node, PlacementExtent};

use super::super::fileio::importer::is_drawing;
use super::{fit, group_styled_layers, layer_objects, on_artboard, placed_bounds, replace_xf, retained_bounds};

/// Where the art goes of a file that is read to be placed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ArtPlacement {
    /// Into a linked file, which is read without a destination canvas.
    Linked,
    /// Onto a canvas with the coordinate limit `limit`, framed by `frame` and placed by `by`.
    Canvas { frame: ArtFrame, by: PlacedBy, limit: f64 },
}

/// The objects of a document that a placement takes, and their frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArtFrame {
    /// The objects of an SVG file, in the bounds of what they draw.
    Svg,
    /// The objects of an SVG file, clipped to its first artboard.
    SvgArtboard,
    /// The visible objects of a DXF or DWG drawing, in the bounds of what they draw.
    Drawing,
    /// The objects of an HP-GL plot, in the bounds of what they draw.
    Plot,
    /// The objects on the artboard at `index`, clipped to it when `cropped`, else in the bounds of what they
    /// draw.
    Artboard { index: usize, cropped: bool },
}

/// How a placement moves and scales the art in its frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlacedBy {
    /// The center of the frame goes to a point.
    Center,
    /// The frame is scaled to fit a box of this size.
    Box(Size),
    /// The center of the frame goes to the center of a replaced object, with this scale and rotation.
    Replaced(Affine),
    /// The bottom-left corner of the first artboard goes to the one of another artboard.
    Corner,
}

/// What a file is read for: the coordinate limit of the destination canvas and, with Replace, the scale and
/// rotation that the object replaced gives the new art.
#[derive(Clone, Copy, Debug)]
pub(super) struct Destination {
    pub limit: f64,
    pub replaced: Option<Affine>,
}

impl Destination {
    /// The canvas of `doc`, where the art replaces `old` when given.
    pub fn of(doc: &Document, old: Option<&Node>) -> Self {
        Self { limit: doc.coord_limit(), replaced: old.map(|old| replace_xf(doc, old, Rect::ZERO, true, false)) }
    }

    /// A canvas with the coordinate limit `limit`, where the art replaces nothing.
    pub fn canvas(limit: f64) -> Self {
        Self { limit, replaced: None }
    }
}

/// The objects that a placement takes out of a document.
pub(super) struct FramedArt {
    pub nodes: Vec<Node>,
    /// The artboard that clips them.
    pub clip: Option<Rect>,
    /// The bounds of what they draw, when no artboard clips them.
    pub bounds: Option<Rect>,
    /// Whether the bounds hold an object that is measured with a clipping path open ([`on_artboard`]).
    pub approximated: bool,
}

impl FramedArt {
    /// The box that the placement puts on the canvas. `None` when it has no size.
    pub fn natural(&self) -> Option<Rect> {
        self.clip.or(self.bounds).filter(|r| r.width() > 0.0 || r.height() > 0.0)
    }
}

impl ArtFrame {
    /// The frame of a file of the format `format` placed from `page`, which is 1 or more. `crop`: the page clips
    /// the art, as the parameters ask when `asked`. An SVG file is framed by its art unless they ask.
    pub(super) fn of(format: &str, page: usize, crop: bool, asked: bool) -> Self {
        match format {
            "svg" | "svgz" if crop && asked => Self::SvgArtboard,
            "svg" | "svgz" => Self::Svg,
            "hpgl" => Self::Plot,
            _ if is_drawing(format) => Self::Drawing,
            _ => Self::Artboard { index: page.saturating_sub(1), cropped: crop },
        }
    }

    /// Prepares the layers of `doc` for [`Self::art`]: an artboard gets its page fill as an object, and the layers
    /// of an SVG file with a look of their own become groups.
    pub(super) fn prepare(self, doc: &mut Document, warnings: &mut Vec<String>) {
        match self {
            // Native editing data stores the page fill as metadata, rather than a layer object.
            Self::Artboard { index, .. } => {
                if let Some(filled) = doc.with_artboard_fills([index]) {
                    *doc = filled;
                }
            }
            Self::Svg | Self::SvgArtboard => group_styled_layers(doc, true, warnings),
            Self::Drawing | Self::Plot => {}
        }
    }

    /// The objects of `layers`, which were taken out of `doc`, that a placement takes. `None` when `doc` does not
    /// have the artboard.
    pub(super) fn art(self, doc: &Document, layers: &[Arc<Node>]) -> Option<FramedArt> {
        let drawn = doc.without_template_sublayers();
        let symbols = drawn.symbol_boxes();
        if let Self::Artboard { index, cropped } = self {
            let board = doc.artboards.get(index)?.rect;
            // An EPS file's art is whatever lies on the artboard.
            let (nodes, bounds, approximated) = on_artboard(&symbols, layers, board, cropped);
            return Some(FramedArt { nodes, clip: cropped.then_some(board), bounds, approximated });
        }
        let mut nodes: Vec<Node> = layers.iter().flat_map(|l| layer_objects(l, false)).collect();
        if self == Self::Drawing {
            // With merged layers, the objects of a drawing hold the states of its layers. Hidden
            // layers are left out, and the objects of locked ones arrive unlocked, as without it.
            nodes.retain(|n| n.visible);
            nodes.iter_mut().for_each(|n| n.locked = false);
        }
        // An SVG with `crop: "crop"` asked for is framed and clipped by its viewBox (its artboard),
        // as a PDF by its page: art drawn on a shared canvas keeps its place and scale (#788). By
        // default, its frame is its art's bounds.
        let clip = doc.artboards.first().map(|a| a.rect).filter(|_| self == Self::SvgArtboard);
        let svg = matches!(self, Self::Svg | Self::SvgArtboard);
        let bounds = if clip.is_none() { placed_bounds(&symbols, &nodes, svg) } else { None };
        Some(FramedArt { nodes, clip, bounds, approximated: false })
    }
}

impl ArtPlacement {
    /// The extent of the art of `doc` where it is placed. `None` for a linked file, and for a file without art to
    /// place.
    pub(in super::super) fn extent(self, mut doc: Document) -> Option<PlacementExtent> {
        let Self::Canvas { frame, by, limit } = self else { return None };
        let frame = match frame {
            // A PDF page is read into a document of its own.
            ArtFrame::Artboard { cropped, .. } if doc.artboards.len() == 1 => ArtFrame::Artboard { index: 0, cropped },
            frame => frame,
        };
        doc.drop_edit_modes();
        frame.prepare(&mut doc, &mut Vec::new());
        let layers = std::mem::take(&mut doc.layers);
        let art = frame.art(&doc, &layers)?;
        let natural = art.natural()?;
        let placed = retained_bounds(&doc, &art.nodes, natural);
        let all = if matches!(frame, ArtFrame::Artboard { .. }) {
            let objects: Vec<Node> = layers.iter().flat_map(|l| layer_objects(l, false)).collect();
            retained_bounds(&doc, &objects, placed)
        } else {
            placed
        };
        let from_center = Affine::translate(-natural.center().to_vec2());
        let xf = match (by, doc.artboards.first()) {
            (PlacedBy::Box(size), _) => fit(natural, Rect::from_center_size(Point::ORIGIN, size)),
            (PlacedBy::Replaced(xf), _) => {
                let [a, b, c, d, _, _] = xf.as_coeffs();
                Affine::new([a, b, c, d, 0.0, 0.0]) * from_center
            }
            (PlacedBy::Corner, Some(board)) => Affine::translate((-board.rect.x0, -board.rect.y1)),
            (PlacedBy::Corner, None) | (PlacedBy::Center, _) => from_center,
        };
        Some(PlacementExtent { xf, placed, all, limit })
    }
}
