//! Save for Web's output settings ([`OutputSettings`]): how the HTML page is written, the names and the folder of the
//! files beside it, and the page's background.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vectorcraft_doc::{CellAlign, CellVAlign, Document, NodeKind, SliceKind};

use super::{Cell, WebSettings, hex};
use crate::cmd::fileio::imagemap::attr;
use crate::cmd::fileio::{self, FileNameParts, fold, render_file_name, safe_file_name};
use crate::cmd::unique_name_from;
use crate::cmd::variablecmds::percent_decoded;

/// The case of the tags or the attribute names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HtmlCase {
    #[default]
    Lower,
    Upper,
}

/// What each level of nested tags is indented by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Indent {
    #[default]
    None,
    Tab,
    Spaces2,
    Spaces4,
    Spaces8,
}

impl Indent {
    fn text(self) -> &'static str {
        match self {
            Indent::None => "",
            Indent::Tab => "\t",
            Indent::Spaces2 => "  ",
            Indent::Spaces4 => "    ",
            Indent::Spaces8 => "        ",
        }
    }
}

/// The page's line endings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LineEndings {
    #[default]
    Lf,
    Crlf,
    Cr,
}

/// The page's character encoding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageEncoding {
    #[default]
    Utf8,
    /// ISO 8859-1; the characters it has no byte for are numeric references.
    Latin1,
}

impl PageEncoding {
    fn charset(self) -> &'static str {
        match self {
            PageEncoding::Utf8 => "utf-8",
            PageEncoding::Latin1 => "iso-8859-1",
        }
    }
}

/// How the page's CSS places the slices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SlicePositions {
    /// In each cell's `style` attribute.
    #[default]
    Inline,
    /// In the style sheet, by the cell's `id`.
    Id,
    /// In the style sheet, by the cell's `class`.
    Class,
}

/// How the page shows the art.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageView {
    /// The image, or the slices, over the page's background.
    #[default]
    Image,
    /// The whole image is the page's repeated background.
    Background,
}

/// The output settings: `outputSettings` of Save for Web's settings. The defaults write the page as it is written
/// without them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OutputSettings {
    /// XHTML 1.0 Transitional: lowercase, quoted, every tag closed and every image with an `alt`, whatever the fields
    /// for those say.
    pub xhtml: bool,
    pub tag_case: HtmlCase,
    pub attribute_case: HtmlCase,
    pub indent: Indent,
    pub line_endings: LineEndings,
    pub encoding: PageEncoding,
    /// Comments mark where the exported image or slices start and end.
    pub comments: bool,
    /// An image without alternative text gets an empty `alt`.
    pub always_alt: bool,
    /// Quote every attribute value; off, only the ones that need it.
    pub always_quote: bool,
    /// The body has no margins.
    pub zero_margins: bool,
    pub positions: SlicePositions,
    /// The name pattern of slices without a name of their own; empty: `<document>_<number>`.
    pub slice_name: String,
    /// The name pattern of the slice images and the image beside a page; empty: the slice's name, or the page's.
    pub file_name: String,
    /// The folder of those images, beside the page; empty: the page's own folder.
    pub images_folder: String,
    pub page_view: PageView,
    /// An image repeated behind the art: a file, or a URL. Not used while the art is the background.
    pub background_image: String,
    /// Copy a background file into the images folder; off, the page refers to it where it is.
    pub copy_background: bool,
    /// `none`, `matte`, `white`, `black` or `#rrggbb`.
    pub background_color: String,
}

impl Default for OutputSettings {
    fn default() -> Self {
        Self {
            xhtml: false,
            tag_case: HtmlCase::Lower,
            attribute_case: HtmlCase::Lower,
            indent: Indent::None,
            line_endings: LineEndings::Lf,
            encoding: PageEncoding::Utf8,
            comments: false,
            always_alt: true,
            always_quote: true,
            zero_margins: true,
            positions: SlicePositions::Inline,
            slice_name: String::new(),
            file_name: String::new(),
            images_folder: "images".into(),
            page_view: PageView::Image,
            background_image: String::new(),
            copy_background: true,
            background_color: "none".into(),
        }
    }
}

/// The most characters a name pattern or a folder name holds.
const MAX_NAME: usize = 100;
/// The most bytes a pattern's tokens make a file name take: file systems hold 255, with the extension and the number of
/// a name that is there twice.
const MAX_RENDERED: usize = 200;
/// The most bytes the images folder's name takes: file systems hold 255.
const MAX_FOLDER: usize = 255;
/// The largest background file copied, in bytes.
const MAX_BACKGROUND: usize = 64 * 1024 * 1024;
/// The extensions of the background files a browser shows.
pub const BACKGROUND_TYPES: [&str; 8] = ["gif", "jpg", "jpeg", "png", "svg", "webp", "avif", "bmp"];

impl OutputSettings {
    /// `over` (an object) with the keys it leaves out taken from `base` (these settings as JSON). A key these settings
    /// do not have is refused.
    pub(super) fn overlay(base: &Value, over: &Value) -> Result<Value, String> {
        let (Some(base), Some(over)) = (base.as_object(), over.as_object()) else {
            return Err("outputSettings must be an object".into());
        };
        let mut all = base.clone();
        for (key, value) in over {
            let slot = all.get_mut(key).ok_or_else(|| format!("outputSettings has no `{key}`"))?;
            *slot = value.clone();
        }
        Ok(Value::Object(all))
    }

