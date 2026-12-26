use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

include!("../../../../ui-egui/src/tests/support/panels/retype/scan/tests.rs");

#[test]
fn a_search_borders_the_words_and_lists_the_fonts_of_the_largest() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    select_words(&mut app);
    assert_eq!(state(&mut app), json!({"scanning": false, "groups": [], "picked": null}));
    let before = app.session.doc().unwrap().doc.clone();
    find(&mut app);
    let s = state(&mut app);
    assert_eq!(s["scanning"], json!(true));
    let borders: Vec<(usize, Value)> =
        s["groups"].as_array().unwrap().iter().map(|g| (g["areas"].as_array().unwrap().len(), g["shapes"].clone())).collect();
    assert_eq!(borders, vec![(2, json!(11)), (1, json!(3))], "two borders in the sans, one in the serif: {s}");
    assert_eq!(s["picked"], json!({"group": 0, "area": s["groups"][0]["areas"][0]}), "{s}");
    assert_eq!(first_matched(&app, "Source Sans 3"), 11, "the fonts of the words picked, not of all of them");
    assert_eq!(list(&mut app)["shapes"], json!(11), "so a font can match every shape");
    assert!(app.session.doc().unwrap().doc == before, "the document does not change");
}

#[test]
fn a_pick_lists_the_fonts_of_the_word_it_is_in() {
    let mut app = found();
    let s = state(&mut app);
    app.run("retype.pick", json!({"at": middle(&s, 1, 0)})).unwrap();
    assert_eq!(first_matched(&app, "Source Serif 4"), 3);
    assert_eq!(state(&mut app)["picked"]["group"], json!(1));
    app.run("retype.pick", json!({"at": middle(&s, 0, 1)})).unwrap();
    assert_eq!(first_matched(&app, "Source Sans 3"), 11, "every word in the font counts");
    assert_eq!(state(&mut app)["picked"], json!({"group": 0, "area": s["groups"][0]["areas"][1]}));
    // A pick that is none leaves the list and the word picked.
    let (listed, picked) = (list(&mut app), state(&mut app));
    let area = json!([20.0, 150.0, 300.0, 250.0]);
    let bad = [
        (json!({"at": [590, 10]}), "No word with a border is there"),
        (json!({"at": [1]}), "`at` must be [x, y]"),
        (json!({}), "takes `at` or `area`"),
        (json!({"at": [50, 90], "area": area}), "takes `at` or `area`"),
        (json!({"at": [50, 90], "installed": false}), "`installed` goes with `area`"),
        (json!({"area": area, "installed": 1}), "`installed` must be true or false"),
        (json!({"area": [300, 150, 20, 250]}), "`area` must be [x0, y0, x1, y1]"),
    ];
    for (p, why) in bad {
        let e = app.run("retype.pick", p.clone()).unwrap_err();
        assert!(e.contains(why), "{p}: {e}");
        assert_eq!((list(&mut app), state(&mut app)), (listed.clone(), picked.clone()), "{p}");
    }
}

#[test]
fn a_marquee_searches_the_shapes_in_it() {
    let mut app = found();
    let words = state(&mut app);
    let area = json!([20.0, 150.0, 300.0, 250.0]);
    let r = app.run("retype.pick", json!({"area": area, "installed": false})).unwrap();
    assert_eq!(r["shapes"], json!(3), "{r}");
    assert_eq!(first_matched(&app, "Source Serif 4"), 3);
    let s = state(&mut app);
    assert_eq!(s["picked"], json!({"group": null, "area": area}));
    assert_eq!(s["groups"], words["groups"], "the borders stay");
    // A word picked then lists its group again.
    let r = app.run("retype.pick", json!({"at": middle(&s, 0, 0)})).unwrap();
    assert_eq!(r["shapes"], json!(11), "{r}");
    assert_eq!(first_matched(&app, "Source Sans 3"), 11);
    let r = app.run("retype.pick", json!({"area": [300.0, 10.0, 390.0, 60.0], "installed": false})).unwrap();
    assert_eq!((r["shapes"].clone(), r["fonts"].clone()), (json!(0), json!([])), "a marquee around nothing lists no font: {r}");
}
