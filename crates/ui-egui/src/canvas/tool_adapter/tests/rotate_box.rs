//! B during a Rotate drag, through the whole window: it reaches the drag as the canvas's own key, so it chooses no
//! tool, and it switches what the drag turns once for each press.

use craft::ui::runtime::windows::WindowHost;
use craft_geom::Point;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, ViewportId};
use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_tools::distort::perspective::{PerspectiveGrid, Plane};

use crate::panel_docking::native_tests::Harness;

const NONE: Modifiers = Modifiers::NONE;

fn button(pos: Pos2, pressed: bool, modifiers: Modifiers) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers }
}

fn key(key: Key, pressed: bool, repeat: bool, modifiers: Modifiers) -> Event {
    Event::Key { key, physical_key: Some(key), pressed, repeat, modifiers }
}

/// B going down for the first time. A held key's repeats can come without the repeat mark too.
fn b_down() -> Event {
    key(Key::B, true, false, NONE)
}

fn b_up() -> Event {
    key(Key::B, false, false, NONE)
}

/// The character B, which some keyboards send without a key press.
fn typed_b() -> Event {
    Event::Text("b".into())
}

fn escape() -> Vec<Event> {
    vec![key(Key::Escape, true, false, NONE), key(Key::Escape, false, false, NONE)]
}

/// What a frame's accessibility tree says of the drag, politely.
fn announced(out: &egui::FullOutput) -> Vec<String> {
    use egui::accesskit::{Live, Role};
    let nodes = out.platform_output.accesskit_update.iter().flat_map(|update| &update.nodes);
    let polite = nodes.filter(|(_, node)| node.role() == Role::Status && node.live() == Some(Live::Polite));
    polite.filter_map(|(_, node)| node.label()).filter(|label| label.starts_with("Turning ")).map(str::to_owned).collect()
}

/// A selected rectangle with the Rotate tool, in the main window or a floating one.
struct Rig {
    h: Harness,
    window: ViewportId,
    id: NodeId,
    /// Where a drag that turns the rectangle starts and where it goes, on the screen.
    start: Pos2,
    end: Pos2,
}

impl Rig {
    fn new() -> Self {
        Self::in_window(|_| ViewportId::ROOT)
    }

