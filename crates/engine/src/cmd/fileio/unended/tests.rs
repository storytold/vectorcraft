use std::io::Write as _;
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;

use serde_json::json;
use vectorcraft_testkit::TempDir;

use super::super::export_names::write_encoded;
use super::super::{Encoded, write_atomic, write_file_with, write_new_file_with, write_save_file};
use super::*;
use crate::Session;

/// A job whose write is held until [`Self::end`].
struct Stuck {
    job: WriteJob,
    release: Sender<()>,
    thread: JoinHandle<Result<()>>,
}

impl Stuck {
    /// Runs `write` as a job on a thread of its own, up to where it calls the function that it is given.
    fn in_write(write: impl FnOnce(&dyn Fn()) -> Result<()> + Send + 'static) -> Self {
        let job = WriteJob::unique();
        let running = job.clone();
        let (release, released) = channel::<()>();
        let (entered, waiting) = channel();
        let thread = std::thread::spawn(move || {
            running.run(|| {
                write(&|| {
                    let _ = entered.send(());
                    let _ = released.recv();
                })
            })
        });
        waiting.recv().expect("the write is held");
        Self { job, release, thread }
    }

    /// Replaces the file at `path`, held before it is replaced.
    fn replacing(path: &str) -> Self {
        let path = path.to_owned();
        Self::in_write(move |hold| {
            write_file_with(&path, &mut |w| {
                w.write_all(b"late")?;
                hold();
                Ok(())
            })
        })
    }

    /// Lets the write go on → how it ended.
    fn end(self) -> Result<()> {
        drop(self.release);
        self.thread.join().expect("the job ends")
    }
}

fn names(folder: &Path) -> Vec<String> {
    std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect()
}

/// While a job that was given up on can still replace its file, no other writer writes that file. They write it before
/// that and once the job's write has ended, which leaves the file as it is. Another file is written all the time.
#[test]
fn the_file_of_a_job_given_up_on_is_written_by_nobody_else() {
    let dir = TempDir::new("unended-writers");
    let (path, other) = (dir.join("drawing.svg"), dir.join("other.svg"));
    let (path, other) = (path.to_str().unwrap(), other.to_str().unwrap());
    type Writer = fn(&str) -> Result<()>;
    let writers: [(&str, Writer); 3] = [
        ("an export", |path| write_file_with(path, &mut |w| w.write_all(b"new"))),
        ("a save", |path| write_save_file(path, b"new")),
        ("an app's own writer", |path| write_atomic(Path::new(path), b"new").map_err(|e| EngineError::Other(e.to_string()))),
    ];
    for (name, write) in writers {
        std::fs::write(path, b"old").unwrap();
        let stuck = Stuck::replacing(path);
        write(path).unwrap_or_else(|e| panic!("{name}, before the job is given up on: {e}"));
        assert!(!is_unended(path));
        std::fs::write(path, b"old").unwrap();

        assert!(stuck.job.give_up(stuck.job.begun()));
        assert!(is_unended(path) && !is_unended(other));
        let refused = write(path).unwrap_err().to_string();
        assert!(refused.contains(UNENDED_WRITE), "{name}: {refused}");
        write(other).unwrap_or_else(|e| panic!("{name}, another file: {e}"));

        let ended = stuck.end();
        assert!(matches!(ended, Err(EngineError::Cancelled)), "{ended:?}");
        assert_eq!(std::fs::read(path).unwrap(), b"old", "{name}");
        assert!(!is_unended(path));
        write(path).unwrap_or_else(|e| panic!("{name}, once the job has ended: {e}"));
        assert_eq!(std::fs::read(path).unwrap(), b"new", "{name}");
    }
}

