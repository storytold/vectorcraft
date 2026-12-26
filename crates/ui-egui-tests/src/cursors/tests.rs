use super::*;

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
