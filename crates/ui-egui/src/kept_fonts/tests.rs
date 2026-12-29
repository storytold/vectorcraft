//! The kept fonts with a store in memory, which answers a request before it returns. Each test
//! registers fonts for the whole process, so it runs in one of its own.

use std::cell::Cell;

use serde_json::json;
use vectorcraft_text::FontDb;

use super::*;
use crate::Services;
use crate::testing::{in_own_process, ui_context};

#[test]
fn a_kept_font_description_needs_a_supported_extension_and_size() {
    let limit = session_fonts::picker_read_limit(true);
    let mut font = KeptFont { digest: String::new(), name: "a.TTF".into(), size: limit };
    assert!(font.has_valid_description());
    font.size = limit + 1;
    assert!(!font.has_valid_description());
    font.size = 0;
    assert!(!font.has_valid_description());
    font.size = 1;
    font.name = "a.png".into();
    assert!(!font.has_valid_description());
}

/// The records of the stand-in store in the order they were kept, which tests share between two visits.
#[derive(Default)]
struct Shelf {
    records: RefCell<Vec<(KeptFont, Vec<u8>)>>,
    /// The error of every write, while there is one.
    refuses: Cell<Option<&'static str>>,
    writes: Cell<usize>,
}

impl Shelf {
    fn put(&self, font: KeptFont, bytes: Vec<u8>) {
        let mut records = self.records.borrow_mut();
        if !records.iter().any(|(kept, _)| kept.digest == font.digest) {
            records.push((font, bytes));
        }
    }

    fn names(&self) -> Vec<String> {
        self.records.borrow().iter().map(|(font, _)| font.name.clone()).collect()
    }
}

impl KeptFontStore for Shelf {
    fn list(&self, done: Answer<Vec<KeptFont>>) {
        done(Ok(self.records.borrow().iter().map(|(font, _)| font.clone()).collect()));
    }

    fn read(&self, font: &KeptFont, done: Answer<Option<Vec<u8>>>) {
        done(Ok(self.records.borrow().iter().find(|(kept, _)| kept.digest == font.digest).map(|(_, bytes)| bytes.clone())));
    }

    fn write(&self, font: &KeptFont, bytes: &[u8], done: Answer<()>) {
        self.writes.set(self.writes.get() + 1);
        if let Some(e) = self.refuses.get() {
            return done(Err(e.into()));
        }
        self.put(font.clone(), bytes.to_vec());
        done(Ok(()));
    }

    fn remove(&self, digest: &str, done: Answer<()>) {
        self.records.borrow_mut().retain(|(font, _)| font.digest != digest);
        done(Ok(()));
    }

    fn clear(&self, done: Answer<()>) {
        self.records.borrow_mut().clear();
        done(Ok(()));
    }

    fn discard_damaged(&self, font: &KeptFont, done: Answer<()>) {
        self.records.borrow_mut().retain(|(kept, bytes)| kept.digest != font.digest || kept.is_sound(bytes));
        done(Ok(()));
    }
}

/// A font file of the family `family`, with glyphs wider than the fallback font's, and its record.
fn file(family: &str) -> (KeptFont, Vec<u8>) {
    let postscript = format!("{}-Regular", family.replace(' ', ""));
    let bytes = vectorcraft_text::test_fonts::named_copy(true, (family, "Regular", "Version 1.000", &postscript)).unwrap();
    (KeptFont { digest: session_fonts::digest(&bytes), name: format!("{family}.ttf"), size: bytes.len() }, bytes)
}

/// The web app at the start of a visit.
fn visit(shelf: &Rc<Shelf>) -> (VectorcraftApp, egui::Context) {
    let services = Services { download: Some(Box::new(|_, _| Ok(()))), kept_fonts: Some(Rc::clone(shelf) as _), ..Default::default() };
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), services);
    let ctx = ui_context();
    app.adopt_context(&ctx);
    (app, ctx)
}

/// Frames until the store's answers are acted on and the documents follow the fonts.
fn frames(app: &mut VectorcraftApp, ctx: &egui::Context) {
    for _ in 0..12 {
        app.follow_fonts();
        crate::dialogs::host::pump(app, ctx);
    }
}

