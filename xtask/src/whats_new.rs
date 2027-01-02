//! `cargo xtask whats-new`: What's New has the entries of the release being built.
//!
//! `release.yml` runs it before it builds anything (`docs/releasing.md`). The list is [`LIST`]: its `RELEASE` names the
//! release it is for, as `MAJOR.MINOR`, so a patch release and a release candidate use the list of their release.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::version;

/// The file with the list.
const LIST: &str = "crates/ui-egui/src/whats_new/features.rs";
/// The folder with the pictures of its entries, each a `<name>-light.png` and a `<name>-dark.png`.
const PICTURES: &str = "assets/whats-new";
/// The start of the comment in an entry with the pull requests it covers.
const PULLS: &str = "// Pull requests:";
/// The first bytes of every PNG file.
const PNG_START: &[u8] = b"\x89PNG\r\n\x1a\n";

const USAGE: &str = "usage: cargo xtask whats-new [--dry-run | --version X.Y.Z[-pre]]\n       cargo xtask whats-new uncovered <pull requests file>";

/// Runs `whats-new` with `args`: checks the list for the release of the workspace version of `root` (0.4.0 for 0.4.0-dev)
/// or for `--version`, and with `--dry-run` takes a list for an earlier release than a `-dev` version; or lists the pull
/// requests no entry covers.
pub fn run(root: &Path, args: &[&str]) -> Result<(), String> {
    match args {
        [] => check(root, version::without_dev(&version::read(&read(root, "Cargo.toml")?)?)),
        ["--dry-run"] => check(root, &version::read(&read(root, "Cargo.toml")?)?),
        ["--version", version] => {
            releasable(version)?;
            check(root, version)
        }
        ["uncovered", file] => {
            let merged = std::fs::read_to_string(file).map_err(|e| format!("read {file}: {e}"))?;
            print!("{}", uncovered(&parse(&read(root, LIST)?)?, &merged)?);
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

/// What `cargo xtask version set` says when the list is not for the release of `version`.
pub fn reminder(root: &Path, version: &str) -> Option<String> {
    match read(root, LIST).and_then(|source| outdated(&parse(&source)?, version)) {
        Ok(None) => None,
        Ok(Some(problem)) | Err(problem) => Some(format!("reminder: {problem}")),
    }
}

fn read(root: &Path, file: &str) -> Result<String, String> {
    std::fs::read_to_string(root.join(file)).map_err(|e| format!("read {file}: {e}"))
}

/// Fails for a version `main` has between releases, which no release is built with.
fn releasable(version: &str) -> Result<(), String> {
    if !version::is_dev(version) {
        return Ok(());
    }
    Err(format!(
        "{version} is the version of main between releases: give a version without -dev to --version, or leave --version out (docs/releasing.md)"
    ))
}

/// Fails unless the list is ready for `version`.
fn check(root: &Path, version: &str) -> Result<(), String> {
    let list = parse(&read(root, LIST)?)?;
    let problems =
        problems(&list, version, &|name| ["light", "dark"].iter().all(|theme| is_png(&root.join(PICTURES).join(format!("{name}-{theme}.png")))))?;
    if problems.is_empty() {
        println!("whats-new: {} entries for {}", list.entries.len(), list.release);
        return Ok(());
    }
    Err(format!("What's New is not ready for {version} (docs/releasing.md):\n  {}", problems.join("\n  ")))
}

/// Whether the file at `path` is a PNG file with a picture in it.
fn is_png(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|bytes| has_picture(&bytes))
}

/// Whether `bytes` are a whole PNG file: a header with a size, image data and the end, where each chunk has its length and
/// its checksum. It does not unpack the image data.
fn has_picture(bytes: &[u8]) -> bool {
    let Some(mut rest) = bytes.strip_prefix(PNG_START) else { return false };
    let (mut has_header, mut has_data) = (false, false);
    while let Some((length, after)) = rest.split_first_chunk::<4>() {
        // The length is the one of the data, after the four bytes of the type.
        let length = usize::try_from(u32::from_be_bytes(*length)).unwrap_or(usize::MAX).saturating_add(4);
        let Some((chunk, after)) = after.split_at_checked(length) else { return false };
        let Some((checksum, after)) = after.split_first_chunk::<4>() else { return false };
        if crc32(chunk) != u32::from_be_bytes(*checksum) {
            return false;
        }
        let (kind, data) = chunk.split_at(4);
        match kind {
            b"IHDR" if !has_header => {
                if data.len() != 13 || data[..4] == [0; 4] || data[4..8] == [0; 4] {
                    return false;
                }
                has_header = true;
            }
            _ if !has_header => return false,
            b"IHDR" => return false,
            b"IDAT" => has_data |= !data.is_empty(),
            b"IEND" => return has_data && data.is_empty() && after.is_empty(),
            _ => {}
        }
        rest = after;
    }
    false
}

/// The CRC-32 of `bytes` that a PNG chunk ends with.
fn crc32(bytes: &[u8]) -> u32 {
    let step = |crc: u32| if crc & 1 == 1 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
    !bytes.iter().fold(u32::MAX, |crc, &byte| (0..8).fold(crc ^ u32::from(byte), |crc, _| step(crc)))
}

/// The list as its source file has it.
#[derive(Debug, PartialEq)]
struct List {
    /// The release it is for, as `MAJOR.MINOR`.
    release: String,
    entries: Vec<Entry>,
}

#[derive(Debug, Default, PartialEq)]
struct Entry {
    id: String,
    /// The name its picture files start with.
    picture: Option<String>,
    /// The `When` variant that says when the app shows it; none for an entry it always shows.
    when: Option<String>,
    /// The predicate of each `#[cfg(…)]` above it; none for an entry that every build has.
    cfgs: Vec<String>,
    /// Whether it is about a feature of an earlier version, so without a New mark.
    known: bool,
    /// The pull requests it covers.
    pulls: Vec<u64>,
}

/// Reads the list from its source, one field a line as rustfmt writes it.
fn parse(source: &str) -> Result<List, String> {
    let texts: HashMap<&str, &str> = source.lines().filter_map(text_constant).collect();
    let release = texts.get("RELEASE").ok_or_else(|| format!("{LIST} has no `const RELEASE: &str = \"MAJOR.MINOR\";`"))?;
    if release.contains('-') || version::validate(&format!("{release}.0")).is_err() {
        return Err(format!("RELEASE in {LIST} is `{release}`, which is not a release like 0.28"));
    }

    let mut entries: Vec<Entry> = vec![];
    // The predicates of the last `#[cfg(…)]` lines, until a line that is not an attribute or a comment.
    let mut cfgs = vec![];
    for (number, line) in source.lines().enumerate().map(|(i, line)| (i + 1, line.trim())) {
        if let Some(predicate) = line.strip_prefix("#[cfg(").and_then(|rest| rest.strip_suffix(")]")) {
            cfgs.push(predicate.to_owned());
        } else if !line.starts_with("#[") && !line.starts_with("//") && line != "Feature {" {
            cfgs.clear();
        }
        if line == "Feature {" {
            entries.push(Entry { cfgs: std::mem::take(&mut cfgs), ..Entry::default() });
        } else if let Some(entry) = entries.last_mut() {
            if let Some(numbers) = line.strip_prefix(PULLS) {
                let numbers = pull_numbers(numbers).ok_or_else(|| format!("{LIST}:{number}: write the pull requests as `{PULLS} #1, #2.`"))?;
                entry.pulls.extend(numbers);
            } else if let Some(id) = line.strip_prefix("id: ") {
                let id = id.trim_end_matches(',');
                let text = quoted(id).or_else(|| texts.get(id).copied());
                entry.id = text.ok_or_else(|| format!("{LIST}:{number}: the id `{id}` is not a text or a text constant of this file"))?.into();
            } else if let Some(name) = line.strip_prefix("pictures: pictures!(") {
                entry.picture = name.trim_end_matches(',').strip_suffix(')').and_then(quoted).map(str::to_owned);
            } else if let Some(when) = line.strip_prefix("when: When::") {
                entry.when = Some(when.chars().take_while(char::is_ascii_alphanumeric).collect());
            } else if line.starts_with("marked_new: false") {
                entry.known = true;
            }
        }
    }
    Ok(List { release: (*release).to_owned(), entries })
}

/// The name and the text of a line like `pub(super) const NAME: &str = "text";`.
fn text_constant(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    let (name, value) = line.strip_prefix("pub(super) ").unwrap_or(line).strip_prefix("const ")?.split_once(": &str = ")?;
    Some((name, quoted(value.strip_suffix(';')?)?))
}

/// The text between the quotes of a string literal without escapes.
fn quoted(literal: &str) -> Option<&str> {
    literal.strip_prefix('"')?.strip_suffix('"').filter(|text| !text.contains(['"', '\\']))
}

/// The numbers of ` #1, #2.`.
fn pull_numbers(text: &str) -> Option<Vec<u64>> {
    text.trim().trim_end_matches('.').split(", ").map(|number| number.strip_prefix('#')?.parse().ok()).collect()
}

/// Says that the list is for another release than the one of `version`. Between releases, `main` has the version of the
/// next release with `-dev`, and its list can still be for an earlier one.
fn outdated(list: &List, version: &str) -> Result<Option<String>, String> {
    let [major, minor, _] = version::numbers(version)?;
    let [list_major, list_minor, _] = version::numbers(&format!("{}.0", list.release))?;
    let fits = (major, minor) == (list_major, list_minor) || version::is_dev(version) && (major, minor) > (list_major, list_minor);
    let release = format!("{major}.{minor}");
    Ok((!fits).then(|| {
        format!(
            "the entries of What's New are for {}, not {release}: in {LIST}, set RELEASE to \"{release}\" and replace the entries, and their pictures in {PICTURES}",
            list.release
        )
    }))
}

/// Whether two entries can have one id: no build has both, as with `#[cfg(unix)]` and `#[cfg(not(unix))]`, or they are
/// never in the list together, as `When` in [`LIST`] says, so one has the variant `Name` and the other `NoName`.
fn can_share_an_id(one: &Entry, other: &Entry) -> bool {
    let excludes = |cfg: &String| other.cfgs.iter().any(|other| *cfg == format!("not({other})") || *other == format!("not({cfg})"));
    if one.cfgs.iter().any(excludes) {
        return true;
    }
    let (Some(when), Some(other_when)) = (one.when.as_deref(), other.when.as_deref()) else { return false };
    let take_turns = when.strip_prefix("No") == Some(other_when) || other_when.strip_prefix("No") == Some(when);
    // The app keeps a drawn picture under the id, and screen colors can come and go while it runs.
    let one_picture = one.picture == other.picture || !when.ends_with("ScreenColors");
    // The app takes the ids of entries about earlier features as seen, whatever their variants, and refuses one id twice.
    take_turns && one_picture && !one.known && !other.known
}

/// Why the list is not ready for `version`; empty when it is. `has_pictures` tells whether the files of a picture name
/// exist.
fn problems(list: &List, version: &str, has_pictures: &dyn Fn(&str) -> bool) -> Result<Vec<String>, String> {
    let mut problems: Vec<String> = outdated(list, version)?.into_iter().collect();
    if list.entries.is_empty() {
        problems.push(format!("the list has no entries: add the main new features to {LIST}"));
    }
    let prefix = format!("{}.", list.release);
    let mut with_id: HashMap<&str, Vec<&Entry>> = HashMap::new();
    for entry in &list.entries {
        // The app shows no entries at all when two that it shows together have one id.
        let earlier = with_id.entry(&entry.id).or_default();
        if earlier.iter().any(|other| !can_share_an_id(other, entry)) {
            problems.push(format!("two entries have the id \"{}\": give each its own in {LIST}", entry.id));
        }
        earlier.push(entry);
        if !entry.id.starts_with(&prefix) {
            problems.push(format!("the id \"{}\" does not start with \"{prefix}\": remove the entries of an earlier release from {LIST}", entry.id));
        }
        match &entry.picture {
            None => problems.push(format!("\"{}\" has no picture: give it `pictures!(\"name\")` in {LIST}", entry.id)),
            Some(name) if !has_pictures(name) => {
                problems.push(format!("\"{}\" has no picture: add {PICTURES}/{name}-light.png and {PICTURES}/{name}-dark.png", entry.id));
            }
            Some(_) => {}
        }
    }
    Ok(problems)
}

/// The pull requests of `merged` that no entry covers, as Markdown for a job summary. `merged` has one a line, as
/// `[number, "title"]`.
fn uncovered(list: &List, merged: &str) -> Result<String, String> {
    let covered: HashSet<u64> = list.entries.iter().flat_map(|entry| &entry.pulls).copied().collect();
    let pulls = merged
        .lines()
        .map(|line| serde_json::from_str::<(u64, String)>(line).map_err(|e| format!("a pull request line `{line}`: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    let left: Vec<&(u64, String)> = pulls.iter().filter(|(number, _)| !covered.contains(number)).collect();
    let mut out = format!(
        "### What's New\n\n{} of the {} feature pull requests merged since the last release are in no entry of `{LIST}`. \
         An entry names the ones it covers in its `{PULLS}` line.\n\n",
        left.len(),
        pulls.len()
    );
    for (number, title) in left {
        out.push_str(&format!("- [#{number}](https://github.com/storytold/vectorcraft/pull/{number}) {}\n", plain(title)));
    }
    Ok(out)
}

/// `title` with its punctuation escaped, so that Markdown shows it as it is written.
fn plain(title: &str) -> String {
    title.chars().flat_map(|c| c.is_ascii_punctuation().then_some('\\').into_iter().chain([c])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r#"
/// The release the entries are for.
pub(super) const RELEASE: &str = "0.28";
pub(super) const AVIF: &str = "0.28.avif";

pub(super) struct Feature {
    pub(super) id: &'static str,
}

const DRAWING: &[Feature] = &[
    Feature {
        // Pull requests: #12, #34.
        id: "0.28.hexGrid",
        name: tl_later!("Hex Grid"),
        pictures: pictures!("hex-grid"),
        shows: Shows::PanelWithSetting { panel: "align", setting: "alignPushTogether", row: ROW },
    },
    Feature {
        id: AVIF,
        pictures: pictures!("avif"),
        when: When::Avif, // Native builds.
        marked_new: false,
        ..FEATURE
    },
];
"#;

    fn list() -> List {
        parse(SOURCE).unwrap()
    }

    /// The problems of `list` for `version` while every picture is there.
    fn problems_for(list: &List, version: &str) -> Vec<String> {
        problems(list, version, &|_| true).unwrap()
    }

    #[test]
    fn reads_the_release_and_the_entries() {
        let entries = vec![
            Entry { id: "0.28.hexGrid".into(), picture: Some("hex-grid".into()), when: None, cfgs: vec![], known: false, pulls: vec![12, 34] },
            Entry { id: "0.28.avif".into(), picture: Some("avif".into()), when: Some("Avif".into()), cfgs: vec![], known: true, pulls: vec![] },
        ];
        assert_eq!(list(), List { release: "0.28".into(), entries });
    }

    #[test]
    fn an_entry_keeps_the_cfg_above_it() {
        let cfgs = |source: &str| parse(source).unwrap().entries.into_iter().map(|entry| entry.cfgs).collect::<Vec<_>>();
        for (above, found) in [
            ("#[cfg(unix)]\n", vec!["unix"]),
            ("#[cfg(unix)]\n    // The window has it.\n", vec!["unix"]),
            ("#[cfg(unix)]\n    #[rustfmt::skip]\n", vec!["unix"]),
            ("#[cfg(unix)]\n    #[cfg(feature = \"avif\")]\n", vec!["unix", "feature = \"avif\""]),
        ] {
            let source = SOURCE.replace("    Feature {\n        id: AVIF", &format!("    {above}    Feature {{\n        id: AVIF"));
            let found: Vec<String> = found.into_iter().map(str::to_owned).collect();
            assert_eq!(cfgs(&source), [vec![], found], "{above}");
        }
        // One in an entry is for the line below it.
        let inside = SOURCE.replace("        shows:", "        #[cfg(unix)]\n        shows:");
        assert_ne!(inside, SOURCE);
        assert_eq!(cfgs(&inside), [vec![], Vec::<String>::new()]);
    }

    #[test]
    fn entries_that_no_build_has_together_share_an_id() {
        let wasm = "target_arch = \"wasm32\"";
        for (one, other, shares) in [
            (format!("not({wasm})"), wasm.to_owned(), true),
            (wasm.to_owned(), format!("not({wasm})"), true),
            (wasm.to_owned(), wasm.to_owned(), false),
            (wasm.to_owned(), "not(unix)".to_owned(), false),
            (format!("{wasm})]\n    #[cfg(unix"), format!("not({wasm}))]\n    #[cfg(unix"), true),
            (format!("{wasm})]\n    #[cfg(unix"), format!("{wasm})]\n    #[cfg(unix"), false),
        ] {
            let feature = |cfg: &str| {
                format!("    #[cfg({cfg})]\n    Feature {{\n        id: \"0.28.open\",\n        pictures: pictures!(\"open\"),\n    }},\n")
            };
            let source = format!("const RELEASE: &str = \"0.28\";\n{}{}", feature(&one), feature(&other));
            assert_eq!(problems_for(&parse(&source).unwrap(), "0.28.0").len(), usize::from(!shares), "{one} and {other}");
        }
        let only_one = Entry { cfgs: vec!["unix".into()], ..Entry::default() };
        assert!(!can_share_an_id(&only_one, &Entry::default()), "every build has the other one");
    }

    #[test]
    fn refuses_a_list_it_cannot_read() {
        for (from, to, message) in [
            ("const RELEASE", "const OTHER", "has no `const RELEASE"),
            ("\"0.28\"", "\"0.28.0\"", "not a release like 0.28"),
            ("\"0.28\"", "\"0.28.0-rc.1\"", "not a release like 0.28"),
            ("#12, #34.", "12 and 34", "write the pull requests as"),
            ("id: AVIF", "id: UNKNOWN", "`UNKNOWN` is not a text"),
        ] {
            let error = parse(&SOURCE.replacen(from, to, 1)).unwrap_err();
            assert!(error.contains(message), "{to}: {error}");
        }
    }

    #[test]
    fn a_release_its_patches_and_its_candidates_use_one_list() {
        for version in ["0.28.0", "0.28.1", "0.28.0-rc.1", "0.28.0-rc-1.2"] {
            assert_eq!(problems_for(&list(), version), Vec::<String>::new(), "{version}");
        }
    }

    #[test]
    fn the_list_of_another_release_is_refused() {
        for (version, release) in [("0.29.0", "0.29"), ("0.29.0-rc.1", "0.29"), ("1.28.0", "1.28"), ("0.2.8", "0.2")] {
            let problems = problems_for(&list(), version);
            assert_eq!(problems.len(), 1, "{version}: {problems:?}");
            assert!(problems[0].contains(&format!("set RELEASE to \"{release}\"")) && problems[0].contains(LIST), "{problems:?}");
        }
        assert!(problems(&list(), "0.29", &|_| true).is_err(), "a version needs its patch number");
    }

    #[test]
    fn main_keeps_the_list_of_an_earlier_release_between_releases() {
        for version in ["0.28.0-dev", "0.29.0-dev", "0.29.1-dev.2", "1.0.0-dev"] {
            assert_eq!(problems_for(&list(), version), Vec::<String>::new(), "{version}");
        }
        let behind = problems_for(&list(), "0.27.0-dev");
        assert!(matches!(&behind[..], [one] if one.contains("set RELEASE to \"0.27\"")), "{behind:?}");
    }

    #[test]
    fn a_version_between_releases_is_not_one_to_release() {
        let dir = tempfile::tempdir().unwrap();
        let write = |file: &str, bytes: &[u8]| {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        write("Cargo.toml", b"[workspace.package]\nversion = \"0.29.0-dev\"\n");
        write(LIST, SOURCE.as_bytes());
        for picture in ["hex-grid-light", "hex-grid-dark", "avif-light", "avif-dark"] {
            write(&format!("{PICTURES}/{picture}.png"), DOT);
        }
        assert!(run(dir.path(), &["--version", "0.29.0-dev"]).unwrap_err().contains("0.29.0-dev is the version of main between releases"));
        assert!(run(dir.path(), &[]).unwrap_err().contains("set RELEASE to \"0.29\""), "the release that 0.29.0-dev comes before");
        write("Cargo.toml", b"[workspace.package]\nversion = \"0.28.0-dev\"\n");
        assert_eq!(run(dir.path(), &[]), Ok(()));
        write("Cargo.toml", b"[workspace.package]\nversion = \"0.29.0-dev\"\n");
        assert_eq!(run(dir.path(), &["--version", "0.28.0-rc.1"]), Ok(()));
        assert!(run(dir.path(), &["--version", "0.29.0-rc.1"]).unwrap_err().contains("set RELEASE to \"0.29\""));
        assert_eq!(run(dir.path(), &["--dry-run"]), Ok(()));
        std::fs::remove_file(dir.path().join(PICTURES).join("avif-dark.png")).unwrap();
        assert!(run(dir.path(), &["--dry-run"]).unwrap_err().contains("avif-dark.png"));
    }

    #[test]
    fn a_list_without_entries_is_refused() {
        let empty = List { release: "0.28".into(), entries: vec![] };
        let problems = problems_for(&empty, "0.28.0");
        assert!(matches!(&problems[..], [one] if one.contains("no entries")), "{problems:?}");
    }

    #[test]
    fn an_entry_left_from_an_earlier_release_is_refused() {
        let left = parse(&SOURCE.replacen("\"0.28\"", "\"0.29\"", 1)).unwrap();
        let problems = problems_for(&left, "0.29.0");
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].contains("0.28.hexGrid") && problems[1].contains("0.28.avif"), "{problems:?}");
    }

    #[test]
    fn two_entries_with_one_id_are_refused() {
        let repeated = parse(&SOURCE.replacen("\"0.28.hexGrid\"", "AVIF", 1)).unwrap();
        let problems = problems_for(&repeated, "0.28.0");
        assert!(matches!(&problems[..], [one] if one.contains("two entries have the id \"0.28.avif\"")), "{problems:?}");
    }

    #[test]
    fn entries_that_take_each_others_place_have_one_id() {
        for (whens, repeated) in [
            (&["Avif", "NoAvif"][..], 0),
            (&["NoAvif", "Avif"], 0),
            (&["Avif", "Avif"], 1),
            (&["Avif", "ScreenColors"], 1),
            (&["Always", "NoAvif"], 1),
            (&["Avif", "NoAvif", "Avif"], 1),
        ] {
            let entries = whens.iter().map(|when| shown_when(when, "images", false)).collect();
            let list = List { release: "0.28".into(), entries };
            assert_eq!(problems_for(&list, "0.28.0").len(), repeated, "{whens:?}");
        }
    }

    /// An entry with the id every other one of this function has.
    fn shown_when(when: &str, picture: &str, known: bool) -> Entry {
        Entry { id: "0.28.images".into(), picture: Some(picture.into()), when: Some(when.into()), cfgs: vec![], known, pulls: vec![] }
    }

    #[test]
    fn entries_that_can_change_places_while_the_app_runs_share_an_id_only_with_one_picture() {
        for (whens, pictures, shares) in [
            (["ScreenColors", "NoScreenColors"], ["one", "one"], true),
            (["ScreenColors", "NoScreenColors"], ["one", "other"], false),
            (["NoScreenColors", "ScreenColors"], ["one", "other"], false),
            (["Avif", "NoAvif"], ["one", "other"], true),
        ] {
            let [one, other] = [0, 1].map(|i| shown_when(whens[i], pictures[i], false));
            assert_eq!(can_share_an_id(&one, &other), shares, "{whens:?} {pictures:?}");
        }
    }

    #[test]
    fn an_entry_about_an_earlier_feature_shares_no_id() {
        for (known, shares) in [([true, true], false), ([true, false], false), ([false, true], false), ([false, false], true)] {
            let [one, other] = [shown_when("Avif", "images", known[0]), shown_when("NoAvif", "images", known[1])];
            assert_eq!(can_share_an_id(&one, &other), shares, "{known:?}");
        }
    }

    #[test]
    fn an_entry_without_a_picture_is_refused() {
        let missing = problems(&list(), "0.28.0", &|name| name != "avif").unwrap();
        assert!(matches!(&missing[..], [one] if one.contains("avif-light.png") && one.contains("avif-dark.png")), "{missing:?}");

        let none = parse(&SOURCE.replacen("pictures!(\"hex-grid\")", "[&[], &[]]", 1)).unwrap();
        let problems = problems_for(&none, "0.28.0");
        assert!(matches!(&problems[..], [one] if one.contains("0.28.hexGrid")), "{problems:?}");
    }

    #[test]
    fn a_picture_is_a_png_file() {
        let dir = tempfile::tempdir().unwrap();
        let written = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        assert!(is_png(&written("picture", DOT)));
        let (header, data, end) = (&DOT[8..33], &DOT[33..58], &DOT[58..]);
        for (name, chunks) in [
            ("no image data", [PNG_START, header, end].concat()),
            ("no header", [PNG_START, data, end].concat()),
            ("two headers", [PNG_START, header, header, data, end].concat()),
            ("no end", [PNG_START, header, data].concat()),
            ("data after the end", [DOT, b"\0"].concat()),
            ("data in the end", [PNG_START, header, data, b"\0\0\0\x01IEND\0", &crc32(b"IEND\0").to_be_bytes()].concat()),
            ("nothing but its start and its end", b"\x89PNG\r\n\x1a\n...IEND\xaeB`\x82".to_vec()),
            ("cut short", DOT[..50].to_vec()),
            ("text", b"not a picture".to_vec()),
            ("empty", vec![]),
        ] {
            assert!(!is_png(&written(name, &chunks)), "{name}");
        }
        let mut damaged = DOT.to_vec();
        damaged[45] ^= 1;
        assert!(!is_png(&written("damaged", &damaged)), "the checksum is another one");
        assert!(!is_png(&dir.path().join("missing")));
        // The check value that the definition of the checksum gives.
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    /// A picture of one gray dot: the header from byte 8, the image data from byte 33 and the end from byte 58.
    const DOT: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x00\x00\x00\x00\x3a\x7e\x9b\x55\
        \x00\x00\x00\x0dIDAT\x78\x01\x01\x02\x00\xfd\xff\x00\x7f\x00\x81\x00\x80\x7c\x4b\x6c\xa3\x00\x00\x00\x00IEND\xaeB`\x82";

    #[test]
    fn setting_another_release_brings_the_reminder() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(LIST);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, SOURCE).unwrap();
        assert_eq!(reminder(dir.path(), "0.28.1"), None);
        assert_eq!(reminder(dir.path(), "0.29.0-dev"), None);
        assert!(reminder(dir.path(), "0.29.0-rc.1").is_some_and(|text| text.contains("set RELEASE to \"0.29\"")));
        std::fs::write(&file, "").unwrap();
        assert!(reminder(dir.path(), "0.28.1").is_some_and(|text| text.contains("no `const RELEASE")), "a list it cannot read is reported");
    }

    #[test]
    fn the_summary_lists_the_pull_requests_no_entry_covers() {
        let summary = uncovered(&list(), "[12,\"Hex grid\"]\n[56,\"Type: <b> and [x](y)\"]\n").unwrap();
        assert!(summary.contains("1 of the 2 feature pull requests"), "{summary}");
        assert!(summary.contains("pull/56) Type\\: \\<b\\> and \\[x\\]\\(y\\)\n"), "{summary}");
        assert!(!summary.contains("pull/12)"), "{summary}");
        assert!(uncovered(&list(), "").unwrap().contains("0 of the 0"));
        assert!(uncovered(&list(), "not a pull request").is_err());
    }
}
