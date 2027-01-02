//! Two windows of the app over one library folder: a change in one keeps what the other one saved since the
//! libraries were read.
#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Value, json};
use vectorcraft_testkit::TempDir;

use crate::*;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// The library files in `dir`, with what they hold.
fn files(dir: &TempDir) -> BTreeMap<PathBuf, Vec<u8>> {
    let paths = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
    let paths = paths.filter(|path| path.extension().is_some_and(|extension| extension == "vclibrary"));
    paths.map(|path| (path.clone(), std::fs::read(path).unwrap())).collect()
}

/// The error of command `id`, which leaves the library files in `dir` as they are.
fn refused(s: &mut Session, dir: &TempDir, id: &str, p: &Value) -> String {
    let before = files(dir);
    let e = s.execute(id, p).unwrap_err().to_string();
    assert!(files(dir) == before, "{id} {p} changed a file: {e}");
    e
}

/// A session with an empty document, over the libraries in `dir`.
fn session(dir: &TempDir) -> Session {
    let mut s = Session::new();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    s
}

fn add_color(s: &mut Session, library: &str, name: &str, color: &str) {
    run(s, "library.add", json!({"library": library, "kind": "fillColor", "name": name, "color": color}));
}

/// A square of `size` added to library Brand as `name` → the graphic's id.
fn add_graphic(s: &mut Session, name: &str, size: f64) -> String {
    let id = run(s, "shape.rectangle", json!({"x": 0, "y": 0, "width": size, "height": size}))["id"].clone();
    let added = run(s, "library.add", json!({"library": "Brand", "kind": "graphic", "ids": [id], "name": name}));
    added["id"].as_str().unwrap().to_string()
}

/// A window whose library Brand has the color Red and the graphic Logo, and the graphic's id.
fn brand(dir: &TempDir) -> (Session, String) {
    let mut s = session(dir);
    run(&mut s, "library.create", json!({"name": "Brand"}));
    add_color(&mut s, "Brand", "Red", "#ff0000");
    let logo = add_graphic(&mut s, "Logo", 20.0);
    (s, logo)
}

/// The names of the items that window `s` shows in library `library`: colors, then styles, then graphics.
fn names(s: &Session, library: &str) -> String {
    let names: Vec<&str> = s.libraries.get(library).unwrap().items().map(|(.., name)| name).collect();
    names.join(" ")
}

/// Each window adds items of its own. All of them stay, and a window shows those of the other one after its next
/// change.
#[test]
fn an_edit_in_each_window_stays() {
    let dir = TempDir::new("library-two-windows");
    let (mut a, _) = brand(&dir);
    let mut b = session(&dir);
    add_color(&mut a, "Brand", "Blue", "#0000ff");
    add_graphic(&mut b, "Badge", 30.0);
    assert_eq!(names(&b, "Brand"), "Red Blue Logo Badge");

    let text = run(&mut a, "text.create", json!({"x": 10, "y": 80, "text": "Type", "size": 18}))["id"].clone();
    run(&mut a, "select.set", json!({"ids": [text]}));
    run(&mut a, "library.add", json!({"library": "Brand", "kind": "charStyle", "name": "Title"}));
    // An item can be named that this window does not show yet.
    run(&mut b, "library.createGroup", json!({"library": "Brand", "name": "Web", "items": [{"kind": "charStyle", "item": "Title"}]}));
    run(&mut a, "library.rename", json!({"library": "Brand", "name": "Client"}));

    let read = session(&dir);
    assert_eq!(names(&read, "Brand"), "Red Blue Title Logo Badge");
    let library = read.libraries.get("Brand").unwrap();
    assert_eq!((library.name.as_str(), library.groups[0].name.as_str(), library.groups[0].items.len()), ("Client", "Web", 1));
    assert_eq!(a.libraries.all(), read.libraries.all());
}