    /// Refuse names, a folder, a color and a background file that no export can use.
    pub(super) fn check(&self) -> Result<(), String> {
        for (key, text) in [("sliceName", &self.slice_name), ("fileName", &self.file_name), ("imagesFolder", &self.images_folder)] {
            if text.chars().count() > MAX_NAME {
                return Err(format!("outputSettings.{key}: at most {MAX_NAME} characters"));
            }
        }
        if self.images_folder.len() > MAX_FOLDER {
            return Err(format!("outputSettings.imagesFolder: at most {MAX_FOLDER} bytes"));
        }
        if safe_file_name(&self.images_folder) != self.images_folder {
            return Err(format!("outputSettings.imagesFolder `{}`: one folder name, or empty for the page's own folder", self.images_folder));
        }
        self.color([0; 3])?;
        if let Some(path) = self.copied_background() {
            let shown = shown_name(path, None);
            if background_type(path).is_none() {
                return Err(format!("outputSettings.backgroundImage `{shown}`: a {} file, or a URL", BACKGROUND_TYPES.join(", ")));
            }
            // A page reads a relative path from its own folder, a copy from the app's. `C:tile.png` is relative too.
            if !is_whole(path) || (has_drive(path) && !path[2..].starts_with(['/', '\\'])) {
                return Err(format!("outputSettings.backgroundImage `{shown}`: give the whole path of a file to copy, or turn copyBackground off"));
            }
        }
        Ok(())
    }

    /// The page's background color, with `matte` for [`Self::background_color`]'s `matte`.
    fn color(&self, matte: [u8; 3]) -> Result<Option<[u8; 3]>, String> {
        if self.background_color == "matte" {
            return Ok(Some(matte));
        }
        fileio::background(&json!(self.background_color)).map_err(|_| {
            format!("outputSettings.backgroundColor `{}`: none, matte, white, black or a color such as \"#ff8800\"", self.background_color)
        })
    }

    /// The background image behind the art, when there is one.
    fn background(&self) -> Option<&str> {
        Some(self.background_image.trim()).filter(|b| !b.is_empty() && self.page_view == PageView::Image)
    }

    /// The background file an export copies beside the page. The web build reads no files: its page refers to the image.
    fn copied_background(&self) -> Option<&str> {
        self.background().filter(|b| self.copy_background && cfg!(not(target_arch = "wasm32")) && !is_url(b))
    }

    /// Refuse to keep a background file that the request being served may not see, when its settings `keys` give one: a
    /// later export by the person at the keyboard would read it.
    pub(super) fn check_kept(&self, keys: &Value) -> Result<(), String> {
        if keys.pointer("/outputSettings/backgroundImage").is_some() && background_hidden(&self.background_image) {
            return Err(format!("outputSettings.backgroundImage `{}`: outside the read roots", shown_name(&self.background_image, None)));
        }
        Ok(())
    }

    /// Refuse an HTML export to `path` (`None`: not chosen yet) whose background file the request being served may not
    /// see, as `document.exportForWeb` does.
    pub fn check_page_background(&self, path: Option<&str>) -> Result<(), String> {
        self.check_reference(path.map(fileio::folder_of))
    }

    /// Whether the page refers to its background image by a path from the page's own folder.
    pub fn background_beside_page(&self) -> bool {
        self.copied_background().is_none() && self.background().is_some_and(|image| matches!(place(image), Place::Beside(_)))
    }

    /// The background file an export copies, read: its file name and its bytes.
    pub(super) fn read_background(&self) -> crate::Result<Option<(String, Vec<u8>)>> {
        let Some(path) = self.copied_background() else { return Ok(None) };
        let shown = shown_name(path, None);
        let bytes = fileio::read_file_head(path, MAX_BACKGROUND + 1).map_err(|e| fileio::naming_as(e, path, &shown))?;
        if bytes.len() > MAX_BACKGROUND {
            return Err(crate::EngineError::Other(format!("{shown}: a background image is at most {} MB", MAX_BACKGROUND / (1024 * 1024))));
        }
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        Ok(Some((name.to_string(), bytes)))
    }

    /// Refuse a page in the folder `dir` (`None`: the files are not written) that would name a background file the request
    /// being served may not see ([`hidden`]), or an export that would copy one. A copy reads one file, and the page names
    /// the copy.
    pub(super) fn check_reference(&self, dir: Option<&str>) -> Result<(), String> {
        let refused = |image: &&str| if self.copied_background().is_some() { unseen(image) } else { hidden(image, dir) };
        match self.background().filter(refused) {
            Some(image) => Err(format!("outputSettings.backgroundImage `{}`: outside the read roots", shown_name(image, dir))),
            None => Ok(()),
        }
    }

    /// Refuse an export into the folder `dir` whose page or images (`targets`, the background's copy last) would replace
    /// the background file, given by path or by a `file:` URL. The copy itself may be that file.
    pub(super) fn keep_background(&self, dir: &str, targets: &[String]) -> Result<(), String> {
        let files = match self.copied_background() {
            Some(path) => vec![path.to_string()],
            None => self.background().map(|image| place(image).files(dir)).unwrap_or_default(),
        };
        let sources: Vec<PathBuf> = files.iter().filter_map(|file| std::fs::canonicalize(file).ok()).collect();
        if sources.is_empty() {
            return Ok(());
        }
        let images = targets.split_last().filter(|_| self.copied_background().is_some()).map_or(targets, |(_, images)| images);
        match images.iter().find(|target| std::fs::canonicalize(target).is_ok_and(|target| sources.contains(&target))) {
            Some(target) => Err(format!("{target} is the background image: name the exported images or their folder another way")),
            None => Ok(()),
        }
    }

