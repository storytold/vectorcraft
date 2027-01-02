//! A script's preprocessor lines, read before it runs, as the public guide lists them
//! (<https://extendscript.docsforadobe.dev/extendscript-tools-features/preprocessor-directives/>):
//! `#include` and `//@include` put the text of another file in place of the line, `#includepath`
//! sets the folders `#include` looks in, `#script` names the run, `#strict on` turns on the checks
//! of `$.strict` (<https://extendscript.docsforadobe.dev/extendscript-tools-features/dollar-object/>:
//! a write to a read-only property is a runtime error, and objects that take no new properties
//! refuse them), and `#target` and `#strict off` are accepted. The same lines are read in a file
//! `$.evalFile` runs.
//!
//! VectorCraft's own rules:
//!
//! - A line counts only at the start of a line (blanks before it), outside strings and comments, as
//!   the lexer reads it, and each file must be a whole script on its own.
//! - A quoted value ends at the next quote of the same kind. What follows it on the line is not
//!   read, but an engine's name may only have `;` and comments after it. A value without quotes
//!   drops trailing comments, semicolons and blanks. A comment starts after a blank or a `;`.
//! - An included file is looked for beside the file that includes it, then in each `#includepath`
//!   folder in turn (a relative one is relative to that same file's folder), then in each folder of
//!   the `JSINCLUDE` environment variable. A later `#includepath` replaces the list.
//! - Files are read through the script's [`ScriptScope`]: a refused path ends the run, except a
//!   `JSINCLUDE` folder outside the scope, which is passed over.
//! - `#target` takes any value and changes nothing. Any other `#name` is refused as unknown;
//!   `//@name` with another name stays a comment.
//! - `#targetengine name` names the engine the script runs in ([`Expanded::engine`]). Only the
//!   script itself may have one, at most once, and only before its first code or `#include` line:
//!   blanks, comments and the other preprocessor lines may come before it. The name is an unquoted
//!   name of ASCII letters, digits and `_` that does not start with a digit, or a quoted one of 1 to
//!   [`MAX_ENGINE_NAME_BYTES`] bytes without control characters, compared as written.
//! - `#engine name` names the engine as `#targetengine` does, with the same place and length rules,
//!   and a script has one of the two lines. Its name, quoted or not, is written as a JavaScript
//!   identifier, as the page that describes it asks (<https://web.archive.org/web/20211230134545/https://www.adobe.com/content/dam/acom/en/devnet/illustrator/pdf/AICS2-JavaScriptGuide.pdf>,
//!   page 321): it starts with a letter of any script, `_` or `$`, and digits and combining marks may
//!   follow, without `\u` escapes ([`is_identifier_name`]). The `export` and `import` statements that
//!   page describes for sharing names between engines are syntax errors.
//! - The last `#strict on` or `#strict off` of the script and the files it includes sets the checks
//!   for the whole run; without one they are off. A write to a property that has only a getter is
//!   checked as a read-only one, the objects that take no new properties are those that are not
//!   extensible (`Object.preventExtensions`, `Object.seal`, `Object.freeze`), and the rest of ES5
//!   strict mode is left to `'use strict'`. Code that `eval` and `Function` compile takes the
//!   checks of the code that compiles it; a file `$.evalFile` runs takes its own `#strict` line if
//!   it has one, and otherwise the caller's.
//! - A run reads at most [`MAX_DEPTH`] levels of nested files, [`MAX_FILES`] files,
//!   [`MAX_TOTAL_BYTES`] of source in all (the script's own included) and 8 MiB a file, and looks up
//!   at most [`MAX_PROBES`] paths. A file may be included again once its earlier inclusion has
//!   ended; one that includes itself, directly or not, is an error.
//!
//! The expanded source keeps a [`SourceMap`], so an error is reported at the line and column of
//! the file it is in.
//!
//! A `.mjs` script is a module ([`module_script`]): it has no preprocessor lines, and the modules
//! it imports are read by [`Files::module`]. A specifier is a path relative to the importing
//! module's file, starting with `./` or `../` and naming a `.mjs` or `.js` file; a bare name, a URL
//! and any other form are a `SyntaxError`. Its `..` names are taken off by name, and one that would
//! lead above the script's folder is refused. Modules are read through the same [`ScriptScope`],
//! so a link that leads out of the script's folder is refused as well. Module files count against
//! the same limits as included files, and the paths of one file (two spellings, a link, or names
//! that differ only in letter case on Windows) give one module.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use vectorcraft_js::{DirectiveName, LoadError, Options, is_identifier_name};

use crate::file_access::{ScriptRead, ScriptScope};

/// The most files nested inside each other, below the script.
pub const MAX_DEPTH: usize = 16;
/// The most files a run includes or evaluates.
pub const MAX_FILES: usize = 64;
/// The most bytes of source a run reads, its own included.
pub const MAX_TOTAL_BYTES: usize = 32 << 20;
/// The most paths a run looks up for its files.
pub const MAX_PROBES: usize = 1024;
/// The longest value a preprocessor line may have, in bytes.
const MAX_VALUE_BYTES: usize = 4096;
/// The longest name `#targetengine` or `#engine` may give, in bytes of UTF-8.
pub const MAX_ENGINE_NAME_BYTES: usize = 64;

