//! Font downloads over a stand-in for the font store: nothing here makes a request.

use std::sync::mpsc;

use craft::font_store::VerifyError;
use serde_json::{Value, json};

use super::*;

const COMMIT: &str = "45e3d5269e4a17d823f6d84470bc084dc5ae46f6";

/// A font file of the test index. `n` makes its digest.
fn file(path: &str, n: u32, style: &str, weight: u16, names: &[&str]) -> Value {
    json!({
        "path": path, "size": 1000, "sha256": format!("{n:064x}"), "style": style, "weight": weight, "axes": [], "postscript": names
    })
}

/// Creates a test font family with one regular font file in `folder` and a digest derived from `n`.
pub(crate) fn one_file_family(name: &str, folder: &str, n: u32) -> Value {
    let postscript = format!("{}-Regular", name.replace(' ', ""));
    json!({ "family": name, "license": "OFL", "license_path": null, "files": [file(&format!("ofl/{folder}/{folder}.ttf"), n, "normal", 400, &[&postscript])] })
}

fn narrow(mut file: Value) -> Value {
    file["width"] = json!(75.0);
    file
}

/// The test index. The families named "… Sans3" are as long as "Source Sans 3", so [`Fake`] can make their fonts.
pub(crate) fn test_index() -> Index {
    let mut variable = file("ofl/variable/Variable[wght].ttf", 20, "normal", 400, &["ZzVariable-Regular"]);
    variable["axes"] = json!([{ "tag": "wght", "min": 100.0, "max": 900.0 }]);
    variable["instances"] = json!([
        { "name": "Regular", "coordinates": { "wght": 400.0 } },
        { "name": "SemiBold", "coordinates": { "wght": 600.0 } },
        { "name": "Bold", "coordinates": { "wght": 700.0 } },
    ]);
    let mut leaning = file("ofl/leaning/Leaning-Italic[wght].ttf", 30, "italic", 400, &["ZzLeaningItalic-Bold", "ZzLeaningItalic-Book"]);
    leaning["axes"] = variable["axes"].clone();
    let mut upright = file("ofl/leaning/Leaning[wght].ttf", 31, "normal", 400, &["ZzLeaning-Regular"]);
    upright["axes"] = variable["axes"].clone();
    upright["instances"] = json!([{ "name": "Bold", "coordinates": { "wght": 700.0 } }]);
    let mut proto_nl = file("ofl/proto/Proto-Bold-NL.ttf", 22, "normal", 700, &["0xProtoBoldNL"]);
    proto_nl["width"] = json!(87.5);
    let index = json!({
        "schema": 1, "version": "1.0", "source": "google/fonts", "commit": COMMIT,
        "base_url": format!("https://cdn.jsdelivr.net/gh/google/fonts@{COMMIT}/"),
        "fallback_base_url": format!("https://raw.githubusercontent.com/google/fonts/{COMMIT}/"),
        "languages": [], "scripts": [],
        "families": [
            { "family": "0xProto", "license": "OFL", "license_path": null,
              "files": [
                proto_nl,
                file("ofl/proto/Proto-Regular.ttf", 23, "normal", 400, &["0xProto-Regular"]),
              ] },
            { "family": "0xProto Other", "license": "OFL", "license_path": null,
              "files": [file("ofl/protoother/Proto-Light.ttf", 24, "normal", 300, &["0xProto-Light"])] },
            one_file_family("Arrival Sans3", "arrival", 5),
            one_file_family("Closing Sans3", "closing", 6),
            { "family": "Dosis-v2007", "license": "OFL", "license_path": null,
              "files": [file("ofl/dosis/Dosis-v2007-Medium.ttf", 21, "normal", 500, &["Dosis-v2007-Medium"])] },
            one_file_family("Fetchme Sans3", "fetchme", 1),
            one_file_family("Halfway Sans3", "halfway", 2),
            one_file_family("Likable Sans3", "likable", 14),
            one_file_family("Partial Sans3", "partial", 3),
            one_file_family("Refused Sans3", "refused", 4),
            one_file_family("Scripts Sans3", "scripts", 7),
            one_file_family("Similar Sans3", "similar", 8),
            { "family": "Stylish Sans3", "license": "OFL", "license_path": null,
              "files": [file("ofl/stylish/Stylish-Bold.ttf", 9, "normal", 700, &["StylishSans3-Bold"])] },
            { "family": "Zz Narrow Kin", "license": "OFL", "license_path": null, "files": [
                narrow(file("ofl/kin/Kin.ttf", 32, "normal", 400, &["ZzNarrow-Kin"])),
                narrow(file("ofl/kin/KinBold.ttf", 33, "normal", 700, &["ZzNarrow-KinBold"])),
            ] },
            { "family": "Zz Book", "license": "OFL", "license_path": null,
              "files": [file("ofl/book/Book.ttf", 16, "normal", 400, &["ZzBook-Book"])] },
            { "family": "Zz Display", "license": "OFL", "license_path": null,
              "files": [file("ofl/display/Display.ttf", 15, "normal", 400, &["ZzAlias-Display"])] },
            { "family": "Zz Leaning", "license": "OFL", "license_path": null, "files": [leaning, upright] },
            { "family": "Zz One", "license": "OFL", "license_path": null,
              "files": [file("ofl/one/One.ttf", 19, "normal", 400, &["Zz-One"])] },
            { "family": "Zz Plain", "license": "OFL", "license_path": null,
              "files": [file("ofl/plain/Plain.ttf", 17, "normal", 400, &["ZzPlainFace"])] },
            { "family": "ZzRoman", "license": "OFL", "license_path": null,
              "files": [file("ofl/roman/Roman.ttf", 18, "normal", 400, &["ZzRoman"])] },
            { "family": "Zz Shared One", "license": "OFL", "license_path": null,
              "files": [file("ofl/sharedone/One.ttf", 13, "normal", 400, &["ZzShared-Regular"])] },
            { "family": "Zz Shared Two", "license": "OFL", "license_path": null,
              "files": [file("ofl/sharedtwo/Two.ttf", 13, "normal", 400, &["ZzShared-Regular"])] },
            { "family": "Zz Slant", "license": "OFL", "license_path": null, "files": [
                file("ofl/slant/Slant-LightItalic.ttf", 25, "italic", 300, &["ZzSlantLight-Italic"]),
                file("ofl/slant/Slant-BoldItalic.ttf", 26, "italic", 700, &["ZzSlantNormalItalic-Bold"]),
                file("ofl/slant/Slant-Italic.ttf", 27, "italic", 400, &["ZzSlantItalic-Regular"]),
                file("ofl/slant/Slant-Medium.ttf", 28, "normal", 500, &["ZzSlantMedium-Regular"]),
                file("ofl/slant/Slant.ttf", 29, "normal", 400, &["ZzSlantRoman-Regular"]),
            ] },
            { "family": "Zz Static", "license": "APACHE2", "license_path": null, "files": [
                file("apache/static/Static-Bold.ttf", 10, "normal", 700, &["ZzStatic-Bold"]),
                file("apache/static/Static-Italic.ttf", 11, "italic", 400, &["ZzStatic-Italic"]),
                file("apache/static/Static-Regular.ttf", 12, "normal", 400, &["ZzStatic-Regular"]),
            ] },
            { "family": "Zz Variable", "license": "OFL", "license_path": null, "files": [variable] },
        ],
    });
    Index::from_json(index.to_string().as_bytes()).unwrap()
}