fn pick(app: &mut VectorcraftApp, files: &[(KeptFont, Vec<u8>)]) -> Value {
    add_picked(app, files.iter().map(|(font, bytes)| (font.name.clone(), bytes.clone())).collect())
}

fn has(family: &str) -> bool {
    FontDb::global().has_family(family)
}

fn listed(app: &VectorcraftApp) -> Vec<&str> {
    match &app.kept_fonts.fonts {
        Some(Ok(fonts)) => fonts.iter().map(|font| font.name.as_str()).collect(),
        other => panic!("no list: {other:?}"),
    }
}

#[test]
fn a_picked_font_is_kept_once_and_a_kept_one_loads_at_the_next_visit() {
    if !in_own_process("kept_fonts::tests::a_picked_font_is_kept_once_and_a_kept_one_loads_at_the_next_visit") {
        return;
    }
    let shelf = Rc::new(Shelf::default());
    let picked = file("Kept Picked Sans");
    let (mut app, ctx) = visit(&shelf);
    assert_eq!(pick(&mut app, std::slice::from_ref(&picked)), json!({"added": 1, "skipped": []}));
    assert_eq!(app.ui.status, "1 font face added", "nothing is said of keeping it before the store answers");
    frames(&mut app, &ctx);
    assert_eq!(listed(&app), ["Kept Picked Sans.ttf"]);
    assert!(app.ui.status.contains("Font files kept in this browser: 1"), "{}", app.ui.status);

    // The same bytes under another name.
    let again = (KeptFont { name: "copy.ttf".into(), ..picked.0.clone() }, picked.1);
    assert_eq!(pick(&mut app, std::slice::from_ref(&again)), json!({"added": 0, "skipped": []}));
    frames(&mut app, &ctx);
    assert_eq!(shelf.names(), ["Kept Picked Sans.ttf"]);

    // Another tab removes it, which this one has not heard of, and it is picked again.
    shelf.records.borrow_mut().clear();
    pick(&mut app, &[again]);
    frames(&mut app, &ctx);
    assert_eq!(shelf.names(), ["copy.ttf"]);

    // The next visit, with a font this process has not registered.
    let (font, bytes) = file("Kept Earlier Sans");
    shelf.put(font, bytes);
    let (mut app, ctx) = visit(&shelf);
    assert!(!has("Kept Earlier Sans"));
    frames(&mut app, &ctx);
    assert!(has("Kept Earlier Sans"));
    assert_eq!(shelf.names().len(), 2);
}

/// Type that names no version takes the version registered first, so the order of the picks holds at
/// the next visit, whatever the names of the files are.
#[test]
fn kept_fonts_load_in_the_order_they_were_kept() {
    if !in_own_process("kept_fonts::tests::kept_fonts_load_in_the_order_they_were_kept") {
        return;
    }
    let shelf = Rc::new(Shelf::default());
    for (inter, version, name) in [(true, "Version 2.000", "z.ttf"), (false, "Version 1.000", "a.ttf")] {
        let names = ("Kept Twice Sans", "Regular", version, "KeptTwiceSans-Regular");
        let bytes = vectorcraft_text::test_fonts::named_copy(inter, names).unwrap();
        shelf.put(KeptFont { digest: session_fonts::digest(&bytes), name: name.into(), size: bytes.len() }, bytes);
    }
    let (mut app, ctx) = visit(&shelf);
    frames(&mut app, &ctx);
    assert_eq!(listed(&app), ["a.ttf", "z.ttf"], "listed by name");
    let versions: Vec<String> =
        FontDb::global().loaded_faces().iter().filter(|face| face.family == "Kept Twice Sans").map(|face| face.version.clone()).collect();
    assert_eq!(versions, ["Version 2.000", "Version 1.000"]);
}

