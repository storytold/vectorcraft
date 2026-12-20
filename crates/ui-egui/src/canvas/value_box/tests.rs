use super::*;
use craft::platform::clipboard::{ClipboardBackend, ClipboardError, ClipboardImage, Flavor, TEXT};
use craft_geom::Point;
use egui::{Modifiers, PointerButton, pos2, vec2};
use serde_json::json;
use vectorcraft_doc::Unit;
use vectorcraft_engine::Session;

const SIZE: Vec2 = Vec2::new(90.0, 22.0);
const GAP: f32 = 6.0;

fn canvas() -> Rect {
    Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))
}

/// Inside a circle with room the box is on the upper side of the line, whichever way the line runs, and within the
/// circle; in a circle too small for it, it is beside the second point. It covers neither point.
#[test]
fn the_box_sits_in_the_circle_by_the_line_when_there_is_room() {
    let c = pos2(400.0, 300.0);
    for degrees in [0.0f32, 60.0, 90.0, 150.0, 240.0] {
        let v = Vec2::angled(degrees.to_radians());
        for (radius, fits) in [(150.0, true), (20.0, false)] {
            let (from, to) = (c - v * radius, c + v * radius);
            let r = place(SIZE, from, to, Some((c, radius)), canvas(), GAP);
            let corners = [r.left_top(), r.right_top(), r.left_bottom(), r.right_bottom()];
            assert_eq!(corners.iter().all(|p| p.distance(c) <= radius), fits, "{degrees} {radius}: {r:?}");
            assert!(!r.contains(from) && !r.contains(to) && canvas().contains_rect(r), "{degrees} {radius}: {r:?}");
            if fits {
                // The corners' signed distances from the line: all on one side when the least and the greatest are.
                let line = corners.map(|p| v.x * (p.y - c.y) - v.y * (p.x - c.x));
                let (least, greatest) = line.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), d| (lo.min(*d), hi.max(*d)));
                assert!(least > 0.0 || greatest < 0.0, "{degrees}: off the line {line:?}");
                assert!(r.center().y <= c.y + 0.01, "{degrees}: above the line");
            }
        }
    }
}

/// Near a corner of the canvas, and between two points close together, the box stays on the canvas and off both points.
#[test]
fn the_box_stays_on_the_canvas_and_off_the_points() {
    let all = canvas();
    for to in [all.left_top(), all.right_top(), all.left_bottom(), all.right_bottom(), all.center()] {
        let to = all.shrink(3.0).clamp(to);
        for from in [to + vec2(20.0, 20.0), to - vec2(20.0, 20.0), to + vec2(20.0, -20.0)] {
            let r = place(SIZE, from, to, None, all, GAP);
            assert!(all.contains_rect(r) && !r.contains(from) && !r.contains(to), "{from:?} {to:?}: {r:?}");
        }
    }
}

/// With a decimal comma the comma is the box's decimal point and the point its grouping mark, both ways.
#[test]
fn a_decimal_comma_changes_places_with_the_point() {
    assert_eq!(swap_marks("12,5 mm", ','), "12.5 mm");
    assert_eq!(swap_marks("1.000", ','), "1,000");
    assert_eq!(swap_marks("12.5", '.'), "12.5");
}

/// One frame of the whole app with `events`.
fn step(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<Event>) -> egui::FullOutput {
    crate::testing::app_frame(
        app,
        ctx,
        egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0))), events, ..Default::default() },
    )
}

fn key(key: Key, text: &str) -> Vec<Event> {
    let press = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
    let mut events = vec![press(true)];
    if !text.is_empty() {
        events.push(Event::Text(text.into()));
    }
    events.push(press(false));
    events
}

/// The Circle tool in the whole app before the first point.
fn circle_tool() -> (VectorcraftApp, egui::Context) {
    circle_tool_with(Default::default())
}

/// [`circle_tool`] with `services`.
fn circle_tool_with(services: crate::Services) -> (VectorcraftApp, egui::Context) {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.smart_guides = false;
    app.ui.view.snap_to_point = false;
    app.select_tool("circle");
    let ctx = crate::testing::window_context();
    for _ in 0..3 {
        step(&mut app, &ctx, vec![]);
    }
    (app, ctx)
}

/// The Circle tool in the whole app with its first point at (100, 100) and the pointer 40 pt to its right.
fn first_point() -> (VectorcraftApp, egui::Context) {
    let (mut app, ctx) = circle_tool();
    place_first_point(&mut app, &ctx);
    (app, ctx)
}

/// Clicks the Circle tool's first point at (100, 100) and moves the pointer 40 pt to its right.
fn place_first_point(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let view = app.canvas_view().unwrap();
    let at = view.to_screen(Point::new(100.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    step(app, ctx, vec![Event::PointerMoved(at)]);
    step(app, ctx, vec![button(true)]);
    step(app, ctx, vec![button(false)]);
    step(app, ctx, vec![Event::PointerMoved(view.to_screen(Point::new(140.0, 100.0)))]);
}

fn shown(app: &mut VectorcraftApp) -> Option<Vec<ValueCell>> {
    let view = app.view_info();
    cells(&app.session.overlays(view)).map(<[ValueCell]>::to_vec)
}

fn circle(app: &VectorcraftApp) -> Option<craft_geom::Rect> {
    let st = app.session.active().unwrap();
    let id = st.selection.objects.first()?;
    st.doc.node(*id)?.geometric_bounds()
}

/// After the first click, digits and a unit typed with no other click size the circle toward the pointer, and Enter
/// draws it. The letters of the unit choose no tool.
#[test]
fn a_size_typed_after_the_first_point_draws_that_circle() {
    let (mut app, ctx) = first_point();
    for (k, text) in [(Key::Num3, "3"), (Key::Num0, "0"), (Key::M, "m"), (Key::M, "m")] {
        step(&mut app, &ctx, key(k, text));
    }
    assert_eq!(app.session.tool_id(), "circle");
    assert_eq!(shown(&mut app).unwrap()[0].text, "30mm");
    step(&mut app, &ctx, key(Key::Enter, ""));
    let d = Unit::Millimeters.to_pt(30.0);
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - d).abs() < 1e-6 && (r.x0 - 100.0).abs() < 1e-6 && (r.center().y - 100.0).abs() < 1e-6, "{r:?}");
    assert!(shown(&mut app).is_none());
}

/// Keys of one frame keep their order: Backspace takes off the character before it, Tab goes to the angle after the
/// size, and what follows types the angle. The box still shows after Escape empties it, until the next one.
#[test]
fn the_keys_of_one_frame_reach_the_box_in_order() {
    let (mut app, ctx) = first_point();
    let events = [key(Key::Num5, "5"), key(Key::Backspace, ""), key(Key::Num7, "7"), key(Key::Tab, ""), key(Key::Num9, "9"), key(Key::Num0, "0")];
    step(&mut app, &ctx, events.concat());
    step(&mut app, &ctx, vec![]);
    let cells = shown(&mut app).unwrap();
    assert_eq!(cells.iter().map(|c| (c.text.as_str(), c.typed, c.active)).collect::<Vec<_>>(), [("7", true, false), ("90", true, true)]);
    step(&mut app, &ctx, key(Key::Escape, ""));
    assert!(shown(&mut app).unwrap().iter().all(|c| !c.typed), "the first Escape empties the box");
    step(&mut app, &ctx, key(Key::Escape, ""));
    assert!(shown(&mut app).is_none() && circle(&app).is_none(), "the second drops the first point");
    // What follows an Escape or an Enter that leaves the box open is typed in it.
    for stays in [Key::Escape, Key::Enter] {
        let (mut app, ctx) = first_point();
        step(&mut app, &ctx, [key(Key::Num5, "5"), key(Key::Plus, "+"), key(stays, ""), key(Key::Num8, "8")].concat());
        let text = if stays == Key::Escape { "8" } else { "5+8" };
        assert_eq!(shown(&mut app).unwrap()[0].text, text, "{stays:?}");
    }
}

/// A press and release delivered before the frame's Enter leave no barriers blocking the text after them.
#[test]
fn text_after_enter_and_a_click_in_one_frame_reaches_the_box() {
    let (mut app, ctx) = first_point();
    step(&mut app, &ctx, vec![Event::Text("5+".into())]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "5+");
    let at = app.canvas_view().unwrap().to_screen(Point::new(140.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    step(
        &mut app,
        &ctx,
        vec![
            Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE },
            button(true),
            button(false),
            Event::Text("8".into()),
        ],
    );
    for _ in 0..3 {
        step(&mut app, &ctx, vec![]);
    }
    assert_eq!(shown(&mut app).unwrap()[0].text, "5+8");
    assert!(circle(&app).is_none());
}

/// Text after the first press in the same frame reaches the new box once; text before the press stays out.
#[test]
fn text_in_the_frame_of_the_first_point_reaches_the_box() {
    let (mut app, ctx) = circle_tool();
    let view = app.canvas_view().unwrap();
    let at = view.to_screen(Point::new(100.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    step(&mut app, &ctx, vec![Event::PointerMoved(at)]);
    step(&mut app, &ctx, vec![Event::Text("8".into())]);
    assert!(shown(&mut app).is_none());
    step(&mut app, &ctx, vec![Event::Text("9".into()), button(true), button(false), Event::Text("30".into())]);
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "30");
    step(&mut app, &ctx, key(Key::Enter, ""));
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - 30.0).abs() < 1e-6, "{r:?}");
    assert!(shown(&mut app).is_none());
}

/// Text after the first click reaches the new box before Enter from the same frame draws the circle.
#[test]
fn enter_in_the_frame_of_the_first_point_follows_its_text() {
    let (mut app, ctx) = circle_tool();
    let at = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    step(&mut app, &ctx, vec![Event::PointerMoved(at)]);
    step(
        &mut app,
        &ctx,
        vec![
            button(true),
            button(false),
            Event::Text("30".into()),
            Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE },
        ],
    );
    for _ in 0..3 {
        step(&mut app, &ctx, vec![]);
    }
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - 30.0).abs() < 1e-6, "{r:?}");
    assert!(shown(&mut app).is_none());
}

/// Text after the second click in the same frame does not change the circle the click draws from the typed size.
#[test]
fn text_after_the_second_click_does_not_change_the_circle() {
    let (mut app, ctx) = first_point();
    step(&mut app, &ctx, vec![Event::Text("30".into())]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "30");
    let at = app.canvas_view().unwrap().to_screen(Point::new(140.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    step(&mut app, &ctx, vec![button(true), button(false), Event::Text("5".into())]);
    step(&mut app, &ctx, vec![]);
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - 30.0).abs() < 1e-6, "{r:?}");
    assert!(shown(&mut app).is_none());
}

/// A key the box does not take keeps its meaning: Space types nothing in it, and a shifted digit's symbol types no
/// digit.
#[test]
fn other_keys_stay_out_of_the_box() {
    let (mut app, ctx) = first_point();
    step(&mut app, &ctx, key(Key::Space, " "));
    let hash = |pressed| Event::Key { key: Key::Num3, physical_key: None, pressed, repeat: false, modifiers: Modifiers::SHIFT };
    step(&mut app, &ctx, vec![hash(true), Event::Text("#".into()), hash(false)]);
    step(&mut app, &ctx, key(Key::V, "v"));
    assert!(shown(&mut app).unwrap().iter().all(|c| !c.typed));
    assert_eq!(app.session.tool_id(), "circle");
}

/// A system clipboard holding the text of another app's copy, none when it is empty.
struct Board(String);

impl ClipboardBackend for Board {
    fn write(&mut self, flavors: &[Flavor]) -> Result<usize, ClipboardError> {
        Ok(flavors.len())
    }

    fn read(&mut self, mimes: &[&str], _: u64) -> Result<Option<Flavor>, ClipboardError> {
        Ok((mimes.contains(&TEXT) && !self.0.is_empty()).then(|| Flavor::text(self.0.as_str())))
    }

    fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        Ok(None)
    }

    fn read_files(&mut self, _: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        Ok(None)
    }

    fn has(&mut self, mimes: &[&str]) -> bool {
        mimes.contains(&TEXT) && !self.0.is_empty()
    }

    fn readable_any_time(&self) -> bool {
        true
    }
}

