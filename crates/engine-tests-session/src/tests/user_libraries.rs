//! Renaming, deleting and copying in User Defined swatch, brush, symbol and graphic style libraries.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::library_roots::{BRUSHES, Kind, STYLES, SWATCHES, SYMBOLS, folder, run, text};
use crate::cmd::swatchlib::{CHANGED_OUTSIDE, CHANGED_SINCE_LOADED, CONTROL_CHARACTER, FILE_GONE, LibraryChange, READ_ONLY, UserLibraries};
use crate::*;

/// A kind of library with the commands that change its User Defined ones.
struct Changes {
    kind: Kind,
    rename: &'static str,
    delete: &'static str,
    copy: &'static str,
    /// The file holds the library's name; otherwise the file's name is the library's name.
    titled: bool,
}

const KINDS: [Changes; 4] = [
    Changes { kind: SWATCHES, rename: "swatch.library.rename", delete: "swatch.library.delete", copy: "swatch.library.copyToUser", titled: true },
    Changes { kind: BRUSHES, rename: "brush.renameLibrary", delete: "brush.deleteLibrary", copy: "brush.copyLibraryToUser", titled: false },
    Changes { kind: SYMBOLS, rename: "symbol.renameLibrary", delete: "symbol.deleteLibrary", copy: "symbol.copyLibraryToUser", titled: false },
    Changes {
        kind: STYLES,
        rename: "graphicStyle.renameLibrary",
        delete: "graphicStyle.deleteLibrary",
        copy: "graphicStyle.copyLibraryToUser",
        titled: true,
    },
];

fn refused(s: &mut Session, id: &str, p: Value) -> String {
    match s.execute(id, &p) {
        Ok(reply) => panic!("{id} {p} ran: {reply}"),
        Err(e) => e.to_string(),
    }
}

/// The names of the files in `dir`, sorted.
fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

/// The ids and names of the User Defined libraries.
fn user(s: &mut Session, kind: &Kind) -> Vec<(String, String)> {
    let list = run(s, kind.list, json!({}));
    let rows = list["libraries"].as_array().unwrap().iter().filter(|l| l["category"] == "user");
    rows.map(|l| (l["id"].as_str().unwrap().to_string(), l["name"].as_str().unwrap().to_string())).collect()
}

fn pair(id: &str, name: &str) -> (String, String) {
    (id.to_string(), name.to_string())
}

/// A session with User Defined libraries One and Two of `c`'s kind, the test's folder and the user
/// library folder in it.
fn one_and_two(c: &Changes, test: &str) -> (Session, PathBuf, PathBuf) {
    let base = folder(&format!("user-{}-{test}", c.kind.name));
    let dir = base.join("user");
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    (c.kind.add)(&mut s, "First");
    (c.kind.set_user_dir)(&mut s, Some(text(&dir)));
    for name in ["One", "Two"] {
        run(&mut s, c.kind.save, json!({"user": true, "name": name}));
    }
    assert_eq!(files(&dir), [format!("One.{}", c.kind.ext), format!("Two.{}", c.kind.ext)]);
    (s, base, dir)
}

