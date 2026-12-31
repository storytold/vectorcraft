use super::*;

include!("../tests/support/cursors/tests.rs");

/// A click lands where the glyph points: in every painted tool cursor's image, the icon's own
/// mark color (not only its halo) covers the hotspot pixel or one next to it. The pointers left out have nothing to
/// point at there: the scissors where a click cuts nothing keep the place of the scissors that cut.
#[test]
fn every_tool_cursors_hotspot_is_on_its_glyph() {
    use craft::ui::primitives::{painted_image, register_app_icons};
    use craft::ui::runtime::env::Env;
    crate::icons::register();
    register_app_icons(&CURSOR_ICONS);
    let mut missed = Vec::new();
    crate::testing::ui_context()
        .run_ui(Default::default(), |ui| {
            let env = Env::of(ui);
            // The tool marks are black, with lighter tints of it over their white halo. The halo alone is not a part
            // of the glyph a click lands on.
            let near_ink = |px: &[u8]| px[3] == 255 && px[..3].iter().all(|value| *value <= 128);
            for &c in GLYPHS {
                let cb::Cursor::Painted(painted @ (PaintedCursor::Tool { .. } | PaintedCursor::Drawn { pointer: None, .. })) = tool_cursor(c) else {
                    continue;
                };
                if c == Cursor::ScissorsNotAllowed {
                    continue;
                }
                let Some(image) = painted_image(&env, &painted, 2.0) else {
                    missed.push(format!("{c:?}: no image"));
                    continue;
                };
                let ([w, h], [hx, hy]) = (image.size.map(usize::from), image.hotspot.map(usize::from));
                let on_glyph = (hy.saturating_sub(1)..=(hy + 1).min(h - 1))
                    .flat_map(|y| (hx.saturating_sub(1)..=(hx + 1).min(w - 1)).map(move |x| (y * w + x) * 4))
                    .any(|i| near_ink(&image.rgba[i..i + 4]));
                if !on_glyph {
                    missed.push(format!("{c:?}"));
                }
            }
        })
        .textures_delta
        .clear();
    assert!(missed.is_empty(), "hotspots off their glyphs: {missed:?}");
}

/// A flat brush tip in the app's look is one cursor image: the ellipse at the zoom and the center mark on the hotspot, both
/// black in a white halo. A tip too large for an image keeps the mark in the ring's frame.
#[test]
fn a_brush_tip_is_one_image_with_its_center_on_the_hotspot() {
    use craft::ui::canvas::{CanvasSpace, ToolContext};
    use craft::ui::primitives::painted_image;
    use craft::ui::runtime::cursor::BrushTipMarks;
    use craft::ui::runtime::env::Env;
    let zoom = 2.0;
    let view = cb::CanvasView::new(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0)), craft_geom::Point::ZERO, zoom);
    let cx = ToolContext::new(view.rect, Some(CanvasSpace::new(view, 1.0)));
    // 40 by 20 pt: its edges are 40 and 20 points from the center at 200%.
    let ring = TipRing { radius: 20.0, map: craft_geom::Affine::scale_non_uniform(1.0, 0.5) };
    let cb::Cursor::Painted(painted) = tip_cursor(Cursor::BlobBrush, ring, &cx, &view) else { panic!("a brush tip is painted") };
    let mut seen = None;
    app_context(1.0, false)
        .run_ui(Default::default(), |ui| {
            let env = Env::of(ui);
            seen = Some((painted_image(&env, &painted, 1.0), env.get::<BrushTipMarks>()));
        })
        .textures_delta
        .clear();
    let (image, marks) = seen.expect("the pass ran");
    let image = image.expect("the tip fits a cursor image");
    assert_eq!(marks, BrushTipMarks::WithRing);
    let hot = image.hotspot.map(usize::from);
    let pixel = |x: usize, y: usize| -> [u8; 4] {
        let at = (y * usize::from(image.size[0]) + x) * 4;
        image.rgba[at..at + 4].try_into().unwrap()
    };
    let black = |p: [u8; 4]| p[3] > 128 && p[..3].iter().all(|c| *c < 96);
    let white = |p: [u8; 4]| p[3] > 128 && p[..3].iter().all(|c| *c > 160);
    assert!(black(pixel(hot[0], hot[1])), "the center mark is on the hotspot: {:?}", pixel(hot[0], hot[1]));
    // Outward along each axis from beyond the center mark: nothing, then the ring's halo and its line near its edge.
    for (dx, dy, edge) in [(1, 0, 40), (0, 1, 20)] {
        let along = |d: usize| pixel(hot[0] + dx * d, hot[1] + dy * d);
        assert_eq!(along(edge / 2 + 2)[3], 0, "the tip is open between its center and its edge");
        let near = || (edge - 3..=edge + 2).map(along);
        assert!(near().any(black) && near().any(white), "the edge is {edge} points out: {:?}", near().collect::<Vec<_>>());
    }
}

