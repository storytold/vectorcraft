/// Puts the process back to no packs and no background installs when dropped, also when the test
/// panicked: the jobs still running are cancelled and waited for, so none outlives its test. Then
/// it deletes the test's folder. A test that sets the packs backend runs in a process of its own
/// (`in_own_process`): the process has one backend, and after a change of it the type of every
/// session's documents is measured again, which gives them a new revision. Jobs that still run
/// after two minutes fail the test.
struct Reset(PathBuf);

impl Drop for Reset {
    fn drop(&mut self) {
        let start = std::time::Instant::now();
        while packs::busy() && start.elapsed().as_secs() < 120 {
            for (locale, _, _) in packs::status().installing {
                packs::cancel(&locale);
            }
            packs::cancel("");
            std::thread::yield_now();
        }
        let stuck = packs::busy();
        packs::run_in_background(false);
        packs::set_backend(None);
        let _ = std::fs::remove_dir_all(&self.0);
        // A second panic would end every test of the process.
        if !std::thread::panicking() {
            assert!(!stuck, "waited two minutes for the canceled installs to end");
        }
    }
}

/// A new folder for one test.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("vc-packs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// Writes a small Dutch pack into `packs/nl`, laid out as the font store unpacks one.
fn write_dutch_pack(packs: &Path) {
    let dir = packs.join("nl");
    std::fs::create_dir_all(dir.join("LICENCES")).unwrap();
    std::fs::write(dir.join("pack.toml"), "locale = \"nl\"\nname = \"Nederlands (test)\"\nlicence = \"MIT\"\n").unwrap();
    std::fs::write(dir.join("LICENCES").join("COPYING"), "Test licence text.").unwrap();
    std::fs::write(dir.join("spelling.aff"), "SET UTF-8\nTRY esianrtolducgmphbykfvwjzxq\n").unwrap();
    std::fs::write(dir.join("spelling.dic"), "5\nhet\nhuis\nen\nde\nfiets\n").unwrap();
}

/// A session with a new document holding Dutch point type with one misspelt word, `fietz`.
fn dutch_session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Het huis en de fietz"})).unwrap()["id"].clone();
    s.execute("text.setFormat", &json!({"ids": [id], "language": "Dutch"})).unwrap();
    s
}

/// The unknown words a check lists, as (word, lang).
fn unknown(s: &mut Session) -> Vec<(String, String)> {
    let r = s.execute("text.spelling.check", &json!({})).unwrap();
    r["words"].as_array().unwrap().iter().map(|w| (w["word"].as_str().unwrap().into(), w["lang"].as_str().unwrap().into())).collect()
}

fn installed_locales(s: &mut Session) -> Vec<String> {
    let r = s.execute("proof.packs", &json!({})).unwrap();
    r["installed"].as_array().unwrap().iter().map(|p| p["locale"].as_str().unwrap().to_string()).collect()
}

/// A backend that only lists `packs` (the index fetched last), for what the missing-pack bar offers.
struct Listing {
    dir: PathBuf,
    packs: Vec<Pack>,
}

impl Backend for Listing {
    fn packs_dir(&self) -> PathBuf {
        self.dir.clone()
    }

    fn downloads_on(&self) -> bool {
        false
    }

    fn cached_index(&self) -> Vec<Pack> {
        self.packs.clone()
    }

    fn fetch_index(&self, _: &Cancel) -> std::result::Result<Vec<Pack>, String> {
        Err("downloading is off".into())
    }

    fn install(&self, _: &str, _: &Cancel, _: &mut dyn FnMut(u64, u64)) -> std::result::Result<(), String> {
        Err("downloading is off".into())
    }

    fn remove(&self, _: &str) -> std::result::Result<(), String> {
        Ok(())
    }
}