/// The refusal comes before the file is looked up, here to see whether it is read-only.
#[test]
fn the_file_of_a_job_given_up_on_is_refused_without_a_lookup() {
    use super::super::{check_replaceable, write_file};
    use crate::file_access::{AutomationRoots, confine};

    let (dir, elsewhere) = (TempDir::new("unended-no-lookup"), TempDir::new("unended-no-lookup-roots"));
    // Its refusal of another folder would come from the check that looks the path up.
    let roots = AutomationRoots::new(&[], &[&elsewhere]).unwrap();
    let create = |path: &str| write_new_file_with(path, |f| f.write_all(b"new")).map_err(|e| EngineError::Other(e.to_string()));
    let [first, path] = ["first.svg", "drawing.svg"].map(|name| dir.join(name).to_str().unwrap().to_owned());
    for file in [&first, &path] {
        std::fs::write(file, b"old").unwrap();
    }
    let stuck = Stuck::replacing(&path);
    assert!(stuck.job.give_up(stuck.job.begun()));
    let writable = std::fs::metadata(&path).unwrap().permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    for file in [&first, &path] {
        std::fs::set_permissions(file, read_only.clone()).unwrap();
    }
    let refusals = [
        ("several files", check_replaceable([first.as_str(), path.as_str()])),
        ("bytes", write_file(&path, b"new")),
        ("an export", write_file_with(&path, &mut |w| w.write_all(b"new"))),
        ("a save", write_save_file(&path, b"new")),
        ("a new file", confine(roots.as_ref(), || create(&path))),
    ];
    for file in [&first, &path] {
        std::fs::set_permissions(file, writable.clone()).unwrap();
    }
    for (name, refused) in refusals {
        let refused = refused.unwrap_err().to_string();
        assert!(refused.contains(UNENDED_WRITE), "{name}: {refused}");
    }
    assert!(matches!(stuck.end(), Err(EngineError::Cancelled)));
}

/// A new file that a job given up on was about to create is not created, and no other writer creates it meanwhile.
#[test]
fn a_new_file_of_a_job_given_up_on_is_not_created() {
    let dir = TempDir::new("unended-new-file");
    let path = dir.join("drawing.svg").to_str().unwrap().to_owned();
    let create = |path: &str, hold: &dyn Fn()| {
        write_new_file_with(path, |f| {
            f.write_all(b"new")?;
            hold();
            Ok(())
        })
        .map_err(|e| EngineError::Other(e.to_string()))
    };
    let new = path.clone();
    let stuck = Stuck::in_write(move |hold| create(&new, hold));
    assert!(stuck.job.give_up(stuck.job.begun()));
    for write in [create(&path, &|| {}), write_save_file(&path, b"new")] {
        let refused = write.unwrap_err().to_string();
        assert!(refused.contains(UNENDED_WRITE), "{refused}");
    }
    assert_eq!(stuck.end().unwrap_err().to_string(), Cancelled.to_string());
    assert!(names(&dir).is_empty(), "{:?}", names(&dir));
    create(&path, &|| {}).unwrap();
    assert_eq!(names(&dir), ["drawing.svg"]);
}

/// The file is the same one under every path that leads to it, here one that is not there yet, and in its folder when that
/// gets another name.
#[test]
fn every_path_that_leads_to_the_file_is_refused() {
    let dir = TempDir::new("unended-paths");
    std::fs::create_dir(dir.join("in")).unwrap();
    let at = |name: &str| dir.join(name).to_str().unwrap().to_owned();
    let stuck = Stuck::replacing(&at("in/Résumé.svg"));
    assert!(stuck.job.give_up(stuck.job.begun()));
    let refuses = |path: &str| {
        let refused = write_save_file(&at(path), b"new").unwrap_err().to_string();
        assert!(refused.contains(UNENDED_WRITE), "{path}: {refused}");
    };
    for path in ["in/Résumé.svg", "in/./Résumé.svg", "in/../in/Résumé.svg", "in/re\u{301}sume\u{301}.SVG"] {
        refuses(path);
    }
    for path in ["in/Résumés.svg", "Résumé.svg"] {
        write_save_file(&at(path), b"new").unwrap();
    }
    // Windows renames no folder with an open file in it.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(at("in"), at("folder")).unwrap();
        std::os::unix::fs::symlink(at("in/Résumé.svg"), at("link.svg")).unwrap();
        for path in ["folder/Résumé.svg", "link.svg"] {
            refuses(path);
        }
        std::fs::rename(at("in"), at("moved")).unwrap();
        refuses("moved/Résumé.svg");
        std::fs::rename(at("moved"), at("in")).unwrap();
    }
    let ended = stuck.end();
    assert!(matches!(ended, Err(EngineError::Cancelled)), "{ended:?}");
    assert!(!dir.join("in/Résumé.svg").exists());
}

/// A writer that can't replace a file writes into it. The file is refused under its other names too, also one that it got
/// after the write began.
#[test]
fn the_other_names_of_the_file_are_refused() {
    let dir = TempDir::new("unended-names");
    let [first, other] = ["first.svg", "other.svg"].map(|name| dir.join(name).to_str().unwrap().to_owned());
    std::fs::write(&first, b"old").unwrap();
    let stuck = Stuck::replacing(&first);
    std::fs::hard_link(&first, &other).unwrap();
    std::fs::remove_file(&first).unwrap();
    assert!(stuck.job.give_up(stuck.job.begun()));
    let refused = write_save_file(&other, b"new").unwrap_err().to_string();
    assert!(refused.contains(UNENDED_WRITE), "{refused}");
    let ended = stuck.end();
    assert!(matches!(ended, Err(EngineError::Cancelled)), "{ended:?}");
    write_save_file(&other, b"new").unwrap();
    assert!(!Path::new(&first).exists());
    assert_eq!(std::fs::read(other).unwrap(), b"new");
}