/// The mark in a brush tip leaves the ring readable: a tip narrower than the center cross needs, on either axis, is its
/// ring alone, unless it is so long that the ring does not show where the pointer is. A stroke that would close its path
/// has the closing circle in place of the cross.
#[test]
fn a_brush_tips_mark_fits_the_tip() {
    use craft::ui::canvas::{CanvasSpace, ToolContext};
    let view = cb::CanvasView::new(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0)), Point::ZERO, 1.0);
    let cx = ToolContext::new(view.rect, Some(CanvasSpace::new(view, 1.0)));
    let marks = |c, radius, roundness| {
        let ring = TipRing { radius, map: craft_geom::Affine::rotate(0.5) * craft_geom::Affine::scale_non_uniform(1.0, roundness) };
        match tip_cursor(c, ring, &cx, &view) {
            cb::Cursor::Painted(PaintedCursor::Circle { centre, badge, .. } | PaintedCursor::Outline { centre, badge, .. }) => (centre, badge),
            other => panic!("a ring: {other:?}"),
        }
    };
    assert_eq!(marks(Cursor::Eraser, 20.0, 1.0), (true, None));
    assert_eq!(marks(Cursor::Eraser, 3.0, 1.0), (false, None), "a small tip");
    assert_eq!(marks(Cursor::Eraser, 20.0, 0.1), (false, None), "a flat tip");
    assert_eq!(marks(Cursor::Eraser, 500.0, 0.01), (true, None), "a long flat tip");
    assert_eq!(marks(Cursor::Crosshair, 3.0, 1.0), (true, None), "a tool that aims keeps its cross");
    assert!(takes_tip(Cursor::PaintbrushClose), "a closing stroke keeps its tip");
    assert_eq!(marks(Cursor::PaintbrushClose, 20.0, 1.0), (false, Some(CursorBadge::Close)));
}

/// With precise cursors every tool's tip goes round the plain crosshair: a tip smaller than the crosshair, a flat one and
/// that of a stroke that would close its path. A tip that is not finite leaves the crosshair.
#[test]
fn a_precise_brush_tip_is_the_crosshair_in_its_ring() {
    use craft::ui::canvas::{CanvasSpace, ToolContext};
    let view = cb::CanvasView::new(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0)), Point::ZERO, 1.0);
    let cx = ToolContext::new(view.rect, Some(CanvasSpace::new(view, 1.0).with_precise(true)));
    let cursor = |c, radius, roundness| tip_cursor(c, TipRing { radius, map: craft_geom::Affine::scale_non_uniform(1.0, roundness) }, &cx, &view);
    for (c, radius, roundness) in
        [(Cursor::BlobBrush, 3.0, 1.0), (Cursor::Eraser, 20.0, 0.1), (Cursor::Crosshair, 20.0, 1.0), (Cursor::PaintbrushClose, 20.0, 1.0)]
    {
        let shown = cursor(c, radius, roundness);
        let cb::Cursor::Painted(PaintedCursor::Ringed { pointer, rings, tone, .. }) = &shown else { panic!("{c:?}: {shown:?}") };
        assert_eq!((&**pointer, *tone), (&PaintedCursor::Crosshair, RingTone::BlackOnWhite), "{c:?}");
        assert_eq!(rings.iter().map(|ring| ring.dashed).collect::<Vec<_>>(), [false], "{c:?}: one solid ring");
    }
    assert_eq!(cursor(Cursor::Eraser, f64::NAN, 1.0), PaintedCursor::Crosshair.into(), "a tip that is not finite");
    // The Paintbrush over a path end it goes on from or joins has a glyph with no room for its tip, and the crosshair has.
    for c in [Cursor::PenContinue, Cursor::PenJoin] {
        assert_eq!((takes_tip(c), takes_tip(c.precise())), (false, true), "{c:?}");
    }
}

