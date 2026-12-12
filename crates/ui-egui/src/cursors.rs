//! Tool cursors as framework cursors: the tools' [`Cursor`] names a look, [`tool_cursor`] maps it to
//! the cursor service's system or painted cursor, and the glyphs the framework has no art for are
//! the SVGs of [`CURSOR_ICONS`] (`assets/cursors`).

// PLAN: this file needs the `craft` facade (feature `behavior`) in crates/ui-egui/Cargo.toml (not in this set's Files table).

use craft::behavior as cb;
use craft::behavior::{CursorBadge, CursorIcon, CursorPriority, IconId, PaintedCursor, PointerGlyph};
use craft::ui::primitives::AppIcons;
use egui::Vec2;
use vectorcraft_tools::Cursor;

/// The set of cursor glyphs the framework's catalog does not have. Every name starts with
/// `cursor-` so the catalog and the app's icon set never hold the same name. Registered beside
/// the app's icon set in the host build.
pub static CURSOR_ICONS: AppIcons = AppIcons::new(
    "vectorcraft-cursors",
    None,
    &[
        ("cursor-anchor-point", include_bytes!("../../../assets/cursors/cursor-anchor-point.svg")),
        ("cursor-direct-anchor", include_bytes!("../../../assets/cursors/cursor-direct-anchor.svg")),
        ("cursor-direct-anchor-selected", include_bytes!("../../../assets/cursors/cursor-direct-anchor-selected.svg")),
        ("cursor-loaded-text", include_bytes!("../../../assets/cursors/cursor-loaded-text.svg")),
        ("cursor-loaded-text-link", include_bytes!("../../../assets/cursors/cursor-loaded-text-link.svg")),
        ("cursor-mark-bracket", include_bytes!("../../../assets/cursors/cursor-mark-bracket.svg")),
        ("cursor-mark-edge", include_bytes!("../../../assets/cursors/cursor-mark-edge.svg")),
        ("cursor-mark-line-level", include_bytes!("../../../assets/cursors/cursor-mark-line-level.svg")),
        ("cursor-mark-line-rising", include_bytes!("../../../assets/cursors/cursor-mark-line-rising.svg")),
        ("cursor-mark-ring", include_bytes!("../../../assets/cursors/cursor-mark-ring.svg")),
        ("cursor-mark-square", include_bytes!("../../../assets/cursors/cursor-mark-square.svg")),
        ("cursor-mark-star", include_bytes!("../../../assets/cursors/cursor-mark-star.svg")),
        ("cursor-move", include_bytes!("../../../assets/cursors/cursor-move.svg")),
        ("cursor-not-allowed", include_bytes!("../../../assets/cursors/cursor-not-allowed.svg")),
        ("cursor-pen-convert", include_bytes!("../../../assets/cursors/cursor-pen-convert.svg")),
        ("cursor-pen-curvature", include_bytes!("../../../assets/cursors/cursor-pen-curvature.svg")),
        ("cursor-pen-join", include_bytes!("../../../assets/cursors/cursor-pen-join.svg")),
        ("cursor-pen-new", include_bytes!("../../../assets/cursors/cursor-pen-new.svg")),
        ("cursor-reshape-segment", include_bytes!("../../../assets/cursors/cursor-reshape-segment.svg")),
        ("cursor-resize-h", include_bytes!("../../../assets/cursors/cursor-resize-h.svg")),
        ("cursor-resize-nesw", include_bytes!("../../../assets/cursors/cursor-resize-nesw.svg")),
        ("cursor-resize-nwse", include_bytes!("../../../assets/cursors/cursor-resize-nwse.svg")),
        ("cursor-resize-v", include_bytes!("../../../assets/cursors/cursor-resize-v.svg")),
        ("cursor-select-by-path", include_bytes!("../../../assets/cursors/cursor-select-by-path.svg")),
        ("cursor-type-vertical", include_bytes!("../../../assets/cursors/cursor-type-vertical.svg")),
        ("cursor-width", include_bytes!("../../../assets/cursors/cursor-width.svg")),
        ("cursor-width-add", include_bytes!("../../../assets/cursors/cursor-width-add.svg")),
        ("cursor-width-point", include_bytes!("../../../assets/cursors/cursor-width-point.svg")),
    ],
);