/// Where the lines of an expanded source came from: file 0 is the file expanded, the others the
/// files it included.
#[derive(Clone, Debug, Default)]
pub struct SourceMap {
    files: Vec<Arc<str>>,
    segments: Vec<Segment>,
}

/// From line `out_line` of the expanded source on, the lines are those of file `file` from line
/// `line`; on `out_line` itself the columns are `shift` units further right.
#[derive(Clone, Copy, Debug)]
struct Segment {
    out_line: u32,
    file: usize,
    line: u32,
    shift: u32,
}

impl SourceMap {
    /// Line `line`, column `column` of the expanded source → the file it is in (its index and name)
    /// and the line and column there.
    pub fn locate(&self, line: u32, column: u32) -> (usize, Arc<str>, u32, u32) {
        let at = self.segments.partition_point(|s| s.out_line <= line);
        let Some(seg) = at.checked_sub(1).and_then(|i| self.segments.get(i)) else {
            return (0, self.files.first().cloned().unwrap_or_else(|| Arc::from("")), line, column);
        };
        let column = if line == seg.out_line { column.saturating_sub(seg.shift).max(1) } else { column };
        let name = self.files.get(seg.file).cloned().unwrap_or_else(|| Arc::from(""));
        (seg.file, name, seg.line.saturating_add(line - seg.out_line), column)
    }

    /// The memory the map holds, in bytes: its lists and its file names, each name counted in full
    /// even when another map shares it.
    pub fn bytes(&self) -> usize {
        let names: usize = self.files.iter().map(|f| f.len() + 2 * size_of::<usize>()).sum();
        self.files.capacity() * size_of::<Arc<str>>() + self.segments.capacity() * size_of::<Segment>() + names
    }
}

/// How a preprocessor failure ends the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailKind {
    /// A line that is not a valid preprocessor line, or a file that is not a valid script.
    Syntax,
    /// A file that is missing, refused or unreadable, or a cycle.
    Error,
    /// One of the run's limits.
    Limit,
}

/// A preprocessor failure, at line `line`, column `column` of the file `file` (index `index` of
/// the expansion's [`SourceMap`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub kind: FailKind,
    pub message: String,
    pub index: usize,
    pub file: Arc<str>,
    pub line: u32,
    pub column: u32,
}

/// A source with its preprocessor lines read: the text to run, where its lines came from, the
/// name its `#script` line gave, what its last `#strict` line set (`None` without one), and the
/// engine its `#targetengine` or `#engine` line named, with that line's line and column.
pub struct Expanded {
    pub source: String,
    pub map: SourceMap,
    pub name: Option<String>,
    pub strict: Option<bool>,
    pub engine: Option<(String, u32, u32)>,
}

/// What the preprocessor lines of a file have named so far: its `#script` name and its engine, with
/// the directive that named the engine, and whether code or an `#include` line has come before.
#[derive(Default)]
struct Named {
    name: Option<String>,
    engine: Option<(String, u32, u32)>,
    engine_line: Option<DirectiveName>,
    code_seen: bool,
}

/// Are `units` only blanks and comments?
fn only_blanks_and_comments(units: &[u16]) -> bool {
    let mut i = 0;
    while let Some(&u) = units.get(i) {
        match u {
            0x2F if units.get(i + 1) == Some(&0x2F) => {
                while units.get(i).is_some_and(|&c| !matches!(c, 0x0A | 0x0D | 0x2028 | 0x2029)) {
                    i += 1;
                }
            }
            0x2F if units.get(i + 1) == Some(&0x2A) => {
                let Some(end) = units.get(i + 2..).and_then(|rest| rest.windows(2).position(|w| w == [0x2A, 0x2F])) else { return false };
                i += end + 4;
            }
            0xFEFF => i += 1,
            u if char::from_u32(u32::from(u)).is_some_and(char::is_whitespace) => i += 1,
            _ => return false,
        }
    }
    true
}

/// The value of a preprocessor line, as [`line_value`] reads it.
struct LineValue<'a> {
    /// The value, without the quotes around it.
    text: &'a str,
    /// The value is in quotes.
    quoted: bool,
    /// Text other than `;` and comments follows the closing quote.
    more: bool,
}

/// Does `c` end a value: a `;` or a blank?
fn ends_value(c: char) -> bool {
    c == ';' || c.is_whitespace()
}

/// `text` without the comments, `;` and blanks that end it. A `//` or `/*` comment starts after a
/// blank, a `;` or another comment. A closed block with more value text after it stays in the
/// value, and so does an unclosed block with all that follows it.
fn unquoted_value(text: &str) -> &str {
    let mut rest = text;
    let mut end = 0;
    let mut may_start = false;
    while let Some(c) = rest.chars().next() {
        if may_start && c == '/' {
            if rest.starts_with("//") {
                break;
            }
            if let Some(block) = rest.strip_prefix("/*") {
                let Some((_, after)) = block.split_once("*/") else { return text.trim_end_matches(ends_value) };
                rest = after;
                continue;
            }
        }
        rest = &rest[c.len_utf8()..];
        may_start = ends_value(c);
        if !may_start {
            end = text.len() - rest.len();
        }
    }
    &text[..end]
}

