//! One typed character lays the edited type object out once: the Type tool's overlays and the
//! canvas's frame read the layout the edit made, and draw what laying the object out again draws.
//! Each test runs in a process of its own: the shared layout and the font database's generation
//! belong to the whole process.

use std::sync::{Mutex, MutexGuard};

use craft_geom::Affine;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId, NodeKind, TextObject};
use vectorcraft_engine::{Session, ViewInfo};
use vectorcraft_render::{RenderOptions, Renderer};
use vectorcraft_testkit::in_own_process;
use vectorcraft_text::FontDb;
use vectorcraft_text::test_fonts::{drop_kept_layouts, layouts_on_this_thread};
use vectorcraft_tools::{Mods, Overlay, ToolKey};

const WIDTH: u32 = 500;
const HEIGHT: u32 = 400;

/// Taken by each test: the shared layout belongs to the whole process.
static PROCESS: Mutex<()> = Mutex::new(());

fn process() -> MutexGuard<'static, ()> {
    PROCESS.lock().unwrap_or_else(|e| e.into_inner())
}

fn view() -> ViewInfo {
    ViewInfo::default()
}

/// What one typed character laid out: in the edit, in the canvas's frame and in the Type tool's
/// overlays and IME caret, in the order the canvas runs them.
#[derive(Debug, PartialEq, Eq)]
struct Layouts {
    edit: u64,
    frame: u64,
    tool: u64,
}

const ONE: Layouts = Layouts { edit: 1, frame: 0, tool: 0 };

/// A document whose type is edited with the Type tool, and the canvas that shows it.
struct Canvas {
    session: Session,
    renderer: Renderer,
    id: NodeId,
}

impl Canvas {
    /// Type made by `text.create` from `params`, with the caret at byte `caret`, shown once.
    fn editing(params: &Value, caret: usize) -> Self {
        let mut session = Session::new();
        session.add_document(Document::new(f64::from(WIDTH), f64::from(HEIGHT)), None);
        let id = session.execute("text.create", params).unwrap()["id"].as_u64().unwrap();
        session.select_tool("type", view()).unwrap();
        session.set_tool_option("textSelection", &json!({"id": id, "start": caret, "end": caret}));
        assert!(session.tool_wants_text());
        let mut canvas = Self { session, renderer: Renderer::new(), id: NodeId(id) };
        canvas.frame();
        canvas.tool();
        canvas
    }

    fn frame(&mut self) -> Vec<u8> {
        let doc = self.session.doc().unwrap().doc.clone();
        self.renderer.render(&doc, WIDTH, HEIGHT, Affine::IDENTITY, &RenderOptions::default()).pixels
    }

    /// The Type tool's overlays, after the caret its editor is placed at.
    fn tool(&mut self) -> Vec<Overlay> {
        assert!(self.session.tool_ime_caret(view()).is_some());
        self.session.overlays(view())
    }

    /// The frame and the overlays with nothing kept: a new renderer and every layout made again.
    fn afresh(&mut self) -> (Vec<u8>, Vec<Overlay>) {
        let params = self.session.tool_options();
        let mut other = Session::new();
        other.add_document((*self.session.doc().unwrap().doc).clone(), None);
        other.execute("select.set", &json!({"ids": [self.id.0]})).unwrap();
        other.select_tool("type", view()).unwrap();
        other.set_tool_option("textSelection", &params);
        drop_kept_layouts();
        let mut canvas = Self { session: other, renderer: Renderer::new(), id: self.id };
        let pixels = canvas.frame();
        drop_kept_layouts();
        let overlays = canvas.tool();
        (pixels, overlays)
    }

    /// Type `s`, then show a frame: what each step laid out. What the frame and the tool draw is
    /// compared with [`Self::afresh`].
    fn types(&mut self, s: &str) -> Layouts {
        let (_, edit) = counted(|| self.session.tool_typed_text(s, view()).unwrap());
        let (pixels, frame) = counted(|| self.frame());
        let (overlays, tool) = counted(|| self.tool());
        let (again, overlays_again) = self.afresh();
        assert!(pixels == again, "the frame draws what laying the type out again draws");
        assert_eq!(overlays, overlays_again, "the tool draws what laying the type out again draws");
        Layouts { edit, frame, tool }
    }

    fn text(&self) -> TextObject {
        text(&self.session, self.id)
    }
}

fn text(s: &Session, id: NodeId) -> TextObject {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not type"),
    }
}

/// The value `f` returns, and how many layouts this thread started while it ran.
fn counted<T>(f: impl FnOnce() -> T) -> (T, u64) {
    let before = layouts_on_this_thread();
    let v = f();
    (v, layouts_on_this_thread() - before)
}

fn area() -> Value {
    let story = "The quick brown fox jumps over the lazy dog while seven wizards box. ".repeat(12);
    json!({"x": 20, "y": 20, "text": story, "size": 12, "area": {"width": 400, "height": 300}})
}

fn point() -> Value {
    json!({"x": 20, "y": 80, "text": "Type", "size": 40})
}

#[test]
fn a_typed_character_lays_the_type_out_once() {
    if !in_own_process("typed_layouts::a_typed_character_lays_the_type_out_once") {
        return;
    }
    let _process = process();
    for (name, params) in [("point type", point()), ("area type", area())] {
        let mut canvas = Canvas::editing(&params, 4);
        assert_eq!(canvas.types("a"), ONE, "{name}");
        assert_eq!(canvas.types("b"), ONE, "{name}: the next one");
        assert!(canvas.text().plain_text().contains("ab"), "{name}");
    }
}

