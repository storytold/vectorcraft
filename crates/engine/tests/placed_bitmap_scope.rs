use std::time::{Duration, Instant};

use craft_geom::Affine;
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_engine::file_access::{AutomationRoots, confine};
use vectorcraft_render::{RenderOptions, Renderer, placed_document};
use vectorcraft_testkit::TempDir;

#[test]
fn a_display_bitmap_is_reused_only_in_the_same_read_scope() {
    let art = TempDir::new("bitmap-art");
    let extra = TempDir::new("bitmap-extra");
    let file = art.join("square.vectorcraft");
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 16, "height": 16})).unwrap();
    session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 16, "height": 16})).unwrap();
    session.execute("document.save", &json!({"path": file})).unwrap();
    session.execute("file.new", &json!({"width": 32, "height": 32})).unwrap();
    session.execute("file.place", &json!({"path": file, "at": [16, 16]})).unwrap();
    let doc = &session.doc().unwrap().doc;
    let key = doc.images.keys().next().expect("the placed document has a blob");
    let one = AutomationRoots::new(&[art.as_path()], &[]).unwrap().unwrap();
    let two = AutomationRoots::new(&[art.as_path(), extra.as_path()], &[]).unwrap().unwrap();
    let options = RenderOptions { progressive_placed: true, ..Default::default() };
    for (scope, made) in [(&one, true), (&one, false), (&two, true), (&one, false)] {
        let before = placed_document::generation();
        confine(Some(scope), || Renderer::new().render(doc, 32, 32, Affine::IDENTITY, &options));
        let deadline = Instant::now() + Duration::from_secs(30);
        while placed_document::busy() {
            assert!(Instant::now() < deadline, "the bitmap worker did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(placed_document::made_between(before, placed_document::generation()).unwrap().contains(key), made);
    }
}