/// Is there text other than blanks, `;` and comments in `rest`? A `/*` comment that the line does not
/// close is such text.
fn has_more(rest: &str) -> bool {
    let mut rest = rest.trim_start_matches(ends_value);
    while let Some(comment) = rest.strip_prefix("/*") {
        let Some((_, after)) = comment.split_once("*/") else { return true };
        rest = after.trim_start_matches(ends_value);
    }
    !rest.is_empty() && !rest.starts_with("//")
}

/// The value in `raw`, the text after a preprocessor line's name: up to the closing quote when it
/// starts with a quote, and otherwise without trailing comments, semicolons and blanks.
/// Interior and unclosed block comments stay. Returns `None` for an unclosed quote.
fn line_value(raw: &str) -> Option<LineValue<'_>> {
    let raw = raw.trim();
    let Some(quote) = raw.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
        return Some(LineValue { text: unquoted_value(raw), quoted: false, more: false });
    };
    let (text, rest) = raw.get(1..)?.split_once(quote)?;
    Some(LineValue { text, quoted: true, more: has_more(rest) })
}

/// The engine name that the value `value` of a `#targetengine` line gives, or of an `#engine` line
/// with `identifier`, or what is wrong with it.
fn engine_name(value: &LineValue<'_>, identifier: bool) -> Result<String, &'static str> {
    let name = value.text;
    if value.more {
        return Err("takes one name");
    }
    if name.is_empty() {
        return Err("needs a name");
    }
    if value.quoted && name.chars().any(char::is_control) {
        return Err("needs a name without control characters");
    }
    if !value.quoted && !identifier {
        let first_ok = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
        if !first_ok || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err("needs a name of letters, digits and _, or a quoted name");
        }
    }
    if name.len() > MAX_ENGINE_NAME_BYTES {
        return Err("needs a name of at most 64 bytes");
    }
    if identifier && !is_identifier_name(name) {
        return Err("needs a name of letters, digits, _ and $ that does not start with a digit");
    }
    Ok(name.to_string())
}

/// A file being run: its name for people and the folder its relative paths start from (none for a
/// script given as text).
struct Frame {
    shown: Arc<str>,
    dir: Option<PathBuf>,
}

/// The files of one run: its scope, the `#includepath` list, what it has read and the files open
/// now, innermost last.
pub struct Files {
    scope: ScriptScope,
    jsinclude: Vec<PathBuf>,
    include_path: Vec<String>,
    files: usize,
    bytes: usize,
    probes: usize,
    /// The real paths of the files open now, for cycles.
    chain: Vec<PathBuf>,
    /// How many of them are below the script.
    levels: usize,
    /// The files `$.evalFile` is running, the script first.
    frames: Vec<Frame>,
    /// The run reads ECMAScript 2015 ([`es2015_script`]): its files are parsed that way.
    es2015: bool,
    /// The modules a module run has read, by key ([`module_key`]): the names of the folders each
    /// is in, below the script's folder.
    module_dirs: HashMap<String, Vec<String>>,
    /// The key of each module path read, below the script's folder.
    module_paths: HashMap<String, String>,
    /// The key [`Files::module_entry`] gave the script, in a module run.
    entry_key: Option<String>,
}

/// The language a run reads: ECMAScript 2015 and async functions with `es2015`
/// ([`es2015_script`]), and otherwise ECMAScript 5.1 with the ExtendScript extensions, `const`
/// statements ([`Options::var_constants`]) among them. Both read E4X and the statements that share
/// names between script engines ([`Options::engine_statements`]). The other options are the default
/// ones.
pub fn run_options(es2015: bool) -> Options {
    Options { es2015, es2017: es2015, e4x: true, var_constants: true, engine_statements: true, ..Options::default() }
}

/// A script at `path` runs with [`vectorcraft_js::Options::es2015`] and
/// [`vectorcraft_js::Options::es2017`] when its file name ends in `.js` or `.mjs` (in any letter
/// case); a `.jsx` script, any other file and a script given as text run as ECMAScript 5.1 with
/// the ExtendScript extensions.
pub fn es2015_script(path: Option<&str>) -> bool {
    path.and_then(|p| Path::new(p).extension()).is_some_and(|e| e.eq_ignore_ascii_case("js") || e.eq_ignore_ascii_case("mjs"))
}

/// A script at `path` runs as a module when its file name ends in `.mjs` (in any letter case).
pub fn module_script(path: Option<&str>) -> bool {
    path.and_then(|p| Path::new(p).extension()).is_some_and(|e| e.eq_ignore_ascii_case("mjs"))
}