    /// Leave out a background file the request being served may not see.
    pub(super) fn leave_out_unreadable_background(&mut self) {
        if hidden(&self.background_image, None) {
            self.background_image.clear();
        }
    }

    /// Refuse a cell's own HTML with characters the page's encoding has no byte for in a script, a style sheet or another
    /// of the [`RAW_ELEMENTS`], where a numeric reference does not stand for its character.
    pub(super) fn check_html(&self, html: &str) -> Result<(), String> {
        if self.encoding == PageEncoding::Utf8 {
            return Ok(());
        }
        let refuse = |name: &str, text: &str| match text.chars().find(|c| latin1(*c).is_none()) {
            Some(c) => Err(format!("a slice's {name} has `{c}`, which ISO 8859-1 cannot hold: set outputSettings.encoding to utf8")),
            None => Ok(()),
        };
        let html = html.to_ascii_lowercase();
        // How many of each element may be open. Where a tag stands (a comment, an attribute, a text field) is not looked
        // at: one that is none is taken for one, so that none is missed.
        let mut open = [0usize; RAW_ELEMENTS.len()];
        // A `<!--` in a script, after which `<script` and `</script` come in pairs.
        let mut escaped = false;
        for piece in html.split('<').skip(1) {
            let (end, tag) = piece.strip_prefix('/').map_or((false, piece), |tag| (true, tag));
            let name = tag.split(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>')).next().unwrap_or(tag);
            let raw = RAW_ELEMENTS.iter().position(|element| *element == name);
            if end && let Some(i) = raw {
                open[i] = open[i].saturating_sub(1);
            }
            if let Some(i) = open.iter().position(|count| *count > 0) {
                refuse(RAW_ELEMENTS[i], piece)?;
            }
            if !end && let Some(i) = raw {
                // References in the attributes stand for their characters, when the tag's end is sure.
                refuse(name, after_attributes(&tag[name.len()..]).unwrap_or(tag))?;
                if open[i] == 0 || (escaped && name == "script") {
                    open[i] += 1;
                }
            }
            escaped = open[0] > 0 && (escaped || piece.starts_with("!--"));
        }
        // As it is written in SVG and MathML.
        html.split("<![cdata[").skip(1).try_for_each(|text| refuse("CDATA section", text.split("]]>").next().unwrap_or(text)))
    }

    fn quotes(&self) -> bool {
        self.xhtml || self.always_quote
    }
}

/// The elements whose text a browser takes as it is written: a numeric reference in them stands for no character. Scripts
/// come first ([`OutputSettings::check_html`]).
const RAW_ELEMENTS: [&str; 6] = ["script", "style", "xmp", "iframe", "noembed", "noframes"];

/// What follows the tag whose attributes `html` starts with, when it ends in `html`. A `>` in a quoted value does not end
/// the tag.
fn after_attributes(html: &str) -> Option<&str> {
    enum At {
        /// Between attributes. A `=` here starts a name.
        Between,
        /// In a name or after it.
        Name,
        /// After the `=` of a name.
        Value,
        Unquoted,
        Quoted(char),
    }
    let mut state = At::Between;
    for (at, c) in html.char_indices() {
        state = match (state, c) {
            (At::Quoted(quote), c) if c == quote => At::Between,
            (At::Quoted(quote), _) => At::Quoted(quote),
            (_, '>') => return Some(&html[at + 1..]),
            (At::Value, '"' | '\'') => At::Quoted(c),
            (At::Unquoted, c) if c.is_ascii_whitespace() => At::Between,
            (At::Between | At::Name, '/') => At::Between,
            (At::Name, '=') => At::Value,
            (state, c) if c.is_ascii_whitespace() => state,
            (At::Value | At::Unquoted, _) => At::Unquoted,
            (At::Between | At::Name, _) => At::Name,
        };
    }
    None
}

/// Whether `s` is a URL rather than a path of this computer. A single letter before the colon is a drive.
fn is_url(s: &str) -> bool {
    s.starts_with("//")
        || s.split_once(':').is_some_and(|(scheme, _)| {
            scheme.len() > 1
                && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
        })
}

/// Whether `path` starts with a drive.
fn has_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic())
}

/// Whether `path` starts at a root or a drive.
fn is_whole(path: &str) -> bool {
    path.starts_with(['/', '\\']) || has_drive(path)
}

/// Whether `s` is a `file:` URL.
fn is_file_url(s: &str) -> bool {
    s.get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:"))
}

