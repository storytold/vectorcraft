//! Smart Guides: snapping to anchors, path segments and their middles (for dragged anchors, drawn
//! points and a transform tool's reference point), the corners and the middles of the sides of
//! turned images, placed files, type and symbol instances, object bounds (edges/centres), artboards, with the magenta
//! construction lines and labels Illustrator users expect. Preferences › Smart Guides sets their
//! colour, which of them show ([`GuideStyle`]), how near a target pulls (`ToolContext::snapping_tolerance`) and the angles of the construction
//! guides drawn points land on (`ToolContext::construction_angles`).
//!
//! The drawing tools (Pen, Curvature, Pencil, the shape tools, Type, Artboard) all snap the points
//! they place through one [`DrawSnap`]: their targets are gathered once per document state, sorted,
//! and each pointer move looks up the few near the pointer by bisection.

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::kurbo::{ParamCurveDeriv, ParamCurveNearest};
use craft_geom::{Affine, BezPath, Line, ParamCurve, PathSeg, Point, Rect, Shape, SubPath, Vec2, constrain_angle_from};
use vectorcraft_doc::hit::{HitOptions, hit_test};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, OrientedBox, Selection};
use vectorcraft_text::{FontDb, layout as layout_text};

use crate::bbox::Handle;
use crate::{GlyphSnap, Overlay, ScreenFrame, ToolContext};

/// What decides, besides the document and the selection, which points and segments a press can
/// take: Outline view, the isolated object, and the stroke settings
/// ([`trim_key`](vectorcraft_effects::stroke::trim_key)), which can change what a clipping mask
/// shows. A hover mark is shown only while this is as it was when the mark was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HoverScope {
    outline: bool,
    isolation: Option<NodeId>,
    trim: u64,
}

impl HoverScope {
    pub(crate) fn of(cx: &ToolContext) -> Self {
        Self { outline: cx.outline, isolation: cx.isolation, trim: vectorcraft_effects::stroke::trim_key() }
    }
}

/// A hit-tested direction handle whose smart guide label can be reused until the view,
/// document, selection, handle display or [`HoverScope`] changes.
#[derive(Clone, Copy)]
pub(crate) struct HandleHover {
    point: Point,
    revision: (u64, u64),
    screen: Option<ScreenFrame>,
    scope: HoverScope,
    multiple: bool,
    zoom: f64,
}

impl HandleHover {
    pub(crate) fn new(cx: &ToolContext, point: Point) -> Self {
        Self { point, revision: cx.revision, screen: cx.screen, scope: HoverScope::of(cx), multiple: cx.handles_multiple, zoom: cx.zoom }
    }

    pub(crate) fn label(self, cx: &ToolContext) -> Option<Overlay> {
        (cx.smart_guides
            && cx.anchor_path_labels
            && self.revision == cx.revision
            && self.screen == cx.screen
            && self.scope == HoverScope::of(cx)
            && self.multiple == cx.handles_multiple
            && self.zoom == cx.zoom)
            .then(|| Overlay::Label { p: self.point, text: "handle".into(), color: cx.smart_guide_color })
    }
}

mod bitangent;
pub(crate) mod level;
mod moved;
mod snap;
mod stroke;
mod targets;
pub(crate) mod ticks;
mod touch;

pub(crate) use bitangent::TangentLine;
pub(crate) use moved::{Landing, MovedArt, Search, selected_anchors};
#[cfg(test)]
pub(crate) use snap::DRAWING_GATHERS;
pub use snap::{
    DEFAULT_CONSTRUCTION_ANGLES, DrawSnap, HandleSnap, Leave, PointSnap, construction_angles, distance_guides, snap_draw, snap_pick, square,
};
pub(crate) use snap::{
    SnapSettings, SnappedObject, grid_move_guides, grid_snap_guides, hold_on_path, snap_reference_point, snap_reference_point_onto,
};
use targets::Kind;
pub(crate) use targets::{ArtWithoutGuides, OrdinaryMoveContact, PIXEL_ALIGNED, ShownTargets, is_whole};
pub use targets::{SnapArt, SnapScope, Targets};
#[cfg(test)]
use targets::{lines_near, object_boxes};

pub const MAGENTA: [u8; 3] = [0xff, 0x3d, 0xfc];