/// The Circle tool before its first point in a document with one rectangle, a copy of it on the app's clipboard and
/// `text` on the system clipboard.
fn with_clipboard(text: &str) -> (VectorcraftApp, egui::Context) {
    let services = crate::Services { clipboard: Some(Box::new(Board(text.to_owned()))), ..Default::default() };
    let (mut app, ctx) = circle_tool_with(services);
    let id = app.session.execute("shape.rectangle", &json!({"x": 250, "y": 200, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    app.session.execute("edit.copy", &json!({})).unwrap();
    app.session.execute("select.set", &json!({"ids": []})).unwrap();
    step(&mut app, &ctx, vec![]);
    (app, ctx)
}

fn objects(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().doc.layers[0].children().unwrap().iter().filter(|c| !c.is_ruler_guide()).count()
}

fn chord(key: Key) -> Vec<Event> {
    let press = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::COMMAND };
    vec![press(true), press(false)]
}

/// Paste with the box open types the first line of the clipboard's text in the active value, leaving out what a value
/// does not take, and pastes no objects; Enter then draws that circle. With the box closed, Paste pastes objects.
#[test]
fn paste_with_the_box_open_types_the_value_and_pastes_no_objects() {
    let (mut app, ctx) = with_clipboard("  50 mm\n7");
    place_first_point(&mut app, &ctx);
    let before = objects(&app);
    step(&mut app, &ctx, vec![Event::Paste("  50 mm\n7".into())]);
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "50mm");
    assert_eq!(objects(&app), before, "nothing is pasted on the artboard");
    step(&mut app, &ctx, key(Key::Enter, ""));
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - Unit::Millimeters.to_pt(50.0)).abs() < 1e-6, "{r:?}");
    // The box is closed: Paste pastes the copied rectangle.
    let drawn = objects(&app);
    step(&mut app, &ctx, vec![Event::Paste("  50 mm\n7".into())]);
    step(&mut app, &ctx, vec![]);
    assert!(objects(&app) > drawn, "the box closed, Paste pastes objects");
}

/// Paste keeps its place among the keys of one frame: a digit typed before it stays in front of the pasted text, and
/// Enter after it draws the pasted size, with no objects pasted.
#[test]
fn paste_keeps_its_order_in_one_frame() {
    let (mut app, ctx) = with_clipboard("mm");
    place_first_point(&mut app, &ctx);
    let before = objects(&app);
    step(&mut app, &ctx, [key(Key::Num4, "4"), vec![Event::Paste("mm".into())], key(Key::Enter, "")].concat());
    step(&mut app, &ctx, vec![]);
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - Unit::Millimeters.to_pt(4.0)).abs() < 1e-6, "{r:?}");
    assert_eq!(objects(&app), before + 1, "the circle and no pasted objects");
}

/// A paste chord that brings no paste event, with Enter in the same frame, pastes the clipboard's text before Enter
/// draws the circle, and pastes no objects.
#[test]
fn a_paste_chord_without_a_paste_event_pastes_before_enter() {
    let (mut app, ctx) = with_clipboard("12mm");
    place_first_point(&mut app, &ctx);
    let before = objects(&app);
    step(&mut app, &ctx, [chord(Key::V), key(Key::Enter, "")].concat());
    step(&mut app, &ctx, vec![]);
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - Unit::Millimeters.to_pt(12.0)).abs() < 1e-6, "{r:?}");
    assert_eq!(objects(&app), before + 1, "the circle and no pasted objects");
}

/// A paste that waits behind the first point's click types once; with Enter after it, the circle takes the pasted size
/// and no objects are pasted, and a later paste with the box closed pastes objects.
#[test]
fn a_deferred_paste_runs_once_even_if_enter_closes_the_box() {
    for submit in [false, true] {
        let (mut app, ctx) = with_clipboard("30");
        let at = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let before = objects(&app);
        step(&mut app, &ctx, vec![Event::PointerMoved(at)]);
        // The first press defers the release and the keys that follow it.
        let mut events = vec![button(true), button(false), Event::Paste("30".into())];
        if submit {
            events.extend(key(Key::Enter, ""));
        }
        step(&mut app, &ctx, events);
        step(&mut app, &ctx, vec![]);
        if submit {
            let r = circle(&app).expect("a circle is drawn");
            assert!((r.width() - 30.0).abs() < 1e-6, "{r:?}");
            assert_eq!(objects(&app), before + 1);
            assert!(shown(&mut app).is_none());
            step(&mut app, &ctx, vec![Event::Paste("30".into())]);
            assert_eq!(objects(&app), before + 2, "a new paste reaches the artboard");
        } else {
            assert_eq!(shown(&mut app).unwrap()[0].text, "30");
            assert_eq!(objects(&app), before);
        }
    }
}

/// A Paste Without Formatting press with no paste event and a Paste press with its event each type at their own place
/// among the keys.
#[test]
fn each_paste_stays_with_its_own_press() {
    let (mut app, ctx) = with_clipboard("1");
    place_first_point(&mut app, &ctx);
    let before = objects(&app);
    let plain = Modifiers { alt: true, ..Modifiers::COMMAND };
    let press = |modifiers, pressed| Event::Key { key: Key::V, physical_key: None, pressed, repeat: false, modifiers };
    step(
        &mut app,
        &ctx,
        [
            vec![Event::ModifiersChanged(plain), press(plain, true), press(plain, false), Event::ModifiersChanged(Modifiers::NONE)],
            key(Key::Num2, "2"),
            vec![
                Event::ModifiersChanged(Modifiers::COMMAND),
                press(Modifiers::COMMAND, true),
                Event::Paste("3".into()),
                press(Modifiers::COMMAND, false),
                Event::ModifiersChanged(Modifiers::NONE),
            ],
        ]
        .concat(),
    );
    assert_eq!(shown(&mut app).unwrap()[0].text, "123");
    assert_eq!(objects(&app), before);
}

/// A picture or empty text pasted in the open box leaves its value, says so and pastes no objects, even with Enter in
/// the same frame.
#[test]
fn image_and_empty_text_pastes_leave_the_value_alone() {
    let image = || Event::PasteImage(std::sync::Arc::new(egui::ColorImage::filled([1, 1], egui::Color32::BLACK)));
    for event in [image(), Event::Paste(String::new())] {
        let (mut app, ctx) = with_clipboard("99");
        place_first_point(&mut app, &ctx);
        step(&mut app, &ctx, key(Key::Num3, "3"));
        let before = objects(&app);
        step(&mut app, &ctx, vec![event]);
        assert_eq!(shown(&mut app).unwrap()[0].text, "3");
        assert_eq!(app.ui.status, "The clipboard holds no text to paste");
        assert_eq!(objects(&app), before);
    }

    let (mut app, ctx) = with_clipboard("99");
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num3, "3"));
    let before = objects(&app);
    step(&mut app, &ctx, [vec![image()], key(Key::Enter, "")].concat());
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - 3.0).abs() < 1e-6, "{r:?}");
    assert_eq!(objects(&app), before + 1);
}

/// The value box sees a Windows paste only when the router delivers the key after the preceding digit.
#[test]
fn a_split_windows_paste_types_once_after_the_digit() {
    use craft::ui::shell::embed;

    let (mut app, ctx) = with_clipboard("2");
    place_first_point(&mut app, &ctx);
    let before = objects(&app);
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0))),
        time: Some(10.0),
        events: [key(Key::Num1, "1"), chord(Key::V)].concat(),
        ..Default::default()
    };
    app.raw_input_with_removed_keys(&ctx, &mut input, |_| {});
    let paste = input.events.split_off(3);
    let mut draw = |raw: egui::RawInput| {
        embed::before_input(&ctx, |out| app.frame_input(out));
        VectorcraftApp::remember_routed_value_input(&ctx, &raw);
        ctx.run_ui(raw, |ui| app.ui(ui)).textures_delta.clear();
        crate::testing::run_fired(&mut app, &ctx);
        shown(&mut app).unwrap()[0].text.clone()
    };

    assert_eq!(draw(input.clone()), "1");
    input.time = Some(11.0);
    input.events = paste;
    assert_eq!(draw(input), "12");
    assert_eq!(objects(&app), before);
}

/// The captured offer is read only by the worker, and its result types once in the open box.
#[test]
fn keyboard_paste_reads_the_captured_windows_offer_on_a_worker() {
    let (mut app, ctx) = with_clipboard("99");
    place_first_point(&mut app, &ctx);
    let jobs = std::sync::Arc::new(craft::host::ManualJobs::new());
    craft::host::Host::builder(craft::host::AppInfo { id: "vectorcraft", name: "VectorCraft", version: env!("CARGO_PKG_VERSION") })
        .jobs(jobs.clone())
        .install(&ctx);
    step(&mut app, &ctx, key(Key::Num1, "1"));
    let before = objects(&app);
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0))),
        time: Some(10.0),
        events: chord(Key::V),
        ..Default::default()
    };
    crate::sysclip::remember_shortcut_offer(&ctx, 10.0, |_| {
        Some(Box::new(|mimes| {
            assert_eq!(mimes, &[TEXT]);
            Ok(Some(Flavor::text("25")))
        }))
    });
    crate::testing::app_frame(&mut app, &ctx, raw);
    crate::sysclip::clear_shortcut_offers(&ctx);
    assert_eq!(shown(&mut app).unwrap()[0].text, "1");
    assert!(jobs.run_all() > 0, "the clipboard read was queued");

    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "125");
    assert_eq!(objects(&app), before);
}

/// A Copy or Cut after a Windows paste whose read has finished acts on the value with the pasted text typed first, even
/// with measurement labels off, when the box shows no value until the paste types.
#[test]
fn copy_and_cut_after_a_finished_windows_paste_take_the_pasted_value() {
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    let (mut app, ctx) = typed_with_art_selected(&[]);
    app.session.prefs.measurement_labels = false;
    let before = objects(&app);
    let jobs = manual_jobs(&ctx);
    press_paste(&mut app, &ctx, 10.0, "25", vec![]);
    assert!(jobs.run_all() > 0, "the clipboard read was queued");
    assert!(shown(&mut app).is_none(), "the read is not typed yet and the box shows no value");
    let menu = |id: &str| Fired::new(craft::keymap::CommandRef::new(id), FireSource::Menu, FirePhase::Press, 0.0);
    crate::shortcuts::run_fired(&mut app, &ctx, &menu("edit.copy"));
    crate::shortcuts::run_fired(&mut app, &ctx, &menu("edit.cut"));
    let outs = [step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["25", "25"]);
    assert_eq!(objects(&app), before, "the selected art stays");
}

/// Select All and Cut cancel a paste that is still being read, as typing does. A Copy changes nothing, so it leaves that
/// paste running, and a Paste of the copied value in that frame types after it.
#[test]
fn select_all_and_cut_cancel_an_unfinished_paste_and_copy_does_not() {
    for edit in [chord(Key::A), clip_chord(Key::X, Event::Cut)] {
        let (mut app, ctx) = with_clipboard("99");
        place_first_point(&mut app, &ctx);
        let jobs = manual_jobs(&ctx);
        step(&mut app, &ctx, key(Key::Num3, "3"));
        press_paste(&mut app, &ctx, 10.0, "25", edit);
        assert_eq!(app.ui.status, CANCELED);
        let after = shown(&mut app);
        assert!(jobs.run_all() > 0, "the canceled read still runs");
        step(&mut app, &ctx, vec![]);
        assert_eq!(shown(&mut app), after, "the canceled paste types nothing");
    }

    let (mut app, ctx) = with_clipboard("99");
    place_first_point(&mut app, &ctx);
    let jobs = manual_jobs(&ctx);
    step(&mut app, &ctx, key(Key::Num3, "3"));
    press_paste(&mut app, &ctx, 10.0, "25", [clip_chord(Key::C, Event::Copy), clip_chord(Key::V, Event::Paste("99".into()))].concat());
    assert_eq!(shown(&mut app).unwrap()[0].text, "3", "both pastes wait for the read");
    assert!(jobs.run_all() > 0, "the clipboard read was queued");
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "3253");
}

/// A system clipboard another app holds open: the app's writes fail, and reads give the text it held before.
struct HeldOpen(String);

impl ClipboardBackend for HeldOpen {
    fn write(&mut self, _: &[Flavor]) -> Result<usize, ClipboardError> {
        Err(ClipboardError::Other("another app has the clipboard open".into()))
    }

    fn read(&mut self, mimes: &[&str], _: u64) -> Result<Option<Flavor>, ClipboardError> {
        Ok(mimes.contains(&TEXT).then(|| Flavor::text(self.0.as_str())))
    }

    fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        Ok(None)
    }

    fn read_files(&mut self, _: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        Ok(None)
    }

    fn has(&mut self, mimes: &[&str]) -> bool {
        mimes.contains(&TEXT)
    }

    fn readable_any_time(&self) -> bool {
        true
    }
}

/// The Circle tool before its first point after a Copy of the text `25` whose formats could not be written while the
/// clipboard held `99`.
fn after_a_failed_copy() -> (VectorcraftApp, egui::Context) {
    after_a_failed_copy_with(crate::Services { clipboard: Some(Box::new(HeldOpen("99".into()))), ..Default::default() })
}

