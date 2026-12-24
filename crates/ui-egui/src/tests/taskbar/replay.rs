//! The Contextual Task Bar's members run only when something they show changed: idle frames and a pan replay them, and
//! each kind of value they show brings them back.

use super::*;
use crate::canvas::task_bar::members::runs;
use crate::i18n::LangExt as _;

/// What the bar shows: its rect, its text and its other shapes.
#[derive(Debug, PartialEq)]
struct Drawn {
    bar: Rect,
    texts: Vec<(String, Rect)>,
    shapes: Vec<String>,
}

/// What one frame draws of the bar, with no input.
fn drawn(rig: &mut Rig) -> Drawn {
    rig.run_fired();
    let shapes = rig.fx.frame_shapes();
    let bar = rig.fx.by_label(tl!("Contextual Task Bar")).expect("the bar shows").rect;
    let texts = rig.fx.texts().iter().filter(|t| bar.contains_rect(t.rect)).map(|t| (t.text.clone(), t.rect)).collect();
    let inside = |shape: &&egui::Shape| {
        let rect = shape.visual_bounding_rect();
        rect.is_positive() && bar.contains_rect(rect)
    };
    Drawn { bar, texts, shapes: shapes.iter().filter(inside).map(|shape| format!("{shape:?}")).collect() }
}

/// What the bar draws with its members run in every pass.
fn drawn_afresh(rig: &mut Rig) -> Drawn {
    runs::run_in_every_pass(true);
    rig.settle();
    let shown = drawn(rig);
    runs::run_in_every_pass(false);
    rig.settle();
    shown
}

/// How often the members have run once the bar is at rest: the frame after the one that ran them for a change measures
/// them once more.
fn runs_at_rest(rig: &mut Rig) -> u64 {
    rig.settle();
    rig.fx.idle(2);
    let runs = runs::total();
    assert!(runs > 0, "the members have run");
    runs
}

fn rectangle(app: &mut VectorcraftApp, x: f64) -> u64 {
    id(app.run("shape.rectangle", json!({"x": x, "y": 80, "width": 80, "height": 60})).unwrap())
}

/// An app with one selection of each kind the bar has members for.
fn selections() -> Vec<(&'static str, VectorcraftApp)> {
    let with = |setup: fn(&mut VectorcraftApp)| {
        let mut app = app();
        app.run("tool.select", json!({"tool": "selection"})).unwrap();
        setup(&mut app);
        app
    };
    vec![
        ("type", with(|app| _ = type_with_a_size_list(app))),
        ("a rectangle", with(|app| _ = rectangle(app, 60.0))),
        (
            "two rectangles",
            with(|app| {
                let ids = [rectangle(app, 60.0), rectangle(app, 200.0)];
                select(app, &ids);
            }),
        ),
        (
            "a path under the Smooth tool",
            with(|app| {
                let path = json!({"d": "M 60 80 L 100 120 L 160 90 L 220 140"});
                let path = id(app.run("path.create", path).unwrap());
                select(app, &[path]);
                app.run("tool.select", json!({"tool": "smooth"})).unwrap();
            }),
        ),
    ]
}

/// Shows `app`'s canvas `size` large.
fn on_canvas_of<R>(app: &mut VectorcraftApp, size: Vec2, f: impl FnOnce(&mut Rig) -> R) -> R {
    driven(
        app,
        size,
        |app, ui| {
            canvas::show(app, ui);
        },
        f,
    )
}

/// Over 10 idle frames and 10 frames of a pan no member of the bar runs, and the bar moves with the art.
#[test]
fn idle_frames_and_a_pan_replay_the_bar() {
    for (case, mut app) in selections() {
        on_canvas_of(&mut app, vec2(1600.0, 700.0), |rig| {
            rig.settle();
            // The art is in the middle, where the bar has room to move sideways.
            rig.app().view_mut().unwrap().center = Point::new(100.0, 100.0);
            let at_rest = runs_at_rest(rig);
            rig.fx.idle(10);
            assert_eq!(runs::total() - at_rest, 0, "{case}: runs over 10 idle frames");
            let mut bar = rig.fx.by_label(BAR).expect("the bar shows").rect;
            for step in 1..=10 {
                {
                    let mut app = rig.app();
                    let view = app.view_mut().unwrap();
                    view.center.x += 4.0 / view.zoom;
                    view.center.y -= 3.0 / view.zoom;
                }
                rig.fx.frame(vec![]);
                let moved = rig.fx.by_label(BAR).expect("the bar shows").rect;
                let by = moved.min - bar.min;
                assert!((by - vec2(-4.0, 3.0)).length() < 1.01, "{case}: pan step {step} moves the bar by {by:?}");
                assert!((moved.size() - bar.size()).length() < 0.01, "{case}: pan step {step} keeps the bar's size");
                bar = moved;
            }
            assert_eq!(runs::total() - at_rest, 0, "{case}: runs over 10 frames of a pan");
            let panned = drawn(rig);
            assert_eq!(panned, drawn_afresh(rig), "{case}: the moved bar draws what it draws with its members run");
        });
    }
}

