use super::*;

/// A click lands where the glyph points: in every painted tool cursor's image, the icon's own
/// mark color (not only its halo) covers the hotspot pixel or one next to it.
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
            // The tool marks are black; their white halo is not a part of the glyph a click lands on.
            let near_ink = |px: &[u8]| px[3] == 255 && px[..3].iter().all(|value| *value <= 8);
            for c in Cursor::ALL {
                let cb::Cursor::Painted(painted @ PaintedCursor::Tool { .. }) = tool_cursor(c) else { continue };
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

/// A context with the app's own root values for a display of `scale` device pixels per point; with `standard`, the same
/// ones at the framework's standard cursor size.
fn app_context(scale: f32, standard: bool) -> egui::Context {
    use craft::ui::runtime::cursor::ToolCursorSize;
    use craft::ui::runtime::frame::{FrameInput, set_input};
    let ctx = crate::testing::ui_context();
    let mut root = crate::app::root_env(&vectorcraft_engine::Prefs::default(), scale, None);
    if standard {
        root.values.set(ToolCursorSize::Standard);
    }
    set_input(&ctx, FrameInput::new(root));
    ctx
}

/// The window image of the painted tool cursor `c` in [`app_context`].
fn app_image(c: Cursor, scale: f32, standard: bool) -> craft::ui::runtime::cursor::CursorBitmap {
    use craft::ui::primitives::{painted_image, register_app_icons};
    use craft::ui::runtime::env::Env;
    crate::icons::register();
    register_app_icons(&CURSOR_ICONS);
    let mut image = None;
    app_context(scale, standard)
        .run_ui(Default::default(), |ui| {
            let cb::Cursor::Painted(painted) = tool_cursor(c) else { panic!("{c:?} is painted") };
            image = painted_image(&Env::of(ui), &painted, scale);
        })
        .textures_delta
        .clear();
    image.unwrap_or_else(|| panic!("{c:?} has no image at {scale}"))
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
    assert!(takes_tip(Cursor::PaintbrushClose, false), "a closing stroke keeps its tip");
    assert_eq!(marks(Cursor::PaintbrushClose, 20.0, 1.0), (false, Some(CursorBadge::Close)));
}

/// A selected anchor fills the square badge while the arrow body remains the hollow pointer.
#[test]
fn hovering_a_path_anchor_keeps_the_arrow_white_and_marks_its_selection() {
    let scale = 4.0;
    let body = |image: &craft::ui::runtime::cursor::CursorBitmap, dx: usize, dy: usize| -> [u8; 4] {
        let [hx, hy] = image.hotspot.map(usize::from);
        let at = ((hy + dy) * usize::from(image.size[0]) + hx + dx) * 4;
        image.rgba[at..at + 4].try_into().unwrap()
    };
    let hollow = app_image(Cursor::ArrowHollow, scale, true);
    let unselected = app_image(Cursor::DirectAnchor, scale, true);
    let selected = app_image(Cursor::DirectAnchorSelected, scale, true);
    let (arrow_x, arrow_y) = (12, 28);
    assert_eq!(body(&hollow, arrow_x, arrow_y), [255; 4]);
    assert_eq!(body(&unselected, arrow_x, arrow_y), body(&hollow, arrow_x, arrow_y));
    assert_eq!(body(&selected, arrow_x, arrow_y), body(&hollow, arrow_x, arrow_y));
    assert_ne!(unselected.rgba, selected.rgba, "the square still shows whether the anchor is selected");
}

/// The width and height in pixels of what `image` draws.
fn drawn_size(image: &craft::ui::runtime::cursor::CursorBitmap) -> [u16; 2] {
    let whole = egui::CustomCursorImage { rgba: image.rgba.clone(), size: image.size, hotspot: image.hotspot };
    trimmed_image(&whole).map_or(whole.size, |cut| cut.size)
}

/// The display scales Windows offers up to 200%.
const DISPLAY_SCALES: [f32; 5] = [1.0, 1.25, 1.5, 1.75, 2.0];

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

/// The crosshair has visible arms on both axes at every display scale, and each pixel is opaque or empty.
#[test]
fn the_crosshairs_lines_cover_whole_pixels_at_every_display_scale() {
    // An alpha within 2 of either end is rounding.
    let partly = |image: &craft::ui::runtime::cursor::CursorBitmap| image.rgba.as_chunks::<4>().0.iter().any(|px| (3..253).contains(&px[3]));
    for scale in DISPLAY_SCALES {
        let image = app_image(Cursor::Crosshair, scale, false);
        let [w, h] = image.size.map(usize::from);
        let [hx, hy] = image.hotspot.map(usize::from);
        let ink = |x: usize, y: usize| {
            let px = &image.rgba[(y * w + x) * 4..][..4];
            px[3] >= 253 && px[..3].iter().all(|value| *value <= 8)
        };
        assert!((0..hx).any(|x| ink(x, hy)) && (hx + 1..w).any(|x| ink(x, hy)), "{scale}: visible horizontal arms");
        assert!((0..hy).any(|y| ink(hx, y)) && (hy + 1..h).any(|y| ink(hx, y)), "{scale}: visible vertical arms");
        assert!(!partly(&image), "{scale}: a line covers part of a pixel");
    }
}

/// One tool switches between these looks as the pointer moves (the Curvature pen over an anchor, the
/// Selection arrow over a corner handle, the Hand while it pans, a tool that has nothing to act on, the
/// type tools). The app draws all of them at its own cursor size, so none comes from the desktop's
/// cursor theme at another size; only the window-wide wait pointer of a long operation does.
#[test]
fn a_tools_move_resize_grab_and_not_allowed_cursors_are_drawn_like_its_own() {
    use craft::ui::primitives::{painted_image, register_app_icons};
    use craft::ui::runtime::env::Env;
    crate::icons::register();
    register_app_icons(&CURSOR_ICONS);
    let pairs = [
        (Cursor::Curvature, Cursor::Move),
        (Cursor::Arrow, Cursor::ResizeNwSe),
        (Cursor::Arrow, Cursor::ResizeH),
        (Cursor::Hand, Cursor::HandGrab),
        (Cursor::Smooth, Cursor::NotAllowed),
        (Cursor::TypeArea, Cursor::Text),
        (Cursor::TypeArea, Cursor::TypeVertical),
    ];
    crate::testing::ui_context()
        .run_ui(Default::default(), |ui| {
            let env = Env::of(ui);
            for (own, other) in pairs {
                for c in [own, other] {
                    let cb::Cursor::Painted(painted) = tool_cursor(c) else { panic!("{c:?} beside {own:?} comes from the desktop's cursor theme") };
                    let (one, two) = (painted_image(&env, &painted, 1.0), painted_image(&env, &painted, 2.0));
                    let (Some(one), Some(two)) = (one, two) else { panic!("{c:?} has no image") };
                    assert!(two.size[0] > one.size[0] && two.size[1] > one.size[1], "{c:?} grows with the cursor scale");
                }
            }
        })
        .textures_delta
        .clear();
    assert!(matches!(tool_cursor(Cursor::Busy), cb::Cursor::System(_)), "the wait pointer stays the system's");
}

/// The Hand cursor is an open hand and the grabbing one a closed hand, with no button held.
#[test]
fn the_grabbing_hand_is_closed() {
    let (open, closed) = (app_image(Cursor::Hand, 2.0, false), app_image(Cursor::HandGrab, 2.0, false));
    assert_ne!(open.rgba, closed.rgba);
}

/// The Selection and Direct Selection arrows, the Hand, the drawing crosshair and a tool cursor draw in black and
/// white only, in the Modern and Classic color schemes and in light and dark interfaces: no pixel takes the accent or
/// another hue over the artwork.
#[test]
fn drawing_pointers_draw_in_black_and_white() {
    use craft::ui::primitives::{painted_image, register_app_icons};
    use craft::ui::runtime::env::Env;
    use craft::ui::runtime::frame::{FrameInput, set_input};
    crate::icons::register();
    register_app_icons(&CURSOR_ICONS);
    let pointers = [Cursor::Arrow, Cursor::ArrowHollow, Cursor::Hand, Cursor::Crosshair, Cursor::Pen];
    use crate::theme::{Brightness, Scheme};
    let looks = [(Scheme::Modern, Brightness::Dark), (Scheme::Classic, Brightness::MediumDark), (Scheme::Classic, Brightness::Light)];
    for (scheme, brightness) in looks {
        let ctx = crate::testing::ui_context();
        let prefs = vectorcraft_engine::Prefs { ui_color_scheme: scheme.id().into(), ui_brightness: brightness.id().into(), ..Default::default() };
        set_input(&ctx, FrameInput::new(crate::app::root_env(&prefs, 1.0, None)));
        ctx.run_ui(Default::default(), |ui| {
            let env = Env::of(ui);
            for c in pointers {
                let cb::Cursor::Painted(painted) = tool_cursor(c) else { panic!("{c:?} is painted") };
                let image = painted_image(&env, &painted, 2.0).unwrap_or_else(|| panic!("{c:?} has no image"));
                let tinted = image
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .find(|px| px[3] > 0 && px[..3].iter().max().zip(px[..3].iter().min()).is_some_and(|(hi, lo)| hi - lo > 8));
                assert!(tinted.is_none(), "{scheme:?} {brightness:?} {c:?}: a pixel takes a hue: {tinted:?}");
            }
        })
        .textures_delta
        .clear();
    }
}

/// The Type tool's I-beam, the Area Type pointer and the Type on a Path pointer draw a black stem on a white halo, with
/// no colored pixel, in dark, medium and light interfaces (#11315), and each beam has its baseline tick across the stem
/// below the pointer and none above it.
#[test]
fn text_pointers_draw_a_black_beam() {
    use crate::theme::{Brightness, Scheme};
    use craft::ui::primitives::{painted_image, register_app_icons};
    use craft::ui::runtime::env::Env;
    use craft::ui::runtime::frame::{FrameInput, set_input};
    crate::icons::register();
    register_app_icons(&CURSOR_ICONS);
    let dark = |px: [u8; 4]| px[3] > 200 && px[..3].iter().all(|value| *value < 30);
    let white = |px: &[u8; 4]| px[3] > 200 && px[..3].iter().all(|value| *value > 225);
    let looks = [(Scheme::Modern, Brightness::Dark), (Scheme::Classic, Brightness::MediumDark), (Scheme::Classic, Brightness::Light)];
    for (scheme, brightness) in looks {
        let ctx = crate::testing::ui_context();
        let prefs = vectorcraft_engine::Prefs { ui_color_scheme: scheme.id().into(), ui_brightness: brightness.id().into(), ..Default::default() };
        set_input(&ctx, FrameInput::new(crate::app::root_env(&prefs, 1.0, None)));
        ctx.run_ui(Default::default(), |ui| {
            let env = Env::of(ui);
            for c in [Cursor::Text, Cursor::TypeArea, Cursor::TypeOnPath] {
                let cb::Cursor::Painted(painted) = tool_cursor(c) else { panic!("{c:?} is painted") };
                let image = painted_image(&env, &painted, 2.0).unwrap_or_else(|| panic!("{c:?} has no image"));
                let pixels = image.rgba.as_chunks::<4>().0;
                let colored =
                    pixels.iter().find(|px| px[3] > 0 && px[..3].iter().max().zip(px[..3].iter().min()).is_some_and(|(hi, lo)| hi - lo > 8));
                assert!(colored.is_none(), "{scheme:?} {brightness:?} {c:?}: a colored pixel: {colored:?}");
                let [w, h] = image.size.map(i64::from);
                let [hx, hy] = image.hotspot.map(i64::from);
                // A pixel `dx`, `dy` from the hotspot; transparent outside the image.
                let pixel = |dx: i64, dy: i64| {
                    let (x, y) = (hx + dx, hy + dy);
                    let inside = (0..w).contains(&x) && (0..h).contains(&y);
                    let i = usize::try_from((y * w + x) * 4).ok().filter(|_| inside);
                    i.and_then(|i| image.rgba.get(i..i + 4)).map_or([0; 4], |px| [px[0], px[1], px[2], px[3]])
                };
                assert!(dark(pixel(0, 0)), "{scheme:?} {brightness:?} {c:?}: the stem is black: {:?}", pixel(0, 0));
                // Measure the connected black span through the stem, ignoring the disconnected surrounding dots.
                let span = |dy| {
                    let left = (0..=hx).take_while(|dx| dark(pixel(-*dx, dy))).count() as i64;
                    let right = (0..w - hx).take_while(|dx| dark(pixel(*dx, dy))).count() as i64;
                    (1 - left, right - 1)
                };
                let (left, right) = span(0);
                let stem_width = right - left + 1;
                let wider = |dy| {
                    let (l, r) = span(dy);
                    r - l + 1 > stem_width
                };
                let top = (0..=hy).take_while(|dy| dark(pixel(0, -*dy))).last().map_or(0, |dy| -dy);
                let bottom = (0..h - hy).take_while(|dy| dark(pixel(0, *dy))).last().unwrap_or(0);
                // Skip the wide end serifs, then compare the interior spans with the stem at the hotspot.
                let above: Vec<_> = (top..0).skip_while(|dy| wider(*dy)).collect();
                let halo_row = *above.first().expect("the beam has a stem above the hotspot") / 2;
                for side in [-1, 1] {
                    let edge = if side < 0 { left } else { right };
                    let halo = (1..=stem_width * 2).any(|d| white(&pixel(edge + side * d, halo_row)));
                    assert!(halo, "{scheme:?} {brightness:?} {c:?}: the stem has a white halo on side {side}");
                }
                assert!(
                    (1..=bottom).rev().skip_while(|dy| wider(*dy)).any(|dy| {
                        let (l, r) = span(dy);
                        l < left && r > right
                    }),
                    "{scheme:?} {brightness:?} {c:?}: the baseline tick is black across the stem"
                );
                assert!(!above.into_iter().any(wider), "{scheme:?} {brightness:?} {c:?}: no tick above the pointer");
            }
        })
        .textures_delta
        .clear();
    }
}

/// The images the window gets for `cursors`, at 100% display scale.
fn drawn<const N: usize>(cursors: [Cursor; N]) -> [craft::ui::runtime::cursor::CursorBitmap; N] {
    use craft::ui::primitives::{painted_image, register_app_icons};
    use craft::ui::runtime::env::Env;
    use craft::ui::runtime::frame::{FrameInput, set_input};
    crate::icons::register();
    register_app_icons(&CURSOR_ICONS);
    let ctx = crate::testing::ui_context();
    set_input(&ctx, FrameInput::new(crate::app::root_env(&vectorcraft_engine::Prefs::default(), 1.0, None)));
    let mut images = None;
    ctx.run_ui(Default::default(), |ui| {
        let env = Env::of(ui);
        images = Some(cursors.map(|c| {
            let cb::Cursor::Painted(painted) = tool_cursor(c) else { panic!("{c:?} is painted") };
            painted_image(&env, &painted, 1.0).unwrap_or_else(|| panic!("{c:?} has no image"))
        }));
    })
    .textures_delta
    .clear();
    images.unwrap_or_else(|| panic!("the pass ran"))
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

/// The line, arc, spiral and grid tools keep the plain crosshair where it is, in one image with their mark: every pixel
/// of the crosshair is the same at 100% and 200% display scale, its middle stays clear, and the mark is drawn below and
/// right of the arms, different for each tool.
#[test]
fn the_line_tools_add_their_mark_to_the_same_crosshair() {
    let window = |c: Cursor, scale: f32| {
        let b = app_image(c, scale, false);
        drawn_pixels(&egui::CustomCursorImage { rgba: b.rgba.clone(), size: b.size, hotspot: b.hotspot })
    };
    for scale in [1.0, 2.0] {
        let crosshair = window(Cursor::Crosshair, scale);
        let reach = crosshair.iter().map(|(x, y, _)| (*x).max(*y)).max().unwrap_or_default();
        let mut marks: Vec<Vec<(isize, isize, [u8; 4])>> = Vec::new();
        for c in [Cursor::LineSegment, Cursor::Arc, Cursor::ThreePointArc, Cursor::Spiral, Cursor::RectangularGrid, Cursor::PolarGrid] {
            let (mark, arms): (Vec<_>, Vec<_>) = window(c, scale).into_iter().partition(|pixel| !crosshair.contains(pixel));
            assert_eq!(arms, crosshair, "{c:?} at {scale}: the crosshair's own pixels");
            assert!(mark.iter().any(|(_, _, px)| px[3] >= 200 && px[..3].iter().all(|v| *v < 128)), "{c:?} at {scale}: the mark has ink");
            assert!(mark.iter().all(|(x, y, _)| *x > 0 && *y > 0), "{c:?} at {scale}: the mark is below and right of the middle");
            assert!(mark.iter().any(|(x, y, _)| *x > reach && *y > reach), "{c:?} at {scale}: the mark reaches past the arms");
            if matches!(c, Cursor::RectangularGrid | Cursor::PolarGrid) {
                // White between two dark pixels of one row: the grid's cells are not filled with ink.
                let dark = |(_, _, px): &(isize, isize, [u8; 4])| px[..3].iter().all(|v| *v < 128);
                let cell = mark.iter().any(|(x, y, px)| {
                    let row = || mark.iter().filter(|p| p.1 == *y && dark(p));
                    px.iter().all(|v| *v > 200) && row().any(|p| p.0 < *x) && row().any(|p| p.0 > *x)
                });
                assert!(cell, "{c:?} at {scale}: the grid's cells are white");
            }
            assert!(!marks.contains(&mark), "{c:?} at {scale} looks like one before it");
            marks.push(mark);
        }
    }
}

/// A tool that says what a press does keeps its own glyph and its point, and only the badge changes: the Pencil before a
/// new path, a closing release, a straight line and a continued path, and the Scissors where a click cuts nothing.
#[test]
fn a_tools_states_keep_its_point_and_change_its_badge() {
    for states in [
        &drawn([Cursor::Pencil, Cursor::PencilNew, Cursor::PencilClose, Cursor::PencilStraight, Cursor::PencilContinue])[..],
        &drawn([Cursor::Paintbrush, Cursor::PaintbrushClose])[..],
        &drawn([Cursor::Scissors, Cursor::ScissorsNotAllowed])[..],
    ] {
        let window = |b: &craft::ui::runtime::cursor::CursorBitmap| {
            drawn_pixels(&egui::CustomCursorImage { rgba: b.rgba.clone(), size: b.size, hotspot: b.hotspot })
        };
        let plain = window(&states[0]);
        let near = |pixels: &[(isize, isize, [u8; 4])]| pixels.iter().filter(|(x, y, _)| x.abs() <= 4 && y.abs() <= 4).copied().collect::<Vec<_>>();
        assert!(!near(&plain).is_empty(), "the glyph has a point on the pointer");
        for (i, state) in states.iter().enumerate().skip(1) {
            let state = window(state);
            assert_eq!(near(&state), near(&plain), "state {i} draws the same point");
            assert!(state != plain, "state {i} has its badge");
        }
    }
}

/// The icon a cursor uses must be in the sets the host registers: an unknown name draws nothing beside a crosshair and
/// only logs an error.
#[test]
fn every_cursor_icon_the_app_names_is_in_its_set() {
    crate::icons::register();
    craft::ui::primitives::register_app_icons(&CURSOR_ICONS);
    for c in Cursor::ALL {
        let cb::Cursor::Painted(PaintedCursor::Tool { icon, .. } | PaintedCursor::PointerTool { icon, .. }) = tool_cursor(c) else { continue };
        assert!(craft::ui::primitives::has_icon(&icon), "{c:?} names {}", icon.name());
    }
}

/// Painted cursors use the SVG's alpha as ink. Drawing the vent in white makes it solid ink.
#[test]
fn the_painted_pen_nibs_keep_their_breather_holes() {
    use craft::ui::primitives::register_app_icons;
    use craft::ui::runtime::env::Env;

    register_app_icons(&crate::icons::APP_ICONS);
    register_app_icons(&CURSOR_ICONS);
    // The app's own compact size draws the icon at five sixths of the standard size.
    for (standard, share) in [(false, 5.0 / 6.0), (true, 1.0)] {
        app_context(4.0, standard).run_ui(Default::default(), |ui| pen_vents(&Env::of(ui), share)).textures_delta.clear();
    }
}

/// The checks of [`the_painted_pen_nibs_keep_their_breather_holes`] in `env`, whose cursors draw the icon's 24-unit box
/// at `share` points per unit.
fn pen_vents(env: &craft::ui::runtime::env::Env, share: f32) {
    use craft::ui::primitives::painted_image;
    // The tool marks are black.
    let is_ink = |px: &[u8]| px[3] >= 240 && px[..3].iter().all(|value| *value <= 8);
    let scale = 4.0;
    let from_art_units = scale * share;
    for c in [Cursor::Pen, Cursor::PenConvert, Cursor::PenJoin, Cursor::Curvature, Cursor::SmartPen] {
        let cb::Cursor::Painted(painted @ PaintedCursor::Tool { hotspot, .. }) = tool_cursor(c) else {
            panic!("{c:?} must have painted tool art");
        };
        let image = painted_image(env, &painted, scale).expect("the cursor fits in its bitmap");
        let [hx, hy] = image.hotspot.map(f32::from);
        let pixel = |x: f32, y: f32| {
            let x = (hx + (x - hotspot.x) * from_art_units).round() as usize;
            let y = (hy + (y - hotspot.y) * from_art_units).round() as usize;
            let i = (y * usize::from(image.size[0]) + x) * 4;
            &image.rgba[i..i + 4]
        };
        assert!(is_ink(pixel(9.5, 13.2)), "{c:?} at {share}: the nib body is ink");
        assert!(!is_ink(pixel(6.62, 12.86)), "{c:?} at {share}: the vent must break up the ink");
    }
}

/// The Width tool's three cursors map to their dedicated arrow-plus-mark SVGs (`cursor-width`,
/// `cursor-width-add`, `cursor-width-point`), share the same wave-and-handle base, and render
/// distinct images with the plus on `WidthAdd` and the filled diamond on `WidthPoint`.
#[test]
fn width_cursors_map_to_their_marks_and_draw_distinct_badges() {
    use craft::ui::primitives::register_app_icons;
    use craft::ui::runtime::env::Env;

    register_app_icons(&crate::icons::APP_ICONS);
    register_app_icons(&CURSOR_ICONS);
    // At the app's own compact size, five sixths of the standard one, and at the standard size, where the icon's box is a
    // whole token beside the arrow.
    for (standard, share) in [(false, 5.0 / 6.0), (true, 1.0)] {
        app_context(4.0, standard).run_ui(Default::default(), |ui| width_marks(&Env::of(ui), share)).textures_delta.clear();
    }
}

/// The checks of [`width_cursors_map_to_their_marks_and_draw_distinct_badges`] in `env`, whose cursors draw at `share`
/// of the standard size.
fn width_marks(env: &craft::ui::runtime::env::Env, share: f32) {
    use craft::ui::primitives::painted_image;
    let scale = 4.0;
    let pixels_per_point = scale * share;
    let side = env.tokens.size.icon.md;
    // Monochrome arrow pointer-tool icons paint foreground ink in white over a black halo.
    let is_ink = |px: &[u8]| px[3] >= 240 && px[..3].iter().all(|&v| v >= 240);
    let mut images = Vec::new();
    for (c, expected_icon) in [(Cursor::Width, "cursor-width"), (Cursor::WidthAdd, "cursor-width-add"), (Cursor::WidthPoint, "cursor-width-point")] {
        let cursor = tool_cursor(c);
        let cb::Cursor::Painted(painted @ PaintedCursor::PointerTool { pointer: PointerGlyph::Arrow, icon, .. }) = &cursor else {
            panic!("{c:?} must map to an Arrow PointerTool cursor");
        };
        assert_eq!(icon.name(), expected_icon, "{c:?} must use {expected_icon}");
        let image = painted_image(env, painted, scale).unwrap_or_else(|| panic!("{c:?} has no image"));
        images.push((c, image));
    }
    assert_ne!(images[0].1.rgba, images[1].1.rgba, "Width and WidthAdd images must differ");
    assert_ne!(images[0].1.rgba, images[2].1.rgba, "Width and WidthPoint images must differ");
    assert_ne!(images[1].1.rgba, images[2].1.rgba, "WidthAdd and WidthPoint images must differ");

    let ink_at = |image: &craft::ui::runtime::cursor::CursorBitmap, ix: f32, iy: f32| {
        let [hx, hy] = image.hotspot.map(f32::from);
        let x = (hx + (10.0 + ix / 24.0 * side) * pixels_per_point).round() as usize;
        let y = (hy + (12.0 + iy / 24.0 * side) * pixels_per_point).round() as usize;
        let i = (y * usize::from(image.size[0]) + x) * 4;
        is_ink(&image.rgba[i..i + 4])
    };
    for (c, image) in &images {
        assert!(ink_at(image, 8.76, 4.4), "{c:?} at {share}: shared top handle dot must be ink");
        assert_eq!(ink_at(image, 18.75, 17.5), *c == Cursor::WidthAdd, "{c:?} at {share}: plus center ink mismatch");
        assert_eq!(ink_at(image, 8.0, 11.29), *c == Cursor::WidthPoint, "{c:?} at {share}: diamond shoulder ink mismatch");
    }
}

/// The pixels of `image` with any alpha, as (x, y, rgba) from its hotspot.
fn drawn_pixels(image: &egui::CustomCursorImage) -> Vec<(isize, isize, [u8; 4])> {
    let w = usize::from(image.size[0]);
    let to = |n: usize| isize::try_from(n).unwrap_or(isize::MAX);
    let [hx, hy] = image.hotspot.map(|n| to(usize::from(n)));
    image.rgba.as_chunks::<4>().0.iter().enumerate().filter(|(_, px)| px[3] > 0).map(|(i, px)| (to(i % w) - hx, to(i / w) - hy, *px)).collect()
}

/// Every painted cursor's window image, at 100%, 150% and 200% display scale, is cut down to its
/// drawing: each edge of the image holds a drawn pixel or the hotspot, and every drawn pixel keeps
/// its place against the hotspot. The pen's image is about its drawing's size (24 by 23 pixels at
/// 100%), not the 49 by 49 square the framework centers its hotspot in.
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
            for c in Cursor::ALL {
                let cb::Cursor::Painted(painted) = tool_cursor(c) else { continue };
                if matches!(painted, PaintedCursor::Badged { .. }) {
                    continue;
                }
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
        let most = (26.0 * scale) as u16;
        assert!(w <= most && h <= most, "the pen at {scale} is {w}x{h} (the whole image is {whole:?}), more than {most}");
    }
}

/// A 5 by 5 window cursor image, as the framework hands it over: the hotspot on the center pixel
/// and one drawn pixel right of and below it.
fn padded_image() -> egui::CustomCursorImage {
    let mut rgba = vec![0_u8; 5 * 5 * 4];
    rgba[(3 * 5 + 3) * 4..(3 * 5 + 4) * 4].copy_from_slice(&[0, 0, 0, 255]);
    egui::CustomCursorImage { rgba: rgba.into(), size: [5, 5], hotspot: [2, 2] }
}

/// Whether `image` is [`padded_image`] cut down to its hotspot and its drawn pixel.
fn is_cut_down(image: &egui::CustomCursorImage) -> bool {
    (image.size, image.hotspot) == ([2, 2], [0, 0]) && image.rgba[12..] == [0, 0, 0, 255] && image.rgba[..12].iter().all(|v| *v == 0)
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

/// Hands the window [`padded_image`] at the end of each pass, after the framework's cursor service.
struct HandsAnImage;

impl egui::Plugin for HandsAnImage {
    fn debug_name(&self) -> &'static str {
        "HandsAnImage"
    }

    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        ui.ctx().set_cursor_image(Some(padded_image()));
    }
}