/// What names the file at the real path `real` among a run's modules: on Unix its device and file
/// number, so two paths to one file give one module; elsewhere its real path, which on Windows
/// spells each name in the letter case the folder stores it in, so two spellings of one file in a
/// folder that ignores case give one module and two files in a folder that does not stay two.
fn module_key(real: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(m) = std::fs::metadata(real) {
            return format!("{}:{}", m.dev(), m.ino());
        }
    }
    display(real).to_string()
}

/// The names of the folders from `root` down to `dir`, both real paths, or `None` when `dir` is
/// not `root` or below it, or has a name that is not Unicode.
fn names_below(root: &Path, dir: &Path) -> Option<Vec<String>> {
    dir.strip_prefix(root).ok()?.components().map(|c| c.as_os_str().to_str().map(str::to_string)).collect()
}

/// The names of a module specifier's path: one that starts with `./` or `../`, uses `/` between
/// names and names a `.mjs` or `.js` file. A specifier in any other form is a syntax error.
fn specifier_names(specifier: &str) -> Result<Vec<&str>, LoadError> {
    let wrong = |why: &str| Err(LoadError::Syntax(format!("module specifier '{specifier}' {why}")));
    if !(specifier.starts_with("./") || specifier.starts_with("../")) {
        return wrong("must start with './' or '../'");
    }
    if specifier.chars().any(|c| matches!(c, '\\' | ':' | '\0') || c.is_control()) {
        return wrong("must not contain \\, : or control characters");
    }
    let names: Vec<&str> = specifier.split('/').collect();
    let file = names.last().copied().unwrap_or_default();
    let ext = Path::new(file).extension().and_then(|e| e.to_str()).unwrap_or_default();
    if !(ext.eq_ignore_ascii_case("mjs") || ext.eq_ignore_ascii_case("js")) {
        return wrong("must name a .mjs or .js file");
    }
    Ok(names)
}

/// The output being built: its UTF-16 text, the line it is on, the units since that line began,
/// whether its last unit is a carriage return, and what the last `#strict` line so far set.
struct Out {
    units: Vec<u16>,
    line: u32,
    column: u32,
    after_cr: bool,
    map: SourceMap,
    strict: Option<bool>,
}

impl Out {
    fn emit(&mut self, text: &[u16]) {
        for &u in text {
            match u {
                0x0A if self.after_cr => self.column = 0,
                0x0A | 0x0D | 0x2028 | 0x2029 => {
                    self.line = self.line.saturating_add(1);
                    self.column = 0;
                }
                _ => self.column = self.column.saturating_add(1),
            }
            self.after_cr = u == 0x0D;
        }
        self.units.extend_from_slice(text);
    }

    /// The lines from here on come from file `file`, from its line `line`.
    fn begin(&mut self, file: usize, line: u32) {
        self.map.segments.push(Segment { out_line: self.line, file, line, shift: self.column });
    }

    /// Ends the line the output is on, unless it has just ended.
    fn end_line(&mut self) {
        if self.after_cr || !matches!(self.units.last(), Some(0x0A | 0x2028 | 0x2029)) {
            self.emit(&[0x0A]);
        }
    }
}

/// A file's text read as a script: a byte order mark is left out, and compiled scripts and bytes
/// that are not UTF-8 are refused.
fn decode(bytes: &[u8], value: &str) -> Result<String, String> {
    if bytes.starts_with(b"@JSXBIN@") {
        return Err(format!("script file is compiled: {value}"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| format!("script file is not UTF-8 text: {value}"))?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(text).to_string())
}

/// The folder the file at `path` is in, without Windows' `\\?\` prefix: under that prefix `..` and
/// `/` in the names joined to it would be read as plain characters.
fn folder_of(path: &Path) -> Option<PathBuf> {
    path.parent().map(|p| crate::paths::plain(p.to_path_buf()))
}

/// Does the path `p` have a `..` name, with `/` or `\` between names?
fn has_parent(p: &str) -> bool {
    p.split(['/', '\\']).any(|name| name == "..")
}

/// The paths `value` can name in a `File`'s URI notation, as `File.parent` and `File.fullName` give
/// them, other than `value` as written: on a platform that reads drive letters (`windows`), `/c/…`
/// is the drive path `C:/…`, and on every platform `%20` and the other escapes are decoded. Only a
/// path that starts with one `/` has them; `$.evalFile` tries them after the string `value` as
/// written misses. A `//host/share` path, and a form with a `..` name, is left out.
pub fn uri_forms(value: &str, windows: bool) -> Vec<String> {
    if !value.starts_with('/') || value.starts_with("//") {
        return Vec::new();
    }
    let drive = value.strip_prefix('/').filter(|_| windows && !value.starts_with("//")).and_then(|rest| {
        let (first, after) = rest.split_once('/').unwrap_or((rest, ""));
        let letter = first.as_bytes();
        (letter.len() == 1 && letter[0].is_ascii_alphabetic()).then(|| format!("{}:/{after}", letter[0].to_ascii_uppercase() as char))
    });
    let mut forms = Vec::new();
    for form in drive.iter().map(String::as_str).chain(drive.is_none().then_some(value)) {
        let decoded = crate::files::decode(form);
        for f in [decoded.as_str(), form] {
            if f != value && !has_parent(f) && !(windows && f.replace('\\', "/").starts_with("//")) && !forms.iter().any(|g| g == f) {
                forms.push(f.to_string());
            }
        }
    }
    forms
}

/// What a script gave a path in, which says where [`Files::open`] looks when no file is at the path
/// as written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathFrom {
    /// An `#include` line: in the `#includepath` and `JSINCLUDE` folders.
    IncludeLine,
    /// A string given to `$.evalFile`: at the forms of a path in URI notation ([`uri_forms`]).
    Text,
    /// A `File` given to `$.evalFile`: nowhere, since its path has the platform's form already.
    File,
}