/// The folder of a path can lead elsewhere once the write has begun. The file there is refused while a job given up on can
/// still replace it.
#[cfg(unix)]
#[test]
fn a_file_that_the_path_leads_to_later_is_refused() {
    type Writer = fn(&str, &dyn Fn()) -> Result<()>;
    let writers: [(&str, Writer); 2] = [
        ("a replacement", |path, swap| {
            write_file_with(path, &mut |w| {
                w.write_all(b"new")?;
                swap();
                Ok(())
            })
        }),
        ("a new file", |path, swap| {
            let fill = |f: &mut std::fs::File| f.write_all(b"new").map(|()| swap());
            write_new_file_with(path, fill).map_err(|e| EngineError::Other(e.to_string()))
        }),
    ];
    for (name, write) in writers {
        let dir = TempDir::new("unended-swapped");
        let at = |name: &str| dir.join(name).to_str().unwrap().to_owned();
        for folder in ["a", "b"] {
            std::fs::create_dir(at(folder)).unwrap();
        }
        std::os::unix::fs::symlink(at("a"), at("folder")).unwrap();
        let swap = || {
            std::fs::remove_file(at("folder")).unwrap();
            std::os::unix::fs::symlink(at("b"), at("folder")).unwrap();
        };
        let stuck = Stuck::replacing(&at("b/x.svg"));
        assert!(stuck.job.give_up(stuck.job.begun()));
        let refused = write(&at("folder/x.svg"), &swap).unwrap_err().to_string();
        assert!(refused.contains(UNENDED_WRITE), "{name}: {refused}");
        assert!(matches!(stuck.end(), Err(EngineError::Cancelled)), "{name}");
        assert!(!Path::new(&at("a/x.svg")).exists() && !Path::new(&at("b/x.svg")).exists(), "{name}");
    }
}

/// The path of a write given up on is refused as it is given, without a look at where it leads by now.
#[cfg(unix)]
#[test]
fn the_path_of_a_job_given_up_on_is_refused_wherever_it_leads() {
    let dir = TempDir::new("unended-path-leads-elsewhere");
    let at = |name: &str| dir.join(name).to_str().unwrap().to_owned();
    let lead_to = |folder: &str| {
        let _ = std::fs::remove_file(at("folder"));
        std::os::unix::fs::symlink(at(folder), at("folder")).unwrap();
    };
    for folder in ["a", "b"] {
        std::fs::create_dir(at(folder)).unwrap();
    }
    lead_to("a");
    let stuck = Stuck::replacing(&at("folder/x.svg"));
    assert!(stuck.job.give_up(stuck.job.begun()));
    lead_to("b");
    let refused = begin(Path::new(&at("folder/x.svg"))).err().map(|e| e.to_string());
    let elsewhere = begin(Path::new(&at("b/x.svg"))).err().map(|e| e.to_string());
    lead_to("a");
    assert!(matches!(stuck.end(), Err(EngineError::Cancelled)));
    assert_eq!((refused.as_deref(), elsewhere), (Some(UNENDED_WRITE), None));
}