/// The width and height in pixels of what `image` draws.
fn drawn_size(image: &craft::ui::runtime::cursor::CursorBitmap) -> [u16; 2] {
    let whole = egui::CustomCursorImage { rgba: image.rgba.clone(), size: image.size, hotspot: image.hotspot };
    trimmed_image(&whole).map_or(whole.size, |cut| cut.size)
}

/// The arrows, a glyph of the framework, a glyph of the app and a glyph with a badge are smaller than the framework's
/// standard size at every display scale, and the crosshair is never larger than it.
#[test]
fn tool_cursors_are_smaller_than_the_standard_size_at_every_display_scale() {
    for scale in DISPLAY_SCALES {
        for c in [Cursor::Arrow, Cursor::ArrowHollow, Cursor::DirectAnchor, Cursor::Hand, Cursor::Pen, Cursor::PenAdd] {
            let (ours, standard) = (drawn_size(&app_image(c, scale, false)), drawn_size(&app_image(c, scale, true)));
            assert!(ours[0] < standard[0] && ours[1] < standard[1], "{c:?} at {scale}: {ours:?} beside {standard:?}");
        }
        let (ours, standard) = (drawn_size(&app_image(Cursor::Crosshair, scale, false)), drawn_size(&app_image(Cursor::Crosshair, scale, true)));
        assert!(ours[0] <= standard[0] && ours[1] <= standard[1], "the crosshair at {scale}: {ours:?} beside {standard:?}");
    }
}

/// The pointers that point with a tip at their lower left click there: a drawing whose tip points elsewhere needs
/// another hotspot.
#[test]
fn a_pointer_clicks_at_the_tip_of_its_drawing() {
    for c in [Cursor::Eyedropper, Cursor::Knife, Cursor::LivePaintBucketEdge] {
        for scale in DISPLAY_SCALES {
            let image = app_image(c, scale, false);
            let [width, hx, hy] = [image.size[0], image.hotspot[0], image.hotspot[1]].map(usize::from);
            let drawn = || image.rgba.as_chunks::<4>().0.iter().enumerate().filter(|(_, px)| px[3] > 0).map(|(i, _)| (i % width, i / width));
            let left = drawn().map(|(x, _)| x).min().expect("the pointer is drawn");
            let bottom = drawn().map(|(_, y)| y).max().expect("the pointer is drawn");
            // The white edge around the drawing reaches past its tip.
            let room = 3.0 * scale;
            assert!(
                hx.abs_diff(left) as f32 <= room && hy.abs_diff(bottom) as f32 <= room,
                "{c:?} at {scale}: the hotspot ({hx}, {hy}) is away from the lower left corner ({left}, {bottom}) of the drawing"
            );
        }
    }
}