/// A stale rename keeps the version in the file, even when the requested name matches the one shown.
/// The next try works on the version from the file.
#[test]
fn what_both_windows_changed_keeps_the_version_in_the_file() {
    let dir = TempDir::new("library-two-windows-same");
    let (mut a, logo) = brand(&dir);
    let mut b = session(&dir);
    let mut c = session(&dir);
    let renamed = |name: &str| json!({"library": "Brand", "kind": "graphic", "item": logo, "name": name});
    run(&mut a, "library.renameItem", renamed("Mark"));
    let e = refused(&mut c, &dir, "library.renameItem", &renamed("Logo"));
    assert!(e.contains("`Logo` was changed"), "{e}");
    assert_eq!(names(&c, "Brand"), "Red Mark");

    let changes = b.libraries.changes();
    let e = refused(&mut b, &dir, "library.renameItem", &renamed("Sign"));
    assert!(e.contains("`Logo` was changed"), "{e}");
    assert_eq!(names(&b, "Brand"), "Red Mark");
    assert!(b.libraries.changes() > changes, "the panel draws its pictures again");
    run(&mut b, "library.renameItem", renamed("Sign"));
    assert_eq!(names(&session(&dir), "Brand"), "Red Sign");

    let renamed = |name: &str| json!({"library": "Brand", "name": name});
    run(&mut a, "library.rename", renamed("Client"));
    let e = refused(&mut b, &dir, "library.rename", &renamed("Shop"));
    assert!(e.contains("renamed `Client`"), "{e}");
    run(&mut b, "library.rename", renamed("Shop"));
    assert_eq!(session(&dir).libraries.get("Brand").unwrap().name, "Shop");
}

/// Its group is not part of an item: the other window can rename what this one put in a group.
#[test]
fn an_item_grouped_in_one_window_is_renamed_in_the_other() {
    let dir = TempDir::new("library-two-windows-group");
    let (mut a, logo) = brand(&dir);
    let mut b = session(&dir);
    let item = json!({"kind": "graphic", "item": logo});
    run(&mut a, "library.createGroup", json!({"library": "Brand", "name": "Web", "items": [item]}));
    run(&mut b, "library.renameItem", json!({"library": "Brand", "kind": "graphic", "item": logo, "name": "Mark"}));
    let read = session(&dir);
    assert_eq!(names(&read, "Brand"), "Red Mark");
    assert_eq!(read.libraries.get("Brand").unwrap().groups[0].items[0].item, logo);
}

/// An item that only the other window shows can be renamed. The name that it has already writes nothing.
#[test]
fn an_item_added_in_one_window_is_renamed_in_the_other() {
    let dir = TempDir::new("library-two-windows-rename");
    let (mut a, _) = brand(&dir);
    let (mut b, mut c) = (session(&dir), session(&dir));
    add_color(&mut a, "Brand", "Blue", "#0000ff");
    // With other white space in the file, a save would show.
    let file = dir.join("Brand.vclibrary");
    let library: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    std::fs::write(&file, serde_json::to_vec_pretty(&library).unwrap()).unwrap();
    let before = files(&dir);
    let rename = |name: &str| json!({"library": "Brand", "kind": "color", "item": "Blue", "name": name});
    run(&mut b, "library.renameItem", rename("Blue"));
    assert!(files(&dir) == before, "the library was saved again");
    assert_eq!(names(&b, "Brand"), "Red Blue Logo");

    assert_eq!(names(&c, "Brand"), "Red Logo");
    run(&mut c, "library.renameItem", rename("Navy"));
    assert_eq!(names(&session(&dir), "Brand"), "Red Navy Logo");
}

/// Removal fails if the other window changed or deleted any requested item. The library shows what its file has.
#[test]
fn an_item_is_deleted_only_as_it_is_shown() {
    let dir = TempDir::new("library-two-windows-delete");
    let (mut a, logo) = brand(&dir);
    let mut b = session(&dir);
    let (red, graphic) = (json!({"kind": "color", "item": "Red"}), json!({"kind": "graphic", "item": logo}));
    let items = |items: &[&Value]| json!({"library": "Brand", "items": items});
    run(&mut a, "library.renameItem", json!({"library": "Brand", "kind": "graphic", "item": logo, "name": "Mark"}));
    let e = refused(&mut b, &dir, "library.removeItem", &items(&[&red, &graphic]));
    assert!(e.contains("`Logo` was changed"), "{e}");
    run(&mut b, "library.removeItem", items(&[&graphic]));
    add_color(&mut b, "Brand", "Blue", "#0000ff");
    let e = refused(&mut a, &dir, "library.removeItem", &items(&[&red, &graphic]));
    assert!(e.contains("`Mark` was changed or deleted"), "{e}");
    assert_eq!(names(&a, "Brand"), "Red Blue");
    run(&mut a, "library.removeItem", items(&[&red]));
    assert_eq!(names(&session(&dir), "Brand"), "Blue");

    add_color(&mut a, "Brand", "Red", "#ff0000");
    let mut b = session(&dir);
    run(&mut a, "library.renameItem", json!({"library": "Brand", "kind": "color", "item": "Red", "name": "Scarlet"}));
    let e = refused(&mut b, &dir, "library.removeItem", &items(&[&red]));
    assert!(e.contains("`Red` was changed or deleted"), "{e}");
    assert!(e.contains("Look at what the library has now, then try again"), "{e}");
    assert_eq!(names(&b, "Brand"), "Blue Scarlet");
}