#[test]
fn each_kind_renames_and_deletes_a_user_defined_library() {
    for c in &KINDS {
        let (mut s, base, dir) = one_and_two(c, "change");
        let (kind, ext) = (&c.kind, c.kind.ext);
        let count = |s: &mut Session, id: &str| {
            run(s, kind.list, json!({}))["libraries"].as_array().unwrap().iter().find(|l| l["id"] == id).unwrap()["count"].clone()
        };
        let one = format!("user/One.{ext}");
        let items = count(&mut s, &one);

        let reply = run(&mut s, c.rename, json!({"library": one, "name": "  Brand  "}));
        let brand = format!("user/Brand.{ext}");
        assert_eq!((&reply["library"], &reply["name"], &reply["renamed"]), (&json!(brand), &json!("Brand"), &json!(true)), "{reply}");
        assert_eq!(files(&dir), [format!("Brand.{ext}"), format!("Two.{ext}")]);
        assert_eq!(user(&mut s, kind), [pair(&brand, "Brand"), pair(&format!("user/Two.{ext}"), "Two")]);
        assert_eq!(count(&mut s, &brand), items, "{}: the library keeps its items", kind.name);
        // The former id finds the library.
        assert_eq!(run(&mut s, kind.get, json!({"library": one}))["id"], json!(brand));

        // The same name changes nothing.
        assert_eq!(run(&mut s, c.rename, json!({"library": brand, "name": "Brand"}))["renamed"], json!(false));

        let reply = run(&mut s, c.delete, json!({"library": "brand"}));
        assert_eq!(reply, json!({"library": brand, "name": "Brand", "deleted": true}));
        assert_eq!(files(&dir), [format!("Two.{ext}")]);
        for id in [&one, &brand] {
            refused(&mut s, kind.get, json!({"library": id}));
        }
        // The names are free again, also the first one.
        run(&mut s, c.rename, json!({"library": "Two", "name": "One"}));
        assert_eq!(user(&mut s, kind), [pair(&one, "One")]);
        let _ = std::fs::remove_dir_all(base);
    }
}

/// The renames and deletions are listed in order with the ids of that time, also an id that another library
/// has now.
#[test]
fn renames_and_deletions_are_listed_in_the_order_they_were_made() {
    let (mut s, base, _) = one_and_two(&KINDS[0], "order");
    let id = |name: &str| format!("user/{name}.vcswatches");
    let renamed = |from: &str, to: &str| LibraryChange::Renamed { from: id(from), to: id(to) };
    let deleted = |name: &str| LibraryChange::Deleted { id: id(name) };
    let swap = [("One", "Temp"), ("Two", "One"), ("Temp", "Two")];
    for (from, to) in swap {
        run(&mut s, "swatch.library.rename", json!({"library": id(from), "name": to}));
    }
    assert_eq!(s.swatch_libraries.changes_since(0), swap.map(|(from, to)| renamed(from, to)));
    let count = s.swatch_libraries.changes();
    assert_eq!(s.swatch_libraries.changes_since(count), []);

    // Temp still found the library that is deleted, and One is another one's id.
    run(&mut s, "swatch.library.delete", json!({"library": id("Two")}));
    assert_eq!(s.swatch_libraries.changes_since(count), [deleted("Temp"), deleted("Two")]);
    assert_eq!(s.swatch_libraries.changes_since(u64::MAX), []);
    let _ = std::fs::remove_dir_all(base);
}

/// The former id of a renamed library finds the library that takes the id, and nothing once that
/// library is deleted.
#[test]
fn a_library_that_takes_a_former_id_is_the_one_it_finds() {
    for c in &KINDS {
        let (kind, ext) = (&c.kind, c.kind.ext);
        let (one, two) = (format!("user/One.{ext}"), format!("Two.{ext}"));
        let brand = format!("Brand.{ext}");
        // A library saved under the former name, and another one renamed to it.
        let rows = [
            (kind.save, json!({"user": true, "name": "One"}), vec![brand.clone(), two]),
            (c.rename, json!({"library": "Two", "name": "One"}), vec![brand.clone()]),
        ];
        for (command, params, left) in rows {
            let (mut s, base, dir) = one_and_two(c, "former");
            run(&mut s, c.rename, json!({"library": one, "name": "Brand"}));
            assert_eq!(run(&mut s, kind.get, json!({"library": one}))["id"], json!(format!("user/{brand}")), "{command}");

            assert_eq!(run(&mut s, command, params)["library"], json!(one), "{command}");
            assert_eq!(run(&mut s, kind.get, json!({"library": one}))["id"], json!(one), "{command}");
            let reply = run(&mut s, c.delete, json!({"library": one}));
            assert_eq!(reply, json!({"library": one, "name": "One", "deleted": true}), "{command}");
            assert_eq!(files(&dir), left, "{command}");
            let error = refused(&mut s, kind.get, json!({"library": one}));
            assert!(error.contains(&format!("`{one}`")), "{command}: {error}");
            let _ = std::fs::remove_dir_all(base);
        }
    }
}

