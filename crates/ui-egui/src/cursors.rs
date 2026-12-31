//! Tool cursors as framework cursors: the tools' [`Cursor`] names a look, [`tool_cursor`] maps it to
//! the cursor service's system or painted cursor, and the glyphs the framework has no art for are
//! the SVGs of [`CURSOR_ICONS`] (`assets/cursors`).

// PLAN: this file needs the `craft` facade (feature `behavior`) in crates/ui-egui/Cargo.toml (not in this set's Files table).

use craft::behavior as cb;
use craft::behavior::{CursorBadge, CursorIcon, CursorPriority, CursorRing, IconId, PaintedCursor, PointerGlyph, RingTone};
use craft::ui::canvas::ToolContext;
use craft::ui::canvas_controls::brush::{BrushCursor, BrushCursorOptions, BrushTip, PaintingCursor, TipPose};
use craft::ui::primitives::{AppIcons, ellipse};
use craft::ui::runtime::cursor::HandPointers;
use craft_geom::Point;
use egui::{Pos2, Vec2};
use vectorcraft_tools::{BrushCircle, Cursor, TipRing};

/// The set of cursor glyphs the framework's catalog does not have. Every name starts with
/// `cursor-` so the catalog and the app's icon set never hold the same name. Registered beside
/// the app's icon set in the host build.
pub static CURSOR_ICONS: AppIcons = AppIcons::new(
    "vectorcraft-cursors",
    None,
    &[
        ("cursor-anchor-point", include_bytes!("../../../assets/cursors/cursor-anchor-point.svg")),
        ("cursor-hand", include_bytes!("../../../assets/cursors/cursor-hand.svg")),
        ("cursor-hand-grab", include_bytes!("../../../assets/cursors/cursor-hand-grab.svg")),
        ("cursor-loaded-text", include_bytes!("../../../assets/cursors/cursor-loaded-text.svg")),
        ("cursor-loaded-text-link", include_bytes!("../../../assets/cursors/cursor-loaded-text-link.svg")),
        ("cursor-mark-add-stop", include_bytes!("../../../assets/cursors/cursor-mark-add-stop.svg")),
        ("cursor-mark-anchor-eraser", include_bytes!("../../../assets/cursors/cursor-mark-anchor-eraser.svg")),
        ("cursor-mark-arc", include_bytes!("../../../assets/cursors/cursor-mark-arc.svg")),
        ("cursor-mark-bracket", include_bytes!("../../../assets/cursors/cursor-mark-bracket.svg")),
        ("cursor-mark-corner-radius", include_bytes!("../../../assets/cursors/cursor-mark-corner-radius.svg")),
        ("cursor-mark-corner-tool", include_bytes!("../../../assets/cursors/cursor-mark-corner-tool.svg")),
        ("cursor-mark-edge", include_bytes!("../../../assets/cursors/cursor-mark-edge.svg")),
        ("cursor-mark-extend-path", include_bytes!("../../../assets/cursors/cursor-mark-extend-path.svg")),
        ("cursor-mark-group-selection", include_bytes!("../../../assets/cursors/cursor-mark-group-selection.svg")),
        ("cursor-mark-join", include_bytes!("../../../assets/cursors/cursor-mark-join.svg")),
        ("cursor-magic-wand", include_bytes!("../../../assets/cursors/cursor-magic-wand.svg")),
        ("cursor-mark-line-segment", include_bytes!("../../../assets/cursors/cursor-mark-line-segment.svg")),
        ("cursor-mark-measure", include_bytes!("../../../assets/cursors/cursor-mark-measure.svg")),
        ("cursor-mark-measure-inspect", include_bytes!("../../../assets/cursors/cursor-mark-measure-inspect.svg")),
        ("cursor-mark-mesh-add", include_bytes!("../../../assets/cursors/cursor-mark-mesh-add.svg")),
        ("cursor-mark-objects-on-path", include_bytes!("../../../assets/cursors/cursor-mark-objects-on-path.svg")),
        ("cursor-mark-parametric-shape", include_bytes!("../../../assets/cursors/cursor-mark-parametric-shape.svg")),
        ("cursor-mark-polar-grid", include_bytes!("../../../assets/cursors/cursor-mark-polar-grid.svg")),
        ("cursor-mark-print-tiling", include_bytes!("../../../assets/cursors/cursor-mark-print-tiling.svg")),
        ("cursor-mark-rectangular-grid", include_bytes!("../../../assets/cursors/cursor-mark-rectangular-grid.svg")),
        ("cursor-mark-remove-stop", include_bytes!("../../../assets/cursors/cursor-mark-remove-stop.svg")),
        ("cursor-mark-reshape-segment", include_bytes!("../../../assets/cursors/cursor-mark-reshape-segment.svg")),
        ("cursor-mark-selection-copy", include_bytes!("../../../assets/cursors/cursor-mark-selection-copy.svg")),
        ("cursor-mark-selection-move", include_bytes!("../../../assets/cursors/cursor-mark-selection-move.svg")),
        ("cursor-mark-shared-edge", include_bytes!("../../../assets/cursors/cursor-mark-shared-edge.svg")),
        ("cursor-mark-slide-anchor", include_bytes!("../../../assets/cursors/cursor-mark-slide-anchor.svg")),
        ("cursor-mark-spiral", include_bytes!("../../../assets/cursors/cursor-mark-spiral.svg")),
        ("cursor-mark-square", include_bytes!("../../../assets/cursors/cursor-mark-square.svg")),
        ("cursor-mark-symbol-screener", include_bytes!("../../../assets/cursors/cursor-mark-symbol-screener.svg")),
        ("cursor-mark-symbol-scruncher", include_bytes!("../../../assets/cursors/cursor-mark-symbol-scruncher.svg")),
        ("cursor-mark-symbol-shifter", include_bytes!("../../../assets/cursors/cursor-mark-symbol-shifter.svg")),
        ("cursor-mark-symbol-sizer", include_bytes!("../../../assets/cursors/cursor-mark-symbol-sizer.svg")),
        ("cursor-mark-symbol-spinner", include_bytes!("../../../assets/cursors/cursor-mark-symbol-spinner.svg")),
        ("cursor-mark-symbol-sprayer", include_bytes!("../../../assets/cursors/cursor-mark-symbol-sprayer.svg")),
        ("cursor-mark-symbol-stainer", include_bytes!("../../../assets/cursors/cursor-mark-symbol-stainer.svg")),
        ("cursor-mark-symbol-styler", include_bytes!("../../../assets/cursors/cursor-mark-symbol-styler.svg")),
        ("cursor-mark-three-point-arc", include_bytes!("../../../assets/cursors/cursor-mark-three-point-arc.svg")),
        ("cursor-move", include_bytes!("../../../assets/cursors/cursor-move.svg")),
        ("cursor-not-allowed", include_bytes!("../../../assets/cursors/cursor-not-allowed.svg")),
        ("cursor-paintbrush", include_bytes!("../../../assets/cursors/cursor-paintbrush.svg")),
        ("cursor-paintbrush-close", include_bytes!("../../../assets/cursors/cursor-paintbrush-close.svg")),
        ("cursor-path-eraser", include_bytes!("../../../assets/cursors/cursor-path-eraser.svg")),
        ("cursor-pen-add", include_bytes!("../../../assets/cursors/cursor-pen-add.svg")),
        ("cursor-pen-close", include_bytes!("../../../assets/cursors/cursor-pen-close.svg")),
        ("cursor-pen-continue", include_bytes!("../../../assets/cursors/cursor-pen-continue.svg")),
        ("cursor-pen-convert", include_bytes!("../../../assets/cursors/cursor-pen-convert.svg")),
        ("cursor-pen-curvature", include_bytes!("../../../assets/cursors/cursor-pen-curvature.svg")),
        ("cursor-pen-delete", include_bytes!("../../../assets/cursors/cursor-pen-delete.svg")),
        ("cursor-pen-drawing", include_bytes!("../../../assets/cursors/cursor-pen-drawing.svg")),
        ("cursor-pen-join", include_bytes!("../../../assets/cursors/cursor-pen-join.svg")),
        ("cursor-pen-new", include_bytes!("../../../assets/cursors/cursor-pen-new.svg")),
        ("cursor-pen-quick", include_bytes!("../../../assets/cursors/cursor-pen-quick.svg")),
        ("cursor-pen-smart", include_bytes!("../../../assets/cursors/cursor-pen-smart.svg")),
        ("cursor-pencil", include_bytes!("../../../assets/cursors/cursor-pencil.svg")),
        ("cursor-pencil-close", include_bytes!("../../../assets/cursors/cursor-pencil-close.svg")),
        ("cursor-pencil-continue", include_bytes!("../../../assets/cursors/cursor-pencil-continue.svg")),
        ("cursor-pencil-new", include_bytes!("../../../assets/cursors/cursor-pencil-new.svg")),
        ("cursor-pencil-straight", include_bytes!("../../../assets/cursors/cursor-pencil-straight.svg")),
        ("cursor-puppet-pin", include_bytes!("../../../assets/cursors/cursor-puppet-pin.svg")),
        ("cursor-resize-h", include_bytes!("../../../assets/cursors/cursor-resize-h.svg")),
        ("cursor-resize-nesw", include_bytes!("../../../assets/cursors/cursor-resize-nesw.svg")),
        ("cursor-resize-nwse", include_bytes!("../../../assets/cursors/cursor-resize-nwse.svg")),
        ("cursor-resize-v", include_bytes!("../../../assets/cursors/cursor-resize-v.svg")),
        ("cursor-scissors", include_bytes!("../../../assets/cursors/cursor-scissors.svg")),
        ("cursor-scissors-not-allowed", include_bytes!("../../../assets/cursors/cursor-scissors-not-allowed.svg")),
        ("cursor-select-by-path", include_bytes!("../../../assets/cursors/cursor-select-by-path.svg")),
        ("cursor-shaper", include_bytes!("../../../assets/cursors/cursor-shaper.svg")),
        ("cursor-shared-points", include_bytes!("../../../assets/cursors/cursor-shared-points.svg")),
        ("cursor-shared-points-add", include_bytes!("../../../assets/cursors/cursor-shared-points-add.svg")),
        ("cursor-shared-points-anchor", include_bytes!("../../../assets/cursors/cursor-shared-points-anchor.svg")),
        ("cursor-shared-points-anchor-selected", include_bytes!("../../../assets/cursors/cursor-shared-points-anchor-selected.svg")),
        ("cursor-shared-points-copy", include_bytes!("../../../assets/cursors/cursor-shared-points-copy.svg")),
        ("cursor-shared-points-delete", include_bytes!("../../../assets/cursors/cursor-shared-points-delete.svg")),
        ("cursor-shared-points-move", include_bytes!("../../../assets/cursors/cursor-shared-points-move.svg")),
        ("cursor-shared-points-segment", include_bytes!("../../../assets/cursors/cursor-shared-points-segment.svg")),
        ("cursor-smooth", include_bytes!("../../../assets/cursors/cursor-smooth.svg")),
        ("cursor-type-vertical", include_bytes!("../../../assets/cursors/cursor-type-vertical.svg")),
        ("cursor-width", include_bytes!("../../../assets/cursors/cursor-width.svg")),
        ("cursor-width-add", include_bytes!("../../../assets/cursors/cursor-width-add.svg")),
        ("cursor-width-point", include_bytes!("../../../assets/cursors/cursor-width-point.svg")),
    ],
);

