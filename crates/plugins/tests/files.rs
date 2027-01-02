//! The files a person picks for a run, read with `vc_file_read`: the bytes a run gets, and what it
//! can't reach.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;
use vectorcraft_plugins::host::{FILE_BAD_HANDLE, FILE_BAD_OFFSET, FILE_BUDGET, FILE_FAILED, FILE_OUTSIDE_MEMORY, FILE_TOO_LARGE};
use vectorcraft_plugins::permissions::{Grant, GrantToken};
use vectorcraft_plugins::picked::{MAX_FILE_BYTES, MAX_FILE_READ, MAX_FILES, PickedFile, PickedFiles};
use vectorcraft_plugins::{Error, INSTRUCTION_BUDGET, Limits, Plugin, registry, wat as tpl};

const INPUT: &[u8] = br#"{"objects":[]}"#;

/// What a test plug-in returns when it can't read its first file.
const NO_FILE: &str = "no file";

/// A filter `id` with the file parameters `art` (2 files) and `notes` (1 file).
fn manifest(id: &str) -> String {
    format!(
        r#"{{"id":"{id}","name":"Files","version":"1","kind":"filter","api":8,"permissions":["files.read"],
            "params":{{"art":{{"type":"file","extensions":["bin"],"maxFiles":2}},"notes":{{"type":"file"}},"size":{{"type":"int","default":1}}}}}}"#
    )
}

/// Instructions that trap unless a read of `args` returns `want`.
fn expect(args: &str, want: i32) -> String {
    format!("(if (i32.ne (call $vc_file_read {args}) (i32.const {want})) (then unreachable))")
}

/// Installs the plug-in `manifest` describes, whose run makes `first` and then returns at most `cap`
/// bytes of its first file, as a person who granted its permissions does.
fn install(manifest: &str, first: &str, cap: usize) -> Arc<Plugin> {
    install_wat(&tpl::returning_file(manifest, first, cap, NO_FILE))
}

/// Installs the plug-in module `text`, as a person who granted its permissions does.
fn install_wat(text: &str) -> Arc<Plugin> {
    let p = Plugin::load(&wat::parse_str(text).unwrap(), Limits::default()).unwrap();
    let grant = Grant { id: p.id().into(), hash: p.hash().into(), permissions: p.manifest().permissions() };
    registry::grant(GrantToken::after_engine_approval(grant));
    registry::install(p).unwrap()
}