/// The app's first frame on its window hands the window the cut-down image.
#[test]
fn the_app_trims_its_windows_cursor_images() {
    let mut app = crate::testing::windowed(crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    let ctx = app.ui_ctx.clone().unwrap_or_else(|| panic!("the app has a window"));
    ctx.add_plugin(HandsAnImage);
    let output = crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
    let image = output.platform_output.cursor_image.unwrap_or_else(|| panic!("the window gets an image"));
    assert!(is_cut_down(&image), "the window's cursor image is cut down: {image:?}");
}

/// A map row's id must name a variation the enum has, or a stale or mistyped row silently wins
/// nothing.
#[test]
fn every_map_id_names_a_variation() {
    let ids: Vec<String> = Cursor::all_variations().iter().map(|c| c.design_id()).collect();
    for (id, _) in map::entries() {
        assert!(ids.iter().any(|known| known == id), "map.toml names {id}, which no Cursor variation has");
    }
}

/// A cursor the map draws wears the map's art — the row wins over every look the code would
/// have picked for it.
#[test]
fn the_map_row_wins_over_the_codes_look() {
    let variations = Cursor::all_variations();
    for (id, art) in map::entries() {
        let Some(c) = variations.iter().find(|c| c.design_id() == *id) else { continue };
        match (*art, tool_cursor(*c)) {
            (map::Art::Tool { icon, hotspot, badge }, cb::Cursor::Painted(PaintedCursor::Tool { icon: i, hotspot: h, badge: b, .. })) => {
                assert!((i.name(), h, b) == (icon, hotspot, badge), "{id}")
            }
            (map::Art::Pointer { pointer, icon, badge }, cb::Cursor::Painted(PaintedCursor::PointerTool { pointer: p, icon: i, badge: b, .. })) => {
                assert!((pointer, i.name(), b) == (p, icon, badge), "{id}")
            }
            (map::Art::Badged { badge }, cb::Cursor::Painted(PaintedCursor::Badged { badge: b, .. })) => {
                assert!(badge == b, "{id}")
            }
            _ => panic!("{id}: the map row did not reach tool_cursor"),
        }
    }
}

/// `ui.cursors.export`'s sheet names every variation and gives it an icon box — the two things
/// `xtask cursors-import` needs to find art for a cursor — and its manifest describes each frame.
#[test]
fn the_exported_sheet_carries_every_variation() {
    let ctx = egui::Context::default();
    let mut files: std::collections::BTreeMap<String, Vec<u8>> = std::collections::BTreeMap::new();
    let mut write = |path: &str, bytes: &[u8]| -> Result<(), String> {
        files.insert(path.to_string(), bytes.to_vec());
        Ok(())
    };
    export::export(&ctx, "out", &mut write).unwrap_or_else(|e| panic!("export: {e}"));
    let sheet = String::from_utf8(files.remove("out/sheet.svg").unwrap_or_else(|| panic!("no sheet.svg")))
        .unwrap_or_else(|_| panic!("sheet.svg is not utf-8"));
    let manifest = String::from_utf8(files.remove("out/manifest.toml").unwrap_or_else(|| panic!("no manifest.toml")))
        .unwrap_or_else(|_| panic!("manifest.toml is not utf-8"));
    let variations = Cursor::all_variations();
    for c in &variations {
        let id = c.design_id();
        assert!(sheet.contains(&format!("id=\"{id}\"")), "sheet.svg has no frame for {id}");
        assert!(manifest.contains(&format!("id = \"{id}\"")), "manifest.toml has no entry for {id}");
    }
    assert_eq!(sheet.matches("data-icon").count(), variations.len(), "every frame needs one data-icon box");
    assert!(!sheet.contains("data-icon ") && !sheet.contains("data-icon>"), "data-icon needs a value (SVG is XML)");
}

/// The frame slice for `id` in the exported sheet.
fn frame<'a>(sheet: &'a str, id: &str) -> &'a str {
    let start = sheet.find(&format!("<g id=\"{id}\"")).unwrap_or_else(|| panic!("no frame {id}"));
    let rest = &sheet[start + 1..];
    let end = rest.find("<g id=\"").map(|i| start + 1 + i).unwrap_or(sheet.len());
    &sheet[start..end]
}