/// On canvases from wide to too narrow for one line, the bar takes the lines it needs, More Options stays beside
/// them, and the replayed members are where a run puts them.
#[test]
fn the_members_wrap_on_a_narrow_canvas() {
    let lines = [[1, 2, 3, 4], [1, 1, 2, 2], [1, 1, 1, 2], [1, 1, 1, 1]];
    for ((case, mut app), lines) in selections().into_iter().zip(lines) {
        for (width, lines) in [1000.0, 620.0, 520.0, 400.0].into_iter().zip(lines) {
            on_canvas_of(&mut app, vec2(width, 600.0), |rig| {
                rig.settle();
                let shown = drawn(rig);
                assert_eq!(shown, drawn_afresh(rig), "{case} on a canvas {width} wide");
                assert_eq!((shown.bar.height() / 34.0).round(), lines as f32, "{case} on a canvas {width} wide: {:?}", shown.bar);
                assert!(shown.bar.width() <= width, "{case} on a canvas {width} wide: {:?}", shown.bar);
                let more = rig.target("More Options").expect("More Options shows").rect;
                assert!(
                    shown.bar.contains_rect(more) && (more.center().y - shown.bar.center().y).abs() <= 1.0,
                    "{case} on a canvas {width} wide: {more:?}"
                );
            });
        }
    }
}