/// Where the glyphs that start at the box's upper left have their tip, in the icon's 24-unit box.
const TIP: Vec2 = Vec2::new(2.0, 2.0);
/// Where the glyphs held as a pen is (the pipette, the pencil, the pushpin) have their tip, at the box's lower left.
const HELD_TIP: Vec2 = Vec2::new(2.0, 22.0);
/// The end of the lasso's rope, below its loop, where the tapered rope is thick enough to see.
const ROPE_END: Vec2 = Vec2::new(4.0, 21.5);
/// The middle of the top edge of the Anchor Point caret's hollow square, the glyph's tip.
const CARET: Vec2 = Vec2::new(12.0, 3.5);
/// The blade's point of the knife, at the box's lower left, where the blade is wide enough to see.
const BLADE_POINT: Vec2 = Vec2::new(2.9, 22.3);
/// The middle of the box: the crossing of the move, resize and not-allowed glyphs and the vertical I-beam's center.
const CENTER: Vec2 = Vec2::new(12.0, 12.0);
/// The bottom of the drop below the paint bucket.
const BUCKET_DROP: Vec2 = Vec2::new(18.6, 21.6);
/// The bottom of the drop beside the Live Paint diamond.
const DIAMOND_DROP: Vec2 = Vec2::new(19.8, 21.9);
/// The point of the brush's bristles, at its lower left.
const BRISTLE_TIP: Vec2 = Vec2::new(1.4, 22.4);