/// A writer that copies the content into an open file writes that file wherever another program moves it. It is refused
/// there until the write ends, also when the job is given up on right before the copy.
#[test]
fn the_open_file_of_a_copy_is_refused_where_it_was_moved_to() {
    use super::super::access::BeforeCreate;
    use super::super::own_file::BeforeReplace;
    use vectorcraft_format::Replacing;

    type Copies = fn(&dyn Replacing, &std::fs::File) -> std::io::Result<()>;
    let created: Copies = |writer, open| {
        writer.created(open);
        Ok(())
    };
    // Whether the writer is the one of new files, and what it is told of the open file.
    let rows: [(&str, bool, Copies); 3] = [
        ("a file that was there", false, |writer, open| writer.writes_into(open)),
        ("a missing file", false, created),
        ("a new file", true, created),
    ];
    for (case, creates, copies) in rows {
        let dir = TempDir::new("unended-copy-moved");
        let [path, moved, other] = ["drawing.svg", "moved.svg", "other.svg"].map(|name| dir.join(name));
        let job = WriteJob::unique();
        let begun = job.run(|| begin(&path)).unwrap();
        // Another program puts this file there after the writer has looked the path up, and moves it once it is open.
        std::fs::write(&path, b"old").unwrap();
        let open = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        std::fs::rename(&path, &moved).unwrap();
        assert!(job.give_up(1));
        let (committed, copied) = (RefCell::new(None), Cell::new(None));
        let create = BeforeCreate { path: &path, committed: &committed, begun: &begun };
        let replace = BeforeReplace::new(|| Ok(()), false, &copied, &begun);
        let writer: &dyn Replacing = if creates { &create } else { &replace };
        copies(writer, &open).unwrap();

        let refused = write_save_file(moved.to_str().unwrap(), b"new").unwrap_err().to_string();
        assert!(refused.contains(UNENDED_WRITE), "{case}: {refused}");
        // A write of another path that has the same file open.
        let refused = begin(&other).unwrap().writes_into(&open).unwrap_err().to_string();
        assert_eq!(refused, UNENDED_WRITE, "{case}");
        drop((open, begun));
        write_save_file(moved.to_str().unwrap(), b"new").unwrap();
        assert_eq!(std::fs::read(&moved).unwrap(), b"new", "{case}");
    }
}

/// A write that goes to another file than the one it began with holds both until it ends, and is still one write.
#[test]
fn both_files_of_a_write_that_goes_elsewhere_are_refused() {
    let dir = TempDir::new("unended-goes-elsewhere");
    let [first, second] = ["first.svg", "second.svg"].map(|name| dir.join(name));
    let job = WriteJob::unique();
    let begun = job.run(|| {
        let begun = begin(&first).unwrap();
        begun.goes_to(&second).unwrap();
        begun
    });
    assert_eq!(job.begun(), 1);
    assert!(job.give_up(1));
    assert_eq!(begun.goes_to(&second).unwrap_err().to_string(), Cancelled.to_string());
    for path in [&first, &second] {
        let refused = write_save_file(path.to_str().unwrap(), b"new").unwrap_err().to_string();
        assert!(refused.contains(UNENDED_WRITE), "{refused}");
    }
    drop(begun);
    for path in [&first, &second] {
        write_save_file(path.to_str().unwrap(), b"new").unwrap();
    }
}

/// A name that is not UTF-8 stands for its own file alone, which is refused under a link to it too.
#[cfg(target_os = "linux")]
#[test]
fn a_file_whose_name_is_not_utf_8_is_refused() {
    use std::os::unix::ffi::OsStrExt as _;

    let dir = TempDir::new("unended-not-utf-8");
    let file = dir.join(std::ffi::OsStr::from_bytes(b"a\xff.svg"));
    let [link, other] = ["link.svg", "a\u{fffd}.svg"].map(|name| dir.join(name).to_str().unwrap().to_owned());
    std::os::unix::fs::symlink(&file, &link).unwrap();
    for there in [false, true] {
        if there {
            std::fs::write(&file, b"old").unwrap();
        }
        let job = WriteJob::unique();
        let begun = job.run(|| begin(&file)).unwrap();
        assert!(job.give_up(1));
        let by_link = write_save_file(&link, b"new").unwrap_err().to_string();
        let by_name = write_atomic(&file, b"new").unwrap_err().to_string();
        for refused in [by_link, by_name] {
            assert!(refused.contains(UNENDED_WRITE), "the file is there: {there}: {refused}");
        }
        write_save_file(&other, b"other").unwrap();
        drop(begun);
    }
    write_atomic(&file, b"new").unwrap();
    assert_eq!((std::fs::read(&file).unwrap(), std::fs::read(&other).unwrap()), (b"new".to_vec(), b"other".to_vec()));
}

/// A job knows the file that it put in place, also when that file has changed since.
#[test]
fn a_job_knows_the_file_that_it_put_in_place() {
    type Writer = fn(&str, &[u8]) -> Result<()>;
    let writers: [(&str, Writer); 2] = [("a save", write_save_file), ("an export", |path, bytes| write_file_with(path, &mut |w| w.write_all(bytes)))];
    let dir = TempDir::new("unended-placed");
    for (name, write) in writers {
        let [path, other] = ["drawing.svg", "other.svg"].map(|file| dir.join(format!("{name} {file}")).to_str().unwrap().to_owned());
        let length = |path: &str| placed(path).map(|metadata| metadata.len());
        write(&path, b"before").unwrap();
        WriteJob::unique().run(|| {
            assert_eq!(length(&path), None, "{name}: written outside the job");
            write(&path, b"new").unwrap();
            std::fs::write(&path, b"another program's").unwrap();
            assert_eq!((length(&path), length(&other)), (Some(3), None), "{name}");
        });
        assert_eq!(length(&path), None, "{name}: the job has ended");
    }
}