#[test]
fn a_copy_by_a_name_that_several_libraries_have_needs_an_id() {
    for c in &KINDS {
        let (mut s, base, dir) = one_and_two(c, "ambiguous");
        let (kind, before) = (&c.kind, files(&dir));
        let [first, second] = [("in", "Second"), ("out", "Third")].map(|(sub, item)| {
            let file = text(&base.join(sub).join(format!("Kit.{}", kind.ext)));
            (kind.add)(&mut s, item);
            run(&mut s, kind.save, json!({"path": file, "name": "Kit"}));
            run(&mut s, kind.load, json!({"path": file}))["library"].as_str().unwrap().to_string()
        });
        assert_ne!(first, second);
        let error = refused(&mut s, c.copy, json!({"library": "kit"}));
        assert!(error.contains(&first) && error.contains(&second), "{}: {error}", kind.name);
        assert_eq!(files(&dir), before, "{}", kind.name);

        // An id is never ambiguous. A User Defined library and a loaded one can share the name too.
        let copied = format!("user/Kit.{}", kind.ext);
        let reply = run(&mut s, c.copy, json!({"library": first}));
        assert_eq!((&reply["library"], &reply["copied"]), (&json!(copied), &json!(true)), "{reply}");
        let after = files(&dir);
        let error = refused(&mut s, c.copy, json!({"library": "Kit"}));
        assert!(error.contains(&copied) && error.contains(&second), "{}: {error}", kind.name);
        assert_eq!(files(&dir), after, "{}", kind.name);
        assert_eq!(run(&mut s, c.copy, json!({"library": second}))["copied"], json!(true), "{}", kind.name);
        assert_eq!(files(&dir).len(), before.len() + 2, "{}", kind.name);
        let _ = std::fs::remove_dir_all(base);
    }
}

#[test]
fn a_rename_takes_only_a_name_that_is_free_and_fits() {
    for c in &KINDS {
        let (mut s, base, dir) = one_and_two(c, "names");
        let (kind, ext) = (&c.kind, c.kind.ext);
        let before = files(&dir);
        let built_in = run(&mut s, kind.list, json!({}))["libraries"][0]["name"].as_str().unwrap().to_string();
        let long = "x".repeat(257);
        let rows = [
            (json!({"library": "One", "name": "tWO"}), "another library is named `Two`"),
            (json!({"library": "One", "name": built_in.to_uppercase()}), "another library is named"),
            (json!({"library": "One", "name": " "}), "missing `name`"),
            (json!({"library": "One"}), "missing `name`"),
            (json!({"library": "One", "name": long}), "`name` must be at most 256 characters"),
            (json!({"library": "One", "name": "a\nb"}), CONTROL_CHARACTER),
            (json!({"library": "One", "name": 5}), "`name` must be a string"),
            (json!({"library": "None", "name": "Brand"}), "`None`"),
        ];
        for (params, why) in rows {
            let error = refused(&mut s, c.rename, params.clone());
            assert!(error.contains(why), "{} {params}: {error}", kind.name);
        }
        assert_eq!(files(&dir), before);

        // Another case of its own name, also where the file system takes both for one file.
        run(&mut s, c.rename, json!({"library": "One", "name": "ONE"}));
        assert_eq!(files(&dir), [format!("ONE.{ext}"), format!("Two.{ext}")]);
        assert_eq!(user(&mut s, kind)[0], pair(&format!("user/ONE.{ext}"), "ONE"));

        // Characters that a file name can't have.
        let reply = run(&mut s, c.rename, json!({"library": "ONE", "name": "A/B: C"}));
        assert_eq!(files(&dir), [format!("A-B- C.{ext}"), format!("Two.{ext}")]);
        let shown = if c.titled { "A/B: C" } else { "A-B- C" };
        assert_eq!(reply["name"], shown, "{}", kind.name);
        assert_eq!(user(&mut s, kind)[0].1, shown);

        // The longest names, in bytes of one and of two each: the file's name is cut.
        for letter in ["x", "é"] {
            let long = letter.repeat(256);
            let library = user(&mut s, kind).into_iter().find(|(_, name)| name != "Two").unwrap().0;
            let reply = run(&mut s, c.rename, json!({"library": library, "name": long}));
            let name = reply["name"].as_str().unwrap();
            if c.titled {
                assert_eq!(name, long);
            } else {
                assert!(long.starts_with(name) && name.len() > 200, "{}: {name}", kind.name);
            }
            assert_eq!(files(&dir).len(), 2);
            assert!(files(&dir).iter().all(|file| file.len() <= 240), "{}", kind.name);
        }
        let _ = std::fs::remove_dir_all(base);
    }
}

