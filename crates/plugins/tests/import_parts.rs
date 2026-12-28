//! Importers that read their file in parts (`readsParts`) with `vc_import_read`: the bytes a run gets,
//! what it can't read, and when the host refuses the module.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use serde_json::json;
use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
use vectorcraft_doc::source::{HEAD, OpenFile, READ_STEP, Source, SourceError};
use vectorcraft_plugins::host::{FILE_BAD_HANDLE, FILE_BAD_OFFSET, FILE_OUTSIDE_MEMORY, FILE_TOO_LARGE};
use vectorcraft_plugins::import::{self, MAX_INPUT_BYTES, Mode};
use vectorcraft_plugins::picked::MAX_FILE_READ;
use vectorcraft_plugins::{Error, INSTRUCTION_BUDGET, Limits, Plugin, wat as tpl};

const MANIFEST: &str = r#"{"id":"test.parts","name":"Parts","version":"1","kind":"importer","api":10,"extensions":["bin"],"readsParts":true}"#;

/// An importer's output: a line from (0, 5) to (50, 5).
const LINE: &str = r#"{"objects":[{"type":"path","path":{"subpaths":[{"closed":false,"anchors":[{"p":[0,5]},{"p":[50,5]}]}]}}]}"#;

const NAMED: import::Source<'_> = import::Source { extension: "bin", name: "Art" };

/// The limits of a test's plug-in, with an hour of time, so that no run here ends early on a loaded
/// machine.
fn untimed() -> Limits {
    Limits { export_wall_time_ms: 3_600_000, ..Limits::default() }
}

fn load(text: &str) -> Result<Plugin, Error> {
    Plugin::load(&wat::parse_str(text).unwrap(), untimed())
}

/// Instructions that trap unless a read of `args` returns `want`.
fn expect(args: &str, want: i32) -> String {
    format!("(if (i32.ne (call $vc_import_read {args}) (i32.const {want})) (then unreachable))")
}

/// How many objects importer `p` makes of `file`.
fn run(p: &Plugin, file: Source<'_>) -> Result<usize, Error> {
    import::run_file(p, file, &json!({}), NAMED, Mode::Import).map(|imported| imported.objects.len())
}

