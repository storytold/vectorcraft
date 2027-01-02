//! Every-command sweep: each registered command, in three fixture states, with `{}` and with fuzzed
//! junk params, must return Ok or Err (never panic), never leave an interaction open, and never
//! corrupt the tree.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use serde_json::{Value, json};
use vectorcraft_engine::cmd::{Location, ParamsPlace};
use vectorcraft_engine::{Session, command_specs};
use vectorcraft_testkit::catch_quiet;
use vectorcraft_testkit::fixtures::Fixture;
use vectorcraft_testkit::invariants::{check_all, check_session, doc_json};
use vectorcraft_testkit::strategies::{command_param_keys, junk_params_for_command, junk_values, param_keys, safe_value_for_command};

/// Commands that replace/close the active document or touch the filesystem are fine to call, but
/// their file and folder params are redirected into the test's temp dir `dir` (`safe_value_for_command`,
/// which `junk_params_for_command` applies, by the keys the command catalog names as files and folders).
fn safe_path(dir: &std::path::Path) -> String {
    dir.join("out.bin").to_string_lossy().to_string()
}

/// `r`, after failing the case if the command panicked. The engine's guard reports a panic as
/// `EngineError::Internal`.
fn no_panic(r: Result<Value, vectorcraft_engine::EngineError>) -> Result<Value, vectorcraft_engine::EngineError> {
    if let Err(vectorcraft_engine::EngineError::Internal { cmd, msg }) = &r {
        panic!("{cmd} panicked: {msg}");
    }
    r
}

/// Run one call; returns a failure description or None.
fn probe(fx: Fixture, id: &str, params: &Value) -> Option<String> {
    probe_and_compare(fx, id, params, false).0
}

/// Run one call as [`probe`] does, returning its failure description, and with `compare`, also
/// `id params [fixture]` when the call changed the session's [`tool_edit_state`], panic or not.
fn probe_and_compare(fx: Fixture, id: &str, params: &Value, compare: bool) -> (Option<String>, Option<String>) {
    let mut s = fx.session();
    let before = compare.then(|| tool_edit_state(&s));
    let r = catch_quiet(|| no_panic(s.execute(id, params)));
    let changed = before.filter(|b| tool_edit_state(&s) != *b).map(|_| format!("{id} {params} [{fx:?}]"));
    let failure = match r {
        Err(msg) => Some(format!("PANIC {id} {params} [{fx:?}]: {msg}")),
        Ok(_) => {
            if s.in_interaction() {
                Some(format!("{id} {params} [{fx:?}]: left an interaction open"))
            } else {
                check_session(&s).err().map(|e| format!("{id} {params} [{fx:?}]: {e}"))
            }
        }
    };
    (failure, changed)
}

#[test]
fn registry_is_well_formed() {
    let specs = command_specs();
    assert!(specs.len() > 150, "only {} commands", specs.len());
    let mut ids = std::collections::HashSet::new();
    for c in specs {
        assert!(ids.insert(c.id), "duplicate command id {}", c.id);
        assert!(!c.label.is_empty(), "{} has no label", c.id);
        assert!(c.params.starts_with('{') || c.params.starts_with("same as"), "{}: params doc `{}`", c.id, c.params);
        assert!(c.id.contains('.'), "{}: ids are namespaced", c.id);
    }
    // Every command reports enablement without a document.
    let s = Session::new();
    for info in s.commands() {
        assert_eq!(info.enabled, info.disabled_reason.is_none(), "{}", info.id);
    }
}