/// While the folder can't be read, no library counts as gone.
#[cfg(unix)]
#[test]
fn a_library_stays_listed_while_its_folder_cant_be_read() {
    for c in &KINDS {
        let (mut s, base, dir) = one_and_two(c, "folder");
        let away = base.join("away");
        std::fs::rename(&dir, &away).unwrap();
        // A file in place of the folder is an error for every user, root included.
        std::fs::write(&dir, "no folder").unwrap();
        for (command, params) in [(c.rename, json!({"library": "One", "name": "Brand"})), (c.delete, json!({"library": "One"}))] {
            let error = refused(&mut s, command, params);
            assert!(error.contains("the user library folder can't be read"), "{command}: {error}");
        }
        std::fs::remove_file(&dir).unwrap();
        std::fs::rename(&away, &dir).unwrap();
        assert_eq!(run(&mut s, c.delete, json!({"library": "One"}))["deleted"], json!(true));
        let _ = std::fs::remove_dir_all(base);
    }
}

#[test]
fn a_deletion_of_one_version_leaves_another_version() {
    let (mut s, base, dir) = one_and_two(&KINDS[0], "version");
    let before = files(&dir);
    let [one, two] = ["One", "Two"].map(|name| s.swatch_libraries.version(&format!("user/{name}.vcswatches")).unwrap());
    for (version, why) in [(json!(two), CHANGED_OUTSIDE), (json!("12ab"), "`sha256` must be 64"), (json!(7), "`sha256` must be a string")] {
        let error = refused(&mut s, "swatch.library.delete", json!({"library": "One", "sha256": version}));
        assert!(error.contains(why), "{version}: {error}");
        assert_eq!(files(&dir), before);
    }
    run(&mut s, "swatch.library.delete", json!({"library": "One", "sha256": one.to_uppercase()}));
    assert_eq!(files(&dir), ["Two.vcswatches"]);
    let _ = std::fs::remove_dir_all(base);
}

/// The copy holds what was loaded: a file saved again since then has to be loaded again.
#[test]
fn a_library_file_changed_since_it_was_loaded_is_not_copied() {
    for c in &KINDS {
        let (mut s, base, dir) = one_and_two(c, "loaded");
        let (kind, before) = (&c.kind, files(&dir));
        let file = base.join("in").join(format!("Kit.{}", kind.ext));
        let save = |s: &mut Session, item: &str| {
            (kind.add)(s, item);
            run(s, kind.save, json!({"path": text(&file), "name": "Kit"}));
        };
        save(&mut s, "Second");
        let loaded = run(&mut s, kind.load, json!({"path": text(&file)}))["library"].clone();
        save(&mut s, "Third");
        let error = refused(&mut s, c.copy, json!({"library": loaded}));
        assert!(error.contains(CHANGED_SINCE_LOADED), "{}: {error}", kind.name);
        assert_eq!(files(&dir), before);

        let loaded = run(&mut s, kind.load, json!({"path": text(&file)}))["library"].clone();
        assert_eq!(run(&mut s, c.copy, json!({"library": loaded}))["copied"], json!(true));
        assert_eq!(std::fs::read(dir.join(format!("Kit.{}", kind.ext))).unwrap(), std::fs::read(&file).unwrap());
        let _ = std::fs::remove_dir_all(base);
    }
}