/// [`after_a_failed_copy`] with `services`, whose clipboard fails the Copy's write.
fn after_a_failed_copy_with(services: crate::Services) -> (VectorcraftApp, egui::Context) {
    let (mut app, ctx) = circle_tool_with(services);
    let source = app.run("text.create", json!({"x": 300, "y": 250, "text": "25", "size": 12, "color": "#000000"})).unwrap()["id"].as_u64().unwrap();
    let v = app.view_info();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": source, "start": 0, "end": 2}));
    crate::panels::character::intercept_text_command(&mut app, "edit.copy");
    crate::background::wait_all(&mut app);
    app.select_tool("circle");
    step(&mut app, &ctx, vec![]);
    (app, ctx)
}

/// After a Copy whose formats could not be written, a keyboard paste with the clipboard unchanged types that copy's
/// text, as a paste into a text field does, and the captured offer is still read by a queued job. Once a paste reads
/// another app's copy, it types the clipboard's text, also when the clipboard later holds the earlier text again, and
/// also when both reads finish before either is typed.
#[test]
fn a_keyboard_paste_after_a_failed_copy_types_that_copy_s_text() {
    let cases = [(vec!["99"], false, "125"), (vec!["77"], false, "177"), (vec!["77", "99"], false, "17799"), (vec!["77", "99"], true, "17799")];
    for (offers, together, expected) in cases {
        let (mut app, ctx) = after_a_failed_copy();
        place_first_point(&mut app, &ctx);
        let jobs = std::sync::Arc::new(craft::host::ManualJobs::new());
        craft::host::Host::builder(craft::host::AppInfo { id: "vectorcraft", name: "VectorCraft", version: env!("CARGO_PKG_VERSION") })
            .jobs(jobs.clone())
            .install(&ctx);
        step(&mut app, &ctx, key(Key::Num1, "1"));
        let before = objects(&app);
        for (i, clipboard) in offers.iter().copied().enumerate() {
            let time = 10.0 + i as f64;
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0))),
                time: Some(time),
                events: chord(Key::V),
                ..Default::default()
            };
            crate::sysclip::remember_shortcut_offer(&ctx, time, move |_| Some(Box::new(move |_| Ok(Some(Flavor::text(clipboard))))));
            crate::testing::app_frame(&mut app, &ctx, raw);
            crate::sysclip::clear_shortcut_offers(&ctx);
            if !together {
                assert!(jobs.run_all() > 0, "the clipboard read was queued");
                step(&mut app, &ctx, vec![]);
            }
        }
        if together {
            // One job drains the lane's reads in order.
            assert!(jobs.run_all() > 0, "the clipboard reads were queued");
            step(&mut app, &ctx, vec![]);
        }
        assert_eq!(shown(&mut app).unwrap()[0].text, expected, "clipboard {offers:?}, together {together}");
        assert_eq!(objects(&app), before);
    }
}

/// A read takes a failed Copy's text only for a paste pressed while that copy was the latest: a paste pressed before it
/// types the clipboard's text and keeps the copy for later pastes.
#[test]
fn a_failed_copy_after_the_paste_was_pressed_leaves_its_read_alone() {
    let (mut app, _ctx) = after_a_failed_copy();
    let failed = FailedCopy::latest(&app);
    assert!(failed.is_some(), "the copy's formats were not written");
    assert_eq!(read_text(&mut app, Some(b"99".to_vec()), None).as_deref(), Some("99"));
    assert_eq!(read_text(&mut app, Some(b"77".to_vec()), None).as_deref(), Some("77"));
    assert_eq!(read_text(&mut app, Some(b"99".to_vec()), failed).as_deref(), Some("25"));
}

/// A paste queued behind a running read still types the text of the failed Copy it was pressed after, when another Copy
/// comes before its turn.
#[test]
fn a_queued_paste_keeps_the_failed_copy_it_was_pressed_after() {
    let (mut app, ctx) = after_a_failed_copy();
    place_first_point(&mut app, &ctx);
    let jobs = manual_jobs(&ctx);
    step(&mut app, &ctx, key(Key::Num1, "1"));
    press_paste(&mut app, &ctx, 10.0, "99", vec![]);
    step(&mut app, &ctx, vec![Event::Paste("99".into())]);
    let failed = app.clipboard_publishing.latest();
    app.publish_clipboard(false);
    assert_ne!(app.clipboard_publishing.latest(), failed, "another Copy replaced the failed one");
    assert!(jobs.run_all() > 0, "the clipboard read was queued");
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "12525");
}

/// The Circle tool with its first point and `1` typed, while a Copy of the text `25` waits to write its formats to a
/// clipboard that holds `99` and fails every write. Dropping the sender lets the formats be written.
fn while_a_copy_is_writing() -> (VectorcraftApp, egui::Context, std::sync::mpsc::Sender<()>) {
    let services = crate::Services {
        clipboard: Some(Box::new(HeldOpen("99".into()))),
        write_shared: Some(std::sync::Arc::new(|_: &str, _: &[u8]| Err("no files are written here".into()))),
        ..Default::default()
    };
    let (mut app, ctx) = circle_tool_with(services);
    // Another copy's formats hold the worker until the paste waits for this Copy's, so this Copy's formats wait.
    let (hold, held) = std::sync::mpsc::channel::<()>();
    let work = move |_: crate::background::Writer| {
        let _ = held.recv();
        Ok(serde_json::Value::Null)
    };
    crate::background::run(&mut app, true, String::new(), None, work, |_, r| r).unwrap();
    let source = app.run("text.create", json!({"x": 300, "y": 250, "text": "25", "size": 12, "color": "#000000"})).unwrap()["id"].as_u64().unwrap();
    let v = app.view_info();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": source, "start": 0, "end": 2}));
    crate::panels::character::intercept_text_command(&mut app, "edit.copy");
    assert!(app.clipboard_publishing.is_pending());
    app.select_tool("circle");
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num1, "1"));
    assert!(app.clipboard_publishing.is_pending(), "the formats still wait");
    (app, ctx, hold)
}

/// A paste event that brings the clipboard's text, as the paste keys do on macOS and Linux, types the text of a Copy
/// whose formats could not be written when it brings the text the clipboard kept, as a paste into a text field does.
/// Other text it brings drops that copy.
#[test]
fn a_paste_event_takes_a_failed_copy_s_text() {
    let (mut app, ctx) = after_a_failed_copy();
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num1, "1"));
    let before = objects(&app);
    step(&mut app, &ctx, vec![Event::Paste("99".into())]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "125", "after a failed Copy");
    // Other text the event brought is typed even while the clipboard holds the earlier text, and drops that copy.
    step(&mut app, &ctx, vec![Event::Paste("42".into())]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "12542", "another app's copy");
    step(&mut app, &ctx, vec![Event::Paste("99".into())]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "1254299", "the failed Copy was dropped");
    assert_eq!(objects(&app), before);
}

/// After a failed Copy, another app's copy of the text the clipboard already held is noticed by the clipboard's change
/// counter: a paste event, a paste key read by a job and a paste key read at once type it, not the failed Copy's text.
/// While the counter stays, and without one, they type the failed Copy's text.
#[test]
fn a_paste_types_the_same_text_copied_again_after_a_failed_copy() {
    use std::sync::atomic::{AtomicU64, Ordering};
    for (counter, copied, expected) in [(true, true, "199"), (true, false, "125"), (false, true, "125")] {
        for paste in ["event", "offer", "key"] {
            let changes = std::sync::Arc::new(AtomicU64::new(7));
            let count = changes.clone();
            let (mut app, ctx) = after_a_failed_copy_with(crate::Services {
                clipboard: Some(Box::new(HeldOpen("99".into()))),
                clipboard_changes: counter.then(|| Box::new(move || Some(count.load(Ordering::SeqCst))) as Box<dyn Fn() -> Option<u64>>),
                ..Default::default()
            });
            place_first_point(&mut app, &ctx);
            let jobs = manual_jobs(&ctx);
            step(&mut app, &ctx, key(Key::Num1, "1"));
            if copied {
                changes.fetch_add(1, Ordering::SeqCst);
            }
            match paste {
                "event" => drop(step(&mut app, &ctx, vec![Event::Paste("99".into())])),
                "offer" => {
                    press_paste(&mut app, &ctx, 10.0, "99", vec![]);
                    assert!(jobs.run_all() > 0, "the clipboard read was queued");
                    step(&mut app, &ctx, vec![]);
                }
                _ => drop(step(&mut app, &ctx, chord(Key::V))),
            }
            assert_eq!(shown(&mut app).unwrap()[0].text, expected, "counter {counter}, copied again {copied}, {paste}");
        }
    }
}

/// A system clipboard where another app copies the text `99` again right before each read, which moves the counter.
struct CopiedAgain(std::sync::Arc<std::sync::atomic::AtomicU64>);

impl ClipboardBackend for CopiedAgain {
    fn write(&mut self, _: &[Flavor]) -> Result<usize, ClipboardError> {
        Err(ClipboardError::Other("another app has the clipboard open".into()))
    }

    fn read(&mut self, mimes: &[&str], _: u64) -> Result<Option<Flavor>, ClipboardError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(mimes.contains(&TEXT).then(|| Flavor::text("99")))
    }

    fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        Ok(None)
    }

    fn read_files(&mut self, _: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        Ok(None)
    }

    fn has(&mut self, mimes: &[&str]) -> bool {
        mimes.contains(&TEXT)
    }

    fn readable_any_time(&self) -> bool {
        true
    }
}

/// Another app's copy of the same text, made while a paste key that waited behind another paste starts its read, replaces
/// a failed Copy: the key types the clipboard's text.
#[test]
fn a_waiting_paste_types_the_same_text_copied_as_its_read_starts() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let changes = std::sync::Arc::new(AtomicU64::new(7));
    let count = changes.clone();
    let (mut app, ctx) = after_a_failed_copy_with(crate::Services {
        clipboard: Some(Box::new(HeldOpen("99".into()))),
        clipboard_changes: Some(Box::new(move || Some(count.load(Ordering::SeqCst)))),
        ..Default::default()
    });
    place_first_point(&mut app, &ctx);
    let jobs = manual_jobs(&ctx);
    step(&mut app, &ctx, key(Key::Num1, "1"));
    press_paste(&mut app, &ctx, 10.0, "42", vec![]);
    app.clipboard = craft::platform::clipboard::Clipboard::new(CopiedAgain(changes.clone()));
    let latest = app.clipboard_publishing.latest();
    app.canvas.value_reads.pending.push(PendingPaste { stage: Stage::Waiting(latest), failed: None, canceled: false });
    start_reads(&mut app, &ctx);
    assert!(changes.load(Ordering::SeqCst) > 7, "another app copied as the read started");
    assert!(app.canvas.value_reads.pending[1].failed.is_none(), "the paste does not take the failed Copy's text");
    assert!(jobs.run_all() > 0, "the clipboard reads were queued");
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "14299");
}

/// What the status bar says when a paste finds the clipboard held open by another app.
const BUSY_PASTE: &str = "Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again.";

/// While another app holds the clipboard open, a paste event after a failed Copy types nothing and says so when it
/// brings the text the clipboard held, or no text: whether another app has copied since can't be told. The failed Copy
/// is kept, so a paste once the clipboard is free types its text. Other text is another app's copy, and is typed.
#[test]
fn a_paste_event_from_a_busy_clipboard_keeps_a_failed_copy() {
    let image = || Event::PasteImage(std::sync::Arc::new(egui::ColorImage::filled([1, 1], egui::Color32::BLACK)));
    let text = |text: &str| Event::Paste(text.into());
    for (emptied, event, refused, free, expected) in [
        (false, text("99"), true, text("99"), "125"),
        (false, image(), true, text("99"), "125"),
        (true, image(), true, image(), "125"),
        (false, text("42"), false, text("99"), "14299"),
    ] {
        let clipboard: Box<dyn ClipboardBackend> =
            if emptied { Box::new(crate::tests::sysclip::write_emptying_clipboard("99")) } else { Box::new(HeldOpen("99".into())) };
        let (mut app, ctx) = after_a_failed_copy_with(crate::Services { clipboard: Some(clipboard), ..Default::default() });
        place_first_point(&mut app, &ctx);
        step(&mut app, &ctx, key(Key::Num1, "1"));
        let free_clipboard = std::mem::replace(&mut app.clipboard, craft::platform::clipboard::Clipboard::new(Occupied));
        app.status("");
        let case = format!("emptied {emptied}, {event:?}");
        step(&mut app, &ctx, vec![event]);
        assert_eq!(shown(&mut app).unwrap()[0].text, if refused { "1" } else { "142" }, "{case}");
        assert_eq!(app.ui.status, if refused { BUSY_PASTE } else { "" }, "{case}");
        app.clipboard = free_clipboard;
        step(&mut app, &ctx, vec![free]);
        assert_eq!(shown(&mut app).unwrap()[0].text, expected, "{case}, then free");
    }
}