/// The path of this computer that `s` names, a `file:` URL or an address that starts with `//` in a page opened from this
/// computer: one without a host (`///tiles/tile.gif`), with the host `localhost`, or with a drive. `Some(None)` when that
/// cannot be told from its text: a `file:` URL of another host or without a whole path, an escape that is not UTF-8, or an
/// encoded slash, which does not end a name in an address. `None` for any other `s`. As in a browser, the query and the
/// fragment are no part of the path, a backslash separates folders, and `C|` is a drive.
fn local_address(s: &str) -> Option<Option<String>> {
    let file = is_file_url(s);
    if !file && !s.starts_with("//") {
        return None;
    }
    let rest = if file { &s[5..] } else { s };
    let rest = rest.split(['?', '#']).next().unwrap_or(rest).replace('\\', "/");
    let mut path = rest.as_str();
    if let Some(after) = rest.strip_prefix("//") {
        let host = after.split('/').next().unwrap_or_default();
        path = match percent_decoded(host) {
            _ if starts_with_drive(after) => after,
            Some(name) if name.is_empty() || name.eq_ignore_ascii_case("localhost") => &after[host.len()..],
            Some(_) if !file => return None,
            _ => return Some(None),
        };
    }
    let names = path.trim_start_matches('/');
    let encoded = names.to_ascii_lowercase();
    if encoded.contains("%2f") || (cfg!(windows) && encoded.contains("%5c")) {
        return Some(None);
    }
    let drive = starts_with_drive(names);
    if !drive && !path.starts_with('/') {
        return Some(None);
    }
    Some(percent_decoded(names).map(|names| if drive { names.replacen('|', ":", 1) } else { format!("/{names}") }))
}

/// Whether `address` starts with a drive as a browser reads one: `C:` or `C|`.
fn starts_with_drive(address: &str) -> bool {
    matches!(address.as_bytes(), [drive, b':' | b'|', b'/', ..] if drive.is_ascii_alphabetic())
}

/// What a background image names, by its form alone.
enum Place {
    /// A web address.
    Web,
    /// A local address whose file cannot be told ([`local_address`]).
    Elsewhere,
    /// A file, by its whole path or a local address of it.
    File(String),
    /// A file, by its path from the page's folder, with `/` between the folders.
    Beside(String),
}

/// What the background image `image` names.
fn place(image: &str) -> Place {
    let image = image.trim();
    match local_address(image) {
        Some(path) => path.map_or(Place::Elsewhere, Place::File),
        None if is_url(image) => Place::Web,
        None if is_whole(image) => Place::File(image.to_string()),
        None => Place::Beside(image.replace('\\', "/")),
    }
}

impl Place {
    /// The files it may stand for with a page in the folder `dir` (empty: the working folder). A browser takes `.` and
    /// `..` out of an address as text, while the file system follows the links before a `..`: a whole path stands for
    /// both files, and a relative one for the files beside `dir` as written and with its links followed. In an address a `..` after `//`
    /// takes out the empty name between the slashes, not the folder before them ([`address_path`]).
    fn files(&self, dir: &str) -> Vec<String> {
        match self {
            Place::Web | Place::Elsewhere => vec![],
            Place::File(path) => {
                [Some(path.clone()), without_dots(Path::new(path)), without_dots(Path::new(&address_path(path)))].into_iter().flatten().collect()
            }
            Place::Beside(path) => {
                let folders = [Some(PathBuf::from(dir)), written_folder(dir)];
                let paths = [path.clone(), address_path(path)];
                folders.iter().flatten().flat_map(|folder| paths.iter().filter_map(|path| without_dots(&folder.join(path)))).collect()
            }
        }
    }
}

/// `path` with each `..` and the name before it taken out as a browser does in an address, where the empty name between
/// two slashes counts. A `..` with no name before it stays.
fn address_path(path: &str) -> String {
    let path = if cfg!(windows) { path.replace('\\', "/") } else { path.to_string() };
    let root = path.starts_with('/');
    let mut names: Vec<&str> = vec![];
    for name in path.strip_prefix('/').unwrap_or(&path).split('/').filter(|name| *name != ".") {
        if name == ".." && names.last().is_some_and(|last| *last != "..") {
            names.pop();
        } else {
            names.push(name);
        }
    }
    format!("{}{}", if root { "/" } else { "" }, names.join("/"))
}

/// The folder the file system finds for `dir` with its links followed, whether the folder exists yet or not.
fn written_folder(dir: &str) -> Option<PathBuf> {
    crate::file_access::resolve(dir).ok().map(crate::cmd::findfiles::plain)
}

/// `path` made absolute, with its `.` and `..` taken out as text. `None` where there is no file system.
#[cfg(not(target_arch = "wasm32"))]
fn without_dots(path: &Path) -> Option<String> {
    fileio::normalized_absolute_path(path).map(|path| path.to_string_lossy().into_owned())
}

#[cfg(target_arch = "wasm32")]
fn without_dots(_: &Path) -> Option<String> {
    None
}

/// Whether the relative `path` leads out of the folder it starts from.
fn climbs_out(path: &str) -> bool {
    let mut depth = 0usize;
    path.split('/').filter(|part| !matches!(*part, "" | ".")).any(|part| {
        let out = part == ".." && depth == 0;
        depth = if part == ".." { depth.saturating_sub(1) } else { depth + 1 };
        out
    })
}

/// Whether the request being served may not see the background image `image` of a page in the folder `dir` (`None`: no
/// page is written yet). This is the one rule for the settings, the presets, the preferences, the open dialog, an export
/// and the errors:
///
/// - A web address is always seen.
/// - A script's command is held to the files the script may read, as a confined request is to its read roots.
/// - A whole path or a `file:` URL is seen when each file it may stand for is inside the read roots. One of another
///   platform, or of another computer, never is.
/// - A relative path is judged by the file it names from the page's folder. Without a page it is seen as it is written,
///   unless it leads out of the page's folder.
fn hidden(image: &str, dir: Option<&str>) -> bool {
    let confined = crate::file_access::current().is_some() || crate::file_access::in_script_command();
    let place = place(image);
    match (&place, dir) {
        (Place::Web, _) => false,
        (Place::Elsewhere, _) => confined,
        (Place::Beside(path), None) => confined && climbs_out(path),
        (Place::File(_) | Place::Beside(_), _) => {
            let files = place.files(dir.unwrap_or_default());
            if files.is_empty() { confined } else { files.iter().any(|file| unseen(file)) }
        }
    }
}

