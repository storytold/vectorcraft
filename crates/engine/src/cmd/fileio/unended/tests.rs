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