/// A paste key types nothing and says that another app holds the clipboard open, whether the clipboard is read at the
/// key, from the offer the key captured, or once a Copy has ended its write.
#[test]
fn a_paste_key_from_a_busy_clipboard_says_so() {
    let busy = || ClipboardError::Busy.into();
    for offer in [false, true] {
        let (mut app, ctx) = with_clipboard("25");
        place_first_point(&mut app, &ctx);
        let jobs = manual_jobs(&ctx);
        step(&mut app, &ctx, key(Key::Num3, "3"));
        app.clipboard = craft::platform::clipboard::Clipboard::new(Occupied);
        if offer {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0))),
                time: Some(10.0),
                events: chord(Key::V),
                ..Default::default()
            };
            crate::sysclip::remember_shortcut_offer(&ctx, 10.0, move |_| Some(Box::new(move |_| Err(busy()))));
            crate::testing::app_frame(&mut app, &ctx, raw);
            crate::sysclip::clear_shortcut_offers(&ctx);
            assert!(jobs.run_all() > 0, "the clipboard read was queued");
            step(&mut app, &ctx, vec![]);
        } else {
            step(&mut app, &ctx, chord(Key::V));
        }
        assert_eq!(app.ui.status, BUSY_PASTE, "captured offer {offer}");
        assert_eq!(shown(&mut app).unwrap()[0].text, "3", "captured offer {offer}");
    }

    let (mut app, ctx, hold) = while_a_copy_is_writing();
    let jobs = manual_jobs(&ctx);
    step(&mut app, &ctx, chord(Key::V));
    drop(hold);
    crate::background::wait_until(&mut app, |app| !app.clipboard_publishing.is_pending());
    app.clipboard = craft::platform::clipboard::Clipboard::new(Occupied);
    step(&mut app, &ctx, vec![]);
    assert!(jobs.run_all() > 0, "the clipboard read was queued");
    step(&mut app, &ctx, vec![]);
    assert_eq!(app.ui.status, BUSY_PASTE, "after the Copy's write");
    assert_eq!(shown(&mut app).unwrap()[0].text, "1", "after the Copy's write");
}

#[test]
fn a_paste_event_while_a_copy_is_writing_does_not_hold_the_frame() {
    paste_while_a_copy_is_writing(|app, ctx| drop(step(app, ctx, vec![Event::Paste("99".into())])));
}

#[test]
fn a_paste_key_while_a_copy_is_writing_does_not_hold_the_frame() {
    paste_while_a_copy_is_writing(|app, ctx| press_paste(app, ctx, 10.0, "99", vec![]));
}

#[test]
fn a_menu_paste_while_a_copy_is_writing_does_not_hold_the_frame() {
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    let menu = Fired::new(craft::keymap::CommandRef::new("edit.paste"), FireSource::Menu, FirePhase::Press, 0.0);
    paste_while_a_copy_is_writing(|app, ctx| crate::shortcuts::run_fired(app, ctx, &menu));
}

/// Runs `paste` while a Copy of `25` is still writing its formats. The frame does not wait for the write, and the
/// clipboard is read by a job once the write has ended: it failed with the clipboard unchanged, so the paste types that
/// copy's text, not the text the clipboard kept.
fn paste_while_a_copy_is_writing(paste: impl FnOnce(&mut VectorcraftApp, &egui::Context)) {
    let (mut app, ctx, hold) = while_a_copy_is_writing();
    app.services.clipboard_read_later = Some(Box::new(|_| Some(Box::new(|_| Ok(Some(Flavor::text("99")))))));
    let jobs = manual_jobs(&ctx);
    let hold = std::rc::Rc::new(std::cell::Cell::new(Some(hold)));
    let waited = std::rc::Rc::new(std::cell::Cell::new(false));
    let hook = (hold.clone(), waited.clone());
    crate::background::ON_WAIT.set(Some(Box::new(move || {
        hook.1.set(true);
        drop(hook.0.take());
    })));
    paste(&mut app, &ctx);
    crate::background::ON_WAIT.set(None);
    assert!(!waited.get(), "the frame did not wait for the Copy");
    assert!(app.clipboard_publishing.is_pending(), "the Copy is still writing");
    assert_eq!(shown(&mut app).unwrap()[0].text, "1");

    drop(hold.take());
    crate::background::wait_until(&mut app, |app| !app.clipboard_publishing.is_pending());
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "1", "a job reads the clipboard");
    assert!(jobs.run_all() > 0, "the clipboard read was queued");
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "125");
}

/// Jobs that run when the test says so.
fn manual_jobs(ctx: &egui::Context) -> std::sync::Arc<craft::host::ManualJobs> {
    let jobs = std::sync::Arc::new(craft::host::ManualJobs::new());
    craft::host::Host::builder(craft::host::AppInfo { id: "vectorcraft", name: "VectorCraft", version: env!("CARGO_PKG_VERSION") })
        .jobs(jobs.clone())
        .install(ctx);
    jobs
}

/// One frame at `time` with the paste chord, whose captured offer holds `text`, and then `events`.
fn press_paste(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, text: &'static str, events: Vec<Event>) {
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0))),
        time: Some(time),
        events: [chord(Key::V), events].concat(),
        ..Default::default()
    };
    crate::sysclip::remember_shortcut_offer(ctx, time, move |_| Some(Box::new(move |_| Ok(Some(Flavor::text(text))))));
    crate::testing::app_frame(app, ctx, raw);
    crate::sysclip::clear_shortcut_offers(ctx);
}

/// The box after a failed Copy of `25` over `99`, `1` typed, and a paste of another app's `77` that `cancel` canceled
/// before its read ran. The read still shows that other app's copy, so the failed Copy's text is not pasted again when
/// the clipboard later holds `99`.
fn a_read_canceled_by(cancel: &[Vec<Event>]) -> (VectorcraftApp, egui::Context, std::sync::Arc<craft::host::ManualJobs>) {
    let (mut app, ctx) = after_a_failed_copy();
    place_first_point(&mut app, &ctx);
    let jobs = manual_jobs(&ctx);
    step(&mut app, &ctx, key(Key::Num1, "1"));
    press_paste(&mut app, &ctx, 10.0, "77", vec![]);
    for events in cancel {
        step(&mut app, &ctx, events.clone());
    }
    assert_eq!(app.ui.status, CANCELED);
    assert!(app.unwritten_copy_unchecked().is_some(), "the read has not run");
    assert!(jobs.run_all() > 0, "the canceled read still runs");
    step(&mut app, &ctx, vec![]);
    (app, ctx, jobs)
}

/// [`a_read_canceled_by`] an edit: the next paste types the clipboard's text.
#[test]
fn a_read_an_edit_canceled_still_drops_a_failed_copy() {
    let (mut app, ctx, jobs) = a_read_canceled_by(&[key(Key::Num2, "2")]);
    press_paste(&mut app, &ctx, 11.0, "99", vec![]);
    assert!(jobs.run_all() > 0, "the clipboard read was queued");
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "1299");
}

/// [`a_read_canceled_by`] two Escapes, which clear the typed value and close the box: the failed Copy is dropped with no
/// box open.
#[test]
fn a_read_the_closed_box_canceled_still_drops_a_failed_copy() {
    let (mut app, ..) = a_read_canceled_by(&[key(Key::Escape, ""), key(Key::Escape, "")]);
    assert!(!app.session.tool_value_box_open());
    assert!(app.unwritten_copy_unchecked().is_none(), "the read found another app's copy");
}

/// An edit key after the paste key in one frame cancels the paste as it does in a later frame, so the read does not
/// type after the edit.
#[test]
fn an_edit_in_the_paste_s_frame_cancels_it() {
    for (edit, expected) in [(key(Key::Num5, "5"), "35"), (key(Key::Backspace, ""), "")] {
        let (mut app, ctx) = with_clipboard("99");
        place_first_point(&mut app, &ctx);
        let jobs = manual_jobs(&ctx);
        step(&mut app, &ctx, key(Key::Num3, "3"));
        let typed = |app: &mut VectorcraftApp| shown(app).unwrap().iter().find(|c| c.typed).map(|c| c.text.clone()).unwrap_or_default();
        press_paste(&mut app, &ctx, 10.0, "25", edit);
        assert_eq!(app.ui.status, CANCELED, "{expected:?}");
        assert!(jobs.run_all() > 0, "{expected:?}: the clipboard read was queued");
        step(&mut app, &ctx, vec![]);
        assert_eq!(typed(&mut app), expected);
    }
}

/// Pastes `25`, calls `meanwhile` while its read is running, and expects the text in the box, which is still open.
fn a_pending_paste_outlives(meanwhile: impl FnOnce(&mut VectorcraftApp, &egui::Context)) {
    let (mut app, ctx) = with_clipboard("99");
    craft::ui::testing::windows::set_os(&ctx, craft::host::target::Os::Windows);
    place_first_point(&mut app, &ctx);
    let jobs = manual_jobs(&ctx);
    press_paste(&mut app, &ctx, 10.0, "25", vec![]);
    meanwhile(&mut app, &ctx);
    assert!(jobs.run_all() > 0, "the clipboard read was queued");
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "25");
    assert_ne!(app.ui.status, CANCELED);
}

/// A paste pressed while a Copy is writing does not take the text of a later Copy that replaced it before its formats were
/// written: the paste is canceled, and the status bar says so.
#[test]
fn a_later_copy_cancels_a_paste_waiting_for_the_one_it_replaced() {
    let (mut app, ctx, hold) = while_a_copy_is_writing();
    app.services.clipboard_read_later = Some(Box::new(|_| Some(Box::new(|_| Ok(Some(Flavor::text("77")))))));
    let jobs = manual_jobs(&ctx);
    press_paste(&mut app, &ctx, 10.0, "99", vec![]);
    let first = app.clipboard_publishing.latest();
    app.publish_clipboard(false);
    assert_ne!(app.clipboard_publishing.latest(), first, "another Copy replaced the first");
    drop(hold);
    crate::background::wait_until(&mut app, |app| !app.clipboard_publishing.is_pending());
    step(&mut app, &ctx, vec![]);
    jobs.run_all();
    step(&mut app, &ctx, vec![]);
    assert_eq!(app.ui.status, CANCELED);
    assert_eq!(shown(&mut app).unwrap()[0].text, "1");
}

/// A Copy of the box's value replaces an earlier Copy that is still writing its formats, so a paste waiting for those is
/// canceled too and the status bar says so; the box's value goes to the clipboard and the frame does not wait.
#[test]
fn a_copy_in_the_box_cancels_a_paste_waiting_for_the_copy_it_replaces() {
    let (mut app, ctx, hold) = while_a_copy_is_writing();
    let jobs = manual_jobs(&ctx);
    press_paste(&mut app, &ctx, 10.0, "99", vec![]);
    let outs = [step(&mut app, &ctx, clip_chord(Key::C, Event::Copy)), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["1"]);
    assert_eq!(app.ui.status, CANCELED);
    drop(hold);
    crate::background::wait_all(&mut app);
    jobs.run_all();
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "1", "the canceled paste types nothing");
}

/// Alt+E opening the Edit menu keeps a paste whose read is running, and the text is typed while the menu is open.
#[test]
fn a_pending_paste_outlives_a_menu_opened_from_the_keyboard() {
    a_pending_paste_outlives(|app, ctx| {
        app.run("prefs.set", json!({"key": "altSelectsMenuBar", "value": true})).unwrap();
        let press = |pressed| Event::Key { key: Key::E, physical_key: None, pressed, repeat: false, modifiers: Modifiers::ALT };
        step(app, ctx, vec![Event::ModifiersChanged(Modifiers::ALT)]);
        step(app, ctx, vec![press(true), press(false)]);
        step(app, ctx, vec![Event::ModifiersChanged(Modifiers::NONE)]);
        assert!(craft::ui::menu::bar::is_open(ctx), "Alt+E opens the Edit menu");
    });
}

/// Clicks the Edit menu's title, which opens or closes the menu.
fn click_edit_menu(app: &mut VectorcraftApp, ctx: &egui::Context) {
    click_menu(app, ctx, "Edit");
}