/// Where the person added the source of [`added_file`] from.
pub(crate) const ADDED_URL: &str = "https://fonts.example/index.json";

/// The index file of the source `id`, called `name`, that has `families`.
fn source_file(id: &str, name: &str, families: &[Value]) -> Vec<u8> {
    let file = json!({
        "schema": 1, "version": "1.2", "source": id, "commit": COMMIT,
        "source_info": { "id": id, "name": name, "file_urls": ["https://fonts.example/files/{path}"] },
        "languages": [], "scripts": [], "families": families,
    });
    file.to_string().into_bytes()
}

/// The file of a source the person added, which calls itself "Studio Fonts" and has `families`.
pub(crate) fn added_file(families: &[Value]) -> Vec<u8> {
    source_file("studio", "Studio Fonts", families)
}

/// The test index with the built-in source Craft Fonts, which has `families`.
pub(crate) fn with_craft_fonts(families: &[Value]) -> Index {
    Index::merge([test_index(), Index::from_json(&source_file("artcraft-fonts", "Craft Fonts", families)).unwrap()])
}

/// The test index with a source that the person added and that has `families`.
pub(crate) fn with_added(families: &[Value]) -> Index {
    Index::merge([test_index(), Index::from_user_bytes(&added_file(families), ADDED_URL).unwrap()])
}