/// The children of a frame's `<g data-icon>` box, trimmed.
fn icon_box(frame: &str) -> &str {
    let start = frame.find("<g data-icon").unwrap_or_else(|| panic!("no data-icon box"));
    let open_end = frame[start..].find('>').map(|i| start + i + 1).unwrap_or(frame.len());
    let close = frame[open_end..].find("</g>").map(|i| open_end + i).unwrap_or(open_end);
    frame[open_end..close].trim()
}

/// Only art drawn inside the icon box is imported. Frames the app already draws as icons carry
/// their editable art there; painted and OS-drawn frames show a reference or label outside an
/// empty box, so saving an unedited sheet cannot turn them into static icons.
#[test]
fn only_editable_icon_art_is_inside_the_icon_box() {
    let ctx = egui::Context::default();
    let mut files: std::collections::BTreeMap<String, Vec<u8>> = std::collections::BTreeMap::new();
    let mut write = |path: &str, bytes: &[u8]| -> Result<(), String> {
        files.insert(path.to_string(), bytes.to_vec());
        Ok(())
    };
    export::export(&ctx, "out", &mut write).unwrap_or_else(|e| panic!("export: {e}"));
    let sheet = String::from_utf8(files.remove("out/sheet.svg").unwrap_or_default()).unwrap_or_default();
    let inline = frame(&sheet, "Move");
    assert!(icon_box(inline).contains("<path"), "an app cursor icon is editable in its box: {}", icon_box(inline));
    let painted = frame(&sheet, "Hand");
    assert!(icon_box(painted).is_empty(), "painted art stays out of the box: {}", icon_box(painted));
    assert!(painted.contains("data-role=\"ref\""), "painted frame shows its reference art: {painted}");
    let system = frame(&sheet, "Busy");
    assert!(icon_box(system).is_empty(), "system art stays out of the box: {}", icon_box(system));
    assert!(system.contains("OS:"), "system frame names its OS cursor: {system}");
}

/// `Cursor::ALL` drives the design sheet: the manifest and the array must list the same
/// variations, or a new cursor silently goes missing from the sheet.
#[test]
fn all_variations_matches_the_manifest() {
    let manifest = include_str!("../../../tools/src/cursors.toml");
    let manifest_ids: std::collections::BTreeSet<String> = manifest
        .lines()
        .filter_map(|line| line.trim().strip_prefix("id = \""))
        .filter_map(|rest| rest.strip_suffix('"'))
        .map(str::to_string)
        .collect();
    let all: std::collections::BTreeSet<String> =
        Cursor::ALL.iter().map(|c| format!("{c:?}").chars().take_while(|ch| ch.is_ascii_alphanumeric()).collect()).collect();
    assert_eq!(all.len(), Cursor::ALL.len(), "Cursor::ALL lists a variation twice");
    assert_eq!(all, manifest_ids);
}
