//! The ICC profiles installed in the operating system, in the commands that list, assign, proof and
//! embed profiles. The folders they are read from are process-wide, so these tests have their own
//! test binary and take turns in it.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use serde_json::{Value, json};
use vectorcraft_color::cms::{self, ProfileKind, installed};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::colormgmt::doc_profiles;
use vectorcraft_engine::cmd::toast::Level;
use vectorcraft_testkit::TempDir;
use vectorcraft_testkit::fixtures::{exec, session};

/// A folder whose profiles are the installed ones while it is held, and the turn of the test. The
/// defaults are back when it is dropped.
struct Installed {
    dir: TempDir,
    _turn: MutexGuard<'static, ()>,
}

impl Installed {
    fn new(tag: &str) -> Self {
        static TURN: Mutex<()> = Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new(&format!("installed-profiles-{tag}"));
        std::fs::create_dir_all(dir.join("system")).unwrap();
        Self { dir, _turn: turn }
    }

    fn folder(&self) -> PathBuf {
        self.dir.join("system")
    }

    /// Puts `bytes` in the folder as `file`, and lists the folder from now on.
    fn install(&self, file: &str, bytes: &[u8]) -> PathBuf {
        let path = self.folder().join(file);
        std::fs::write(&path, bytes).unwrap();
        installed::use_folders(vec![self.folder()]);
        path
    }
}

impl Drop for Installed {
    fn drop(&mut self) {
        let _ = cms::set_active(&cms::ColorSettings::default());
        cms::use_document_profiles(None, None);
        installed::use_folders(Vec::new());
    }
}

/// True in a process that runs only the test `name`. Elsewhere it runs that process, checks that the
/// test passed in it, and is false.
fn in_own_process(name: &str) -> bool {
    const CHILD: &str = "VECTORCRAFT_TEST_INSTALLED_PROFILES_CHILD";
    if std::env::var_os(CHILD).is_some_and(|test| test == name) {
        return true;
    }
    let run = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", name, "--nocapture"]).env(CHILD, name).output().unwrap();
    let out = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success() && out.contains("1 passed; 0 failed"), "{name}: {out}\n{}", String::from_utf8_lossy(&run.stderr));
    false
}

/// The ICC file of the built-in profile `builtin` with `name`, which is not longer, as its description.
fn icc_named(builtin: &str, name: &str) -> Vec<u8> {
    assert!(name.len() <= builtin.len());
    let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    let mut bytes = cms::icc_bytes(builtin).unwrap().to_vec();
    let (from, to) = (utf16(builtin), utf16(&format!("{name:<width$}", width = builtin.len())));
    let at = bytes.windows(from.len()).position(|w| w == from).unwrap();
    bytes[at..at + to.len()].copy_from_slice(&to);
    bytes
}

/// The names `color.installedProfiles` gives for `params`.
fn listed(s: &mut Session, params: Value) -> Vec<String> {
    let reply = exec(s, "color.installedProfiles", params);
    reply["profiles"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_owned()).collect()
}

const SCREEN: &str = "Screen A";
const PRESS: &str = "Press A";