/// The side of the box of the glyphs drawn whole, with their white edge, in points. The hotspots below are in this box.
const DRAWN_BOX: f32 = 48.0;
/// The tip of the pens, and the point of the arrow or the crosshair that a mark is drawn beside.
const POINT: Vec2 = Vec2::new(14.0, 14.0);
/// The tip of the paintbrush's bristles, at its lower left.
const BRUSH_TIP: Vec2 = Vec2::new(14.0, 34.0);
/// The middle of the magic wand's tip, at its upper left.
const WAND_TIP: Vec2 = Vec2::new(14.5, 14.5);
/// The corner of the mark at the points of the scissors' blades.
const BLADES_CORNER: Vec2 = Vec2::new(11.8, 11.9);
/// The corner of the mark at the path eraser's working end.
const ERASER_CORNER: Vec2 = Vec2::new(11.95, 36.15);
/// The middle of the hand, open or closed.
const PALM: Vec2 = Vec2::new(24.0, 24.0);

fn system(icon: CursorIcon) -> cb::Cursor {
    cb::Cursor::System(icon)
}

/// A tool's icon on the pointer, with its `hotspot` and an optional badge.
fn tool(icon: &'static str, hotspot: Vec2, badge: Option<CursorBadge>) -> cb::Cursor {
    PaintedCursor::tool(IconId::new(icon), hotspot, badge).into()
}

/// The pointer `pointer` with the small icon `mark` below and right of it.
fn marked(pointer: PointerGlyph, mark: &'static str) -> cb::Cursor {
    PaintedCursor::pointer_tool(pointer, IconId::new(mark)).into()
}

/// The glyph `icon` as its file draws it, white edge included, with `hotspot` on the pointer.
fn drawn(icon: &'static str, hotspot: Vec2) -> cb::Cursor {
    PaintedCursor::drawn(IconId::new(icon), DRAWN_BOX, hotspot).into()
}

/// The pointer `pointer` with the mark `icon` where its file draws it.
fn beside(pointer: PointerGlyph, icon: &'static str) -> cb::Cursor {
    PaintedCursor::drawn_beside(pointer, IconId::new(icon), DRAWN_BOX, POINT).into()
}