/// A folder of a test's own, removed when the test ends.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("vc-plugin-parts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    /// The path of a file here that holds `bytes`.
    fn file(&self, bytes: &[u8]) -> PathBuf {
        let path = self.0.join("art.bin");
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A run is handed no bytes and reads any range of its file, in memory or on disk: fewer bytes than it
/// asked for at the end, and none from the end on. The art here is past the bytes read when the file
/// is opened.
#[test]
fn an_importer_reads_ranges_of_its_file() {
    let art = HEAD as u64 + 100;
    let mut bytes = b"head".to_vec();
    bytes.resize(HEAD + 100, 0);
    bytes.extend_from_slice(LINE.as_bytes());
    let end = bytes.len() as u64;
    let first = [
        "(if (local.get $il) (then unreachable))".to_string(),
        expect("(i64.const 1) (i32.const 0x3000) (i32.const 3)", 3),
        format!("(if (i32.ne (i32.load (i32.const 0x3000)) (i32.const {})) (then unreachable))", i32::from_le_bytes(*b"ead\0")),
        expect(&format!("(i64.const {}) (i32.const 0x3000) (i32.const 100)", end - 2), 2),
        expect(&format!("(i64.const {end}) (i32.const 0x3000) (i32.const 100)"), 0),
        expect("(i64.const 0x7fffffffffffffff) (i32.const 0x3000) (i32.const 100)", 0),
        expect("(i64.const 0) (i32.const 0) (i32.const 0)", 0),
    ]
    .concat();
    let p = load(&tpl::returning_part(MANIFEST, &first, art, LINE.len() + 50)).unwrap();
    let dir = Dir::new("ranges");
    let open = OpenFile::open(&dir.file(&bytes)).unwrap();
    assert_eq!(run(&p, Source::File(&open)), Ok(1));
    assert!(!open.is_held_whole(), "read in parts only");
    assert_eq!(run(&p, Source::Borrowed(&bytes)), Ok(1));
}

/// A buffer outside memory, one over the limit of a call and a negative offset are errors the plug-in
/// sees. The start function and the allocator cannot read the file before `vc_run`.
#[test]
fn bad_reads_are_refused_with_their_own_codes() {
    let first = [
        expect("(i64.const 0) (i32.const -4) (i32.const 8)", FILE_OUTSIDE_MEMORY),
        expect("(i64.const 0) (i32.mul (memory.size) (i32.const 65536)) (i32.const 1)", FILE_OUTSIDE_MEMORY),
        expect(&format!("(i64.const 0) (i32.const 0) (i32.const {})", MAX_FILE_READ + 1), FILE_TOO_LARGE),
        expect("(i64.const 0) (i32.const 0) (i32.const -1)", FILE_TOO_LARGE),
        expect("(i64.const -1) (i32.const 0x3000) (i32.const 4)", FILE_BAD_OFFSET),
    ]
    .concat();
    let early = expect("(i64.const 0) (i32.const 0x3000) (i32.const 4)", FILE_BAD_HANDLE);
    let start = format!("{} (func $early {early}) (start $early)", tpl::IMPORT_READ);
    // The empty input allocation asks for one byte. The parameters ask for more.
    let alloc = "(local $old i32)";
    let text = tpl::returning_part(MANIFEST, &first, 0, LINE.len()).replacen(tpl::IMPORT_READ, &start, 1);
    let (before, after) = text.split_once(alloc).expect("test allocator");
    let text = format!("{before}{alloc} (if (i32.gt_u (local.get $n) (i32.const 1)) (then {early})){after}");
    assert_eq!(run(&load(&text).unwrap(), Source::Borrowed(LINE.as_bytes())), Ok(1), "every read returned what it should");
}

/// `_context` tells the importer the size of its file and the instructions it gets for it.
#[test]
fn the_importer_is_told_the_size_of_its_file() {
    let limits = import::limits(&load(&tpl::returning_part(MANIFEST, "", 0, LINE.len())).unwrap());
    let mut params = json!({"_context": {
        "mode": "import", "extension": "bin", "name": "Art", "fuel": limits.run_fuel(LINE.len()), "timeMs": limits.wall_time_ms,
    }});
    params["_context"]["size"] = json!(LINE.len());
    let params = params.to_string();
    let data = format!(r#"{} (data (i32.const 0x8000) "{}")"#, tpl::IMPORT_READ, tpl::string(&params));
    // Traps unless the parameters are these ones.
    let first = format!(
        "(if (i32.ne (local.get $pl) (i32.const {len})) (then unreachable))
         (loop $l
           (if (i32.ne (i32.load8_u (i32.add (local.get $pp) (local.get $got))) (i32.load8_u (i32.add (i32.const 0x8000) (local.get $got))))
             (then unreachable))
           (local.set $got (i32.add (local.get $got) (i32.const 1)))
           (br_if $l (i32.lt_u (local.get $got) (i32.const {len}))))",
        len = params.len()
    );
    let p = load(&tpl::returning_part(MANIFEST, &first, 0, LINE.len()).replacen(tpl::IMPORT_READ, &data, 1)).unwrap();
    assert_eq!(run(&p, Source::Borrowed(LINE.as_bytes())), Ok(1));
}

/// A file on disk past [`MAX_INPUT_BYTES`] is read in parts; one in memory isn't.
#[test]
fn a_file_on_disk_may_be_past_the_input_limit() {
    use std::io::{Seek as _, SeekFrom, Write as _};
    let dir = Dir::new("large");
    let path = dir.file(b"");
    let art = MAX_INPUT_BYTES as u64 + 5;
    let mut file = std::fs::File::options().write(true).open(&path).unwrap();
    file.seek(SeekFrom::Start(art)).unwrap();
    file.write_all(LINE.as_bytes()).unwrap();
    drop(file);
    let p = load(&tpl::returning_part(MANIFEST, "", art, LINE.len())).unwrap();
    let open = OpenFile::open(&path).unwrap();
    assert_eq!(run(&p, Source::File(&open)), Ok(1));
    assert!(!open.is_held_whole());
    assert_eq!(run(&p, Source::Borrowed(&vec![0; MAX_INPUT_BYTES + 1])), Err(import::too_large()));
    // An importer without `readsParts` gets no file that large from disk either.
    let whole = load(&tpl::returning(&tpl::importer("test.parts.whole", r#"["bin"]"#, "{}"), LINE)).unwrap();
    assert_eq!(run(&whole, Source::File(&open)), Err(import::too_large()));
    assert!(!open.is_held_whole());
}

/// A file cut short since it was opened ends the run, and so does Cancel.
#[test]
fn a_changed_file_and_cancel_end_the_run() {
    let dir = Dir::new("changed");
    let path = dir.file(LINE.as_bytes());
    let p = load(&tpl::returning_part(MANIFEST, "", 0, LINE.len())).unwrap();
    let open = OpenFile::open(&path).unwrap();
    let token = CancelToken::new();
    assert_eq!(scope(&token, None, || run(&p, Source::File(&open))), Ok(1));
    token.cancel();
    assert_eq!(scope(&token, None, || run(&p, Source::File(&open))), Err(Error::Cancelled));
    std::fs::File::options().write(true).open(&path).unwrap().set_len(3).unwrap();
    assert_eq!(run(&p, Source::File(&open)), Err(Error::Io(SourceError::Changed.to_string())));
}

#[test]
fn cancel_stops_a_multi_slice_read() {
    use std::{cell::Cell, rc::Rc};

    let size: usize = 5 << 20;
    let dir = Dir::new("cancel-read");
    let path = dir.file(&vec![0; size]);
    // A trap after the only read detects a return to the module after cancellation.
    let body = format!("(drop (call $vc_import_read (i64.const 0) (i32.const 0) (i32.const {size}))) unreachable");
    let p = load(&tpl::module(MANIFEST, &body, tpl::IMPORT_READ, (size / (1 << 16)) as u32)).unwrap();
    for cancel_on_last_slice in [false, true] {
        let open = OpenFile::open(&path).unwrap();
        let token = CancelToken::new();
        let pressed = token.clone();
        let last = Rc::new(Cell::new(0));
        let seen = last.clone();
        let sink: ProgressSink = Rc::new(move |done, total, what| {
            if what == READ_STEP {
                seen.set(done);
                if !cancel_on_last_slice || done == total {
                    pressed.cancel();
                }
            }
        });
        assert_eq!(scope(&token, Some(sink), || run(&p, Source::File(&open))), Err(Error::Cancelled));
        assert!(token.is_cancelled());
        if cancel_on_last_slice {
            assert_eq!(last.get(), size as u64);
        } else {
            assert!((1..size as u64).contains(&last.get()), "the read stopped before its last slice");
        }
    }
}

/// The bytes a run reads cost instructions, so a run that can't pay for them ends.
#[test]
fn reads_cost_instructions() {
    let text =
        tpl::returning_part(MANIFEST, &expect(&format!("(i64.const 0) (i32.const 0x10000) (i32.const {MAX_FILE_READ})"), MAX_FILE_READ as i32), 0, 1);
    // Room for the read.
    let text = text.replacen("(memory (export \"memory\") 3)", "(memory (export \"memory\") 258)", 1);
    let module = wat::parse_str(&text).unwrap();
    let with = |export_fuel| Plugin::load(&module, Limits { export_fuel, fuel_per_byte: 0, ..untimed() }).unwrap();
    let file = vec![b'x'; MAX_FILE_READ];
    let cost = (MAX_FILE_READ / 64) as u64;
    assert_eq!(run(&with(cost - 1), Source::Borrowed(&file)), Err(Error::Limit(INSTRUCTION_BUDGET.into())));
    // It pays for the read, and returns a byte that is no output.
    let paid = run(&with(cost + 100_000), Source::Borrowed(&file)).unwrap_err();
    assert!(matches!(paid, Error::Output(_)), "{paid}");
}

/// A module imports `vc_import_read` when its manifest sets `readsParts`, and only then.
#[test]
fn the_import_and_the_manifest_key_go_together() {
    let without_key = MANIFEST.replace(r#","readsParts":true"#, "");
    for text in [tpl::returning_part(&without_key, "", 0, 1), tpl::returning(MANIFEST, LINE)] {
        let e = load(&text).err().unwrap();
        assert!(matches!(e, Error::Abi(_)), "{e}");
        assert!(e.to_string().contains("`readsParts` imports `env.vc_import_read`"), "{e}");
    }
}