/// Whether the file `path` is outside the read roots of the request being served, or a path of another platform.
fn unseen(path: &str) -> bool {
    crate::file_access::written_elsewhere(path) || crate::file_access::check_read(path).is_err()
}

/// [`hidden`] for an image in the settings, which belong to no page yet.
pub fn background_hidden(image: &str) -> bool {
    hidden(image, None)
}

/// The background image `image` as an error names it to the request being served: as it is written, or by its file name
/// when it is [`hidden`].
fn shown_name(image: &str, dir: Option<&str>) -> String {
    if !hidden(image, dir) {
        return image.to_string();
    }
    let name = match place(image) {
        Place::File(path) | Place::Beside(path) => path.rsplit(['/', '\\']).next().unwrap_or_default().to_string(),
        Place::Web | Place::Elsewhere => String::new(),
    };
    if dots(&name) || name.contains('\u{FFFD}') { fileio::UNNAMED.to_string() } else { name }
}

/// Empties the background images the request being served may not see in `prefs`, the preferences as JSON: the ones of
/// Save for Web's remembered settings and of its presets.
pub fn leave_out_hidden_backgrounds(prefs: &mut serde_json::Map<String, Value>) {
    let empty = |settings: &mut Value| {
        if let Some(Value::String(image)) = settings.pointer_mut("/outputSettings/backgroundImage")
            && background_hidden(image)
        {
            image.clear();
        }
    };
    if let Some(settings) = prefs.get_mut("webExportSettings") {
        empty(settings);
    }
    let presets = prefs.get_mut("webExportPresets").and_then(Value::as_array_mut);
    presets.into_iter().flatten().filter_map(|preset| preset.get_mut("settings")).for_each(empty);
}

/// The byte of `c` in ISO 8859-1. Browsers read the bytes 0x80 to 0x9F of a page in it as other characters.
fn latin1(c: char) -> Option<u8> {
    u8::try_from(c).ok().filter(|b| !(0x80..0xA0).contains(b))
}

/// The extension of `path`, in lowercase, when a browser shows such files.
fn background_type(path: &str) -> Option<String> {
    let ext = path.rsplit(['/', '\\']).next()?.rsplit_once('.')?.1.to_ascii_lowercase();
    BACKGROUND_TYPES.contains(&ext.as_str()).then_some(ext)
}

/// Gives the images of one export their names, relative to the page.
pub(super) struct Names<'a> {
    o: &'a OutputSettings,
    /// The document's name, for the patterns.
    document: String,
    ext: &'static str,
    /// The date and time the patterns' clock tokens write.
    when: [i64; 6],
    taken: HashSet<String>,
    /// Per base, where the suffix search resumes, so many slices of one name don't each count up from 2.
    next: HashMap<String, usize>,
}

impl<'a> Names<'a> {
    pub(super) fn new(doc: &Document, s: &'a WebSettings, when: [i64; 6]) -> Self {
        Self {
            o: &s.output_settings,
            document: fileio::file_stem(&doc.title),
            ext: s.format.ext(),
            when,
            taken: HashSet::new(),
            next: HashMap::new(),
        }
    }

    /// What `pattern` makes of `name`, the `number`th image, cut to [`MAX_RENDERED`] bytes.
    fn pattern(&self, pattern: &str, name: &str, number: usize) -> String {
        let parts = FileNameParts {
            filename: &self.document,
            name,
            index: number,
            counter: number as u64,
            format: self.ext,
            when: self.when,
            ..FileNameParts::default()
        };
        let mut name = render_file_name(pattern, &parts);
        name.truncate(name.floor_char_boundary(MAX_RENDERED));
        name
    }

    /// `file` in the images folder.
    fn placed(&self, file: &str) -> String {
        if self.o.images_folder.is_empty() { file.to_string() } else { format!("{}/{file}", self.o.images_folder) }
    }

    /// The first of `<base>.<ext>`, `<base> 2.<ext>`… no other file has.
    fn unique(&mut self, base: &str, ext: &str) -> String {
        // A name of a Windows device (`aux`, `NUL`…) gets a `-` after the device name.
        let file = |base: &str| safe_file_name(&format!("{base}.{ext}"));
        let taken = &self.taken;
        let base = unique_name_from(base, &mut self.next, |n| taken.contains(&fold(&file(n))));
        let name = file(&base);
        self.taken.insert(fold(&name));
        self.placed(&name)
    }

    /// The whole image beside the page `stem`.
    pub(super) fn image(&mut self, stem: &str) -> String {
        let named = Some(self.pattern(&self.o.file_name, stem, 1)).filter(|n| !self.o.file_name.trim().is_empty() && !dots(n));
        match named {
            Some(base) => self.unique(&base, self.ext),
            // The page's own name, as it is.
            None => {
                let file = format!("{stem}.{}", self.ext);
                self.taken.insert(fold(&file));
                self.placed(&file)
            }
        }
    }

