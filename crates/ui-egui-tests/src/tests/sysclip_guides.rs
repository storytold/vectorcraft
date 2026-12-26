//! Ruler guides copied alone and the system clipboard (#3226 review): a guides-only Copy empties
//! the system clipboard, as any Copy replaces what it held, so the next Paste takes the guides and
//! not what another app copied before. What another app copies after it still wins.

use std::sync::{Arc, Mutex};

use craft::platform::clipboard::{EventClipboard, Flavor};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::clipboard::TEXT;

use crate::tests_sysclip::{count, frame, run};
use crate::{Services, VectorcraftApp};

include!("../../../ui-egui/src/tests/support/tests/sysclip_guides.rs");

/// The web (a clipboard read only inside a paste event): a guides-only Copy puts empty text on the
/// clipboard, in place of the SVG an object Copy puts there, so another app's SVG copied before is
/// not pasted instead of the guides.
#[test]
fn on_the_web_a_guides_only_copy_empties_the_clipboard_text() {
    let sent = Arc::new(Mutex::new(Vec::<Flavor>::new()));
    let out = sent.clone();
    let clipboard = EventClipboard::new(
        || 0,
        move |flavors| {
            out.lock().unwrap().extend_from_slice(flavors);
            Ok(0)
        },
    );
    let mut app = VectorcraftApp::new(Session::new(), Services { clipboard: Some(Box::new(clipboard)), ..Default::default() });
    run(&mut app, "file.new", json!({"width": 400, "height": 300}));
    copy_guide(&mut app, 120.0);
    frame(&mut app, vec![]);
    let texts: Vec<Vec<u8>> = sent.lock().unwrap().iter().filter(|f| f.mime == TEXT).map(|f| f.data.clone()).collect();
    assert_eq!(texts, [Vec::<u8>::new()], "empty text replaces the browser's clipboard");
    run(&mut app, "edit.paste", json!({}));
    assert_eq!((guides(&app), count(&app)), (2, 0), "the guide, not the other app's SVG");
}