    fn in_window(window: impl FnOnce(&mut Harness) -> ViewportId) -> Self {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut h = Harness::new();
        h.ctx().enable_accesskit();
        let id = h.app.run("shape.rectangle", json!({"x": 140, "y": 110, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap();
        let window = window(&mut h);
        h.app.select_tool("rotate");
        h.events_in(window, vec![]);
        h.events_in(window, vec![]);
        let view = h.app.canvas_view().unwrap();
        let (start, end) = (view.to_screen(Point::new(220.0, 130.0)), view.to_screen(Point::new(190.0, 200.0)));
        Self { h, window, id: NodeId(id), start, end }
    }

    fn send(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.h.events_in(self.window, events)
    }

    /// Runs frames until the live region has let go of what it said, which it keeps for a moment.
    fn announcements_pass(&mut self) {
        for _ in 0..12 {
            self.send(vec![]);
        }
    }

    /// Presses and drags with `modifiers`, and leaves the button down.
    fn drag(&mut self, modifiers: Modifiers) {
        let (start, end) = (self.start, self.end);
        self.send(vec![Event::ModifiersChanged(modifiers), Event::PointerMoved(start), button(start, true, modifiers)]);
        self.send(vec![Event::PointerMoved(end)]);
    }

    fn release(&mut self, modifiers: Modifiers) {
        let end = self.end;
        self.send(vec![button(end, false, modifiers)]);
    }

    fn tool(&self) -> &str {
        self.h.app.session.tool_id()
    }

    /// The bounds of the rectangle and the angle of its bounding box.
    fn art(&self) -> (craft_geom::Rect, f64) {
        let doc = &self.h.app.session.doc().unwrap().doc;
        let node = doc.node(self.id).unwrap();
        (node.geometric_bounds().unwrap(), node.bbox_angle)
    }

    fn objects(&self) -> usize {
        self.h.app.session.doc().unwrap().doc.layers[0].children().unwrap().len()
    }

    /// The names of the undo steps after the rectangle's.
    fn undo_steps(&self) -> Vec<String> {
        self.h.app.session.doc().unwrap().history.undo.iter().skip(1).map(|step| step.label.clone()).collect()
    }

    fn hint(&self) -> String {
        crate::chrome::bar_segments(&self.h.app, &self.h.ctx()).into_iter().map(|(text, _)| text).collect()
    }

    /// Whether the Help Bar says that B turns only the bounding box, before a drag or during it.
    fn hint_offers_the_box(&self) -> bool {
        self.hint().contains(" to turn only the bounding box")
    }
}

/// B leaves the art as it was and turns its bounding box, and B again turns the art by the same angle. The Help Bar and
/// the announcements follow.
#[test]
fn b_switches_the_drag_between_the_art_and_its_bounding_box() {
    let mut rig = Rig::new();
    let (bounds, angle) = rig.art();
    rig.drag(NONE);
    let turned = rig.art();
    assert_ne!(turned.0, bounds, "a drag turns the art");
    assert!(rig.hint().contains(" to turn a copy"), "{}", rig.hint());

    let out = rig.send(vec![b_down(), b_up()]);
    assert_eq!((rig.tool(), rig.art().0), ("rotate", bounds));
    assert!((rig.art().1 - angle).abs() > 1.0, "the box turned: {}", rig.art().1);
    assert_eq!(announced(&out), ["Turning only the bounding box"]);
    assert!(rig.hint().contains(" to turn the artwork again") && !rig.hint().contains(" to turn a copy"), "{}", rig.hint());

    rig.announcements_pass();
    let out = rig.send(vec![b_down(), b_up()]);
    assert_eq!(rig.art(), turned);
    assert_eq!(announced(&out), ["Turning the artwork"]);
}

/// A keyboard that sends only the character switches the drag too.
#[test]
fn text_only_b_switches_the_drag_to_the_bounding_box() {
    let mut rig = Rig::new();
    let (bounds, angle) = rig.art();
    rig.drag(NONE);
    assert_ne!(rig.art().0, bounds);

    rig.send(vec![typed_b()]);
    let (boxed_bounds, boxed_angle) = rig.art();
    assert_eq!((rig.tool(), boxed_bounds), ("rotate", bounds));
    assert!((boxed_angle - angle).abs() > 1.0);

    rig.send(vec![typed_b(), typed_b()]);
    assert_eq!(rig.art(), (boxed_bounds, boxed_angle), "typed twice in one frame");
}

/// Before the first move a Rotate press takes the number keys of the perspective grid's planes as well as B.
#[test]
fn rotate_press_keeps_the_plane_keys_and_b() {
    let mut rig = Rig::new();
    rig.h.app.run("perspective.grid.show", json!({"visible": true})).unwrap();
    let start = rig.start;
    rig.send(vec![Event::PointerMoved(start), button(start, true, NONE)]);
    rig.send(vec![key(Key::Num3, true, false, NONE), key(Key::Num3, false, false, NONE)]);
    let grid = PerspectiveGrid::current(&rig.h.app.session.active().unwrap().doc);
    assert_eq!(grid.plane, Plane::Right);
    rig.send(vec![b_down(), b_up()]);
    rig.send(vec![]);
    assert_eq!(rig.tool(), "rotate");
}

/// With Real-time Drawing off the document stays as it is until the release, which turns only the box and is undone in
/// one step.
#[test]
fn a_box_only_drag_without_real_time_drawing_commits_the_box() {
    let mut rig = Rig::new();
    rig.h.app.session.prefs.real_time_drawing = false;
    let before = rig.art();
    rig.drag(NONE);
    rig.send(vec![b_down(), b_up()]);
    assert_eq!(rig.art(), before);
    rig.release(NONE);
    let after = rig.art();
    assert_eq!(after.0, before.0);
    assert!((after.1 - before.1).abs() > 1.0, "{after:?}");
    assert_eq!(rig.undo_steps(), ["Rotate Bounding Box"]);
    rig.h.app.run("edit.undo", json!({})).unwrap();
    assert_eq!(rig.art(), before);
}

/// A held B switches once, whether its repeats are marked or not. The key that types B counts, wherever it is on the
/// keyboard, and with Shift too.
#[test]
fn b_switches_once_for_each_press_of_the_key_that_types_it() {
    let mut rig = Rig::new();
    let (bounds, _) = rig.art();
    rig.drag(NONE);
    let turned = rig.art();
    rig.send(vec![b_down()]);
    let boxed = rig.art();
    assert_eq!(boxed.0, bounds);
    for repeat in [true, false] {
        rig.send(vec![key(Key::B, true, repeat, NONE)]);
        assert_eq!(rig.art(), boxed, "a repeat marked {repeat}");
    }
    rig.send(vec![b_up()]);
    rig.send(vec![b_down(), b_up()]);
    assert_eq!(rig.art(), turned, "the next press");

    rig.send(vec![b_down(), b_up(), b_down(), b_up()]);
    assert_eq!(rig.art(), turned, "two presses in one frame");

    // Another layout: B's place types X, and N's place types B.
    let placed = |key, place, pressed| Event::Key { key, physical_key: Some(place), pressed, repeat: false, modifiers: NONE };
    rig.send(vec![placed(Key::X, Key::B, true), placed(Key::X, Key::B, false)]);
    assert_eq!(rig.art(), turned);
    rig.send(vec![placed(Key::B, Key::N, true), placed(Key::B, Key::N, false)]);
    assert_eq!(rig.art(), boxed);

    // Shift goes down while B is held, all in one frame: the repeat with Shift does not switch back.
    let shift = Modifiers::SHIFT;
    rig.send(vec![key(Key::B, true, false, shift), key(Key::B, false, false, shift)]);
    assert_ne!(rig.art().0, bounds, "Shift+B switches back to the art");
    rig.send(vec![b_down(), key(Key::B, true, false, shift)]);
    assert_eq!(rig.art().0, bounds);
}

/// Escape gives back the art and its box, records nothing and announces nothing.
#[test]
fn escape_cancels_a_box_only_drag() {
    let mut rig = Rig::new();
    let before = rig.art();
    rig.drag(NONE);
    rig.send(vec![b_down(), b_up()]);
    assert_ne!(rig.art(), before);
    rig.announcements_pass();
    let out = rig.send(escape());
    assert_eq!(rig.art(), before);
    assert!(announced(&out).is_empty());
    rig.release(NONE);
    assert_eq!((rig.art(), rig.undo_steps()), (before, vec![]));
}

/// Alt copies the art only: with the box alone turning, the copy goes and the release records one undo step. The next
/// drag turns the art.
#[test]
fn a_box_only_drag_with_alt_makes_no_copy_and_one_undo_step() {
    let mut rig = Rig::new();
    let (bounds, _) = rig.art();
    rig.drag(Modifiers::ALT);
    assert_eq!(rig.objects(), 2, "an Alt drag turns a copy");
    rig.send(vec![key(Key::B, true, false, Modifiers::ALT), key(Key::B, false, false, Modifiers::ALT)]);
    let boxed = rig.art();
    assert_eq!((rig.objects(), boxed.0), (1, bounds));
    rig.release(Modifiers::ALT);
    assert_eq!((rig.objects(), rig.art()), (1, boxed));
    assert_eq!(rig.undo_steps(), ["Rotate Bounding Box"]);

    rig.drag(NONE);
    assert_ne!(rig.art().0, bounds);
}

/// B from the N key applies to the drag. With Temporary Tool Keys off, repeats after the drag
/// leave the chosen tool alone. A fresh B press chooses the Paintbrush.
#[test]
fn b_chooses_the_paintbrush_only_outside_the_drag() {
    let mut rig = Rig::new();
    rig.h.app.session.prefs.hold_tool_keys = false;
    let (bounds, angle) = rig.art();
    let (start, end) = (rig.start, rig.end);
    let b = |pressed, repeat| Event::Key { key: Key::B, physical_key: Some(Key::N), pressed, repeat, modifiers: NONE };
    rig.send(vec![Event::PointerMoved(start), button(start, true, NONE)]);
    rig.send(vec![b(true, false)]);
    assert_eq!(rig.tool(), "rotate");
    rig.send(vec![Event::PointerMoved(end)]);
    assert_eq!(rig.art().0, bounds);
    assert!((rig.art().1 - angle).abs() > 1.0);
    rig.release(NONE);
    for repeat in [true, false] {
        rig.send(vec![b(true, repeat)]);
        rig.send(vec![]);
        assert_eq!(rig.tool(), "rotate", "a repeat marked {repeat}");
        // A click in between changes nothing about the key.
        rig.send(vec![Event::PointerMoved(start), button(start, true, NONE)]);
        rig.send(vec![button(start, false, NONE)]);
        // The next click comes too late for a double-click, which opens the Rotate dialog.
        rig.h.frames(12);
        assert!(!rig.h.app.any_dialog_open(), "a click after a repeat marked {repeat} opens no dialog");
    }
    rig.send(vec![key(Key::V, true, false, NONE), key(Key::V, false, false, NONE)]);
    assert_eq!(rig.tool(), "selection");
    rig.send(vec![b(true, false)]);
    rig.send(vec![]);
    assert_eq!(rig.tool(), "selection");
    rig.send(vec![b(false, false)]);
    rig.send(vec![b(true, false), b(false, false)]);
    rig.send(vec![]);
    assert_eq!(rig.tool(), "paintbrush");
}

/// A drag of the reference point turns nothing: B is taken and the hint does not offer it.
#[test]
fn b_does_nothing_while_the_reference_point_is_dragged() {
    let mut rig = Rig::new();
    let before = rig.art();
    let view = rig.h.app.canvas_view().unwrap();
    (rig.start, rig.end) = (view.to_screen(Point::new(180.0, 130.0)), view.to_screen(Point::new(200.0, 150.0)));
    assert!(rig.hint_offers_the_box(), "{}", rig.hint());
    rig.drag(NONE);
    assert!(!rig.hint_offers_the_box(), "{}", rig.hint());
    rig.send(vec![b_down(), b_up()]);
    assert!(rig.h.app.session.tool_busy());
    assert_eq!((rig.tool(), rig.art()), ("rotate", before));
    assert!(!rig.hint().contains(" to turn a copy") && !rig.hint().contains(" to turn the artwork again"), "{}", rig.hint());
    assert!(!rig.hint_offers_the_box(), "{}", rig.hint());
    rig.release(NONE);
    assert!(rig.hint_offers_the_box(), "{}", rig.hint());
}

/// The Help Bar offers B while objects turn, and not while a layer or a ruler guide does, which have no box of their own.
#[test]
fn the_hint_offers_b_only_while_a_drag_has_a_box() {
    let offered = |select: fn(&mut Harness)| {
        let mut rig = Rig::new();
        select(&mut rig.h);
        rig.drag(NONE);
        assert!(rig.h.app.session.tool_busy(), "the drag runs");
        (rig.tool().to_owned(), rig.hint_offers_the_box())
    };
    let rotate = || "rotate".to_owned();
    assert_eq!(offered(|_| {}), (rotate(), true), "an object");
    let layer = |h: &mut Harness| {
        let layer = h.app.session.doc().unwrap().doc.layers[0].id;
        h.app.session.active_mut().unwrap().selection.set([layer]);
    };
    assert_eq!(offered(layer), (rotate(), false), "a layer");
    let guide = |h: &mut Harness| {
        h.app.run("guide.add", json!({"vertical": true, "pos": 100})).unwrap();
        h.app.run("guide.select", json!({"indexes": [0]})).unwrap();
    };
    assert_eq!(offered(guide), (rotate(), false), "a ruler guide");
}

/// A document window of its own takes B the same way.
#[test]
fn b_switches_the_drag_in_a_floating_document_window() {
    if !WindowHost::of(&Harness::new().ctx()).viewports_available() {
        // test-lint: allow early-return Wayland lacks separate OS viewports
        return;
    }
    let mut rig = Rig::in_window(Harness::float_document);
    rig.h.app.session.prefs.hold_tool_keys = false;
    let (bounds, angle) = rig.art();
    rig.drag(NONE);
    let turned = rig.art();
    assert_ne!(turned.0, bounds);
    rig.send(vec![b_down()]);
    let boxed = rig.art();
    assert_eq!((rig.tool(), boxed.0), ("rotate", bounds));
    assert!((boxed.1 - angle).abs() > 1.0);
    rig.send(vec![key(Key::B, true, true, NONE)]);
    assert_eq!(rig.art(), boxed);
    rig.send(vec![b_up()]);
    rig.send(vec![b_down(), b_up()]);
    assert_eq!(rig.art(), turned);
    rig.send(vec![b_down()]);
    rig.release(NONE);
    rig.send(vec![key(Key::B, true, true, NONE)]);
    rig.send(vec![]);
    assert_eq!(rig.tool(), "rotate");
    rig.send(vec![b_up()]);
    assert_eq!(rig.art(), boxed);
    assert_eq!(rig.undo_steps(), ["Rotate Bounding Box"]);
}

/// A frame can hold B and the release of the button: B counts when it came first, and chooses no tool when it came
/// after. A B with no key press counts from its character, and one with a key press counts once.
#[test]
fn b_before_the_release_in_one_frame_still_switches() {
    let end_with = |events: fn(Event) -> Vec<Event>| {
        let mut rig = Rig::new();
        rig.h.app.session.prefs.hold_tool_keys = false;
        rig.drag(NONE);
        let turned = rig.art();
        let up = button(rig.end, false, NONE);
        rig.send(events(up));
        rig.send(vec![]);
        assert_eq!(rig.tool(), "rotate");
        (rig.art() == turned, rig.undo_steps())
    };
    let the_box = || (false, vec!["Rotate Bounding Box".to_owned()]);
    let the_art = || (true, vec!["Rotate".to_owned()]);
    assert_eq!(end_with(|up| vec![b_down(), b_up(), up]), the_box());
    assert_eq!(end_with(|up| vec![up, b_down(), b_up()]), the_art());

    assert_eq!(end_with(|up| vec![typed_b(), up]), the_box(), "typed before the release");
    assert_eq!(end_with(|up| vec![up, typed_b()]), the_art(), "typed after the release");
    assert_eq!(end_with(|up| vec![typed_b(), typed_b(), up]), the_art(), "typed twice");
    assert_eq!(end_with(|up| vec![b_down(), typed_b(), b_up(), up]), the_box(), "a key press and its character");
    assert_eq!(end_with(|up| vec![typed_b(), b_down(), b_up(), up]), the_box(), "a character that comes before its key press");
}

/// On a layout where another key types B with Alt, a repeat of that key in the frame of the release switches nothing.
#[test]
fn a_held_key_that_types_b_does_not_switch_at_the_release() {
    let mut rig = Rig::new();
    let (bounds, angle) = rig.art();
    let j = |repeat| key(Key::J, true, repeat, Modifiers::ALT);
    rig.drag(Modifiers::ALT);
    rig.send(vec![j(false), typed_b()]);
    let boxed = rig.art();
    assert_eq!((rig.objects(), boxed.0), (1, bounds));
    assert!((boxed.1 - angle).abs() > 1.0, "the box turned: {}", boxed.1);

    let up = button(rig.end, false, Modifiers::ALT);
    rig.send(vec![j(true), typed_b(), up]);
    assert_eq!((rig.objects(), rig.art()), (1, boxed));
    assert_eq!(rig.undo_steps(), ["Rotate Bounding Box"]);
}