/// No job is given up on between the answer whether it was and what is noted after that.
#[test]
fn a_job_is_not_given_up_on_while_its_work_notes_something() {
    let job = WriteJob::unique();
    let asked = || job.run(|| with_given_up(|given_up| (given_up, JOBS.try_lock().is_err())));
    assert_eq!(asked(), (false, true));
    assert!(job.give_up(job.begun()));
    assert_eq!(asked(), (true, true));
}

/// A job that was given up on begins to write no other file, whether its work runs by then or starts later. What the
/// thread writes after the job is not the job's.
#[test]
fn a_job_given_up_on_begins_no_other_file() {
    let dir = TempDir::new("unended-begins");
    let at = |name: &str| dir.join(name).to_str().unwrap().to_owned();
    let running = WriteJob::unique();
    let refused = running.run(|| {
        let before = running.begun();
        assert_eq!(before, 0);
        write_save_file(&at("first.svg"), b"first").unwrap();
        assert_eq!(running.begun(), 1);
        assert!(!running.give_up(before));
        assert!(!is_given_up());
        assert!(running.give_up(running.begun()));
        assert!(is_given_up());
        write_save_file(&at("second.svg"), b"second")
    });
    assert!(!is_given_up(), "the job has ended");
    let waiting = WriteJob::unique();
    assert!(waiting.give_up(0));
    let never_begun = waiting.run(|| write_save_file(&at("third.svg"), b"third"));
    for refused in [refused, never_begun] {
        assert!(matches!(refused, Err(EngineError::Cancelled)), "{refused:?}");
    }
    assert_eq!(names(&dir), ["first.svg"]);
    write_save_file(&at("second.svg"), b"mine").unwrap();
    assert_eq!((running.begun(), waiting.begun()), (1, 0));
}

/// A job is known until the last [`WriteJob`] that stands for it goes, also one given up on once its work has ended.
#[test]
fn a_job_is_forgotten_with_its_last_handle() {
    let job = WriteJob::unique();
    let (number, running) = (job.number(), job.clone());
    running.run(|| ());
    assert!(job.give_up(job.begun()));
    drop(job);
    assert!(jobs().contains_key(&number));
    drop(running);
    assert!(!jobs().contains_key(&number));
}

/// A document's save and its exports are refused too, one that writes several files before the first of them.
#[test]
fn commands_leave_the_file_of_a_job_given_up_on() {
    let dir = TempDir::new("unended-commands");
    let at = |name: &str| dir.join(name).to_str().unwrap().to_owned();
    let own = at("own.svg");
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 40, "height": 40, "artboards": 2})).unwrap();
    session.execute("document.save", &json!({"path": own})).unwrap();
    session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap();
    let doc = session.doc().unwrap().doc.clone();
    let boards = Encoded { files: vec![(None, b"new main".to_vec()), (Some(1), b"new board".to_vec())], ..Default::default() };
    let files: Vec<String> = boards.named(&doc, &at("Poster.svg")).into_iter().map(|(path, _)| path).collect();
    assert_eq!(files.len(), 2);

    let saved = std::fs::read(&own).unwrap();
    let held = [Stuck::replacing(&own), Stuck::replacing(&files[1])];
    for stuck in &held {
        assert!(stuck.job.give_up(stuck.job.begun()));
    }
    for (command, params) in
        [("document.save", json!({})), ("document.save", json!({"path": files[1]})), ("document.export", json!({"path": files[1]}))]
    {
        let refused = session.execute(command, &params).unwrap_err().to_string();
        assert!(refused.contains(UNENDED_WRITE), "{command} {params}: {refused}");
    }
    let refused = write_encoded(Some(&at("Poster.svg")), "Poster.svg", &doc, &boards, json!({}), None).unwrap_err().to_string();
    assert!(refused.contains(UNENDED_WRITE), "{refused}");
    assert!(session.doc().unwrap().is_dirty());
    for stuck in held {
        let ended = stuck.end();
        assert!(matches!(ended, Err(EngineError::Cancelled)), "{ended:?}");
    }
    assert_eq!((std::fs::read(&own).unwrap(), names(&dir)), (saved, vec!["own.svg".to_owned()]));
    session.execute("document.save", &json!({})).unwrap();
    assert!(!session.doc().unwrap().is_dirty());
}