/// The open and the closed hand of every tool that pans.
pub(crate) fn hand_pointers() -> HandPointers {
    HandPointers::new(IconId::new("cursor-hand"), IconId::new("cursor-hand-grab"), DRAWN_BOX, PALM)
}

/// The rotate pointer beside a box, at `octant` from the box's centre (0 up, clockwise in 45° steps).
/// Its arc bends round the corner it is at, so it opens toward the centre: opposite the octant.
fn turn_toward(octant: u8) -> cb::Cursor {
    let angle = f32::from(octant % 8) * std::f32::consts::FRAC_PI_4;
    PaintedCursor::turn(Vec2::new(-angle.sin(), angle.cos())).into()
}

/// Whether the tool's brush tip ([`vectorcraft_tools::Tool::pointer_ring`]) takes the place of the cursor `c`. With
/// precise cursors `c` is what [`Cursor::precise`] gives, so every crosshair does. The liquify tools have the crosshair
/// either way.
pub(crate) fn takes_tip(c: Cursor) -> bool {
    matches!(c, Cursor::Crosshair | Cursor::BlobBrush | Cursor::Eraser | Cursor::Paintbrush | Cursor::PaintbrushClose)
}

/// The brush tip `ring` through `view` with its center marked, as one cursor: black on a white halo, so it reads on any
/// art. The mark is the closing circle where the tool's cursor `c` closes a path, and else a cross. A painting tool's tip
/// without the room for the cross leaves it out while its ring is short enough to show where its center is; a tool that
/// aims with a crosshair keeps it at any size. Under a few points on screen the tip is a dot between the arms of a
/// crosshair. With precise cursors (Use Precise Cursors or Caps Lock) the ring goes round the plain crosshair at any size;
/// a ring with a point that is not finite is left out.
pub(crate) fn tip_cursor(c: Cursor, ring: TipRing, cx: &ToolContext<'_>, view: &cb::CanvasView) -> cb::Cursor {
    let axes = [(1.0, 0.0), (0.0, 1.0)].map(|(x, y)| view.map_vec((ring.map * Point::new(ring.radius * x, ring.radius * y)).to_vec2()));
    if cx.precise() {
        let outline = CursorRing::new(ellipse(Pos2::ZERO, axes));
        return PaintedCursor::Crosshair.ringed(vec![outline]).toned(RingTone::BlackOnWhite).into();
    }
    let tip = BrushTip::round(2.0 * ring.radius, ring.radius);
    let options = BrushCursorOptions::new(PaintingCursor::NormalBrushTip).caps_lock_precise(false);
    let badge = (c == Cursor::PaintbrushClose).then_some(CursorBadge::Close);
    let (shortest, longest) = ellipse_radii(axes[0], axes[1]);
    // The cross and as much again between its arms and the ring.
    let room = shortest >= 2.0 * PaintedCursor::CENTRE_ARM;
    // The sides of a long flat tip run past the pointer like two lines, with nothing to tell where along them it is.
    let long = longest > 8.0 * PaintedCursor::CENTRE_ARM;
    let cross = badge.is_none() && (room || long || c == Cursor::Crosshair);
    BrushCursor::new(&tip).pose(TipPose::from_linear(ring.map)).centre(cross).badge(badge).tone(RingTone::BlackOnWhite).cursor(cx, &options, view)
}

/// Whether the circle of the tool's brush ([`vectorcraft_tools::Tool::pointer_circle`]) is drawn round the cursor `c`: the
/// tool's own cursor, not one it shows for something else, such as the arrow of a tool that Cmd (Ctrl elsewhere) lends.
pub(crate) fn takes_circle(c: Cursor) -> bool {
    matches!(
        c,
        Cursor::SymbolSprayer
            | Cursor::SymbolShifter
            | Cursor::SymbolScruncher
            | Cursor::SymbolSizer
            | Cursor::SymbolSpinner
            | Cursor::SymbolStainer
            | Cursor::SymbolScreener
            | Cursor::SymbolStyler
            | Cursor::AnchorEraser
            | Cursor::SharedEdge
    )
}

/// The cursor of `c` with the brush's `circle` through `view` round it, and its intensity as a dashed circle, as one
/// cursor: the circles are black on a white halo, as a brush tip is.
pub(crate) fn circled_cursor(c: Cursor, circle: BrushCircle, view: &cb::CanvasView) -> cb::Cursor {
    let ring = |radius: f64| ellipse(egui::Pos2::ZERO, [Point::new(radius, 0.0), Point::new(0.0, radius)].map(|p| view.map_vec(p.to_vec2())));
    let mut rings = vec![CursorRing::new(ring(circle.radius))];
    rings.extend(circle.intensity.map(|radius| CursorRing::dashed(ring(radius))));
    match tool_cursor(c) {
        cb::Cursor::Painted(pointer) => pointer.ringed(rings).toned(RingTone::BlackOnWhite).into(),
        system => system,
    }
}

