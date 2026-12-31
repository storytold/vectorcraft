//! The words of a command line that a person copies into a terminal: their quoting, and the option that opens a folder
//! to a Flatpak.

use std::path::{Component, Path, PathBuf};

/// `folder` as a `flatpak run` command names it, both in the option of [`flatpak_folder`] and to the program: with its
/// links followed, or only made absolute when it isn't there, since Flatpak can create it. `None` for what no such
/// command can open: a file, the root folder and `..` in a path that isn't there, which Flatpak refuses, and a missing
/// folder of the document portal, which it can't create.
pub fn flatpak_path(folder: &Path) -> Option<PathBuf> {
    match std::fs::canonicalize(folder) {
        Ok(found) => (found.is_dir() && found.parent().is_some()).then_some(found),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let missing: PathBuf = std::path::absolute(folder).ok()?.components().collect();
            // Without the folder nobody knows where `..` leads: a link can come before it.
            let refused = missing.components().any(|part| part == Component::ParentDir) || in_document_portal(&missing);
            (!refused).then_some(missing)
        }
        Err(_) => None,
    }
}

/// The option of `flatpak run` that lets the program open and save files in `folder` and creates it if needed.
/// Document portal folders are already available to the app, so they need no option. Flatpak refuses some paths, which
/// [`flatpak_path`] resolves or rejects.
pub fn flatpak_folder(folder: &str) -> Option<String> {
    (!in_document_portal(Path::new(folder))).then(|| format!("--filesystem={}:create", folder.replace('\\', r"\\").replace(':', r"\:")))
}

/// Whether `path` is in the document portal, where a file dialog puts what a person chose for a sandboxed app.
fn in_document_portal(path: &Path) -> bool {
    path.starts_with("/run/flatpak/doc")
        || path.strip_prefix("/run/user").is_ok_and(|rest| {
            let mut parts = rest.iter();
            parts.next().and_then(|uid| uid.to_str()).is_some_and(|uid| uid.bytes().all(|b| b.is_ascii_digit()))
                && parts.next().is_some_and(|part| part == "doc")
        })
}

/// The shells a command line is quoted for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell {
    /// `sh`, `bash` and `zsh`.
    Posix,
    /// PowerShell. The command also runs in Command Prompt, unless the path has a `$`, a backtick, a curly quote or a
    /// `%` in it.
    Windows,
}

impl Shell {
    /// The shells of the platform the program runs on.
    pub const HERE: Self = if cfg!(windows) { Self::Windows } else { Self::Posix };

    /// `word` as one word of a command line.
    pub fn quoted(self, word: &str) -> String {
        let plain = |c: char| c.is_alphanumeric() || "/._-:=".contains(c) || (self == Self::Windows && c == '\\');
        if !word.is_empty() && word.chars().all(plain) {
            return word.to_owned();
        }
        match self {
            Self::Posix => format!("'{}'", word.replace('\'', r"'\''")),
            // PowerShell reads curly quotes as straight ones, and expands `$` and backticks between double quotes.
            Self::Windows if word.contains(['$', '`', '"', '\u{201C}', '\u{201D}', '\u{201E}']) => {
                let mut quoted = String::from("'");
                for c in word.chars() {
                    quoted.push(c);
                    if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
                        quoted.push(c);
                    }
                }
                quoted + "'"
            }
            Self::Windows => format!("\"{word}\""),
        }
    }

    /// `words` as a command line.
    pub fn line(self, words: &[String]) -> String {
        let quoted: Vec<String> = words.iter().map(|word| self.quoted(word)).collect();
        // PowerShell runs a quoted program only after `&`, and prints its name otherwise.
        let call = self == Self::Windows && quoted.first().is_some_and(|program| program.starts_with(['"', '\'']));
        format!("{}{}", if call { "& " } else { "" }, quoted.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each path is one word, and PowerShell runs a quoted program instead of printing it.
    #[test]
    fn a_program_with_a_space_in_its_path_runs() {
        let words = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect::<Vec<_>>();
        let command = words(&["/My Apps/vectorcraft-cli", "mcp"]);
        assert_eq!(Shell::Posix.line(&command), "'/My Apps/vectorcraft-cli' mcp");
        assert_eq!(Shell::Windows.line(&command), r#"& "/My Apps/vectorcraft-cli" mcp"#);
        assert_eq!(Shell::Windows.line(&words(&["flatpak", "run"])), "flatpak run");
    }

    #[test]
    fn flatpak_grants_folders_outside_the_document_portal() {
        assert_eq!(flatpak_folder("/run/media/user/drive").as_deref(), Some("--filesystem=/run/media/user/drive:create"));
        assert_eq!(flatpak_folder("/run/user/1000/doc/abcd/out"), None);
        assert_eq!(flatpak_folder("/run/flatpak/doc/abcd/out"), None);
        assert_eq!(flatpak_folder("/run/user/1000/documents").as_deref(), Some("--filesystem=/run/user/1000/documents:create"));
        assert_eq!(flatpak_folder(r"/work/a\b:c").as_deref(), Some(r"--filesystem=/work/a\\b\:c:create"));
    }

    #[cfg(unix)]
    #[test]
    fn flatpak_paths_are_ones_that_flatpak_takes() {
        let named = |folder: &str| flatpak_path(Path::new(folder));
        let missing = format!("/vectorcraft-test-{}", std::process::id());
        assert_eq!(named(&format!("{missing}/./in/")), Some(PathBuf::from(format!("{missing}/in"))));
        assert_eq!(named(&format!("{missing}/../in")), None);
        assert_eq!(named(&format!("/run/flatpak/doc{missing}")), None);
        for root in ["/", "/dev/.."] {
            assert_eq!(named(root), None, "{root}");
        }
        for file in ["/dev/null", "/dev/null/in"] {
            assert_eq!(named(file), None, "{file}");
        }
    }
}