/// A folder of this test's own, removed when the test ends.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("vc-plugin-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    /// The path of a file `name` here that holds `bytes`.
    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// The path of a file `name` of `len` zero bytes here.
    fn zeros(&self, name: &str, len: usize) -> PathBuf {
        let path = self.0.join(name);
        File::create(&path).unwrap().set_len(len as u64).unwrap();
        path
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open(path: &Path) -> Arc<PickedFile> {
    Arc::new(PickedFile::new(&path.file_name().unwrap().to_string_lossy(), File::open(path).unwrap()).unwrap())
}

/// The files of `paths` picked for parameter `art` of `p`.
fn picked(p: &Plugin, paths: &[&Path]) -> Arc<PickedFiles> {
    Arc::new(PickedFiles::new(p, p.manifest(), paths.iter().map(|path| ("art".to_string(), open(path))).collect()).unwrap())
}

/// The limits of `p` with an hour of time, so that no run here ends early on a loaded machine. A run
/// that never returns still ends with its instruction budget.
fn untimed(p: &Plugin) -> Limits {
    Limits { wall_time_ms: 3_600_000, ..p.limits().clone() }
}

fn run(p: &Plugin, files: Option<&Arc<PickedFiles>>) -> Result<Vec<u8>, Error> {
    p.run_picked(INPUT, b"{}", &untimed(p), files, None).0
}

/// A run is given each file's handle, name and size and no path, and reads the file's own bytes
/// from any place in it: fewer than it asked for at the end, and none from the end on.
#[test]
fn a_run_reads_the_bytes_of_its_picked_files() {
    let dir = Dir::new("bytes");
    let (first, second) = (dir.file("first.bin", b"one\0\xfftwo"), dir.file("second.bin", b"other"));
    let reads = [
        expect("(i32.const 2) (i64.const 1) (i32.const 0x3000) (i32.const 3)", 3),
        format!("(if (i32.ne (i32.load (i32.const 0x3000)) (i32.const {})) (then unreachable))", i32::from_le_bytes(*b"the\0")),
        expect("(i32.const 1) (i64.const 6) (i32.const 0x3000) (i32.const 100)", 2),
        expect("(i32.const 1) (i64.const 8) (i32.const 0x3000) (i32.const 100)", 0),
        expect("(i32.const 1) (i64.const 0x7fffffffffffffff) (i32.const 0x3000) (i32.const 100)", 0),
        expect("(i32.const 1) (i64.const 0) (i32.const 0) (i32.const 0)", 0),
    ]
    .concat();
    let p = install(&manifest("test.files.bytes"), &reads, 100);
    let files = picked(&p, &[&first, &second]);
    assert_eq!(files.param("art"), json!([{"handle": 1, "name": "first.bin", "size": 8}, {"handle": 2, "name": "second.bin", "size": 5}]));
    assert_eq!(files.param("notes"), json!([]));
    assert_eq!(run(&p, Some(&files)).unwrap(), b"one\0\xfftwo");
}

/// A handle the run wasn't given, a buffer outside memory, one over the read limit and a negative
/// offset are errors the plug-in sees, and so is a file cut short since it was picked.
#[test]
fn bad_reads_are_refused_with_their_own_codes() {
    let dir = Dir::new("codes");
    let (whole, cut) = (dir.file("whole.bin", b"whole"), dir.file("cut.bin", b"cut short"));
    let reads = [
        expect("(i32.const 0) (i64.const 0) (i32.const 0x3000) (i32.const 4)", FILE_BAD_HANDLE),
        expect("(i32.const 3) (i64.const 0) (i32.const 0x3000) (i32.const 4)", FILE_BAD_HANDLE),
        expect("(i32.const -1) (i64.const 0) (i32.const 0x3000) (i32.const 4)", FILE_BAD_HANDLE),
        expect("(i32.const 1) (i64.const 0) (i32.const -4) (i32.const 8)", FILE_OUTSIDE_MEMORY),
        expect("(i32.const 1) (i64.const 0) (i32.mul (memory.size) (i32.const 65536)) (i32.const 1)", FILE_OUTSIDE_MEMORY),
        expect(&format!("(i32.const 1) (i64.const 0) (i32.const 0) (i32.const {})", MAX_FILE_READ + 1), FILE_TOO_LARGE),
        expect("(i32.const 1) (i64.const 0) (i32.const 0) (i32.const -1)", FILE_TOO_LARGE),
        expect("(i32.const 1) (i64.const -1) (i32.const 0x3000) (i32.const 4)", FILE_BAD_OFFSET),
        expect("(i32.const 2) (i64.const 0) (i32.const 0x3000) (i32.const 9)", FILE_FAILED),
    ]
    .concat();
    let p = install(&manifest("test.files.codes"), &reads, 5);
    let files = picked(&p, &[&whole, &cut]);
    File::options().write(true).open(&cut).unwrap().set_len(3).unwrap();
    assert_eq!(run(&p, Some(&files)).unwrap(), b"whole", "every read returned what it should");
}

/// A run reads at most [`MAX_FILE_BYTES`] of its files: the read that would pass it reads nothing,
/// and a read of nothing still works.
#[test]
fn a_run_reads_a_limited_number_of_bytes() {
    let dir = Dir::new("budget");
    let big = dir.zeros("big.bin", MAX_FILE_READ);
    let part = format!("(i32.const 1) (i64.const 0) (i32.const 0x10000) (i32.const {MAX_FILE_READ})");
    let mut reads = vec![expect(&part, MAX_FILE_READ as i32); MAX_FILE_BYTES / MAX_FILE_READ];
    reads.push(expect("(i32.const 1) (i64.const 0) (i32.const 0x10000) (i32.const 1)", FILE_BUDGET));
    reads.push(expect("(i32.const 1) (i64.const 0) (i32.const 0x10000) (i32.const 0)", 0));
    let p = install(&manifest("test.files.budget"), &reads.concat(), MAX_FILE_READ);
    // The plug-in's last read is over the limit too.
    assert_eq!(run(&p, Some(&picked(&p, &[&big]))).unwrap(), NO_FILE.as_bytes());
}

/// The bytes a run reads cost instructions, so a run that can't pay for them ends.
#[test]
fn file_reads_cost_instructions() {
    let dir = Dir::new("fuel");
    let big = dir.zeros("big.bin", MAX_FILE_READ);
    let p = install(&manifest("test.files.fuel"), "", MAX_FILE_READ);
    let files = picked(&p, &[&big]);
    let cost = (MAX_FILE_READ / 64) as u64;
    let with = |fuel_base| Limits { fuel_base, fuel_per_byte: 0, ..untimed(&p) };
    let short = p.run_picked(INPUT, b"{}", &with(cost - 1), Some(&files), None).0;
    assert_eq!(short, Err(Error::Limit(INSTRUCTION_BUDGET.into())));
    assert_eq!(p.run_picked(INPUT, b"{}", &with(cost + 100_000), Some(&files), None).0.unwrap().len(), MAX_FILE_READ);
}

/// Cancel ends a run at its next file read. The run reports its progress, and that report is when the
/// person presses Cancel.
#[test]
fn cancel_ends_a_run_at_its_next_file_read() {
    use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
    let dir = Dir::new("cancel");
    let art = dir.file("art.bin", b"mine");
    let manifest = manifest("test.files.cancel").replace(r#"["files.read"]"#, r#"["files.read","progress"]"#);
    let first =
        format!("(call $vc_progress (i64.const 1) (i64.const 2)) {}", expect("(i32.const 1) (i64.const 0) (i32.const 0x3000) (i32.const 4)", 4));
    let p = install_wat(&tpl::with_imports(&manifest, &format!("{} {}", tpl::HOST_IMPORTS, tpl::FILE_IMPORT), &first, "done"));
    let files = picked(&p, &[&art]);
    let token = CancelToken::new();
    assert_eq!(scope(&token, None, || run(&p, Some(&files))).unwrap(), b"done");
    let pressed = token.clone();
    let sink: ProgressSink = std::rc::Rc::new(move |_, _, _| pressed.cancel());
    assert_eq!(scope(&token, Some(sink), || run(&p, Some(&files))), Err(Error::Cancelled));
}

/// Files belong to the run and the installation of the plug-in they were picked for: a run without
/// files, another plug-in, and the same plug-in installed again or removed read none of them.
#[test]
fn files_are_read_only_by_the_installation_they_were_picked_for() {
    let dir = Dir::new("owner");
    let art = dir.file("art.bin", b"mine");
    let (p, other) = (install(&manifest("test.files.owner"), "", 9), install(&manifest("test.files.other"), "", 9));
    let files = picked(&p, &[&art]);
    assert_eq!(run(&p, Some(&files)).unwrap(), b"mine");
    assert_eq!(run(&p, None).unwrap(), NO_FILE.as_bytes());
    assert_eq!(run(&other, Some(&files)).unwrap(), NO_FILE.as_bytes());
    let again = install(&manifest("test.files.owner"), "", 9);
    assert_eq!(run(&again, Some(&files)).unwrap(), NO_FILE.as_bytes());
    assert_eq!(run(&p, Some(&files)).unwrap(), NO_FILE.as_bytes(), "a replaced plug-in that still runs reads no more");
    let files = picked(&again, &[&art]);
    assert_eq!(run(&again, Some(&files)).unwrap(), b"mine");
    assert!(registry::remove("test.files.owner"));
    assert_eq!(run(&again, Some(&files)).unwrap(), NO_FILE.as_bytes(), "nor does a removed one");
}

/// Files are picked for `file` parameters only, and for no more than each one holds.
#[test]
fn files_must_fit_their_parameter() {
    let dir = Dir::new("fit");
    let art = dir.file("art.bin", b"x");
    let p = install(&manifest("test.files.fit"), "", 1);
    let says = |keys: &[&str]| {
        let files = keys.iter().map(|k| (k.to_string(), open(&art))).collect();
        PickedFiles::new(&p, p.manifest(), files).err().map(|e| e.to_string()).unwrap_or_default()
    };
    assert_eq!(says(&["art", "notes", "art"]), "");
    assert!(says(&["art", "art", "art"]).contains("`art` holds at most 2 files"), "{}", says(&["art", "art", "art"]));
    assert!(says(&["size"]).contains("`size` is not a file parameter"));
    assert!(says(&["missing"]).contains("`missing` is not a file parameter"));
    assert!(says(&["art"; MAX_FILES + 1]).contains("at most 32 per run"));
}

/// The import needs API level 8 and `files.read`; the error names both.
#[test]
fn the_file_import_needs_its_level_and_permission() {
    for manifest in [
        r#"{"id":"test.files.none","name":"F","kind":"filter","api":8,"permissions":["doc.read"]}"#,
        r#"{"id":"test.files.implied","name":"F","kind":"filter","api":8}"#,
    ] {
        let bytes = wat::parse_str(tpl::returning_file(manifest, "", 1, NO_FILE)).unwrap();
        let e = Plugin::load(&bytes, Limits::default()).expect_err("refused").to_string();
        let says = "imports `env.vc_file_read`, which a plug-in may use only at plug-in API level 8 (`api` 8) and with the permission `files.read`";
        assert!(e.contains(says), "{manifest}: {e}");
    }
}
