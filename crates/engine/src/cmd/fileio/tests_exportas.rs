//! Export As: `useArtboards` writes one file per artboard (all or a range) or, off, the bounds of
//! the visible art.

use super::*;

#[test]
fn document_portal_paths_are_one_file_in_a_portal_folder() {
    for path in ["/run/user/1000/doc/a1b2/poster.png", "/run/flatpak/doc/a1b2/poster.png"] {
        assert!(in_document_portal(path), "{path}");
        assert!(export_names::portal_grants_only(path, [path]).is_ok(), "{path}");
        assert!(export_names::portal_grants_only(path, [path, "/run/user/1000/doc/a1b2/poster.html"]).is_err(), "{path}");
    }
    // Empty and `.` components name the same file, in the path and in the files written for it.
    for path in ["/run/user/1000/doc/a1b2/./poster.png", "/run/user/1000//doc/a1b2/poster.png", "/run/flatpak/doc/./a1b2//poster.png"] {
        assert!(in_document_portal(path), "{path}");
        assert!(export_names::portal_grants_only(path, [path]).is_ok(), "{path}");
        let canonical = if path.starts_with("/run/flatpak") { "/run/flatpak/doc/a1b2/poster.png" } else { "/run/user/1000/doc/a1b2/poster.png" };
        assert!(export_names::portal_grants_only(path, [canonical]).is_ok(), "{path}");
        assert!(export_names::portal_grants_only(canonical, [path]).is_ok(), "{path}");
        assert!(export_names::portal_grants_only(path, [path, "/run/user/1000/doc/a1b2/./poster-2.png"]).is_err(), "{path}");
    }
    for path in [
        "/home/me/run/user/1000/doc/a1b2/poster",
        "/run/user/me/doc/a1b2/poster",
        "/run/user/1000/doc/a1b2/sub/poster",
        "/run/user/1000/doc/a1b2/sub/./poster",
        "/run/user/1000/doc/a1b2/",
        "/run/user/1000/doc/a1b2/./",
        "/run/user/1000/doc/a1b2/poster/.",
        "/run/user/1000/doc/a1b2/../a1b2/poster",
        // `..` as the folder or the file: `/run/user/1000/doc/../poster.png` is `/run/user/1000/poster.png`.
        "/run/user/1000/doc/../poster.png",
        "/run/flatpak/doc/../poster.png",
        "/run/user/1000/doc/a1b2/..",
    ] {
        assert!(!in_document_portal(path), "{path}");
        assert!(export_names::portal_grants_only(path, [path, "/tmp/other.png"]).is_ok(), "{path}");
    }
}

#[test]
fn the_error_for_a_document_portal_counts_the_other_files() {
    let [path, second, third] = ["poster.png", "poster-2.png", "poster-3.png"].map(|name| format!("/run/user/1000/doc/a1b2/{name}"));
    let refused = |files: &[&str]| export_names::portal_grants_only(&path, files.iter().copied()).unwrap_err().to_string();
    let one = refused(&[&path, &second]);
    assert!(one.contains("writes 1 other file with it"), "{one}");
    let two = refused(&[&path, &second, &third]);
    assert!(two.contains("writes 2 other files with it"), "{two}");
}

/// The legacy `.ai` options that the notes go by are the ones the `.ai` option table describes as
/// the legacy file's ("with aiVersion 7"), so an option added to the table is not noted as unread
/// on a legacy export by mistake.
#[test]
fn the_legacy_ai_options_are_the_ones_the_option_table_names() {
    let described: Vec<&str> = native::AI_OPTIONS.iter().filter(|o| o.description.starts_with("with aiVersion 7")).map(|o| o.name).collect();
    assert_eq!(described, legacy_ai::LEGACY_ONLY);
    for key in described.iter().chain(&ARTBOARD_PARAMS).chain(&["aiVersion", "useArtboards"]) {
        assert!(legacy_ai::reads(key), "{key}");
        assert!(native::AI_OPTIONS.iter().any(|o| o.name == *key), "{key} is not a .ai option");
    }
    for key in ["compress", "pdfCompatible", "separateArtboards", "editingData", "marks"] {
        assert!(!legacy_ai::reads(key), "{key}");
    }
}

#[test]
fn note_texts_give_the_losses_first_each_kind_in_order() {
    use super::encode::{Note, note_texts};
    let notes = [Note::setting("s1"), Note::loss("l1"), Note::setting("s2"), Note::loss("l2")];
    assert_eq!(note_texts(&notes), ["l1", "l2", "s1", "s2"]);
    assert_eq!(note_texts(&[Note::setting("s1"), Note::setting("s2")]), ["s1", "s2"]);
    assert!(note_texts(&[]).is_empty());
}