#[test]
fn a_file_changed_or_gone_since_it_was_listed_is_not_touched() {
    for c in &KINDS {
        let (mut s, base, dir) = one_and_two(c, "outside");
        let (kind, ext) = (&c.kind, c.kind.ext);
        let path = dir.join(format!("One.{ext}"));
        (kind.add)(&mut s, "Second");
        for (command, params, from) in [(c.rename, json!({"library": "One", "name": "Brand"}), "a"), (c.delete, json!({"library": "One"}), "b")] {
            // Another program writes other contents under the same name.
            let other = base.join(from).join(format!("One.{ext}"));
            run(&mut s, kind.save, json!({"path": text(&other), "name": "One"}));
            let bytes = std::fs::read(&other).unwrap();
            assert_ne!(bytes, std::fs::read(&path).unwrap_or_default());
            std::fs::write(&path, &bytes).unwrap();
            let error = refused(&mut s, command, params.clone());
            assert!(error.contains(CHANGED_OUTSIDE), "{command}: {error}");
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "{command}");
            // The library was listed again, so the next try goes through.
            run(&mut s, command, params);
            assert!(!path.exists(), "{command}");
            if command == c.rename {
                run(&mut s, command, json!({"library": "Brand", "name": "One"}));
                (kind.add)(&mut s, "Third");
            }
        }
        let two = dir.join(format!("Two.{ext}"));
        std::fs::remove_file(&two).unwrap();
        let error = refused(&mut s, c.rename, json!({"library": "Two", "name": "Brand"}));
        assert!(error.contains(FILE_GONE), "{error}");
        assert!(user(&mut s, kind).is_empty(), "{}: One was deleted and the file of Two is gone", kind.name);

        // Deleting a library whose file is gone takes it off the list.
        run(&mut s, kind.save, json!({"user": true, "name": "Two"}));
        std::fs::remove_file(&two).unwrap();
        assert_eq!(run(&mut s, c.delete, json!({"library": "Two"}))["deleted"], json!(false));
        refused(&mut s, kind.get, json!({"library": "Two"}));
        let _ = std::fs::remove_dir_all(base);
    }
}

#[test]
fn a_read_only_file_stays_and_its_library_stays_listed() {
    let set = |path: &Path, on: bool| {
        let mut permissions = std::fs::metadata(path).unwrap().permissions();
        permissions.set_readonly(on);
        std::fs::set_permissions(path, permissions).unwrap();
    };
    for c in &KINDS {
        let (mut s, base, dir) = one_and_two(c, "read-only");
        let before = files(&dir);
        let path = dir.join(&before[0]);
        set(&path, true);
        for (command, params) in [(c.rename, json!({"library": "One", "name": "Brand"})), (c.delete, json!({"library": "One"}))] {
            let error = refused(&mut s, command, params);
            assert!(error.contains(READ_ONLY) && error.contains(&before[0]), "{command}: {error}");
            assert!(!error.contains(&text(&dir)), "the error names the file without its folder: {error}");
            assert_eq!(files(&dir), before, "{command}");
            assert_eq!(user(&mut s, &c.kind).len(), 2, "{command}");
        }
        set(&path, false);
        run(&mut s, c.delete, json!({"library": "One"}));
        assert_eq!(files(&dir), before[1..]);
        let _ = std::fs::remove_dir_all(base);
    }
}