    /// The image of slice `cell`.
    pub(super) fn slice(&mut self, doc: &Document, cell: &Cell<'_>) -> String {
        let number = cell.area.number;
        let own = cell.area.id.and_then(|id| doc.slice_options(id)).is_some_and(|o| !o.name.is_empty());
        let default = doc.slice_name(cell.area);
        let mut name = default.clone();
        if !own && !self.o.slice_name.trim().is_empty() {
            name = self.pattern(&self.o.slice_name, &name, number);
        }
        if !self.o.file_name.trim().is_empty() {
            name = self.pattern(&self.o.file_name, &name, number);
        }
        let name = if dots(&name) { default } else { name };
        let base: String = name.chars().map(|ch| if ch.is_alphanumeric() || "-_.".contains(ch) { ch } else { '-' }).collect();
        self.unique(&base, self.ext)
    }

    /// The copy of the background file `name`.
    pub(super) fn background(&mut self, name: &str) -> String {
        let (base, ext) = name.rsplit_once('.').unwrap_or((name, ""));
        self.unique(if dots(base) { "background" } else { base }, &ext.to_ascii_lowercase())
    }
}

/// Whether `name` holds nothing but dots and spaces, which name no file.
fn dots(name: &str) -> bool {
    name.trim_matches(['.', ' ']).is_empty()
}

/// Writes tags with the case, the quotes and the endings of the settings.
struct Html<'a> {
    o: &'a OutputSettings,
    out: String,
    depth: usize,
}

impl Html<'_> {
    fn name<'n>(&self, name: &'n str, case: HtmlCase) -> Cow<'n, str> {
        if case == HtmlCase::Upper && !self.o.xhtml { name.to_ascii_uppercase().into() } else { name.into() }
    }

    /// The start tag `name` with `attributes`, closed by itself when it is `void`.
    fn tag(&self, name: &str, attributes: &[(&str, &str)], void: bool) -> String {
        let mut tag = format!("<{}", self.name(name, self.o.tag_case));
        for (key, value) in attributes {
            let bare = !self.o.quotes() && !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b));
            let quote = if bare { "" } else { "\"" };
            let _ = write!(tag, " {}={quote}{}{quote}", self.name(key, self.o.attribute_case), attr(value));
        }
        tag.push_str(if void && self.o.xhtml { " />" } else { ">" });
        tag
    }

    fn end(&self, name: &str) -> String {
        format!("</{}>", self.name(name, self.o.tag_case))
    }

    /// `text` on a line of its own, at the present depth.
    fn line(&mut self, text: &str) {
        for _ in 0..self.depth {
            self.out.push_str(self.o.indent.text());
        }
        self.out.push_str(text);
        self.out.push('\n');
    }

    /// The start tag `name` on its own line; what follows is one level deeper until [`Self::close`].
    fn open(&mut self, name: &str, attributes: &[(&str, &str)]) {
        let tag = self.tag(name, attributes, false);
        self.line(&tag);
        self.depth += 1;
    }

    fn close(&mut self, name: &str) {
        self.depth = self.depth.saturating_sub(1);
        let tag = self.end(name);
        self.line(&tag);
    }

    fn comment(&mut self, text: &str) {
        if self.o.comments {
            self.line(&format!("<!-- {text} -->"));
        }
    }

    /// The page's bytes, with its line endings, in its encoding.
    fn bytes(self) -> Vec<u8> {
        let mut text = self.out.replace("\r\n", "\n").replace('\r', "\n");
        match self.o.line_endings {
            LineEndings::Lf => {}
            LineEndings::Crlf => text = text.replace('\n', "\r\n"),
            LineEndings::Cr => text = text.replace('\n', "\r"),
        }
        match self.o.encoding {
            PageEncoding::Utf8 => text.into_bytes(),
            PageEncoding::Latin1 => text.chars().fold(Vec::with_capacity(text.len()), |mut out, c| {
                match latin1(c) {
                    Some(b) => out.push(b),
                    None => out.extend_from_slice(format!("&#{};", u32::from(c)).as_bytes()),
                }
                out
            }),
        }
    }
}

/// The file `name`, relative to the page, as a URL: the characters that end or escape a path are encoded, and a name
/// with a colon does not read as a scheme. A backslash is a character of the name, which a browser would read as `/`,
/// it would read `C|` as a drive, and it leaves out the spaces an address starts with.
fn relative_url(name: &str) -> String {
    let mut url = name.replace('%', "%25").replace('#', "%23").replace('?', "%3F").replace('\\', "%5C").replace('|', "%7C");
    let spaces = url.bytes().take_while(|b| *b == b' ').count();
    url.replace_range(..spaces, &"%20".repeat(spaces));
    if url.split('/').next().is_some_and(|first| first.contains(':')) { format!("./{url}") } else { url }
}

/// The path or URL `s` as a URL. Paths of this computer are encoded; a URL keeps its own encoding, with the backslashes a
/// browser reads as slashes in a `file:` URL and after `//` written as slashes.
fn reference(s: &str) -> String {
    if is_url(s) {
        return if is_file_url(s) || s.starts_with("//") { s.replace('\\', "/") } else { s.to_string() };
    }
    let drive = has_drive(s);
    // In a whole Unix path a backslash is a character of a name; [`css_url`] encodes it.
    let path = if s.starts_with('/') && !cfg!(windows) { s.to_string() } else { s.replace('\\', "/") };
    if drive || path.starts_with('/') {
        let root = if drive { "file:///" } else { "file://" };
        return format!("{root}{}", path.replace('%', "%25").replace('#', "%23").replace('?', "%3F"));
    }
    relative_url(&path)
}