/// How long a test waits for the other side of a handshake. It only ends a test that would hang.
const WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// A stand-in for the font store. A family named "… Sans3" that it installs is added to the process's fonts.
pub(crate) struct Fake {
    access: Mutex<Access>,
    /// The families installed, in order, each with who asked.
    installs: Mutex<Vec<(String, Caller)>>,
    /// The failures to give, by family.
    failures: Mutex<Vec<(&'static str, Error)>>,
    /// An install says that it started, then waits here for the test.
    gate: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
    /// The result of reading the font list, with [`test_index`] as the default list.
    index: Mutex<Option<Result<Index, String>>>,
}

/// The test's side of [`Fake::gated`].
pub(crate) struct Gate {
    started: mpsc::Receiver<()>,
    go_on: mpsc::Sender<()>,
}

impl Gate {
    pub(crate) fn wait_for_an_install(&self) {
        self.started.recv_timeout(WAIT).expect("an install starts");
    }

    pub(crate) fn go_on(&self) {
        self.go_on.send(()).expect("the install waits");
    }
}

impl Fake {
    pub(crate) fn new(access: Access) -> Arc<Self> {
        Arc::new(Fake {
            access: Mutex::new(access),
            installs: Mutex::default(),
            failures: Mutex::default(),
            gate: Mutex::default(),
            index: Mutex::default(),
        })
    }

    /// The font list is `index` from now on.
    pub(crate) fn set_index(&self, index: Index) {
        *self.index.lock().unwrap() = Some(Ok(index));
    }

    /// Makes font list reads return `error` until the list is replaced.
    pub(crate) fn fail_index(&self, error: &str) {
        *self.index.lock().unwrap() = Some(Err(error.to_owned()));
    }

    pub(crate) fn set_access(&self, access: Access) {
        *self.access.lock().unwrap() = access;
    }

    /// The next install waits for the test.
    pub(crate) fn gated(&self) -> Gate {
        let ((tell, started), (go_on, wait)) = (mpsc::channel(), mpsc::channel());
        *self.gate.lock().unwrap() = Some((tell, wait));
        Gate { started, go_on }
    }

    pub(crate) fn fail(&self, family: &'static str, error: Error) {
        self.failures.lock().unwrap().push((family, error));
    }

    pub(crate) fn installs(&self) -> Vec<(String, Caller)> {
        self.installs.lock().unwrap().clone()
    }
}

impl Store for Fake {
    fn access(&self) -> Access {
        *self.access.lock().unwrap()
    }

    fn turn_on(&self, caller: Caller) -> Result<(), Error> {
        assert_eq!(caller, Caller::User, "only the person turns downloads on");
        self.set_access(Access::On);
        Ok(())
    }

    fn index(&self) -> Result<Index, String> {
        self.index.lock().unwrap().clone().unwrap_or_else(|| Ok(test_index()))
    }

