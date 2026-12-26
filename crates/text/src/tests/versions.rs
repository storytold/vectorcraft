//! Two installed versions of one family and style (a font library keeps an old version beside a
//! new one): both load, the family and style alone keep resolving to the first, and type that names
//! the other version is set in it.

use kurbo::Point;
use vectorcraft_doc::CharStyle;

use crate::test_fonts::{TWIN_FAMILY as FAMILY, TWIN_VERSIONS as VERSIONS, twin_font};
use crate::*;

/// A database of the bundled fonts, the newer version of the test family loaded first.
fn db() -> FontDb {
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(twin_font(true).expect("the newer test font builds")), 1);
    assert_eq!(db.add_font(twin_font(false).expect("the older test font builds")), 1, "another version is kept");
    assert_eq!(db.add_font(twin_font(false).expect("the older test font builds")), 0, "the same version isn't added twice");
    db
}

fn width(db: &FontDb, version: Option<&str>) -> f64 {
    let st = CharStyle { font_family: FAMILY.into(), font_version: version.map(Into::into), size: 100.0, ..CharStyle::default() };
    layout(db, &TextObject::point(Point::ZERO, "Hamburgefonstiv", st)).glyphs.iter().map(|g| g.advance).sum()
}

#[test]
fn a_version_is_found_by_its_version_string() {
    let db = db();
    let face = |v: Option<&str>| db.face_version(FAMILY, "Regular", v).expect("a face");
    assert_eq!(db.face(FAMILY, "Regular").expect("a face").version, VERSIONS[1], "the first loaded stays the default");
    assert_eq!(face(None).version, VERSIONS[1]);
    assert_eq!(face(Some(VERSIONS[0])).version, VERSIONS[0]);
    assert_eq!(face(Some("Version 9.000")).version, VERSIONS[1], "a version not installed: the default");
    let all = db.versions(&face(None));
    assert_eq!(all.iter().map(|f| f.version.as_str()).collect::<Vec<_>>(), [VERSIONS[1], VERSIONS[0]]);
}

#[test]
fn type_naming_a_version_is_set_in_it() {
    let db = db();
    let (newer, older) = (width(&db, None), width(&db, Some(VERSIONS[0])));
    assert!((newer - older).abs() > 50.0, "the two versions set the line differently: {newer} vs {older}");
    assert_eq!(width(&db, Some(VERSIONS[1])), newer);
}

/// Every installed face a PostScript name answers to, ignoring case and punctuation: the face
/// `find_postscript` gives first, then the copies in other families and the versions, in load
/// order; none for a name no face has.
#[test]
fn every_face_of_a_postscript_name_is_found() {
    use crate::test_fonts::named_copy;
    let db = FontDb::with_font_dirs(vec![]);
    for (inter, names) in [
        (true, ("Facetest Ink", "Bold", "Version 1.000", "FacetestInkBold")),
        (false, ("Facetest-Ink", "Bold", "Version 1.000", "FacetestInk-Bold")),
        (true, ("Facetest-Ink", "Bold", "Version 2.000", "FACETESTINK-BOLD")),
        (false, ("Other Ink", "Bold", "Version 1.000", "OtherInk-Bold")),
    ] {
        assert_eq!(db.add_font(named_copy(inter, names).expect("the test font builds")), 1, "{names:?}");
    }
    let names = |name: &str| db.postscript_faces(name).iter().map(|f| f.postscript_name()).collect::<Vec<_>>();
    let first = db.find_postscript("FacetestInk-Bold").expect("a face").postscript_name();
    assert_eq!(first, "FacetestInkBold");
    assert_eq!(names("FacetestInk-Bold"), ["FacetestInkBold", "FacetestInk-Bold", "FACETESTINK-BOLD"]);
    assert_eq!(names("OtherInk-Bold"), ["OtherInk-Bold"]);
    assert!(names("NoSuchInk-Bold").is_empty());
}

/// A face's PostScript names keep their own case and punctuation: a static face's name ID 6, and a
/// variable font's named instance's own name, not another instance's.
#[test]
fn postscript_names_include_the_static_name_and_the_named_instance_name() {
    use crate::test_fonts::{VARIABLE_FAMILY, named_copy, variable_font};
    let db = FontDb::with_font_dirs(vec![]);
    let static_name = "RawnameInk-Bold";
    db.add_font(named_copy(false, ("Rawname Ink", "Bold", "Version 1.000", static_name)).unwrap());
    db.add_font(variable_font().unwrap());

    let static_face = db.face("Rawname Ink", "Bold").unwrap();
    assert!(static_face.postscript_names().iter().any(|name| name == static_name));
    let bold = db.face(VARIABLE_FAMILY, "Bold").unwrap();
    let regular = db.face(VARIABLE_FAMILY, "Regular").unwrap();
    let names = bold.postscript_names();
    assert!(names.contains(&bold.postscript_name()));
    assert!(!names.contains(&regular.postscript_name()));
}