#[test]
fn built_in_and_loaded_libraries_are_neither_renamed_nor_deleted() {
    for c in &KINDS {
        let (mut s, base, dir) = one_and_two(c, "kinds");
        let (kind, before) = (&c.kind, files(&dir));
        let file = base.join("in").join(format!("Kit.{}", kind.ext));
        (kind.add)(&mut s, "Second");
        run(&mut s, kind.save, json!({"path": text(&file), "name": "Kit"}));
        let loaded = run(&mut s, kind.load, json!({"path": text(&file)}))["library"].clone();
        let built_in = run(&mut s, kind.list, json!({}))["libraries"][0]["id"].clone();
        for (library, why) in [(&built_in, "is a built-in library"), (&loaded, "is a loaded library")] {
            for (command, params) in [(c.rename, json!({"library": library, "name": "Brand"})), (c.delete, json!({"library": library}))] {
                let error = refused(&mut s, command, params);
                assert!(error.contains(why), "{command} {library}: {error}");
            }
        }
        assert!(file.exists());
        assert_eq!(files(&dir), before);

        // Copied into the folder, the loaded library is User Defined, and its loaded id finds it there.
        assert!(refused(&mut s, c.copy, json!({"library": built_in})).contains("built in"));
        let copy = run(&mut s, c.copy, json!({"library": loaded}));
        assert_eq!((&copy["library"], &copy["copied"]), (&json!(format!("user/Kit.{}", kind.ext)), &json!(true)), "{copy}");
        assert_eq!(std::fs::read(dir.join(format!("Kit.{}", kind.ext))).unwrap(), std::fs::read(&file).unwrap());
        run(&mut s, c.rename, json!({"library": loaded, "name": "Brand"}));
        assert_eq!(run(&mut s, kind.get, json!({"library": loaded}))["name"], "Brand");
        run(&mut s, c.delete, json!({"library": loaded}));
        refused(&mut s, kind.get, json!({"library": loaded}));
        assert_eq!(files(&dir), before);
        assert!(file.exists(), "the file it was loaded from stays");

        // Without a folder there is nothing to change.
        (kind.set_user_dir)(&mut s, None);
        for command in [c.rename, c.delete, c.copy] {
            assert!(refused(&mut s, command, json!({"library": built_in})).contains("no user library folder here"), "{command}");
        }
        let _ = std::fs::remove_dir_all(base);
    }
}

/// A former id finds its library also when several other libraries have that text as their name.
#[test]
fn a_former_id_comes_before_libraries_named_like_it() {
    let (mut s, base, dir) = one_and_two(&KINDS[0], "named-like-an-id");
    let former = "user/One.vcswatches";
    run(&mut s, "swatch.library.rename", json!({"library": former, "name": "Brand"}));
    for file in ["A.gpl", "B.gpl"] {
        let data = format!("GIMP Palette\nName: {former}\n1 2 3\tInk\n");
        let reply = run(&mut s, "swatch.library.load", json!({"data": data, "name": file}));
        assert_eq!((&reply["library"], &reply["name"]), (&json!(format!("loaded/{file}")), &json!(former)));
    }
    let reply = run(&mut s, "swatch.library.copyToUser", json!({"library": former}));
    assert_eq!((&reply["library"], &reply["copied"]), (&json!("user/Brand.vcswatches"), &json!(false)), "{reply}");
    let reply = run(&mut s, "swatch.library.rename", json!({"library": former, "name": "Inks"}));
    assert_eq!(reply["library"], "user/Inks.vcswatches");
    assert_eq!(run(&mut s, "swatch.library.delete", json!({"library": former}))["library"], "user/Inks.vcswatches");
    assert_eq!(files(&dir), ["Two.vcswatches"]);
    // The id finds no library now, so the text is a name that two libraries have.
    let error = refused(&mut s, "swatch.library.copyToUser", json!({"library": former}));
    assert!(error.contains("loaded/A.gpl, loaded/B.gpl"), "{error}");
    let _ = std::fs::remove_dir_all(base);
}