fn click_menu(app: &mut VectorcraftApp, ctx: &egui::Context, name: &str) {
    let out = step(app, ctx, vec![]);
    let nodes = out.platform_output.accesskit_update.map(|update| update.nodes).unwrap_or_default();
    let title = nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::MenuItem && n.label() == Some(name));
    let at = title.and_then(|(_, n)| n.bounds()).map(|r| pos2(((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32)).unwrap();
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    for events in [vec![Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![], vec![]] {
        step(app, ctx, events);
    }
}

/// A click on the Edit menu's title, which the tool does not take, keeps a paste whose read is running.
#[test]
fn a_pending_paste_outlives_a_click_on_a_menu() {
    a_pending_paste_outlives(|app, ctx| {
        click_edit_menu(app, ctx);
        assert!(craft::ui::menu::bar::is_open(ctx), "the click opens the Edit menu");
    });
}

/// A menu that opens and closes keeps a paste whose read is running.
#[test]
fn a_pending_paste_outlives_a_menu_that_closes_again() {
    a_pending_paste_outlives(|app, ctx| {
        click_edit_menu(app, ctx);
        assert!(craft::ui::menu::bar::is_open(ctx), "the first click opens the Edit menu");
        click_edit_menu(app, ctx);
        assert!(!craft::ui::menu::bar::is_open(ctx), "the second closes it");
    });
}

/// A frame of another window keeps a paste whose read is running.
#[test]
fn a_pending_paste_outlives_another_window_s_frame() {
    a_pending_paste_outlives(|app, ctx| {
        let raw = egui::RawInput { viewport_id: egui::ViewportId::from_hash_of("another window"), ..Default::default() };
        note_keys(app, ctx, &raw, Modifiers::NONE);
    });
}

/// Leaving the window keeps a paste whose read is running.
#[test]
fn a_pending_paste_outlives_the_window_s_focus() {
    a_pending_paste_outlives(|app, ctx| {
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0)));
        crate::testing::app_frame(app, ctx, egui::RawInput { screen_rect, focused: false, ..Default::default() });
    });
}

/// The focus a main window's control keeps does not cancel a paste into the box of a document in an OS window of its own.
/// A control that takes the focus in that window does.
#[test]
fn a_floating_document_s_paste_follows_the_focus_of_its_own_window() {
    for control_in_its_window in [false, true] {
        let mut h = crate::panel_docking::native_tests::Harness::new();
        let ctx = h.ctx();
        if !WindowHost::of(&ctx).viewports_available() {
            // Wayland: the windows are inside the main window.
            return;
        }
        h.app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let window = h.float_document();
        h.app.select_tool("circle");
        h.events_in(window, vec![]);
        let at = h.app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        for events in [vec![Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![Event::PointerMoved(at + vec2(40.0, 0.0))]] {
            h.events_in(window, events);
        }
        assert!(h.app.session.tool_value_box_open(), "the click opens the box");
        let jobs = manual_jobs(&ctx);
        let view = h.app.view_info();
        paste(&mut h.app, &ctx, PasteInput::Read(Box::new(|_| Ok(Some(Flavor::text("25"))))), '.', view);
        let focused = if control_in_its_window { window } else { egui::ViewportId::ROOT };
        for _ in 0..2 {
            h.focus_in(focused, egui::Id::unique("a control"));
        }
        assert!(jobs.run_all() > 0, "the clipboard read was queued");
        h.events_in(window, vec![]);
        let canceled = h.app.ui.status == CANCELED;
        assert_eq!((canceled, shown(&mut h.app).unwrap()[0].text == "25"), (control_in_its_window, !control_in_its_window));
    }
}

/// A panel control that takes the keys for one frame cancels a paste whose read ends before the canvas has them again, and
/// the status bar says so.
#[test]
fn losing_the_keys_to_a_panel_cancels_a_pending_paste_and_says_so() {
    let (mut app, ctx) = with_clipboard("99");
    place_first_point(&mut app, &ctx);
    let jobs = manual_jobs(&ctx);
    step(&mut app, &ctx, key(Key::Num3, "3"));
    press_paste(&mut app, &ctx, 10.0, "25", vec![]);
    ctx.memory_mut(|m| m.request_focus(egui::Id::unique("a panel's button")));
    step(&mut app, &ctx, vec![]);
    assert!(jobs.run_all() > 0, "the clipboard read was queued");
    ctx.memory_mut(|m| m.surrender_focus(egui::Id::unique("a panel's button")));
    step(&mut app, &ctx, vec![]);
    assert_eq!(app.ui.status, CANCELED);
    assert_eq!(shown(&mut app).unwrap()[0].text, "3");
}

/// A paste that brings its text while an earlier paste's read is running waits for it, so both are typed, in the order
/// they were pressed.
#[test]
fn a_paste_with_its_text_follows_an_earlier_paste_still_being_read() {
    let (mut app, ctx) = with_clipboard("99");
    place_first_point(&mut app, &ctx);
    let jobs = manual_jobs(&ctx);
    press_paste(&mut app, &ctx, 10.0, "25", vec![]);
    step(&mut app, &ctx, vec![Event::Paste("7".into())]);
    assert!(shown(&mut app).unwrap().iter().all(|c| !c.typed), "neither is typed before the first is read");
    assert!(jobs.run_all() > 0, "the clipboard read was queued");
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "257");
}

/// A system clipboard that keeps the text of what the app writes to it.
struct Kept(std::sync::Arc<std::sync::Mutex<String>>);

impl ClipboardBackend for Kept {
    fn write(&mut self, flavors: &[Flavor]) -> Result<usize, ClipboardError> {
        if let Some(text) = flavors.iter().find(|f| f.mime == TEXT) {
            *self.0.lock().unwrap() = String::from_utf8_lossy(&text.data).into_owned();
        }
        Ok(flavors.len())
    }

    fn read(&mut self, mimes: &[&str], _: u64) -> Result<Option<Flavor>, ClipboardError> {
        let text = self.0.lock().unwrap().clone();
        Ok((mimes.contains(&TEXT) && !text.is_empty()).then(|| Flavor::text(text.as_str())))
    }

    fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        Ok(None)
    }

    fn read_files(&mut self, _: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        Ok(None)
    }

    fn has(&mut self, mimes: &[&str]) -> bool {
        mimes.contains(&TEXT) && !self.0.lock().unwrap().is_empty()
    }

    fn readable_any_time(&self) -> bool {
        true
    }
}

/// A Copy's formats written by the tick of the frame whose paste key captured the clipboard's earlier offer: the paste
/// types the copy's text, as a paste into a text field does, not the earlier offer's.
#[test]
fn a_keyboard_paste_takes_a_copy_written_in_its_frame_s_tick() {
    let board = std::sync::Arc::new(std::sync::Mutex::new("99".to_owned()));
    let services = crate::Services {
        clipboard: Some(Box::new(Kept(board.clone()))),
        write_shared: Some(std::sync::Arc::new(|_: &str, _: &[u8]| Err("no files are written here".into()))),
        ..Default::default()
    };
    let (mut app, ctx) = circle_tool_with(services);
    let (hold, held) = std::sync::mpsc::channel::<()>();
    let work = move |_: crate::background::Writer| {
        let _ = held.recv();
        Ok(serde_json::Value::Null)
    };
    crate::background::run(&mut app, true, String::new(), None, work, |_, r| r).unwrap();
    let source = app.run("text.create", json!({"x": 300, "y": 250, "text": "25", "size": 12, "color": "#000000"})).unwrap()["id"].as_u64().unwrap();
    let v = app.view_info();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": source, "start": 0, "end": 2}));
    crate::panels::character::intercept_text_command(&mut app, "edit.copy");
    // A job after the Copy's formats says when they have been made.
    let (made, done) = std::sync::mpsc::channel::<()>();
    let after = move |_: crate::background::Writer| {
        let _ = made.send(());
        Ok(serde_json::Value::Null)
    };
    crate::background::run(&mut app, true, String::new(), None, after, |_, r| r).unwrap();
    app.select_tool("circle");
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num1, "1"));
    assert!(app.clipboard_publishing.is_pending(), "the formats still wait");
    drop(hold);
    done.recv().expect("the formats were made");
    assert!(app.clipboard_publishing.is_pending(), "the next tick writes them");
    let jobs = manual_jobs(&ctx);
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0))),
        time: Some(10.0),
        events: chord(Key::V),
        ..Default::default()
    };
    crate::sysclip::remember_shortcut_offer(&ctx, 10.0, |_| Some(Box::new(|_| Ok(Some(Flavor::text("99"))))));
    crate::testing::app_frame(&mut app, &ctx, raw);
    crate::sysclip::clear_shortcut_offers(&ctx);
    assert_eq!(*board.lock().unwrap(), "25", "the tick wrote the Copy's formats");
    assert!(jobs.run_all() > 0, "the clipboard read was queued");
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "125");
}

/// A system clipboard another app holds open: every read is `Busy`.
struct Occupied;

impl ClipboardBackend for Occupied {
    fn write(&mut self, _: &[Flavor]) -> Result<usize, ClipboardError> {
        Err(ClipboardError::Busy)
    }

    fn read(&mut self, _: &[&str], _: u64) -> Result<Option<Flavor>, ClipboardError> {
        Err(ClipboardError::Busy)
    }

    fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        Err(ClipboardError::Busy)
    }

    fn read_files(&mut self, _: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        Err(ClipboardError::Busy)
    }

    fn has(&mut self, _: &[&str]) -> bool {
        true
    }

    fn readable_any_time(&self) -> bool {
        true
    }
}

/// A menu's Paste while another app holds the clipboard open says so, not that the clipboard holds no text, and leaves
/// the value alone; from the Edit menu and from an automation client alike.
#[test]
fn a_menu_paste_from_a_busy_clipboard_says_so() {
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    const BUSY: &str = "Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again.";
    for automation in [false, true] {
        let (mut app, ctx) = with_clipboard("25");
        place_first_point(&mut app, &ctx);
        step(&mut app, &ctx, key(Key::Num3, "3"));
        app.clipboard = craft::platform::clipboard::Clipboard::new(Occupied);
        if automation {
            let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.paste"}));
            assert_eq!((&r["ok"], &r["error"]), (&json!(false), &json!(BUSY)), "{r}");
        } else {
            let menu = Fired::new(craft::keymap::CommandRef::new("edit.paste"), FireSource::Menu, FirePhase::Press, 0.0);
            crate::shortcuts::run_fired(&mut app, &ctx, &menu);
        }
        assert_eq!(app.ui.status, BUSY, "automation {automation}");
        assert_eq!(shown(&mut app).unwrap()[0].text, "3", "automation {automation}");
    }
}

/// A clipboard read that fails leaves its message in English, and the status bar shows it in the interface's language.
#[test]
fn a_failed_clipboard_read_is_kept_in_english_and_shown_translated() {
    let (mut app, ctx) = with_clipboard("");
    place_first_point(&mut app, &ctx);
    let view = app.view_info();
    finish_paste(&mut app, Err("the clipboard is busy".into()), '.', view);
    assert_eq!(app.ui.status, "Couldn't paste from the clipboard: the clipboard is busy");
    let de = <crate::i18n::Lang as crate::i18n::LangExt>::from_code("de").expect("German is registered");
    let display = crate::i18n::message(de, &app.ui.status);
    assert!(display.starts_with("Aus der Zwischenablage konnte nicht eingefügt werden: "), "{display}");
}

/// Enter before the clipboard read finishes cancels the paste and says so; the late read types nothing.
#[test]
fn enter_before_a_windows_paste_is_read_says_it_was_canceled() {
    let (mut app, ctx) = with_clipboard("99");
    place_first_point(&mut app, &ctx);
    let jobs = std::sync::Arc::new(craft::host::ManualJobs::new());
    craft::host::Host::builder(craft::host::AppInfo { id: "vectorcraft", name: "VectorCraft", version: env!("CARGO_PKG_VERSION") })
        .jobs(jobs.clone())
        .install(&ctx);
    step(&mut app, &ctx, key(Key::Num3, "3"));
    let before = objects(&app);
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0))),
        time: Some(10.0),
        events: chord(Key::V),
        ..Default::default()
    };
    crate::sysclip::remember_shortcut_offer(&ctx, 10.0, |_| Some(Box::new(|_| Ok(Some(Flavor::text("25"))))));
    crate::testing::app_frame(&mut app, &ctx, raw);
    crate::sysclip::clear_shortcut_offers(&ctx);
    step(&mut app, &ctx, key(Key::Enter, ""));
    assert_eq!(app.ui.status, "The paste was canceled before the clipboard could be read");
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - 3.0).abs() < 1e-6, "the typed 3 pt: {r:?}");
    assert!(jobs.run_all() > 0);
    step(&mut app, &ctx, vec![]);
    assert_eq!(objects(&app), before + 1, "the circle and no pasted objects");
}