/// The Live Paint buckets click at the bottom of the drop beside the bucket, which is the lowest ink in the right part
/// of the drawing.
#[test]
fn the_buckets_click_at_the_bottom_of_their_drop() {
    const PIXELS: f32 = 10.0;
    let side = (24.0 * PIXELS) as u32;
    for c in [Cursor::LivePaintBucket, Cursor::LivePaintBucketFace] {
        let cb::Cursor::Painted(PaintedCursor::Tool { icon, hotspot, .. }) = tool_cursor(c) else { panic!("{c:?} shows its tool's icon") };
        let name = icon.name();
        let (_, svg) = crate::icons::APP_ICONS.icons.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("{name} is an app icon"));
        let image = craft::ui::primitives::svg_tree::rasterise(svg, side, side).unwrap_or_else(|| panic!("{name} draws"));
        let inked = |x: u32, y: u32| image[(x as usize, y as usize)].a() > 128;
        let right_part = side * 3 / 5..side;
        let lowest = (0..side).rev().find(|&y| right_part.clone().any(|x| inked(x, y))).unwrap_or_else(|| panic!("{name} has a drop"));
        let row: Vec<u32> = right_part.filter(|&x| inked(x, lowest)).collect();
        let middle = (row[0] + row[row.len() - 1] + 1) as f32 / 2.0;
        let drop = Vec2::new(middle, lowest as f32 + 1.0) / PIXELS;
        assert!((hotspot - drop).length() < 0.5, "{name}: the hotspot {hotspot:?} is away from the bottom of the drop at {drop:?}");
    }
}

/// The pointer tells the tools apart (#1998): a brush, a selection tool, a tool that cuts, a tool that keeps the
/// crosshair to aim with and a symbolism tool each draw something other than the plain crosshair and than each other.
#[test]
fn tools_are_told_apart_by_their_pointer() {
    let [crosshair, tools @ ..] =
        drawn([Cursor::Crosshair, Cursor::Paintbrush, Cursor::Lasso, Cursor::Scissors, Cursor::Measure, Cursor::SymbolSprayer, Cursor::SymbolSizer]);
    for (i, tool) in tools.iter().enumerate() {
        assert!(tool.rgba != crosshair.rgba, "tool {i} is the plain crosshair");
        assert!(tools[..i].iter().all(|other| other.rgba != tool.rgba), "tool {i} looks like one before it");
    }
}

/// The icon a cursor uses must be in the sets the host registers: an unknown name draws nothing beside a crosshair and
/// only logs an error.
#[test]
fn every_cursor_icon_the_app_names_is_in_its_set() {
    crate::icons::register();
    craft::ui::primitives::register_app_icons(&CURSOR_ICONS);
    for &c in GLYPHS {
        let cb::Cursor::Painted(PaintedCursor::Tool { icon, .. } | PaintedCursor::PointerTool { icon, .. } | PaintedCursor::Drawn { icon, .. }) =
            tool_cursor(c)
        else {
            continue;
        };
        assert!(craft::ui::primitives::has_icon(&icon), "{c:?} names {}", icon.name());
    }
}

/// The Hand cursor is the app's open hand and the grabbing one its closed hand, with no button held.
#[test]
fn the_hands_are_the_apps_own_drawings() {
    use craft::ui::primitives::{painted_image, register_app_icons};
    use craft::ui::runtime::env::Env;
    let (open, closed) = (app_image(Cursor::Hand, 2.0, false), app_image(Cursor::HandGrab, 2.0, false));
    register_app_icons(&CURSOR_ICONS);
    app_context(2.0, false)
        .run_ui(Default::default(), |ui| {
            for (hand, icon) in [(&open, "cursor-hand"), (&closed, "cursor-hand-grab")] {
                let own = PaintedCursor::drawn(IconId::new(icon), DRAWN_BOX, PALM);
                let own = painted_image(&Env::of(ui), &own, 2.0).unwrap_or_else(|| panic!("{icon} has no image"));
                assert_eq!(hand.rgba, own.rgba, "the hand is {icon}");
            }
        })
        .textures_delta
        .clear();
}