/// The name in a file changes, and every other byte stays: line ends, comments, unknown keys and the
/// keys that are not the library's own name.
#[test]
fn a_rename_changes_the_name_in_a_file_and_nothing_else() {
    let (mut s, base, dir) = one_and_two(&KINDS[0], "bytes");
    let native = std::fs::read_to_string(dir.join("One.vcswatches")).unwrap();
    let rest = native.trim_start().strip_prefix('{').unwrap();
    assert!(rest.contains("\"One\""), "{rest}");
    let before = "\u{feff}{ \"note\": {\"name\": \"One\", \"n\": [1, true]},";
    let json_new = format!("{before}{}", rest.replacen("\"One\"", "\"Say \\\"hi\\\"\"", 1));
    let rows = [
        ("A.vcswatches", format!("{before}{rest}"), json_new),
        (
            "B.gpl",
            "GIMP Palette\r\nName: Old\r\n# Name: a comment\r\n255 0 0\tRed\r\n".into(),
            "GIMP Palette\r\nName: Say \"hi\"\r\n# Name: a comment\r\n255 0 0\tRed\r\n".into(),
        ),
        // The last name counts.
        (
            "C.gpl",
            "GIMP Palette\nName: First\nName: Last\nName:\n1 2 3\tInk\n".into(),
            "GIMP Palette\nName: First\nName: Say \"hi\"\nName:\n1 2 3\tInk\n".into(),
        ),
        ("D.gpl", "GIMP Palette\n1 2 3\tInk".into(), "GIMP Palette\nName: Say \"hi\"\n1 2 3\tInk".into()),
        // The white space around the title and before the header stays.
        ("E.gpl", "\u{a0}GIMP Palette\n \tName:\tOld  \n1 2 3\tInk\n".into(), "\u{a0}GIMP Palette\n \tName:\tSay \"hi\"  \n1 2 3\tInk\n".into()),
        ("F.gpl", "GIMP Palette\r\nName:\r\n1 2 3\tInk\r\n".into(), "GIMP Palette\r\nName: Say \"hi\"\r\n1 2 3\tInk\r\n".into()),
        ("G.gpl", "GIMP Palette\nName:\t \n1 2 3\tInk\n".into(), "GIMP Palette\nName:\t Say \"hi\"\n1 2 3\tInk\n".into()),
        // A byte order mark is no white space, so it is part of the title.
        ("H.gpl", "GIMP Palette\nName: Old\u{feff}\n1 2 3\tInk\n".into(), "GIMP Palette\nName: Say \"hi\"\n1 2 3\tInk\n".into()),
    ];
    for (file, old, new) in rows {
        std::fs::write(dir.join(file), &old).unwrap();
        run(&mut s, "swatch.library.list", json!({}));
        let reply = run(&mut s, "swatch.library.rename", json!({"library": format!("user/{file}"), "name": "Say \"hi\""}));
        assert_eq!(reply["name"], "Say \"hi\"", "{file}");
        let now = dir.join(reply["library"].as_str().unwrap().strip_prefix("user/").unwrap());
        assert_eq!(std::fs::read_to_string(&now).unwrap(), new, "{file}");
        assert!(!dir.join(file).exists(), "{file}");
        std::fs::remove_file(now).unwrap();
    }
    let _ = std::fs::remove_dir_all(base);
}