/// A pending read cannot type into a new box after Escape ends its original gesture.
#[test]
fn closing_the_box_drops_an_unfinished_windows_paste() {
    let (mut app, ctx) = with_clipboard("99");
    place_first_point(&mut app, &ctx);
    let before = objects(&app);
    let jobs = std::sync::Arc::new(craft::host::ManualJobs::new());
    craft::host::Host::builder(craft::host::AppInfo { id: "vectorcraft", name: "VectorCraft", version: env!("CARGO_PKG_VERSION") })
        .jobs(jobs.clone())
        .install(&ctx);
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0))),
        time: Some(10.0),
        events: chord(Key::V),
        ..Default::default()
    };
    crate::sysclip::remember_shortcut_offer(&ctx, 10.0, |_| Some(Box::new(|_| Ok(Some(Flavor::text("25"))))));
    crate::testing::app_frame(&mut app, &ctx, raw);
    crate::sysclip::clear_shortcut_offers(&ctx);
    step(&mut app, &ctx, key(Key::Escape, ""));
    assert!(!app.session.tool_value_box_open());
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num1, "1"));
    assert!(jobs.run_all() > 0);

    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "1");
    assert_eq!(objects(&app), before);
}

/// A Paste with no text on the clipboard types nothing, pastes no objects and says so.
#[test]
fn a_paste_with_no_text_says_so() {
    let (mut app, ctx) = with_clipboard("");
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num3, "3"));
    let before = objects(&app);
    step(&mut app, &ctx, chord(Key::V));
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "3");
    assert_eq!(app.ui.status, "The clipboard holds no text to paste");
    assert_eq!(objects(&app), before);
}

/// Edit › Paste and Paste Without Formatting from the menu type in the open box and paste no objects.
#[test]
fn the_edit_menu_s_paste_types_in_the_open_box() {
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    let (mut app, ctx) = with_clipboard("25");
    place_first_point(&mut app, &ctx);
    let menu = |id: &str| Fired::new(craft::keymap::CommandRef::new(id), FireSource::Menu, FirePhase::Press, 0.0);
    let before = objects(&app);
    crate::shortcuts::run_fired(&mut app, &ctx, &menu("edit.paste"));
    assert_eq!(shown(&mut app).unwrap()[0].text, "25");
    crate::shortcuts::run_fired(&mut app, &ctx, &menu("edit.pasteWithoutFormatting"));
    assert_eq!(shown(&mut app).unwrap()[0].text, "2525");
    assert_eq!(objects(&app), before);
}

/// Picking Edit Paste delivers the command before the menu's popup has left the previous pass.
#[test]
fn paste_fired_while_the_edit_menu_is_open_reaches_the_value_box() {
    for command in ["edit.paste", "edit.pasteWithoutFormatting"] {
        let (mut app, ctx) = with_clipboard("50 mm\n7");
        place_first_point(&mut app, &ctx);
        let before = objects(&app);
        click_edit_menu(&mut app, &ctx);
        assert!(craft::ui::menu::bar::is_open(&ctx), "the Edit menu is open");
        assert!(keys_on_canvas(&app, &ctx), "the menu was opened from the canvas");
        assert!(app.dialog_has_keys(), "the menu's popup still has the keys");
        let fired = Fired::new(craft::keymap::CommandRef::new(command), FireSource::Menu, FirePhase::Press, 0.0);
        crate::shortcuts::run_fired(&mut app, &ctx, &fired);
        assert_eq!(objects(&app), before, "{command} must not paste artwork");
        assert_eq!(shown(&mut app).expect("the box is still open")[0].text, "50mm", "{command}");
        click_edit_menu(&mut app, &ctx);
        step(&mut app, &ctx, key(Key::Enter, ""));
        let r = circle(&app).expect("Enter draws the circle");
        assert!((r.width() - Unit::Millimeters.to_pt(50.0)).abs() < 1e-6, "{command}: {r:?}");
        assert_eq!(objects(&app), before + 1);
    }
}

/// A real dialog or another popup must still keep menu Paste out of the value box.
#[test]
fn paste_fired_with_an_unrelated_layer_open_leaves_the_value_box_alone() {
    for layer in ["preferences", "context menu"] {
        let (mut app, ctx) = with_clipboard("25");
        place_first_point(&mut app, &ctx);
        step(&mut app, &ctx, key(Key::Num3, "3"));
        if layer == "preferences" {
            app.run("edit.preferences", json!({})).unwrap();
        } else {
            let at = app.canvas_view().unwrap().to_screen(Point::new(200.0, 150.0));
            let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
            step(&mut app, &ctx, vec![Event::PointerMoved(at), button(true)]);
            step(&mut app, &ctx, vec![button(false)]);
        }
        step(&mut app, &ctx, vec![]);
        step(&mut app, &ctx, vec![]);
        assert!(app.dialog_has_keys(), "{layer} is open");
        assert!(!craft::ui::menu::bar::is_open(&ctx), "{layer} is not the menu bar");
        assert!(app.session.tool_value_box_open(), "{layer} leaves the box open");
        let fired = Fired::new(craft::keymap::CommandRef::new("edit.paste"), FireSource::Menu, FirePhase::Press, 0.0);
        assert!(!paste_command(&mut app, &ctx, &fired), "{layer} owns the keys");
        for command in ["select.all", "edit.copy", "edit.cut"] {
            let fired = Fired::new(craft::keymap::CommandRef::new(command), FireSource::Menu, FirePhase::Press, 0.0);
            assert!(!edit_command(&mut app, &ctx, &fired), "{layer} owns {command}");
        }
        assert_eq!(shown(&mut app).expect("the box is still open")[0].text, "3", "{layer}");
    }
}
/// A command from the bar must leave the value box alone while a separate popup remains beneath the bar.
#[test]
fn paste_fired_with_the_edit_menu_above_another_popup_leaves_the_box_alone() {
    use craft::ui::contract::{Bind, ShowContainer as _};
    use craft::ui::display::Text;
    use craft::ui::popover::Popover;

    let (mut app, ctx) = with_clipboard("25");
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num3, "3"));
    click_edit_menu(&mut app, &ctx);
    assert!(craft::ui::menu::bar::is_open(&ctx));
    let menu = craft::ui::runtime::overlay::open_popups(&ctx)
        .iter()
        .find(|(id, _, _)| craft::ui::menu::bar::owns_popup(&ctx, *id))
        .expect("Edit menu is open")
        .0;
    crate::testing::part_frame(
        &mut app,
        &ctx,
        egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600., 850.))), ..Default::default() },
        |app, ui| {
            app.tick(ui.ctx());
            Popover::new("Independent options", Bind::given(true)).at_point(pos2(500., 300.)).show(ui, |ui, _| {
                Text::new("Other popup").show(ui);
            });
            app.ui(ui);
            craft::ui::runtime::overlay::raise(&ctx, menu);
        },
    );
    let popups = craft::ui::runtime::overlay::open_popups(&ctx);
    assert!(popups.iter().any(|(id, _, _)| *id == menu), "Edit menu remains open");
    assert!(popups.iter().any(|(id, _, _)| !craft::ui::menu::bar::owns_popup(&ctx, *id)));
    assert_eq!(craft::ui::runtime::overlay::top(&ctx), Some(menu));
    let fired = Fired::new(craft::keymap::CommandRef::new("edit.paste"), FireSource::Menu, FirePhase::Press, 0.0);
    assert!(!paste_command(&mut app, &ctx, &fired));
    for command in ["select.all", "edit.copy", "edit.cut"] {
        let fired = Fired::new(craft::keymap::CommandRef::new(command), FireSource::Menu, FirePhase::Press, 0.0);
        assert!(!edit_command(&mut app, &ctx, &fired), "another popup owns {command}");
    }
    assert_eq!(shown(&mut app).expect("the box is still open")[0].text, "3");
}

/// An automation client's `ui.menu.invoke` of Paste and Paste Without Formatting with no params types in the open box
/// as the menu items do; with params, and from `engine.execute`, they paste objects.
#[test]
fn an_automation_menu_paste_types_in_the_open_box() {
    let (mut app, ctx) = with_clipboard("25");
    place_first_point(&mut app, &ctx);
    let before = objects(&app);
    for (command, expected) in [("edit.paste", "25"), ("edit.pasteWithoutFormatting", "2525")] {
        let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": command}));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["result"]["handledBy"], "valueBox", "{r}");
        assert_eq!(shown(&mut app).unwrap()[0].text, expected);
    }
    assert_eq!(objects(&app), before, "nothing is pasted on the artboard");
    let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.paste", "params": {"dx": 5, "dy": 5}}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(r["result"]["handledBy"].is_null(), "{r}");
    let pasted = objects(&app);
    assert!(pasted > before, "Paste with params pastes objects");
    let r = crate::testing::control_reply(&mut app, "engine.execute", json!({"command": "edit.paste"}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(objects(&app) > pasted, "engine.execute pastes objects");
}

/// An automation client's menu Paste with no text on the clipboard fails, leaves the value alone and pastes no objects.
#[test]
fn an_automation_menu_paste_with_no_text_fails() {
    let (mut app, ctx) = with_clipboard("");
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num3, "3"));
    let before = objects(&app);
    let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.paste"}));
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"], "The clipboard holds no text to paste", "{r}");
    assert_eq!(shown(&mut app).unwrap()[0].text, "3");
    assert_eq!(objects(&app), before);

    // Text the value takes none of fails too.
    let (mut app, ctx) = with_clipboard("#");
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num3, "3"));
    let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.paste"}));
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"], "The value box took none of the pasted text", "{r}");
    assert_eq!(shown(&mut app).unwrap()[0].text, "3");
}

/// A menu's Paste while an earlier keyboard paste's read is still running cancels that read and says so, so the read
/// cannot type after the menu's text; from the Edit menu and from an automation client alike.
#[test]
fn a_menu_paste_cancels_an_unfinished_keyboard_paste() {
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    for automation in [false, true] {
        let (mut app, ctx) = with_clipboard("2");
        place_first_point(&mut app, &ctx);
        let jobs = std::sync::Arc::new(craft::host::ManualJobs::new());
        craft::host::Host::builder(craft::host::AppInfo { id: "vectorcraft", name: "VectorCraft", version: env!("CARGO_PKG_VERSION") })
            .jobs(jobs.clone())
            .install(&ctx);
        let before = objects(&app);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0))),
            time: Some(10.0),
            events: chord(Key::V),
            ..Default::default()
        };
        crate::sysclip::remember_shortcut_offer(&ctx, 10.0, |_| Some(Box::new(|_| Ok(Some(Flavor::text("1"))))));
        crate::testing::app_frame(&mut app, &ctx, raw);
        crate::sysclip::clear_shortcut_offers(&ctx);
        assert!(shown(&mut app).unwrap().iter().all(|c| !c.typed), "the keyboard paste is still being read");
        if automation {
            let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.paste"}));
            assert_eq!(r["result"]["handledBy"], "valueBox", "{r}");
        } else {
            let menu = Fired::new(craft::keymap::CommandRef::new("edit.paste"), FireSource::Menu, FirePhase::Press, 0.0);
            crate::shortcuts::run_fired(&mut app, &ctx, &menu);
        }
        assert_eq!(shown(&mut app).unwrap()[0].text, "2");
        assert_eq!(app.ui.status, "The paste was canceled before the clipboard could be read");
        assert!(jobs.run_all() > 0, "the canceled read still ran");
        step(&mut app, &ctx, vec![]);
        assert_eq!(shown(&mut app).unwrap()[0].text, "2", "automation {automation}");
        assert_eq!(objects(&app), before);
    }
}

/// A numeric text field in Properties keeps Paste while a drawing tool's value box is open.
#[test]
fn paste_fired_with_a_properties_text_field_focused_leaves_the_value_box_alone() {
    use egui::accesskit::Role;

    let (mut app, ctx) = with_clipboard("25");
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num3, "3"));
    let out = step(&mut app, &ctx, vec![]);
    let nodes = out.platform_output.accesskit_update.expect("the window's accessible controls").nodes;
    let field = nodes
        .iter()
        .find(|(_, n)| matches!(n.role(), Role::TextInput | Role::SpinButton) && n.label() == Some("Keyboard Increment"))
        .and_then(|(_, n)| n.bounds())
        .expect("the Properties panel's Keyboard Increment field");
    let at = pos2(((field.x0 + field.x1) / 2.0) as f32, ((field.y0 + field.y1) / 2.0) as f32);
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    for events in [vec![Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![], vec![]] {
        step(&mut app, &ctx, events);
    }
    assert!(WindowHost::of(&ctx).typing(), "the Properties field has the keys");
    assert!(!app.dialog_has_keys(), "the field is in the docked panel");
    assert!(app.session.tool_value_box_open(), "the drawing box remains open");
    let fired = Fired::new(craft::keymap::CommandRef::new("edit.paste"), FireSource::Menu, FirePhase::Press, 0.0);
    assert!(!paste_command(&mut app, &ctx, &fired), "the Properties field keeps Paste");
    click_edit_menu(&mut app, &ctx);
    assert!(craft::ui::menu::bar::is_open(&ctx), "the Edit menu is open");
    assert!(!keys_on_canvas(&app, &ctx), "the menu was opened from the Properties field");
    assert!(!paste_command(&mut app, &ctx, &fired), "the menu's Paste still does not belong to the value box");
    assert_eq!(shown(&mut app).expect("the box is still open")[0].text, "3");
}