/// Type in a kept font that is not read yet shows in the fallback font, and the status line says that
/// a font is missing. Both follow the font.
#[test]
fn type_waiting_for_a_kept_font_is_laid_out_in_it() {
    if !in_own_process("kept_fonts::tests::type_waiting_for_a_kept_font_is_laid_out_in_it") {
        return;
    }
    let shelf = Rc::new(Shelf::default());
    let family = "Kept Waiting Sans";
    let (font, bytes) = file(family);
    shelf.put(font, bytes);
    let (mut app, ctx) = visit(&shelf);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("text.create", json!({"x": 10, "y": 40, "text": "Waiting for it", "font": family})).unwrap()["id"].as_u64().unwrap();
    let width =
        |app: &VectorcraftApp| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().width();
    let before = width(&app);
    crate::dialogs::missing_fonts::after_open_on_web(&mut app);
    let notice = app.ui.status.clone();
    assert!(!notice.is_empty(), "the status line says that a font is missing");

    frames(&mut app, &ctx);
    assert!(has(family));
    assert!(width(&app) > before, "{} and {before}", width(&app));
    assert_eq!(app.ui.status, "", "the line about the missing font goes away");
}

#[test]
fn a_font_the_store_refuses_works_for_this_visit() {
    if !in_own_process("kept_fonts::tests::a_font_the_store_refuses_works_for_this_visit") {
        return;
    }
    let shelf = Rc::new(Shelf::default());
    shelf.refuses.set(Some("the browser's storage is full"));
    let (mut app, ctx) = visit(&shelf);
    let picked = [file("Kept Refused Sans"), file("Kept Refused Serif")];
    pick(&mut app, &picked);
    frames(&mut app, &ctx);
    assert!(has("Kept Refused Sans") && has("Kept Refused Serif"));
    let reason = "Fonts not kept for the next visit: 2. Kept Refused Sans.ttf: the browser's storage is full";
    assert!(app.ui.status.contains(reason), "{}", app.ui.status);
    assert!(shelf.names().is_empty());

    // With room again, picking the file again keeps it.
    shelf.refuses.set(None);
    let answer = pick(&mut app, &picked[..1]);
    assert_eq!(answer, json!({"added": 0, "skipped": []}));
    frames(&mut app, &ctx);
    assert_eq!(shelf.names(), ["Kept Refused Sans.ttf"]);
}

#[test]
fn a_damaged_record_is_removed_and_the_others_load() {
    if !in_own_process("kept_fonts::tests::a_damaged_record_is_removed_and_the_others_load") {
        return;
    }
    let shelf = Rc::new(Shelf::default());
    let ((cut, mut half), (changed, mut other)) = (file("Kept Cut Sans"), file("Kept Changed Sans"));
    half.truncate(half.len() / 2);
    let last = other.len() - 1;
    other[last] ^= 1;
    shelf.put(cut, half);
    shelf.put(changed, other);
    let (whole, bytes) = file("Kept Whole Sans");
    shelf.put(KeptFont { digest: "no font file".into(), name: "notes.txt".into(), size: 3 }, vec![1, 2, 3]);
    shelf.put(whole, bytes);
    let (mut app, ctx) = visit(&shelf);
    frames(&mut app, &ctx);
    assert!(has("Kept Whole Sans"));
    assert!(!has("Kept Cut Sans") && !has("Kept Changed Sans"));
    assert_eq!(shelf.names(), ["Kept Whole Sans.ttf"]);
    assert_eq!(listed(&app), ["Kept Whole Sans.ttf"]);
}

/// The page's `vectorcraft.addFont` goes through [`session_fonts::add`], which keeps nothing.
#[test]
fn a_font_the_page_adds_is_not_kept_until_it_is_picked() {
    if !in_own_process("kept_fonts::tests::a_font_the_page_adds_is_not_kept_until_it_is_picked") {
        return;
    }
    let shelf = Rc::new(Shelf::default());
    let (mut app, ctx) = visit(&shelf);
    let given = file("Kept Page Sans");
    assert_eq!(session_fonts::add(&given.0.name, given.1.clone()), Ok(1));
    frames(&mut app, &ctx);
    assert_eq!(shelf.writes.get(), 0);
    pick(&mut app, &[given]);
    frames(&mut app, &ctx);
    assert_eq!(shelf.names(), ["Kept Page Sans.ttf"]);
}