/// A swatch or graphic style library file with bytes that are not UTF-8 is listed, and a rename
/// changes its name and keeps those bytes.
#[test]
fn a_rename_keeps_bytes_that_are_not_utf8() {
    for c in [&KINDS[0], &KINDS[3]] {
        let (mut s, base, dir) = one_and_two(c, "not-utf8");
        let ext = c.kind.ext;
        let native = std::fs::read_to_string(dir.join(format!("One.{ext}"))).unwrap();
        let (head, tail) = native.split_once("\"One\"").unwrap();
        let head = head.trim_start().strip_prefix('{').unwrap();
        let tail = tail.trim_end().strip_suffix('}').unwrap();
        // A lone byte, a cut character and bytes that begin none, before, in and after the name.
        let file = |name: &[u8]| {
            let before: &[u8] = b"{\"before\": \"caf\xe9 \xf0\x9f \xff\xfe\",";
            [before, head.as_bytes(), name, tail.as_bytes(), b",\"after\": \"\xe9\xe9\"}"].concat()
        };
        std::fs::write(dir.join(format!("One.{ext}")), file(b"\"On\xe9\"")).unwrap();
        let one = format!("user/One.{ext}");
        assert_eq!(user(&mut s, &c.kind)[0], pair(&one, "On\u{fffd}"));

        let reply = run(&mut s, c.rename, json!({"library": one, "name": "Brand"}));
        assert_eq!((&reply["library"], &reply["name"]), (&json!(format!("user/Brand.{ext}")), &json!("Brand")));
        assert!(std::fs::read(dir.join(format!("Brand.{ext}"))).unwrap() == file(b"\"Brand\""), "{}: only the name changed", c.kind.name);
        assert_eq!(files(&dir), [format!("Brand.{ext}"), format!("Two.{ext}")]);
        let _ = std::fs::remove_dir_all(base);
    }
}

/// A name for two libraries in files of different formats needs an id, a file of another library is
/// never replaced, and a library in a format that holds no name is named after its file.
#[test]
fn files_of_other_libraries_stay_when_a_name_makes_the_same_file() {
    let (mut s, base, dir) = one_and_two(&KINDS[0], "same-file");
    let palette = |name: &str| format!("GIMP Palette\nName: {name}\n1 2 3\tInk\n");
    // Its file has the name that the next library asks for.
    std::fs::write(dir.join("Brand.gpl"), palette("Something Else")).unwrap();
    std::fs::write(dir.join("Three.gpl"), palette("Three")).unwrap();
    run(&mut s, "swatch.library.save", json!({"user": true, "name": "Four", "format": "ase"}));
    run(&mut s, "swatch.library.save", json!({"user": true, "name": "Five", "format": "ase"}));
    let reply = run(&mut s, "swatch.library.rename", json!({"library": "Three", "name": "Brand"}));
    assert_eq!((&reply["library"], &reply["name"]), (&json!("user/Brand 2.gpl"), &json!("Brand")));
    assert_eq!(std::fs::read_to_string(dir.join("Brand.gpl")).unwrap(), palette("Something Else"));
    // The file of an .ase library is its name, and its bytes stay as they are.
    let bytes = std::fs::read(dir.join("Four.ase")).unwrap();
    assert!(refused(&mut s, "swatch.library.rename", json!({"library": "Four", "name": "five"})).contains("`Five`"));
    let reply = run(&mut s, "swatch.library.rename", json!({"library": "Four", "name": "Inks"}));
    assert_eq!((&reply["library"], &reply["name"]), (&json!("user/Inks.ase"), &json!("Inks")));
    assert_eq!(std::fs::read(dir.join("Inks.ase")).unwrap(), bytes);

    std::fs::write(dir.join("Inks.gpl"), palette("Inks")).unwrap();
    run(&mut s, "swatch.library.list", json!({}));
    let before = files(&dir);
    let error = refused(&mut s, "swatch.library.delete", json!({"library": "Inks"}));
    assert!(error.contains("user/Inks.ase, user/Inks.gpl"), "{error}");
    assert_eq!(files(&dir), before);
    run(&mut s, "swatch.library.delete", json!({"library": "user/Inks.gpl"}));
    assert!(dir.join("Inks.ase").exists() && !dir.join("Inks.gpl").exists());
    let _ = std::fs::remove_dir_all(base);
}