/// The wrap shape of an object above the type is an input of the layout, set by the engine after
/// the edit's layout: a new offset lays the type out again, and the frame and the tool read that
/// layout and not the one made before.
#[test]
fn a_wrap_shape_changed_after_the_edit_is_not_missed() {
    if !in_own_process("typed_layouts::a_wrap_shape_changed_after_the_edit_is_not_missed") {
        return;
    }
    let _process = process();
    let mut canvas = Canvas::editing(&area(), 4);
    let s = &mut canvas.session;
    let wrap = s.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 80, "height": 60})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.textWrap.make", &json!({"ids": [wrap]})).unwrap();
    s.execute("select.set", &json!({"ids": [canvas.id.0]})).unwrap();
    s.set_tool_option("textSelection", &json!({"id": canvas.id.0, "start": 4, "end": 4}));
    canvas.frame();
    canvas.tool();
    assert!(!canvas.text().wrap.is_empty(), "the type wraps around the rectangle");
    assert_eq!(canvas.types("a"), ONE);

    canvas.session.tool_typed_text("b", view()).unwrap();
    let typed = canvas.text();
    assert!(vectorcraft_text::shared_layout(&typed).is_some());

    // The same type without its wrap shape, which no edit has laid out: the frame does.
    let mut unwrapped = (*canvas.session.doc().unwrap().doc).clone();
    match &mut unwrapped.node_mut(canvas.id).unwrap().kind {
        NodeKind::Text(t) => t.wrap.clear(),
        _ => panic!("not type"),
    }
    let draw = || Renderer::new().render(&unwrapped, WIDTH, HEIGHT, Affine::IDENTITY, &RenderOptions::default()).pixels;
    let shown = draw();
    drop_kept_layouts();
    assert!(shown == draw(), "the frame shows the type without the wrap shape");

    canvas.session.execute("object.textWrap.options", &json!({"ids": [wrap], "offset": 40})).unwrap();
    assert!(canvas.session.tool_wants_text(), "the tool still edits the type");
    let widened = canvas.text();
    assert!(typed.wrap != widened.wrap, "the wrap shape changed");
    assert!(vectorcraft_text::shared_layout(&typed).is_none(), "the layout of the typed character is not the type's any more");
    let (pixels, frame) = counted(|| canvas.frame());
    let (overlays, tool) = counted(|| canvas.tool());
    assert_eq!((frame, tool), (0, 0), "both read the layout made around the new shape");
    let (again, overlays_again) = canvas.afresh();
    assert!(pixels == again, "the frame shows the type around the new shape");
    assert_eq!(overlays, overlays_again);
}

/// A font added or hyphenation exceptions set between the edit and the frame: the frame and the
/// tool lay the type out again.
#[test]
fn fonts_and_hyphenation_exceptions_changed_after_the_edit_are_not_missed() {
    if !in_own_process("typed_layouts::fonts_and_hyphenation_exceptions_changed_after_the_edit_are_not_missed") {
        return;
    }
    let _process = process();
    let fonts = || {
        FontDb::global().add_font(vectorcraft_text::test_fonts::variable_font().unwrap());
    };
    let changes: [(&str, fn()); 2] =
        [("fonts", fonts), ("hyphenation exceptions", || vectorcraft_text::set_hyphenation_exceptions(&vectorcraft_text::hyphenation_exceptions()))];
    for (name, change) in changes {
        let mut canvas = Canvas::editing(&area(), 4);
        canvas.session.tool_typed_text("a", view()).unwrap();
        change();
        assert_eq!(counted(|| canvas.frame()).1, 1, "{name}: the frame");
        assert_eq!(counted(|| canvas.tool()).1, 1, "{name}: the tool");
    }
}

/// The shared layout is held while the Type tool edits, and goes when the edit ends. An edit made
/// without the tool shares none.
#[test]
fn the_layout_goes_when_the_edit_ends() {
    if !in_own_process("typed_layouts::the_layout_goes_when_the_edit_ends") {
        return;
    }
    let _process = process();
    let mut canvas = Canvas::editing(&area(), 4);
    canvas.session.tool_typed_text("a", view()).unwrap();
    assert!(vectorcraft_text::shared_layout(&canvas.text()).is_some(), "held while the tool edits");
    canvas.session.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
    assert!(!canvas.session.tool_wants_text());
    let t = canvas.text();
    assert!(vectorcraft_text::shared_layout(&t).is_none(), "gone with the edit");

    canvas.session.execute("text.setText", &json!({"id": canvas.id.0, "text": "No tool"})).unwrap();
    assert!(vectorcraft_text::shared_layout(&canvas.text()).is_none(), "an edit without the tool");
}

/// A way an edit ends, and its name.
type End = (&'static str, fn(&mut Session));

/// The shared layout goes with the edit also when no frame is drawn after it ends.
#[test]
fn the_layout_goes_with_an_edit_a_command_ends() {
    if !in_own_process("typed_layouts::the_layout_goes_with_an_edit_a_command_ends") {
        return;
    }
    let _process = process();
    let ends: [End; 4] = [
        ("another tool", |s| s.select_tool("selection", view()).unwrap()),
        ("Deselect", |s| drop(s.execute("select.none", &json!({})).unwrap())),
        ("the document closed", |s| assert!(s.close_document(0))),
        ("Undo past the type", |s| {
            for _ in 0..2 {
                s.execute("edit.undo", &json!({})).unwrap();
            }
        }),
    ];
    for (name, end) in ends {
        let mut canvas = Canvas::editing(&area(), 4);
        canvas.session.tool_typed_text("a", view()).unwrap();
        let t = canvas.text();
        assert!(vectorcraft_text::shared_layout(&t).is_some(), "{name}: held while the tool edits");
        end(&mut canvas.session);
        assert!(!canvas.session.tool_wants_text(), "{name}");
        assert!(vectorcraft_text::shared_layout(&t).is_none(), "{name}");
    }
}