/// Where the glyphs that start at the box's upper left have their tip, in the icon's 24-unit box.
const TIP: Vec2 = Vec2::new(2.0, 2.0);
/// The pipette's sampling tip, at the box's lower left.
const PIPETTE_TIP: Vec2 = Vec2::new(2.0, 22.0);
/// The middle of the Anchor Point caret's square.
const CARET: Vec2 = Vec2::new(12.0, 6.0);
/// The blade's point of the knife, at the box's upper right.
const BLADE_POINT: Vec2 = Vec2::new(20.0, 4.0);
/// The middle of the box: the crossing of the move, resize and not-allowed glyphs and the vertical I-beam's center.
const CENTER: Vec2 = Vec2::new(12.0, 12.0);
/// The bottom of the drop below the paint bucket.
const BUCKET_DROP: Vec2 = Vec2::new(20.0, 22.0);
/// The bottom of the drop beside the Live Paint diamond.
const DIAMOND_DROP: Vec2 = Vec2::new(20.0, 18.0);
/// The middle of the brush's bristle edge, at its lower left.
const BRISTLE_TIP: Vec2 = Vec2::new(6.0, 17.5);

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

/// The system arrow with a badge.
fn badged(badge: CursorBadge) -> cb::Cursor {
    PaintedCursor::badged(CursorIcon::Default, badge).into()
}

/// The rotate pointer beside a box, at `octant` from the box's centre (0 up, clockwise in 45° steps).
/// Its arc bends round the corner it is at, so it opens toward the centre: opposite the octant.
fn turn_toward(octant: u8) -> cb::Cursor {
    let angle = f32::from(octant % 8) * std::f32::consts::FRAC_PI_4;
    PaintedCursor::turn(Vec2::new(-angle.sin(), angle.cos())).into()
}