/// A real path as people read it.
fn display(path: &Path) -> Arc<str> {
    Arc::from(crate::paths::plain(path.to_path_buf()).to_string_lossy().as_ref())
}

impl Files {
    /// The files of a run of the script at `path` (`None` for a script given as text), with the
    /// `JSINCLUDE` folders `jsinclude`. `checked` is the script's real path when the read of its text
    /// found it, which the run's folder then comes from; without it, `path` is looked up.
    pub fn new(path: Option<&str>, checked: Option<PathBuf>, jsinclude: Vec<PathBuf>) -> Self {
        let scope_of_checked = checked.as_deref().and_then(Path::parent).map(|d| ScriptScope::of_real_folder(d.to_path_buf()));
        let real = checked.or_else(|| path.and_then(|p| std::fs::canonicalize(p).ok()));
        let dir = real.as_deref().and_then(folder_of);
        Self {
            scope: scope_of_checked.or_else(|| dir.as_deref().map(ScriptScope::of_folder)).unwrap_or_default(),
            jsinclude,
            include_path: Vec::new(),
            files: 0,
            bytes: 0,
            probes: 0,
            chain: real.into_iter().collect(),
            levels: 0,
            frames: vec![Frame { shown: Arc::from(path.unwrap_or_default()), dir }],
            es2015: es2015_script(path),
            module_dirs: HashMap::new(),
            module_paths: HashMap::new(),
            entry_key: None,
        }
    }

    /// Makes the run's files read ECMAScript 2015, as a module run given as text does.
    pub fn read_es2015(&mut self) {
        self.es2015 = true;
    }

    /// The module `text`, the script's own, as a source of one file. → its key and the source.
    pub fn module_entry(&mut self, text: &str) -> Result<(String, Expanded), Failure> {
        self.bytes = self.bytes.saturating_add(text.len());
        let shown = self.frames.first().map(|f| f.shown.clone()).unwrap_or_else(|| Arc::from(""));
        let key = self.chain.first().map(|real| module_key(real)).unwrap_or_default();
        self.module_dirs.insert(key.clone(), Vec::new());
        self.entry_key = Some(key.clone());
        let map = SourceMap { files: vec![shown], segments: vec![Segment { out_line: 1, file: 0, line: 1, shift: 0 }] };
        Ok((key, Expanded { source: text.to_string(), map, name: None, strict: None, engine: None }))
    }

    /// The module `specifier` names for the module `referrer` (a key [`Files::module_entry`] or
    /// this function gave). → the module's key, with its text and source map the first time the
    /// run reads it.
    pub fn module(&mut self, referrer: &str, specifier: &str) -> Result<(String, Option<(String, SourceMap)>), LoadError> {
        let names = specifier_names(specifier)?;
        let mut path = self.module_dirs.get(referrer).cloned().ok_or_else(|| LoadError::Other(format!("module not found: '{referrer}'")))?;
        for name in names {
            match name {
                "" | "." => {}
                ".." => {
                    if path.pop().is_none() {
                        return Err(LoadError::Other(format!("module path leads out of the script's folder: '{specifier}'")));
                    }
                }
                name => path.push(name.to_string()),
            }
        }
        let relative = path.join("/");
        if let Some(key) = self.module_paths.get(&relative) {
            return Ok((key.clone(), None));
        }
        let root =
            self.frames.first().and_then(|f| f.dir.clone()).ok_or_else(|| LoadError::Other(format!("script file read refused: {specifier}")))?;
        self.probes += 1;
        if self.probes > MAX_PROBES {
            return Err(LoadError::Range(format!("module search limit ({MAX_PROBES} paths) reached")));
        }
        let candidate = path.iter().fold(root.clone(), |p, name| p.join(name));
        // Another path to a module already read gives that module: the file is not read again, and
        // its text is not counted again.
        let loaded = &self.module_dirs;
        let read = self.scope.read_unless(&candidate, crate::MAX_SOURCE_BYTES, |real| loaded.contains_key(&module_key(real)));
        let (real, bytes) = match read {
            Ok(found) => found,
            Err(ScriptRead::Missing) => return Err(LoadError::Other(format!("module file not found: {specifier}"))),
            Err(ScriptRead::Refused) => return Err(LoadError::Other(format!("script file read refused: {specifier}"))),
            Err(ScriptRead::TooLarge) => return Err(LoadError::Range(format!("script file is too large: {specifier}"))),
            Err(ScriptRead::Failed(e)) => return Err(LoadError::Other(format!("cannot read script file {specifier}: {e}"))),
        };
        let key = module_key(&real);
        let Some(bytes) = bytes else {
            self.module_paths.insert(relative, key.clone());
            return Ok((key, None));
        };
        if self.bytes.saturating_add(bytes.len()) > MAX_TOTAL_BYTES {
            return Err(LoadError::Range("script source limit reached (32 MiB)".to_string()));
        }
        if self.files >= MAX_FILES {
            return Err(LoadError::Range(format!("module file limit ({MAX_FILES}) reached")));
        }
        let text = decode(&bytes, specifier).map_err(LoadError::Other)?;
        self.bytes += bytes.len();
        self.files += 1;
        self.module_paths.insert(relative, key.clone());
        // The module's relative imports start from the folder the file is in, whichever path to it
        // was read first; the path as written stands in when that folder is not below the script's.
        path.pop();
        let dir = folder_of(&real).and_then(|d| names_below(&root, &d)).unwrap_or(path);
        self.module_dirs.insert(key.clone(), dir);
        let map = SourceMap { files: vec![display(&real)], segments: vec![Segment { out_line: 1, file: 0, line: 1, shift: 0 }] };
        Ok((key, Some((text, map))))
    }