#[test]
fn installed_profiles_are_listed_by_color_model_and_assigned_by_name() {
    let folder = Installed::new("list");
    let mut s = session();
    assert_eq!(exec(&mut s, "color.installedProfiles", json!({})), json!({"profiles": [], "folders": [], "warnings": []}));

    let screen = folder.install("screen.icc", &icc_named(cms::DISPLAY_P3, SCREEN));
    let press = folder.install("press.icm", &icc_named(cms::GENERIC_CMYK, PRESS));
    let reply = exec(&mut s, "color.installedProfiles", json!({"rescan": true}));
    let want = json!({
        "profiles": [{"name": PRESS, "kind": "cmyk", "path": press}, {"name": SCREEN, "kind": "rgb", "path": screen}],
        "folders": [folder.folder()],
        "warnings": [],
    });
    assert_eq!(reply, want);
    assert_eq!(listed(&mut s, json!({"kind": "rgb"})), [SCREEN]);
    assert_eq!(listed(&mut s, json!({"kind": "cmyk"})), [PRESS]);
    for (params, message) in [
        (json!({"kind": "gray"}), "`kind` must be \"rgb\" or \"cmyk\", not `gray`"),
        (json!({"kind": 1}), "`kind` must be a string"),
        (json!({"rescan": "yes"}), "`rescan` must be true or false"),
    ] {
        let e = s.execute("color.installedProfiles", &params).unwrap_err().to_string();
        assert!(e.contains(message), "{params}: {e}");
    }

    // Color Settings tells an installed profile from a built-in one.
    let settings = exec(&mut s, "edit.colorSettings", json!({}));
    let system = |name: &str| settings["profiles"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap()["system"].clone();
    assert_eq!([system(SCREEN), system(PRESS), system(cms::SRGB)], [json!(true), json!(true), json!(false)]);

    exec(&mut s, "edit.assignProfile", json!({"rgb": SCREEN, "cmyk": PRESS}));
    assert_eq!(doc_profiles(&s.active().unwrap().doc), (Some(SCREEN.into()), Some(PRESS.into())));
    assert_eq!(cms::active_settings().cmyk, PRESS, "the document draws through it");
    let e = s.execute("color.removeProfile", &json!({"name": PRESS})).unwrap_err().to_string();
    assert!(e.contains("is installed in the operating system"), "{e}");
}

/// A profile loaded from a file keeps its name over an installed one.
#[test]
fn a_loaded_profile_hides_the_installed_one_of_its_name() {
    let folder = Installed::new("hidden");
    folder.install("press.icc", &icc_named(cms::GENERIC_CMYK, PRESS));
    let mut s = session();
    assert_eq!(listed(&mut s, json!({})), [PRESS]);
    cms::register_icc(&icc_named(cms::DEVICE_CMYK, PRESS), None).unwrap();
    let (hidden, loaded) = (listed(&mut s, json!({})), cms::profile(PRESS).unwrap());
    cms::unregister_icc(PRESS);
    assert_eq!(hidden, Vec::<String>::new());
    assert!(!loaded.system);
    assert_eq!(listed(&mut s, json!({})), [PRESS], "listed again once the loaded one is removed");
}

/// A profile can be listed after its file went away. Nothing takes it then, and nothing changes.
#[test]
fn a_listed_profile_whose_file_is_gone_is_refused() {
    let folder = Installed::new("gone");
    let path = folder.install("press.icc", &icc_named(cms::GENERIC_CMYK, PRESS));
    let mut s = session();
    let setup = folder.dir.join("a.vcproof").to_string_lossy().into_owned();
    let proof = vectorcraft_render::proof::view();
    for (command, params) in [
        ("edit.assignProfile", json!({"cmyk": PRESS})),
        ("view.proofSetup", json!({"target": format!("cmyk:{PRESS}")})),
        ("view.proofSetup.save", json!({"path": setup, "target": format!("cmyk:{PRESS}")})),
        ("edit.colorSettings", json!({"cmyk": PRESS})),
    ] {
        std::fs::write(&path, icc_named(cms::GENERIC_CMYK, PRESS)).unwrap();
        installed::use_folders(vec![folder.folder()]);
        assert_eq!(listed(&mut s, json!({})), [PRESS]);
        std::fs::remove_file(&path).unwrap();
        let e = s.execute(command, &params).unwrap_err().to_string();
        assert!(e.contains(PRESS), "{command}: {e}");
    }
    let st = s.active().unwrap();
    assert_eq!((doc_profiles(&st.doc), st.history.undo.len()), ((None, None), 0));
    assert_eq!(vectorcraft_render::proof::view(), proof);
    assert!(!std::path::Path::new(&setup).exists());
    assert_eq!(cms::working_settings(), cms::ColorSettings::default());
}

/// Opening a file neither converts from nor assigns a listed profile whose file went away: the file
/// keeps its tag with a warning, and the answer that assigns the profile is an error.
#[test]
fn opening_a_file_does_not_use_a_listed_profile_whose_file_is_gone() {
    let folder = Installed::new("open-gone");
    let screen = folder.install("screen.icc", &icc_named(cms::DISPLAY_P3, SCREEN));
    let mut s = session();
    exec(&mut s, "edit.colorSettings", json!({"rgbPolicy": "convert"}));
    let mut plain = (*s.active().unwrap().doc).clone();
    plain.color_mode = vectorcraft_doc::ColorMode::Rgb;
    let mut tagged = plain.clone();
    tagged.color_profiles.rgb = Some(SCREEN.into());
    let [plain, tagged] = [("plain", plain), ("tagged", tagged)].map(|(name, doc)| {
        let path = folder.dir.join(format!("{name}.vectorcraft"));
        std::fs::write(&path, vectorcraft_format::save_file(&doc)).unwrap();
        path.to_string_lossy().into_owned()
    });
    assert_eq!(listed(&mut s, json!({})), [SCREEN]);
    std::fs::remove_file(screen).unwrap();

    let reply = exec(&mut s, "document.open", json!({"path": tagged}));
    assert_eq!(doc_profiles(&s.active().unwrap().doc).0.as_deref(), Some(SCREEN));
    assert!(reply["warnings"].to_string().contains("were not converted"), "{reply}");

    let answer = json!({"path": plain, "profileChoice": "assign", "assignProfile": SCREEN});
    let e = s.execute("document.open", &answer).unwrap_err().to_string();
    assert!(e.contains(SCREEN), "{e}");
    assert_eq!(doc_profiles(&s.active().unwrap().doc).0.as_deref(), Some(SCREEN), "the document opened before is still in front");
}

/// Writing a proof setup file names the device and leaves its file free to change; the proof view
/// keeps the profile as it was read.
#[test]
fn only_the_proof_view_keeps_an_installed_device_in_use() {
    if !in_own_process("only_the_proof_view_keeps_an_installed_device_in_use") {
        return;
    }
    let folder = Installed::new("device");
    let (first, second) = (icc_named(cms::GENERIC_CMYK, PRESS), icc_named(cms::DEVICE_CMYK, PRESS));
    let path = folder.install("press.icc", &first);
    let mut s = session();
    let setup = folder.dir.join("a.vcproof").to_string_lossy().into_owned();
    exec(&mut s, "view.proofSetup.save", json!({"path": setup, "target": format!("cmyk:{PRESS}")}));
    std::fs::write(&path, &second).unwrap();
    exec(&mut s, "color.installedProfiles", json!({"rescan": true}));
    exec(&mut s, "view.proofSetup.load", json!({"path": setup}));
    std::fs::write(&path, &first).unwrap();
    exec(&mut s, "color.installedProfiles", json!({"rescan": true}));
    assert!(*cms::icc_bytes(PRESS).unwrap() == *second, "the file as it was when the setup was loaded");
}

/// A native file's profile with the name of an installed one: with other bytes, the document keeps
/// its own; with the same, it is the installed one.
#[test]
fn a_file_keeps_its_profile_beside_an_installed_one_of_its_name() {
    let folder = Installed::new("carried");
    let carried = icc_named(cms::PROPHOTO_RGB, SCREEN);
    let file = folder.dir.join("art.vectorcraft").to_string_lossy().into_owned();
    cms::register_icc(&carried, None).unwrap();
    let mut s = session();
    exec(&mut s, "edit.assignProfile", json!({"rgb": SCREEN}));
    exec(&mut s, "document.save", json!({"path": file}));
    drop(s);
    cms::unregister_icc(SCREEN);

    for (bytes, same) in [(icc_named(cms::DISPLAY_P3, SCREEN), false), (carried.clone(), true)] {
        folder.install("screen.icc", &bytes);
        let mut s = Session::new();
        let reply = exec(&mut s, "document.open", json!({"path": file}));
        let (rgb, cmyk) = doc_profiles(&s.active().unwrap().doc);
        let tag = rgb.unwrap();
        assert_eq!((tag == SCREEN, cmyk), (same, None), "{tag}: {reply}");
        assert_eq!(cms::document_profile_name(&tag), (!same).then_some(SCREEN));
        assert!(*cms::icc_bytes(&tag).unwrap() == *carried, "the colors show through the file's profile, same: {same}");
        assert_eq!(cms::active_settings().rgb, tag);
        assert_eq!(listed(&mut s, json!({})), [SCREEN], "the installed one stays in the lists");
    }
}

/// Saved Color Settings come back with an installed working profile. When it is gone, or the file
/// can't be read, the current settings stay and the app gets a message that says so.
#[test]
fn saved_color_settings_that_lost_their_profile_give_a_message() {
    let folder = Installed::new("settings");
    let file = folder.dir.join("Color Settings.json");
    let saved = cms::ColorSettings { cmyk: PRESS.into(), ..Default::default() };
    let press = folder.install("press.icc", &icc_named(cms::GENERIC_CMYK, PRESS));
    std::fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
    let attach = || {
        cms::set_active(&cms::ColorSettings::default()).unwrap();
        let mut s = Session::new();
        s.attach_color_settings(file.clone());
        (cms::working_settings().cmyk, s.take_toasts().into_iter().map(|t| (t.message, t.level, t.translated)).collect::<Vec<_>>())
    };
    assert_eq!(attach(), (PRESS.to_owned(), vec![]));

    std::fs::remove_file(press).unwrap();
    installed::use_folders(vec![folder.folder()]);
    let gone = "The saved Color Settings use the profile “Press A”, which is not available. The current settings were kept.";
    assert_eq!(attach(), (cms::GENERIC_CMYK.to_owned(), vec![(gone.to_owned(), Level::Warning, true)]));

    std::fs::write(&file, b"not json").unwrap();
    let unread = "The saved Color Settings could not be read. The current settings were kept.";
    assert_eq!(attach(), (cms::GENERIC_CMYK.to_owned(), vec![(unread.to_owned(), Level::Warning, true)]));
}

/// A session that may not see the installed profiles ends the listing for the whole process, and a
/// later one that may does not bring it back. Runs in a process of its own.
#[test]
fn a_confined_session_ends_the_listing_for_the_process() {
    if !in_own_process("a_confined_session_ends_the_listing_for_the_process") {
        return;
    }
    vectorcraft_engine::store::configure_os_color_profiles(true);
    assert_eq!(installed::folders(), installed::os_folders());
    let folder = Installed::new("ends");
    folder.install("press.icc", &icc_named(cms::GENERIC_CMYK, PRESS));
    let mut s = session();
    assert_eq!(listed(&mut s, json!({})), [PRESS]);
    exec(&mut s, "edit.assignProfile", json!({"cmyk": PRESS}));

    vectorcraft_engine::store::configure_os_color_profiles(false);
    vectorcraft_engine::store::configure_os_color_profiles(true);
    assert_eq!(exec(&mut s, "color.installedProfiles", json!({"rescan": true})), json!({"profiles": [], "folders": [], "warnings": []}));
    assert!(cms::profile(PRESS).is_some_and(|p| p.kind == ProfileKind::Cmyk), "a profile in use stays in use");
}