/// The shortest and the longest radius of the ellipse `u` cos t + `v` sin t.
fn ellipse_radii(u: Vec2, v: Vec2) -> (f32, f32) {
    // The singular values of the matrix with the columns `u` and `v`: their squares add up to `sum`, and their product
    // is `area`.
    let (sum, area) = (u.length_sq() + v.length_sq(), (u.x * v.y - u.y * v.x).abs());
    let longest = ((sum + (sum * sum - 4.0 * area * area).max(0.0).sqrt()) / 2.0).sqrt();
    (if longest > 0.0 { area / longest } else { 0.0 }, longest)
}

/// The cursor service's cursor for the tools' cursor `c`. A tool whose glyph has a point of its own (a pencil's lead,
/// a brush's bristles) is that glyph with the point on the pointer; a tool that aims at an exact spot and has none is
/// a crosshair with a mark beside it: a drawing of what the tool does (Measure, the symbolism tools), a simpler shape
/// where that says what a press does (Slice, Blend, the Shape Builder), or a small picture of what the tool draws (the
/// line, arc, spiral and grid tools).
/// The marks do not follow Preferences › User Interface › Tool Icons, since Classic shows one icon for several of these
/// tools.
pub fn tool_cursor(c: Cursor) -> cb::Cursor {
    use PointerGlyph::{Arrow, Crosshair, HollowArrow};
    match c {
        Cursor::Arrow => PaintedCursor::arrow(false).into(),
        Cursor::ArrowHollow => PaintedCursor::arrow(true).into(),
        Cursor::DirectAnchor => PaintedCursor::anchor_selection(false).into(),
        Cursor::DirectAnchorSelected => PaintedCursor::anchor_selection(true).into(),
        Cursor::ReshapeSegment => beside(HollowArrow, "cursor-mark-reshape-segment"),
        Cursor::GroupSelection => beside(HollowArrow, "cursor-mark-group-selection"),
        Cursor::SharedPoints => drawn("cursor-shared-points", POINT),
        Cursor::SharedPointsAdd => drawn("cursor-shared-points-add", POINT),
        Cursor::SharedPointsDelete => drawn("cursor-shared-points-delete", POINT),
        Cursor::SharedPointsAnchor => tool("cursor-shared-points-anchor", TIP, None),
        Cursor::SharedPointsAnchorSelected => tool("cursor-shared-points-anchor-selected", TIP, None),
        Cursor::SharedPointsSegment => tool("cursor-shared-points-segment", TIP, None),
        Cursor::SharedPointsMove => tool("cursor-shared-points-move", TIP, None),
        Cursor::SharedPointsCopy => tool("cursor-shared-points-copy", TIP, None),
        Cursor::SelectByPath => tool("cursor-select-by-path", TIP, None),
        Cursor::SelectionMove => beside(Arrow, "cursor-mark-selection-move"),
        Cursor::SelectionCopy => beside(Arrow, "cursor-mark-selection-copy"),
        Cursor::Move => tool("cursor-move", CENTER, None),
        Cursor::Crosshair => PaintedCursor::Crosshair.into(),
        Cursor::ResizeH => tool("cursor-resize-h", CENTER, None),
        Cursor::ResizeV => tool("cursor-resize-v", CENTER, None),
        Cursor::ResizeNwSe => tool("cursor-resize-nwse", CENTER, None),
        Cursor::ResizeNeSw => tool("cursor-resize-nesw", CENTER, None),
        Cursor::ShearH => PaintedCursor::skew(Vec2::new(1.0, 0.0)).into(),
        Cursor::ShearV => PaintedCursor::skew(Vec2::new(0.0, -1.0)).into(),
        Cursor::Rotate => turn_toward(0),
        Cursor::RotateToward(octant) => turn_toward(octant),
        Cursor::CornerRadius => beside(HollowArrow, "cursor-mark-corner-radius"),
        Cursor::Pen => drawn("cursor-pen-new", POINT),
        Cursor::QuickPen => drawn("cursor-pen-quick", POINT),
        Cursor::PenDrawing => drawn("cursor-pen-drawing", POINT),
        Cursor::PenAdd => drawn("cursor-pen-add", POINT),
        Cursor::PenDelete => drawn("cursor-pen-delete", POINT),
        Cursor::PenClose => drawn("cursor-pen-close", POINT),
        Cursor::PenContinue => drawn("cursor-pen-continue", POINT),
        Cursor::PenJoin => drawn("cursor-pen-join", POINT),
        Cursor::PenConvert => drawn("cursor-pen-convert", POINT),
        Cursor::Curvature => drawn("cursor-pen-curvature", POINT),
        Cursor::AnchorPoint => tool("cursor-anchor-point", CARET, None),
        Cursor::Text => PaintedCursor::IBeam.into(),
        Cursor::TypeVertical | Cursor::TypeAreaVertical | Cursor::TypeOnPathVertical => tool("cursor-type-vertical", CENTER, None),
        Cursor::TypeArea => PaintedCursor::type_on(false).into(),
        Cursor::TypeOnPath => PaintedCursor::type_on(true).into(),
        Cursor::Hand => PaintedCursor::Hand.into(),
        Cursor::HandGrab => PaintedCursor::Grabbing.into(),
        Cursor::ZoomIn => PaintedCursor::zoom(false).into(),
        Cursor::ZoomOut => PaintedCursor::zoom(true).into(),
        Cursor::Eyedropper => tool("pipette", HELD_TIP, None),
        Cursor::NotAllowed => tool("cursor-not-allowed", CENTER, None),
        // The window-wide wait pointer of a long operation, not a canvas tool's cursor.
        Cursor::Busy => system(CursorIcon::Progress),
        Cursor::AddStop => beside(HollowArrow, "cursor-mark-add-stop"),
        Cursor::RemoveStop => beside(HollowArrow, "cursor-mark-remove-stop"),
        Cursor::Slice => marked(Crosshair, "dc-slice-tool"),
        Cursor::SliceSelect => marked(Arrow, "dc-slice-tool"),
        Cursor::Width => marked(Arrow, "cursor-width"),
        Cursor::WidthAdd => marked(Arrow, "cursor-width-add"),
        Cursor::WidthPoint => marked(Arrow, "cursor-width-point"),
        Cursor::Blend => marked(Crosshair, "square"),
        Cursor::BlendObject => marked(Crosshair, "cursor-mark-square"),
        Cursor::BlendAnchor => marked(Crosshair, "circle"),
        Cursor::PathBracket => marked(Arrow, "cursor-mark-bracket"),
        Cursor::TypeWidget => marked(Arrow, "type"),
        Cursor::LoadedText => tool("cursor-loaded-text", TIP, None),
        Cursor::LoadedTextLink => tool("cursor-loaded-text-link", TIP, None),
        Cursor::ShapeBuilder => marked(Crosshair, "plus"),
        Cursor::ShapeBuilderErase => marked(Crosshair, "minus"),
        Cursor::Pencil => tool("cursor-pencil", HELD_TIP, None),
        Cursor::PencilNew => tool("cursor-pencil-new", HELD_TIP, None),
        Cursor::PencilClose => tool("cursor-pencil-close", HELD_TIP, None),
        Cursor::PencilStraight => tool("cursor-pencil-straight", HELD_TIP, None),
        Cursor::PencilContinue => tool("cursor-pencil-continue", HELD_TIP, None),
        Cursor::Paintbrush => drawn("cursor-paintbrush", BRUSH_TIP),
        Cursor::PaintbrushClose => drawn("cursor-paintbrush-close", BRUSH_TIP),
        Cursor::Smooth => tool("cursor-smooth", HELD_TIP, None),
        Cursor::Shaper => tool("cursor-shaper", HELD_TIP, None),
        Cursor::PathEraser => drawn("cursor-path-eraser", ERASER_CORNER),
        Cursor::Join => beside(Crosshair, "cursor-mark-join"),
        Cursor::Lasso => tool("dc-lasso", ROPE_END, None),
        Cursor::MagicWand => drawn("cursor-magic-wand", WAND_TIP),
        Cursor::Scissors => drawn("cursor-scissors", BLADES_CORNER),
        Cursor::ScissorsNotAllowed => drawn("cursor-scissors-not-allowed", BLADES_CORNER),
        Cursor::PuppetPin => tool("cursor-puppet-pin", HELD_TIP, None),
        Cursor::SmartPen => drawn("cursor-pen-smart", POINT),
        Cursor::MeshAdd => beside(Crosshair, "cursor-mark-mesh-add"),
        Cursor::Measure => beside(Crosshair, "cursor-mark-measure"),
        Cursor::ObjectsOnPath => beside(Crosshair, "cursor-mark-objects-on-path"),
        Cursor::PrintTiling => beside(Crosshair, "cursor-mark-print-tiling"),
        // The brush's circle goes round these ([`circled_cursor`]).
        Cursor::SymbolSprayer => beside(Crosshair, "cursor-mark-symbol-sprayer"),
        Cursor::SymbolShifter => beside(Crosshair, "cursor-mark-symbol-shifter"),
        Cursor::SymbolScruncher => beside(Crosshair, "cursor-mark-symbol-scruncher"),
        Cursor::SymbolSizer => beside(Crosshair, "cursor-mark-symbol-sizer"),
        Cursor::SymbolSpinner => beside(Crosshair, "cursor-mark-symbol-spinner"),
        Cursor::SymbolStainer => beside(Crosshair, "cursor-mark-symbol-stainer"),
        Cursor::SymbolScreener => beside(Crosshair, "cursor-mark-symbol-screener"),
        Cursor::SymbolStyler => beside(Crosshair, "cursor-mark-symbol-styler"),
        Cursor::AnchorEraser => beside(Crosshair, "cursor-mark-anchor-eraser"),
        Cursor::SharedEdge => beside(Crosshair, "cursor-mark-shared-edge"),
        Cursor::ExtendPath => beside(Crosshair, "cursor-mark-extend-path"),
        Cursor::MeasureInspect => beside(Crosshair, "cursor-mark-measure-inspect"),
        Cursor::ParametricShape => beside(Crosshair, "cursor-mark-parametric-shape"),
        Cursor::CornerTool => beside(Crosshair, "cursor-mark-corner-tool"),
        Cursor::SlideAnchor => beside(Crosshair, "cursor-mark-slide-anchor"),
        Cursor::LineSegment => marked(Crosshair, "cursor-mark-line-segment"),
        Cursor::Arc => marked(Crosshair, "cursor-mark-arc"),
        Cursor::ThreePointArc => marked(Crosshair, "cursor-mark-three-point-arc"),
        Cursor::Spiral => marked(Crosshair, "cursor-mark-spiral"),
        Cursor::RectangularGrid => marked(Crosshair, "cursor-mark-rectangular-grid"),
        Cursor::PolarGrid => marked(Crosshair, "cursor-mark-polar-grid"),
        // Only the center: [`tip_cursor`] shows the tip round the pointer.
        Cursor::BlobBrush | Cursor::Eraser => PaintedCursor::circle(1.25).into(),
        Cursor::Knife => tool("dc-knife", BLADE_POINT, None),
        Cursor::LivePaintBucket => tool("dc-paint-bucket", BUCKET_DROP, None),
        Cursor::LivePaintBucketFace => tool("dc-live-bucket", DIAMOND_DROP, None),
        Cursor::LivePaintBucketEdge => tool("dc-paintbrush", BRISTLE_TIP, None),
        Cursor::LivePaintSelectFace => marked(Arrow, "cursor-mark-square"),
        Cursor::LivePaintSelectEdge => marked(Arrow, "cursor-mark-edge"),
        Cursor::LivePaintSelectOutside => marked(Arrow, "x"),
    }
}