/// Angle matching against the fixed artwork for one selection rotation.
pub(crate) struct RotationEdges {
    original: Vec<(Point, Point)>,
    selected: NodeId,
    visible: Option<Rect>,
    trim: u64,
    /// The fonts, plug-ins and placed files the targets were gathered with ([`crate::select::hover_inputs`]).
    inputs: (u64, u64),
    scope: SnapScope,
    targets: Option<Targets>,
    /// The original remains a target when Alt rotates a copy.
    copy_targets: Option<Targets>,
}

impl RotationEdges {
    pub(crate) fn begin(cx: &ToolContext) -> Option<Self> {
        if !cx.smart_guides || !cx.alignment_guides {
            return None;
        }
        let &[id] = cx.selection.objects.as_slice() else { return None };
        let path = crate::drawn::path(cx.doc, id)?;
        // A bounding box is not an artwork edge. Use actual straight segments and limit
        // the number of straight edges tested per drag, even for dense imported paths.
        let original: Vec<_> = path
            .subpaths
            .iter()
            .flat_map(|subpath| (0..subpath.segment_count()).map(move |index| (subpath, index)))
            .filter(|(subpath, index)| subpath.segment_is_line(*index))
            .take(64)
            .map(|(subpath, index)| {
                let segment = subpath.segment(index);
                (segment.p0, segment.p3)
            })
            .collect();
        if original.is_empty() {
            return None;
        }
        Some(Self {
            original,
            selected: id,
            visible: None,
            trim: vectorcraft_effects::stroke::trim_key(),
            inputs: crate::select::hover_inputs(),
            scope: SnapScope::default(),
            targets: None,
            copy_targets: None,
        })
    }

    pub(crate) fn overlays(&mut self, cx: &ToolContext, transform: Affine, copy: bool) -> Option<[Overlay; 2]> {
        if !cx.smart_guides || !cx.alignment_guides {
            return None;
        }
        let visible = snap::visible(cx);
        let (trim, inputs) = (vectorcraft_effects::stroke::trim_key(), crate::select::hover_inputs());
        if self.visible != visible || (self.trim, self.inputs) != (trim, inputs) || self.scope != cx.snap_scope {
            self.visible = visible;
            (self.trim, self.inputs) = (trim, inputs);
            self.scope = cx.snap_scope;
            self.targets = None;
            self.copy_targets = None;
        }
        let targets = if copy {
            self.copy_targets.get_or_insert_with(|| Targets::for_angle_guides(cx, &[]))
        } else {
            self.targets.get_or_insert_with(|| Targets::for_angle_guides(cx, &[self.selected]))
        };
        self.original
            .iter()
            .filter_map(|&(a, b)| targets.parallel_edge(cx, transform * a, transform * b))
            .min_by(|(a, _), (b, _)| a.total_cmp(b))
            .map(|(_, lines)| lines)
    }
}

/// How Smart Guides look (Preferences › Smart Guides › Display Options): their colour, and whether
/// the alignment lines and the anchor/path labels show. Snapping is the same either way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GuideStyle {
    pub color: [u8; 3],
    /// Alignment Guides: the lines along the edges and centres the art lines up with.
    pub lines: bool,
    /// Anchor/Path Labels: "anchor", "center", "corner", "midpoint", "path", "align"…
    pub labels: bool,
}

impl Default for GuideStyle {
    fn default() -> Self {
        Self { color: MAGENTA, lines: true, labels: true }
    }
}

impl GuideStyle {
    /// The style the preferences in `cx` ask for.
    pub fn of(cx: &ToolContext) -> Self {
        Self { color: cx.smart_guide_color, lines: cx.alignment_guides, labels: cx.anchor_path_labels }
    }
}

/// A ruler guide as a snap target.
#[derive(Clone)]
struct Ruler {
    vertical: bool,
    pos: f64,
    /// Where it runs along its line: an artboard guide across its artboard (see
    /// [`vectorcraft_doc::Document::guide_span`]), else (None) the whole canvas.
    span: Option<(f64, f64)>,
}

impl Ruler {
    /// The line it pulls `p` into within `tol` of its ends (its position, where it starts, the
    /// kind), as [`Targets::xs`] holds them: none where it doesn't run.
    fn line_at(&self, p: Point, tol: f64) -> Option<(f64, Point, Kind)> {
        let along = if self.vertical { p.y } else { p.x };
        let start = match self.span {
            Some((a, b)) if along < a - tol || along > b + tol => return None,
            Some((a, _)) => a,
            None => 0.0,
        };
        let from = if self.vertical { Point::new(self.pos, start) } else { Point::new(start, self.pos) };
        Some((self.pos, from, Kind::Guide))
    }
}

#[cfg(test)]
mod tests;