/// A graphic added in the other window can have the id of one that was deleted there: a command for that one leaves
/// it alone.
#[test]
fn another_graphic_with_the_id_of_a_deleted_one_stays() {
    let dir = TempDir::new("library-two-windows-id");
    let (mut a, logo) = brand(&dir);
    let mut b = session(&dir);
    let item = json!({"library": "Brand", "kind": "graphic", "item": logo});
    run(&mut a, "library.removeItem", item.clone());
    assert_eq!(add_graphic(&mut a, "Badge", 30.0), logo, "a free id is used again");
    let e = refused(&mut b, &dir, "library.removeItem", &item);
    assert!(e.contains("`Logo` was changed"), "{e}");
    assert_eq!(names(&b, "Brand"), "Red Badge");
}

/// A command that names an item which only the other window shows still means the graphic that this one showed under a
/// name, when the other window gave that name to another graphic.
#[test]
fn another_graphic_with_the_name_of_a_renamed_one_stays() {
    let dir = TempDir::new("library-two-windows-name");
    let (mut a, logo) = brand(&dir);
    let mut b = session(&dir);
    run(&mut a, "library.renameItem", json!({"library": "Brand", "kind": "graphic", "item": logo, "name": "Mark"}));
    add_graphic(&mut a, "Logo", 30.0);
    add_color(&mut a, "Brand", "Blue", "#0000ff");
    let items = json!([{"kind": "graphic", "item": "Logo"}, {"kind": "color", "item": "Blue"}]);
    let e = refused(&mut b, &dir, "library.removeItem", &json!({"library": "Brand", "items": items}));
    assert!(e.contains("`Logo` was changed"), "{e}");
    assert_eq!(names(&b, "Brand"), "Red Blue Mark Logo");
}

/// A move keeps what the other window changed in both libraries. An item that it moved away is not moved again from
/// what this window still shows.
#[test]
fn a_move_keeps_the_other_windows_changes_in_both_libraries() {
    let dir = TempDir::new("library-two-windows-move");
    let (mut a, _) = brand(&dir);
    run(&mut a, "library.create", json!({"name": "Client"}));
    let mut b = session(&dir);
    add_color(&mut a, "Brand", "Blue", "#0000ff");
    add_color(&mut a, "Client", "Gray", "#808080");
    let red = json!({"library": "Brand", "items": [{"kind": "color", "item": "Red"}], "to": "Client"});
    run(&mut b, "library.moveItems", red.clone());
    let read = session(&dir);
    assert_eq!(["Brand", "Client"].map(|library| names(&read, library)), ["Blue Logo", "Gray Red"]);

    let e = refused(&mut a, &dir, "library.moveItems", &red);
    assert!(e.contains("`Red` was changed or deleted"), "{e}");
    assert_eq!(names(&a, "Brand"), "Blue Logo");
}

/// A library file that can't be read is not written over: each command that would is an error that names it.
#[test]
fn a_library_file_that_cannot_be_read_stays() {
    let dir = TempDir::new("library-two-windows-unread");
    let (mut s, logo) = brand(&dir);
    run(&mut s, "library.createGroup", json!({"library": "Brand", "name": "Web"}));
    run(&mut s, "library.create", json!({"name": "Client"}));
    add_color(&mut s, "Client", "Gray", "#808080");
    let file = dir.join("Brand.vclibrary");
    std::fs::write(&file, b"{").unwrap();
    let before = s.libraries.all().to_vec();
    let graphic = json!([{"kind": "graphic", "item": logo}]);
    let gray = json!([{"kind": "color", "item": "Gray"}]);
    for (id, p) in [
        ("library.add", json!({"library": "Brand", "kind": "fillColor", "color": "#00ff00"})),
        ("library.rename", json!({"library": "Brand", "name": "Shop"})),
        ("library.renameItem", json!({"library": "Brand", "kind": "graphic", "item": logo, "name": "Mark"})),
        ("library.removeItem", json!({"library": "Brand", "items": graphic})),
        ("library.moveItem", json!({"library": "Brand", "items": graphic, "group": "Web"})),
        ("library.createGroup", json!({"library": "Brand", "name": "New"})),
        ("library.renameGroup", json!({"library": "Brand", "group": "Web", "name": "New"})),
        ("library.moveGroup", json!({"library": "Brand", "group": "Web", "to": 0})),
        ("library.deleteGroup", json!({"library": "Brand", "group": "Web"})),
        ("library.moveItems", json!({"library": "Brand", "items": graphic, "to": "Client"})),
        ("library.moveItems", json!({"library": "Client", "items": gray, "to": "Brand"})),
        ("library.copyItems", json!({"library": "Client", "items": gray, "to": "Brand"})),
        ("swatch.new", json!({"name": "Green", "color": "#00ff00", "addToLibrary": "Brand"})),
    ] {
        let e = refused(&mut s, &dir, id, &p);
        assert!(e.contains("Brand.vclibrary") && e.contains("can't be read"), "{id}: {e}");
        assert_eq!(s.libraries.all(), before, "{id} {p}");
    }
    run(&mut s, "library.delete", json!({"library": "Brand"}));
    assert!(!file.exists());
}

