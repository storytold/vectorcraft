//! The words of a command line that a person copies into a terminal: their quoting, and the option that opens a folder
//! to a Flatpak.

/// The option of `flatpak run` that lets the program open and save files in `folder` and creates it if needed.
/// Document portal folders are already available to the app, so they need no option.
pub fn flatpak_folder(folder: &str) -> Option<String> {
    let path = std::path::Path::new(folder);
    let shared = path.starts_with("/run/flatpak/doc")
        || path.strip_prefix("/run/user").is_ok_and(|rest| {
            let mut parts = rest.iter();
            parts.next().and_then(|uid| uid.to_str()).is_some_and(|uid| uid.bytes().all(|b| b.is_ascii_digit()))
                && parts.next().is_some_and(|part| part == "doc")
        });
    (!shared).then(|| format!("--filesystem={}:create", folder.replace('\\', r"\\").replace(':', r"\:")))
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
}