/// Automation invoking the same menu row while Edit is open also types in the canvas value box.
#[test]
fn automation_menu_paste_with_the_edit_menu_open_reaches_the_value_box() {
    let (mut app, ctx) = with_clipboard("25");
    place_first_point(&mut app, &ctx);
    let before = objects(&app);
    click_edit_menu(&mut app, &ctx);
    assert!(craft::ui::menu::bar::is_open(&ctx), "the Edit menu is open");
    let reply = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.paste"}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["result"]["handledBy"], "valueBox", "{reply}");
    assert_eq!(shown(&mut app).expect("the box is still open")[0].text, "25");
    assert_eq!(objects(&app), before);
}

/// While a panel control that takes no text has the keys, Paste from its key or from an automation client types nothing
/// in the open box: the canvas does not have the keys.
#[test]
fn paste_leaves_the_box_alone_while_a_panel_control_has_the_keys() {
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    for automation in [false, true] {
        let (mut app, ctx) = with_clipboard("25");
        place_first_point(&mut app, &ctx);
        step(&mut app, &ctx, key(Key::Num3, "3"));
        ctx.memory_mut(|m| m.request_focus(egui::Id::unique("a panel's button")));
        if automation {
            let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.paste"}));
            assert!(r["result"]["handledBy"].is_null(), "{r}");
        } else {
            let pressed = Fired::new(craft::keymap::CommandRef::new("edit.paste"), FireSource::Key, FirePhase::Press, 0.0);
            crate::shortcuts::run_fired(&mut app, &ctx, &pressed);
        }
        let typed = shown(&mut app).map(|cells| cells[0].text.clone());
        assert!(typed.as_deref().is_none_or(|text| text == "3"), "automation {automation}: {typed:?}");
    }
}

/// A picture or file the host read from a paste pastes nothing while the box is open, as a text field takes none;
/// Paste in Place still pastes it.
#[test]
fn a_host_paste_of_art_pastes_nothing_while_the_box_is_open() {
    let (mut app, ctx) = with_clipboard("");
    let svg = vectorcraft_engine::cmd::clipboard::Flavour {
        mime: vectorcraft_engine::cmd::clipboard::SVG,
        data: br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="5" height="5"/></svg>"#.to_vec(),
    };
    let closed = VectorcraftApp::paste_origin(&ctx);
    assert!(!closed.value_box);
    place_first_point(&mut app, &ctx);
    let open = VectorcraftApp::paste_origin(&ctx);
    assert!(open.value_box);
    let before = objects(&app);
    app.paste_from_host(&ctx, svg.clone(), Modifiers::COMMAND, open);
    assert_eq!(objects(&app), before);
    assert_eq!(app.ui.status, "The clipboard holds no text to paste");
    // A paste that came before the pass that opened the box, read once the box has the keys, pastes no art either.
    app.status("");
    app.paste_from_host(&ctx, svg.clone(), Modifiers::COMMAND, closed);
    assert_eq!(objects(&app), before);
    assert_eq!(app.ui.status, "The clipboard holds no text to paste");
    // Paste in Place is not a text paste: it pastes the art with the box open, as its key does.
    app.paste_from_host(&ctx, svg.clone(), Modifiers { shift: true, ..Modifiers::COMMAND }, open);
    assert!(objects(&app) > before, "Paste in Place pastes the art");
    let before = objects(&app);
    step(&mut app, &ctx, key(Key::Escape, ""));
    step(&mut app, &ctx, key(Key::Escape, ""));
    let closed = VectorcraftApp::paste_origin(&ctx);
    assert!(!closed.value_box);
    app.paste_from_host(&ctx, svg, Modifiers::COMMAND, closed);
    assert!(objects(&app) > before, "the box closed, the art is pasted");
}

/// A paste the host is still reading when Enter closes the box goes where the keys were when it came: it pastes no art.
#[test]
fn a_host_paste_read_after_the_box_closed_still_pastes_no_art() {
    let (mut app, ctx) = with_clipboard("");
    let svg = vectorcraft_engine::cmd::clipboard::Flavour {
        mime: vectorcraft_engine::cmd::clipboard::SVG,
        data: br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="5" height="5"/></svg>"#.to_vec(),
    };
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num3, "3"));
    // The page's paste event comes while the box has the keys, and its file is read after Enter.
    let origin = VectorcraftApp::paste_origin(&ctx);
    step(&mut app, &ctx, key(Key::Enter, ""));
    assert!(circle(&app).is_some(), "Enter draws the circle");
    let before = objects(&app);
    app.paste_from_host(&ctx, svg, Modifiers::COMMAND, origin);
    assert_eq!(objects(&app), before, "the late read pastes no art");
    assert_eq!(app.ui.status, "The clipboard holds no text to paste");
}

/// While the Home screen covers the document, the open box does not have the keys: Paste from its key or the Edit menu and
/// typed digits leave its value alone, also once the document shows again, and an automation client's menu Paste pastes
/// objects instead.
#[test]
fn the_home_screen_keeps_pastes_and_keys_out_of_the_open_box() {
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    for source in ["key", "menu", "automation", "digit"] {
        let (mut app, ctx) = with_clipboard("25");
        place_first_point(&mut app, &ctx);
        step(&mut app, &ctx, key(Key::Num3, "3"));
        let before = objects(&app);
        app.run("app.home", json!({})).unwrap();
        step(&mut app, &ctx, vec![]);
        assert!(crate::menus::home_covers_document(&app));
        match source {
            "automation" => {
                // A client's command acts on the covered document, and its edit shows the document again.
                let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.paste"}));
                assert!(r["result"]["handledBy"].is_null(), "{r}");
                assert!(objects(&app) > before && app.ui.home.is_none(), "{r}");
                continue;
            }
            "digit" => drop(step(&mut app, &ctx, key(Key::Num7, "7"))),
            _ => {
                let from = if source == "key" { FireSource::Key } else { FireSource::Menu };
                let fired = Fired::new(craft::keymap::CommandRef::new("edit.paste"), from, FirePhase::Press, 0.0);
                crate::shortcuts::run_fired(&mut app, &ctx, &fired);
            }
        }
        assert!(app.session.tool_value_box_open(), "{source}: the Home screen leaves the box open");
        assert!(!VectorcraftApp::paste_origin(&ctx).value_box, "{source}");
        assert_eq!(objects(&app), before, "{source}");
        app.ui.home = None;
        step(&mut app, &ctx, vec![]);
        step(&mut app, &ctx, vec![]);
        assert_eq!(shown(&mut app).unwrap()[0].text, "3", "{source}");
    }
}

/// A digit that comes in the same frame as the click that closes the Home screen stays out of the open box under it.
#[test]
fn a_digit_in_the_frame_that_closes_the_home_screen_stays_out_of_the_box() {
    let (mut app, ctx) = first_point();
    step(&mut app, &ctx, key(Key::Num3, "3"));
    app.run("app.home", json!({})).unwrap();
    let out = step(&mut app, &ctx, vec![]);
    let nodes = &out.platform_output.accesskit_update.as_ref().unwrap().nodes;
    let home = nodes.iter().find_map(|(_, n)| n.bounds().filter(|_| n.label() == Some("Home"))).expect("the title bar's Home");
    let at = pos2(((home.x0 + home.x1) / 2.0) as f32, ((home.y0 + home.y1) / 2.0) as f32);
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    step(&mut app, &ctx, vec![Event::PointerMoved(at)]);
    step(&mut app, &ctx, vec![button(true)]);
    assert!(crate::menus::home_covers_document(&app), "the press leaves the Home screen up");
    let mut events = key(Key::Num7, "7");
    events.push(button(false));
    step(&mut app, &ctx, events);
    assert!(app.ui.home.is_none(), "the click shows the document");
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "3");
    step(&mut app, &ctx, key(Key::Num5, "5"));
    assert_eq!(shown(&mut app).unwrap()[0].text, "35", "the box has the keys again");
}

/// The access tree has the box as a group named with its values, and a typed change is announced; a move of the
/// pointer is not.
#[test]
fn a_screen_reader_hears_typed_values_and_not_the_pointer() {
    let (mut app, ctx) = first_point();
    let said = |out: &egui::FullOutput, text: &str| {
        let nodes = out.platform_output.accesskit_update.as_ref().map_or(&[][..], |u| &u.nodes[..]);
        nodes.iter().any(|(_, n)| [n.label(), n.value()].into_iter().flatten().any(|s| s.contains(text)))
    };
    let out = step(&mut app, &ctx, key(Key::Num8, "8"));
    assert!(said(&out, "Diameter 8"), "the group names the value");
    let inputs: Vec<_> = out.platform_output.accesskit_update.as_ref().unwrap().nodes.iter().filter(|(_, n)| n.label() == Some("Diameter")).collect();
    let [(_, size)] = inputs[..] else { panic!("one node for the size: {inputs:?}") };
    assert_eq!((size.role(), size.value()), (egui::accesskit::Role::TextInput, Some("8")));
    assert!(size.description().is_some(), "the value typing goes to says so");
    let before = app.canvas.value_said.clone();
    assert_eq!(before, Some(("Diameter", Some("8".into()), false, false)));
    let view = app.canvas_view().unwrap();
    step(&mut app, &ctx, vec![Event::PointerMoved(view.to_screen(Point::new(150.0, 120.0)))]);
    assert_eq!(app.canvas.value_said, before);
    // Select All selects the typed value, and the screen reader hears that the next character replaces it.
    let out = step(&mut app, &ctx, chord(Key::A));
    assert!(said(&out, "Diameter 8, selected"), "Select All is announced");
    assert_eq!(app.canvas.value_said, Some(("Diameter", Some("8".into()), false, true)));
}

/// The text of each copy the frames' outputs ask the platform to make.
fn copied(outs: &[egui::FullOutput]) -> Vec<String> {
    outs.iter()
        .flat_map(|out| &out.platform_output.commands)
        .filter_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// The ids of the selected objects.
fn selected(app: &VectorcraftApp) -> Vec<vectorcraft_doc::NodeId> {
    app.session.active().unwrap().selection.objects.clone()
}

/// [`with_clipboard`] with a second rectangle, not the copied one, selected, the first point placed and `typed` typed
/// in the box.
fn typed_with_art_selected(typed: &[(Key, &str)]) -> (VectorcraftApp, egui::Context) {
    let (mut app, ctx) = with_clipboard("");
    let id = app.session.execute("shape.rectangle", &json!({"x": 300, "y": 200, "width": 30, "height": 30})).unwrap()["id"].clone();
    place_first_point(&mut app, &ctx);
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    for (k, text) in typed {
        step(&mut app, &ctx, key(*k, text));
    }
    step(&mut app, &ctx, vec![]);
    assert!(app.session.tool_value_box_open() && !selected(&app).is_empty(), "the box is open with art selected");
    (app, ctx)
}

/// Cmd+A with the box open selects the typed value, so a digit typed after it in the same frame replaces it; the
/// selected art stays selected and nothing else is selected.
#[test]
fn select_all_in_the_box_selects_its_value_and_not_the_art() {
    let (mut app, ctx) = typed_with_art_selected(&[(Key::Num3, "3"), (Key::Num0, "0")]);
    let art = selected(&app);
    step(&mut app, &ctx, [chord(Key::A), key(Key::Num5, "5")].concat());
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "5");
    assert_eq!(selected(&app), art, "the document's Select All did not run");
}

/// Copy with the box open puts the active value's text on the clipboard; Cut does too and empties it, and Enter in the
/// same frame then draws the circle the pointer sizes. The art stays, and the app's own clipboard keeps the earlier copy.
#[test]
fn copy_and_cut_in_the_box_copy_its_value_and_leave_the_art() {
    let (mut app, ctx) = typed_with_art_selected(&[(Key::Num3, "3"), (Key::Num0, "0")]);
    let before = objects(&app);
    let clipboard = app.session.clipboard.clone();
    let outs = [step(&mut app, &ctx, vec![Event::Copy]), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["30"]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "30", "Copy leaves the value");
    let outs = [step(&mut app, &ctx, [vec![Event::Cut], key(Key::Enter, "")].concat()), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["30"]);
    assert_eq!(objects(&app), before + 1, "the rectangle stays and the circle is drawn");
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - 40.0).abs() < 1e-6, "Cut emptied the value, so the pointer sized it: {r:?}");
    assert_eq!(app.session.clipboard, clipboard, "the document's Copy and Cut did not run");
}