/// While a long operation runs (a file opens, a background save or export), the busy pointer
/// over the whole window, above every component's and the tools' cursors.
pub(crate) fn request_busy(app: &crate::VectorcraftApp, ctx: &egui::Context) {
    if crate::opening::long_operation_busy(app) {
        craft::ui::runtime::cursor::request(ctx, system(CursorIcon::Progress), CursorPriority::Drag);
    }
}

/// Makes the window cursor images the app's own size: from the next pass on, every image the
/// framework hands to the window is cut down to its drawn pixels ([`TrimCursorImages`]).
pub(crate) fn trim_window_images(ctx: &egui::Context) {
    if ctx.plugin_opt::<TrimCursorImages>().is_none() {
        ctx.add_plugin(TrimCursorImages::default());
    }
}

/// Cuts each window cursor image down to its drawn pixels before the window takes it. The
/// framework centers the hotspot in a square image, so a pen drawn 24 by 23 pixels comes as a
/// 49 by 49 image, mostly transparent. The trimmed image is about the drawing's size, at the
/// display's scale, with the hotspot on the same pixel of the drawing.
#[derive(Default)]
struct TrimCursorImages {
    /// The last image the framework handed over and its trimmed copy. The window keys its cursor
    /// on the pixel buffer, so the same image keeps the same trimmed buffer from pass to pass.
    last: Option<(egui::CustomCursorImage, egui::CustomCursorImage)>,
    /// The image of the last pass egui presented and its trimmed copy, which the window shows. It stays alive while discarded passes trim other images, so no new buffer takes the
    /// address the window keys its cursor on.
    shown: Option<(egui::CustomCursorImage, egui::CustomCursorImage)>,
}