/// The mark beside a tool's arrow is in one image with the arrow. A badge beside the system's own arrow is painted in the
/// window, a frame behind the arrow, so no tool uses one.
#[test]
fn no_tool_cursor_paints_a_badge_beside_the_systems_arrow() {
    let trails: Vec<_> = GLYPHS.iter().filter(|c| matches!(tool_cursor(**c), cb::Cursor::Painted(PaintedCursor::Badged { .. }))).collect();
    assert!(trails.is_empty(), "the badge trails the arrow: {trails:?}");
}

/// Every painted cursor's window image, at 100%, 150% and 200% display scale, is cut down to its
/// drawing: each edge of the image holds a drawn pixel or the hotspot, and every drawn pixel keeps
/// its place against the hotspot. The pen's image is about its drawing's size (29 by 29 pixels at
/// 100%), not the larger square the framework centers its hotspot in.
#[test]
fn window_cursor_images_are_cut_down_to_their_drawing() {
    use craft::ui::primitives::{painted_image, register_app_icons};
    use craft::ui::runtime::env::Env;
    crate::icons::register();
    register_app_icons(&CURSOR_ICONS);
    let mut sizes = Vec::new();
    crate::testing::ui_context()
        .run_ui(Default::default(), |ui| {
            let env = Env::of(ui);
            for &c in GLYPHS {
                let cb::Cursor::Painted(painted) = tool_cursor(c) else { continue };
                for scale in [1.0, 1.5, 2.0] {
                    let Some(bitmap) = painted_image(&env, &painted, scale) else { panic!("{c:?} has no image at {scale}") };
                    let image = egui::CustomCursorImage { rgba: bitmap.rgba.clone(), size: bitmap.size, hotspot: bitmap.hotspot };
                    let cut = trimmed_image(&image).unwrap_or_else(|| image.clone());
                    assert_eq!(drawn_pixels(&cut), drawn_pixels(&image), "{c:?} at {scale}: the drawing moves or loses pixels");
                    let [w, h] = cut.size.map(usize::from);
                    let [hx, hy] = cut.hotspot.map(usize::from);
                    let drawn = |x: usize, y: usize| cut.rgba[(y * w + x) * 4 + 3] > 0;
                    let column = |x: usize| x == hx || (0..h).any(|y| drawn(x, y));
                    let row = |y: usize| y == hy || (0..w).any(|x| drawn(x, y));
                    assert!(column(0) && column(w - 1) && row(0) && row(h - 1), "{c:?} at {scale}: {w}x{h} has an empty edge");
                    if c == Cursor::Pen {
                        sizes.push((scale, cut.size, image.size));
                    }
                }
            }
        })
        .textures_delta
        .clear();
    for (scale, [w, h], whole) in sizes {
        let most = (31.0 * scale) as u16;
        assert!(w <= most && h <= most, "the pen at {scale} is {w}x{h} (the whole image is {whole:?}), more than {most}");
    }
}

/// The app's hook hands the window the cut-down image in place of the framework's from the first
/// frame on, and the same pixel buffer frame after frame, so the window does not make its cursor
/// again every frame.
#[test]
fn the_window_takes_the_cut_down_cursor_image() {
    let ctx = egui::Context::default();
    trim_window_images(&ctx);
    let framework = padded_image();
    let mut seen = Vec::new();
    for _ in 0..3 {
        let mut output = ctx.run_ui(Default::default(), |ui| ui.ctx().set_cursor_image(Some(framework.clone())));
        output.textures_delta.clear();
        seen.push(output.platform_output.cursor_image.unwrap_or_else(|| panic!("the window gets an image")));
    }
    assert!(seen.iter().all(is_cut_down), "every frame's image holds the hotspot and the drawn pixel only: {seen:?}");
    assert!(seen.windows(2).all(|pair| std::sync::Arc::ptr_eq(&pair[0].rgba, &pair[1].rgba)), "the same image keeps its buffer");
}
