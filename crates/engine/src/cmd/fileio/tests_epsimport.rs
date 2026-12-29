//! EPS and PostScript files opened and placed: our own EPS files restore the document they carry,
//! others are read by the PostScript interpreter or come in as their preview.

use serde_json::{Value, json};

use super::tests_svgedit::{comparable, rich};
use super::*;

include!("../../tests/support/cmd/fileio/tests_epsimport.rs");

#[test]
fn an_eps_file_of_ours_reopens_as_the_same_document() {
    let mut s = rich();
    let before = comparable(&s.doc().unwrap().doc);
    let eps = b64(&s.execute("document.exportEps", &json!({})).unwrap());
    let r = open(&mut s, "rich.eps", &eps).unwrap();
    assert_eq!((&r["warnings"], &r["restored"], &r["format"]), (&json!([]), &json!(true), &json!("eps")), "{r}");
    assert_eq!(comparable(&s.doc().unwrap().doc), before, "the document came back exactly");
    assert_eq!(s.doc().unwrap().path, None, "an EPS file is not saved over");
    // A document that can't be read: the PostScript is read instead, with a warning.
    let at = eps.windows(9).position(|w| w == b"native\n% ").unwrap() + 12;
    let mut damaged = eps.clone();
    damaged[at] = b'z';
    let r = open(&mut s, "damaged.eps", &damaged).unwrap();
    assert_eq!((&r["warnings"][0], &r["restored"]), (&json!(load::EDITING_DAMAGED), &json!(false)), "{r}");
    assert!(objects(&s) > 0);
}
