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

/// The display scales Windows offers up to 200%.
const DISPLAY_SCALES: [f32; 5] = [1.0, 1.25, 1.5, 1.75, 2.0];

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

/// The pixels of `image` with any alpha, as (x, y, rgba) from its hotspot.
fn drawn_pixels(image: &egui::CustomCursorImage) -> Vec<(isize, isize, [u8; 4])> {
    let w = usize::from(image.size[0]);
    let to = |n: usize| isize::try_from(n).unwrap_or(isize::MAX);
    let [hx, hy] = image.hotspot.map(|n| to(usize::from(n)));
    image.rgba.as_chunks::<4>().0.iter().enumerate().filter(|(_, px)| px[3] > 0).map(|(i, px)| (to(i % w) - hx, to(i / w) - hy, *px)).collect()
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