impl egui::Plugin for TrimCursorImages {
    fn debug_name(&self) -> &'static str {
        "TrimCursorImages"
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        // egui discards a pass that asks for it unless the pass is the last one it allows.
        let passes = output.platform_output.num_completed_passes;
        let discarded = output.platform_output.requested_discard() && passes < ctx.options(|o| o.max_passes.get());
        let Some(image) = output.platform_output.cursor_image.as_mut() else { return };
        let same = |pair: &&(egui::CustomCursorImage, egui::CustomCursorImage)| std::sync::Arc::ptr_eq(&pair.0.rgba, &image.rgba);
        let pair = match self.last.as_ref().filter(same).or(self.shown.as_ref().filter(same)) {
            Some(pair) => pair.clone(),
            None => (image.clone(), trimmed_image(image).unwrap_or_else(|| image.clone())),
        };
        if !discarded {
            self.shown = Some(pair.clone());
        }
        *image = pair.1.clone();
        self.last = Some(pair);
    }
}

/// `image` cut down to the smallest box that holds every pixel with any alpha and the hotspot,
/// with the hotspot moved by the cut; `None` when no row or column can go, or when the buffer
/// does not match the size.
pub(crate) fn trimmed_image(image: &egui::CustomCursorImage) -> Option<egui::CustomCursorImage> {
    let [w, h] = image.size.map(usize::from);
    let [hx, hy] = image.hotspot.map(usize::from);
    if image.rgba.len() != w * h * 4 || hx >= w || hy >= h {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (hx, hy, hx, hy);
    for (i, px) in image.rgba.as_chunks::<4>().0.iter().enumerate() {
        if px[3] > 0 {
            let (x, y) = (i % w, i / w);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
    }
    if (x0, y0, x1 + 1, y1 + 1) == (0, 0, w, h) {
        return None;
    }
    let rgba: Vec<u8> = (y0..=y1).flat_map(|y| image.rgba[(y * w + x0) * 4..(y * w + x1 + 1) * 4].iter().copied()).collect();
    let side = |n: usize| u16::try_from(n).ok();
    Some(egui::CustomCursorImage { rgba: rgba.into(), size: [side(x1 + 1 - x0)?, side(y1 + 1 - y0)?], hotspot: [side(hx - x0)?, side(hy - y0)?] })
}

/// The cursors the tools show on the canvas.
#[cfg(test)]
const GLYPHS: &[Cursor] = &[
    Cursor::Hand,
    Cursor::HandGrab,
    Cursor::ZoomIn,
    Cursor::ZoomOut,
    Cursor::Arrow,
    Cursor::ArrowHollow,
    Cursor::DirectAnchor,
    Cursor::DirectAnchorSelected,
    Cursor::ReshapeSegment,
    Cursor::GroupSelection,
    Cursor::SharedPoints,
    Cursor::SharedPointsAdd,
    Cursor::SharedPointsDelete,
    Cursor::SharedPointsAnchor,
    Cursor::SharedPointsAnchorSelected,
    Cursor::SharedPointsSegment,
    Cursor::SharedPointsMove,
    Cursor::SharedPointsCopy,
    Cursor::SelectByPath,
    Cursor::SelectionCopy,
    Cursor::SelectionMove,
    Cursor::Move,
    Cursor::Crosshair,
    Cursor::ResizeH,
    Cursor::ResizeV,
    Cursor::ResizeNwSe,
    Cursor::ResizeNeSw,
    Cursor::ShearH,
    Cursor::ShearV,
    Cursor::Rotate,
    Cursor::RotateToward(1),
    Cursor::CornerRadius,
    Cursor::Pen,
    Cursor::QuickPen,
    Cursor::PenDrawing,
    Cursor::PenAdd,
    Cursor::PenDelete,
    Cursor::PenClose,
    Cursor::PenContinue,
    Cursor::PenJoin,
    Cursor::PenConvert,
    Cursor::AnchorPoint,
    Cursor::Curvature,
    Cursor::Text,
    Cursor::Eyedropper,
    Cursor::AddStop,
    Cursor::RemoveStop,
    Cursor::Slice,
    Cursor::SliceSelect,
    Cursor::Width,
    Cursor::WidthAdd,
    Cursor::WidthPoint,
    Cursor::Blend,
    Cursor::BlendObject,
    Cursor::BlendAnchor,
    Cursor::ObjectsOnPath,
    Cursor::PathBracket,
    Cursor::TypeWidget,
    Cursor::LoadedText,
    Cursor::LoadedTextLink,
    Cursor::ShapeBuilder,
    Cursor::ShapeBuilderErase,
    Cursor::Lasso,
    Cursor::MagicWand,
    Cursor::Pencil,
    Cursor::PencilNew,
    Cursor::PencilClose,
    Cursor::PencilStraight,
    Cursor::PencilContinue,
    Cursor::Paintbrush,
    Cursor::PaintbrushClose,
    Cursor::BlobBrush,
    Cursor::Eraser,
    Cursor::Smooth,
    Cursor::PathEraser,
    Cursor::Join,
    Cursor::Knife,
    Cursor::Shaper,
    Cursor::LivePaintBucket,
    Cursor::LivePaintBucketFace,
    Cursor::LivePaintBucketEdge,
    Cursor::LivePaintSelectFace,
    Cursor::LivePaintSelectEdge,
    Cursor::LivePaintSelectOutside,
    Cursor::Measure,
    Cursor::PrintTiling,
    Cursor::SymbolSprayer,
    Cursor::SymbolShifter,
    Cursor::SymbolScruncher,
    Cursor::SymbolSizer,
    Cursor::SymbolSpinner,
    Cursor::SymbolStainer,
    Cursor::SymbolScreener,
    Cursor::SymbolStyler,
    Cursor::TypeVertical,
    Cursor::TypeArea,
    Cursor::TypeAreaVertical,
    Cursor::TypeOnPath,
    Cursor::TypeOnPathVertical,
    Cursor::Scissors,
    Cursor::ScissorsNotAllowed,
    Cursor::MeshAdd,
    Cursor::PuppetPin,
    Cursor::AnchorEraser,
    Cursor::ExtendPath,
    Cursor::MeasureInspect,
    Cursor::ParametricShape,
    Cursor::CornerTool,
    Cursor::SlideAnchor,
    Cursor::SharedEdge,
    Cursor::SmartPen,
    Cursor::LineSegment,
    Cursor::Arc,
    Cursor::ThreePointArc,
    Cursor::Spiral,
    Cursor::RectangularGrid,
    Cursor::PolarGrid,
];

#[cfg(test)]
mod tests;