/// A press of `key` with Cmd held and the clipboard `event` sent with it, as the desktop and the web send a Copy or Cut
/// chord.
fn clip_chord(key: Key, event: Event) -> Vec<Event> {
    let [press, release] = <[Event; 2]>::try_from(chord(key)).unwrap();
    vec![Event::ModifiersChanged(Modifiers::COMMAND), press, event, release, Event::ModifiersChanged(Modifiers::NONE)]
}

/// [`clip_chord`] with the clipboard event sent before the press.
fn clip_chord_event_first(key: Key, event: Event) -> Vec<Event> {
    let mut events = clip_chord(key, event);
    events.swap(1, 2);
    events
}

/// With nothing typed, Copy and Cut take the value the pointer gives and leave it. Cut of a typed angle empties that value
/// only: the typed diameter stays.
#[test]
fn copy_and_cut_take_the_active_value_as_the_box_shows_it() {
    let (mut app, ctx) = typed_with_art_selected(&[]);
    let pointer = shown(&mut app).unwrap();
    let outs = [step(&mut app, &ctx, vec![Event::Copy]), step(&mut app, &ctx, vec![Event::Cut]), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), [pointer[0].text.clone(), pointer[0].text.clone()]);
    assert_eq!(shown(&mut app), Some(pointer), "nothing typed to empty");

    step(&mut app, &ctx, key(Key::Num3, "3"));
    step(&mut app, &ctx, [key(Key::Tab, ""), key(Key::Num4, "4"), key(Key::Num5, "5")].concat());
    let outs = [step(&mut app, &ctx, vec![Event::Cut]), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["45"]);
    let cells = shown(&mut app).unwrap();
    assert_eq!((cells[0].text.as_str(), cells[0].typed, cells[1].typed), ("3", true, false));
}

/// A Paste in the frame of a Cut types the value just cut, not the text the clipboard held before the frame. A Paste in
/// a later frame types what the clipboard holds then.
#[test]
fn a_paste_after_a_cut_in_one_frame_types_the_cut_value() {
    let (mut app, ctx) = with_clipboard("5");
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, [key(Key::Num3, "3"), key(Key::Num0, "0")].concat());
    step(&mut app, &ctx, [clip_chord(Key::X, Event::Cut), clip_chord(Key::V, Event::Paste("5".into()))].concat());
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "30");
    step(&mut app, &ctx, vec![Event::Paste("5".into())]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "305");
}

/// A Copy key and the Copy event sent with it are one copy, two Copy chords in one frame are two, also when the platform
/// sends only the press of one and only the event of the other, and a Cut key with its Cut event, in either order,
/// empties the value once: a second Cut would copy the value the pointer gives.
#[test]
fn a_chord_and_its_clipboard_event_are_one_edit() {
    let (mut app, ctx) = typed_with_art_selected(&[(Key::Num7, "7")]);
    let outs = [step(&mut app, &ctx, clip_chord(Key::C, Event::Copy)), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["7"]);
    let twice = [clip_chord(Key::C, Event::Copy), clip_chord_event_first(Key::C, Event::Copy)].concat();
    let outs = [step(&mut app, &ctx, twice), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["7", "7"]);
    let outs = [step(&mut app, &ctx, [chord(Key::C), key(Key::Num8, "8"), vec![Event::Copy]].concat()), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["7", "78"]);
    let outs = [step(&mut app, &ctx, clip_chord_event_first(Key::X, Event::Cut)), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["78"]);
    assert!(!shown(&mut app).unwrap()[0].typed);
}

/// With the box open and nothing selected, Select › All, Edit › Copy and Edit › Cut are on and act on the value; once the
/// box closes, Copy and Cut are off again.
#[test]
fn the_menus_act_on_the_open_box() {
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    let (mut app, ctx) = with_clipboard("");
    let off = |app: &VectorcraftApp, id: &str| !crate::menus::enabled(app, id);
    assert!(off(&app, "edit.copy") && off(&app, "edit.cut"), "nothing to copy");
    place_first_point(&mut app, &ctx);
    step(&mut app, &ctx, key(Key::Num4, "4"));
    // The rows' cache key reads the box, so a click that opens it or Escape that closes it brings the rows up to date.
    assert_eq!(menu_key(&app), (true, true));
    for id in ["select.all", "edit.copy", "edit.cut"] {
        assert!(!off(&app, id), "{id} acts on the box");
    }
    let menu = |id: &str| Fired::new(craft::keymap::CommandRef::new(id), FireSource::Menu, FirePhase::Press, 0.0);
    crate::shortcuts::run_fired(&mut app, &ctx, &menu("select.all"));
    assert!(shown(&mut app).unwrap()[0].selected, "Select All selected the typed 4");
    crate::shortcuts::run_fired(&mut app, &ctx, &menu("edit.copy"));
    crate::shortcuts::run_fired(&mut app, &ctx, &menu("edit.cut"));
    let outs = [step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["4", "4"]);
    assert!(!shown(&mut app).unwrap()[0].typed, "Cut emptied the value");
    assert!(selected(&app).is_empty(), "the document's Select All did not run");
    step(&mut app, &ctx, key(Key::Escape, ""));
    step(&mut app, &ctx, vec![]);
    assert_eq!(menu_key(&app), (false, false));
    assert!(off(&app, "edit.copy") && off(&app, "edit.cut"), "the box closed");
}

/// A delivered menu edit runs while the bar's popup still owns the last pass, but must edit the drawing value.
#[test]
fn edits_fired_with_the_menu_open_act_on_the_value_box() {
    for (title, command) in [("Select", "select.all"), ("Edit", "edit.copy"), ("Edit", "edit.cut")] {
        let (mut app, ctx) = typed_with_art_selected(&[(Key::Num3, "3"), (Key::Num2, "2")]);
        let art = selected(&app);
        let before = objects(&app);
        let revision = app.session.active().unwrap().revision;
        click_menu(&mut app, &ctx, title);
        assert!(craft::ui::menu::bar::is_open(&ctx));
        assert!(keys_on_canvas(&app, &ctx));
        assert!(app.dialog_has_keys(), "the menu's popup remains in the last pass");
        let fired = Fired::new(craft::keymap::CommandRef::new(command), FireSource::Menu, FirePhase::Press, 0.0);
        crate::shortcuts::run_fired(&mut app, &ctx, &fired);
        assert_eq!(objects(&app), before, "{command} must not edit the artwork");
        assert_eq!(selected(&app), art, "{command} must preserve the selection");
        assert_eq!(app.session.active().unwrap().revision, revision, "{command} must not create an undo step");
        let value = shown(&mut app).expect("the box is still open");
        if command == "select.all" {
            assert!(value[0].selected, "the typed 32 is selected");
        } else {
            assert_eq!(value[0].typed, command == "edit.copy");
            assert_eq!(copied(&[step(&mut app, &ctx, vec![])]), ["32"]);
        }
    }
}

/// With no art selected, opening the Edit menu must keep Copy and Cut available for the value.
#[test]
fn the_open_menu_edit_rows_work_without_selected_art() {
    for (command, name) in [("edit.copy", "Copy"), ("edit.cut", "Cut")] {
        let (mut app, ctx) = with_clipboard("");
        place_first_point(&mut app, &ctx);
        step(&mut app, &ctx, key(Key::Num3, "3"));
        assert!(selected(&app).is_empty());
        let before = objects(&app);
        click_edit_menu(&mut app, &ctx);
        assert!(craft::ui::menu::bar::is_open(&ctx));
        assert!(!had_keys(&ctx), "the menu, not the canvas, has the keyboard");
        assert!(crate::menus::enabled(&app, command), "{name} can edit the shown value");
        let out = step(&mut app, &ctx, vec![]);
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let row = nodes.iter().find(|(_, node)| node.role() == egui::accesskit::Role::MenuItem && node.label() == Some(name)).unwrap();
        assert!(!row.1.is_disabled(), "{name} is enabled in the actual menu");
        let bounds = row.1.bounds().unwrap();
        let at = pos2(((bounds.x0 + bounds.x1) / 2.0) as f32, ((bounds.y0 + bounds.y1) / 2.0) as f32);
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let mut outs = Vec::new();
        for events in [vec![Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![], vec![]] {
            outs.push(step(&mut app, &ctx, events));
        }
        assert_eq!(copied(&outs), ["3"]);
        assert_eq!(shown(&mut app).expect("the box is still open")[0].typed, command == "edit.copy");
        assert_eq!(objects(&app), before);
        assert!(selected(&app).is_empty());
    }
}
/// Desktop automation invoking an edit from the open menu uses the same value-box ownership rule.
#[test]
fn automation_edits_with_the_menu_open_act_on_the_value_box() {
    for (title, command) in [("Select", "select.all"), ("Edit", "edit.copy"), ("Edit", "edit.cut")] {
        let (mut app, ctx) = typed_with_art_selected(&[(Key::Num3, "3"), (Key::Num2, "2")]);
        let art = selected(&app);
        let before = objects(&app);
        click_menu(&mut app, &ctx, title);
        assert!(craft::ui::menu::bar::is_open(&ctx));
        let reply = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": command}));
        assert_eq!(reply["result"]["handledBy"], "valueBox", "{command}: {reply}");
        assert_eq!(objects(&app), before);
        assert_eq!(selected(&app), art);
    }
}
/// With measurement labels off and nothing typed the box shows no value, so Edit › Cut acts on the selected art; once a
/// value is typed the box shows it and takes Cut, and the Cut after that, with the value emptied, cuts the art.
#[test]
fn cut_with_no_value_shown_cuts_the_art() {
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    let (mut app, ctx) = typed_with_art_selected(&[]);
    app.session.prefs.measurement_labels = false;
    step(&mut app, &ctx, vec![]);
    assert!(app.session.tool_value_box_open() && shown(&mut app).is_none());
    assert_eq!(menu_key(&app), (true, false));
    let before = objects(&app);
    step(&mut app, &ctx, key(Key::Num2, "2"));
    assert_eq!(menu_key(&app), (true, true));
    let cut = Fired::new(craft::keymap::CommandRef::new("edit.cut"), FireSource::Menu, FirePhase::Press, 0.0);
    crate::shortcuts::run_fired(&mut app, &ctx, &cut);
    let outs = [step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["2"]);
    assert_eq!(objects(&app), before, "the box shows the typed 2 and takes Cut");
    assert!(app.session.tool_value_box_open() && shown(&mut app).is_none(), "Cut emptied the 2");
    crate::shortcuts::run_fired(&mut app, &ctx, &cut);
    step(&mut app, &ctx, vec![]);
    assert_eq!(objects(&app), before - 1, "the document's Cut ran");
}

/// A Cut key pressed while the box shows no value does not take the digit typed after it in the same frame. As other
/// shortcuts between the tool's clicks, it runs no document command either.
#[test]
fn a_cut_key_with_no_value_shown_leaves_the_digit_typed_after_it() {
    let (mut app, ctx) = typed_with_art_selected(&[]);
    app.session.prefs.measurement_labels = false;
    step(&mut app, &ctx, vec![]);
    let before = objects(&app);
    let outs = [step(&mut app, &ctx, [chord(Key::X), key(Key::Num7, "7")].concat()), step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), Vec::<String>::new());
    assert_eq!(shown(&mut app).unwrap()[0].text, "7");
    assert_eq!(objects(&app), before);
}

/// An automation client's `ui.menu.invoke` of Select All, Copy and Cut with no params acts on the open box. With params, or
/// while a panel control has the keys, it acts on the document.
#[test]
fn an_automation_menu_edit_acts_on_the_open_box() {
    let (mut app, ctx) = typed_with_art_selected(&[(Key::Num9, "9")]);
    let art = selected(&app);
    let clipboard = app.session.clipboard.clone();
    let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.copy", "params": {"art": false}}));
    assert_eq!((&r["ok"], r["result"]["handledBy"].is_null()), (&json!(true), true), "{r}");
    assert_ne!(app.session.clipboard, clipboard, "the selected art was copied");
    let requests = [json!({"command": "select.all"}), json!({"command": "edit.copy", "params": null}), json!({"command": "edit.cut", "params": {}})];
    for request in requests {
        let command = &request["command"];
        let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", request.clone());
        assert_eq!(r["result"]["handledBy"], "valueBox", "{command}: {r}");
    }
    let outs = [step(&mut app, &ctx, vec![])];
    assert_eq!(copied(&outs), ["9", "9"]);
    assert!(!shown(&mut app).unwrap()[0].typed);
    assert_eq!(selected(&app), art);

    ctx.memory_mut(|m| m.request_focus(egui::Id::unique("a panel's button")));
    let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "select.all"}));
    assert!(r["result"]["handledBy"].is_null(), "{r}");
    assert_eq!(selected(&app).len(), objects(&app), "the document's Select All ran");
}