/// A library that the other window changed is deleted once this window has shown what it has now.
#[test]
fn a_library_is_deleted_only_as_it_is_shown() {
    let dir = TempDir::new("library-two-windows-library");
    let (mut a, _) = brand(&dir);
    let mut b = session(&dir);
    add_color(&mut a, "Brand", "Blue", "#0000ff");
    let library = json!({"library": "Brand"});
    let e = refused(&mut b, &dir, "library.delete", &library);
    assert!(e.contains("delete it again"), "{e}");
    assert_eq!(names(&b, "Brand"), "Red Blue Logo");
    run(&mut b, "library.delete", library);
    assert!(files(&dir).is_empty());
}

/// What a file holds says whether the other window changed the library. The file's size and time do not.
#[test]
fn a_change_is_found_by_what_the_file_holds() {
    let dir = TempDir::new("library-two-windows-content");
    let (mut a, _) = brand(&dir);
    let mut b = session(&dir);
    add_color(&mut b, "Brand", "Blue", "#0000ff");
    let file = dir.join("Brand.vclibrary");
    let before = std::fs::metadata(&file).unwrap();
    run(&mut a, "library.renameItem", json!({"library": "Brand", "kind": "color", "item": "Red", "name": "Tan"}));
    std::fs::File::options().write(true).open(&file).unwrap().set_modified(before.modified().unwrap()).unwrap();
    assert_eq!(std::fs::metadata(&file).unwrap().len(), before.len());
    add_color(&mut b, "Brand", "Gray", "#808080");
    assert_eq!(names(&b, "Brand"), "Tan Blue Gray Logo");

    let e = refused(&mut b, &dir, "library.rename", &json!({"library": "Brand", "name": "x".repeat(257)}));
    assert!(e.contains("must be at most 256 characters"), "{e}");

    // A long name is cut when the file is read. Reformatting the JSON keeps the same library.
    let mut library: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    library["name"] = json!("x".repeat(300));
    std::fs::write(&file, serde_json::to_vec(&library).unwrap()).unwrap();
    let mut c = session(&dir);
    assert_eq!(c.libraries.get("Brand").unwrap().name, "x".repeat(256));
    std::fs::write(&file, serde_json::to_vec_pretty(&library).unwrap()).unwrap();
    run(&mut c, "library.delete", json!({"library": "Brand"}));
    assert!(files(&dir).is_empty());
}

/// Saving an edited graphic keeps what the other window saved, and says that it changed another graphic that is open
/// for editing here.
#[test]
fn a_saved_graphic_keeps_what_the_other_window_saved() {
    let dir = TempDir::new("library-two-windows-graphic");
    let (mut a, logo) = brand(&dir);
    let badge = add_graphic(&mut a, "Badge", 30.0);
    let mut b = session(&dir);
    let edit = |s: &mut Session, item: &str| {
        run(s, "library.editGraphic", json!({"library": "Brand", "item": item}));
        run(s, "shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20}));
    };
    edit(&mut b, &badge);
    edit(&mut b, &logo);
    add_color(&mut a, "Brand", "Blue", "#0000ff");
    edit(&mut a, &badge);
    run(&mut a, "document.save", json!({}));

    let saved = run(&mut b, "document.save", json!({}));
    let warnings = saved["warnings"].as_array().unwrap();
    assert!(warnings.len() == 1 && warnings[0].as_str().unwrap().contains("save their documents"), "{saved}");
    let read = session(&dir);
    assert_eq!(names(&read, "Brand"), "Red Blue Logo Badge");
    let [theirs, kept] = [&a, &read].map(|s| s.libraries.get("Brand").unwrap().graphics.clone());
    assert!(kept[1] == theirs[1] && kept[0].data != theirs[0].data, "each window's graphic is saved");
}
