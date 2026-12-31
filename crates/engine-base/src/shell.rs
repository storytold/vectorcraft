//! The words of a command line that a person copies into a terminal: their quoting, and the option that opens a folder
//! to a Flatpak.

/// The option of `flatpak run` that lets the program it starts open and save files in `folder`, which is made when it
/// isn't there: a Flatpak sees only the folders it is granted. `None` for a folder under `/run`, where Flatpak puts the
/// folders a person chose in a file dialog: every run of the app sees those, and the option doesn't take them.
pub fn flatpak_folder(folder: &str) -> Option<String> {
    let shared = std::path::Path::new(folder).starts_with("/run");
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
}