    fn install(&self, caller: Caller, _: &Index, face: Face<'_>, _: &Cancel, progress: &mut dyn FnMut(u64)) -> Result<(), Error> {
        assert_eq!(self.access(), Access::On, "a download only once downloads are on");
        let family = face.family.family.clone();
        progress(face.file.size / 2);
        let gate = self.gate.lock().unwrap().take();
        if let Some((tell, wait)) = gate {
            tell.send(()).expect("the test waits");
            // Without a limit, which would run while the test works. A test that fails drops its gate.
            wait.recv().expect("the test goes on");
        }
        let mut failures = self.failures.lock().unwrap();
        if let Some(at) = failures.iter().position(|(failing, _)| *failing == family) {
            return Err(failures.remove(at).1);
        }
        if family.ends_with(" Sans3") {
            vectorcraft_text::FontDb::global().add_session_font(vectorcraft_testkit::fonts::renamed(&family)).unwrap();
        }
        self.installs.lock().unwrap().push((family, caller));
        Ok(())
    }
}

fn font(family: &str, style: &str) -> Font {
    Font { family: family.into(), style: style.into() }
}

fn offline() -> Error {
    Error::Download { what: "font.ttf".into(), reasons: vec!["no route to host".into()] }
}

/// A runtime over `store` whose font list is read.
fn runtime(store: &Arc<Fake>) -> Runtime {
    let mut runtime = Runtime::default();
    runtime.set_store(store.clone());
    // The first call starts the thread that reads the list.
    runtime.index().unwrap();
    runtime.join();
    assert!(runtime.index().unwrap().is_some());
    runtime
}

/// Starts a download by someone who sees the access as it is now.
fn start(runtime: &mut Runtime, caller: Caller, fonts: Vec<Font>) -> Result<u64, String> {
    let shown = runtime.access();
    let asked = chosen(runtime, fonts);
    runtime.start(caller, shown, asked)
}

/// `fonts`, each with what the list offers for it now; a font it doesn't have is chosen by no offer.
fn chosen(runtime: &mut Runtime, fonts: Vec<Font>) -> Vec<(Font, Offer)> {
    let list = runtime.index().ok().flatten();
    let offered = |font: &Font| list.as_ref().and_then(|list| offer(list, font)).unwrap_or_default();
    fonts.into_iter().map(|font| (font.clone(), offered(&font))).collect()
}

fn ended(runtime: &mut Runtime) -> End {
    runtime.join();
    runtime.take_end().expect("the download ended")
}

#[test]
fn only_the_exact_family_and_style_is_offered() {
    let list = FontList::new(test_index());
    let path = |family: &str, style: &str| find(&list, &font(family, style)).map(|face| face.file.path.clone());
    assert_eq!(path("Zz Static", "Bold").as_deref(), Some("apache/static/Static-Bold.ttf"));
    assert_eq!(path("Zz Static", "Italic").as_deref(), Some("apache/static/Static-Italic.ttf"));
    assert_eq!(path("Zz Static", "").as_deref(), Some("apache/static/Static-Regular.ttf"), "no style is Regular");
    assert_eq!(path("Zz Book", "Book").as_deref(), Some("ofl/book/Book.ttf"));
    assert_eq!(path("Zz Plain", "Regular").as_deref(), Some("ofl/plain/Plain.ttf"), "weight fills in a missing style suffix");
    assert_eq!(path("ZzRoman", "Regular").as_deref(), Some("ofl/roman/Roman.ttf"));
    // The hyphen of these names is inside the family's name, which names the width too.
    assert_eq!(path("Zz Narrow Kin", "Regular").as_deref(), Some("ofl/kin/Kin.ttf"));
    assert_eq!(path("Zz Narrow Kin", "Bold").as_deref(), Some("ofl/kin/KinBold.ttf"));
    for family in ["Zz One", "Zz-One"] {
        assert_eq!(path(family, "Regular").as_deref(), Some("ofl/one/One.ttf"), "{family}: One is in the family's name");
    }
    assert_eq!(path("0xProto", "Bold-NL").as_deref(), Some("ofl/proto/Proto-Bold-NL.ttf"));
    assert_eq!(path("Dosis-v2007", "Medium").as_deref(), Some("ofl/dosis/Dosis-v2007-Medium.ttf"));
    assert_eq!(path("Zz Variable", "SemiBold").as_deref(), Some("ofl/variable/Variable[wght].ttf"));
    assert_eq!(path("Zz Leaning", "Bold").as_deref(), Some("ofl/leaning/Leaning[wght].ttf"));
    assert_eq!(path("Zz Leaning", "Book Italic").as_deref(), Some("ofl/leaning/Leaning-Italic[wght].ttf"));
    assert_eq!(path("Zz Leaning", "Book"), None, "only the italic file is Book");
    assert_eq!(path("ZzStatic-Bold", "Regular").as_deref(), Some("apache/static/Static-Bold.ttf"), "a family that is a PostScript name");
    assert_eq!(path("zzstatic-bold", "Regular").as_deref(), Some("apache/static/Static-Bold.ttf"), "in any case");
    assert_eq!(path("Zz Static Bold", "Regular").as_deref(), Some("apache/static/Static-Bold.ttf"), "a normalized PostScript name");
    assert_eq!(path("zzalias", "Display").as_deref(), Some("ofl/display/Display.ttf"), "a split PostScript name");
    assert_eq!(path("ZzStatic", "Bold").as_deref(), Some("apache/static/Static-Bold.ttf"), "split from a name like its family's");
    assert_eq!(path("Zz Roman", "Regular").as_deref(), Some("ofl/roman/Roman.ttf"), "the family's name with a space");
    assert_eq!(path("ZzShared-Regular", "Regular"), None, "two families have this PostScript name");
    for (family, style, why) in [
        ("ZzShared", "Regular", "two families have this joined PostScript name"),
        ("Zz", "Regular", "the start of a family's name"),
        ("Zz Statics", "Regular", "a similar family"),
        ("Zz Static", "Light", "a style the family lacks"),
        ("Zz Static", "Bold Italic", "a style the family lacks"),
        ("ZzRoman", "Black", "the family's PostScript name is for Regular"),
        ("Zz Roman", "Black", "the same, with a space in the family's name"),
        ("Zz One", "One", "a part of the family's name"),
        ("Zz Static", "Book", "another name for the weight"),
        ("Zz Book", "Regular", "the weight is 400 but the PostScript style is Book"),
        ("0xProto", "Light", "a joined PostScript name belonging to a different family"),
        ("0xProto", "Bold", "a whole PostScript name does not authorize an abbreviated style"),
        ("Dosis-v2007", "v2007-Medium", "the family's version is not part of the style"),
        ("Zz Variable", "Medium", "a weight on the axis with no name in the font"),
        ("Zz Static", "—", "no letters"),
    ] {
        assert_eq!(path(family, style), None, "{family} {style}: {why}");
    }
}

#[test]
fn a_slant_or_weight_before_the_hyphen_is_part_of_the_style() {
    let list = FontList::new(test_index());
    let path = |style: &str| find(&list, &font("Zz Slant", style)).map(|face| face.file.path.clone());
    for (style, file) in [
        ("Regular", "ofl/slant/Slant.ttf"),
        ("Medium", "ofl/slant/Slant-Medium.ttf"),
        ("Italic", "ofl/slant/Slant-Italic.ttf"),
        ("Bold Italic", "ofl/slant/Slant-BoldItalic.ttf"),
        ("Light Italic", "ofl/slant/Slant-LightItalic.ttf"),
    ] {
        assert_eq!(path(style).as_deref(), Some(file), "{style}");
    }
    assert_eq!(path("Bold"), None, "only the italic file is bold");
    assert_eq!(path("Bold Normal Italic"), None, "Normal is not part of the style");
}

#[test]
fn an_offer_names_the_source_the_license_and_the_size() {
    let list = FontList::new(test_index());
    let offered = offer(&list, &font("Zz Static", "Regular")).unwrap();
    let file = FileKey { source: "google/fonts".into(), family: "Zz Static".into(), sha256: format!("{:064x}", 12) };
    assert_eq!(offered, Offer { file, source: "Google Fonts".into(), added: false, license: "Apache-2.0".into(), size: 1000 });
    assert_eq!(offer(&list, &font("Fetchme Sans3", "Regular")).unwrap().license, "OFL-1.1");
}

/// The shared store's list has every source: Craft Fonts, built in, and the ones the person added.
#[test]
fn the_shared_store_offers_fonts_of_every_source() {
    let folder = crate::tests::folder::Folder::new("font-downloads-sources");
    let store = |caller| FontStore::new(folder.to_path_buf(), caller);
    let shared = SharedStore { person: store(Caller::User), agent: store(Caller::Agent), chosen: store(Caller::User) };
    let studio = font("Studio Only", "Regular");
    let list = FontList::new(shared.index().unwrap());
    let craft = offer(&list, &font("0xProto", "Bold")).expect("a family that only Craft Fonts has");
    assert_eq!((craft.source.as_str(), craft.added), ("Craft Fonts", false));
    assert_eq!(offer(&list, &studio), None);

    // The file of an added source as the store keeps it once fetched.
    assert!(shared.agent.add_user_source(ADDED_URL).is_err(), "an agent adds no source");
    shared.person.add_user_source(ADDED_URL).unwrap();
    let key: String = craft::font_store::sha256_hex(ADDED_URL.as_bytes()).chars().take(16).collect();
    std::fs::create_dir_all(folder.to_path_buf().join("indexes")).unwrap();
    let file = added_file(&[one_file_family("Studio Only", "studio", 40)]);
    std::fs::write(folder.to_path_buf().join("indexes").join(format!("user-{key}")), file).unwrap();
    let offered = offer(&FontList::new(shared.index().unwrap()), &studio).expect("a family of the added source");
    assert_eq!((offered.source.as_str(), offered.added), ("Studio Fonts", true));
}

/// A source the person added never takes a font over from a built-in one: neither a family of the same name nor a
/// PostScript name.
#[test]
fn a_built_in_source_comes_before_one_the_person_added() {
    let bold_only = json!({ "family": "Stylish Sans3", "license": "OFL", "license_path": null, "files": [
        file("stylish/Bold.ttf", 41, "normal", 700, &["StylishSans3-Bold"]),
        file("stylish/Light.ttf", 42, "normal", 300, &["StylishSans3-Light"]),
    ] });
    let alias = json!({ "family": "Aa Copy", "license": "OFL", "license_path": null,
        "files": [file("copy/Copy.ttf", 43, "normal", 400, &["ZzAlias-Display", "CopyOnly-Regular"])] });
    // Its family is the first part of a built-in PostScript name.
    let same_as_alias = json!({ "family": "ZzAlias", "license": "OFL", "license_path": null,
        "files": [file("alias/Display.ttf", 44, "normal", 400, &["ZzAliasStudio-Display"])] });
    let list = FontList::new(with_added(&[bold_only, alias, same_as_alias]));
    let from = |family: &str, style: &str| offer(&list, &font(family, style)).map(|offer| offer.source);
    assert_eq!(from("Stylish Sans3", "Bold").as_deref(), Some("Google Fonts"), "both have it");
    assert_eq!(from("Stylish Sans3", "Light").as_deref(), Some("Studio Fonts"), "only the added source has it");
    assert_eq!(from("ZzAlias", "Display").as_deref(), Some("Google Fonts"), "both have the PostScript name");
    assert_eq!(from("CopyOnly", "Regular").as_deref(), Some("Studio Fonts"));
}

/// A list read before the change, or being read during it, is not used after it.
#[test]
fn a_changed_list_is_read_again() {
    let store = Fake::new(Access::On);
    let mut runtime = runtime(&store);
    let version = runtime.list_version();
    let studio = font("Studio Only", "Regular");
    let offered = |runtime: &mut Runtime| {
        runtime.index().unwrap();
        runtime.join_list();
        offer(&runtime.index().unwrap().expect("the list was read"), &studio).map(|offer| offer.added)
    };
    store.set_index(with_added(&[one_file_family("Studio Only", "studio", 40)]));
    runtime.list_changed();
    assert_ne!(runtime.list_version(), version);
    assert_eq!(offered(&mut runtime), Some(true));

    // The source is removed while the list is being read, which waits for the index the test holds.
    runtime.list_changed();
    let mut index = store.index.lock().unwrap();
    assert!(runtime.index().unwrap().is_none());
    *index = Some(Ok(test_index()));
    runtime.list_changed();
    assert!(!runtime.reading(), "the list read before the change is dropped");
    drop(index);
    assert_eq!(offered(&mut runtime), None);
}

#[test]
fn the_persons_click_allows_downloads_while_no_choice_was_made() {
    let store = Fake::new(Access::NotChosen);
    let mut runtime = runtime(&store);
    assert!(store.installs().is_empty(), "reading the list downloads nothing");
    start(&mut runtime, Caller::User, vec![font("Zz Static", "Bold")]).unwrap();
    let end = ended(&mut runtime);
    assert_eq!((end.fonts, end.stopped), (vec![(font("Zz Static", "Bold"), Ok(()))], false));
    assert_eq!((store.access(), store.installs()), (Access::On, vec![("Zz Static".to_string(), Caller::User)]));
}

/// Another Craft app removed the choice after the person saw that downloads were on: the click doesn't turn them on.
#[test]
fn a_click_turns_downloads_on_only_after_the_person_saw_that_it_does() {
    let store = Fake::new(Access::NotChosen);
    let mut runtime = runtime(&store);
    let wanted = chosen(&mut runtime, vec![font("Zz Static", "Bold")]);
    assert_eq!(runtime.start(Caller::User, Some(Access::On), wanted.clone()).unwrap_err(), NOT_ON_NOW);
    assert_eq!((store.access(), store.installs()), (Access::NotChosen, vec![]));
    runtime.start(Caller::User, Some(Access::NotChosen), wanted).unwrap();
    assert_eq!(store.access(), Access::On);
}

#[test]
fn an_agent_never_turns_downloads_on() {
    let store = Fake::new(Access::NotChosen);
    let mut runtime = runtime(&store);
    let wanted = || vec![font("Zz Static", "Bold")];
    assert_eq!(start(&mut runtime, Caller::Agent, wanted()).unwrap_err(), ONLY_THE_PERSON);
    assert_eq!(runtime.turn_on(Caller::Agent).unwrap_err(), ONLY_THE_PERSON);
    assert_eq!((store.access(), store.installs()), (Access::NotChosen, vec![]));
    // Once the person turned them on, an agent downloads as an agent.
    runtime.turn_on(Caller::User).unwrap();
    start(&mut runtime, Caller::Agent, wanted()).unwrap();
    assert!(!ended(&mut runtime).stopped);
    assert_eq!(store.installs(), vec![("Zz Static".to_string(), Caller::Agent)]);
}

#[test]
fn downloads_that_were_turned_off_stay_off_until_turned_on() {
    let store = Fake::new(Access::Off);
    let mut runtime = runtime(&store);
    assert_eq!(start(&mut runtime, Caller::User, vec![font("Zz Static", "Bold")]).unwrap_err(), TURNED_OFF);
    assert_eq!((store.access(), store.installs(), runtime.progress()), (Access::Off, vec![], None));
    runtime.turn_on(Caller::User).unwrap();
    assert_eq!(store.access(), Access::On);
}

#[test]
fn a_font_that_is_not_in_the_list_refuses_the_whole_download() {
    let store = Fake::new(Access::NotChosen);
    let mut runtime = runtime(&store);
    let error = start(&mut runtime, Caller::User, vec![font("Zz Static", "Bold"), font("Zz Static", "Light")]).unwrap_err();
    assert!(error.contains("Zz Static Light"), "{error}");
    assert_eq!(start(&mut runtime, Caller::User, vec![]).unwrap_err(), NOTHING_ASKED);
    assert_eq!((store.access(), store.installs()), (Access::NotChosen, vec![]), "refused before downloads are allowed");
}

#[test]
fn a_font_that_fails_does_not_stop_the_others() {
    let store = Fake::new(Access::On);
    store.fail("Zz Variable", Error::Verify { file: "Variable.ttf".into(), error: VerifyError::Sha256 });
    store.fail("Refused Sans3", offline());
    let mut runtime = runtime(&store);
    start(&mut runtime, Caller::User, vec![font("Zz Variable", "Bold"), font("Refused Sans3", "Regular"), font("Zz Static", "Bold")]).unwrap();
    let End { fonts, stopped, .. } = ended(&mut runtime);
    assert!(!stopped);
    let [(_, Err(damaged)), (_, Err(offline)), (_, Ok(()))] = &fonts[..] else { panic!("{fonts:?}") };
    assert!(damaged.contains("was not installed"), "{damaged}");
    assert!(offline.contains("internet connection"), "{offline}");
    assert_eq!(store.installs(), vec![("Zz Static".to_string(), Caller::User)]);
}

#[test]
fn stopping_keeps_what_was_installed_and_tries_no_more() {
    let store = Fake::new(Access::On);
    let gate = store.gated();
    let mut runtime = runtime(&store);
    let id = start(&mut runtime, Caller::User, vec![font("Zz Static", "Bold"), font("Zz Variable", "Bold")]).unwrap();
    gate.wait_for_an_install();
    assert_eq!(runtime.progress(), Some(Progress { id, done: 500, total: 2000, stopping: false }));
    assert!(runtime.take_end().is_none(), "it still runs");
    assert_eq!(start(&mut runtime, Caller::User, vec![font("Zz Static", "Italic")]).unwrap_err(), BUSY, "one download at a time");
    runtime.stop();
    assert!(runtime.progress().unwrap().stopping);
    gate.go_on();
    let end = ended(&mut runtime);
    assert_eq!((end.id, end.fonts, end.stopped), (id, vec![(font("Zz Static", "Bold"), Ok(()))], true));
    assert_eq!(store.installs(), vec![("Zz Static".to_string(), Caller::User)]);
}

#[test]
fn a_canceled_install_has_no_result_and_stops_later_installs() {
    let store = Fake::new(Access::On);
    store.fail("Zz Variable", Error::Cancelled);
    let mut runtime = runtime(&store);
    let first = font("Zz Static", "Bold");
    let fonts = vec![first.clone(), font("Zz Variable", "Bold"), font("Zz Plain", "Regular")];
    start(&mut runtime, Caller::User, fonts).unwrap();

    let end = ended(&mut runtime);
    assert!(end.stopped);
    assert_eq!(end.fonts, vec![(first, Ok(()))]);
    assert_eq!(store.installs(), vec![("Zz Static".to_string(), Caller::User)]);
}

#[test]
fn families_with_the_same_digest_are_both_installed() {
    let store = Fake::new(Access::On);
    let mut runtime = runtime(&store);
    let one = font("Zz Shared One", "Regular");
    let two = font("Zz Shared Two", "Regular");
    start(&mut runtime, Caller::User, vec![one.clone(), two.clone()]).unwrap();
    assert_eq!(runtime.progress().unwrap().total, 2000);

    let end = ended(&mut runtime);
    assert!(!end.stopped);
    assert_eq!(end.fonts, vec![(one, Ok(())), (two, Ok(()))]);
    assert_eq!(store.installs(), vec![("Zz Shared One".to_string(), Caller::User), ("Zz Shared Two".to_string(), Caller::User)]);
}

#[test]
fn styles_in_one_file_count_its_bytes_once() {
    let store = Fake::new(Access::On);
    let error = offline();
    let message = failure(&error);
    store.fail("Zz Variable", error);
    let gate = store.gated();
    let mut runtime = runtime(&store);
    let bold = font("Zz Variable", "Bold");
    let semibold = font("Zz Variable", "SemiBold");
    start(&mut runtime, Caller::User, vec![bold.clone(), semibold.clone(), bold.clone()]).unwrap();
    gate.wait_for_an_install();
    assert_eq!(runtime.progress().unwrap().total, 1000);
    gate.go_on();
    let end = ended(&mut runtime);
    assert!(!end.stopped);
    assert_eq!(end.fonts, vec![(bold, Err(message.clone())), (semibold, Err(message))]);
    assert!(store.installs().is_empty());
}

/// The shared store's setting, in a folder of its own: no choice, then the person's.
#[test]
fn the_shared_store_tells_no_choice_from_off() {
    let dir = crate::tests_folder::Folder::new("font-downloads");
    let open = |caller| FontStore::new(dir.to_path_buf(), caller);
    let store = SharedStore { person: open(Caller::User), agent: open(Caller::Agent), chosen: open(Caller::User).with_default_network(Network::On) };
    assert_eq!(store.access(), Access::NotChosen);
    assert!(matches!(store.turn_on(Caller::Agent), Err(Error::NotAllowed)));
    let list = FontList::new(test_index());
    let face = find(&list, &font("Zz Static", "Bold")).unwrap();
    let refused = store.install(Caller::User, &list.index, face, &Cancel::new(), &mut |_| {});
    assert!(matches!(refused, Err(Error::NetworkOff)), "{refused:?}");
    store.turn_on(Caller::User).unwrap();
    assert_eq!(store.access(), Access::On);
    store.person.disable_network().unwrap();
    assert_eq!(store.access(), Access::Off);
}