/// `url` as a CSS `url("…")`: only ASCII that no string, tag or character reference ends or changes.
fn css_url(url: &str) -> String {
    let mut out = String::from("url(\"");
    for b in url.bytes() {
        match b {
            b'&' => out.push_str("\\26 "),
            b'"' | b'\'' | b'\\' | b'<' | b'>' | b'(' | b')' | 0..=b' ' | 0x7F.. => {
                let _ = write!(out, "%{b:02X}");
            }
            b => out.push(char::from(b)),
        }
    }
    out.push_str("\")");
    out
}

/// Whether `id` is a name XHTML accepts as an `id`.
fn xml_name(id: &str) -> bool {
    id.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// What a page shows: the name it is titled by, the image size, each cell with its image file, and the copied
/// background file.
pub(super) struct Page<'a> {
    pub(super) stem: &'a str,
    pub(super) size: (u32, u32),
    pub(super) placed: &'a [(Option<&'a Cell<'a>>, Option<String>)],
    pub(super) background: Option<&'a str>,
}

/// A cell of the page: its `id` or `class`, the CSS that places it and its tags.
struct Placed {
    name: String,
    css: String,
    tag: &'static str,
    /// The tag's attributes besides the ones that place it.
    attributes: Vec<(&'static str, String)>,
    content: String,
}

impl Page<'_> {
    /// The page placing the image or the slices of `doc` (absolutely positioned, so overlapping slices stack as laid
    /// out), or showing the image as its background.
    pub(super) fn bytes(&self, doc: &Document, s: &WebSettings) -> Vec<u8> {
        let o = &s.output_settings;
        let mut html = Html { o, out: String::new(), depth: 0 };
        let tiled = o.page_view == PageView::Background;
        let cells: Vec<Placed> =
            if tiled { vec![] } else { self.placed.iter().enumerate().map(|(i, c)| self.cell(&html, doc, s, i + 1, c)).collect() };
        // XML is read as UTF-8 unless its first line names another encoding.
        if o.xhtml && o.encoding != PageEncoding::Utf8 {
            html.line(&format!("<?xml version=\"1.0\" encoding=\"{}\"?>", o.encoding.charset()));
        }
        html.line(if o.xhtml {
            "<!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.0 Transitional//EN\" \"http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd\">"
        } else {
            "<!DOCTYPE html>"
        });
        // The outer tags are not indented: only what they hold is.
        let root: &[(&str, &str)] = if o.xhtml { &[("xmlns", "http://www.w3.org/1999/xhtml")] } else { &[] };
        let tag = html.tag("html", root, false);
        html.line(&tag);
        html.open("head", &[]);
        let charset = o.encoding.charset();
        let content_type = format!("text/html; charset={charset}");
        let meta = if o.xhtml {
            html.tag("meta", &[("http-equiv", "Content-Type"), ("content", content_type.as_str())], true)
        } else {
            html.tag("meta", &[("charset", charset)], true)
        };
        html.line(&meta);
        let title = format!("{}{}{}", html.tag("title", &[], false), attr(self.stem), html.end("title"));
        html.line(&title);
        self.style(&mut html, s, &cells);
        html.close("head");
        html.open("body", &[]);
        html.comment("Start of the exported image");
        if !tiled {
            // The name is an `id` unless XHTML does not accept it or a cell has it.
            let named = (!o.xhtml || xml_name(self.stem)) && !(o.positions == SlicePositions::Id && cells.iter().any(|c| c.name == self.stem));
            let id = named.then_some(("id", self.stem));
            html.open("div", &[("class", "slices")].into_iter().chain(id).collect::<Vec<_>>());
            for cell in &cells {
                let (key, value) = match o.positions {
                    SlicePositions::Inline => ("style", &cell.css),
                    SlicePositions::Id => ("id", &cell.name),
                    SlicePositions::Class => ("class", &cell.name),
                };
                let attributes: Vec<(&str, &str)> = cell.attributes.iter().map(|(k, v)| (*k, v.as_str())).chain([(key, value.as_str())]).collect();
                let line = format!("{}{}{}", html.tag(cell.tag, &attributes, false), cell.content, html.end(cell.tag));
                html.line(&line);
            }
            html.close("div");
        }
        html.comment("End of the exported image");
        html.close("body");
        let tag = html.end("html");
        html.line(&tag);
        html.bytes()
    }

    /// The style sheet: the body, and the image or the slices.
    fn style(&self, html: &mut Html<'_>, s: &WebSettings, cells: &[Placed]) {
        let o = &s.output_settings;
        let (w, h) = self.size;
        let tiled = o.page_view == PageView::Background;
        let type_of: &[(&str, &str)] = if o.xhtml { &[("type", "text/css")] } else { &[] };
        html.open("style", type_of);
        let image = match (tiled, self.background, o.background()) {
            (true, ..) => self.placed.first().and_then(|(_, image)| image.as_deref()).map(relative_url),
            (false, Some(copied), _) => Some(relative_url(copied)),
            (false, None, given) => given.map(reference),
        };
        // The color was checked with the settings.
        let color = o.color(s.matte_rgb().ok().flatten().unwrap_or([255; 3])).ok().flatten().map(hex);
        let background: Vec<String> = color.into_iter().chain(image.map(|url| css_url(&url))).collect();
        let mut body = String::new();
        if o.zero_margins {
            body.push_str(" margin: 0;");
        }
        if !background.is_empty() {
            let _ = write!(body, " background: {};", background.join(" "));
        }
        if !body.is_empty() {
            html.line(&format!("body {{{body} }}"));
        }
        if !tiled {
            html.line(&format!(".slices {{ position: relative; width: {w}px; height: {h}px; }}"));
            html.line(".slices > * { position: absolute; display: block; overflow: hidden; }");
            html.line(".slices img { display: block; border: 0; }");
            let sign = match o.positions {
                SlicePositions::Inline => None,
                SlicePositions::Id => Some("#"),
                // More specific than `.slices > *`, whose display a text cell replaces.
                SlicePositions::Class => Some(".slices > ."),
            };
            for (sign, cell) in sign.into_iter().flat_map(|sign| cells.iter().map(move |cell| (sign, cell))) {
                html.line(&format!("{sign}{} {{ {} }}", cell.name, cell.css));
            }
        }
        html.close("style");
    }