    /// The options a file of this run is parsed with, preprocessor lines aside.
    pub fn options(&self) -> Options {
        Options { max_source_units: MAX_TOTAL_BYTES, ..run_options(self.es2015) }
    }

    /// The `JSINCLUDE` folders of this process: absolute folders separated by `;`.
    pub fn jsinclude_env() -> Vec<PathBuf> {
        #[cfg(any(test, feature = "test-access"))]
        if let Some(list) = super::TEST_JSINCLUDE.with(|t| t.borrow().clone()) {
            return list;
        }
        std::env::var("JSINCLUDE").map(|v| v.split(';').map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from).collect()).unwrap_or_default()
    }

    /// The file being run now: the script, or the file `$.evalFile` is running (empty for a script
    /// given as text). `$.fileName` gives it to code that `eval` or `Function` compiled.
    pub fn file_name(&self) -> String {
        self.frames.last().map(|f| f.shown.to_string()).unwrap_or_default()
    }

    /// The `#includepath` list, as `$.includePath` gives it.
    pub fn include_path(&self) -> String {
        self.include_path.join(";")
    }

    /// The folders the run's own files are read from.
    pub fn scope(&self) -> &ScriptScope {
        &self.scope
    }

    /// The script's own text, `text`, with its preprocessor lines read.
    pub fn expand_script(&mut self, text: &str) -> Result<Expanded, Failure> {
        self.bytes = self.bytes.saturating_add(text.len());
        let shown = self.frames.first().map(|f| f.shown.clone()).unwrap_or_else(|| Arc::from(""));
        let dir = self.frames.first().and_then(|f| f.dir.clone());
        self.expand(shown, dir, text, true)
    }

    /// The folder of the module `key` ([`Files::module`] gave it), from the script's folder.
    pub fn module_dir(&self, key: &str) -> Option<PathBuf> {
        let names = self.module_dirs.get(key)?;
        let root = self.frames.first().and_then(|f| f.dir.clone())?;
        Some(names.iter().fold(root, |p, name| p.join(name)))
    }

    /// The script's folder when the run is a module run ([`Files::module_entry`] read the script),
    /// or `None` for a script run.
    pub fn entry_module_dir(&self) -> Option<PathBuf> {
        self.module_dir(self.entry_key.as_deref()?)
    }

    /// The file `path`, given `from` a string or a `File`, names for `$.evalFile`, relative to the
    /// file being run now, or to the folder `module_dir` when a module's code calls it, read and with
    /// its preprocessor lines read. It becomes the file being run until [`Files::end_eval`].
    pub fn eval_file(&mut self, path: &str, from: PathFrom, module_dir: Option<PathBuf>) -> Result<Expanded, Failure> {
        let current = self.frames.last().map(|f| f.shown.clone()).unwrap_or_else(|| Arc::from(""));
        let fail = |kind, message: String| Failure { kind, message, index: 0, file: current.clone(), line: 0, column: 0 };
        let dir = module_dir.or_else(|| self.frames.last().and_then(|f| f.dir.clone()));
        let (real, bytes) = self.open(path, dir.as_deref(), from).map_err(|(kind, message)| fail(kind, message))?;
        let text = self.admit(&real, bytes, path).map_err(|(kind, message)| fail(kind, message))?;
        let shown = display(&real);
        self.chain.push(real.clone());
        self.levels += 1;
        self.frames.push(Frame { shown: shown.clone(), dir: folder_of(&real) });
        let r = self.expand(shown, folder_of(&real), &text, false);
        if r.is_err() {
            self.end_eval();
        }
        r
    }

    /// The file `$.evalFile` ran has ended.
    pub fn end_eval(&mut self) {
        if self.frames.len() > 1 {
            self.frames.pop();
            self.chain.pop();
            self.levels = self.levels.saturating_sub(1);
        }
    }

    /// Checks a file read at `real` against the run's limits and the files open now, and decodes
    /// it. `value` is the path as the script wrote it.
    fn admit(&mut self, real: &Path, bytes: Vec<u8>, value: &str) -> Result<String, (FailKind, String)> {
        if self.chain.iter().any(|p| p == real) {
            return Err((FailKind::Error, format!("include cycle: {value}")));
        }
        if self.levels >= MAX_DEPTH {
            return Err((FailKind::Limit, format!("include depth limit ({MAX_DEPTH}) reached")));
        }
        if self.files >= MAX_FILES {
            return Err((FailKind::Limit, format!("include file limit ({MAX_FILES}) reached")));
        }
        if self.bytes.saturating_add(bytes.len()) > MAX_TOTAL_BYTES {
            return Err((FailKind::Limit, "script source limit reached (32 MiB)".to_string()));
        }
        self.files += 1;
        self.bytes += bytes.len();
        decode(&bytes, value).map_err(|m| (FailKind::Error, m))
    }

    /// Finds and reads the file `value` names, from the file in folder `dir`, and then where `from`
    /// says.
    fn open(&mut self, value: &str, dir: Option<&Path>, from: PathFrom) -> Result<(PathBuf, Vec<u8>), (FailKind, String)> {
        let path = Path::new(value);
        let refused = || (FailKind::Error, format!("script file read refused: {value}"));
        // A script given as text has no folder, and so no file it may read.
        let Some(dir) = dir.filter(|_| !has_parent(value)) else { return Err(refused()) };
        // Each candidate, and whether the scope's refusal passes it over. The path as written comes
        // first. For a string given to `$.evalFile` only, when that path misses, fails or is
        // refused, the forms of a path in URI notation are tried, and when none of them is read
        // either, the error of the path as written stands.
        let forms = if from == PathFrom::Text { uri_forms(value, cfg!(windows)) } else { Vec::new() };
        let has_forms = !forms.is_empty();
        let mut literal_error = None;
        let mut candidates: Vec<(Option<PathBuf>, bool)> = vec![(Some(dir.join(path)), has_forms)];
        candidates.extend(forms.into_iter().map(|f| (Some(dir.join(f)), true)));
        if from == PathFrom::IncludeLine && !path.is_absolute() {
            candidates.extend(self.include_path.iter().map(|p| ((!has_parent(p)).then(|| dir.join(p).join(path)), false)));
            candidates.extend(self.jsinclude.iter().filter(|p| p.is_absolute()).map(|p| (Some(p.join(path)), true)));
        }
        for (i, (candidate, passed_over_when_refused)) in candidates.into_iter().enumerate() {
            let Some(candidate) = candidate else { return Err(refused()) };
            self.probes += 1;
            if self.probes > MAX_PROBES {
                return Err((FailKind::Limit, format!("include search limit ({MAX_PROBES} paths) reached")));
            }
            match self.scope.read(&candidate, crate::MAX_SOURCE_BYTES) {
                Ok(found) => return Ok(found),
                Err(ScriptRead::Missing) => {}
                Err(ScriptRead::Refused) if passed_over_when_refused => {
                    if i == 0 {
                        literal_error = Some(refused());
                    }
                }
                Err(ScriptRead::Refused) => return Err(refused()),
                Err(ScriptRead::TooLarge) => return Err((FailKind::Limit, format!("script file is too large: {value}"))),
                // A path form that can't be read leaves the next one to try. When none of them is read,
                // the error of the path as written stands, else the first one met.
                Err(ScriptRead::Failed(e)) if has_forms && passed_over_when_refused => {
                    literal_error.get_or_insert((FailKind::Error, format!("cannot read script file {value}: {e}")));
                }
                Err(ScriptRead::Failed(e)) => return Err((FailKind::Error, format!("cannot read script file {value}: {e}"))),
            }
        }
        if let Some(error) = literal_error {
            return Err(error);
        }
        Err((FailKind::Error, format!("include file not found: {value}")))
    }

    /// `text`, the file `shown` in folder `dir`, with its preprocessor lines read. With `script`,
    /// its `#script` line names the run.
    fn expand(&mut self, shown: Arc<str>, dir: Option<PathBuf>, text: &str, script: bool) -> Result<Expanded, Failure> {
        let mut out = Out { units: Vec::with_capacity(text.len()), line: 1, column: 0, after_cr: false, map: SourceMap::default(), strict: None };
        let mut named = Named::default();
        self.file(&mut out, shown, dir.as_deref(), text, script, &mut named)?;
        let source = String::from_utf16(&out.units).map_err(|_| Failure {
            kind: FailKind::Syntax,
            message: "the script is not valid text".into(),
            index: 0,
            file: out.map.files.first().cloned().unwrap_or_else(|| Arc::from("")),
            line: 0,
            column: 0,
        })?;
        Ok(Expanded { source, map: out.map, name: named.name, strict: out.strict, engine: named.engine })
    }

    /// Adds file `shown` (in folder `dir`, with text `text`) to `out`, its included files in place
    /// of their lines.
    fn file(&mut self, out: &mut Out, shown: Arc<str>, dir: Option<&Path>, text: &str, script: bool, named: &mut Named) -> Result<(), Failure> {
        let index = out.map.files.len();
        out.map.files.push(shown.clone());
        let units: Vec<u16> = text.encode_utf16().collect();
        out.begin(index, 1);
        // A source with neither `#` nor `@` has no preprocessor line.
        if !units.iter().any(|&u| u == u16::from(b'#') || u == u16::from(b'@')) {
            out.emit(&units);
            return Ok(());
        }
        let fail = |kind, message: String, line, column| Failure { kind, message, index, file: shown.clone(), line, column };
        let options = Options { preprocessor_lines: true, ..self.options() };
        let program = vectorcraft_js::parse_utf16(&units, &options).map_err(|e| fail(FailKind::Syntax, e.message, e.line, e.column))?;
        let mut cursor = 0usize;
        for d in &program.directives {
            let (start, end) = (d.span.start as usize, d.span.end as usize);
            let line_start =
                units.get(..start).and_then(|u| u.iter().rposition(|&c| matches!(c, 0x0A | 0x0D | 0x2028 | 0x2029))).map_or(0, |i| i + 1);
            let column = u32::try_from(start - line_start + 1).unwrap_or(u32::MAX);
            let at = |kind, message: String| fail(kind, message, d.line, column);
            let before = units.get(cursor..start).unwrap_or_default();
            if !named.code_seen && !only_blanks_and_comments(before) {
                named.code_seen = true;
            }
            out.emit(before);
            cursor = end;
            let label = format!("{}{}", d.form, d.name);
            let read = line_value(&d.value).ok_or_else(|| at(FailKind::Syntax, format!("unterminated quote in {label}")))?;
            let value = read.text;
            if value.len() > MAX_VALUE_BYTES {
                return Err(at(FailKind::Syntax, format!("the value of {label} is too long")));
            }
            match d.known {
                Some(DirectiveName::Include) => {
                    if value.is_empty() {
                        return Err(at(FailKind::Syntax, format!("{label} needs a file name")));
                    }
                    named.code_seen = true;
                    let (real, bytes) = self.open(value, dir, PathFrom::IncludeLine).map_err(|(kind, message)| at(kind, message))?;
                    let included = self.admit(&real, bytes, value).map_err(|(kind, message)| at(kind, message))?;
                    self.chain.push(real.clone());
                    self.levels += 1;
                    let r = self.file(out, display(&real), folder_of(&real).as_deref(), &included, false, named);
                    self.chain.pop();
                    self.levels -= 1;
                    r?;
                    out.end_line();
                    out.begin(index, d.line);
                }
                Some(DirectiveName::IncludePath) => {
                    self.include_path = value.split(';').map(str::trim).filter(|p| !p.is_empty()).map(str::to_string).collect();
                }
                Some(DirectiveName::Script) => {
                    if value.is_empty() {
                        return Err(at(FailKind::Syntax, format!("{label} needs a name")));
                    }
                    if script && index == 0 {
                        named.name = Some(value.to_string());
                    }
                }
                Some(DirectiveName::Target) => {
                    if value.is_empty() {
                        return Err(at(FailKind::Syntax, format!("{label} needs a value")));
                    }
                }
                Some(DirectiveName::Strict) => match value.to_ascii_lowercase().as_str() {
                    "off" => out.strict = Some(false),
                    "on" => out.strict = Some(true),
                    _ => return Err(at(FailKind::Syntax, format!("{label} takes on or off"))),
                },
                Some(directive @ (DirectiveName::TargetEngine | DirectiveName::Engine)) => {
                    if !script || index > 0 {
                        return Err(at(FailKind::Syntax, format!("{label} may only be in the script itself, not in a file it runs")));
                    }
                    if named.engine.is_some() {
                        let message = if named.engine_line == Some(directive) {
                            format!("the script has more than one {label} line")
                        } else {
                            format!("{label} names the script's engine, which an earlier line has named")
                        };
                        return Err(at(FailKind::Syntax, message));
                    }
                    if named.code_seen {
                        return Err(at(FailKind::Syntax, format!("{label} must come before the script's code and #include lines")));
                    }
                    let engine =
                        engine_name(&read, directive == DirectiveName::Engine).map_err(|why| at(FailKind::Syntax, format!("{label} {why}")))?;
                    named.engine = Some((engine, d.line, column));
                    named.engine_line = Some(directive);
                }
                None => return Err(at(FailKind::Syntax, format!("unknown script directive: {label}"))),
            }
        }
        out.emit(units.get(cursor..).unwrap_or_default());
        Ok(())
    }
}