/// Each value the bar shows changes what it draws in the next frames, with the pointer and the keyboard elsewhere.
#[test]
fn every_value_the_bar_shows_brings_its_members_back() {
    type Change = fn(&mut VectorcraftApp);
    fn run(app: &mut VectorcraftApp, command: &str, params: serde_json::Value) {
        app.run(command, params).unwrap_or_else(|e| panic!("{command}: {e}"));
    }
    let of_a_path: [(&str, Change); 1] =
        [("the Smooth tool's Fidelity", |app| run(app, "tool.setOption", json!({"tool": "smooth", "values": {"fidelity": 7.5}})))];
    let of_type: [(&str, Change); 8] = [
        ("the size", |app| run(app, "text.setStyle", json!({"size": 31}))),
        ("sizes that differ", |app| {
            let text = app.session.active().unwrap().selection.objects[0].0;
            run(app, "text.setRangeStyle", json!({"id": text, "start": 0, "end": 2, "size": 31}));
        }),
        ("the font family", |app| run(app, "text.setStyle", json!({"font": "JetBrains Mono"}))),
        ("the fill", |app| run(app, "paint.setFill", json!({"color": "#d01010"}))),
        ("the stroke", |app| run(app, "paint.setStroke", json!({"color": "#1010d0"}))),
        ("the type unit", |app| run(app, "prefs.set", json!({"key": "unitsType", "value": "millimeters"}))),
        ("an action turned off", |app| run(app, "window.taskBar.actions", json!({"action": "createOutlines", "visible": false}))),
        ("a chip turned off", |app| run(app, "window.taskBar.actions", json!({"action": "stroke", "visible": false}))),
    ];
    let of_shapes: [(&str, Change); 4] = [
        ("chips that open a palette", |app| run(app, "prefs.set", json!({"key": "taskBarPaintPopover", "value": true}))),
        ("fills that differ", |app| {
            let first = app.session.active().unwrap().selection.objects[0].0;
            run(app, "paint.setFill", json!({"ids": [first], "color": "#d01010"}));
        }),
        ("a gradient", |app| {
            let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
            run(app, "paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}}));
        }),
        ("the document's color mode", |app| {
            run(app, "paint.setFill", json!({"color": "#00ff00"}));
            run(app, "file.documentColorMode", json!({"mode": "cmyk", "convert": false}));
        }),
    ];
    let cases = of_type.into_iter().map(|c| (0, c)).chain(of_shapes.into_iter().map(|c| (2, c))).chain(of_a_path.into_iter().map(|c| (3, c)));
    for (selection, (what, change)) in cases {
        let (_, mut app) = selections().swap_remove(selection);
        on_canvas(&mut app, |rig| {
            rig.settle();
            let before = drawn(rig);
            change(&mut rig.app());
            rig.settle();
            let after = drawn(rig);
            assert_ne!((&before.texts, &before.shapes), (&after.texts, &after.shapes), "{what}: the bar draws the change");
            assert_eq!(after, drawn_afresh(rig), "{what}: the bar draws what it draws with its members run");
        });
    }
}

/// The Free Transform tool's mode and Constrain and the Dimension tool's kind, changed elsewhere, change what the bar
/// draws.
#[test]
fn a_tools_options_bring_its_members_back() {
    let cases = [
        ("freeTransform", "constrain", json!(false), json!(true)),
        ("freeTransform", "mode", json!("free"), json!("distort")),
        ("dimension", "mode", json!("linear"), json!("radial")),
    ];
    for (tool, key, before, after) in cases {
        let (_, mut app) = selections().swap_remove(1);
        app.run("tool.select", json!({ "tool": tool })).unwrap();
        app.run("tool.setOption", json!({ "key": key, "value": before })).unwrap();
        on_canvas(&mut app, |rig| {
            rig.settle();
            let old = drawn(rig);
            rig.app().run("tool.setOption", json!({ "key": key, "value": after })).unwrap();
            // A button's on state fades in on the clock, for longer than `settle` runs. The second settle draws the end of
            // the fade, so that the frame compared below replays it.
            rig.settle();
            rig.fx.advance(1.0);
            rig.settle();
            let new = drawn(rig);
            assert_ne!((&old.texts, &old.shapes), (&new.texts, &new.shapes), "{tool} {key}: the bar draws the change");
            assert_eq!(new, drawn_afresh(rig), "{tool} {key}: the bar draws what it draws with its members run");
        });
    }
}

/// A paint whose chip is turned off in Bar Actions runs no member when it changes.
#[test]
fn a_paint_without_its_chip_replays_the_members() {
    let (_, mut app) = selections().swap_remove(0);
    for chip in ["fill", "stroke"] {
        app.run("window.taskBar.actions", json!({"action": chip, "visible": false})).unwrap();
    }
    on_canvas(&mut app, |rig| {
        let paint = |rig: &mut Rig, fill: &str, stroke: &str| {
            rig.app().run("paint.setFill", json!({"color": fill})).unwrap();
            rig.app().run("paint.setStroke", json!({"color": stroke})).unwrap();
        };
        rig.settle();
        // The first edit has the bar measure its members again, which it keeps for what they show.
        paint(rig, "#10d010", "#d0d010");
        let at_rest = runs_at_rest(rig);
        paint(rig, "#d01010", "#1010d0");
        rig.settle();
        assert_eq!(runs::total() - at_rest, 0, "runs after both paints changed");
    });
}

/// A zoom and a changed opacity, which the bar does not show, run no member.
#[test]
fn a_zoom_and_an_opacity_replay_the_members() {
    for (case, mut app) in selections() {
        on_canvas_of(&mut app, vec2(1600.0, 700.0), |rig| {
            rig.settle();
            rig.app().view_mut().unwrap().center = Point::new(100.0, 100.0);
            let at_rest = runs_at_rest(rig);
            let before = drawn(rig);
            for _ in 0..10 {
                rig.app().view_mut().unwrap().zoom *= 1.05;
                rig.fx.frame(vec![]);
            }
            assert_eq!(runs::total() - at_rest, 0, "{case}: runs over 10 frames of a zoom");
            rig.settle();
            let zoomed = drawn(rig);
            assert_ne!(zoomed.bar.min, before.bar.min, "{case}: the bar follows the zoom");
            for opacity in [80, 60, 40] {
                rig.app().run("transparency.set", json!({"opacity": opacity})).unwrap();
                rig.settle();
            }
            assert_eq!(runs::total() - at_rest, 0, "{case}: runs over three opacities");
            let shown = drawn(rig);
            assert_eq!(shown, drawn_afresh(rig), "{case}: the bar draws what it draws with its members run");
        });
    }
}

/// The Lock button takes the key set in Keyboard Shortcuts into its name, and locks the isolated group's selected members
/// once isolation mode starts with the same objects selected.
#[test]
fn the_lock_button_follows_its_key_and_isolation() {
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let ids = [rectangle(&mut app, 60.0), rectangle(&mut app, 200.0)];
    select(&mut app, &ids);
    let group = id(app.run("object.group", json!({})).unwrap());
    select(&mut app, &ids);
    on_canvas(&mut app, |rig| {
        rig.settle();
        assert!(rig.target("Lock").is_none(), "the button names Lock's key");
        rig.app().run("shortcuts.set", json!({"id": "object.lock", "shortcut": ""})).unwrap();
        assert!(rig.target("Lock").is_some(), "with no key the button is named Lock alone");
        rig.app().run("object.isolate", json!({"id": group})).unwrap();
        select(&mut rig.app(), &ids);
        rig.settle();
        let isolated = drawn(rig);
        assert_eq!(isolated, drawn_afresh(rig), "the bar draws what it draws with its members run");
        let at_rest = runs_at_rest(rig);
        rig.fx.idle(10);
        assert_eq!(runs::total() - at_rest, 0, "runs over 10 idle frames in isolation mode");
        rig.click("Lock");
        let app = rig.app();
        let locked = |id: u64| app.session.active().unwrap().doc.node(NodeId(id)).unwrap().locked;
        assert_eq!((ids.map(locked), locked(group)), ([true; 2], false), "the members are locked and their group is not");
    });
}

/// Undo puts back the size the bar shows.
#[test]
fn undo_brings_the_members_back() {
    let mut app = app();
    type_with_a_size_list(&mut app);
    on_canvas(&mut app, |rig| {
        rig.settle();
        rig.app().run("text.setStyle", json!({"size": 31})).unwrap();
        assert!(rig.has_text("31 pt"), "the new size");
        rig.app().run("edit.undo", json!({})).unwrap();
        assert!(rig.has_text("20 pt"), "the size undo put back");
    });
}

/// The Shape Properties popover follows a pan and shows a change made outside it while it is open; once it closes, the
/// bar replays again.
#[test]
fn an_open_shape_popover_stays_live() {
    let mut app = app();
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    let rect = rectangle(&mut app, 60.0);
    select(&mut app, &[rect]);
    on_canvas(&mut app, |rig| {
        rig.click("Shape Properties");
        let heading = rig.painted("Rectangle Properties:");
        assert_eq!(heading.len(), 1, "the popover is open");
        // The pointer leaves the bar and the popover.
        rig.fx.frame(vec![egui::Event::PointerMoved(Pos2::new(900.0, 650.0))]);
        rig.settle();
        rig.app().run("object.setLiveShape", json!({"rectangleAngle": 30})).unwrap();
        assert!(rig.has_text("30°"), "the open popover shows the new angle");
        rig.app().view_mut().unwrap().center.x += 20.0;
        rig.settle();
        let moved = rig.painted("Rectangle Properties:");
        assert_eq!(moved.len(), 1, "the popover stays open over a pan");
        rig.click("Shape Properties");
        rig.settle();
        assert!(rig.painted("Rectangle Properties:").is_empty(), "a second click closes the popover");
        rig.fx.frame(vec![egui::Event::PointerMoved(Pos2::new(900.0, 650.0))]);
        // The popover fades out on the clock.
        rig.fx.advance(1.0);
        let closed = runs_at_rest(rig);
        rig.fx.idle(10);
        assert_eq!(runs::total() - closed, 0, "the bar replays once the popover has closed");
    });
}

/// With Task Bar Fill and Stroke Popovers on, an open palette follows a pan with its chip and the chip shows a paint
/// changed outside it. Before the palette opens and once it closes, the bar replays.
#[test]
fn an_open_palette_stays_live() {
    let (_, mut app) = selections().swap_remove(2);
    app.run("prefs.set", json!({"key": "taskBarPaintPopover", "value": true})).unwrap();
    on_canvas_of(&mut app, vec2(1600.0, 900.0), |rig| {
        rig.settle();
        rig.app().view_mut().unwrap().center = Point::new(180.0, 100.0);
        let at_rest = runs_at_rest(rig);
        rig.fx.idle(10);
        assert_eq!(runs::total() - at_rest, 0, "the bar replays before the palette opens");
        rig.click("Fill");
        assert!(rig.app().ui.paint_popover.is_some(), "the palette is open");
        // The pointer leaves the bar and the palette.
        rig.fx.frame(vec![egui::Event::PointerMoved(Pos2::new(1590.0, 890.0))]);
        let place = |rig: &mut Rig| rig.target("Color Mixer (Shift-click the chip)").expect("the palette shows").rect.min;
        let (palette, chip) = (place(rig), rig.target("Fill").expect("the chip shows").rect.min);
        {
            let mut app = rig.app();
            let view = app.view_mut().unwrap();
            view.center.x += 24.0 / view.zoom;
        }
        let (palette, chip) = (place(rig) - palette, rig.target("Fill").expect("the chip shows").rect.min - chip);
        assert!((chip - vec2(-24.0, 0.0)).length() < 1.01, "the chip moves with the art by {chip:?}");
        assert!((palette - chip).length() < 1.01, "the palette moves with its chip by {palette:?}");
        assert!(rig.target("Red, #ed1c24").is_some(), "the palette lists the document's swatches");
        rig.app().run("swatch.edit", json!({"name": "Red", "newName": "Signal"})).unwrap();
        rig.settle();
        assert!(rig.target("Signal, #ed1c24").is_some(), "the open palette shows a swatch renamed outside it");
        let running = runs::total();
        rig.fx.idle(10);
        assert!(runs::total() - running >= 10, "the members run in each of 10 frames with the palette open");
        let before = drawn(rig);
        rig.app().run("paint.setFill", json!({"color": "#d01010"})).unwrap();
        rig.settle();
        let painted = drawn(rig);
        assert_ne!(before.shapes, painted.shapes, "the chip shows the new fill");
        assert!(rig.app().ui.paint_popover.is_some(), "the palette stays open");
        rig.click("Fill");
        assert!(rig.app().ui.paint_popover.is_none(), "a second click closes the palette");
        rig.fx.frame(vec![egui::Event::PointerMoved(Pos2::new(1590.0, 890.0))]);
        // The palette and the chip's hover fade out on the clock.
        rig.fx.advance(1.0);
        let closed = runs_at_rest(rig);
        rig.fx.idle(10);
        assert_eq!(runs::total() - closed, 0, "the bar replays once the palette has closed");
        assert!(rig.target("Color Mixer (Shift-click the chip)").is_none(), "the replayed bar shows no palette");
    });
}

/// A size being typed into the field stays over a pan and resizes the type it was typed for. When other type of the
/// same size is selected before Enter, that type keeps its size.
#[test]
fn a_size_being_typed_stays_with_its_type() {
    for other_selected in [false, true] {
        let mut app = app();
        let other = type_with_a_size_list(&mut app);
        let typed = type_with_a_size_list(&mut app);
        on_canvas(&mut app, |rig| {
            let field = rig.painted("20 pt").into_iter().next().expect("the size field").center();
            rig.fx.click_at(field);
            rig.fx.key(Key::A, Modifiers::COMMAND);
            rig.fx.type_text("33");
            rig.app().view_mut().unwrap().center.x += 12.0;
            rig.fx.frame(vec![]);
            assert!(rig.fx.texts().iter().any(|t| t.text == "33"), "the typed size stays over a pan");
            if other_selected {
                select(&mut rig.app(), &[other]);
                rig.fx.frame(vec![]);
            }
            rig.fx.key(Key::Enter, Modifiers::NONE);
            rig.settle();
            assert_eq!(sizes(&rig.app(), typed), [("Hello".to_string(), 33.0)], "other selected: {other_selected}");
            assert_eq!(sizes(&rig.app(), other), [("Hello".to_string(), 20.0)], "the other type keeps its size");
        });
    }
}

/// In another interface language the buttons and the fields' names change. It runs in a process of its own
/// ([`crate::testing::in_own_process`]): the interface language is the whole process's.
#[test]
fn the_interface_language_brings_the_members_back() {
    if !crate::testing::in_own_process("tests::taskbar::replay::the_interface_language_brings_the_members_back") {
        return;
    }
    let (_, mut app) = selections().swap_remove(0);
    on_canvas(&mut app, |rig| {
        rig.settle();
        assert!(rig.target("Font Family").is_some(), "the English name");
        crate::i18n::set_current(crate::i18n::Lang::from_code("de").expect("de registered"));
        let shown = drawn(rig);
        assert_eq!(shown.texts, drawn_afresh(rig).texts, "the bar is in the new language");
        assert!(rig.target(tl!("Font Family")).is_some(), "the family picker's new name");
        assert!(rig.target("Font Family").is_none(), "the English name is gone");
    });
}