#[test]
fn every_command_with_empty_params_in_every_fixture() {
    let mut failures = vec![];
    for fx in Fixture::ALL {
        for c in command_specs() {
            if let Some(f) = probe(fx, c.id, &json!({})) {
                failures.push(f);
            }
        }
    }
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn every_command_without_a_document() {
    let mut failures = vec![];
    for c in command_specs() {
        let mut s = Session::new();
        match catch_quiet(|| no_panic(s.execute(c.id, &json!({})))) {
            Err(p) => failures.push(format!("PANIC {} with no document: {p}", c.id)),
            // Anything that needs a document must say so via enablement, not fail later.
            Ok(Err(vectorcraft_engine::EngineError::NoDocument)) => failures.push(format!("{}: enabled without a document but needs one", c.id)),
            Ok(_) => {}
        }
        if s.in_interaction() {
            failures.push(format!("{}: interaction left open", c.id));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Regression: huge column counts used to panic with `capacity overflow`; in every layout and
/// order (#681), with huge and negative spacing too, and with `indices` and `at`.
#[test]
fn artboard_rearrange_huge_columns() {
    for fx in Fixture::ALL {
        for layout in ["gridByRow", "gridByColumn", "row", "column"] {
            for order in ["leftToRight", "rightToLeft"] {
                for (cols, spacing) in [(json!(u64::MAX), json!(1e308)), (json!(1e308), json!(-1e308)), (json!(0), json!(0)), (json!(-5), json!(20))]
                {
                    let p = json!({ "layout": layout, "order": order, "columns": cols, "spacing": spacing });
                    assert_eq!(probe(fx, "artboard.rearrange", &p), None);
                }
            }
        }
        // Listed artboards, out of range, and the grid's top-left at the far ends of the plane.
        for (indices, at) in [(json!([0]), json!([1e308, -1e308])), (json!([0, u64::MAX]), json!([0, 0])), (json!([]), json!([-1e308, 1e308]))] {
            let p = json!({ "indices": indices, "at": at, "columns": u64::MAX, "spacing": 1e308 });
            assert_eq!(probe(fx, "artboard.rearrange", &p), None);
        }
    }
}

#[test]
fn bug_huge_transform_makes_document_unloadable() {
    for (id, p) in [
        ("object.scale", json!({"sx": 1e308})),
        ("object.transformEach", json!({"scaleH": 1e308})),
        ("object.distributeSpacing", json!({"spacing": 1e308})),
        ("object.pushTogether", json!({"spacing": 1e308})),
    ] {
        let mut s = Fixture::Multi.session();
        if no_panic(s.execute(id, &p)).is_ok() {
            vectorcraft_testkit::invariants::check_native_roundtrip(&s.doc().unwrap().doc).unwrap_or_else(|e| panic!("{id} {p}: {e}"));
        }
    }
}

/// Distribute with a huge spacing from each of the three selected objects as the key object leaves
/// a document that saves and opens again.
#[test]
fn distribute_with_a_huge_spacing_from_the_key_object() {
    for key in 0..3 {
        for p in [json!({"horizontal": "left", "spacing": 1e308}), json!({"vertical": "bottom", "spacing": -1e308})] {
            let mut s = Fixture::Multi.session();
            let id = s.doc().unwrap().selection.objects[key];
            s.execute("select.key", &json!({"id": id.0})).unwrap();
            if no_panic(s.execute("object.distribute", &p)).is_ok() {
                check_session(&s).unwrap_or_else(|e| panic!("key {key}, {p}: {e}"));
                vectorcraft_testkit::invariants::check_native_roundtrip(&s.doc().unwrap().doc).unwrap_or_else(|e| panic!("key {key}, {p}: {e}"));
            }
        }
    }
}

#[test]
fn distribute_with_a_huge_spacing_from_a_key_guide() {
    for (vertical, pos) in [(true, 50.0), (true, 10000.0), (false, -10000.0)] {
        for p in [json!({"horizontal": "left", "spacing": 1e308}), json!({"vertical": "bottom", "spacing": -1e308})] {
            let mut s = Fixture::Multi.session();
            s.execute("guide.add", &json!({"vertical": vertical, "pos": pos})).unwrap();
            s.execute("guide.select", &json!({"indexes": [0], "toggle": true})).unwrap();
            s.execute("select.key", &json!({"guide": 0})).unwrap();
            if no_panic(s.execute("object.distribute", &p)).is_ok() {
                check_session(&s).unwrap_or_else(|e| panic!("guide at {pos}, {p}: {e}"));
                vectorcraft_testkit::invariants::check_native_roundtrip(&s.doc().unwrap().doc).unwrap_or_else(|e| panic!("guide at {pos}, {p}: {e}"));
            }
        }
    }
}

#[test]
fn distribute_guides_selected_alone_with_a_huge_spacing() {
    for (cmd, p) in [
        ("object.distributeSpacing", json!({"axis": "horizontal", "spacing": 1e308})),
        ("object.distributeSpacing", json!({"axis": "vertical", "spacing": -1e308})),
        ("object.distribute", json!({"horizontal": "center", "to": "artboard", "artboard": 99})),
    ] {
        let mut s = Fixture::Empty.session();
        for (v, pos) in [(true, 10.0), (true, 20.0), (true, 9000.0), (false, -9000.0), (false, 0.0)] {
            s.execute("guide.add", &json!({"vertical": v, "pos": pos})).unwrap();
        }
        s.execute("guide.select", &json!({"indexes": [0, 1, 2, 3, 4]})).unwrap();
        if no_panic(s.execute(cmd, &p)).is_ok() {
            check_session(&s).unwrap_or_else(|e| panic!("{cmd} {p}: {e}"));
            vectorcraft_testkit::invariants::check_native_roundtrip(&s.doc().unwrap().doc).unwrap_or_else(|e| panic!("{cmd} {p}: {e}"));
        }
    }
}

#[test]
fn bug_artboard_huge_props_break_svg() {
    for key in ["x", "y", "width", "height"] {
        let mut s = Fixture::Single.session();
        let p = json!({"index": 0, key: 1e308});
        if no_panic(s.execute("artboard.setProps", &p)).is_ok() {
            vectorcraft_testkit::invariants::check_svg_roundtrip(&s.doc().unwrap().doc).unwrap_or_else(|e| panic!("{p}: {}", &e[..e.len().min(200)]));
        }
    }
}

/// Commands too slow to fuzz exhaustively get a reduced junk set (they still run).
fn heavy(id: &str) -> bool {
    id.starts_with("document.serialize") || id.starts_with("document.export") || id == "document.open"
}

/// Is `p` a params object with `k` as its only key?
fn sends_alone(p: &Value, k: &str) -> bool {
    p.as_object().is_some_and(|o| o.len() == 1 && o.contains_key(k))
}

/// The junk params the sweeps send `c`: all of them, or for a [`heavy`] command the first 12 and,
/// for each key the command catalog names as a file or folder that no case among those sends alone
/// ([`sends_alone`]), the first case that sends a string under it alone (or any value when none
/// does).
fn junk_cases(c: &vectorcraft_engine::CommandSpec, path: &str) -> Vec<Value> {
    let mut cases = junk_params_for_command(c, path);
    if heavy(c.id) {
        let rest = cases.split_off(cases.len().min(12));
        for (k, _) in vectorcraft_engine::cmd::location_keys(c) {
            if cases.iter().any(|p| sends_alone(p, k)) {
                continue;
            }
            let alone = || rest.iter().filter(|p| sends_alone(p, k));
            let found = alone().find(|p| p.get(k).is_some_and(Value::is_string)).or_else(|| alone().next());
            if let Some(p) = found {
                cases.push(p.clone());
            }
        }
    }
    cases
}

/// Every command with every junk case in every fixture: no panic, no interaction left open and no
/// broken invariant ([`probe`]). In `Single` and `Multi`, every command that runs at once while the
/// active tool computes an edit on another thread (it does not `waits_for_tool_edit`) also leaves
/// the documents' revisions and selections, the active document and the current paint as they were
/// ([`tool_edit_state`]), as `commands_that_do_not_wait_for_a_tool_edit_change_no_document` checks
/// for the cases that turn each option on and off.
#[test]
fn every_command_with_junk_params() {
    let dir = vectorcraft_testkit::TempDir::new("sweep");
    let path = safe_path(&dir);
    let mut failures = vec![];
    let mut changed = vec![];
    let mut calls = 0usize;
    for fx in Fixture::ALL {
        for c in command_specs() {
            let compare = matches!(fx, Fixture::Single | Fixture::Multi) && !vectorcraft_engine::waits_for_tool_edit(c.id);
            let cases = junk_cases(c, &path);
            for p in &cases {
                calls += 1;
                let (failure, change) = probe_and_compare(fx, c.id, p, compare);
                failures.extend(failure);
                changed.extend(change);
            }
        }
    }
    assert!(calls > 5_000, "only {calls} calls");
    failures.sort();
    failures.dedup();
    changed.sort();
    changed.dedup_by(|a, b| a.split(' ').next() == b.split(' ').next());
    assert!(
        failures.is_empty() && changed.is_empty(),
        "{} failures (of {calls} calls):\n{}\n{} commands change a document without waiting for a tool edit:\n{}",
        failures.len(),
        failures.iter().take(60).cloned().collect::<Vec<_>>().join("\n"),
        changed.len(),
        changed.join("\n")
    );
}

/// Each document's uid, revision and selected ids, the active document and the current paint.
type ToolEditState = (Vec<(u64, u64, Vec<u64>)>, Option<usize>, vectorcraft_tools::PaintDefaults);

/// What a command that runs while the active tool computes an edit on another thread must leave
/// as it was: every document's revision and selection, which document is active, and the current
/// paint.
fn tool_edit_state(s: &Session) -> ToolEditState {
    let docs = s.documents().iter().map(|d| (d.uid, d.revision, d.selection.objects.iter().map(|i| i.0).collect())).collect();
    (docs, s.active_index(), s.paint.clone())
}

/// The params the tool-edit sweep sends `c` beyond its junk cases, which the junk sweep checks:
/// each documented key turned on and off, with a string under a file or folder key replaced by a
/// location inside `path`'s folder.
fn option_cases(c: &vectorcraft_engine::CommandSpec, path: &str) -> Vec<Value> {
    let mut cases = vec![];
    for k in command_param_keys(c) {
        for v in [json!(true), json!(false), json!(1), json!("on")] {
            cases.push(json!({ k.as_str(): safe_value_for_command(c, &k, &v, path) }));
        }
    }
    // Find Objects selects only with a filter, which one key at a time does not give it.
    if c.id == "document.find" {
        cases.extend([json!({"kind": "Path", "select": true}), json!({"name": "no such name", "select": true})]);
    }
    cases
}

/// The strings in `v`, the value at `at` (found at `place`) in a case of command `id`, that name a
/// place on disk outside `dir`, as `id at: value`: `v` itself and the members of arrays in it when
/// `named` (it is under a key that names a file or folder), and in objects at any depth, the values
/// under such keys as the command reads them (`vectorcraft_engine::cmd::ParamsPlace`).
fn outside_locations(
    id: &str,
    at: &str,
    v: &Value,
    place: ParamsPlace,
    named: bool,
    dir: &std::path::Path,
    out: &mut std::collections::BTreeSet<String>,
) {
    match v {
        Value::String(s) if named && !std::path::Path::new(s).starts_with(dir) => {
            out.insert(format!("{id} {at}: {v}"));
        }
        Value::Array(a) => {
            let step = ParamsPlace::step(a);
            for (i, x) in a.iter().enumerate() {
                outside_locations(id, &format!("{at}[{i}]"), x, place.item(i, step), named, dir, out);
            }
        }
        Value::Object(o) => {
            let carried = ParamsPlace::carried(o);
            for (k, x) in o {
                let (below, location) = place.member(k, carried);
                outside_locations(id, &format!("{at}.{k}"), x, below, location.is_some(), dir, out);
            }
        }
        _ => {}
    }
}

/// Every string the sweeps send under a key that names a file or folder, in the command catalog
/// (`vectorcraft_engine::cmd::location_keys`, so a command added later is checked too) or inside
/// an object or an array at any depth, is inside the sweep's temp folder, so no run reads or
/// writes in the working directory. `every_command_with_junk_params` sends every such key of every
/// command alone in at least one case ([`junk_cases`]). Which catalog keys name a file or folder is
/// checked on its own by [`catalog_path_keys_match_location_policy`].
#[test]
fn sweep_cases_name_files_only_inside_the_temp_folder() {
    let dir = vectorcraft_testkit::TempDir::new("sweep");
    let path = safe_path(&dir);
    let mut unsent = vec![];
    let mut outside = std::collections::BTreeSet::new();
    for c in command_specs() {
        let keys = vectorcraft_engine::cmd::location_keys(c);
        let run = junk_cases(c, &path);
        for (k, _) in &keys {
            if !run.iter().any(|p| sends_alone(p, k)) {
                unsent.push(format!("{} {k}", c.id));
            }
        }
        let mut cases = junk_params_for_command(c, &path);
        cases.extend(option_cases(c, &path));
        cases.extend(serializable_cases(c, &path));
        for p in &cases {
            let Some(o) = p.as_object() else { continue };
            for (k, v) in o {
                let (below, location) = ParamsPlace::top(Some(c)).member(k, None);
                outside_locations(c.id, k, v, below, location.is_some(), &dir, &mut outside);
            }
        }
    }
    assert!(unsent.is_empty(), "every_command_with_junk_params sends no case for {unsent:?}");
    let outside: Vec<String> = outside.into_iter().collect();
    assert!(outside.is_empty(), "{} cases name a location outside {}:\n{}", outside.len(), dir.display(), outside.join("\n"));
}

/// The param keys that name a file or a folder, and which.
const LOCATION_KEYS: &[(&str, Location)] = &[
    ("path", Location::File),
    ("paths", Location::File),
    ("file", Location::File),
    ("files", Location::File),
    ("diffPath", Location::File),
    ("errorLogPath", Location::File),
    ("xrefPaths", Location::File),
    ("folder", Location::Folder),
    ("dir", Location::Folder),
    ("directory", Location::Folder),
    ("destinationFolder", Location::Folder),
    ("sourceFolder", Location::Folder),
    ("fontsFolder", Location::Folder),
    ("pluginsFolder", Location::Folder),
    ("recoveryFolder", Location::Folder),
    ("templatesFolder", Location::Folder),
];

/// Param keys that read like a file or folder key ([`reads_like_a_location`]) and name neither:
/// web links, an export's grouping of its files, the name of a folder beside a page, and choices and
/// switches.
const NOT_LOCATIONS: &[&str] = &[
    "url",
    "copyrightUrl",
    "folders",
    "imagesFolder",
    "alignToPath",
    "wholePaths",
    "emptyTextPaths",
    "sortPaths",
    "alterPaths",
    "compoundPaths",
    "includeLinkedFiles",
    "readFiles",
    "requireSavePath",
    "linksFolder",
    "typePath",
    "typePaths",
    "alongPath",
    "offsetPath",
    "rotateByPath",
    "scaledPath",
    "dontFillOpenPaths",
];

/// Commands and the key in [`LOCATION_KEYS`] that, at the top of their params, names part of the
/// document (a path of its art, a result field), not a file.
const DOCUMENT_PARTS: &[(&str, &str)] = &[
    ("object.setLiveShape", "path"),
    ("path.reverse", "paths"),
    ("object.pathfinder.options", "paths"),
    ("object.maskImage", "path"),
    ("text.createInPath", "path"),
    ("type.fitTextToPath", "path"),
    ("symbol.instance.setAppearance", "path"),
    ("symbol.instance.selectPart", "path"),
    ("symbol.replace", "path"),
    ("object.objectsOnPath.attach", "path"),
    ("svgInteractivity.info", "files"),
    ("addon.cleanup.rejoin", "paths"),
];

/// Does param key `k` read like one that names a file, a folder or a link: a bare name for one, or a
/// name that ends like one?
fn reads_like_a_location(k: &str) -> bool {
    const ENDS: &[&str] = &["Path", "Paths", "File", "Files", "Folder", "Folders", "Dir", "Directory", "Url", "URL"];
    matches!(k, "path" | "paths" | "file" | "files" | "folder" | "folders" | "dir" | "directory" | "url") || ENDS.iter().any(|end| k.ends_with(end))
}

/// Every key of every command that reads like a file or folder key (in its params description, the
/// commands its `…` entries name and its schema) is in [`LOCATION_KEYS`] or [`NOT_LOCATIONS`], so a
/// command that adds one fails here until it is sorted. The generic classifications
/// (`vectorcraft_engine::cmd::key_location`, `vectorcraft_engine::file_access::is_path_key`) agree
/// with those lists, and each command reads such a key as they say (`location_in`), less
/// [`DOCUMENT_PARTS`].
#[test]
fn catalog_path_keys_match_location_policy() {
    use vectorcraft_engine::cmd::{key_location, location_in, params::takes_key};
    let catalog: Vec<(&vectorcraft_engine::CommandSpec, Vec<String>)> = command_specs().iter().map(|c| (c, command_param_keys(c))).collect();
    let mut keys: std::collections::BTreeSet<String> =
        catalog.iter().flat_map(|(_, keys)| keys.iter().filter(|k| reads_like_a_location(k)).cloned()).collect();
    keys.extend(LOCATION_KEYS.iter().map(|(k, _)| k.to_string()).chain(NOT_LOCATIONS.iter().map(|k| k.to_string())));
    let mut wrong = vec![];
    for k in &keys {
        let want = LOCATION_KEYS.iter().find(|(l, _)| l == k).map(|(_, l)| *l);
        if want.is_none() && !NOT_LOCATIONS.contains(&k.as_str()) {
            wrong.push(format!("`{k}` is in neither LOCATION_KEYS nor NOT_LOCATIONS"));
            continue;
        }
        if key_location(k) != want {
            wrong.push(format!("key_location(`{k}`) is {:?}, not {want:?}", key_location(k)));
        }
        if vectorcraft_engine::file_access::is_path_key(k) != want.is_some() {
            wrong.push(format!("is_path_key(`{k}`) is {}", want.is_none()));
        }
        for (c, named) in &catalog {
            if !named.contains(k) && !(c.params.contains('…') && takes_key(c.params, k)) {
                continue;
            }
            let here = if DOCUMENT_PARTS.contains(&(c.id, k.as_str())) { None } else { want };
            if location_in(c, k) != here {
                wrong.push(format!("{}: location_in(`{k}`) is {:?}, not {here:?}", c.id, location_in(c, k)));
            }
        }
    }
    for (id, key) in DOCUMENT_PARTS {
        let named = catalog.iter().any(|(c, _)| c.id == *id && c.params.contains(key));
        assert!(named, "{id} doesn't name `{key}`");
    }
    assert!(wrong.is_empty(), "{} keys are classified unlike the reviewed lists:\n{}", wrong.len(), wrong.join("\n"));
}

/// The cases sweep keys the command catalog names as files and folders: `document.open`'s
/// `{path | name …}`, `addon.document.saveTimestampedCopy`'s `{folder? (…)}`, `document.compare`'s
/// `diffPath`, `file.saveAs`'s `path` after `{…as document.save}` and `links.relink`'s
/// `paths: [{ids, path}]`, each with a string in the temp folder, and a folder key a folder there.
#[test]
fn sweep_cases_send_the_file_keys_of_the_command_catalog() {
    let dir = vectorcraft_testkit::TempDir::new("sweep");
    let path = safe_path(&dir);
    let spec = |id: &str| command_specs().iter().find(|c| c.id == id).unwrap();
    let inside = |v: &Value| v.as_str().is_some_and(|s| std::path::Path::new(s).starts_with(&dir));
    for (id, key) in [
        ("document.open", "path"),
        ("addon.document.saveTimestampedCopy", "folder"),
        ("document.compare", "diffPath"),
        ("text.addFontFiles", "files"),
        ("file.saveAs", "path"),
    ] {
        let cases = junk_params_for_command(spec(id), &path);
        let sent: Vec<&Value> = cases.iter().filter_map(|p| p.get(key)).collect();
        assert!(sent.iter().any(|v| inside(v) || v.as_array().is_some_and(|a| a.iter().any(inside))), "{id} sends no `{key}` in the temp folder");
    }
    for (id, key) in
        [("document.open", "path"), ("document.open", "name"), ("addon.document.saveTimestampedCopy", "folder"), ("links.relink", "folder")]
    {
        assert!(param_keys(spec(id).params).iter().any(|k| k == key), "{id} has no `{key}` key");
    }
    let folder = junk_params_for_command(spec("addon.document.saveTimestampedCopy"), &path);
    assert!(folder.iter().filter_map(|p| p.get("folder")?.as_str()).all(|s| s != path && std::path::Path::new(s).starts_with(&dir)));
    let relink = junk_params_for_command(spec("links.relink"), &path);
    let nested = relink.iter().filter_map(|p| p.get("paths")?.as_array()).flatten().filter_map(|e| e.get("path")).filter(|v| v.is_string());
    assert!(nested.clone().count() > 0 && nested.clone().all(inside), "links.relink sends no `paths[].path` in the temp folder");
    // A key that names part of the document in a command keeps its junk there.
    let on_path = junk_params_for_command(spec("text.createInPath"), &path);
    assert!(on_path.iter().any(|p| p.get("path") == Some(&json!("junk"))));
}

/// Every command that runs at once while the active tool computes an edit on another thread (a
/// Shape Builder merge), rather than applying the edit first (`waits_for_tool_edit`), leaves the
/// documents' revisions and selections, the active document and the current paint as they were,
/// with params that turn its options on and off ([`option_cases`]; `every_command_with_junk_params`
/// checks the same with the junk cases): the edit, computed for the document as it was, still
/// applies after it.
#[test]
fn commands_that_do_not_wait_for_a_tool_edit_change_no_document() {
    let dir = vectorcraft_testkit::TempDir::new("sweep");
    let path = safe_path(&dir);
    let mut failures = vec![];
    for fx in [Fixture::Single, Fixture::Multi] {
        for c in command_specs().iter().filter(|c| !vectorcraft_engine::waits_for_tool_edit(c.id)) {
            let cases = option_cases(c, &path);
            for p in &cases {
                let mut s = fx.session();
                let before = tool_edit_state(&s);
                let _ = catch_quiet(|| no_panic(s.execute(c.id, p)));
                if tool_edit_state(&s) != before {
                    failures.push(format!("{} {p} [{fx:?}]", c.id));
                }
            }
        }
    }
    failures.sort();
    failures.dedup_by(|a, b| a.split(' ').next() == b.split(' ').next());
    assert!(failures.is_empty(), "{} commands change a document without waiting for a tool edit:\n{}", failures.len(), failures.join("\n"));
}

/// Junk inside the obvious structured params: ids arrays, anchors, matrices, colours, stops.
#[test]
fn structured_junk() {
    let cases: Vec<(&str, Value)> = vec![
        ("select.set", json!({"ids": [0, u64::MAX, -1, "x", null, 1.5]})),
        ("document.export", json!({"format": "png", "rect": [1e308, -1e308, 1e308, 1e308]})),
        ("document.export", json!({"format": "png", "rect": [0, 0, 1e300, 1e300], "scale": 64})),
        ("document.export", json!({"format": "tiff", "rect": [null, "x", -1, 0.0000001], "useArtboards": true})),
        ("document.export", json!({"format": "bmp", "rect": {"x": 1}, "artboard": 3})),
        ("document.export", json!({"format": "svg", "rect": [0, 0, 10, 10]})),
        ("select.add", json!({"ids": [[1], {"a": 1}]})),
        ("select.font", json!({"family": "Source Sans 3", "scope": {"artboards": [0, u64::MAX, -1, "x", null, 1.5]}})),
        ("select.font", json!({"family": "Source Sans 3", "scope": {"layers": [0, u64::MAX, -1, [1], {"a": 1}]}})),
        ("select.font", json!({"family": "Source Sans 3", "scope": {"artboards": [], "layers": [1]}})),
        ("select.font", json!({"family": "Source Sans 3", "scope": 7})),
        ("select.anchors", json!({"id": 2, "anchors": [[99, 99], [-1, 0], ["a", "b"]], "mode": "set"})),
        ("select.anchorsMany", json!({"items": [{"id": 2, "anchors": [[0, 1000]]}, null, 5]})),
        ("select.anchorsMany", json!({"items": [{"id": 2, "anchors": [[0, 1000], [0, 0]]}, {"id": u64::MAX}], "mode": "toggle"})),
        ("select.anchorsMany", json!({"items": [{"id": 2, "anchors": [[0, 0]]}], "mode": "subtract"})),
        ("select.anchorsMany", json!({"items": [], "mode": 7})),
        ("select.toggle", json!({"ids": [2, u64::MAX, "x"]})),
        ("addon.select.byArtboards", json!({"artboards": [0, u64::MAX, -1, "x", null, 1.5], "relation": "inside"})),
        ("addon.select.byArtboards", json!({"artboards": [1e308], "relation": [1]})),
        ("addon.select.byArtboards", json!({"artboards": {"a": 1}, "relation": "outside"})),
        ("addon.select.byLinkStatus", json!({"status": ["linked", "missing", null, 7, {"a": 1}], "ids": [2, u64::MAX, -1, "x", 1.5]})),
        ("addon.select.byLinkStatus", json!({"status": "embedded", "ids": {"a": 1}, "add": [1], "zoom": "yes"})),
        ("addon.select.byLinkStatus", json!({"status": ["modified", "embedded"], "ids": [], "add": true, "zoom": true})),
        ("addon.select.byLinkStatus", json!({"status": [[["linked"]]], "ids": null})),
        ("addon.select.editPointsOnly", json!({"segmentEnds": "yes"})),
        ("addon.select.editPointsOnly", json!({"segmentEnds": [true], "ids": [2, u64::MAX]})),
        ("links.relink", json!({"scope": "each", "paths": [{"ids": [2, u64::MAX, -1, "x"], "path": ""}, null, 7, {"path": [1]}]})),
        ("links.relink", json!({"scope": ["all"], "path": "/no/such/file.png", "ids": {"a": 1}})),
        ("links.relink", json!({"scope": "missingInFolder", "path": "", "folder": [], "paths": "x"})),
        ("links.relink", json!({"scope": "all", "path": "/no/such/file.png", "ids": [2, u64::MAX, -1, 1.5]})),
        ("object.transform", json!({"matrix": [0, 0, 0, 0, 0, 0]})),
        ("object.transform", json!({"matrix": [1e308, 1e308, 1e308, 1e308, 1e308, 1e308]})),
        ("object.transform", json!({"matrix": [1, 2, 3]})),
        ("object.scale", json!({"sx": 0, "sy": 0})),
        ("object.scale", json!({"sx": -100, "sy": 1e308})),
        ("object.rotate", json!({"angle": 1e308, "origin": [1e308, -1e308]})),
        ("object.distort", json!({"corners": [[0, 0], [0, 0], [0, 0], [0, 0]]})),
        ("object.distort", json!({"corners": [[0, 0]], "from": [0, 0, 0, 0]})),
        ("path.create", json!({"anchors": []})),
        ("path.create", json!({"anchors": [{"x": 1e308, "y": -1e308}, {"x": 0, "y": 0, "in": [1e308, 1e308]}], "closed": true})),
        ("path.create", json!({"d": "M 0 0 L"})),
        ("path.create", json!({"d": "M0 0 C 1e308 1e308 -1e308 -1e308 0 0 Z"})),
        ("path.create", json!({"d": "Z Z Z m 1 1 z"})),
        ("path.setAnchors", json!({"id": 2, "subpaths": [{"anchors": [], "closed": true}]})),
        ("path.setAnchors", json!({"id": 1, "subpaths": [{"anchors": [{"x": 0, "y": 0}], "closed": true}]})),
        ("path.insertAnchor", json!({"id": 2, "subpath": 0, "segment": 99, "t": 5})),
        ("path.insertAnchor", json!({"id": 2, "subpath": 7, "segment": 0, "t": -1})),
        ("path.setHandle", json!({"id": 2, "subpath": 0, "anchor": 100, "which": "in", "x": 0, "y": 0})),
        ("path.moveAnchor", json!({"id": 2, "subpath": 0, "anchor": 100, "x": 0, "y": 0})),
        ("path.moveAnchor", json!({"id": 2, "subpath": 0, "anchor": 0, "x": 1e308, "y": -1e308})),
        ("path.removeAnchor", json!({"id": 2, "subpath": 0, "anchor": 0})),
        ("path.split", json!({"id": 2, "subpath": 0, "segment": 1000, "t": 0.5})),
        ("path.reshapeSegment", json!({"id": 2, "subpath": 0, "segment": 0, "t": 2.0, "dx": 1e308, "dy": 0})),
        ("path.freehand", json!({"points": [[0, 0]]})),
        ("path.freehand", json!({"points": [[0, 0], [0, 0], [0, 0], [0, 0]]})),
        ("path.freehand", json!({"points": [[1e308, 1e308], [-1e308, 0]], "fidelity": 0})),
        ("path.freehand", json!({"points": [[0, 0, -5], [10, 0, 1e308], [20, 0, "x"], [30, 0, null], [40, 0, 0.5]], "style": "brush"})),
        ("path.freehand", json!({"points": [[0, 0, 0.2], [0, 0, 0.9], [0, 0, 0.1]]})),
        (
            "path.freehand",
            json!({"points": [{"x": 0, "y": 0, "pressure": 2}, {"x": 1e308, "y": 0, "pressure": -1}], "extend": {"id": 2, "end": "start"}}),
        ),
        ("brush.freehand", json!({"points": [[0, 0, 0], [50, 50, 1]], "brush": "3 pt. Round"})),
        (
            "path.freehand",
            json!({"points": [[0, 0, null, 1e308, -1e308, 1e308], [10, 0, 0.5, -500, null, -1e308], [20, 0, 1, 0, 0, 0], [20, 0, 1, 90, 90, 720]], "style": "brush"}),
        ),
        ("path.freehand", json!({"points": [{"x": 0, "y": 0, "tiltX": "a"}, {"x": 10, "y": 0, "rotation": {}}]})),
        (
            "brush.options",
            json!({"name": "3 pt. Round", "params": {"modes": ["bearing", "tilt", "rotation"], "variation": [1e308, 1e308, 1e308], "angle": 1e308}}),
        ),
        (
            "brush.freehand",
            json!({"points": [[0, 0, 0.5, 30, 0, 90], [50, 50, 0.5, -30, 89, 270], [100, 0, 0.5, 0, 0, -1e308]], "brush": "3 pt. Round"}),
        ),
        ("brush.options", json!({"name": "Confetti", "params": {"modes": ["tilt", "bearing", "rotation", "bearing"], "rotation": [-1e308, 1e308]}})),
        ("brush.options", json!({"name": "3 pt. Round", "params": {"modes": ["pressure", "random", "nope"]}})),
        ("brush.options", json!({"name": "3 pt. Round", "params": {"modes": "pressure", "variation": [1e308, -1e308, 1e308]}})),
        (
            "brush.options",
            json!({"name": "3 pt. Round", "params": {"modes": ["pressure", "pressure", "pressure"], "variation": [1e308, 1e308, 1e308], "size": 1e308, "angle": -1e308}}),
        ),
        (
            "brush.options",
            json!({"name": "Confetti", "params": {"size": [1e308, -1e308], "spacing": [0, 1e308], "scatter": [-1e308, 1e308], "rotation": [1e308, -1e308], "modes": ["pressure", "random", "fixed", "pressure"]}}),
        ),
        ("brush.options", json!({"name": "Dots", "params": {"modes": ["fixed", "tilt", "fixed", "fixed"], "size": "x"}})),
        ("brush.options", json!({"name": "Dots", "params": {"modes": ["fixed"], "colorization": {"method": "sparkle"}}})),
        (
            "brush.options",
            json!({"name": "Dots", "params": {"colorization": {"method": "hueShift", "key": {"model": "rgb", "r": 1e308, "g": -1e308, "b": 0}}}}),
        ),
        ("brush.options", json!({"name": "Arrow", "params": {"width": 1e308, "scale": {"mode": "betweenGuides", "start": 1e308, "end": -1e308}}})),
        ("brush.options", json!({"name": "Arrow", "params": {"width": -5, "direction": "diagonal", "flip_along": "yes"}})),
        ("brush.options", json!({"name": "Chain", "params": {"scale": 1e308, "spacing": -1e308, "fit": "approximate", "flip_across": true}})),
        ("brush.options", json!({"name": "Chain", "params": {"scale": 0, "spacing": 1e308, "fit": "nope", "side": null}})),
        ("brush.apply", json!({"name": "Chain", "id": 2})),
        (
            "brush.objectOptions",
            json!({"id": 2, "params": {"scale": 1e308, "spacing": -1e308, "fit": "approximate", "colorization": {"method": "hueShift"}}}),
        ),
        ("brush.objectOptions", json!({"id": 2, "params": {"scale": "x", "fit": "nope", "side": null}})),
        (
            "brush.objectOptions",
            json!({"id": 2, "params": {"colorization": {"method": "hueShift", "key": {"model": "rgb", "r": 1e308, "g": -1e308, "b": 0}}}}),
        ),
        ("brush.objectOptions", json!({"ids": [1e308, -1], "params": {}, "reset": true})),
        ("path.curvature", json!({"points": [{"x": 0, "y": 0}]})),
        ("path.curvatureEdit", json!({"id": 2, "op": "move", "anchor": 1000, "x": 0, "y": 0})),
        ("path.curvatureEdit", json!({"id": 2, "op": "move", "anchor": 0, "x": 1e308, "y": -1e308})),
        ("path.curvatureEdit", json!({"id": 2, "subpath": 7, "op": "extend", "x": 1e308, "y": -1e308, "from": "smooth"})),
        ("path.curvatureEdit", json!({"id": 2, "op": "insert", "segment": 99, "t": -5, "x": 1})),
        ("path.curvatureEdit", json!({"id": 2, "op": "close", "end": "start", "from": "corner"})),
        ("path.knife", json!({"points": [[0, 0], [1e9, 1e9]]})),
        ("path.eraseRegion", json!({"points": [[100, 80]], "size": 0})),
        ("path.eraseRegion", json!({"points": [[100, 80], [101, 80]], "size": 1e9})),
        ("path.blob", json!({"points": [[0, 0], [0, 0]], "size": -5})),
        ("path.smoothRegion", json!({"points": [[100, 80], [120, 90]], "radius": 1e308})),
        ("paint.setFill", json!({"gradient": {"stops": []}})),
        ("paint.setFill", json!({"gradient": {"stops": [{"offset": 0.5, "color": "#ff0000"}]}})),
        (
            "paint.setFill",
            json!({"gradient": {"kind": "radial", "stops": [{"offset": -5, "color": [1, 0, 0]}, {"offset": 99, "color": {"gray": 50}}], "angle": 1e308}}),
        ),
        ("paint.setFill", json!({"color": [1e308, -1e308, 2]})),
        ("paint.setFill", json!({"color": {"c": 200, "m": -1, "y": 0, "k": 1e9}})),
        ("paint.setGradientGeom", json!({"start": [0, 0], "end": [0, 0]})),
        ("gradient.selectMidpoint", json!({"index": u64::MAX})),
        ("stroke.set", json!({"weight": -5, "dash": [0, 0, 0], "miterLimit": -1})),
        ("stroke.set", json!({"weight": 1e308, "dash": [-1, -2], "dashOffset": 1e308})),
        ("stroke.set", json!({"dash": [1e-12]})),
        ("document.inspect", json!({"ids": [u64::MAX, 0, 1e308], "kind": "", "limit": u64::MAX, "offset": u64::MAX})),
        ("document.inspect", json!({"ids": null, "kind": {"a": 1}, "limit": -1, "offset": "x", "depth": u64::MAX})),
        ("transparency.set", json!({"opacity": -50})),
        ("transparency.set", json!({"opacity": 1e308, "blend": "NoSuchBlend"})),
        ("perspective.move", json!({"from": [0, 0], "to": [1e308, -1e308], "perpendicular": true, "copy": true, "plane": "ground"})),
        ("perspective.move", json!({"from": [f64::MAX, 0], "to": [0, 0], "plane": "left"})),
        ("perspective.transform", json!({"matrix": [1e308, 0, 0, 1e308, 0, 0], "plane": "right"})),
        ("perspective.transform", json!({"matrix": [1, 0, 0, 1, 0, 0], "depth": -1e9, "plane": "left", "copy": true})),
        ("perspective.transform", json!({"matrix": [1, 0, 0, 1, 1e300, 0], "plane": "left"})),
        ("perspective.nudge", json!({"dx": 1e308, "dy": -1e308, "big": true, "copy": true})),
        ("perspective.nudge", json!({"dx": 1e308, "dy": -1e308, "fine": true})),
        ("perspective.plane.move", json!({"plane": "ground", "offset": 1e308, "objects": "copy"})),
        ("perspective.plane.move", json!({"plane": "left", "by": -1e7, "objects": "move"})),
        ("perspective.plane.move", json!({"plane": "none", "offset": 0})),
        ("perspective.plane.matchObject", json!({"id": u64::MAX})),
        ("perspective.grid.set", json!({"leftOffset": -1e12, "reproject": true})),
        ("perspective.grid.set", json!({"vpRight": -1e6, "reproject": true})),
        ("perspective.editText", json!({"id": u64::MAX})),
        (
            "perspective.draw",
            json!({"command": "shape.rectangle", "params": {"x": 1, "y": 1, "width": 10, "height": 10}, "at": [1e308, -1e308], "plane": "left"}),
        ),
        ("perspective.draw", json!({"command": "shape.flare", "params": {"cx": 0, "cy": 0}, "plane": "ground"})),
        ("object.setProps", json!({"opacity": -1, "blend": 5})),
        ("effect.apply", json!({"effect": "distort.roughen", "params": {"size": 100, "detail": 100, "relative": false}})),
        ("effect.apply", json!({"effect": "distort.zigZag", "params": {"size": 1e308, "ridges": 100}})),
        ("effect.apply", json!({"effect": "distort.transform", "params": {"copies": 1e308}})),
        ("effect.apply", json!({"effect": "stylize.dropShadow", "params": {"blur": 1e308, "opacity": -1}})),
        ("effect.apply", json!({"effect": "blur.radial", "params": {"amount": 1e308, "method": 5, "quality": "best"}})),
        ("effect.apply", json!({"effect": "blur.smart", "params": {"radius": 1e308, "threshold": -1e308, "quality": null}})),
        ("effect.apply", json!({"effect": "sharpen.unsharpMask", "params": {"amount": -1, "radius": "1e999", "threshold": 1e308}})),
        (
            "effect.apply",
            json!({"effect": "brushStrokes.accentedEdges", "params": {"edgeWidth": 1e308, "edgeBrightness": "NaN", "smoothness": -1e308}}),
        ),
        (
            "effect.apply",
            json!({"effect": "brushStrokes.angledStrokes", "params": {"directionBalance": [1], "strokeLength": 1e308, "sharpness": null}}),
        ),
        ("effect.apply", json!({"effect": "brushStrokes.crosshatch", "params": {"strokeLength": "1e999", "sharpness": 1e308, "strength": -1e308}})),
        ("effect.apply", json!({"effect": "brushStrokes.darkStrokes", "params": {"balance": -1e308, "blackIntensity": {}, "whiteIntensity": 1e308}})),
        (
            "effect.apply",
            json!({"effect": "brushStrokes.inkOutlines", "params": {"strokeLength": -1, "darkIntensity": 1e308, "lightIntensity": "x"}}),
        ),
        ("effect.apply", json!({"effect": "brushStrokes.spatter", "params": {"sprayRadius": 1e308, "smoothness": "NaN"}})),
        (
            "effect.apply",
            json!({"effect": "brushStrokes.sprayedStrokes", "params": {"strokeLength": 1e308, "sprayRadius": -1e308, "strokeDirection": 3}}),
        ),
        ("effect.apply", json!({"effect": "brushStrokes.sumiE", "params": {"strokeWidth": 0, "strokePressure": 1e308, "contrast": [1]}})),
        ("effect.apply", json!({"effect": "pixelate.colorHalftone", "params": {"maxRadius": 1e308, "channel1": "1e999", "channel4": null}})),
        ("effect.apply", json!({"effect": "pixelate.crystallize", "params": {"cellSize": -1e308}})),
        ("effect.apply", json!({"effect": "pixelate.mezzotint", "params": {"type": 5}})),
        ("effect.apply", json!({"effect": "pixelate.pointillize", "params": {"cellSize": "NaN"}})),
        ("effect.apply", json!({"effect": "artistic.smudgeStick", "params": {"strokeLength": 1e308, "highlightArea": "NaN", "intensity": [1]}})),
        ("effect.apply", json!({"effect": "artistic.sponge", "params": {"brushSize": -1e308, "definition": 1e308, "smoothness": null}})),
        ("effect.apply", json!({"effect": "artistic.watercolor", "params": {"brushDetail": "1e999", "shadowIntensity": -1, "texture": 1e308}})),
        ("effect.apply", json!({"effect": "artistic.cutout", "params": {"levels": 1e308, "edgeSimplicity": "NaN", "edgeFidelity": -1e308}})),
        ("effect.apply", json!({"effect": "artistic.dryBrush", "params": {"brushSize": -1e308, "brushDetail": "NaN", "texture": 1e308}})),
        ("effect.apply", json!({"effect": "artistic.neonGlow", "params": {"glowSize": -1e308, "glowBrightness": "1e999", "color": [1]}})),
        ("effect.apply", json!({"effect": "artistic.posterEdges", "params": {"edgeThickness": 1e308, "edgeIntensity": [], "posterization": -7}})),
        (
            "effect.apply",
            json!({"effect": "artistic.roughPastels", "params": {"strokeLength": 1e308, "strokeDetail": "NaN", "texture": -1e308, "scaling": "bad", "lightDirection": "nope"}}),
        ),
        ("effect.apply", json!({"effect": "sketch.chrome", "params": {"detail": -1e308, "smoothness": "NaN"}})),
        (
            "effect.apply",
            json!({"effect": "sketch.conteCrayon", "params": {"foregroundLevel": "NaN", "backgroundLevel": 1e308, "texture": [1], "scaling": -1e308, "relief": "1e999", "lightDirection": 3, "invert": "yes"}}),
        ),
        ("effect.apply", json!({"effect": "sketch.graphicPen", "params": {"strokeLength": -1e308, "lightDarkBalance": "NaN", "strokeDirection": 3}})),
        ("effect.apply", json!({"effect": "sketch.halftonePattern", "params": {"size": -1e308, "contrast": "NaN", "patternType": 3}})),
        ("effect.apply", json!({"effect": "sketch.basRelief", "params": {"detail": "NaN", "smoothness": 1e308, "lightDirection": 3}})),
        ("effect.apply", json!({"effect": "sketch.charcoal", "params": {"thickness": 1e308, "detail": -1e308, "lightDarkBalance": [1]}})),
        ("effect.apply", json!({"effect": "sketch.photocopy", "params": {"detail": "1e999", "darkness": null}})),
        ("effect.apply", json!({"effect": "sketch.stamp", "params": {"lightDarkBalance": -1e308, "smoothness": "NaN"}})),
        ("effect.apply", json!({"effect": "sketch.reticulation", "params": {"density": "NaN", "foregroundLevel": -1e308, "backgroundLevel": 1e308}})),
        ("effect.apply", json!({"effect": "texture.craquelure", "params": {"crackSpacing": -1e308, "crackDepth": "NaN", "crackBrightness": 1e308}})),
        ("effect.apply", json!({"effect": "texture.grain", "params": {"intensity": 1e308, "contrast": [1], "grainType": 7}})),
        ("effect.apply", json!({"effect": "texture.mosaicTiles", "params": {"tileSize": "1e999", "groutWidth": -1, "lightenGrout": null}})),
        ("effect.apply", json!({"effect": "texture.patchwork", "params": {"squareSize": 1e308, "relief": -1e308}})),
        ("effect.apply", json!({"effect": "texture.stainedGlass", "params": {"cellSize": 0, "borderThickness": 1e308, "lightIntensity": "x"}})),
        (
            "effect.apply",
            json!({"effect": "texture.texturizer", "params": {"texture": {}, "scaling": -1e308, "relief": 1e308, "lightDirection": 3, "invert": "yes"}}),
        ),
        ("effect.apply", json!({"effect": "video.deinterlace", "params": {"eliminate": 7, "create": ["x"]}})),
        ("effect.apply", json!({"effect": "video.ntscColors", "params": {"junk": 1e308}})),
        ("effect.apply", json!({"effect": "distort.diffuseGlow", "params": {"graininess": "x", "glowAmount": 1e308, "clearAmount": -1e308}})),
        ("effect.apply", json!({"effect": "distort.glass", "params": {"distortion": 1e308, "smoothness": "NaN", "texture": 3, "scaling": -1}})),
        ("effect.apply", json!({"effect": "distort.oceanRipple", "params": {"rippleSize": [1], "rippleMagnitude": 1e308}})),
        ("effect.apply", json!({"effect": "addon.color.halftone", "params": {"frequency": 1e308, "angle": -1e308, "shape": "star", "mode": "rgb"}})),
        ("effect.apply", json!({"effect": "addon.color.halftone", "params": {"frequency": 300, "invert": true, "clip": false, "fromArt": true}})),
        ("effect.apply", json!({"effect": "addon.color.halftone", "params": {"frequency": -1e308, "mode": "cmyk", "color": "#123456", "target": 3}})),
        (
            "effect.apply",
            json!({"effect": "addon.color.halftone", "params": {"screening": "scattered", "spread": 100, "seed": 999_999, "frequency": 300, "invert": true, "clip": false, "fromArt": true}}),
        ),
        (
            "effect.apply",
            json!({"effect": "addon.color.halftone", "params": {"screening": "scattered", "spread": 0, "frequency": 1e308, "mode": "cmyk"}}),
        ),
        ("effect.apply", json!({"effect": "addon.color.duotone", "params": {"tones": "x", "skipSpot": "yes"}})),
        // Effect › SVG Filters: hostile filters are refused or drawn within their bounds.
        ("effect.apply", json!({"effect": "svg.filter", "params": {"xml": "<filter id=\"a\"><feTurbulence numOctaves=\"1e308\"/></filter>"}})),
        (
            "effect.apply",
            json!({"effect": "svg.filter", "params": {"xml": "<filter id=\"a\"><feGaussianBlur stdDeviation=\"1e308\"/></filter>", "scale": 1e308}}),
        ),
        (
            "effect.apply",
            json!({"effect": "svg.filter", "params": {"xml": "<filter id=\"a\" filterUnits=\"userSpaceOnUse\" x=\"-1e308\" width=\"1e308\"><feFlood/></filter>"}}),
        ),
        (
            "effect.apply",
            json!({"effect": "svg.filter", "params": {"xml": "<filter id=\"a\"><feImage xlink:href=\"/etc/passwd\"/></filter>", "scale": -1}}),
        ),
        (
            "effect.apply",
            json!({"effect": "svg.filter", "params": {"xml": "<!DOCTYPE x [<!ENTITY a \"aaaa\">]><filter id=\"&a;\"><feOffset/></filter>"}}),
        ),
        ("effect.apply", json!({"effect": "svg.filter", "params": {"xml": ["x"], "name": 3}})),
        ("svgFilter.define", json!({"xml": "<filter id=\"a\"><feConvolveMatrix order=\"4294967295\" kernelMatrix=\"1\"/></filter>"})),
        ("svgFilter.define", json!({"xml": format!("<filter id=\"a\">{}</filter>", "<feOffset/>".repeat(100_000)), "replace": "a"})),
        (
            "svgFilter.import",
            json!({"svg": format!(
                "<!DOCTYPE svg [<!ENTITY a \"aaaaaaaaaa\"><!ENTITY b \"{}\"><!ENTITY c \"{}\">]><svg xmlns=\"http://www.w3.org/2000/svg\"><filter id=\"&c;\"><feOffset/></filter></svg>",
                "&a;".repeat(10),
                "&b;".repeat(10)
            )}),
        ),
        ("svgFilter.apply", json!({"name": "\u{0}", "ids": [u64::MAX]})),
        ("svgFilter.apply", json!({"name": "Glow", "index": u64::MAX, "item": -1})),
        ("svgFilter.apply", json!({"name": "Rough Edges", "index": [0], "ids": "x"})),
        ("svgFilter.define", json!({"xml": "<filter id=\"x\"/>", "replace": "Glow"})),
        ("svgFilter.delete", json!({"name": "Glow"})),
        ("svgFilter.delete", json!({"name": ["a"]})),
        (
            "effect.apply",
            json!({"effect": "addon.color.duotone", "params": {"tones": [1, null, {"color": [1e308, -1e308, "x"], "curve": [[1e308, -1e308], ["a"]]}]}}),
        ),
        (
            "effect.apply",
            json!({"effect": "addon.color.duotone", "params": {"tones": [{"swatch": 3, "curve": "1e999,5 x,y", "active": "no"}, {"color": {"model": "lab", "l": 1e30, "a": -1e30, "b": 0}}, {}, {}, {}, {}]}}),
        ),
        (
            "addon.color.filter",
            json!({"effect": "addon.color.duotone", "params": {"tones": [{"color": "#ff0000", "swatch": "[Registration]"}], "skipSpot": true}}),
        ),
        ("effect.apply", json!({"effect": "addon.path.dashes", "params": {"dash1": 1e308, "gap1": 1e308, "offset": -1e308, "alignCorners": true}})),
        ("effect.apply", json!({"effect": "addon.path.dashes", "params": {"dash1": -1e308, "gap1": 1e-308, "dash5": 1e-9, "gap5": 0}})),
        ("effect.apply", json!({"effect": "addon.path.addAnchors", "params": {"target": "x", "spacing": "x", "count": 1e308, "maxCount": 1e308}})),
        ("effect.apply", json!({"effect": "addon.path.addAnchors", "params": {"spacing": "distance", "distance": 1e-308, "maxCount": -1e308}})),
        ("effect.apply", json!({"effect": "addon.path.extend", "params": {"startLength": 1e308, "endLength": -1e308, "startPercent": -1e308}})),
        ("effect.apply", json!({"effect": "addon.path.extend", "params": {"endPercent": 1e308, "endShape": "arc", "startShape": "x"}})),
        ("effect.apply", json!({"effect": "addon.path.close", "params": {"mode": "x"}})),
        ("effect.apply", json!({"effect": "addon.path.smooth", "params": {"ratio": 1e308}})),
        ("effect.apply", json!({"effect": "addon.path.retract", "params": {"handles": "shorter", "length": 1e308}})),
        ("effect.apply", json!({"effect": "addon.path.reverse"})),
        ("effect.apply", json!({"effect": "addon.path.simplify", "params": {"tolerance": 1e308, "protectCorners": false}})),
        ("effect.apply", json!({"effect": "addon.path.split", "params": {"anchors": "x"}})),
        ("addon.color.printFixes", json!({"inkLimit": 1e308, "overprintBlack": -1e308})),
        ("addon.color.printFixes", json!({"inkLimit": 1, "overprintBlack": 1, "removeWhiteOverprint": true, "scope": "document", "textOnly": true})),
        ("addon.color.printFixes", json!({"inkLimit": [300], "scope": 3, "ids": "x"})),
        ("addon.color.nearestSwatch", json!({"library": 7, "count": u64::MAX, "color": [1e308, -1e308, "x"]})),
        ("addon.color.nearestSwatch", json!({"library": "web-safe-216", "color": {"l": 1e30, "a": -1e30, "b": 0}, "count": 50})),
        ("addon.color.nearestSwatch", json!({"library": "spectrum-gradients", "fill": "x", "ids": [u64::MAX]})),
        ("addon.color.applyNearestSwatch", json!({"library": "web-safe-216", "fill": true, "stroke": true})),
        ("addon.color.applyNearestSwatch", json!({"library": "nope", "ids": "x", "stroke": 3})),
        ("addon.color.randomFill", json!({"seed": u64::MAX})),
        ("addon.color.randomFill", json!({"scheme": "gray", "min": f64::MAX, "max": -1e308, "seed": -1, "ids": [u64::MAX]})),
        ("addon.color.randomFill", json!({"scheme": "tint", "swatch": "[Registration]", "min": 100, "max": 0, "seed": 1e308, "ids": []})),
        ("effect.apply", json!({"effect": "no.such.effect"})),
        ("effect.remove", json!({"index": 99})),
        ("effect.remove", json!({"indices": [0, 99, u64::MAX]})),
        ("effect.remove", json!({"indices": []})),
        ("effect.duplicate", json!({"indices": [u64::MAX, 0, 0]})),
        ("effect.move", json!({"from": [0, u64::MAX], "to": u64::MAX, "toItem": 99})),
        ("effect.move", json!({"from": [], "to": 0})),
        ("appearance.moveItem", json!({"indices": [0, 1, u64::MAX], "to": u64::MAX, "contents": u64::MAX})),
        ("appearance.moveItem", json!({"indices": [1, 0], "to": 0, "from": 0})),
        ("appearance.duplicateItem", json!({"indices": [0, 1], "to": u64::MAX, "contents": u64::MAX})),
        ("appearance.duplicateItem", json!({"indices": [0], "contents": 1})),
        ("effect.setParams", json!({"index": 0, "params": null})),
        ("object.path.offsetPath", json!({"offset": 1e308})),
        ("object.path.offsetPath", json!({"offset": -1e308})),
        ("object.path.simplify", json!({"tolerance": -1, "cornerAngle": 1e308})),
        ("object.path.simplify", json!({"level": 1e308, "tolerance": "x"})),
        ("object.path.simplify", json!({"level": -1e308, "auto": "yes"})),
        ("object.path.simplify", json!({"auto": true, "level": [1]})),
        (
            "shape.rectangularGrid",
            json!({"x": 0, "y": 0, "width": 1e308, "height": -1e308, "rows": 999, "columns": u64::MAX, "rowSkew": 1e308, "columnSkew": -1e308, "frame": false, "fill": true}),
        ),
        ("shape.rectangularGrid", json!({"x": 0, "y": 0, "width": 0, "height": 0, "rowSkew": "x", "frame": 3})),
        (
            "shape.polarGrid",
            json!({"x": 0, "y": 0, "width": 1e308, "height": 1e-308, "concentric": 999, "radial": 999, "concentricSkew": -1e308, "radialSkew": 1e308, "compound": true, "fill": true}),
        ),
        (
            "shape.polarGrid",
            json!({"x": 0, "y": 0, "width": 10, "height": 10, "concentric": -1, "radial": 0.5, "radialSkew": null, "compound": "yes"}),
        ),
        ("object.path.splitIntoGrid", json!({"rows": 500, "columns": 1, "gutter": 1e308})),
        ("object.path.splitIntoGrid", json!({"rows": 0.4})),
        ("object.setBounds", json!({"width": 0, "height": 0})),
        ("object.setBounds", json!({"width": -10, "height": 1e308, "reference": 99})),
        ("object.distributeSpacing", json!({"axis": "horizontal", "spacing": -1e308})),
        ("object.distributeSpacing", json!({"axis": "vertical", "spacing": 0})),
        ("object.align", json!({"horizontal": "center", "vertical": "center", "to": "artboard", "bounds": "preview"})),
        ("object.distribute", json!({"vertical": "center", "bounds": "geometric"})),
        ("object.distribute", json!({"horizontal": "right", "to": "artboard", "artboard": u64::MAX, "bounds": "preview"})),
        ("object.distributeSpacing", json!({"axis": "vertical", "to": "artboard", "artboard": -1, "spacing": null})),
        ("object.pushTogether", json!({"axis": "horizontal", "spacing": 1e308, "bounds": "preview"})),
        ("object.pushTogether", json!({"axis": "vertical", "spacing": -1e308, "bounds": "geometric"})),
        ("object.pushTogether", json!({"axis": 1, "spacing": null})),
        ("artboard.setProps", json!({"index": 0, "width": -1, "height": 0})),
        ("artboard.setProps", json!({"index": 0, "width": 1e300, "height": 1e-300, "scaleArt": true, "strokes": true, "corners": true})),
        ("artboard.setProps", json!({"index": 0, "x": -1e308, "width": 0, "height": 1, "scaleArt": true, "patterns": true})),
        ("artboard.new", json!({"width": 0, "height": -1})),
        ("artboard.delete", json!({"index": 0})),
        ("artboard.move", json!({"index": 0, "dx": 1e308, "dy": 0, "moveArt": true})),
        ("node.move", json!({"id": 1, "parent": 2, "index": 0})),
        ("node.move", json!({"id": 2, "parent": 2, "index": 0})),
        ("node.move", json!({"id": 1, "parent": null, "index": 1000})),
        ("layer.setProps", json!({"id": 1, "color": 1000})),
        ("layer.newSublayer", json!({"parent": 2})),
        ("color.parse", json!({"text": "rgb(1e308 -1e308 1e-400 / 1e308)"})),
        ("color.parse", json!({"text": "hsl(1e308turn 1e308% -1e308%)"})),
        ("color.parse", json!({"text": "oklch(1e308 1e308 -1e308rad / -1)"})),
        ("color.parse", json!({"text": "#\u{1F600}\u{0}\u{FFFF}"})),
        ("color.parse", json!({"text": "rgb(((((((((((("})),
        ("text.create", json!({"x": 0, "y": 0, "text": "\u{0}\u{FFFF}\u{1F600}", "size": -1})),
        ("text.create", json!({"x": 0, "y": 0, "text": "a", "size": 1e308, "area": {"width": -1, "height": 0}})),
        ("text.setStyle", json!({"size": 0, "leading": -1, "tracking": 1e308})),
        ("text.setStyle", json!({"justify": "center", "start": u64::MAX, "end": 0})),
        ("text.setStyle", json!({"justify": "right", "start": -1, "end": "x"})),
        ("text.setFormat", json!({"spaceBefore": 1e308, "leftIndent": -1e308, "start": 3, "end": u64::MAX})),
        ("text.setFormat", json!({"hyphenate": true, "underline": true, "start": 1.5, "end": null})),
        ("text.setFormat", json!({"ids": [u64::MAX, 2], "firstLineIndent": 5, "start": 0, "end": 0})),
        ("text.tabs.set", json!({"stops": [{"position": 10}], "start": u64::MAX, "end": u64::MAX})),
        ("text.tabs.get", json!({"start": -5})),
        ("paraStyle.apply", json!({"name": "[Normal Paragraph Style]", "id": 2, "start": u64::MAX, "end": 1})),
        ("paraStyle.new", json!({"id": 2, "start": u64::MAX})),
        ("document.setUnits", json!({"units": "Parsecs"})),
        ("document.open", json!({"name": "x.svg", "dataBase64": "!!!"})),
        ("document.open", json!({"name": "x.svg", "dataBase64": "PHN2Zz4="})),
        ("document.open", json!({"name": "x.pdf", "dataBase64": "JVBERi0xLjQK"})),
        ("document.open", json!({"name": "x.vectorcraft", "dataBase64": "e30="})),
        ("document.activate", json!({"index": 99})),
        ("document.move", json!({"from": 99, "to": 0})),
        ("document.move", json!({"from": 0, "to": u64::MAX})),
        ("document.move", json!({"from": -1, "to": 1e308})),
        ("document.move", json!({"from": "x", "to": null})),
        ("file.close", json!({"index": 99})),
        ("file.new", json!({"width": -1, "height": 0, "artboards": 1000000})),
        ("command.batch", json!({"commands": [{"command": 5}, {"params": 3}]})),
        ("command.batch", json!({"commands": "nope"})),
        ("object.puppetWarp", json!({"pins": [[0, 0]], "moved": [[0, 0]], "angles": [1e308]})),
        ("object.puppetWarp", json!({"pins": [[0, 0], [5, 5]], "moved": [[0, 0], [1e9, 1e9]], "angles": [-1e308, "x"]})),
        ("object.liquify", json!({"tool": "pucker", "points": [[0, 0, 1e308], [1, 1, -5], [2, 2, "x"]], "usePressure": true})),
        ("object.liquify", json!({"tool": "twirl", "points": vec![json!([50, 50, 0.5]); 400], "usePressure": "yes", "simplifyOn": 3})),
        ("object.liquify", json!({"tool": "wrinkle", "points": [[0, 0], [1e4, 1e4]], "width": 1e308, "complexity": -1, "affectIn": null})),
        ("object.blend.make", json!({"ids": [1, 2, 3], "starts": [u64::MAX, -1, "x", null, 1e308]})),
        ("object.blend.make", json!({"ids": [2, 2], "starts": {"a": 1}, "steps": 1e308})),
        ("object.blend.options", json!({"spacing": "distance", "value": -1e308, "orientation": 5})),
        ("object.blend.options", json!({"ramp": 1e308, "colorShift": -1e308, "easingType": [1]})),
        ("object.blend.make", json!({"ids": [1, 2], "ramp": f64::NAN, "colorShift": [1]})),
        ("object.blend.make", json!({"ids": [1, 2], "createSpine": ["never"], "easingType": "easeIn"})),
        ("object.blend.createSpine", json!({"mode": 1e308})),
        ("object.blend.spine.moveAnchor", json!({"id": 2, "anchor": u64::MAX, "x": 1e308, "y": -1e308, "handle": "sideways"})),
        ("object.blend.spine.addAnchor", json!({"id": u64::MAX, "x": 0, "y": 0})),
        ("object.blend.spine.reshapeSegment", json!({"id": 2, "segment": u64::MAX, "t": f64::NAN, "dx": 1e308, "dy": -1e308})),
        ("object.blend.spine.removeAnchor", json!({"anchor": -1})),
        ("object.puppetWarp", json!({"rest": true, "pins": [], "moved": []})),
        ("object.puppetWarp", json!({"rest": true, "pins": [[1e308, 0]], "moved": [[0, 0]], "expand": -5})),
        ("object.puppetWarp", json!({"rest": true, "ids": [u64::MAX], "pins": [[0, 0]], "moved": [[0, 0]]})),
        ("object.puppetWarp.pins", json!({"ids": [0, 1, 2], "expand": 1e308})),
        ("symbol.new", json!({"name": "J", "nineSlice": true, "nineSliceGuides": [1e308, -1e308, f64::NAN, 0]})),
        ("symbol.new", json!({"name": "J", "nineSlice": "yes", "nineSliceGuides": [0.6, 0.1, 0.6, 0.1]})),
        ("symbol.new", json!({"name": "J", "nineSliceGuides": [0.1, 0.2]})),
        ("symbol.new", json!({"name": "J", "nineSliceGuides": {"left": 0.1}})),
        ("symbol.new", json!({"name": "J", "nineSlice": true, "nineSliceGuides": ["a", null, [1], {}]})),
        ("symbol.options", json!({"nineSlice": true, "nineSliceGuides": [0.5, 0.5, 0.5, 0.5]})),
        ("symbol.options", json!({"name": "Dot", "nineSlice": true, "nineSliceGuides": [1e308, -1e308, 0, 0]})),
        ("symbol.options", json!({"nineSlice": 7, "nineSliceGuides": []})),
        ("symbol.options", json!({"nineSlice": false, "nineSliceGuides": null})),
        // Shape Builder Gap Detection: the `gap` param and the tool options.
        ("shapeBuilder.merge", json!({"ids": [2, 3], "points": [[100, 80]], "gap": 1e308})),
        ("shapeBuilder.merge", json!({"ids": [2, 3], "points": [[100, 80], [120, 90]], "gap": -1e308})),
        ("shapeBuilder.merge", json!({"ids": [2, 3], "points": [[100, 80]], "gap": f64::MAX})),
        ("shapeBuilder.merge", json!({"ids": [2, 3], "points": [[100, 80]], "gap": "NaN"})),
        ("shapeBuilder.merge", json!({"ids": [2, 3], "points": [[100, 80]], "gap": "1e999"})),
        ("shapeBuilder.merge", json!({"ids": [2, 3], "points": [[100, 80]], "gap": null})),
        ("shapeBuilder.merge", json!({"points": [[100, 80]], "gap": [1, 2]})),
        ("shapeBuilder.merge", json!({"points": [[100, 80]], "gap": {"a": 1}, "erase": true})),
        ("shapeBuilder.merge", json!({"points": [[100, 80]], "gap": 1e-300, "erase": true, "tolerance": 1e308})),
        ("shapeBuilder.regions", json!({"gap": 1e308})),
        ("shapeBuilder.regions", json!({"ids": [0, 1, 2, 3], "gap": -1})),
        ("shapeBuilder.regions", json!({"ids": [2, 3], "gap": "x"})),
        ("shapeBuilder.regions", json!({"gap": true})),
        ("shapeBuilder.regions", json!({"gap": 12, "ids": [u64::MAX]})),
        // Path Precision Tools: the Parametric Shape Tool.
        ("addon.pathtools.shape.create", json!({"center": [1e308, -1e308], "width": 1e308, "count": 1e308})),
        (
            "addon.pathtools.shape.create",
            json!({"center": [0, 0], "kind": "gear", "count": 1000, "a": 0.9, "radius": 16384, "width": 16384, "height": 0.01}),
        ),
        ("addon.pathtools.shape.create", json!({"center": [0, 0], "kind": "star", "count": 1000, "a": 0.01, "radius": 1e-300})),
        ("addon.pathtools.shape.create", json!({"center": ["x", null], "kind": ["star"], "rotation": f64::NAN})),
        ("addon.pathtools.shape.create", json!({"center": [5, 5], "kind": "bubble", "a": -1e308, "b": 1e308, "rotation": 1e308})),
        ("addon.pathtools.shape.set", json!({"id": 2, "count": 1000, "kind": "gear"})),
        ("addon.pathtools.shape.set", json!({"id": u64::MAX, "width": -1})),
        ("addon.pathtools.shape.set", json!({"id": 2, "center": [1, 2, 3], "radius": "big"})),
        ("addon.pathtools.shape.convert", json!({"ids": [0, 1, 2, 3, u64::MAX]})),
        ("addon.pathtools.shape.convert", json!({"ids": "all"})),
        ("addon.pathtools.shape.reverseSlice", json!({"ids": [0, 1, 2, 3, u64::MAX, 2]})),
        ("addon.pathtools.shape.reverseSlice", json!({"ids": {"a": 1}})),
        ("addon.pathtools.shape.duplicateReverseSlice", json!({"ids": [0, 1, 2, 3, u64::MAX, 2]})),
        ("addon.pathtools.shape.duplicateReverseSlice", json!({"ids": null})),
        // Path Precision Tools: the Corner Tool and Slide Anchor Along Path.
        ("addon.pathtools.cornerSet", json!({"ids": [2], "radius": 1e6, "kind": "chamfer"})),
        ("addon.pathtools.cornerSet", json!({"ids": [2, 3], "anchors": [0, 1, u64::MAX], "radius": 5})),
        ("addon.pathtools.cornerSet", json!({"items": [{"id": 2, "anchors": [0]}, {"id": u64::MAX}], "radius": 1e-300})),
        ("addon.pathtools.cornerSet", json!({"items": [1, null, {"anchors": "x"}], "radius": 1})),
        ("addon.pathtools.cornerSet", json!({"ids": [2], "radius": 1e308, "kind": "spiky"})),
        ("addon.pathtools.cornerSet", json!({"items": "all", "radius": f64::NAN, "anchors": [-1, 1.5, "x"]})),
        ("addon.pathtools.cornerSet", json!({"ids": [2, 3], "radius": 5, "every": "odd"})),
        ("addon.pathtools.cornerSet", json!({"items": [{"id": 2, "anchors": [1, u64::MAX]}], "radius": 5, "every": "even"})),
        ("addon.pathtools.cornerSet", json!({"ids": [2], "radius": 5, "every": [1, "x", null]})),
        ("addon.pathtools.cornerSet", json!({"ids": [2, 3], "radius": 5, "minAngle": 0, "maxAngle": 0})),
        ("addon.pathtools.cornerSet", json!({"ids": [2], "radius": 5, "minAngle": 180, "maxAngle": 180, "every": "odd"})),
        ("addon.pathtools.cornerSet", json!({"ids": [2], "radius": 5, "minAngle": f64::MAX, "maxAngle": -1e-300})),
        ("addon.pathtools.cornerRemove", json!({"ids": [0, 1, 2, 3, u64::MAX]})),
        ("addon.pathtools.cornerRemove", json!({"items": [{"id": 2, "anchors": [u64::MAX]}]})),
        ("addon.pathtools.slideAnchor", json!({"id": 2, "anchor": 1, "t": 0.98})),
        ("addon.pathtools.slideAnchor", json!({"id": 2, "subpath": u64::MAX, "anchor": 0, "t": -0.5})),
        ("addon.pathtools.slideAnchor", json!({"id": 2, "anchor": u64::MAX, "t": 1e308})),
        ("addon.pathtools.slideAnchor", json!({"id": u64::MAX, "anchor": "x", "t": "y"})),
        // Path Precision Tools: the Shared Edge Merge Tool and Keep Shared Points Together.
        ("addon.pathtools.mergeEdge", json!({"a": 2, "b": 3, "at": [0, 0]})),
        ("addon.pathtools.mergeEdge", json!({"a": 2, "b": 3, "at": [10, 10], "diameter": 200, "tolerance": 3, "ends": true})),
        ("addon.pathtools.mergeEdge", json!({"a": 2, "b": 2, "at": [0, 0]})),
        ("addon.pathtools.mergeEdge", json!({"a": 2, "b": u64::MAX, "at": [1e308, -1e308]})),
        ("addon.pathtools.mergeEdge", json!({"a": 2, "b": 3, "at": [1, 2, 3], "diameter": 1e308, "tolerance": -1, "follow": "up"})),
        ("addon.pathtools.mergeEdge", json!({"a": "x", "b": null, "at": "y", "follow": 3, "ends": "z"})),
        ("addon.pathtools.movePointsTogether", json!({"enabled": "maybe"})),
        ("addon.pathtools.movePointsTogether", json!({"enabled": true})),
        ("addon.pathtools.slideAnchor", json!({"id": 2, "anchor": 1, "t": 0.5})),
        ("addon.pathtools.movePointsTogether", json!({"enabled": false})),
        // Path Precision Tools: Trim at Crossings.
        ("addon.pathtools.trim", json!({"at": [1e308, -1e308], "tolerance": 1e308})),
        ("addon.pathtools.trim", json!({"at": ["x", null], "rect": [0, 0, f64::NAN, 1], "points": "all"})),
        ("addon.pathtools.trim", json!({"rect": [-1e7, -1e7, 2e7, 2e7]})),
        ("addon.pathtools.trim", json!({"rect": [0, 0, -1e308, 1e308]})),
        ("addon.pathtools.trim", json!({"points": [[0, 0], [1e7, 1e7], [-1e7, 5], [0, 0]]})),
        ("addon.pathtools.trim", json!({"points": [[0, 0], [1, "y"], null]})),
        ("addon.pathtools.trim", json!({"at": [50, 50], "tolerance": 100})),
        // Path Precision Tools: Tangent Circle.
        ("addon.pathtools.tangentCircle", json!({"ids": [2, 3], "radius": 1e6, "circle": u64::MAX})),
        ("addon.pathtools.tangentCircle", json!({"ids": [2, 3, 4], "radius": f64::MIN_POSITIVE, "circle": -1})),
        ("addon.pathtools.tangentCircle", json!({"ids": [2, 2], "radius": "1 mm"})),
        ("addon.pathtools.tangentCircle", json!({"ids": [2, 3], "radius": 0.01, "circle": 64})),
        ("addon.pathtools.tangentCircle", json!({"ids": [2, 3, 4]})),
        ("addon.pathtools.tangentCircle", json!({"ids": "x", "radius": f64::NAN, "circle": 1.5})),
        // Arrange Tools add-on.
        ("addon.arrange.grid", json!({"columns": u64::MAX, "gapX": 1e6, "gapY": -1e6, "centerOnArtboard": true})),
        ("addon.arrange.grid", json!({"layout": "row", "gapX": f64::MAX, "columns": -1})),
        ("addon.arrange.grid", json!({"layout": "column", "gapX": -1e6})),
        ("addon.arrange.offset", json!({"direction": "column", "gap": -1e6, "order": "position", "reverse": true})),
        ("addon.arrange.offset", json!({"direction": "diagonal", "gap": f64::MAX, "order": 3, "reverse": "x"})),
        ("addon.arrange.swap", json!({"size": true, "scaleStrokes": true})),
        ("addon.arrange.replace", json!({"fit": "proportional", "keep": true})),
        ("addon.arrange.replace", json!({"fit": "bounds", "scaleStrokes": true})),
        ("addon.arrange.size", json!({"width": 1e6, "height": 0.001, "reference": 8, "scaleStrokes": true})),
        ("addon.arrange.size", json!({"width": 0.001, "proportional": true, "reference": u64::MAX})),
        ("addon.arrange.match", json!({"size": "both", "rotate": true, "stacking": true, "reference": 8, "scaleStrokes": true})),
        ("addon.arrange.match", json!({"source": "bottom", "size": "width", "patterns": true})),
        ("addon.arrange.match", json!({"source": "key", "rotate": true})),
        ("addon.arrange.match", json!({"source": "nope", "size": 3, "rotate": "x", "reference": u64::MAX})),
        ("addon.arrange.groupOverlapping", json!({"ids": "x", "junk": f64::MAX})),
        ("addon.arrange.groupRows", json!({"direction": "column"})),
        ("addon.arrange.groupRows", json!({"direction": "diagonal", "junk": f64::MAX})),
        ("addon.arrange.randomizeOpacity", json!({"min": 0, "max": 100, "seed": u64::MAX})),
        ("addon.arrange.randomizeOpacity", json!({"min": f64::MAX, "max": -1e308, "seed": -1, "ids": [u64::MAX]})),
        ("addon.arrange.randomizeOpacity", json!({"min": 100, "max": 0, "seed": 1e308, "ids": []})),
        ("addon.arrange.sort", json!({"by": "area", "apply": "area", "distribute": true, "scaleStrokes": true})),
        ("addon.arrange.sort", json!({"by": "stacking", "apply": "stacking", "order": "random", "seed": u64::MAX})),
        ("addon.arrange.sort", json!({"by": "opacity", "apply": "y", "order": "descending", "ids": [u64::MAX]})),
        ("addon.arrange.sort", json!({"by": "x", "apply": "opacity", "distribute": true, "seed": 1e308, "ids": []})),
        ("addon.arrange.sort", json!({"by": "nope", "apply": null, "order": 3, "distribute": "x"})),
        ("addon.arrange.markBounds", json!({"style": "rectangle", "bounds": "visual", "weight": 1000, "color": "cmyk 0 100 100 0"})),
        ("addon.arrange.markBounds", json!({"length": 1e6, "weight": 0.01, "color": [0, 0, 1]})),
        ("addon.arrange.markBounds", json!({"length": f64::MAX, "weight": -1, "color": "#ff000080", "style": 3})),
        ("addon.arrange.markBounds", json!({"length": 1e-308, "bounds": "nope", "color": {"swatch": 1}})),
        ("addon.pathtools.divideDashes", json!({"dash": 1e-308, "gap": -1e308, "fit": "x"})),
        ("addon.pathtools.divideDashes", json!({"dash": 0.01, "gap": 1e6, "fit": true, "removeGaps": false})),
        ("addon.pathtools.divideDashes", json!({"dash": f64::MAX, "gap": [0], "removeGaps": null})),
        ("addon.pathtools.commonTangents", json!({"tangents": "all", "centerline": true})),
        ("addon.pathtools.commonTangents", json!({"tangents": "x", "centerline": "y", "ids": [u64::MAX, -1]})),
        ("addon.pathtools.commonTangents", json!({"tangents": null, "ids": [1, 2, 3, 4], "centerline": null})),
        ("addon.pathtools.commonTangents", json!({"tangents": ["external"], "ids": "all"})),
        ("addon.pathtools.expandDashes", json!({})),
        ("addon.pathtools.expandDashes", json!({"ids": [0, 1, 2, 3, u64::MAX]})),
        ("addon.pathtools.expandDashes", json!({"ids": "x", "junk": f64::MAX})),
        ("addon.pathtools.bridge", json!({"radius": 1e-308, "keepOriginals": "x"})),
        ("addon.pathtools.bridge", json!({"radius": 1000, "keepOriginals": true, "ids": [0, 1, 2, 3, u64::MAX]})),
        ("addon.pathtools.bridge", json!({"radius": f64::MAX, "ids": [1, 1], "junk": [0]})),
        ("addon.pathtools.bridge", json!({"gap": -1e308, "reach": f64::MAX, "ids": [0, 1, 2]})),
        ("addon.pathtools.bridge", json!({"gap": 1000, "reach": 10000, "radius": null, "keepOriginals": true})),
        // Refused before anything is written: no format of that name, a time that is no time.
        ("addon.document.saveTimestampedCopy", json!({"format": "png", "folder": 7})),
        ("addon.document.saveTimestampedCopy", json!({"format": "svg", "time": [1e308], "folder": null})),
        ("addon.document.symbolsFromLayers", json!({"layers": "x", "replace": 3})),
        ("addon.document.symbolsFromLayers", json!({"layers": [1e308, -1, null, u64::MAX], "replace": true})),
        ("addon.document.symbolsFromLayers", json!({"layers": [], "replace": true})),
        ("addon.document.floodFillArtboards", json!({"artboards": [1e308, -1, null, u64::MAX], "color": [1e308]})),
        ("addon.document.floodFillArtboards", json!({"all": true, "artboards": "x", "layer": {"name": 3}})),
        ("addon.document.floodFillArtboards", json!({"color": {"c": f64::MAX, "m": -1e308, "y": 0, "k": 0}, "layer": "\u{0}"})),
        // Packaging Tools add-on.
        ("addon.packaging.setRole", json!({"role": "cut", "ids": [u64::MAX], "overprint": "no"})),
        ("addon.packaging.setRole", json!({"role": ["crease"], "ids": "all"})),
        ("addon.packaging.setRole", json!({"role": "none", "overprint": null})),
        ("addon.packaging.roles", json!({"ids": [-1, 1e300]})),
        ("addon.packaging.setRoleSwatch", json!({"role": "perforation", "swatch": "[Registration]"})),
        ("addon.packaging.setRoleSwatch", json!({"role": "cut", "swatch": 5})),
        ("addon.packaging.check", json!({"ids": [u64::MAX, -1], "select": "yes", "tolerance": 1e308})),
        ("addon.packaging.check", json!({"tolerance": "-5 mm", "select": true})),
        ("addon.packaging.check", json!({"ids": [], "tolerance": null})),
        // Smart Pen add-on.
        ("addon.pen.append", json!({"id": 2, "x": 1e308, "y": 0, "in": [1e308, -1e308]})),
        ("addon.pen.append", json!({"id": 2, "subpath": u64::MAX, "x": 0, "y": 0, "segment": "curved"})),
        ("addon.pen.append", json!({"id": 2, "x": 9.9e8, "y": -9.9e8, "in": [-9.9e8, 9.9e8], "out": [9.9e8, 9.9e8], "segment": "curved"})),
        ("addon.pen.close", json!({"id": 2, "subpath": u64::MAX, "segment": "curved"})),
        ("addon.pen.close", json!({"id": 3, "segment": "straight"})),
        ("addon.pen.segment", json!({"id": 2, "segment": u64::MAX, "curved": true})),
        ("addon.pen.segment", json!({"id": 2, "subpath": 0, "segment": 0, "curved": "yes"})),
        ("addon.pen.removePoint", json!({"id": 2, "anchor": u64::MAX, "plain": true})),
        ("addon.pen.removePoint", json!({"id": 2, "anchor": 0})),
        ("addon.pen.togglePoint", json!({"id": 2, "anchor": 0, "ratio": 1e308})),
        ("addon.pen.togglePoint", json!({"id": 2, "subpath": 0, "anchor": 1})),
        ("addon.pen.reshape", json!({"id": 2, "segment": 0, "t": 0.0, "dx": 9.9e8, "dy": -9.9e8, "mode": "keepAngles"})),
        ("addon.pen.reshape", json!({"id": 2, "segment": 0, "t": "x", "dx": 1, "dy": 1, "mode": "symmetric"})),
        ("addon.pen.nextSegment", json!({"curved": "yes"})),
        ("addon.pen.closeJoin", json!({"ids": [u64::MAX]})),
        // Cutting Tools add-on.
        ("addon.cutting.weed", json!({"margin": 1e5, "count": 1000, "gap": 1e5, "direction": "both"})),
        ("addon.cutting.weed", json!({"margin": -1, "count": 1.5, "spacing": 0, "gap": f64::MAX, "weight": 1e308})),
        ("addon.cutting.weed", json!({"spacing": 1e-300, "box": "no", "direction": ["both"], "swatch": 5})),
        ("addon.cutting.weed", json!({"spacing": "1 mm", "box": false, "direction": "vertical", "swatch": "no such swatch"})),
        ("addon.cutting.weed", json!({"count": u64::MAX, "margin": "x", "gap": null, "weight": 0})),
        ("addon.cutting.banner", json!({"hem": 1e5, "grommetInset": 1e5, "spacing": 1e-300, "diameter": 1000})),
        ("addon.cutting.banner", json!({"hem": -1, "spacing": f64::MAX, "weight": 1e308, "top": "no", "allArtboards": 1})),
        ("addon.cutting.banner", json!({"hem": 0, "grommetInset": 0, "spacing": 0.01, "allArtboards": true})),
        ("addon.cutting.banner", json!({"spacing": "1 mm", "grommets": false, "swatch": 5, "left": null})),
        ("addon.cutting.banner", json!({"top": false, "right": false, "bottom": false, "left": false, "allArtboards": false})),
        ("addon.cutting.nest", json!({"width": 1e6, "height": 1e6, "margin": 1e5, "spacing": 1e5, "roll": true})),
        ("addon.cutting.nest", json!({"width": 1e-300, "height": f64::MAX, "margin": -1, "spacing": "1 mm", "artboard": u64::MAX})),
        ("addon.cutting.nest", json!({"width": 0, "height": 0, "margin": 0, "spacing": 0, "usePreviewBounds": "no", "patterns": 1})),
        ("addon.cutting.nest", json!({"roll": null, "artboard": -1, "width": "1 in", "height": [1]})),
        ("addon.cutting.nest", json!({"rotate": true, "roll": true, "width": 1e-6, "margin": 0, "spacing": 0, "usePreviewBounds": true})),
        ("addon.cutting.nest", json!({"rotate": "yes", "width": f64::NAN, "spacing": -0.0})),
        // Type Tools add-on.
        ("addon.type.textTweaker", json!({"attribute": "size", "from": 1296, "to": 0.1, "shape": "random", "seed": u64::MAX})),
        ("addon.type.textTweaker", json!({"attribute": "tracking", "from": f64::MAX, "to": -1e308, "shape": "spike"})),
        ("addon.type.textTweaker", json!({"attribute": "rotation", "from": -360, "to": 360, "shape": "bow", "skipSpaces": false, "ids": [u64::MAX]})),
        ("addon.type.textTweaker", json!({"attribute": "hScale", "id": 2, "start": u64::MAX, "end": 0, "shape": "ease"})),
        ("addon.type.textTweaker", json!({"attribute": ["size"], "from": "x", "seed": 1e308, "skipSpaces": "no", "ids": "all"})),
        ("addon.type.releasePath", json!({"mode": "both", "keepOriginal": true, "ids": [0, 1, 2, 3, 4, 5, 6, 7, 8]})),
        ("addon.type.releasePath", json!({"mode": "path", "ids": [0, 1, 2, 3, 4, 5, 6, 7, 8, u64::MAX]})),
        ("addon.type.releasePath", json!({"mode": "text", "keepOriginal": false, "id": 2})),
        ("addon.type.releasePath", json!({"mode": ["both"], "keepOriginal": "no", "ids": "all", "id": -1})),
        ("addon.type.releasePath", json!({"mode": "nope", "keepOriginal": 1e308, "ids": [1.5, null, "x"]})),
        // Unit Converter add-on.
        ("addon.units.convert", json!({"value": f64::MAX, "unit": "yards"})),
        ("addon.units.convert", json!({"value": "1e308m*1e308", "unit": "q"})),
        ("addon.units.convert", json!({"value": "-2p6/0", "unit": ["mm"]})),
        ("addon.units.convert", json!({"value": [1], "unit": 5})),
        ("addon.units.selectionSize", json!({"ids": [u64::MAX]})),
        // Cutting Tools add-on: Stencil Bridges.
        ("addon.cutting.bridges", json!({"width": 0.01, "count": 16, "direction": "shortest", "keepOriginal": true})),
        ("addon.cutting.bridges", json!({"width": 1000, "count": 1, "direction": "horizontal", "keepOriginal": false})),
        ("addon.cutting.bridges", json!({"width": "3 mm", "direction": "vertical"})),
        ("addon.cutting.bridges", json!({"width": f64::MAX, "count": 1e308, "direction": ["vertical"], "keepOriginal": "no"})),
        ("addon.cutting.bridges", json!({"width": -1, "count": -3, "direction": "diagonal", "keepOriginal": 1e308})),
        ("addon.cleanup.breakText", json!({"by": "glyphs", "ids": [0, 1, 2, 3, 4, 5, 6, 7, 8, u64::MAX]})),
        ("addon.cleanup.breakText", json!({"by": ["lines"]})),
        ("addon.cleanup.breakText", json!({"by": "paragraphs"})),
        ("addon.cleanup.breakText", json!({"by": "words", "ids": "all"})),
        ("addon.cleanup.combineText", json!({"ids": [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]})),
        ("addon.cleanup.combineText", json!({"ids": [-1, 1e308]})),
        ("addon.cleanup.joinText", json!({"ids": [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]})),
        ("addon.cleanup.joinText", json!({"ids": [-1, 1e308, "x"]})),
        ("addon.cleanup.removeBreaks", json!({"kind": "paragraph", "ids": [1, 2, 3, 4, 5, 6, 7, 8, u64::MAX]})),
        ("addon.cleanup.removeBreaks", json!({"kind": 3})),
        ("addon.cleanup.removeBreaks", json!({"kind": "line", "ids": null})),
        ("addon.cleanup.splitText", json!({"at": 1e308})),
        ("addon.cleanup.alignInPlace", json!({"align": "right", "ids": [1, 2, 3, 4, 5, 6, 7, 8]})),
        ("addon.cleanup.alignInPlace", json!({"align": null, "ids": [-1]})),
        ("addon.cleanup.resetTextTransform", json!({"scale": "yes"})),
        ("addon.cleanup.resetTextTransform", json!({"scale": true, "ids": [1, 2, 3, 4, 5, 6, 7, 8]})),
        ("addon.cleanup.replaceFonts", json!({"font": ""})),
        ("addon.cleanup.replaceFonts", json!({"font": ["Source Sans 3"]})),
        ("addon.cleanup.replaceFonts", json!({"font": "\u{0}"})),
    ];
    let mut failures = vec![];
    for fx in Fixture::ALL {
        for (id, p) in &cases {
            if let Some(f) = probe(fx, id, p) {
                failures.push(f);
            }
        }
    }
    // A call refuses a number outside an effect's range, and a saved step stores it for the effect to draw.
    let mut drawn = std::collections::HashSet::new();
    for (_, p) in cases.iter().filter(|(id, _)| *id == "effect.apply") {
        match replay_and_draw(p) {
            Ok(effects) => drawn.extend(effects),
            Err(f) => failures.push(f),
        }
    }
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
    for effect in ["distort.zigZag", "distort.transform", "blur.smart", "pixelate.crystallize", "artistic.sponge", "texture.patchwork"] {
        assert!(drawn.contains(effect), "{effect} was not drawn");
    }
}

/// Plays `effect.apply` with `params` as a saved step on one rectangle and draws the document. Returns the ids of the
/// effects that the rectangle then has, or a failure description.
fn replay_and_draw(params: &Value) -> Result<Vec<String>, String> {
    let mut s = Fixture::Single.session();
    // A step that the command refuses leaves the rectangle without an effect.
    if let Err(msg) = catch_quiet(|| no_panic(s.replay("effect.apply", params))) {
        return Err(format!("PANIC in the saved step effect.apply {params}: {msg}"));
    }
    check_session(&s).map_err(|e| format!("saved step effect.apply {params}: {e}"))?;
    let doc = s.doc().map_err(|e| e.to_string())?.doc.clone();
    let region = craft_geom::Rect::new(0.0, 0.0, 200.0, 160.0);
    catch_quiet(|| vectorcraft_render::Renderer::new().render_region(&doc, region, 1.0, true))
        .map_err(|msg| format!("PANIC drawing effect.apply {params}: {msg}"))?;
    let nodes = doc.layers.iter().filter_map(|layer| layer.children()).flatten();
    Ok(nodes.flat_map(|n| n.appearance.effects.iter().map(|e| e.id.clone())).collect())
}

/// Artwork Cleanup's text tools while a Type tool edits type with junk ranges (past the end,
/// reversed, inside a character): never a panic, and the document stays sound.
#[test]
fn cleanup_text_tools_with_junk_editing_ranges() {
    let ranges = [(0, u64::MAX / 4), (u64::MAX, 1), (5, 5), (1, 2), (u64::MAX / 4, u64::MAX / 4)];
    let mut failures = vec![];
    for fx in Fixture::ALL {
        let mut texts = vec![];
        for l in &fx.session().doc().unwrap().doc.layers {
            l.walk(&mut |n| {
                if matches!(n.kind, vectorcraft_doc::NodeKind::Text(_)) {
                    texts.push(n.id.0);
                }
            });
        }
        for id in texts {
            for (anchor, caret) in ranges {
                for (cmd, p) in [("addon.cleanup.splitText", json!({})), ("addon.cleanup.removeBreaks", json!({"kind": "paragraph"}))] {
                    let mut s = fx.session();
                    let r = catch_quiet(|| {
                        let _ = s.execute("select.set", &json!({"ids": [id]}));
                        let _ = s.select_tool("type", Default::default());
                        s.set_tool_option("textSelection", &json!({"editing": id, "anchor": anchor, "caret": caret}));
                        no_panic(s.execute(cmd, &p))
                    });
                    if let Err(msg) = r {
                        failures.push(format!("PANIC {cmd} {id} {anchor}..{caret} [{fx:?}]: {msg}"));
                    } else if let Err(e) = check_session(&s) {
                        failures.push(format!("{cmd} {id} {anchor}..{caret} [{fx:?}]: {e}"));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}

/// Shape Builder Tool Options (Gap Detection) with junk values: never a panic, and the tool still
/// answers with options and works on a drag afterwards.
#[test]
fn shape_builder_options_junk() {
    let cases = [
        json!({"values": {"gapDetection": true, "gapLength": 1e308}}),
        json!({"values": {"gapDetection": "yes", "gapLength": -1e308}}),
        json!({"values": {"gapDetection": null, "gapLength": "NaN"}}),
        json!({"values": {"gapDetection": [true], "gapLength": [1, 2]}}),
        json!({"values": {"gapDetection": true, "gapLength": "1e999"}}),
        json!({"values": {"gapLength": {"a": 1}, "bogus": 1}}),
        json!({"key": "gapLength", "value": f64::MAX}),
        json!({"key": "gapLength", "value": f64::MIN_POSITIVE}),
        json!({"key": "gapDetection"}),
        json!({"key": "gapDetection", "value": 1}),
        json!({"values": [1, 2]}),
        json!({"values": "x"}),
    ];
    let mut failures = vec![];
    for fx in Fixture::ALL {
        for p in &cases {
            let mut s = fx.session();
            let r = catch_quiet(|| {
                let _ = s.select_tool("shapeBuilder", Default::default());
                let _ = s.set_tool_option_cmd(p);
                let _ = s.set_tool_option_cmd(&json!({"values": {"gapDetection": true}}));
                no_panic(s.execute("shapeBuilder.regions", &json!({})))
            });
            if let Err(msg) = r {
                failures.push(format!("PANIC {p} [{fx:?}]: {msg}"));
            } else if let Err(e) = check_session(&s) {
                failures.push(format!("{p} [{fx:?}]: {e}"));
            }
        }
    }
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}

/// Area Type Options with junk fit and flow values, on selected area type (the fixtures have none), with
/// text that overflows: never a panic, the document stays sound, and editing still works.
#[test]
fn area_options_fit_junk() {
    let cases = [
        json!({"fit": "shrinkText", "fitMinPercent": 1e308}),
        json!({"fit": "shrinkText", "fitMinPercent": -1e308}),
        json!({"fit": "shrinkText", "fitMinPercent": "x"}),
        json!({"fit": {"shrinkText": {"minPercent": -5}}}),
        json!({"fit": {"shrinkText": {"minPercent": "a"}}}),
        json!({"fit": {"shrinkText": null}}),
        json!({"fit": {"autoHeight": 1}}),
        json!({"fit": {"bogus": {}}}),
        json!({"fit": [1, 2]}),
        json!({"fit": ""}),
        json!({"fit": "AUTO-HEIGHT", "height": 1e308, "width": -1e308}),
        json!({"fit": "autoHeight", "columns": u64::MAX, "gutter": 1e308, "inset": 1e308}),
        json!({"fit": "autoHeight", "rows": 5, "inset": -1}),
        json!({"fit": "shrinkText", "columns": 100, "gutter": 0, "inset": 10000}),
        json!({"fitMinPercent": 50}),
        json!({"fit": "none", "fitMinPercent": 1e-308}),
        json!({"flow": "rows", "rows": u64::MAX, "columns": u64::MAX, "gutter": 1e308}),
        json!({"flow": "rows", "fit": "shrinkText", "rows": 3, "columns": 3}),
        json!({"flow": "rows", "fit": "autoHeight", "columns": 4}),
        json!({"flow": {"rows": 1}}),
        json!({"flow": [1]}),
    ];
    let story = "Words that overflow a small frame. ".repeat(40);
    let mut failures = vec![];
    for (size, (w, h)) in [(12.0, (120.0, 40.0)), (0.1, (1.0, 1.0)), (1296.0, (100_000.0, 1.0))] {
        for p in &cases {
            let mut s = Fixture::Multi.session();
            let made = no_panic(s.execute("text.create", &json!({"x": 10, "y": 10, "size": size, "text": story, "area": {"width": w, "height": h}})));
            let Ok(made) = made else { continue };
            let id = made["id"].as_u64().unwrap_or(0);
            let r = catch_quiet(|| no_panic(s.execute("text.areaOptions", p)));
            match r {
                Err(m) => failures.push(format!("PANIC text.areaOptions {p} [{size} pt, {w}×{h}]: {m}")),
                Ok(_) => {
                    let typed = catch_quiet(|| no_panic(s.execute("text.editRange", &json!({"id": id, "start": 0, "insert": "More words. "}))));
                    if typed.is_err() {
                        failures.push(format!("PANIC typing after text.areaOptions {p}"));
                    }
                    if let Err(e) = check_session(&s) {
                        failures.push(format!("text.areaOptions {p} [{size} pt]: {e}"));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}

/// A live polygon's Polygon Properties with junk values (the fixtures have no polygon), drawn
/// plain, scaled unevenly and flattened to nothing: never a panic, and the document stays sound.
#[test]
fn polygon_properties_junk() {
    let mut cases: Vec<Value> = vec![json!({"makeSidesEqual": true}), json!({"sides": u64::MAX, "sideLength": 1e-300, "makeSidesEqual": true})];
    for key in ["polygonRadius", "sideLength", "polygonAngle"] {
        for v in junk_values() {
            cases.push(json!({ key: v }));
        }
    }
    let mut failures = vec![];
    for scale in [None, Some((300.0, 20.0)), Some((1e-300, 100.0))] {
        for p in &cases {
            let mut s = Fixture::Multi.session();
            let Ok(_) = no_panic(s.execute("shape.polygon", &json!({"cx": 100, "cy": 100, "radius": 40, "sides": 7, "rotation": 10}))) else {
                continue;
            };
            if let Some((sx, sy)) = scale {
                let _ = no_panic(s.execute("object.scale", &json!({"sx": sx, "sy": sy})));
            }
            match catch_quiet(|| no_panic(s.execute("object.setLiveShape", p))) {
                Err(m) => failures.push(format!("PANIC object.setLiveShape {p} [{scale:?}]: {m}")),
                Ok(_) => {
                    if let Err(e) = catch_quiet(|| check_all(&mut s)).unwrap_or_else(|m| Err(format!("panic in checks: {m}"))) {
                        failures.push(format!("object.setLiveShape {p} [{scale:?}]: {e}"));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}

/// A live rectangle's and ellipse's Rectangle and Ellipse Angle with junk values, drawn plain,
/// scaled unevenly, flattened to nothing and sheared: never a panic, and the document stays sound.
#[test]
fn rectangle_and_ellipse_angle_junk() {
    let mut failures = vec![];
    for (shape, key) in [("shape.rectangle", "rectangleAngle"), ("shape.ellipse", "ellipseAngle")] {
        for xf in [
            None,
            Some(("object.scale", json!({"sx": 300, "sy": 20}))),
            Some(("object.scale", json!({"sx": 1e-300, "sy": 100}))),
            Some(("object.shear", json!({"angle": 40}))),
        ] {
            for v in junk_values() {
                let p = json!({ key: v });
                let mut s = Fixture::Multi.session();
                let Ok(_) = no_panic(s.execute(shape, &json!({"x": 60, "y": 60, "width": 80, "height": 50}))) else { continue };
                if let Some((cmd, q)) = &xf {
                    let _ = no_panic(s.execute(cmd, q));
                }
                match catch_quiet(|| no_panic(s.execute("object.setLiveShape", &p))) {
                    Err(m) => failures.push(format!("PANIC object.setLiveShape {p} [{xf:?}]: {m}")),
                    Ok(_) => {
                        if let Err(e) = catch_quiet(|| check_all(&mut s)).unwrap_or_else(|m| Err(format!("panic in checks: {m}"))) {
                            failures.push(format!("object.setLiveShape {p} [{xf:?}]: {e}"));
                        }
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}

/// A live line's Line Properties with junk values (the fixtures have no line), on a line, a line
/// whose ends meet and one at the coordinate limit: never a panic, and the document stays sound.
#[test]
fn line_properties_junk() {
    let mut cases: Vec<Value> = vec![json!({"lineLength": 4.0e6, "lineAngle": 45})];
    for key in ["lineLength", "lineAngle"] {
        for v in junk_values() {
            cases.push(json!({ key: v }));
        }
    }
    let mut failures = vec![];
    for (a, b) in [((10.0, 20.0), (110.0, 70.0)), ((50.0, 50.0), (50.0, 50.0)), ((-4.0e6, 4.0e6), (4.0e6, -4.0e6))] {
        for p in &cases {
            let mut s = Fixture::Multi.session();
            let Ok(_) = no_panic(s.execute("shape.line", &json!({"x1": a.0, "y1": a.1, "x2": b.0, "y2": b.1}))) else {
                continue;
            };
            match catch_quiet(|| no_panic(s.execute("object.setLiveShape", p))) {
                Err(m) => failures.push(format!("PANIC object.setLiveShape {p} [{a:?} {b:?}]: {m}")),
                Ok(_) => {
                    if let Err(e) = catch_quiet(|| check_all(&mut s)).unwrap_or_else(|m| Err(format!("panic in checks: {m}"))) {
                        failures.push(format!("object.setLiveShape {p} [{a:?} {b:?}]: {e}"));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}

/// The params `fuzzed_calls_keep_documents_serializable` sends `c`: each key with each of the
/// first junk values, a string under a file or folder key replaced by a location inside `path`'s
/// folder.
fn serializable_cases(c: &vectorcraft_engine::CommandSpec, path: &str) -> Vec<Value> {
    if heavy(c.id) || c.id.starts_with("file.") {
        return vec![];
    }
    let mut cases = vec![];
    for v in junk_values().iter().take(8) {
        for k in command_param_keys(c) {
            cases.push(json!({ k.as_str(): safe_value_for_command(c, &k, v, path) }));
        }
    }
    cases
}

/// After a successful fuzzed call, the document still round-trips and exports.
#[test]
fn fuzzed_calls_keep_documents_serializable() {
    let dir = vectorcraft_testkit::TempDir::new("sweep");
    let path = safe_path(&dir);
    let mut failures = vec![];
    for c in command_specs() {
        for p in serializable_cases(c, &path) {
            let mut s = Fixture::Multi.session();
            let ok = catch_quiet(|| s.execute(c.id, &p)).map(|r| r.is_ok()).unwrap_or(false);
            if ok && let Err(e) = catch_quiet(|| check_all(&mut s)).unwrap_or_else(|m| Err(format!("panic in checks: {m}"))) {
                failures.push(format!("{} {p}: {e}", c.id));
            }
        }
    }
    failures.sort();
    failures.dedup();
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.iter().take(40).cloned().collect::<Vec<_>>().join("\n"));
}

/// Undo after any successful command in the Multi fixture restores the exact document.
#[test]
fn every_command_undoes_exactly() {
    let mut failures = vec![];
    for c in command_specs() {
        if matches!(c.id, "edit.undo" | "edit.redo") || c.id.starts_with("file.") || c.id.starts_with("document.") {
            continue;
        }
        let mut s = Fixture::Multi.session();
        let before = doc_json(&s.doc().unwrap().doc);
        let depth = s.doc().unwrap().history.undo.len();
        let source = s.active_index().unwrap();
        let Ok(Ok(_)) = catch_quiet(|| s.execute(c.id, &json!({}))) else { continue };
        // A command that makes a new document and makes it active leaves the source document as it is.
        if s.active_index() != Some(source) {
            if s.documents().get(source).map(|d| doc_json(&d.doc)).as_ref() != Some(&before) {
                failures.push(format!("{}: changed the source document while making another active", c.id));
            }
            continue;
        }
        if s.doc().unwrap().history.undo.len() > depth {
            let _ = no_panic(s.execute("edit.undo", &json!({})));
            let after = doc_json(&s.doc().unwrap().doc);
            if after != before {
                failures.push(format!("{}: {}", c.id, vectorcraft_testkit::invariants::first_diff(&before, &after, "$")));
            }
        } else if doc_json(&s.doc().unwrap().doc) != before && !c.params.contains("View state: not an undo step") {
            failures.push(format!("{}: changed the document without an undo step", c.id));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Data Recovery reads whatever its store holds: damaged copies and details fail cleanly, and junk
/// params never panic.
#[test]
// test-lint: allow census fuzz test over junk params and a damaged store; it fails on a panic or when check_session finds a broken document
fn recovery_commands_with_a_damaged_store_and_junk_params() {
    use std::sync::Arc;
    use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore};
    let store = Arc::new(MemoryStore::default());
    for (name, bytes) in [
        ("1-1/bad-1.vectorcraft", &b"{not json"[..]),
        ("1-1/bad-1.json", b"[1, 2"),
        ("1-1/gz-1.vectorcraft", &[0x1f, 0x8b, 0, 1, 2][..]),
        ("1-1/meta-only.json", br#"{"title": 5, "path": [], "saved": "x"}"#),
        ("2-1/heartbeat", b"not a number"),
        ("2-1/x.vectorcraft", b"{}"),
        ("../escape.vectorcraft", b"{}"),
        ("no-area.vectorcraft", b"{}"),
        ("/.vectorcraft", b"{}"),
    ] {
        store.write(name, bytes).unwrap();
    }
    let dir = vectorcraft_testkit::TempDir::new("sweep");
    let path = safe_path(&dir);
    for fx in Fixture::ALL {
        for id in ["file.recovery.save", "file.recovery.list", "file.recovery.restore", "file.recovery.discard"] {
            let spec = command_specs().iter().find(|c| c.id == id).unwrap();
            for p in std::iter::once(json!({})).chain(junk_params_for_command(spec, &path)) {
                let mut s = fx.session();
                s.recovery.set_store(store.clone());
                let r = catch_quiet(|| no_panic(s.execute(id, &p)));
                assert!(r.is_ok(), "PANIC {id} {p} [{fx:?}]");
                check_session(&s).unwrap_or_else(|e| panic!("{id} {p} [{fx:?}]: {e}"));
            }
        }
    }
}

/// Envelope Distort's commands on warp, mesh and top-object envelopes (selected, and with their
/// content selected in Edit Contents) with `{}` and junk params: never a panic, an open
/// interaction or a broken tree.
#[test]
fn envelope_commands_with_junk_params_on_envelopes() {
    let dir = vectorcraft_testkit::TempDir::new("sweep");
    let path = safe_path(&dir);
    let makes: [(&str, Value); 3] = [
        ("object.envelope.makeWithWarp", json!({"style": "twist", "bend": 80})),
        ("object.envelope.makeWithMesh", json!({"rows": 2, "cols": 3})),
        ("object.envelope.makeWithTopObject", json!({})),
    ];
    let mut failures = vec![];
    for (make, mp) in &makes {
        for editing in [false, true] {
            let ids: Vec<&str> =
                command_specs().iter().map(|c| c.id).filter(|id| id.starts_with("object.envelope.") || id.starts_with("object.mesh.")).collect();
            for id in ids {
                let spec = command_specs().iter().find(|c| c.id == id).unwrap();
                for p in std::iter::once(json!({})).chain(junk_params_for_command(spec, &path)) {
                    let mut s = Fixture::Multi.session();
                    if s.execute(make, mp).is_err() {
                        failures.push(format!("{make} failed on the Multi fixture"));
                        continue;
                    }
                    if editing {
                        let _ = no_panic(s.execute("object.envelope.editContents", &json!({"editing": true})));
                    }
                    let r = catch_quiet(|| no_panic(s.execute(id, &p)));
                    if r.is_err() {
                        failures.push(format!("PANIC {id} {p} [{make}, editing {editing}]"));
                    } else if s.in_interaction() {
                        failures.push(format!("{id} {p} [{make}]: left an interaction open"));
                    } else if let Err(e) = check_session(&s) {
                        failures.push(format!("{id} {p} [{make}]: {e}"));
                    }
                }
            }
        }
    }
    failures.sort();
    failures.dedup();
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.iter().take(40).cloned().collect::<Vec<_>>().join("\n"));
}

/// Inline graphics in text (a symbol set in a run of type): text commands with `{}`, junk and
/// structured junk (bad symbol names, offsets inside or past the graphic's character, malformed
/// inline runs) never panic, leave an interaction open or break the tree, and the document still
/// round-trips and exports.
#[test]
fn text_commands_with_junk_params_on_inline_graphics() {
    use vectorcraft_testkit::fixtures::{ellipse, exec, id_of, select};
    let dir = vectorcraft_testkit::TempDir::new("sweep");
    let path = safe_path(&dir);
    let setup = || {
        let mut s = Fixture::Multi.session();
        let e = ellipse(&mut s, 400.0, 300.0, 20.0, 20.0);
        select(&mut s, &[e]);
        exec(&mut s, "symbol.new", json!({"name": "Dot"}));
        let t = id_of(&exec(&mut s, "text.create", json!({"x": 20, "y": 200, "text": "ab cd", "size": 20})));
        exec(&mut s, "text.insertInline", json!({"id": t.0, "at": 2, "symbol": "Dot", "scale": 2}));
        select(&mut s, &[t]);
        (s, t)
    };
    let (_, t) = setup();
    let t = t.0;
    let style = json!({"font_family": "Source Sans 3", "size": 12, "fill": {"type": "none"}});
    let structured = [
        ("text.insertInline", json!({"id": t, "at": u64::MAX, "symbol": "Dot", "scale": 100})),
        ("text.insertInline", json!({"id": t, "at": 3, "symbol": "Dot", "scale": 1e-300, "shift": -1e5})),
        ("text.insertInline", json!({"id": t, "at": 3, "symbol": "\u{0}", "scale": 1})),
        ("text.insertInline", json!({"id": t, "at": 3, "symbol": "", "scale": f64::MAX})),
        ("text.insertInline", json!({"id": u64::MAX, "symbol": "Dot"})),
        ("text.insertInline", json!({"id": t, "at": "3", "symbol": ["Dot"], "scale": "big", "shift": null})),
        ("text.editRange", json!({"id": t, "start": 3, "end": 4, "insert": "x"})),
        ("text.editRange", json!({"id": t, "start": 4, "end": 3})),
        (
            "text.editRange",
            json!({"id": t, "start": 0, "end": 0, "runs": [{"text": "\u{FFFC}\u{FFFC}x", "style": style, "inline": {"symbol": "Dot", "scale": 1e308, "baseline_shift": -1e308}}]}),
        ),
        ("text.editRange", json!({"id": t, "start": 0, "end": 0, "runs": [{"text": "\u{FFFC}", "style": style, "inline": {"symbol": "Missing"}}]})),
        ("text.editRange", json!({"id": t, "start": 0, "end": 0, "runs": [{"text": "", "style": style, "inline": {"symbol": "Dot", "scale": -5}}]})),
        ("text.editRange", json!({"id": t, "runs": [{"text": "\u{FFFC}", "style": style, "inline": {"symbol": 5}}]})),
        ("text.setRangeStyle", json!({"id": t, "start": 3, "end": 4, "size": 1e308, "tracking": -1e308})),
        ("text.getRange", json!({"id": t, "start": 3, "end": 4})),
        ("type.insert", json!({"text": "\u{FFFC}"})),
        ("type.changeCase", json!({"case": "upper"})),
        ("type.smartPunctuation", json!({"quotes": true, "dashes": true, "ellipsis": true, "scope": "selection"})),
        ("type.convertToAreaType", json!({})),
        ("type.createOutlines", json!({})),
        ("symbol.delete", json!({"name": "Dot"})),
        ("symbol.delete", json!({"name": "Dot", "expandInstances": false})),
        ("symbol.update", json!({"name": "Dot"})),
    ];
    let mut failures = vec![];
    let mut run = |id: &str, p: &Value| {
        let (mut s, _) = setup();
        match catch_quiet(|| no_panic(s.execute(id, p))) {
            Err(msg) => failures.push(format!("PANIC {id} {p}: {msg}")),
            Ok(r) => {
                if s.in_interaction() {
                    failures.push(format!("{id} {p}: left an interaction open"));
                } else if let Err(e) = check_session(&s) {
                    failures.push(format!("{id} {p}: {e}"));
                } else if r.is_ok()
                    && let Err(e) = catch_quiet(|| check_all(&mut s)).unwrap_or_else(|m| Err(format!("panic in checks: {m}")))
                {
                    failures.push(format!("{id} {p}: {e}"));
                }
            }
        }
    };
    for (id, p) in &structured {
        run(id, p);
    }
    for id in ["text.insertInline", "text.editRange", "text.getRange", "text.setRangeStyle", "type.insert"] {
        let spec = command_specs().iter().find(|c| c.id == id).unwrap();
        for p in std::iter::once(json!({})).chain(junk_params_for_command(spec, &path)) {
            run(id, &p);
        }
    }
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}

/// Create Gradient Mesh on embedded, linked and broken images (bad pixels, zero size, a NaN
/// transform) with junk rows and columns: never a panic or a broken tree.
#[test]
fn gradient_mesh_from_images_with_junk_params() {
    use craft_geom::Affine;
    use vectorcraft_doc::{ImageBlob, ImageObject, LinkInfo, Node, NodeKind};
    let img = image::RgbaImage::from_fn(5, 3, |x, y| image::Rgba([x as u8 * 50, y as u8 * 90, 7, if x == 2 { 0 } else { 255 }]));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let params = [
        json!({}),
        json!({"rows": 1, "cols": 1}),
        json!({"rows": 50, "cols": 50}),
        json!({"rows": 0, "cols": 3}),
        json!({"rows": 51, "cols": 3}),
        json!({"rows": -1, "cols": 1e308}),
        json!({"rows": "x", "columns": null, "appearance": 5}),
        json!({"rows": 7, "cols": 9, "appearance": "edge", "highlight": f64::MAX}),
        json!({"at": [2.5, 1.0]}),
        json!({"at": [1e308, -1e308]}),
        json!({"ids": [u64::MAX]}),
    ];
    // (stored bytes, width, height, transform, linked)
    let variants: [(Vec<u8>, u32, u32, Affine, bool); 6] = [
        (png.clone(), 5, 3, Affine::scale(4.0), false),
        (png.clone(), 5, 3, Affine::scale(4.0), true),
        (png.clone(), 0, 0, Affine::scale(4.0), false),
        (png.clone(), 5, 3, Affine::new([f64::NAN, 0.0, 0.0, 1.0, 0.0, 0.0]), false),
        (png[..png.len() / 2].to_vec(), 5, 3, Affine::IDENTITY, false),
        (png.clone(), u32::MAX, u32::MAX, Affine::scale(1e300), false),
    ];
    let mut failures = vec![];
    for (i, (bytes, w, h, xf, linked)) in variants.iter().enumerate() {
        for p in &params {
            let mut s = Fixture::Empty.session();
            let placed = s.edit("Place", |d, sel| {
                d.images.insert("pic".into(), ImageBlob::png(bytes.clone()));
                let id = d.alloc_id();
                let link = linked.then(|| LinkInfo { path: "/nonexistent/pic.png".into(), ..Default::default() });
                let im = ImageObject { key: "pic".into(), width: *w, height: *h, xf: *xf, link, placement: Default::default(), pixels: None };
                d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(im))))?;
                sel.set([id]);
                Ok(())
            });
            if placed.is_err() {
                // Insert already refuses a NaN or out-of-range transform.
                assert!(i >= 3, "variant {i}: {placed:?}");
                continue;
            }
            let r = catch_quiet(|| no_panic(s.execute("object.mesh.create", p)));
            if r.is_err() {
                failures.push(format!("PANIC variant {i} {p}"));
            } else if let Err(e) = check_session(&s) {
                failures.push(format!("variant {i} {p}: {e}"));
            }
        }
    }
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}