/// The cursor service's cursor for the tools' cursor `c`. A cursor not drawn yet shows the one it
/// borrows ([`Cursor::stand_in`]).
pub fn tool_cursor(c: Cursor) -> cb::Cursor {
    use PointerGlyph::{Arrow, Crosshair};
    match c {
        Cursor::Arrow => PaintedCursor::arrow(false).into(),
        Cursor::ArrowHollow => PaintedCursor::arrow(true).into(),
        Cursor::DirectAnchor => tool("cursor-direct-anchor", TIP, None),
        Cursor::DirectAnchorSelected => tool("cursor-direct-anchor-selected", TIP, None),
        Cursor::ReshapeSegment => tool("cursor-reshape-segment", TIP, None),
        Cursor::GroupSelection => badged(CursorBadge::Add),
        Cursor::SelectByPath => tool("cursor-select-by-path", TIP, None),
        Cursor::SelectionMove => badged(CursorBadge::Move),
        Cursor::SelectionCopy => badged(CursorBadge::Copy),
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
        Cursor::CornerRadius => badged(CursorBadge::Corner),
        Cursor::Pen => tool("cursor-pen-new", TIP, None),
        Cursor::PenDrawing => tool("pen-tool", TIP, None),
        Cursor::PenAdd => tool("pen-tool", TIP, Some(CursorBadge::Add)),
        Cursor::PenDelete => tool("pen-tool", TIP, Some(CursorBadge::Subtract)),
        Cursor::PenClose => tool("pen-tool", TIP, Some(CursorBadge::Close)),
        Cursor::PenContinue => tool("pen-tool", TIP, Some(CursorBadge::Continue)),
        Cursor::PenJoin => tool("cursor-pen-join", TIP, None),
        Cursor::PenConvert => tool("cursor-pen-convert", TIP, None),
        Cursor::Curvature => tool("cursor-pen-curvature", TIP, None),
        Cursor::AnchorPoint => tool("cursor-anchor-point", CARET, None),
        Cursor::Text => PaintedCursor::IBeam.into(),
        Cursor::TypeVertical | Cursor::TypeAreaVertical | Cursor::TypeOnPathVertical => tool("cursor-type-vertical", CENTER, None),
        Cursor::TypeArea => PaintedCursor::type_on(false).into(),
        Cursor::TypeOnPath => PaintedCursor::type_on(true).into(),
        Cursor::Hand => PaintedCursor::Hand.into(),
        // The framework draws the hand closed while the primary button is down.
        Cursor::HandGrab => PaintedCursor::Hand.into(),
        Cursor::ZoomIn => PaintedCursor::zoom(false).into(),
        Cursor::ZoomOut => PaintedCursor::zoom(true).into(),
        Cursor::Eyedropper => tool("pipette", PIPETTE_TIP, None),
        Cursor::NotAllowed => tool("cursor-not-allowed", CENTER, None),
        // The window-wide wait pointer of a long operation, not a canvas tool's cursor.
        Cursor::Busy => system(CursorIcon::Progress),
        Cursor::AddStop => badged(CursorBadge::Add),
        Cursor::RemoveStop => badged(CursorBadge::Subtract),
        Cursor::Slice => marked(Crosshair, "slice"),
        Cursor::SliceSelect => marked(Arrow, "slice"),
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
        Cursor::PencilNew => marked(Crosshair, "cursor-mark-star"),
        Cursor::PencilClose | Cursor::PaintbrushClose => marked(Crosshair, "cursor-mark-ring"),
        Cursor::PencilStraight => marked(Crosshair, "cursor-mark-line-level"),
        Cursor::PencilContinue => marked(Crosshair, "cursor-mark-line-rising"),
        // Only the centre: the tool draws the tip's outline round it, at the zoom.
        Cursor::BlobBrush | Cursor::Eraser => PaintedCursor::circle(1.25).into(),
        Cursor::Knife => tool("dc-knife", BLADE_POINT, None),
        Cursor::LivePaintBucket => tool("paint-bucket", BUCKET_DROP, None),
        Cursor::LivePaintBucketFace => tool("dc-live-bucket", DIAMOND_DROP, None),
        Cursor::LivePaintBucketEdge => tool("paintbrush", BRISTLE_TIP, None),
        Cursor::LivePaintSelectFace => marked(Arrow, "cursor-mark-square"),
        Cursor::LivePaintSelectEdge => marked(Arrow, "cursor-mark-edge"),
        Cursor::LivePaintSelectOutside => marked(Arrow, "x"),
        Cursor::Lasso
        | Cursor::MagicWand
        | Cursor::Pencil
        | Cursor::Paintbrush
        | Cursor::Smooth
        | Cursor::PathEraser
        | Cursor::Join
        | Cursor::Shaper
        | Cursor::Measure
        | Cursor::ObjectsOnPath
        | Cursor::PrintTiling
        | Cursor::SymbolSprayer
        | Cursor::SymbolShifter
        | Cursor::SymbolScruncher
        | Cursor::SymbolSizer
        | Cursor::SymbolSpinner
        | Cursor::SymbolStainer
        | Cursor::SymbolScreener
        | Cursor::SymbolStyler
        | Cursor::Scissors
        | Cursor::ScissorsNotAllowed
        | Cursor::MeshAdd
        | Cursor::PuppetPin
        | Cursor::AnchorEraser
        | Cursor::ExtendPath
        | Cursor::MeasureInspect
        | Cursor::ParametricShape
        | Cursor::CornerTool
        | Cursor::SlideAnchor
        | Cursor::SharedEdge
        | Cursor::SmartPen => c.stand_in().map_or_else(|| PaintedCursor::Crosshair.into(), tool_cursor),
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

/// Every cursor with a look: its own, or the one it borrows.
#[cfg(test)]
const GLYPHS: [Cursor; 101] = [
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
];

#[cfg(test)]
mod tests;