    /// The `number`th cell: the image, linked when its slice has a URL, or the text of a slice without one.
    fn cell(&self, html: &Html<'_>, doc: &Document, s: &WebSettings, number: usize, (cell, image): &(Option<&Cell<'_>>, Option<String>)) -> Placed {
        let (w, h) = self.size;
        let [x0, y0, x1, y1] = cell.map_or([0, 0, w, h], |c| c.px);
        let (cw, ch) = (x1 - x0, y1 - y0);
        let mut css = format!("left: {x0}px; top: {y0}px; width: {cw}px; height: {ch}px;");
        let name = format!("slice-{number}");
        let o = cell.and_then(|c| c.area.id).and_then(|i| doc.slice_options(i)).cloned().unwrap_or_default();
        if let Some(src) = image {
            let (src, cw, ch) = (relative_url(src), cw.to_string(), ch.to_string());
            let mut img = vec![("src", src.as_str()), ("width", cw.as_str()), ("height", ch.as_str())];
            if s.output_settings.always_alt || s.output_settings.xhtml || !o.alt.is_empty() {
                img.push(("alt", o.alt.as_str()));
            }
            let content = html.tag("img", &img, true);
            if o.url.is_empty() {
                return Placed { name, css, tag: "div", attributes: vec![], content };
            }
            let mut attributes = vec![("href", o.url)];
            attributes.extend([("target", o.target), ("title", o.message)].into_iter().filter(|(_, v)| !v.is_empty()));
            return Placed { name, css, tag: "a", attributes, content };
        }
        let background = match o.background.as_str() {
            "matte" => s.matte_rgb().ok().flatten().map(hex),
            c => c.strip_prefix('#').filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_hexdigit())).map(|_| c.to_string()),
        };
        if let Some(background) = background {
            let _ = write!(css, " background: {background};");
        }
        let justify = match o.h_align {
            CellAlign::Center => "center",
            CellAlign::Right => "flex-end",
            _ => "flex-start",
        };
        let align = match o.v_align {
            CellVAlign::Middle => "center",
            CellVAlign::Bottom => "flex-end",
            CellVAlign::Baseline => "baseline",
            _ => "flex-start",
        };
        let _ = write!(css, " display: flex; justify-content: {justify}; align-items: {align};");
        // No Image: the cell's text as it is (HTML allowed); HTML Text: the type's text.
        let content = match o.kind {
            SliceKind::HtmlText => {
                let text = cell.and_then(|c| c.area.id).and_then(|i| doc.node(i)).and_then(|n| match &n.kind {
                    NodeKind::Text(t) => Some(t.plain_text()),
                    _ => None,
                });
                let lines: Vec<String> = text.unwrap_or_default().split(['\n', '\r', '\u{2029}']).map(attr).collect();
                lines.join(&html.tag("br", &[], true))
            }
            _ => o.text,
        };
        Placed { name, css, tag: "div", attributes: vec![], content }
    }
}

/// The other tests are in `crates/engine-tests-files/src/tests/webexport/output.rs`; this one needs the engine's own
/// script gate.
#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Session;
    use crate::file_access::{ScriptGate, ScriptScope, with_script_gate};

    /// A script's command sees no background file the script may not read, also without read roots.
    #[test]
    fn a_script_sees_no_background_file_it_may_not_read() {
        fn run(s: &mut Session, id: &str, p: Value) -> Value {
            s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
        }

        let dir = vectorcraft_testkit::TempDir::new("web-output-script");
        let gate = ScriptGate {
            read: ScriptScope::default(),
            write: ScriptScope::default(),
            documents: vec![],
            held: vec![],
            linked: Default::default(),
            also: None,
        };
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 40, "height": 30}));
        for image in ["../../clients/tile.gif".to_string(), dir.join("tile.gif").to_string_lossy().into_owned()] {
            run(&mut s, "webExport.settings", json!({"outputSettings": {"backgroundImage": image, "copyBackground": false}}));
            let mut shown = || {
                let settings = run(&mut s, "webExport.settings", json!({}))["settings"]["outputSettings"]["backgroundImage"].clone();
                let prefs = run(&mut s, "prefs.get", json!({}))["prefs"]["webExportSettings"]["outputSettings"]["backgroundImage"].clone();
                (settings, prefs)
            };
            assert_eq!(shown(), (json!(image), json!(image)));
            assert_eq!(with_script_gate(gate.clone(), &mut shown), (json!(""), json!("")), "{image}");
        }
    }
}
