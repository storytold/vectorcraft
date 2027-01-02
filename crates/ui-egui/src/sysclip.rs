//! The system clipboard's formats: Copy and Cut publish every flavour the engine makes
//! ([`Session::clipboard_flavours`](vectorcraft_engine::Session::clipboard_flavours): text, SVG,
//! PDF, legacy paths and EMF on Windows, PNG), and a Paste first turns what another app copied (FreeHand's own
//! data, SVG, PDF, EPS, an EMF, legacy `.ai` paths, text, a bitmap, or a copied file that is one of them or a DXF, DWG or HP-GL
//! file) into the internal clipboard
//! with the `clipboard.import*` commands. Both go through [`VectorcraftApp::clipboard`]. Where the host can read its clipboard only
//! inside a paste event (the web) Copy publishes SVG text and Paste takes SVG text, and the pictures
//! and files the host reads from a paste itself ([`VectorcraftApp::paste_from_host`]).

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Mutex, OnceLock};

use craft::platform::clipboard::{
    CRAFT_OBJECTS, ClipCopy, ClipFormat, Clipboard, ClipboardError, ClipboardLimits, CopyPart, Flavor, RGBA8, TryLaterRead, TryLaterReadWithText,
    URI_LIST, Written,
};
use craft::ui::runtime::overlay::OpenFilter;
use serde_json::{Value, json};
use vectorcraft_color::cms::{self, Cms, Intent, ProfileKind};
use vectorcraft_engine::cmd::clipboard::objects::{Requirement, requirement};
use vectorcraft_engine::cmd::clipboard::{
    AI, BITMAP, COPIES, DWG, DXF, EMF, EPS, Feature, Flavour, HPGL, ImageRead, OBJECTS, PASTE_ORDER, PDF, PNG, PRIVATE, PUBLIC_ORDER, Report, SVG,
    TEXT, looks_like_svg, names_a_picture, put_metafile_after_picture, read_image, read_pixels, table_before_picture,
};
use vectorcraft_engine::cmd::clipboard::{
    AICB, ArtRead, FREEHAND, FREEHAND_8, FREEHAND_9, FREEHAND_10, FREEHAND_11, FREEHAND_MX, art_command, read_art, types_after,
};
use vectorcraft_engine::cmd::clipboard::{Clipboard as InternalClipboard, ImportStamp};
use vectorcraft_render::effects::stroke::{trims_inner_lobes, with_trim_inner_lobes};

use crate::VectorcraftApp;
use crate::background::{self, Writer};

/// Notify clipboard bookkeeping when a host publishes an editor copy directly or a label adds
/// its copy at the end of a pass under Home. Consume the notice before applying background writes.
pub fn editor_copy_published(ctx: &egui::Context) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique("clipboard.editor-copy-published"), true));
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}

/// What the system clipboard's text was when the formats of a Copy or Cut were about to be written
/// or could not be: a later copy in another app changes it.
type Held = Option<Vec<u8>>;

/// VectorCraft's private flavour ([`PRIVATE`]) under each platform's name: a copy another
/// VectorCraft process pastes exactly.
pub static VECTORCRAFT_CLIP: ClipFormat = ClipFormat { mime: PRIVATE, macos: "com.storytold.vectorcraft.clip.v1", windows: "VectorCraft Clip v1" };

/// Paths as a legacy `.ai` program ([`AICB`]) under the name other apps register on Windows. The
/// macOS name is VectorCraft's own.
static LEGACY_PATHS: ClipFormat = ClipFormat { mime: AICB, macos: "com.storytold.vectorcraft.legacy-paths", windows: "ADOBE AI3" }; // brand-ok: registered clipboard format

/// FreeHand's own data ([`FREEHAND`]) under the names its versions register on Windows. FreeHand
/// 9 copies as `FreeHand 9.0` and `FreeHand 8.0`; the names of the later versions follow the
/// same pattern, and `FreeHand MX` is that app's name. The macOS names are VectorCraft's own.
static FREEHAND_FORMATS: [ClipFormat; FREEHAND.len()] = [
    ClipFormat { mime: FREEHAND_11, macos: "com.storytold.vectorcraft.freehand-11", windows: "FreeHand 11.0" },
    ClipFormat { mime: FREEHAND_MX, macos: "com.storytold.vectorcraft.freehand-mx", windows: "FreeHand MX" },
    ClipFormat { mime: FREEHAND_10, macos: "com.storytold.vectorcraft.freehand-10", windows: "FreeHand 10.0" },
    ClipFormat { mime: FREEHAND_9, macos: "com.storytold.vectorcraft.freehand-9", windows: "FreeHand 9.0" },
    ClipFormat { mime: FREEHAND_8, macos: "com.storytold.vectorcraft.freehand-8", windows: "FreeHand 8.0" },
];

/// Every clipboard format the app registers: its own ([`VECTORCRAFT_CLIP`]) and those of other
/// apps that Paste reads.
fn formats() -> impl Iterator<Item = &'static ClipFormat> {
    [&VECTORCRAFT_CLIP, &LEGACY_PATHS].into_iter().chain(&FREEHAND_FORMATS)
}

/// The registered clipboard format of type `mime` ([`register_formats`]).
pub fn registered_format(mime: &str) -> Option<&'static ClipFormat> {
    formats().find(|f| f.mime == mime)
}

/// Registers the app's own clipboard formats and the other apps' that Paste reads, so every system
/// clipboard of the process writes and reads them under their platform names. Called once at
/// startup.
pub fn register_formats() {
    for format in formats() {
        format.register();
    }
}

/// The system clipboard's size limits: craft-libs' defaults, which the other Craft apps copy and
/// paste under too. The clipboard leaves VectorCraft's copy or the objects out of a Copy when
/// larger than `app_bytes`, and a paste reads either up to the same size, on Windows too.
pub const CLIPBOARD_LIMITS: ClipboardLimits = ClipboardLimits::DEFAULT;

/// What the encoders say of a Copy's formats as they are made.
#[derive(Default)]
pub(crate) struct CopyNotes {
    /// Their notes, each once.
    notes: Vec<String>,
    /// The EMF changes how the art looks, so it goes after the PNG ([`put_metafile_after_picture`]).
    metafile_changes_look: bool,
}

impl CopyNotes {
    /// What a Copy of `clip` notes before any format is made ([`InternalClipboard::copy_note`]).
    pub(crate) fn of(clip: &InternalClipboard) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self::with(clip.copy_note().into_iter().collect())))
    }

    /// The notes `notes`, before any format is made.
    pub(crate) fn with(notes: Vec<String>) -> Self {
        Self { notes, ..Self::default() }
    }

    /// Adds `note` unless it is there already.
    fn add(&mut self, note: String) {
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    /// The bytes of `made`, or none with its note added to `notes`.
    fn bytes_or_noted(made: Result<Vec<u8>, String>, notes: &Mutex<Self>) -> Option<Vec<u8>> {
        made.map_err(|note| notes.lock().unwrap_or_else(std::sync::PoisonError::into_inner).add(note)).ok()
    }

    /// The notes so far, which leave `notes` empty.
    pub(crate) fn take(notes: &Mutex<Self>) -> Vec<String> {
        std::mem::take(&mut notes.lock().unwrap_or_else(std::sync::PoisonError::into_inner).notes)
    }
}

/// What a Copy of `clip` offers, best first: VectorCraft's own copy ([`VECTORCRAFT_CLIP`]), the
/// Craft apps' objects ([`CRAFT_OBJECTS`]), then the engine's types in the engine's order
/// ([`InternalClipboard::flavour_types`]: SVG, PDF, legacy paths, EMF and PNG, as Include SVG Code (`svg`), On
/// Copy: PDF (`pdf`) and the system clipboard (`emf`) offer them, and text last: type's text, or
/// the SVG markup). An app that pastes the first format it knows gets vector art before a picture,
/// except for an EMF that changes how the art looks, which [`rendered`] puts after the PNG. What
/// the encoders say goes to `notes`.
pub(crate) fn copy_parts(clip: &Arc<InternalClipboard>, svg: bool, pdf: bool, emf: bool, notes: &Arc<Mutex<CopyNotes>>) -> Vec<CopyPart> {
    let (private, objects) = ((Arc::clone(clip), Arc::clone(notes)), (Arc::clone(clip), Arc::clone(notes)));
    // The limit is a `u64`; where it does not fit a `usize`, no copy can reach it.
    let app_max = usize::try_from(CLIPBOARD_LIMITS.app_bytes).unwrap_or(usize::MAX);
    let mut parts = vec![
        CopyPart::later(VECTORCRAFT_CLIP.mime, move || CopyNotes::bytes_or_noted(private.0.private_or_note(app_max), &private.1)),
        CopyPart::later(CRAFT_OBJECTS.mime, move || CopyNotes::bytes_or_noted(objects.0.objects_bundle_or_note(app_max), &objects.1)),
    ];
    // The worker must render with the same stroke geometry used to decide
    // which formats this Copy can offer, even after a preference change.
    let trim = trims_inner_lobes();
    // The SVG markup is made once, for the SVG and the text.
    let markup = Arc::new(OnceLock::new());
    for mime in clip.flavour_types(svg, pdf, emf) {
        if mime == TEXT
            && let Some(text) = clip.plain_text()
        {
            parts.push(Flavor::text(&text).into());
            continue;
        }
        let (clip, markup, notes) = (Arc::clone(clip), Arc::clone(&markup), Arc::clone(notes));
        parts.push(CopyPart::later(mime, move || {
            let made = with_trim_inner_lobes(trim, || clip.flavour_data(mime, || markup.get_or_init(|| clip.copy_svg()).clone()));
            let mut said = notes.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            said.metafile_changes_look |= made.changes_look;
            for note in made.notes {
                said.add(note);
            }
            made.data
        }));
    }
    parts
}

/// `parts` with each [`CopyPart::Later`] made now, on the calling thread (the copy's worker). One
/// that makes nothing stays a part that makes nothing, so the clipboard still counts it: a copy
/// whose parts all make nothing leaves the clipboard as it was ([`ClipboardError::NoFormat`]). An
/// EMF that changes how the art looks, as `notes` say once it is made, moves to after the PNG.
pub(crate) fn rendered(parts: Vec<CopyPart>, notes: &Mutex<CopyNotes>) -> (Vec<CopyPart>, CopyPrint) {
    let mut parts: Vec<CopyPart> = parts
        .into_iter()
        .map(|part| match part {
            CopyPart::Later { mime, render } => match render() {
                Some(data) => CopyPart::Now(Flavor::new(mime, data)),
                None => CopyPart::later(mime, || None),
            },
            now => now,
        })
        .collect();
    if notes.lock().unwrap_or_else(std::sync::PoisonError::into_inner).metafile_changes_look {
        put_metafile_after_picture(&mut parts, |part| match part {
            CopyPart::Now(f) => &f.mime,
            CopyPart::Later { mime, .. } => mime,
        });
    }
    let formats = || parts.iter().filter_map(|part| if let CopyPart::Now(f) = part { Some(f) } else { None });
    let print = CopyPrint {
        text: formats().find(|f| f.mime == TEXT).map(|f| String::from_utf8_lossy(&f.data).into_owned()),
        flavours: formats().map(|f| (f.mime.clone(), hash_of(&f.data))).collect(),
    };
    (parts, print)
}

/// What a copy's formats were, for the check after a write of them fails
/// ([`VectorcraftApp::write_formats`]): their text, and each one's type and [`hash_of`] its bytes.
pub(crate) struct CopyPrint {
    text: Option<String>,
    flavours: Vec<(Cow<'static, str>, u64)>,
}

fn hash_of(data: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut h);
    h.finish()
}

/// Where `text` first stands in `data`.
fn find(data: &[u8], text: &[u8]) -> Option<usize> {
    data.windows(text.len()).position(|w| w == text)
}

/// The length of the PostScript string `text` starts with, `(…)` or `<…>`, and whether it ends in
/// `text`: one that doesn't takes all of it.
fn string_len(text: &[u8]) -> Option<(usize, bool)> {
    match text {
        [b'(', ..] => {
            let (mut depth, mut escaped) = (0_usize, false);
            for (i, b) in text.iter().enumerate() {
                match b {
                    _ if escaped => escaped = false,
                    b'\\' => escaped = true,
                    b'(' => depth += 1,
                    b')' if depth == 1 => return Some((i + 1, true)),
                    b')' => depth -= 1,
                    _ => {}
                }
            }
            Some((text.len(), false))
        }
        // `<<` starts a dictionary.
        [b'<', next, ..] if *next != b'<' => Some(text.iter().position(|b| *b == b'>').map_or((text.len(), false), |end| (end + 1, true))),
        _ => None,
    }
}

/// The first format a paste passed over, kept to tell whether the formats read after it belong to
/// the same copy: they do when the clipboard still holds this one afterwards. The change counter
/// can't tell, as not every platform has one and an app that supplies a format when it is asked for
/// may move it.
struct PassedOver {
    mime: Cow<'static, str>,
    hash: u64,
}

impl PassedOver {
    fn new(f: &Flavor) -> Self {
        Self { mime: f.mime.clone(), hash: Self::hash_of(&f.mime, &f.data) }
    }

    /// [`hash_of`], without what may differ in PostScript data that an app makes anew for each read,
    /// with another date and file name: the comments that hold them ([`Self::VARYING_COMMENTS`]), the
    /// values of the document information ([`Self::without_info`]) and XMP packets. Of a file with a
    /// binary header, that is its program and its previews, where the header says they are: the header
    /// itself changes with their lengths. One that points outside the file counts as it is, with all
    /// that follows it as the program.
    fn hash_of(mime: &str, data: &[u8]) -> u64 {
        use std::hash::{Hash, Hasher};
        if ![EPS, AICB].contains(&mime) {
            return hash_of(data);
        }
        let varies = |line: &[u8]| Self::VARYING_COMMENTS.iter().any(|comment| line.starts_with(comment));
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let mut rest = if let Some((program, tiff)) = vectorcraft_eps::sections(data) {
            (tiff, vectorcraft_eps::metafile_preview(data)).hash(&mut h);
            program
        } else {
            let (header, after) = data.split_at(vectorcraft_eps::DOS_HEADER.min(data.len()));
            header.hash(&mut h);
            after
        };
        loop {
            // Up to the next whole packet, or all of it.
            let (before, packet) = rest.split_at(find(rest, b"<?xpacket begin").unwrap_or(rest.len()));
            let end = find(packet, b"<?xpacket end");
            let program = if end.is_some() { before } else { rest };
            let lines = program.split(|b| matches!(b, b'\r' | b'\n')).filter(|line| !varies(line));
            lines.for_each(|line| Self::without_info(line).hash(&mut h));
            match end {
                Some(end) => rest = packet.split_at(end).1,
                None => return h.finish(),
            }
        }
    }

    const VARYING_COMMENTS: [&[u8]; 5] = [b"%%CreationDate", b"%%Title", b"%%For", b"%%Invocation", b"%%+"];
    /// The document information that varies, as `[ /Title (…) /CreationDate (…) /DOCINFO pdfmark` sets it.
    const VARYING_INFO: [&[u8]; 3] = [b"/CreationDate", b"/ModDate", b"/Title"];

    /// `line` without the string after each name of [`Self::VARYING_INFO`]. One that an operator
    /// follows, as in `/Title (…) def`, is a value of the program and stays, and so does a name inside
    /// a string and the rest of the line.
    fn without_info(line: &[u8]) -> Cow<'_, [u8]> {
        if !Self::VARYING_INFO.iter().any(|name| find(line, name).is_some()) {
            return Cow::Borrowed(line);
        }
        let mut kept = Vec::with_capacity(line.len());
        let mut rest = line;
        while !rest.is_empty() {
            let name = Self::VARYING_INFO.iter().find(|name| rest.starts_with(name)).map(|name| name.len());
            // `<<` is taken whole: its second `<` starts no string.
            let other = || string_len(rest).map_or_else(|| if rest.starts_with(b"<<") { 2 } else { 1 }, |(len, _)| len);
            let (one, next) = rest.split_at(name.unwrap_or_else(other));
            kept.extend_from_slice(one);
            rest = next;
            if name.is_some() {
                let value = rest.trim_ascii_start();
                if let Some((len, true)) = string_len(value) {
                    let after = value.split_at(len).1;
                    if !after.trim_ascii_start().first().is_some_and(u8::is_ascii_alphabetic) {
                        rest = after;
                    }
                }
            }
        }
        Cow::Owned(kept)
    }

    /// [`ClipboardReadError::OfferChanged`] unless `read`, asked for the format again, gives what it
    /// gave before.
    fn check(&self, read: impl FnOnce(&[&str]) -> Result<Option<Flavor>, ClipboardReadError>) -> Result<(), ClipboardReadError> {
        match read(&[&self.mime])? {
            Some(f) if f.mime == self.mime && Self::hash_of(&f.mime, &f.data) == self.hash => Ok(()),
            _ => Err(ClipboardReadError::OfferChanged),
        }
    }
}

/// What a paste read from the system clipboard: a copy decoded from VectorCraft's private flavour
/// or the Craft apps' objects ([`COPIES`]), vector art read from its bytes, or another flavour to
/// import.
pub(crate) enum SystemPaste {
    Copy(DecodedCopy),
    Art(ArtPaste),
    Flavour(Flavour),
    /// A bitmap taken because the vector art beside it couldn't be read ([`ArtSearch`]).
    Picture(Flavour),
}

/// Vector art another app copied, read by [`read_art`].
pub(crate) struct ArtPaste {
    pub(crate) read: Result<Box<ArtRead>, String>,
    /// Whether better art was on offer and couldn't be read.
    pub(crate) stand_in: bool,
}

/// The status bar's line after a paste of a picture in place of vector art that was on the
/// clipboard too and couldn't be read.
pub(crate) const PICTURE_INSTEAD: &str = tl_later!("Pasted as a picture: the copied vector art couldn't be read");

/// Beside the types a read asks for, this asks for no copied files: only the formats of the
/// clipboard itself. No clipboard holds a format of this type. After an `.eps` file that can't be
/// read, the next copied file is another picture, not another format of the same one.
pub const FORMATS_ONLY: &str = "application/x-vectorcraft-formats-only";

/// The search of the formats another app copied for art that can be read. FreeHand's own data,
/// legacy `.ai` paths and EPS are read as they are found: one that can't be read, or an EPS that only
/// gives its preview, gives way to the formats after it ([`types_after`]). The preview pastes when
/// no other vector format reads.
pub(crate) struct ArtSearch {
    /// The types still to ask for, best first.
    rest: Vec<&'static str>,
    /// What pastes when nothing better reads: a picture, or the error of an EPS with none.
    fallback: Option<Result<ArtRead, String>>,
    /// Whether a vector format was passed over.
    missed: bool,
    /// The first format passed over, a copy that doesn't decode included.
    passed: Option<PassedOver>,
    /// Whether another read followed the one that gave `passed`.
    read_on: bool,
}

/// What an [`ArtSearch`] found.
pub(crate) enum Found {
    Art(ArtPaste),
    /// A format that pastes with its command, its bytes unread.
    Flavour(Flavor),
    Nothing,
}

impl ArtSearch {
    /// A search of `order`, the types a first read asks for.
    pub(crate) fn new(order: &[&'static str]) -> Self {
        Self { rest: order.to_vec(), fallback: None, missed: false, passed: None, read_on: false }
    }

    /// The first format that can be pasted: `first`, what a read of the types to ask for gave, or
    /// what `read` gives for the types after it.
    pub(crate) fn find(
        &mut self,
        first: Option<Flavor>,
        read: &mut impl FnMut(&[&str]) -> Result<Option<Flavor>, ClipboardReadError>,
    ) -> Result<Found, ClipboardReadError> {
        // `first` was read after what an earlier search or read passed over.
        self.read_on |= self.passed.is_some();
        let mut next = first;
        while let Some(f) = next {
            // A metafile is read here only in place of better art: whether it holds a picture then
            // decides between it and the preview.
            if art_command(&f.mime).is_none() || (f.mime == EMF && !self.missed) {
                return Ok(Found::Flavour(f));
            }
            if let Some(art) = self.judge(&f) {
                return Ok(Found::Art(ArtPaste { read: Ok(Box::new(art)), stand_in: false }));
            }
            next = if self.rest.is_empty() {
                None
            } else {
                self.read_on = true;
                match read(&self.request()) {
                    Err(e) if e.stops_paste() || self.fallback.is_none() => return Err(e),
                    read => read.ok().flatten(),
                }
            };
        }
        Ok(match self.fallback.take() {
            Some(read) => Found::Art(ArtPaste { read: read.map(Box::new), stand_in: true }),
            None => Found::Nothing,
        })
    }

    /// An error when the clipboard was replaced while the search read it, for reads that each open
    /// the clipboard: what the later reads gave, or that they gave nothing, may then be about another
    /// copy than the format passed over first, which `read` reads again ([`PassedOver::check`]).
    fn check(&self, read: impl FnOnce(&[&str]) -> Result<Option<Flavor>, ClipboardReadError>) -> Result<(), ClipboardReadError> {
        match &self.passed {
            Some(passed) if self.read_on => passed.check(read),
            _ => Ok(()),
        }
    }

    /// The types to ask for now. After a format that was passed over, only the clipboard's own
    /// formats are asked for ([`FORMATS_ONLY`]).
    fn request(&self) -> Vec<&'static str> {
        self.missed.then_some(FORMATS_ONLY).into_iter().chain(self.rest.iter().copied()).collect()
    }

    /// The art of `f` when it can be pasted as it is. Otherwise `f` is passed over: its picture, or
    /// an EPS's error, is kept for when nothing better reads, and then text and bitmaps are not
    /// better than what is kept.
    fn judge(&mut self, f: &Flavor) -> Option<ArtRead> {
        let read = read_art(&f.mime, &f.data).map_err(|e| e.to_string());
        let read = match read {
            Ok(art) if !art.is_preview() && !(self.missed && art.is_picture()) => return Some(art),
            read => read,
        };
        self.missed = true;
        self.passed.get_or_insert_with(|| PassedOver::new(f));
        self.rest = types_after(&self.rest, &f.mime);
        if f.mime == EPS || read.is_ok() {
            self.rest.retain(|m| ![TEXT, BITMAP].contains(m));
        }
        match read {
            Ok(picture) if !matches!(self.fallback, Some(Ok(_))) => self.fallback = Some(Ok(picture)),
            Ok(_) => {}
            Err(e) => {
                log::debug!("the clipboard's {} can't be read: {e}", f.mime);
                if f.mime == EPS && self.fallback.is_none() {
                    self.fallback = Some(Err(e));
                }
            }
        }
        None
    }

    /// The types to ask for in a read after one that found nothing to paste, bitmaps included: all
    /// of the other apps' formats ([`PUBLIC_ORDER`]), or those after the ones passed over.
    fn widen(&mut self) -> Vec<&'static str> {
        if !self.missed {
            self.rest = PUBLIC_ORDER.to_vec();
        } else if !self.rest.contains(&BITMAP) {
            self.rest.push(BITMAP);
        }
        self.request()
    }

    /// Prepares a read of each type still to ask for, for the paste worker, where the search can't
    /// ask the clipboard again. Only while `clipboard` holds a type the search may pass over: other
    /// formats paste as they are found, and copied files don't give way to one another.
    fn prepare(&self, clipboard: &mut Clipboard) -> Vec<PreparedRead> {
        let passable = self.rest.iter().copied().filter(|m| *m != EMF && art_command(m).is_some());
        if !clipboard.has(&std::iter::once(FORMATS_ONLY).chain(passable).collect::<Vec<_>>()) {
            return vec![];
        }
        let read = |mime: &&'static str| clipboard.try_read_later(&[FORMATS_ONLY, *mime]).transpose().map(|read| (*mime, read));
        self.rest.iter().filter_map(read).collect()
    }

    /// Prepares a second read of the format the search passed over first, or of each type of `reads`
    /// ([`Self::prepare`]) it may still pass over first, for [`Self::check`] on the paste worker.
    /// Without [`FORMATS_ONLY`], as the first read asked for copied files too.
    fn prepare_again(&self, reads: &[PreparedRead], clipboard: &mut Clipboard) -> Vec<(Cow<'static, str>, PreparedAgain)> {
        let mimes: Vec<Cow<'static, str>> = match &self.passed {
            Some(passed) => vec![passed.mime.clone()],
            None => reads.iter().map(|(m, _)| *m).filter(|m| *m != EMF && art_command(m).is_some()).map(Cow::Borrowed).collect(),
        };
        mimes.into_iter().map(|mime| (mime.clone(), clipboard.try_read_later(&[&*mime]))).collect()
    }

    /// `f`, found by the search, as the paste takes it.
    fn paste(&self, f: Flavour) -> SystemPaste {
        if self.missed && (f.mime == RGBA8 || imports_as_image(f.mime)) { SystemPaste::Picture(f) } else { SystemPaste::Flavour(f) }
    }
}

/// The read of one format prepared for a paste, by its type, or why it couldn't be prepared.
type PreparedRead = (&'static str, Result<TryLaterRead, ClipboardError>);

/// The second read of a format, prepared for [`PassedOver::check`].
type PreparedAgain = Result<Option<TryLaterRead>, ClipboardError>;

/// What `again` reads; nothing when the clipboard no longer held the format as it was prepared.
fn read_again(again: PreparedAgain) -> Result<Option<Flavor>, ClipboardReadError> {
    Ok(again?.map_or(Ok(None), |read| read())?)
}

/// A read for a search ([`ArtSearch::find`]) that gives the first type it is asked for that one of
/// `reads` gives. A read that fails gives way to the next type, and its error comes back when none
/// of them reads; a clipboard the platform reports as busy or replaced stops the search.
fn read_prepared(mut reads: Vec<PreparedRead>) -> impl FnMut(&[&str]) -> Result<Option<Flavor>, ClipboardReadError> {
    move |mimes| {
        let mut first_error = None;
        for mime in mimes {
            let Some(i) = reads.iter().position(|(m, _)| m == mime) else { continue };
            match reads.swap_remove(i).1.and_then(|read| read()).map_err(ClipboardReadError::from) {
                Ok(Some(f)) => return Ok(Some(f)),
                Ok(None) => {}
                Err(e) if e.stops_paste() => return Err(e),
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        first_error.map_or(Ok(None), Err)
    }
}

/// A copy of one of [`COPIES`], decoded.
pub(crate) struct DecodedCopy {
    pub(crate) clip: Box<InternalClipboard>,
    /// What the paste drops.
    pub(crate) report: Report,
    /// What the colors were converted from, for a copy whose colors are converted as it is decoded.
    pub(crate) source: Option<CopySource>,
}

/// The Craft apps' objects ([`OBJECTS`]) as the clipboard held them, and the color spaces their
/// colors were converted into when they were decoded.
pub(crate) struct CopySource {
    objects: Flavor,
    destination: Arc<Cms>,
}

impl CopySource {
    /// Whether decoding the objects into `now` gives the colors they already have.
    pub(crate) fn converted_for(&self, now: &Arc<Cms>) -> bool {
        fn conversion(cms: &Cms) -> (&str, &str, Intent, bool) {
            let settings = cms.settings();
            (&settings.rgb, &settings.cmyk, settings.intent, settings.bpc)
        }
        let then = &self.destination;
        Arc::ptr_eq(then, now)
            || (conversion(then) == conversion(now) && [ProfileKind::Rgb, ProfileKind::Cmyk].iter().all(|kind| then.same_source_profile(now, *kind)))
    }

    /// The copy decoded again from the clipboard's own bytes, on any thread: each color is converted
    /// once, from the profile it was copied with into `now`.
    pub(crate) fn decode(self, now: &Arc<Cms>) -> Result<DecodedCopy, String> {
        decoded_copy(self.objects, now).map_err(|_| UNREADABLE.to_string())
    }
}

#[cfg(test)]
impl SystemPaste {
    /// The flavour to import; a test that offers no copy reads one.
    pub(crate) fn into_flavour(self) -> Flavour {
        match self {
            SystemPaste::Flavour(f) | SystemPaste::Picture(f) => f,
            SystemPaste::Copy(..) => panic!("a copy, not a flavour"),
            SystemPaste::Art(..) => panic!("art already read, not a flavour"),
        }
    }
}

/// What [`read_first`] read.
enum Got {
    Copy(DecodedCopy),
    Other(Option<Flavor>),
    /// A copy that doesn't decode, and none of the types after it.
    Undecodable,
}

/// The copy `f` holds when it is one of [`COPIES`] and decodes; `f` otherwise (a copy that doesn't
/// decode is logged).
fn decoded_copy(f: Flavor, destination: &Arc<Cms>) -> Result<DecodedCopy, Flavor> {
    let Some(mime) = COPIES.iter().find(|m| **m == f.mime) else { return Err(f) };
    match InternalClipboard::from_copy_in(mime, &f.data, destination) {
        Ok((clip, report)) => {
            let source = (*mime == OBJECTS).then(|| CopySource { objects: f, destination: Arc::clone(destination) });
            Ok(DecodedCopy { clip: Box::new(clip), report, source })
        }
        Err(e) => {
            log::warn!("the clipboard's {mime} can't be pasted: {e}");
            Err(f)
        }
    }
}

/// The first of `order` that `read` gives, a copy ([`COPIES`]) decoded, and the first copy that
/// gave way: one that doesn't decode gives way to the types after it.
fn read_first<E>(
    order: &[&str],
    read: &mut impl FnMut(&[&str]) -> Result<Option<Flavor>, E>,
    destination: &Arc<Cms>,
) -> Result<(Got, Option<PassedOver>), E> {
    let mut rest = order;
    let mut passed: Option<PassedOver> = None;
    loop {
        match read(rest)? {
            Some(f) if COPIES.contains(&&*f.mime) => {
                let after = rest.iter().position(|m| *m == f.mime).and_then(|i| rest.get(i + 1..)).unwrap_or_default();
                match decoded_copy(f, destination) {
                    Ok(copy) => return Ok((Got::Copy(copy), passed)),
                    Err(f) => passed.get_or_insert_with(|| PassedOver::new(&f)),
                };
                rest = after;
            }
            None if passed.is_some() => return Ok((Got::Undecodable, passed)),
            other => return Ok((Got::Other(other), passed)),
        }
    }
}

/// Whether `f` is the text of cells copied from a spreadsheet that pastes in place of the picture
/// beside it: a table of two or more rows ([`table_before_picture`]). Text that would load as SVG
/// ([`import_command`]) or that stands in for a picture ([`stands_in_for_a_picture`]) is not cells,
/// even with a tab in it.
fn is_cells(f: &Flavor) -> bool {
    if f.mime != TEXT {
        return false;
    }
    let text = String::from_utf8_lossy(&f.data);
    table_before_picture(&text) && !looks_like_svg(&text) && !stands_in_for_a_picture(&text)
}

/// `first`, the first flavor a paste found, or the text beside it when `first` is a PDF, an EPS or
/// an EMF and that text is cells copied from a spreadsheet ([`is_cells`]): a desktop spreadsheet
/// puts a picture of the cells beside their text. `text` reads the clipboard's text, only for such
/// a picture. Text that can't be read, as while another app holds the clipboard, leaves the picture:
/// it is read already.
fn cells_before_picture<E>(first: Option<Flavor>, text: impl FnOnce() -> Result<Option<Flavor>, E>) -> Option<Flavor> {
    match first {
        Some(picture) if may_picture_cells(&picture) => text().ok().flatten().filter(is_cells).or(Some(picture)),
        first => first,
    }
}

/// [`cells_before_picture`] for a paste that reads one captured offer with `read`, and whether the
/// text beside `first` is as old as the app's own unwritten copy: whether `check` finds it is the text
/// saved for that copy. With `unchecked`, the saved text couldn't be compared before, so the text is
/// also read beside FreeHand's data and legacy paths, which take no cells in their place.
fn cells_or_old_text(
    first: Option<Flavor>,
    read: &mut impl FnMut(&[&str]) -> Result<Option<Flavor>, ClipboardReadError>,
    unchecked: bool,
    check: &mut impl FnMut(&Flavor) -> bool,
) -> (Option<Flavor>, bool) {
    let mut old = false;
    let mut text = || read(&[TEXT]).inspect(|text| old = text.as_ref().is_some_and(&mut *check));
    let other_art = first.as_ref().is_some_and(|f| art_command(&f.mime).is_some() && !may_picture_cells(f));
    let first = if unchecked && other_art {
        // Text that can't be read, as beside a picture, leaves the art.
        let _ = text();
        first
    } else {
        cells_before_picture(first, text)
    };
    (first, old)
}

/// Whether `f` is a picture that a spreadsheet puts beside the cells it copies.
fn may_picture_cells(f: &Flavor) -> bool {
    [PDF, EPS, EMF].contains(&&*f.mime)
}

/// The forms of [`pasted_with_losses`] for one dropped feature and for any other count. `{first}`
/// is a [`feature_label`].
pub(crate) const PASTED_WITH_LOSSES: [&str; 2] = ["Pasted without {n} feature: {first}", "Pasted without {n} features: {first}"];

/// The [`feature_label`] of a feature this version has no words for.
pub(crate) const UNKNOWN_FEATURE: &str = "Unknown feature: {name}";

/// The status bar's line after a paste that dropped `n` features, the first of them `first`.
pub(crate) fn pasted_with_losses(n: usize, first: &str) -> String {
    let [one, other] = PASTED_WITH_LOSSES;
    crate::i18n::msg_n(n as u64, one, other, &[("first", first)])
}

/// What an objects paste couldn't keep, as the status bar names it: in English, and translated
/// where the status bar draws it ([`crate::i18n::note`]).
pub(crate) fn feature_label(feature: &Feature) -> String {
    let label = match feature {
        Feature::BlendMode => tl_later!("Blend modes"),
        Feature::Opacity => tl_later!("Opacity"),
        Feature::Isolate => tl_later!("Isolated blending"),
        Feature::Knockout => tl_later!("Knockout groups"),
        Feature::ClipGroup => tl_later!("Clipping masks"),
        Feature::MultipleFills => tl_later!("Multiple fills"),
        Feature::MultipleStrokes => tl_later!("Multiple strokes"),
        Feature::Gradient => tl_later!("Gradients"),
        Feature::RadialGradient => tl_later!("Radial gradients"),
        Feature::GradientMidpoint => tl_later!("Gradient midpoints"),
        Feature::CmykColour => tl_later!("CMYK colors"),
        Feature::LabColour => tl_later!("Lab colors"),
        Feature::SpotColour => tl_later!("Spot colors"),
        Feature::Profile => tl_later!("Color profiles"),
        Feature::StrokeAlign => tl_later!("Stroke alignment"),
        Feature::Dash => tl_later!("Dashed strokes"),
        Feature::Arrowheads => tl_later!("Arrowheads"),
        Feature::Image => tl_later!("Images"),
        Feature::ImageClip => tl_later!("Image clipping"),
        Feature::ImageLink => tl_later!("Linked images"),
        Feature::Swatch => tl_later!("Swatches"),
        Feature::Font => tl_later!("Fonts"),
        Feature::Text => tl_later!("Type"),
        Feature::TextOnPath => tl_later!("Type on a path"),
        Feature::ThreadedText => tl_later!("Threaded type"),
        Feature::TextColumns => tl_later!("Text columns"),
        Feature::TextInsets => tl_later!("Text insets"),
        Feature::VerticalAlign => tl_later!("Vertical alignment"),
        Feature::FirstBaseline => tl_later!("First baseline"),
        Feature::Tracking => tl_later!("Tracking"),
        Feature::Kerning => tl_later!("Kerning"),
        Feature::BaselineShift => tl_later!("Baseline shift"),
        Feature::CharScale => tl_later!("Character scaling"),
        Feature::TextStroke => tl_later!("Stroked type"),
        Feature::TextDecoration => tl_later!("Underline and strikethrough"),
        Feature::Caps => tl_later!("Capitals"),
        Feature::CharPosition => tl_later!("Superscript and subscript"),
        Feature::OpenTypeFeatures => tl_later!("OpenType features"),
        Feature::VariationAxes => tl_later!("Variable font axes"),
        Feature::TextAlign => tl_later!("Text alignment"),
        Feature::ParagraphSpacing => tl_later!("Paragraph spacing"),
        Feature::TabStops => tl_later!("Tab stops"),
        Feature::TabLeaders => tl_later!("Tab leaders"),
        Feature::RightToLeft => tl_later!("Right-to-left type"),
        Feature::Hyphenation => tl_later!("Hyphenation"),
        Feature::CharStyle => tl_later!("Character styles"),
        Feature::ParaStyle => tl_later!("Paragraph styles"),
        Feature::Table => tl_later!("Tables"),
        Feature::InlineTable => tl_later!("Tables in text"),
        Feature::MergedCells => tl_later!("Merged cells"),
        Feature::RowHeightRule => tl_later!("Row height rules"),
        Feature::UnknownNodeKind => tl_later!("Objects of an unknown kind"),
        Feature::UnknownPaint => tl_later!("Paint of an unknown kind"),
        Feature::UnknownTextFrame => tl_later!("Text frames of an unknown kind"),
        Feature::GradientShape => tl_later!("Gradient shapes"),
        Feature::ColourSpace => tl_later!("Color spaces"),
        Feature::FillRule => tl_later!("Fill rules"),
        Feature::StrokeCap => tl_later!("Stroke caps"),
        Feature::StrokeJoin => tl_later!("Stroke joins"),
        Feature::Leading => tl_later!("Leading"),
        Feature::TextDirection => tl_later!("Text direction"),
        Feature::ImageFormat => tl_later!("Image formats"),
        Feature::Other(name) => match requirement(name) {
            Some(Requirement::Effects) => tl_later!("Effects"),
            Some(Requirement::OpacityMask) => tl_later!("Opacity masks"),
            Some(Requirement::PaintBlend) => tl_later!("Paint blend modes"),
            Some(Requirement::PaintOrder) => tl_later!("Paint order"),
            Some(Requirement::ContainerPaint) => tl_later!("Paint on groups, images, or text"),
            Some(Requirement::Pattern) => tl_later!("Patterns"),
            Some(Requirement::FreeformGradient) => tl_later!("Freeform gradients"),
            Some(Requirement::ContourGradient) => tl_later!("Contour gradients"),
            Some(Requirement::ConicGradient) => tl_later!("Conic gradients"),
            Some(Requirement::DiamondGradient) => tl_later!("Diamond gradients"),
            Some(Requirement::GradientSpread) => tl_later!("Gradient spread"),
            Some(Requirement::GradientMethod) => tl_later!("Gradient interpolation"),
            Some(Requirement::GradientMidpoints) => tl_later!("Smooth gradient midpoints"),
            Some(Requirement::StrokeGradient) => tl_later!("Gradients on strokes"),
            Some(Requirement::Brush) => tl_later!("Brushes"),
            Some(Requirement::WidthProfile) => tl_later!("Width profiles"),
            Some(Requirement::DashCorners) => tl_later!("Dash corner alignment"),
            Some(Requirement::ArrowheadShape) => tl_later!("Arrowhead shapes"),
            Some(Requirement::ArrowheadTip) => tl_later!("Arrowhead tip alignment"),
            Some(Requirement::ArrowheadSubpath) => tl_later!("Arrowhead subpaths"),
            Some(Requirement::LiveObject) => tl_later!("Live objects"),
            Some(Requirement::Text) => tl_later!("Text"),
            Some(Requirement::VerticalText) => tl_later!("Vertical text"),
            Some(Requirement::CharRotation) => tl_later!("Character rotation"),
            Some(Requirement::EastAsianType) => tl_later!("East Asian typography"),
            Some(Requirement::MiddleEasternType) => tl_later!("Middle Eastern typography"),
            Some(Requirement::Ruby) => tl_later!("Ruby annotations"),
            Some(Requirement::TextLayout) => tl_later!("Text layout options"),
            Some(Requirement::Lists) => tl_later!("Lists"),
            Some(Requirement::InlineArt) => tl_later!("Inline artwork"),
            Some(Requirement::GlyphAlternate) => tl_later!("Alternate glyphs"),
            Some(Requirement::FontHeight) => tl_later!("Font height reference"),
            Some(Requirement::FileFonts) => tl_later!("Document fonts"),
            Some(Requirement::CharStrokeStyle) => tl_later!("Character stroke styles"),
            Some(Requirement::AreaTypeOptions) => tl_later!("Area text options"),
            Some(Requirement::PathTypeOptions) => tl_later!("Text on a path options"),
            Some(Requirement::TextWrap) => tl_later!("Text wrap"),
            Some(Requirement::TypePathPaint) => tl_later!("Paint on text paths"),
            Some(Requirement::ImagePixels) => tl_later!("Image pixels"),
            Some(Requirement::ImageColorize) => tl_later!("Image colorization"),
            Some(Requirement::ImageColorMask) => tl_later!("Image color masks"),
            Some(Requirement::ImageDistort) => tl_later!("Image distortion"),
            Some(Requirement::ImagePixelated) => tl_later!("Pixelated image rendering"),
            Some(Requirement::ClipPaint) => tl_later!("Paint on clipping paths"),
            Some(Requirement::ClipOverlap) => tl_later!("Clipping by overlap"),
            Some(Requirement::Perspective) => tl_later!("Perspective projection"),
            None => return unknown_feature(name),
        },
        other => return unknown_feature(other.name()),
    };
    label.to_string()
}

/// A feature named only by the payload's wire name: a later version's feature or one the sending
/// app named itself. The name shows with its control characters left out.
fn unknown_feature(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    crate::i18n::fmt(UNKNOWN_FEATURE, &[("name", &name)])
}

/// Reads formats from the same clipboard snapshot on the paste worker.
pub type DeferredClipboardRead = Box<dyn FnMut(&[&str]) -> Result<Option<Flavor>, ClipboardReadError> + Send>;

/// A format read failure or an invalidated clipboard offer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardReadError {
    /// A format could not be read.
    Read(ClipboardError),
    /// Another clipboard offer replaced the captured offer.
    OfferChanged,
}

impl ClipboardReadError {
    /// Whether another format attempt must stop.
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::OfferChanged | Self::Read(ClipboardError::Busy))
    }

    /// Whether the paste must stop: [`Self::is_terminal`], or a changed offer that a portable backend
    /// reports through the platform's string error.
    fn stops_paste(&self) -> bool {
        self.is_terminal() || matches!(self, Self::Read(ClipboardError::Other(message)) if message == OFFER_CHANGED)
    }

    /// The platform error for callers without a captured-offer interface.
    pub fn into_platform(self) -> ClipboardError {
        match self {
            Self::Read(error) => error,
            Self::OfferChanged => ClipboardError::Other(Self::OfferChanged.to_string()),
        }
    }
}

impl From<ClipboardError> for ClipboardReadError {
    fn from(error: ClipboardError) -> Self {
        Self::Read(error)
    }
}

impl From<String> for ClipboardReadError {
    fn from(message: String) -> Self {
        Self::Read(ClipboardError::Other(message))
    }
}

impl From<&str> for ClipboardReadError {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

impl std::fmt::Display for ClipboardReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(ClipboardError::Busy) => f.write_str(BUSY),
            Self::Read(error) => std::fmt::Display::fmt(error, f),
            Self::OfferChanged => f.write_str(OFFER_CHANGED),
        }
    }
}

/// Takes a snapshot for `mimes`. Returns `None` if the clipboard has none of the formats. A read
/// that asks for [`FORMATS_ONLY`] too takes no copied file.
pub type PrepareClipboardRead = Box<dyn Fn(&[&str]) -> Option<DeferredClipboardRead>>;

/// Reads the first of the formats at once ([`crate::Services::clipboard_check`]).
pub type CheckClipboard = Box<dyn Fn(&[&str]) -> Result<Option<Flavor>, ClipboardReadError>>;

/// What became of a clipboard offer captured as a paste was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OfferState {
    /// The clipboard still holds it, was emptied since, or can't tell.
    Kept,
    /// Another copy replaced it, with the text read from the clipboard, or `None` if no text could be read.
    Replaced(Option<Vec<u8>>),
    /// The last read on this thread took a file that was copied as the paste was given.
    File,
}

/// Checks a captured offer on the same thread as the deferred read.
pub type CheckOffer = Box<dyn Fn() -> OfferState + Send>;

/// Captures the clipboard's offer without reading its data ([`crate::Services::clipboard_offer`]).
/// Returns `None` when the platform can't identify the offer.
pub type CaptureOffer = Box<dyn Fn() -> Option<CheckOffer>>;

/// The offer captured as a paste was given, and the text read from it then.
#[derive(Clone, Default)]
struct PastedOffer {
    check: Option<Arc<Mutex<CheckOffer>>>,
    text: Held,
}

impl PastedOffer {
    /// Keeps the text `read` gave as the paste was given, for [`Self::checked`]. A copy made between
    /// the capture and this read counts as the one the paste was given for: an app that puts its copy
    /// on the clipboard again when it is asked for the text looks the same.
    fn keep_text(&mut self, read: &Result<Option<Flavor>, ClipboardError>) {
        if self.check.is_some() {
            self.text = read.as_ref().ok().and_then(Option::as_ref).map(|f| f.data.clone());
        }
    }

    fn checked(&self, read: TryLaterRead) -> TryLaterRead {
        let Some(check) = self.check.clone() else { return read };
        let text = self.text.clone();
        Box::new(move || Self::verify(&check, &text, read, |flavor| flavor))
    }

    fn checked_with_text(&self, read: TryLaterReadWithText) -> TryLaterReadWithText {
        let Some(check) = self.check.clone() else { return read };
        let text = self.text.clone();
        Box::new(move || Self::verify(&check, &text, read, |found| &found.flavor))
    }

    /// Checks the offer before and after the read so a replacement can be detected even if the
    /// read empties the clipboard. Keeps busy errors, held text, and results from copied files.
    fn verify<T>(
        check: &Mutex<CheckOffer>,
        text: &Held,
        read: impl FnOnce() -> Result<Option<T>, ClipboardError>,
        flavor: impl Fn(&T) -> &Flavor,
    ) -> Result<Option<T>, ClipboardError> {
        let check = || check.lock().unwrap_or_else(std::sync::PoisonError::into_inner)();
        let before = check();
        let result = read();
        if matches!(result, Err(ClipboardError::Busy)) {
            return result;
        }
        if let Ok(Some(found)) = &result {
            let found = flavor(found);
            if found.mime == TEXT && text.as_ref() == Some(&found.data) {
                return result;
            }
        }
        let after = check();
        if after != OfferState::File
            && [before, after].into_iter().any(|state| matches!(state, OfferState::Replaced(now) if now.is_none() || &now != text))
        {
            return Err(ClipboardReadError::OfferChanged.into_platform());
        }
        result
    }
}

#[cfg(any(windows, test))]
type ShortcutOffer = std::sync::Arc<dyn Fn(&[&str]) -> Option<DeferredClipboardRead> + Send + Sync>;

#[cfg(any(windows, test))]
type ShortcutOffers = Vec<(u64, ShortcutOffer)>;

/// Saves a shortcut's clipboard offer under the input time the runtime reports in `Fired::time`.
#[cfg(any(windows, test))]
pub fn remember_shortcut_offer(ctx: &egui::Context, time: f64, offer: impl Fn(&[&str]) -> Option<DeferredClipboardRead> + Send + Sync + 'static) {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<ShortcutOffers>(egui::Id::unique("vectorcraft.clipboard.shortcut_offers"))
            .push((time.to_bits(), std::sync::Arc::new(offer)));
    });
}

/// Clears offers after the app has dispatched the runtime's frame output.
#[cfg(any(windows, test))]
pub fn clear_shortcut_offers(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove::<ShortcutOffers>(egui::Id::unique("vectorcraft.clipboard.shortcut_offers")));
}

/// Returns the captured offer for a paste key.
#[cfg(any(windows, test))]
pub(crate) fn shortcut_offer(ctx: &egui::Context, time: f64) -> Option<PrepareClipboardRead> {
    let offer = ctx.data_mut(|data| {
        let offers = data.get_temp_mut_or_default::<ShortcutOffers>(egui::Id::unique("vectorcraft.clipboard.shortcut_offers"));
        offers.iter().find(|(at, _)| *at == time.to_bits()).map(|(_, offer)| std::sync::Arc::clone(offer))
    })?;
    Some(Box::new(move |mimes| offer(mimes)))
}

/// A Copy or Cut whose formats could not be written ([`VectorcraftApp::unwritten_copy_unchecked`]).
pub(crate) struct UnwrittenCopy<'a> {
    /// The copy's number ([`VectorcraftApp::forget_unwritten_copy`]).
    pub(crate) copied: u64,
    /// The clipboard's text when the write failed.
    pub(crate) held: Option<&'a [u8]>,
    /// The text of the copy's formats, if they have text.
    pub(crate) text: Option<&'a str>,
}

/// Prepares a text-only read from the offer captured for a keyboard paste.
#[cfg(any(windows, test))]
pub(crate) fn shortcut_paste_text(ctx: &egui::Context, arrival: f64) -> Option<Option<DeferredClipboardRead>> {
    shortcut_offer(ctx, arrival).map(|offer| offer(&[TEXT]))
}

/// Where a paste went as it came ([`VectorcraftApp::paste_origin`]), for a host that reads its file later.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PasteOrigin {
    /// The document shown then ([`vectorcraft_engine::DocState::uid`]); `None` with no document open or behind the Home
    /// screen.
    pub(crate) document: Option<u64>,
    /// Whether a drawing tool's open value box had the keyboard.
    pub value_box: bool,
    /// Whether a modal dialog or a menu had the keys ([`VectorcraftApp::dialog_has_keys`]).
    pub(crate) dialog: bool,
    /// Whether a text field or the Type tool had the keyboard ([`VectorcraftApp::pastes_into_text`]).
    pub(crate) text: bool,
}

/// Reads (and decodes) what a paste takes off the UI thread and reports whether the text saved after
/// a failed write changed.
pub(crate) type MakeFlavour = Box<dyn FnOnce() -> (Result<Option<SystemPaste>, String>, bool) + Send>;

// Portable backends carry this terminal error through the platform's string error.
const OFFER_CHANGED: &str = "the system clipboard changed. Try pasting again.";

/// Why a paste failed while another app held the clipboard open ([`ClipboardError::Busy`]).
const BUSY: &str = "another app is using the clipboard. Try pasting again.";

/// The message Paste shows when a clipboard read fails.
pub(crate) const UNREADABLE: &str = "what was copied could not be read";

/// [`UNREADABLE`], with the clipboard's own reason in the log.
fn unreadable(why: impl std::fmt::Display) -> String {
    log::debug!("the clipboard's copy can't be read: {why}");
    UNREADABLE.to_string()
}

/// Preserve the busy and changed-offer messages. Other failures report [`UNREADABLE`].
fn read_failed(e: ClipboardError) -> String {
    match e {
        ClipboardError::Busy => BUSY.to_string(),
        ClipboardError::Other(message) if message == OFFER_CHANGED => message,
        e => unreadable(e),
    }
}

/// [`engine_flavour`] for a read of what another app copied: a raw bitmap that can't be made a PNG
/// can't be read ([`UNREADABLE`]); a type the engine has no name for is nothing to paste.
fn pasted_flavour(f: Flavor) -> Result<Option<Flavour>, String> {
    let raw = f.mime == RGBA8;
    match engine_flavour(f) {
        None if raw => Err(unreadable("the copied bitmap is cut short")),
        f => Ok(f),
    }
}

/// The text on `cb`; nothing when it holds none or can't be read.
fn held_text(cb: &mut Clipboard) -> Held {
    cb.read(&[TEXT]).ok().flatten().map(|f| f.data)
}

/// Evidence that a picture and the text beside it are one copy, before one of them pastes in place
/// of the other.
enum CopyCheck {
    Unchanged,
    Copied,
    Text(Held),
    Unreadable(ClipboardError),
}

impl CopyCheck {
    fn verify(self, text: &[u8]) -> Result<(), String> {
        match self {
            Self::Unchanged => Ok(()),
            Self::Text(now) if now.as_deref() == Some(text) => Ok(()),
            Self::Unreadable(error) => Err(read_failed(error)),
            Self::Copied | Self::Text(_) => Err(ClipboardReadError::OfferChanged.to_string()),
        }
    }
}

/// The engine's flavour for one the platform clipboard read. A raw bitmap ([`RGBA8`]) is encoded as
/// PNG, which `clipboard.importImage` reads; a bitmap a backend already encoded keeps its own
/// `image/*` type. A type the engine has no name for is dropped.
pub(crate) fn engine_flavour(f: Flavor) -> Option<Flavour> {
    if f.mime == RGBA8 {
        return rgba8_png(&f.data);
    }
    let own = [PRIVATE, OBJECTS, TEXT, SVG, PDF, EPS, EMF, AICB, AI, DXF, DWG, HPGL, PNG].into_iter().chain(FREEHAND).find(|m| *m == f.mime);
    let mime = own.or(match f.mime {
        Cow::Borrowed(m) if m.starts_with("image/") => Some(m),
        _ => None,
    })?;
    Some(Flavour { mime, data: f.data })
}

/// [`engine_flavour`] for a paste whose bitmap is read off the UI thread: a raw bitmap ([`RGBA8`])
/// stays raw, and [`read_bitmap`] reads its pixels as they are instead of encoding and decoding them.
fn deferred_flavour(f: Flavor) -> Option<Flavour> {
    if f.mime == RGBA8 {
        return Some(Flavour { mime: RGBA8, data: f.data });
    }
    engine_flavour(f)
}

/// Do the pixels of a raw bitmap ([`RGBA8`]) fill the size its header gives, as [`rgba8_image`]
/// requires? The pixels are not copied.
fn rgba8_fits(data: &[u8]) -> bool {
    let Some(([w0, w1, w2, w3, h0, h1, h2, h3], pixels)) = data.split_first_chunk::<8>() else { return false };
    let (width, height) = (u32::from_le_bytes([*w0, *w1, *w2, *w3]), u32::from_le_bytes([*h0, *h1, *h2, *h3]));
    rgba8_len(width, height).is_some_and(|n| n <= pixels.len())
}

/// The byte count of `width` × `height` RGBA8 pixels; `None` for an empty size or one that
/// overflows.
fn rgba8_len(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 {
        return None;
    }
    let n = u64::from(width).checked_mul(u64::from(height))?.checked_mul(4)?;
    usize::try_from(n).ok()
}

/// The bitmap of `f`, a flavour that imports as an image ([`imports_as_image`]), read as
/// `clipboard.importImage` reads it, and the type `clipboard.importImage` is given for it. A raw
/// bitmap ([`RGBA8`]) is read from its pixels ([`read_pixels`]); other types are decoded from their
/// bytes ([`read_image`]).
pub(crate) fn read_bitmap(f: Flavour) -> (&'static str, Result<ImageRead, String>) {
    if f.mime != RGBA8 {
        return (f.mime, read_image(&f.data).map_err(|e| e.to_string()));
    }
    let read = rgba8_image(f.data).ok_or_else(|| "the copied bitmap is cut short".to_string());
    (PNG, read.and_then(|img| read_pixels(img).map_err(|e| e.to_string())))
}

/// A raw bitmap (width and height as little-endian `u32`s, then straight RGBA8 pixels) as an
/// image; `None` when the size is empty or the pixels don't fill it. Bytes past the pixels are
/// dropped.
fn rgba8_image(mut data: Vec<u8>) -> Option<image::RgbaImage> {
    let (header, _) = data.split_first_chunk::<8>()?;
    let [w0, w1, w2, w3, h0, h1, h2, h3] = *header;
    let (width, height) = (u32::from_le_bytes([w0, w1, w2, w3]), u32::from_le_bytes([h0, h1, h2, h3]));
    let len = rgba8_len(width, height)?;
    data.drain(..8);
    data.truncate(len);
    image::RgbaImage::from_raw(width, height, data)
}

/// A raw bitmap (width and height as little-endian `u32`s, then straight RGBA8 pixels) as a PNG flavour.
fn rgba8_png(data: &[u8]) -> Option<Flavour> {
    let img = rgba8_image(data.to_vec())?;
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(Flavour { mime: PNG, data: png })
}

/// Text that only names a picture (its address, or its image markup), or is blank (some hosts put
/// it beside a copied picture), is not the paste: the picture beside it is.
fn stands_in_for_a_picture(text: &str) -> bool {
    text.trim().is_empty() || names_a_picture(text)
}

/// Whether `f` is text that stands in for a picture ([`stands_in_for_a_picture`]).
fn is_picture_stand_in(f: &Flavour) -> bool {
    f.mime == TEXT && stands_in_for_a_picture(&String::from_utf8_lossy(&f.data))
}

fn choose_paste_flavour<E>(first: Option<Flavor>, picture: impl FnOnce(&Flavour) -> Result<Option<Flavour>, E>) -> Result<Option<Flavour>, E> {
    let Some(f) = first.and_then(deferred_flavour) else { return Ok(None) };
    if is_picture_stand_in(&f)
        && let Some(p) = picture(&f)?
    {
        return Ok(Some(p));
    }
    Ok(Some(f))
}

fn deferred_picture(picture: Flavor) -> Option<Flavour> {
    deferred_flavour(picture).filter(|p| p.mime != RGBA8 || rgba8_fits(&p.data))
}

/// Checks saved text, reads a copy ([`COPIES`]), art ([`ArtSearch`]) or text in paste order (a
/// spreadsheet's cells before the picture of them, [`cells_before_picture`]), and reads the bitmap
/// if text stands in for it.
fn defer_system_flavour(mut read: DeferredClipboardRead, held: Option<Held>, destination: Arc<Cms>) -> MakeFlavour {
    Box::new(move || {
        let mut forget = false;
        let flavour = (|| {
            let mut first_error = None;
            if let Some(held) = &held {
                match read(&[TEXT]) {
                    Ok(now) => {
                        let now = now.map(|f| f.data);
                        if &now == held {
                            return Ok(None);
                        }
                        forget = now.is_some();
                    }
                    Err(error) if error.is_terminal() => return Err(error.to_string()),
                    Err(error) => first_error = Some(error),
                }
            }
            let saved_text = held.as_ref().filter(|_| first_error.is_some());
            let mut check_recovered_text = |f: &Flavor| {
                let Some(saved) = saved_text.filter(|_| f.mime == TEXT) else { return false };
                let matches = saved.as_deref() == Some(f.data.as_slice());
                forget |= !matches;
                matches
            };
            let mut matched_saved_text = false;
            let mut undecodable = false;
            // The text beside a picture is the saved text: the picture is as old, whichever would paste.
            let mut picture_is_old = false;
            let at_once = non_bitmap_paste_order();
            let mut search = ArtSearch::new(&at_once);
            // Every read here is of one captured offer, so nothing is read again to check it.
            let first = read_first(&at_once, &mut read, &destination).map(|(got, _)| match got {
                Got::Other(first) => {
                    let (first, old) = cells_or_old_text(first, &mut read, saved_text.is_some(), &mut check_recovered_text);
                    picture_is_old = old;
                    Got::Other(first)
                }
                got => got,
            });
            if picture_is_old {
                return Ok(None);
            }
            let first = match first {
                Ok(Got::Copy(copy)) => return Ok(Some(SystemPaste::Copy(copy))),
                Ok(Got::Undecodable) => {
                    undecodable = true;
                    Ok(Found::Nothing)
                }
                Ok(Got::Other(first)) => search.find(first, &mut read),
                Err(error) => Err(error),
            };
            match first {
                Ok(Found::Art(art)) => return Ok(Some(SystemPaste::Art(art))),
                Ok(Found::Flavour(f)) if check_recovered_text(&f) => matched_saved_text = true,
                Ok(Found::Flavour(f)) => {
                    if let Some(f) = engine_flavour(f).filter(|f| !is_picture_stand_in(f)) {
                        return Ok(Some(search.paste(f)));
                    }
                }
                Ok(Found::Nothing) => {}
                Err(error) if error.is_terminal() => return Err(error.to_string()),
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
            let first = read(&search.widen()).map(|first| {
                let (first, old) = cells_or_old_text(first, &mut read, saved_text.is_some(), &mut check_recovered_text);
                picture_is_old = old;
                first
            });
            if picture_is_old {
                return Ok(None);
            }
            let first = match first.and_then(|first| search.find(first, &mut read)) {
                Ok(Found::Art(art)) => return Ok(Some(SystemPaste::Art(art))),
                Ok(Found::Flavour(f)) => Ok(Some(f)),
                Ok(Found::Nothing) => Ok(None),
                Err(error) => Err(error),
            };
            let selected = first.and_then(|first| {
                if first.as_ref().is_some_and(check_recovered_text) {
                    matched_saved_text = true;
                    read(&[BITMAP]).map(|picture| picture.and_then(deferred_picture))
                } else {
                    choose_paste_flavour(first, |_| match read(&[BITMAP]) {
                        Ok(picture) => Ok(picture.and_then(deferred_picture)),
                        Err(error) if error.is_terminal() => Err(error),
                        Err(_) => Ok(None),
                    })
                }
            });
            match selected {
                Ok(Some(f)) => Ok(Some(search.paste(f))),
                Err(error) if error.is_terminal() => Err(error.to_string()),
                _ if matched_saved_text && !forget => Ok(None),
                // A copy was on offer: the internal clipboard is not what the clipboard holds.
                Ok(None) if (undecodable || search.missed) && first_error.is_none() => Err(unreadable("no copy on offer can be read")),
                Ok(None) => first_error.map_or(Ok(None), |error| Err(error.to_string())),
                Err(error) => Err(first_error.unwrap_or(error).to_string()),
            }
        })();
        (flavour, forget)
    })
}

fn non_bitmap_paste_order() -> Vec<&'static str> {
    PASTE_ORDER.into_iter().filter(|m| !imports_as_image(m)).collect()
}

/// What a failed write of a Copy's or Cut's formats left.
struct Unwritten {
    /// The system clipboard's text after the write failed.
    held: Held,
    /// The text of the formats, if they have text.
    text: Option<String>,
    /// The system clipboard's change counter after the write failed, on a host that has one
    /// ([`crate::Services::clipboard_changes`]).
    changes: Option<u64>,
    /// The formats on offer after the write failed, by name, on a host without a change counter
    /// ([`VectorcraftApp::offered_formats`]). `None` when they could not be listed although the write left some.
    offer: Option<Vec<String>>,
}

/// What a Copy or Cut notes of the system clipboard, to tell whether another app copied before its formats are written.
/// Reading the text can wait for the app that holds it, so it is read only without a change counter.
#[derive(PartialEq)]
struct ClipboardMark {
    /// Its change counter, on a host that has one ([`crate::Services::clipboard_changes`]).
    changes: Option<u64>,
    /// Its text, on other hosts.
    text: Held,
}

/// What the system clipboard held at one moment, to tell a later copy by.
#[derive(PartialEq)]
enum SystemState {
    /// It could not be read.
    Unread,
    /// Nothing a paste takes: whatever comes next is a new copy.
    Nothing,
    /// Its change counter, on a host that has one ([`crate::Services::clipboard_changes`]).
    Changes(u64),
    /// On other hosts, the type and [`hash_of`] of its text or, with no text but blanks, of the
    /// copied files' paths, else of the first format a paste reads. The same content copied again
    /// looks the same.
    Content(Cow<'static, str>, u64),
}

/// How many texts and pictures were copied through egui so far this frame.
fn egui_copies(ctx: &egui::Context) -> usize {
    ctx.output(|o| o.commands.iter().filter(|c| matches!(c, egui::OutputCommand::CopyText(_) | egui::OutputCommand::CopyImage(_))).count())
}

/// The last `clipboard.import*` command run in the app, a batch or a script
/// ([`VectorcraftApp::note_clipboard_import`]).
struct Imported {
    /// [`vectorcraft_engine::cmd::clipboard::ImportStamp::number`].
    number: u64,
    /// What the system clipboard held then, or since if nothing was copied.
    system: SystemState,
    /// The formats on offer then, by name, on a host without a change counter; empty when not known.
    offer: Vec<String>,
    /// The number of the egui pass the import ran in, and how many copies through egui
    /// ([`egui_copies`]) that pass held before it: they are written as it ends, but are older.
    queued_before: (u64, usize),
    /// Something was copied after the import: Paste reads the system clipboard again.
    replaced: bool,
}

/// The Copy or Cut whose formats go to the system clipboard ([`VectorcraftApp::publish_clipboard`]).
#[derive(Default)]
pub(crate) struct Publishing {
    /// The last `clipboard.import*` command.
    imported: Option<Imported>,
    /// The number of the latest Copy or Cut, raised by one when a copy through egui drops the
    /// formats not written yet. Only the formats of the Copy or Cut with this number are made and
    /// written.
    latest: Arc<AtomicU64>,
    /// The latest one's formats wait to be written.
    pending: bool,
    /// The latest one's formats could not be written.
    unwritten: Option<Unwritten>,
    /// The status bar's message when the latest one ran, with [`crate::state::UiState::status_sets`]
    /// then. Its formats' notes replace the message only while the status bar still shows it and
    /// nothing has set the status since.
    status: (String, u64),
    /// The status bar's message the latest Copy or Cut with notes left, with
    /// [`crate::state::UiState::status_sets`] then.
    notes_status: Option<(String, u64)>,
    /// A message that no Copy or Cut's notes replace while the status bar shows it (a recording's
    /// limit, which is named once), with [`crate::state::UiState::status_sets`] then.
    kept: Option<(String, u64)>,
}

impl Publishing {
    /// Whether the latest Copy or Cut still has formats waiting to be written to the system clipboard.
    pub(crate) fn is_pending(&self) -> bool {
        self.pending
    }

    /// The number of the latest Copy or Cut: it changes with each Copy or Cut, and with each copy
    /// through egui that drops the formats not written yet.
    pub(crate) fn latest(&self) -> u64 {
        self.latest.load(Ordering::SeqCst)
    }

    /// `ui`'s status bar message is the one the latest Copy or Cut left, which its formats' notes
    /// may replace.
    pub(crate) fn ran_with_status(&mut self, ui: &crate::state::UiState) {
        ui.status.clone_into(&mut self.status.0);
        self.status.1 = ui.status_sets;
    }

    /// Does `ui`'s status bar still show the message the latest Copy or Cut left, with nothing
    /// setting the status since?
    fn shows_status(&self, ui: &crate::state::UiState) -> bool {
        let kept = self.kept.as_ref().is_some_and(|(s, sets)| ui.status == *s && ui.status_sets == *sets);
        !kept && ui.status == self.status.0 && ui.status_sets == self.status.1
    }

    /// `ui`'s status bar message stays while it shows: no Copy or Cut's notes replace it.
    pub(crate) fn keep_status(&mut self, ui: &crate::state::UiState) {
        self.kept = Some((ui.status.clone(), ui.status_sets));
    }

    /// Does `ui`'s status bar show the notes of a Copy's or Cut's formats ([`show_copy_notes`]),
    /// with nothing setting the status since?
    pub(crate) fn shows_notes(&self, ui: &crate::state::UiState) -> bool {
        self.notes_status.as_ref().is_some_and(|(status, sets)| *status == ui.status && *sets == ui.status_sets)
    }

    /// Is the latest Copy or Cut one whose formats could not be written to `cb`, with nothing
    /// copied since ([`VectorcraftApp::holds_unwritten_copy`])? Different text read from `cb` shows
    /// a later copy: the record of the failed write is then dropped, so the clipboard holding the
    /// older text again later does not bring it back. Text that could not be read keeps the record.
    /// While another app holds the clipboard open, nothing shows what it holds: an error, and the
    /// record stays.
    fn holds_unwritten(&mut self, cb: &mut Clipboard) -> Result<bool, String> {
        let Some(unwritten) = &self.unwritten else { return Ok(false) };
        let now = unless_busy(cb.read(&[TEXT]))?.map(|f| f.data);
        if now == unwritten.held {
            return Ok(true);
        }
        if now.is_some() {
            self.unwritten = None;
        }
        Ok(false)
    }

    /// The egui pass number `pass` ends with `copies` copies through egui, which are written now. One
    /// made after the last import replaces it. Ones made before it in the same pass are older: the
    /// import is then compared with what the clipboard holds once they are written.
    fn end_frame_with_copies(&mut self, pass: u64, copies: usize) {
        let Some(imported) = &mut self.imported else { return };
        let (import_pass, before) = imported.queued_before;
        if import_pass != pass || copies > before {
            imported.replaced = true;
        } else {
            (imported.system, imported.offer) = (SystemState::Unread, vec![]);
        }
    }

    /// Text or a picture was copied in VectorCraft after the last import: Paste takes that.
    fn replace_import(&mut self) {
        if let Some(imported) = &mut self.imported {
            imported.replaced = true;
        }
    }

    /// Clears a failed write if the paste that read changed text followed the latest copy.
    pub(crate) fn forget_unwritten(&mut self, copied: u64) {
        if self.latest() == copied {
            self.unwritten = None;
        }
    }
}

/// The status bar's line after a Copy (or with `cut`, a Cut) whose formats have `n` notes, the
/// first of them `first`.
pub(crate) fn copied_with_notes(cut: bool, n: usize, first: &str) -> String {
    let (one, other) = if cut {
        ("Cut with {n} note: {first}", "Cut with {n} notes: {first}")
    } else {
        ("Copied with {n} note: {first}", "Copied with {n} notes: {first}")
    };
    crate::i18n::msg_n(n as u64, one, other, &[("first", first)])
}

/// The status bar's line after a paste with `n` notes, such as parts of the read art left out or
/// simplified, the first of them `first`.
pub(crate) fn pasted_with_notes(n: usize, first: &str) -> String {
    crate::i18n::msg_n(n as u64, "Pasted with {n} note: {first}", "Pasted with {n} notes: {first}", &[("first", first)])
}

/// Show a Copy's (or with `cut`, a Cut's) formats' `notes` in the status bar: the first of them
/// and how many there are, with the rest for the message's hover. Without notes, the message an
/// earlier Copy's or Cut's notes left is cleared while nothing has set the status since, and any
/// other message stays.
pub(crate) fn show_copy_notes(app: &mut VectorcraftApp, cut: bool, notes: Vec<String>) {
    let left = app.clipboard_publishing.notes_status.take();
    crate::io::clear_notes_left(app, left);
    let Some(first) = notes.first() else { return };
    let status = copied_with_notes(cut, notes.len(), first);
    crate::io::show_with_notes(app, status, notes);
    app.clipboard_publishing.notes_status = Some((app.ui.status.clone(), app.ui.status_sets));
}

/// Does a flavour of type `mime` load with `clipboard.importImage` ([`import_command`])?
pub(crate) fn imports_as_image(mime: &str) -> bool {
    art_command(mime).is_none() && ![PRIVATE, OBJECTS, TEXT, SVG, PDF, AI, DXF, DWG, HPGL].contains(&mime)
}

/// What a read of the system clipboard gave, for a read whose other failures read as nothing. A
/// busy clipboard (another app holds it open) is the paste's error instead: what another app
/// copied may be newer than the internal clipboard.
fn unless_busy<T>(read: Result<Option<T>, ClipboardError>) -> Result<Option<T>, String> {
    match read {
        Err(ClipboardError::Busy) => Err(BUSY.to_string()),
        read => Ok(read.ok().flatten()),
    }
}

/// `params` with `center`, or without one when there is no view to center on: the commands then use
/// their default, and refuse a null.
fn centered(mut params: Value, center: Option<[f64; 2]>) -> Value {
    if let Some(center) = center {
        params["center"] = json!(center);
    }
    params
}

/// The command (and its params) that loads `f` into the internal clipboard, centered on `center`.
pub(crate) fn import_command(f: &Flavour, center: Option<[f64; 2]>) -> (&'static str, Value) {
    let b64 = || vectorcraft_format::base64_encode(&f.data);
    if let Some(cmd) = art_command(f.mime) {
        return (cmd, centered(json!({ "dataBase64": b64() }), center));
    }
    let (cmd, params) = match f.mime {
        TEXT => {
            let text = String::from_utf8_lossy(&f.data);
            if looks_like_svg(&text) { ("clipboard.importSvg", json!({ "svg": text })) } else { ("clipboard.importText", json!({ "text": text })) }
        }
        SVG => ("clipboard.importSvg", json!({ "dataBase64": b64() })),
        PDF => ("clipboard.importPdf", json!({ "dataBase64": b64() })),
        AI => ("clipboard.importPdf", json!({ "dataBase64": b64(), "editingData": true })),
        DXF => ("clipboard.importCad", json!({ "dataBase64": b64(), "format": "dxf" })),
        DWG => ("clipboard.importCad", json!({ "dataBase64": b64(), "format": "dwg" })),
        HPGL => ("clipboard.importCad", json!({ "dataBase64": b64(), "format": "hpgl" })),
        mime => ("clipboard.importImage", json!({ "dataBase64": b64(), "mime": mime })),
    };
    (cmd, centered(params, center))
}

impl VectorcraftApp {
    /// A Type paste may reuse its saved styled runs only while our copy still owns the clipboard.
    /// Pending formats also belong to that copy; a host that reads its clipboard only inside a paste
    /// event has no way to tell, so its copy is taken as ours.
    pub(crate) fn type_paste_has_our_clipboard(&mut self) -> bool {
        self.clipboard_publishing.pending
            || self.unwritten_clipboard_text().is_some()
            || !self.clipboard.readable_any_time()
            || self.clipboard.own_copy::<InternalClipboard>().is_some()
    }

    /// Is the latest Copy or Cut one whose formats could not be written to the system clipboard,
    /// with nothing copied since? Paste then takes the internal clipboard, and a paste into type or
    /// a text field takes that copy's text (nothing when its formats have no text), until another
    /// app copies something. A copy is noticed when it moves the clipboard's change counter
    /// ([`Self::drop_replaced_copy`]). A host without one notices it only when it changes the
    /// clipboard's text or, after a failed write that left no text, puts other formats on offer. So
    /// the copy is kept only when the clipboard held text when the write began. When it held only a
    /// picture, or nothing that could be read, Paste takes what the clipboard holds. An error while
    /// another app holds the clipboard open.
    fn holds_unwritten_copy(&mut self) -> Result<bool, String> {
        self.drop_replaced_copy();
        let holds = self.clipboard_publishing.holds_unwritten(&mut self.clipboard)?;
        // Another app can copy the same text after the check above and before the read. The list of formats can wait for
        // the app that holds the clipboard, so it is asked for once.
        self.drop_counted_copy();
        Ok(holds && self.clipboard_publishing.unwritten.is_some())
    }

    /// Drops the record of the failed write once another app copied, as far as that shows without reading the clipboard:
    /// its change counter has moved ([`Self::drop_counted_copy`]) or, without a counter, a clipboard that the write left
    /// with no text has other formats on offer. An empty clipboard holds no later copy, and formats that could not be
    /// listed after the write show none.
    pub(crate) fn drop_replaced_copy(&mut self) {
        self.drop_counted_copy();
        let left_textless = |unwritten: &Unwritten| unwritten.changes.is_none() && unwritten.held.is_none();
        if !self.clipboard_publishing.unwritten.as_ref().is_some_and(left_textless) {
            return;
        }
        let offer = self.offered_formats();
        if !offer.is_empty() {
            self.clipboard_publishing.unwritten.take_if(|unwritten| unwritten.offer.as_ref().is_some_and(|then| *then != offer));
        }
    }

    /// Drops the record of the failed write once the clipboard's change counter has moved since: another app copied,
    /// also when it copied the same text.
    pub(crate) fn drop_counted_copy(&mut self) {
        let Some(then) = self.clipboard_publishing.unwritten.as_ref().and_then(|u| u.changes) else { return };
        if self.clipboard_change_count().is_some_and(|now| now != then) {
            self.clipboard_publishing.unwritten = None;
        }
    }

    /// The text of the latest Copy or Cut whose formats could not be written to the system
    /// clipboard, while nothing has been copied since that Copy or Cut
    /// ([`Self::holds_unwritten_copy`]). `None` also while another app holds the clipboard open.
    pub(crate) fn unwritten_clipboard_text(&mut self) -> Option<String> {
        self.clipboard_publishing.unwritten.as_ref()?.text.as_ref()?;
        self.unwritten_copy().ok().flatten().flatten()
    }

    /// The latest Copy or Cut whose formats could not be written, without reading the clipboard: that copy's number
    /// ([`Self::forget_unwritten_copy`]), the clipboard's text when the write failed and that copy's text. A paste whose
    /// read ran on a worker compares the text it read with the clipboard's, as [`Self::holds_unwritten_copy`] does,
    /// and takes the copy's text when they match.
    pub(crate) fn unwritten_copy_unchecked(&self) -> Option<UnwrittenCopy<'_>> {
        let Unwritten { held, text, .. } = self.clipboard_publishing.unwritten.as_ref()?;
        Some(UnwrittenCopy { copied: self.clipboard_publishing.latest(), held: held.as_deref(), text: text.as_deref() })
    }

    /// Drops the failed Copy or Cut numbered `copied` ([`Self::unwritten_copy_unchecked`]) when a worker's read found
    /// other text on the clipboard, unless a later Copy or Cut has replaced it.
    pub(crate) fn forget_unwritten_copy(&mut self, copied: u64) {
        self.clipboard_publishing.forget_unwritten(copied);
    }

    /// While [`Self::holds_unwritten_copy`]: the text of that copy's formats, `None` inside when
    /// they have no text. An error while another app holds the clipboard open.
    fn unwritten_copy(&mut self) -> Result<Option<Option<String>>, String> {
        if !self.holds_unwritten_copy()? {
            return Ok(None);
        }
        Ok(self.clipboard_publishing.unwritten.as_ref().map(|u| u.text.clone()))
    }

    /// After Copy or Cut: offer the copied objects to other apps. The background worker makes the
    /// formats from a copy of the clipboard ([`background::run`]) and they are written when they are
    /// ready. While the worker has a save, an export, a print or a recovery copy to finish, they are
    /// made and written at once instead. A later Copy or Cut, or a copy through egui
    /// ([`Self::drop_formats_after_egui_copy`]), drops the formats not written yet. While the
    /// latest Copy or Cut's formats wait to be written, Paste takes the internal clipboard, and
    /// while a text field or type has the keyboard the app waits for them
    /// ([`Self::write_formats_before_text_input`]). Once they are written, while the status bar
    /// still shows the message the Copy or Cut (`cut`) left ([`Publishing::ran_with_status`]), it
    /// shows the first of the formats' notes and how many there are; hovering the message lists them
    /// ([`crate::io::show_with_notes`]).
    pub(crate) fn publish_clipboard(&mut self, cut: bool) {
        // An SVG that would name a linked image's file outside the read roots of the automation
        // that asked for the Copy is left out (decided now: the formats are made later).
        let svg_refused = self.session.clipboard_svg_refused();
        self.publish_clipboard_with(cut, svg_refused);
    }

    /// [`Self::publish_clipboard`] after a script's Copy or Cut: `svg_refused` is what the run
    /// decided when the Copy or Cut ran, in the read roots the run came in (`copySvgRefused` in its
    /// report), since the run has ended and they are no longer in force.
    pub(crate) fn publish_script_copy(&mut self, svg_refused: bool) {
        self.publish_clipboard_with(false, svg_refused);
    }

    /// [`Self::publish_clipboard`], with the SVG left out when `svg_refused`.
    fn publish_clipboard_with(&mut self, cut: bool, svg_refused: bool) {
        // Ruler guides copied alone stay in VectorCraft, but the Copy still replaces what the
        // system clipboard held: it is emptied, so the next Paste takes the guides rather than
        // what another app copied before, and what another app copies after still wins (#3226).
        // Objects that share too large an opacity mask have no formats either, but for the text of
        // type, and the status bar says why.
        let masks = self.session.clipboard.mask_note();
        if !self.session.clipboard.has_art() || (masks.is_some() && self.session.clipboard.text().is_none()) {
            self.clipboard_publishing.ran_with_status(&self.ui);
            self.clear_system_clipboard();
            // Guides have no formats, so this Copy or Cut has no notes.
            if masks.is_none() || self.clipboard_publishing.shows_status(&self.ui) {
                show_copy_notes(self, cut, masks.into_iter().collect());
            }
            return;
        }
        let snapshot = Arc::new(self.session.clipboard.clone());
        if !self.clipboard.readable_any_time() {
            self.publish_svg_text(cut, svg_refused, snapshot);
            return;
        }
        let svg = self.session.prefs.copy_as_svg && !svg_refused;
        let (pdf, emf) = (self.session.prefs.copy_as_pdf, self.session.clipboard_metafile);
        let notes = CopyNotes::of(&snapshot);
        let parts = copy_parts(&snapshot, svg, pdf, emf, &notes);
        let latest = self.clipboard_publishing.latest.clone();
        let n = latest.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        self.clipboard_publishing.pending = true;
        self.clipboard_publishing.unwritten = None;
        self.clipboard_publishing.ran_with_status(&self.ui);
        // What the clipboard holds at the Copy or Cut: a copy made elsewhere before the write is newer.
        let before = self.clipboard_mark();
        let (tx, made) = channel();
        let said = Arc::clone(&notes);
        let work = move |_: Writer| {
            // These formats are not made when a later Copy or Cut, or a copy through egui, dropped them.
            // The system clipboard renders no format later yet, so the copy's are all made here, off
            // the UI thread.
            if latest.load(Ordering::SeqCst) == n {
                // The receiver is gone only when the job was dropped unapplied.
                let _ = tx.send(rendered(parts, &said));
            }
            Ok(Value::Null)
        };
        let then = move |app: &mut VectorcraftApp, r: Result<Value, String>| {
            if app.clipboard_publishing.latest.load(Ordering::SeqCst) != n {
                return Ok(Value::Null);
            }
            app.clipboard_publishing.pending = false;
            let written = r
                .and_then(|_| made.try_recv().map_err(|e| e.to_string()))
                .and_then(|(parts, print)| app.write_formats(parts, print, snapshot, &before));
            let warnings = CopyNotes::take(&notes);
            match written {
                Err(e) => app.status(format!("Couldn't copy to the system clipboard: {e}")),
                // Input injected by automation never replaces what the user copied: nothing was copied.
                Ok(Written::Fenced) => {}
                // The formats' notes (an image that couldn't be decoded, type in the fallback font or as
                // outlines, a format left out), unless another message has replaced the Copy or Cut's since.
                Ok(Written::Written) => {
                    if app.clipboard_publishing.shows_status(&app.ui) {
                        show_copy_notes(app, cut, warnings);
                    }
                }
            }
            Ok(Value::Null)
        };
        // Only the formats of other copies (jobs without a label) may be ahead of these on the worker.
        let free = self.background.jobs.iter().all(|j| j.label.is_empty());
        // No label: the status bar doesn't show the job, and only a failure or a warning changes
        // the status.
        if let Err(e) = background::run(self, free, String::new(), None, work, then) {
            self.status(e);
        }
    }

    /// [`Self::publish_clipboard_with`] where the host reads its clipboard only inside a paste event:
    /// writes the SVG of `snapshot` as text, at once, and shows its notes. Type that shares too large an
    /// opacity mask ([`InternalClipboard::mask_note`]) is written as its text instead. A failed or fenced
    /// write leaves the clipboard and the status bar as they were.
    fn publish_svg_text(&mut self, cut: bool, svg_refused: bool, snapshot: Arc<InternalClipboard>) {
        let mut notes: Vec<String> = snapshot.mask_note().into_iter().collect();
        let made = if !notes.is_empty() {
            snapshot.text().map(|text| (text, vec![]))
        } else if self.session.prefs.copy_as_svg && !svg_refused {
            snapshot.quick_svg()
        } else {
            None
        };
        if let Some((text, said)) = made {
            if !matches!(self.clipboard.copy(ClipCopy::new([Flavor::text(&text).into()]).local(snapshot)), Ok(Written::Written)) {
                return;
            }
            notes.extend(said);
        }
        self.clipboard_publishing.ran_with_status(&self.ui);
        if self.clipboard_publishing.shows_status(&self.ui) {
            show_copy_notes(self, cut, notes);
        }
    }

    /// Writes `parts` (`print` says what they were) to the system clipboard as one copy with
    /// `snapshot`, the internal clipboard they were made from, by which a paste in this process
    /// knows the copy as its own ([`Self::take_own_copy`]); `before` tells what the clipboard held at
    /// the Copy or Cut ([`Self::clipboard_mark`]). When that fails, another app may hold the clipboard open: it keeps what it
    /// held (or what the failed write left). A copy with nothing left to write (every part over the
    /// clipboard's limit or made nothing) fails the same way and changes nothing. Until something else is copied, Paste takes this copy,
    /// and a paste into text takes its text ([`Self::holds_unwritten_copy`]).
    fn write_formats(
        &mut self,
        parts: Vec<CopyPart>,
        print: CopyPrint,
        snapshot: Arc<InternalClipboard>,
        before: &ClipboardMark,
    ) -> Result<Written, String> {
        // An import made while the formats waited stays newer than them, unless another app has
        // copied something since: the write must not hide that.
        let imported = self.session.clipboard.import.number().is_some() && matches!(self.nothing_copied_since_import(), Ok(true));
        let before_write = self.clipboard_mark();
        // Nothing copied elsewhere since the Copy or Cut.
        let current = *before == before_write;
        let had_text = self.has_text(&before_write);
        let e = match self.clipboard.copy(ClipCopy::new(parts).local(snapshot)) {
            Ok(written) => {
                if imported && written == Written::Written {
                    let system = self.system_state().unwrap_or(SystemState::Unread);
                    self.keep_import_over(system);
                }
                return Ok(written);
            }
            Err(e) => e,
        };
        let left_by_write = self.note_unwritten(print, current, &before_write, had_text);
        // A clipboard that can't be read may be another app's copy under way: what it held before stays to compare with.
        if imported
            && left_by_write
            && let Ok(system) = self.system_state()
            && system != SystemState::Unread
        {
            self.keep_import_over(system);
        }
        Err(e.to_string())
    }

    /// Whether the system clipboard, which `now` tells of, holds text. With a counter the list of formats is asked, which
    /// copies no text over.
    fn has_text(&mut self, now: &ClipboardMark) -> bool {
        if now.changes.is_some() { self.clipboard.has(&[TEXT]) } else { now.text.is_some() }
    }

    /// After a write of the formats that `print` tells of failed: notes the copy as unwritten, which Paste then takes
    /// ([`Self::holds_unwritten_copy`]), when the system clipboard holds nothing newer. `before_write` and `had_text`
    /// ([`Self::has_text`]) tell what it held just before the write, and `current` that nothing was copied elsewhere since
    /// the Copy or Cut → whether the clipboard holds what it held then or what the failed write left.
    fn note_unwritten(&mut self, print: CopyPrint, current: bool, before_write: &ClipboardMark, had_text: bool) -> bool {
        let changes = self.clipboard_change_count();
        let offer = self.offered_formats();
        let cb = &mut self.clipboard;
        let held = held_text(cb);
        let CopyPrint { text, flavours } = print;
        // The Linux clipboard's `has` finds text only, and the list of formats names a picture too.
        let offers_paste = offer.iter().any(|name| PASTE_ORDER.contains(&name.as_str()) || name.starts_with("image/"));
        // A change during the write is the failed write emptying the clipboard and writing some of
        // the formats, or another app's copy: the clipboard then holds nothing to paste, this copy's
        // text, or no text and one of this copy's formats only after the former.
        let left_ours =
            |cb: &mut Clipboard| flavours.iter().any(|(mime, hash)| cb.read(&[mime]).ok().flatten().is_some_and(|now| hash_of(&now.data) == *hash));
        let unchanged = if before_write.changes.is_some() { changes == before_write.changes } else { held == before_write.text };
        let left_by_write = unchanged
            || match cb.read(&[TEXT]).ok().flatten() {
                Some(now) => text.as_deref().is_some_and(|ours| now.data == ours.as_bytes()),
                None => !(offers_paste || cb.has(&PASTE_ORDER)) || left_ours(cb),
            };
        // A clipboard with no text can't tell an empty clipboard from one that couldn't be read: unless it held text the
        // write emptied, and it reads. The formats on offer then show a later copy of a picture.
        let trackable = held.is_some() || (had_text && cb.read(&[TEXT]).is_ok());
        let unlisted = changes.is_none() && held.is_none() && offer.is_empty() && left_ours(cb);
        let offer = (!unlisted).then_some(offer);
        self.clipboard_publishing.unwritten = (current && left_by_write && trackable).then_some(Unwritten { held, text, changes, offer });
        left_by_write
    }

    /// What the system clipboard holds, `system`, is older than the last import.
    fn keep_import_over(&mut self, system: SystemState) {
        let offer = self.offered_formats();
        if let Some(imported) = &mut self.clipboard_publishing.imported {
            (imported.system, imported.offer) = (system, offer);
        }
    }

    /// The names of the formats on the system clipboard, where no change counter tells a new copy
    /// better. Empty when there are none or they can't be listed.
    fn offered_formats(&mut self) -> Vec<String> {
        if self.clipboard_change_count().is_some() { vec![] } else { self.clipboard.formats() }
    }

    /// A Copy with nothing for other apps (ruler guides alone): the formats of an earlier Copy or
    /// Cut not written yet are dropped and the system clipboard is emptied. When that fails, Paste takes this copy until
    /// something else is copied ([`Self::note_unwritten`]). Where the host reads its clipboard only inside a paste event,
    /// empty text goes out when Copy As SVG is on, in place of the SVG objects would put there.
    fn clear_system_clipboard(&mut self) {
        let publishing = &mut self.clipboard_publishing;
        publishing.latest.fetch_add(1, Ordering::SeqCst);
        publishing.pending = false;
        publishing.unwritten = None;
        if self.clipboard.readable_any_time() {
            let before = self.clipboard_mark();
            let had_text = self.has_text(&before);
            if let Err(e) = self.clipboard.write(&[]) {
                self.note_unwritten(CopyPrint { text: None, flavours: vec![] }, true, &before, had_text);
                self.status(format!("Couldn't copy to the system clipboard: {e}"));
            }
        } else if self.session.prefs.copy_as_svg {
            // As for a Copy of art: there is nothing to tell if this fails.
            let _ = self.clipboard.write_text("");
        }
    }

    /// Hand a queued text copy to the system clipboard. Called after `tick`, after the UI phase's
    /// input and at the end of the pass; the later calls are what an input- or menu-driven fallback
    /// Copy needs, and `take` keeps it single-shot. A Copy or Cut that labels left to the next pass
    /// hands its text over as soon as it runs ([`crate::shortcuts::run_left_by_labels`]).
    pub(crate) fn flush_clipboard_out(&mut self) {
        if let Some(text) = self.clipboard_out.take() {
            // Something else is being copied: the formats of an earlier Copy not written yet would replace it.
            self.drop_unwritten_formats();
            // A fenced or failed write loses the text: nothing else carries it.
            if let Ok(Written::Written) = self.clipboard.write_text(&text) {
                // Text copied here is not the art in the internal clipboard: a paste takes it as another app's copy.
                self.clipboard.forget_ours();
                self.clipboard_publishing.replace_import();
            }
        }
        // Without a host clipboard, what was copied goes out through egui.
        if let Some(text) = self.fallback_copy.lock().ok().and_then(|mut slot| slot.take())
            && let Some(ctx) = &self.ui_ctx
        {
            ctx.copy_text(text);
        }
    }

    /// Writes `text` to the system clipboard at once, for a copy button that shows why a write failed. `false` when
    /// injected input asked for the copy, which leaves the clipboard as it was.
    pub(crate) fn copy_text_now(&mut self, text: &str) -> Result<bool, String> {
        let written = self.clipboard.write_text(text).map_err(|e| e.to_string())? == Written::Written;
        if written {
            // The formats of an earlier Copy not written yet would replace the text. A failed write keeps them.
            self.drop_unwritten_formats();
            // The text is not the art in the internal clipboard: a paste takes it as another app's copy.
            self.clipboard.forget_ours();
            self.clipboard_publishing.replace_import();
        }
        Ok(written)
    }

    /// End of a frame: when something copied text or a picture through egui this frame (a text
    /// field, the Type tool), the formats of an earlier Copy or Cut that are not written yet are
    /// dropped, and the system clipboard keeps that copy.
    pub(crate) fn drop_formats_after_egui_copy(&mut self, ctx: &egui::Context) {
        let copied = egui_copies(ctx);
        self.drop_formats_after_direct_editor_copy(ctx);
        if copied > 0 {
            self.drop_unwritten_formats();
            self.clipboard_publishing.end_frame_with_copies(ctx.cumulative_pass_nr(), copied);
        }
    }

    /// Consume clipboard publications reported by the host or an end-of-pass label before
    /// background results or a subsequent paste can use an earlier copy.
    pub(crate) fn drop_formats_after_direct_editor_copy(&mut self, ctx: &egui::Context) {
        if ctx.data_mut(|data| data.remove_temp::<bool>(egui::Id::unique("clipboard.editor-copy-published"))).unwrap_or(false) {
            self.drop_unwritten_formats();
            self.clipboard_publishing.replace_import();
        }
    }

    /// Drop the formats of an earlier Copy or Cut that are not written yet: something else is
    /// being copied (text through egui, the text selected in a label).
    pub(crate) fn drop_unwritten_formats(&mut self) {
        let publishing = &mut self.clipboard_publishing;
        publishing.unwritten = None;
        if publishing.pending {
            publishing.latest.fetch_add(1, Ordering::SeqCst);
            publishing.pending = false;
        }
    }

    /// Start of a frame, before the background results that arrived are applied: while a text
    /// field or type has the keyboard (egui's or the Type tool's), the formats a Copy or Cut is making
    /// are written first ([`Self::field_paste_text`]). A paste whose text the host read before
    /// that pastes their text instead, or nothing when they have none. A paste the host found no
    /// text for pastes their text, while the system clipboard still holds them. On the canvas the app does not wait
    /// for them: Paste takes the internal clipboard ([`Self::adopt_system_clipboard`]).
    pub(crate) fn write_formats_before_text_input(&mut self, ctx: &egui::Context) {
        self.drop_formats_after_direct_editor_copy(ctx);
        if !self.pastes_into_text(ctx) {
            return;
        }
        // A paste with no text: the clipboard held none when the chord came.
        let textless = craft::ui::runtime::keys::textless_paste(ctx);
        // Formats that waited when this host iteration began still own a paste event read while
        // they were pending, even if the worker wrote them during this iteration's tick.
        let waited = ctx.data(|d| d.get_temp::<bool>(egui::Id::unique("clipboard.pending-at-tick"))).unwrap_or(false);
        ctx.data_mut(|d| d.remove::<bool>(egui::Id::unique("clipboard.pending-at-tick")));
        if !(self.clipboard_publishing.pending || waited) {
            // A copy whose formats could not be written: a paste takes its text, or nothing when
            // they have none, not the text the clipboard kept ([`Self::unwritten_copy`]).
            let pasting = textless || ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))));
            let copy = if pasting { self.unwritten_copy() } else { Ok(None) };
            if let Err(e) = copy {
                // Another app holds the clipboard open. Other text than the clipboard held when the write failed is
                // a later copy the host read before that, and goes in; the rest can't be told from what is copied now.
                let held = self.clipboard_publishing.unwritten.as_ref().and_then(|u| u.held.clone());
                let (mut refused, mut newer) = (textless, false);
                ctx.input_mut(|i| {
                    i.events.retain(|e| {
                        let egui::Event::Paste(t) = e else { return true };
                        let other = held.as_deref().is_none_or(|held| !crate::fields::is_held(t, held));
                        (refused, newer) = (refused || !other, newer || other);
                        other
                    });
                });
                if newer {
                    self.clipboard_publishing.unwritten = None;
                }
                if refused {
                    self.status(format!("Couldn't paste from the clipboard: {e}"));
                }
                return;
            }
            if let Ok(Some(text)) = copy {
                ctx.input_mut(|i| {
                    i.events.retain_mut(|e| match (e, &text) {
                        (egui::Event::Paste(t), Some(text)) => {
                            t.clone_from(text);
                            true
                        }
                        (egui::Event::Paste(_), None) => false,
                        _ => true,
                    });
                    if textless && let Some(text) = text {
                        i.events.insert(0, egui::Event::Paste(text));
                    }
                });
                return;
            }
            // The formats the clipboard still holds were written after the chord's key went down.
            if textless && self.clipboard.own_copy::<InternalClipboard>().is_some() {
                let text = self.clipboard_text();
                if let Some(text) = self.text_or_paste_error(text) {
                    ctx.input_mut(|i| i.events.insert(0, egui::Event::Paste(text)));
                }
            }
            return;
        }
        let pasting = textless || ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))));
        let text = self.field_paste_text();
        // A read that failed is an error only for a paste.
        let text = if pasting { self.text_or_paste_error(text) } else { None }.filter(|text| !text.is_empty());
        ctx.input_mut(|i| {
            i.events.retain_mut(|e| match (e, &text) {
                (egui::Event::Paste(t), Some(text)) => {
                    t.clone_from(text);
                    true
                }
                (egui::Event::Paste(_), None) => false,
                _ => true,
            });
            if textless && let Some(text) = text {
                i.events.insert(0, egui::Event::Paste(text));
            }
        });
    }

    /// Whether a paste goes into text: a text field or the Type tool has the keyboard. Keyboard focus on the canvas or on
    /// a label's selected text (which takes Copy but no paste) is not text input.
    fn pastes_into_text(&self, ctx: &egui::Context) -> bool {
        self.session.tool_wants_text()
            || (ctx.egui_wants_keyboard_input()
                && craft::ui::runtime::focus::focused_rec(ctx).is_none_or(|rec| rec.stop.keys.edits.contains(craft::behavior::EditCommand::Paste)))
    }

    /// After the window's pass: saves where a paste that comes before the next pass goes ([`Self::paste_origin`]).
    pub(crate) fn note_paste_origin(&mut self, ctx: &egui::Context) {
        crate::canvas::value_box::note_has_keys(self, ctx);
        let document = crate::menus::shown_document(self);
        // The layers this pass shows are known only once it has ended, so `paste_origin` looks at them.
        let dialogs = (self.modal_pending(), crate::panel_docking::panel_layers(self).to_vec());
        let text = self.pastes_into_text(ctx);
        ctx.data_mut(|data| {
            data.insert_temp(egui::Id::unique("clipboard.pastes-into-text"), text);
            data.insert_temp(egui::Id::unique("clipboard.shown-document"), document);
            data.insert_temp(egui::Id::unique("clipboard.dialogs"), dialogs);
        });
    }

    /// Where a paste that comes now goes, as the window's last pass left it, for a host that takes a paste between passes
    /// and reads its file later ([`Self::paste_from_host`]).
    pub fn paste_origin(ctx: &egui::Context) -> PasteOrigin {
        let (modal, flyouts) = ctx.data(|data| data.get_temp::<(bool, Vec<egui::Id>)>(egui::Id::unique("clipboard.dialogs"))).unwrap_or_default();
        PasteOrigin {
            document: ctx.data(|data| data.get_temp::<Option<u64>>(egui::Id::unique("clipboard.shown-document"))).flatten(),
            value_box: crate::canvas::value_box::had_keys(ctx),
            dialog: modal || crate::layer_open(ctx, OpenFilter::Modal, &flyouts),
            text: ctx.data(|data| data.get_temp::<bool>(egui::Id::unique("clipboard.pastes-into-text"))).unwrap_or(false),
        }
    }

    /// Paste `f`, which the host read from the system clipboard itself (a web page's paste carries
    /// pictures and files, egui's Paste event text only), as the paste chord `held` pastes:
    /// unless a field or the Type tool has the keyboard or had it as the paste came, as with the paste keys. `origin` is
    /// [`Self::paste_origin`] as the paste came. While the Home screen covers the document, nothing is pasted, as with
    /// the paste keys ([`crate::menus::hidden_by_home`]), and a paste that came with no document shown pastes nothing in one shown since.
    /// While a modal dialog or a menu has the keys, or when one had them as the paste came, nothing is pasted either.
    /// A paste that came in a document that is not the one shown now pastes nothing, and the status bar says so. When a
    /// drawing tool's open value box had the keyboard as the paste came or has it now, Paste and Paste Without Formatting
    /// take no art, as with their keys, even if the box closed while the host read the paste; Paste in Place still pastes.
    /// When the command is refused, while a plug-in run holds the documents for example, `f` is dropped.
    pub fn paste_from_host(&mut self, ctx: &egui::Context, f: Flavour, held: egui::Modifiers, origin: PasteOrigin) {
        if origin.text || self.pastes_into_text(ctx) {
            return;
        }
        // The paste command the V chord held belongs to (Paste in Place for Cmd+Shift+V by default), else Paste.
        let command = crate::keymap::chord_of_press(egui::Key::V, held, crate::keymap::platform())
            .and_then(|chord| craft::ui::runtime::commands::holder(ctx, &chord))
            .map(|c| c.id)
            .filter(|id| id.starts_with("edit.paste"))
            .unwrap_or_else(|| "edit.paste".to_string());
        if crate::menus::hidden_by_home(self, &command) {
            return;
        }
        // While a run holds the documents, the command below is refused, and the status bar says why.
        if (origin.dialog || self.dialog_has_keys()) && !crate::plugin_runs::holds_documents(self) {
            return;
        }
        if origin.document != crate::menus::shown_document(self) {
            // A paste on the Home screen is not for a document that shows since, so there is nothing to say.
            if origin.document.is_some() {
                self.status("Couldn't paste: the document it was pasted in is no longer shown");
            }
            return;
        }
        // The box may also have taken the keys since the paste came, from input before it.
        if crate::canvas::value_box::takes_paste(&command) && (origin.value_box || crate::canvas::value_box::has_keys(self, ctx)) {
            self.status(crate::canvas::value_box::NO_TEXT);
            return;
        }
        self.clipboard_in = Some(f);
        crate::menus::invoke(self, &command, json!({}));
        // A command refused before it read `f` leaves nothing for a later Paste.
        self.clipboard_in = None;
    }

    /// Before a paste: what another app put on the system clipboard replaces the internal
    /// clipboard (centred in the view). What we published ourselves keeps the lossless internal
    /// copy, and so does what we are still making the formats of. An error means nothing should be
    /// pasted.
    pub(crate) fn adopt_system_clipboard(&mut self) -> Result<(), String> {
        self.adopt_system_clipboard_or_defer(false).map(drop)
    }

    /// [`Self::adopt_system_clipboard`]. With `defer`, a Windows clipboard read runs on the paste
    /// worker. Other hosts can read art and text here and leave bitmap decoding to the worker
    /// ([`Clipboard::try_read_later`]). If a system read fails, Paste reports the error and inserts nothing.
    pub(crate) fn adopt_system_clipboard_or_defer(&mut self, defer: bool) -> Result<Option<MakeFlavour>, String> {
        let pasted = self.clipboard_in.take();
        let center = self.view().map(|v| [v.center.x, v.center.y]);
        // Whether a picture pastes in place of vector art that couldn't be read.
        let mut picture_instead = false;
        let (cmd, params) = match pasted {
            Some(f) if defer && imports_as_image(f.mime) => return Ok(Some(Box::new(move || (Ok(Some(SystemPaste::Flavour(f))), false)))),
            // An EPS the host read from the paste, the only format there is to read.
            Some(f) if f.mime == EPS => {
                let read = read_art(f.mime, &f.data).map(Box::new).map_err(|e| e.to_string());
                let stand_in = read.as_ref().is_ok_and(|art| art.is_preview());
                return self.adopt_art(ArtPaste { read, stand_in }, center).map(|()| None);
            }
            // A picture or file the host read from the paste.
            Some(f) if f.mime != TEXT => import_command(&f, center),
            _ if self.clipboard.readable_any_time() => {
                if self.clipboard_publishing.pending || self.import_is_newest().map_err(|e| format!("Couldn't paste from the clipboard: {e}"))? {
                    return Ok(None);
                }
                self.drop_counted_copy();
                let publishing = &self.clipboard_publishing;
                // After a Copy or Cut whose formats could not be written, with nothing copied
                // since, what the clipboard still holds is older than the internal clipboard.
                if publishing.unwritten.is_none() && self.take_own_copy() {
                    return Ok(None);
                }
                if defer && let Some(prepare) = &self.services.clipboard_read_later {
                    let Some(read) = prepare(&PASTE_ORDER) else { return Ok(None) };
                    self.drop_replaced_copy();
                    let held = self.clipboard_publishing.unwritten.as_ref().map(|u| u.held.clone());
                    return Ok(Some(defer_system_flavour(read, held, self.clipboard_destination())));
                }
                if self.holds_unwritten_copy().map_err(|e| format!("Couldn't paste from the clipboard: {e}"))? {
                    return Ok(None);
                }
                let at_once: Vec<&'static str> = non_bitmap_paste_order().into_iter().filter(|m| !COPIES.contains(m)).collect();
                let mut search = ArtSearch::new(&at_once);
                let mut offer = self.pasted_offer(defer);
                let read = if defer {
                    let copy = self.read_copy_later(&mut offer).map_err(ClipboardReadError::from);
                    if let Some(make) = copy.map_err(|e| format!("Couldn't paste from the clipboard: {e}"))? {
                        return Ok(Some(make));
                    }
                    // Art and text load at once, so a paste that waits behind another takes them as it was given; only a
                    // picture is read off the UI thread.
                    match self.read_art_at_once(&mut search, &at_once).map_err(|e| format!("Couldn't paste from the clipboard: {e}"))? {
                        Found::Art(art) => Some(SystemPaste::Art(art)),
                        Found::Flavour(f) => engine_flavour(f).filter(|f| !is_picture_stand_in(f)).map(|f| search.paste(f)),
                        Found::Nothing => None,
                    }
                } else {
                    self.read_system_flavour().map_err(|e| format!("Couldn't paste from the clipboard: {e}"))?
                };
                match read {
                    Some(SystemPaste::Copy(copy)) => {
                        self.adopt_copy(*copy.clip, &copy.report);
                        return Ok(None);
                    }
                    Some(SystemPaste::Art(art)) => return self.adopt_art(art, center).map(|()| None),
                    Some(SystemPaste::Flavour(f)) => import_command(&f, center),
                    Some(SystemPaste::Picture(f)) => {
                        picture_instead = true;
                        import_command(&f, center)
                    }
                    None if defer => {
                        let missed = search.missed;
                        let later =
                            self.read_system_flavour_later(search, &mut offer).map_err(|e| format!("Couldn't paste from the clipboard: {e}"))?;
                        if later.is_none() && missed {
                            let error = unreadable("no copied art on offer can be read");
                            return Err(format!("Couldn't paste from the clipboard: {error}"));
                        }
                        return Ok(later);
                    }
                    None => return Ok(None),
                }
            }
            // The host's text only: SVG markup is art, other text is left alone.
            pasted => {
                let text = match pasted {
                    Some(f) => Some(String::from_utf8_lossy(&f.data).into_owned()),
                    None => self.system_clipboard_text(),
                };
                let Some(text) = text.filter(|t| looks_like_svg(t)) else { return Ok(None) };
                // Our own copy comes back as the lossless internal clipboard.
                if self.take_own_copy() {
                    return Ok(None);
                }
                ("clipboard.importSvg", centered(json!({ "svg": text }), center))
            }
        };
        self.session.execute(cmd, &params).map_err(|e| format!("Couldn't paste from the clipboard: {e}"))?;
        self.loaded_from_system();
        if picture_instead {
            self.show_picture_instead(Vec::new());
        }
        Ok(None)
    }

    /// The art or text of `order`, the types `search` asks for, read here, a spreadsheet's cells in
    /// place of the picture of them ([`cells_before_picture`]). Only a busy or replaced clipboard is
    /// an error: any other failure reads as nothing.
    fn read_art_at_once(&mut self, search: &mut ArtSearch, order: &[&str]) -> Result<Found, String> {
        let before = self.clipboard_change_count();
        let or_nothing = |read: Result<Option<Flavor>, ClipboardError>| match read.map_err(ClipboardReadError::from) {
            Err(e) if e.stops_paste() => Err(e),
            read => Ok(read.ok().flatten()),
        };
        let failed = |e: ClipboardReadError| read_failed(e.into_platform());
        let first = or_nothing(self.clipboard.read(order)).map_err(failed)?;
        let first = cells_before_picture(first, || self.cells_beside_picture(before));
        let found = search.find(first, &mut |mimes: &[&str]| or_nothing(self.clipboard.read(mimes))).map_err(failed)?;
        // A failure to read the passed-over format again says nothing about another copy: it keeps its error.
        search.check(|mimes| self.clipboard.read(mimes).map_err(ClipboardReadError::from)).map_err(failed)?;
        Ok(found)
    }

    /// Vector art read off its bytes ([`ArtSearch`]) replaces the internal clipboard, centered on
    /// `center`. The status bar says when it is only a picture in place of better art, and
    /// otherwise shows what the read noted. An error means nothing should be pasted.
    pub(crate) fn adopt_art(&mut self, art: ArtPaste, center: Option<[f64; 2]>) -> Result<(), String> {
        let ArtPaste { read, stand_in } = art;
        let failed = |e: String| format!("Couldn't paste from the clipboard: {e}");
        let mut read = read.map_err(failed)?;
        let (picture_instead, notes) = (stand_in && read.is_picture(), read.warnings().to_vec());
        if picture_instead {
            // The paste's own warnings would replace the message that this is a picture.
            read.keep_notes_out_of_pastes();
        }
        self.session.import_art_read(*read, &centered(json!({}), center)).map_err(|e| failed(e.to_string()))?;
        self.loaded_from_system();
        if picture_instead {
            self.show_picture_instead(notes);
        } else if let Some(first) = notes.first() {
            let status = pasted_with_notes(notes.len(), first);
            crate::io::show_with_notes(self, status, notes);
        }
        Ok(())
    }

    /// Shows in the status bar that the paste is a picture in place of the vector art beside it
    /// ([`PICTURE_INSTEAD`]), with `notes`, what the read of the art noted, in its hover.
    pub(crate) fn show_picture_instead(&mut self, notes: Vec<String>) {
        crate::io::show_with_notes(self, PICTURE_INSTEAD.to_string(), notes);
    }

    /// The internal clipboard now holds what a paste read from the system clipboard, not what a
    /// `clipboard.import*` command that was asked for put there: a later copy in another app
    /// replaces it.
    fn loaded_from_system(&mut self) {
        self.session.clipboard.import = ImportStamp::default();
    }

    /// After a command or a script: when a `clipboard.import*` command filled the internal clipboard,
    /// saves what the system clipboard holds, so that Paste takes the import until something else is
    /// copied ([`Self::import_is_newest`]). Where the host reads its clipboard only inside a paste
    /// event, there is nothing to compare, and nothing is saved.
    pub(crate) fn note_clipboard_import(&mut self) {
        let Some(number) = self.session.clipboard.import.number() else { return };
        if !self.clipboard.readable_any_time() || self.clipboard_publishing.imported.as_ref().is_some_and(|i| i.number >= number) {
            return;
        }
        // Text a command before the import copied is still to be written: it is older.
        if self.clipboard_out.is_some() {
            self.flush_clipboard_out();
        }
        let queued_before = self.ui_ctx.as_ref().map_or((0, 0), |ctx| (ctx.cumulative_pass_nr(), egui_copies(ctx)));
        // Copies queued in this pass replace what the clipboard holds now as the pass ends.
        let (system, offer) = if queued_before.1 > 0 {
            (SystemState::Unread, vec![])
        } else {
            (self.system_state().unwrap_or(SystemState::Unread), self.offered_formats())
        };
        self.clipboard_publishing.imported = Some(Imported { number, system, offer, queued_before, replaced: false });
    }

    /// Does the internal clipboard hold what a `clipboard.import*` command put there, with nothing
    /// copied since, in VectorCraft or in another app? Paste then takes it and leaves the older copy
    /// on the system clipboard alone (#14769). An error when that can't be told
    /// ([`Self::nothing_copied_since_import`]).
    pub(crate) fn import_is_newest(&mut self) -> Result<bool, String> {
        if self.session.clipboard.import.number().is_none() || !self.clipboard.readable_any_time() {
            return Ok(false);
        }
        self.note_clipboard_import();
        let publishing = &self.clipboard_publishing;
        if publishing.pending || (publishing.unwritten.is_none() && self.take_own_copy()) {
            return Ok(true);
        }
        self.nothing_copied_since_import()
    }

    /// Has nothing been copied since the last import that a paste would take instead? A clipboard
    /// emptied since holds no such copy. When it could not be read, at the import or now, other formats
    /// on offer than at the import are a new copy. With the same formats, or ones that could not be
    /// listed, a clipboard not read at the import is compared with what it holds now from here on, and
    /// one that read then and doesn't now is an error, as what it holds may be newer. Another app
    /// holding it open is an error too.
    fn nothing_copied_since_import(&mut self) -> Result<bool, String> {
        if self.clipboard_publishing.imported.as_ref().is_none_or(|i| i.replaced) {
            return Ok(false);
        }
        let now = self.system_state()?;
        let offer = self.offered_formats();
        let Some(imported) = &mut self.clipboard_publishing.imported else { return Ok(false) };
        let other_formats = !offer.is_empty() && !imported.offer.is_empty() && offer != imported.offer;
        match (&imported.system, &now) {
            (_, SystemState::Nothing) => {}
            (SystemState::Nothing, _) => imported.replaced = true,
            (SystemState::Unread, _) | (_, SystemState::Unread) if other_formats => imported.replaced = true,
            (SystemState::Unread, _) => {}
            (_, SystemState::Unread) => return Err(UNREADABLE.to_string()),
            (then, now) => imported.replaced = then != now,
        }
        (imported.system, imported.offer) = (now, offer);
        Ok(!imported.replaced)
    }

    /// What the system clipboard holds now. An error while another app holds it open.
    fn system_state(&mut self) -> Result<SystemState, String> {
        if let Some(changes) = self.clipboard_change_count() {
            return Ok(if self.clipboard.has(&PASTE_ORDER) { SystemState::Changes(changes) } else { SystemState::Nothing });
        }
        // Copied files count by their paths: what a paste reads of them changes when one is saved, and with the
        // folders an automation request may read.
        for formats in [&[TEXT][..], &[URI_LIST], &PASTE_ORDER] {
            let read = match &self.services.clipboard_check {
                Some(check) => check(formats).map_err(ClipboardReadError::into_platform),
                None => self.clipboard.read(formats),
            };
            match read {
                Ok(Some(f)) if formats != [TEXT] || !f.data.trim_ascii().is_empty() => return Ok(SystemState::Content(f.mime, hash_of(&f.data))),
                Ok(_) => {}
                Err(ClipboardError::Busy) => return Err(BUSY.to_string()),
                // The next format alone would look like another copy once this one reads again.
                Err(_) => return Ok(SystemState::Unread),
            }
        }
        // Formats on offer of which none reads: a transfer that ran out of time, for one.
        Ok(if self.clipboard.has(&PASTE_ORDER) { SystemState::Unread } else { SystemState::Nothing })
    }

    /// While the system clipboard holds this process's last copy → `true`, with no read of the
    /// clipboard's formats: Paste takes the internal clipboard. The copy was made from it, and
    /// whatever has replaced it since (a Copy or Cut that published nothing, an import, the Type
    /// tool's copy, a paste) is newer than the copy.
    fn take_own_copy(&mut self) -> bool {
        self.clipboard.own_copy::<InternalClipboard>().is_some()
    }

    /// A copy decoded from the system clipboard ([`COPIES`]) becomes the internal clipboard as it
    /// is, as a copy made here would paste; what the paste drops (`report`) shows in the status
    /// bar, the first feature and how many, all of them in its hover.
    pub(crate) fn adopt_copy(&mut self, clip: InternalClipboard, report: &Report) {
        self.session.adopt_copy(clip);
        self.show_paste_losses(report);
    }

    /// Shows what a paste drops (`report`) in the status bar, when it drops anything.
    pub(crate) fn show_paste_losses(&mut self, report: &Report) {
        let notes: Vec<String> = report.dropped().iter().map(feature_label).collect();
        if let Some(first) = notes.first() {
            let status = pasted_with_losses(notes.len(), first);
            crate::io::show_with_notes(self, status, notes);
        }
    }

    /// Work that reads VectorCraft's copy from another process or the Craft apps' objects
    /// ([`COPIES`]) off the UI thread and decodes it there; when neither decodes, the work reads
    /// the other formats ([`Self::read_system_flavour_later`]), and with none of those either it
    /// fails ([`UNREADABLE`]): the internal clipboard is not what the clipboard holds. `None` when no
    /// copy is on offer. `offer` takes the text read here.
    fn read_copy_later(&mut self, offer: &mut PastedOffer) -> Result<Option<MakeFlavour>, ClipboardError> {
        let mut copies = vec![];
        for mime in COPIES {
            match self.clipboard.try_read_later(&[mime]) {
                Ok(Some(read)) => copies.push((*mime, read)),
                Ok(None) => {}
                Err(ClipboardError::Busy) => return Err(ClipboardError::Busy),
                Err(e) => log::debug!("the clipboard's {mime} can't be read: {e}"),
            }
        }
        if copies.is_empty() {
            return Ok(None);
        }
        // Preparing a public-format fallback can fail even while a native copy is available. Keep
        // that failure for use only if none of the captured copies decodes. A busy or replaced
        // offer still stops the paste immediately.
        let rest = match self.read_system_flavour_later(ArtSearch::new(PUBLIC_ORDER), offer) {
            Err(error) if matches!(error.as_str(), BUSY | OFFER_CHANGED) => return Err(ClipboardError::Other(error)),
            rest => rest,
        };
        // Prepared after the other reads, to tell whether they are of the same copy.
        let copies: Vec<_> = copies.into_iter().map(|(mime, read)| (offer.checked(read), self.clipboard.try_read_later(&[mime]))).collect();
        let destination = self.clipboard_destination();
        Ok(Some(Box::new(move || {
            let mut passed: Option<(PassedOver, PreparedAgain)> = None;
            // Why nothing pastes when the other formats give nothing either.
            let mut nothing = unreadable("no copy on offer decodes");
            let same_copy = |passed: Option<(PassedOver, PreparedAgain)>| {
                let checked = passed.map_or(Ok(()), |(passed, again)| passed.check(|_| read_again(again)));
                checked.map_err(|e| read_failed(e.into_platform()))
            };
            for (read, again) in copies {
                match read() {
                    Ok(Some(f)) => match decoded_copy(f, &destination) {
                        Ok(copy) => return (same_copy(passed).map(|()| Some(SystemPaste::Copy(copy))), false),
                        Err(f) => {
                            passed.get_or_insert_with(|| (PassedOver::new(&f), again));
                        }
                    },
                    Ok(None) => {}
                    // What was read of the other formats as the paste was given can still paste.
                    Err(ClipboardError::Other(message)) if message == OFFER_CHANGED => nothing = message,
                    Err(e) => log::debug!("the clipboard's copy can't be read: {e}"),
                }
            }
            let rest = match rest {
                Ok(rest) => rest,
                Err(_) if nothing == OFFER_CHANGED => return (Err(nothing), false),
                Err(error) => return (Err(error), false),
            };
            match rest.map(|rest| rest()) {
                Some((Ok(None), forget)) => (Err(nothing), forget),
                Some((Ok(paste), forget)) => (same_copy(passed).map(|()| paste), forget),
                Some(failed) => failed,
                None => (Err(nothing), false),
            }
        })))
    }

    /// Reads the first paste format: a copy decoded ([`read_first`]), a spreadsheet's cells in place
    /// of the picture of them ([`cells_before_picture`]), art that reads ([`ArtSearch`]), or a
    /// picture in place of text that only names it.
    fn read_system_flavour(&mut self) -> Result<Option<SystemPaste>, String> {
        let before = self.clipboard_change_count();
        let destination = self.clipboard_destination();
        let failed = |e: ClipboardReadError| read_failed(e.into_platform());
        // Each of these reads opens the clipboard, so another app may copy between two of them.
        let mut read = |mimes: &[&str]| self.clipboard.read(mimes).map_err(ClipboardReadError::from);
        let (first, passed) = read_first(&PASTE_ORDER, &mut read, &destination).map_err(failed)?;
        let first = match first {
            Got::Copy(copy) => {
                passed.map_or(Ok(()), |passed| passed.check(read)).map_err(failed)?;
                return Ok(Some(SystemPaste::Copy(copy)));
            }
            Got::Undecodable => return Err(unreadable("no copy on offer decodes")),
            Got::Other(None) => return Ok(None),
            Got::Other(first) => first,
        };
        let first = cells_before_picture(first, || self.cells_beside_picture(before));
        let mut read = |mimes: &[&str]| self.clipboard.read(mimes).map_err(ClipboardReadError::from);
        let mut search = ArtSearch { passed, ..ArtSearch::new(&PASTE_ORDER) };
        let found = search.find(first, &mut read).map_err(failed)?;
        search.check(read).map_err(failed)?;
        let f = match found {
            Found::Art(art) => return Ok(Some(SystemPaste::Art(art))),
            Found::Flavour(f) => f,
            Found::Nothing => return Err(unreadable("no copied art on offer can be read")),
        };
        let Some(f) = pasted_flavour(f)? else { return Ok(None) };
        if !is_picture_stand_in(&f) {
            return Ok(Some(search.paste(f)));
        }
        let asking = self.clipboard_change_count();
        let Some(picture) = unless_busy(self.clipboard.read(&[BITMAP]))?.and_then(engine_flavour) else {
            return Ok(Some(SystemPaste::Flavour(f)));
        };
        self.copy_check(before, asking).verify(&f.data)?;
        Ok(Some(search.paste(picture)))
    }

    /// The cells ([`is_cells`]) beside a picture read after the change counter gave `before`; `None`
    /// when they may be from a later copy than the picture. A counter that has not moved shows one
    /// copy. Otherwise the cells count only when a picture still comes first and the text after it is
    /// the same: that picture and the cells are then one copy.
    fn cells_beside_picture(&mut self, before: Option<u64>) -> Result<Option<Flavor>, ClipboardError> {
        let Some(cells) = self.clipboard.read(&[TEXT])?.filter(is_cells) else { return Ok(None) };
        if before.is_some() && before == self.clipboard_change_count() {
            return Ok(Some(cells));
        }
        let one_copy = self.clipboard.read(PUBLIC_ORDER)?.is_some_and(|f| may_picture_cells(&f))
            && self.clipboard.read(&[TEXT])?.is_some_and(|now| now.data == cells.data);
        Ok(one_copy.then_some(cells))
    }

    fn clipboard_destination(&self) -> Arc<Cms> {
        self.session.active().map_or_else(cms::working, |doc| vectorcraft_engine::cmd::colormgmt::doc_cms(&doc.doc))
    }

    fn clipboard_change_count(&self) -> Option<u64> {
        self.services.clipboard_changes.as_ref().and_then(|count| count())
    }

    /// What the system clipboard holds now, by its change counter or, without one, its text.
    fn clipboard_mark(&mut self) -> ClipboardMark {
        let changes = self.clipboard_change_count();
        let text = if changes.is_none() { held_text(&mut self.clipboard) } else { None };
        ClipboardMark { changes, text }
    }

    /// A counter advance before the picture request is another copy. An advance during the
    /// request may be delayed rendering, so check the text in that case or without a counter.
    fn copy_check(&mut self, before: Option<u64>, asking: Option<u64>) -> CopyCheck {
        let after = self.clipboard_change_count();
        if let (Some(before), Some(asking)) = (before, asking) {
            if before != asking {
                return CopyCheck::Copied;
            }
            if Some(asking) == after {
                return CopyCheck::Unchanged;
            }
        }
        match self.clipboard.read(&[TEXT]) {
            Ok(text) => CopyCheck::Text(text.map(|f| f.data)),
            Err(_) if matches!((asking, after), (Some(asking), Some(after)) if asking != after) => CopyCheck::Copied,
            Err(error) => CopyCheck::Unreadable(error),
        }
    }

    /// The clipboard's offer as a paste whose reads end on the worker (`defer`) is given, on a host
    /// that can capture it.
    fn pasted_offer(&self, defer: bool) -> PastedOffer {
        let check = self.services.clipboard_offer.as_ref().filter(|_| defer).and_then(|capture| capture());
        PastedOffer { check: check.map(|check| Arc::new(Mutex::new(check))), text: None }
    }

    /// Prepares a paste of the other apps' formats ([`PUBLIC_ORDER`], or those after the ones
    /// `search` passed over) on the UI thread and waits for its remaining reads on the paste worker.
    /// `offer` takes the text read here.
    fn read_system_flavour_later(&mut self, mut search: ArtSearch, offer: &mut PastedOffer) -> Result<Option<MakeFlavour>, String> {
        let before = self.clipboard_change_count();
        let request = search.widen();
        let Some(mut first) = self.clipboard.try_read_later(&request).map_err(read_failed)? else { return Ok(None) };

        // A busy text read may still finish with text that names a picture.
        let text = self.clipboard.read(&[TEXT]);
        offer.keep_text(&text);
        let asked = match &text {
            Ok(Some(f)) => stands_in_for_a_picture(&String::from_utf8_lossy(&f.data)),
            Err(ClipboardError::Busy) => true,
            _ => false,
        };
        // Another app can copy between the reads. The formats are asked for again after the cells, and
        // the text again after the formats: the same text both times is from the copy the picture is
        // from, whether the picture is read here or on the worker. Other text beside the picture is a
        // later copy: that, or text that can't be read again, fails the paste. So do formats or text
        // that can't be asked for again, unless a change counter that has not moved shows one copy:
        // an SVG, FreeHand's data or legacy paths in it, or its cells with no picture before them, then
        // need no check and paste.
        // An SVG that the worker reads needs no check against what was read here, as with no cells:
        // nothing of it pastes with the SVG. One copied after this request fails the paste where the
        // host captures the offer ([`PastedOffer::checked`]).
        let mut cells = None;
        if let Some(held) = text.as_ref().ok().and_then(Option::as_ref).filter(|f| is_cells(f)).cloned() {
            let again = match self.clipboard.try_read_later(&request) {
                Ok(Some(formats)) => {
                    first = formats;
                    self.clipboard.try_read_later(&[TEXT]).transpose()
                }
                Ok(None) => None,
                Err(error) => Some(Err(error)),
            };
            if let Some(Err(error)) = &again
                && (before.is_none() || before != self.clipboard_change_count())
            {
                return Err(read_failed(error.clone()));
            }
            cells = again.map(|again| (held, again));
        }
        // The formats after `first`, and then the second read of the one passed over: a copy made
        // before that read shows in it ([`PassedOver::check`]).
        let others = search.prepare(&mut self.clipboard);
        let again = search.prepare_again(&others, &mut self.clipboard);
        let first = offer.checked(first);
        let mut others = read_prepared(others.into_iter().map(|(mime, read)| (mime, read.map(|read| offer.checked(read)))).collect());
        let asking = self.clipboard_change_count();
        let picture = if asked {
            self.clipboard.try_read_later_with_text(&[BITMAP]).map(|read| read.map(|read| offer.checked_with_text(read)))
        } else {
            Ok(None)
        };
        // With a counter, check for copies made while preparing the read. Without one, the
        // worker's bitmap read supplies the text observation. The offer check covers the read itself.
        let returned = matches!(picture, Ok(Some(_)));
        let eager = self.services.clipboard_changes.is_some() || !returned;
        let check = if asked && eager && returned {
            self.copy_check(before, asking)
        } else {
            match text {
                Ok(text) => CopyCheck::Text(text.map(|f| f.data)),
                Err(_) if !eager => CopyCheck::Unchanged,
                Err(error) => CopyCheck::Unreadable(error),
            }
        };
        Ok(Some(Box::new(move || {
            let result = first().map_err(read_failed).and_then(|first| {
                if let Some((held, Err(error))) = &cells
                    && first.as_ref().is_none_or(|f| ![SVG, AICB].contains(&&*f.mime) && !FREEHAND.contains(&&*f.mime) && f.data != held.data)
                {
                    return Err(read_failed(error.clone()));
                }
                let mut same_copy = Ok(());
                let first = cells_before_picture(first, || {
                    let Some((held, again)) = cells else { return Ok(None) };
                    let check = again.and_then(|read| read()).map_or_else(CopyCheck::Unreadable, |now| CopyCheck::Text(now.map(|f| f.data)));
                    same_copy = check.verify(&held.data);
                    Ok::<_, String>(Some(held))
                });
                same_copy?;
                if first.is_none() && matches!(picture, Err(ClipboardError::Busy)) {
                    return Err(BUSY.to_string());
                }
                let failed = |e: ClipboardReadError| read_failed(e.into_platform());
                let found = search.find(first, &mut others).map_err(failed)?;
                // A copied file that was passed over has no second read unless the clipboard also
                // offers its type: the files were listed when the paste was given.
                let passed = search.passed.as_ref().map(|passed| &passed.mime);
                if let Some((_, again)) = again.into_iter().find(|(mime, _)| Some(mime) == passed) {
                    search.check(|_| read_again(again)).map_err(failed)?;
                }
                let first = match found {
                    Found::Art(art) => return Ok(Some(SystemPaste::Art(art))),
                    Found::Flavour(f) => Some(f),
                    Found::Nothing if search.missed => return Err(unreadable("no copied art on offer can be read")),
                    Found::Nothing => None,
                };
                let chosen: Result<_, String> = choose_paste_flavour(first, |text| {
                    let Some(read) = unless_busy(picture)? else { return Ok(None) };
                    let picture = match read() {
                        Err(ClipboardError::Other(message)) if message == OFFER_CHANGED => return Err(message),
                        result => unless_busy(result)?,
                    };
                    let Some(picture) = picture else { return Ok(None) };
                    let Some(flavour) = deferred_picture(picture.flavor) else { return Ok(None) };
                    check.verify(&text.data)?;
                    if let Some(now) = picture.text {
                        CopyCheck::Text(Some(now)).verify(&text.data)?;
                    } else if !eager {
                        return Err(unreadable("the bitmap read did not verify its accompanying text"));
                    }
                    Ok(Some(flavour))
                });
                Ok(chosen?.map(|f| search.paste(f)))
            });
            (result, false)
        })))
    }

    /// Before a paste whose flavour was made off the UI thread ([`crate::placing::adopt_for_paste`]):
    /// `f` replaces the internal clipboard, centered on `center`, as
    /// [`Self::adopt_system_clipboard`] loads it. An error means nothing should be pasted.
    pub(crate) fn adopt_flavour(&mut self, f: &Flavour, center: Option<[f64; 2]>) -> Result<(), String> {
        let (cmd, params) = import_command(f, center);
        self.session.execute(cmd, &params).map_err(|e| format!("Couldn't paste from the clipboard: {e}"))?;
        self.loaded_from_system();
        Ok(())
    }

    /// [`Self::adopt_flavour`] for a bitmap of type `mime` decoded off the UI thread: the image `read`
    /// replaces the internal clipboard, centered on `center`.
    pub(crate) fn adopt_image_read(&mut self, mime: &str, center: Option<[f64; 2]>, read: Result<ImageRead, String>) -> Result<(), String> {
        let params = centered(json!({ "mime": mime }), center);
        read.and_then(|read| self.session.import_image_read(read, &params).map_err(|e| e.to_string()))
            .map_err(|e| format!("Couldn't paste from the clipboard: {e}"))?;
        self.loaded_from_system();
        Ok(())
    }

    /// The text on the system clipboard once the formats a Copy or Cut is making are written. When they could not be
    /// written, their text, or `None` when they have none ([`Self::unwritten_copy`]).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn written_clipboard_text(&mut self) -> Option<String> {
        background::wait_until(self, |app| !app.clipboard_publishing.pending);
        self.unwritten_copy().ok().flatten().unwrap_or_else(|| self.system_clipboard_text())
    }

    /// The text a paste gives a focused text field or type: the text on the system clipboard once the
    /// formats a Copy or Cut is making are written. When they could not be written, their text
    /// ([`Self::unwritten_copy`]), empty when they have none, so the field takes nothing and the art
    /// is not pasted onto the canvas. `None` when the system clipboard holds no text, an error while
    /// another app holds it open.
    pub(crate) fn field_paste_text(&mut self) -> Result<Option<String>, String> {
        // Only other copies' formats are ahead of them on the worker ([`Self::publish_clipboard`]).
        background::wait_until(self, |app| !app.clipboard_publishing.pending);
        match self.unwritten_copy()? {
            Some(text) => Ok(Some(text.unwrap_or_default())),
            None => self.clipboard_text(),
        }
    }

    /// The text of `read` ([`Self::field_paste_text`]); an error shows in the status bar and gives no text.
    pub(crate) fn text_or_paste_error(&mut self, read: Result<Option<String>, String>) -> Option<String> {
        read.unwrap_or_else(|e| {
            self.status(format!("Couldn't paste from the clipboard: {e}"));
            None
        })
    }

    /// `delivered`, the text a paste event brought for a drawing tool's open value box, once it is checked as
    /// [`Self::write_formats_before_text_input`] checks a text field's. After a Copy or Cut whose formats could not be
    /// written, an error while another app holds the clipboard open, unless the event brought other text than the
    /// clipboard held when the write failed: whether something was copied since can't be told. That copy is kept.
    pub(crate) fn event_paste_text(&mut self, delivered: Option<String>) -> Result<Option<String>, String> {
        self.drop_replaced_copy();
        let unwritten = self.clipboard_publishing.unwritten.as_ref();
        let same = |held: Option<&[u8]>| delivered.as_deref().is_none_or(|text| held.is_some_and(|held| crate::fields::is_held(text, held)));
        if unwritten.is_some_and(|copy| same(copy.held.as_deref())) {
            unless_busy(self.clipboard.read(&[TEXT]))?;
        }
        Ok(delivered)
    }

    /// The text on the system clipboard: `None` when it holds none or can't be read, an error while another app holds it
    /// open.
    fn clipboard_text(&mut self) -> Result<Option<String>, String> {
        let text = unless_busy(self.clipboard.read(&[TEXT]))?;
        Ok(text.map(|f| String::from_utf8_lossy(&f.data).into_owned()))
    }

    /// A read of the text now on the system clipboard, for a worker to run: from the host's snapshot
    /// ([`crate::Services::clipboard_read_later`]), else as [`Clipboard::try_read_later`] prepares it, failing when
    /// something was copied before the worker read it ([`crate::Services::clipboard_offer`]).
    pub(crate) fn read_text_later(&mut self) -> DeferredClipboardRead {
        if let Some(prepare) = &self.services.clipboard_read_later {
            return prepare(&[TEXT]).unwrap_or_else(|| Box::new(|_| Ok(None)));
        }
        let mut offer = self.services.clipboard_offer.as_ref().and_then(|capture| capture());
        let mut read = Some(self.clipboard.try_read_later(&[TEXT]));
        Box::new(move |_| match read.take() {
            // Before the read: an app may put its copy on the clipboard again once it is read, and no
            // text read as the paste was given can show that.
            Some(Ok(Some(read))) => match offer.take().map(|check| check()) {
                Some(OfferState::Replaced(_)) => Err(ClipboardReadError::OfferChanged),
                _ => Ok(read()?),
            },
            Some(Err(error)) => Err(error.into()),
            Some(Ok(None)) | None => Ok(None),
        })
    }

    /// The text on the system clipboard, if any.
    pub(crate) fn system_clipboard_text(&mut self) -> Option<String> {
        self.clipboard_text().ok().flatten()
    }

    /// Does the system clipboard hold something Paste can take (with nothing copied in the app)?
    /// Where the host reads its clipboard only inside a paste event, only SVG text is something to take.
    pub(crate) fn system_clipboard_pasteable(&mut self) -> bool {
        if self.clipboard.readable_any_time() {
            self.clipboard.has(&PASTE_ORDER)
        } else {
            self.system_clipboard_text().is_some_and(|t| looks_like_svg(&t))
        }
    }
}

#[cfg(test)]
mod deferred_tests {
    use craft::platform::clipboard::{ClipboardBackend, ClipboardImage, MemoryClipboard, TryLaterRead};
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use vectorcraft_color::cms;
    use vectorcraft_engine::Session;

    use super::{
        AICB, BITMAP, BUSY, CheckOffer, ClipboardError, ClipboardReadError, EMF, EPS, FREEHAND_9, Flavor, Flavour, MakeFlavour, OBJECTS,
        OFFER_CHANGED, OfferState, PNG, PUBLIC_ORDER, PassedOver, PastedOffer, SVG, SystemPaste, TEXT, UNREADABLE, VectorcraftApp, channel,
        defer_system_flavour, non_bitmap_paste_order, read_prepared,
    };

    #[test]
    fn deferred_reads_check_the_pasted_offer() {
        use OfferState::{File, Kept, Replaced};

        let art = || Ok(Some(Flavor::new(SVG, b"<svg/>".to_vec())));
        let held = || Some(b"held".to_vec());
        let held_text = || Ok(Some(Flavor::text("held")));
        let other = || Replaced(Some(b"other".to_vec()));
        let undecodable = || Err(ClipboardError::Undecodable);
        let changed = || Err(ClipboardError::Other(OFFER_CHANGED.into()));
        let busy = || Err(ClipboardError::Busy);
        for (before, after, result, text, expected) in [
            (Kept, Some(Kept), art(), None, art()),
            (Kept, Some(other()), art(), held(), changed()),
            (Replaced(None), Some(Kept), art(), None, changed()),
            (other(), Some(File), art(), held(), art()),
            (other(), Some(Kept), undecodable(), held(), changed()),
            (Kept, Some(other()), undecodable(), held(), changed()),
            (Kept, Some(Kept), undecodable(), held(), undecodable()),
            (other(), Some(File), undecodable(), held(), undecodable()),
            (Replaced(held()), Some(Replaced(held())), art(), held(), art()),
            (other(), None, held_text(), held(), held_text()),
            (other(), None, busy(), held(), busy()),
        ] {
            let after_count = usize::from(after.is_some());
            let states = Arc::new(Mutex::new(VecDeque::from_iter(std::iter::once(before.clone()).chain(after.clone()))));
            let pending = Arc::clone(&states);
            let check: CheckOffer = Box::new(move || pending.lock().unwrap().pop_front().expect("scripted offer state"));
            let offer = PastedOffer { check: Some(Arc::new(Mutex::new(check))), text };
            let reads = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&reads);
            let pending = Arc::clone(&states);
            let read = offer.checked(Box::new(move || {
                assert_eq!(pending.lock().unwrap().len(), after_count);
                count.fetch_add(1, Ordering::Relaxed);
                result
            }));
            assert_eq!(read(), expected, "before: {before:?}, after: {after:?}");
            assert_eq!(reads.load(Ordering::Relaxed), 1);
            assert!(states.lock().unwrap().is_empty());
        }
    }

    /// Like an X11 owner offering a Craft Objects clipboard while a read of its other formats fails at preparation.
    struct PublicPreparation {
        held: MemoryClipboard,
        failure: Option<ClipboardError>,
    }

    impl ClipboardBackend for PublicPreparation {
        fn write(&mut self, flavors: &[Flavor]) -> Result<usize, ClipboardError> {
            self.held.write(flavors)
        }
        fn read(&mut self, mimes: &[&str], limit: u64) -> Result<Option<Flavor>, ClipboardError> {
            self.held.read(mimes, limit)
        }
        fn read_image(&mut self, limit: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
            self.held.read_image(limit)
        }
        fn read_files(&mut self, limit: usize) -> Result<Option<Vec<PathBuf>>, ClipboardError> {
            self.held.read_files(limit)
        }
        fn has(&mut self, mimes: &[&str]) -> bool {
            self.held.has(mimes)
        }
        fn try_read_later(&mut self, mimes: &[&str], limit: u64) -> Result<Option<TryLaterRead>, ClipboardError> {
            if mimes == PUBLIC_ORDER
                && let Some(error) = &self.failure
            {
                return Err(error.clone());
            }
            self.held.try_read_later(mimes, limit)
        }
    }

    fn prepared_copy(flavors: &[Flavor], failure: Option<ClipboardError>) -> VectorcraftApp {
        let mut held = MemoryClipboard::default();
        held.write(flavors).unwrap();
        let services = crate::Services { clipboard: Some(Box::new(PublicPreparation { held, failure })), ..Default::default() };
        VectorcraftApp::new(Session::new(), services)
    }

    fn source_copy() -> Flavor {
        use serde_json::json;
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let id = session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 20})).unwrap()["id"].clone();
        session.execute("select.set", &json!({"ids": [id]})).unwrap();
        session.execute("edit.copy", &json!({})).unwrap();
        Flavor::new(OBJECTS, session.clipboard.to_objects_bundle().unwrap())
    }

    #[test]
    fn deferred_native_copy_survives_public_preparation_error() {
        let mut app = prepared_copy(&[source_copy()], Some(ClipboardError::Other("incorrect public format type".into())));
        let make = app.read_copy_later(&mut PastedOffer::default()).expect("native copy remains available").expect("deferred native copy");
        let (Ok(Some(SystemPaste::Copy(copy))), forget) = make() else { panic!("the native copy must paste") };
        assert!(copy.clip.has_art());
        assert!(!forget);
    }

    #[test]
    fn deferred_native_copy_reports_offer_replacement_over_public_preparation_error() {
        let mut app = prepared_copy(&[source_copy()], Some(ClipboardError::Other("incorrect public format type".into())));
        let check: CheckOffer = Box::new(|| OfferState::Replaced(None));
        let mut offer = PastedOffer { check: Some(Arc::new(Mutex::new(check))), text: None };
        let make = app.read_copy_later(&mut offer).expect("deferred native copy").unwrap();
        assert_eq!(make().0.err().as_deref(), Some(OFFER_CHANGED));
    }

    #[test]
    fn deferred_native_copy_reports_public_error_if_no_copy_decodes() {
        let mut app = prepared_copy(&[Flavor::new(OBJECTS, b"not a bundle".to_vec())], Some(ClipboardError::Undecodable));
        let make = app.read_copy_later(&mut PastedOffer::default()).expect("deferred invalid copy").unwrap();
        assert_eq!(make().0.err().as_deref(), Some(UNREADABLE));
    }

    #[test]
    fn deferred_native_copy_keeps_terminal_public_errors() {
        for (failure, message) in [(ClipboardError::Busy, BUSY), (ClipboardError::Other(OFFER_CHANGED.into()), OFFER_CHANGED)] {
            let mut app = prepared_copy(&[source_copy()], Some(failure));
            assert!(matches!(app.read_copy_later(&mut PastedOffer::default()), Err(error) if error.to_string() == message));
        }
    }

    #[test]
    fn deferred_native_copy_still_uses_valid_public_fallback() {
        let mut app = prepared_copy(&[Flavor::new(OBJECTS, b"not a bundle".to_vec()), Flavor::new(SVG, b"<svg/>".to_vec())], None);
        let make = app.read_copy_later(&mut PastedOffer::default()).unwrap().unwrap();
        let (Ok(Some(SystemPaste::Flavour(svg))), _) = make() else { panic!("the SVG must be used") };
        assert_eq!(svg.mime, SVG);
    }

    /// A prepared read that fails gives way to the next type asked for, and its error comes back
    /// only when none reads; a busy clipboard stops the search at once.
    #[test]
    fn prepared_reads_give_way_except_on_a_busy_clipboard() {
        let failed = || ClipboardError::Other("no metafile".into());
        let text = || -> TryLaterRead { Box::new(|| Ok(Some(Flavor::text("words")))) };
        let metafile: TryLaterRead = Box::new(move || Err(failed()));
        let mut read = read_prepared(vec![(EMF, Ok(metafile)), (TEXT, Ok(text()))]);
        assert_eq!(read(&[EMF, BITMAP, TEXT]).unwrap().map(|f| f.data), Some(b"words".to_vec()));
        assert!(matches!(read(&[EMF, TEXT]), Ok(None)), "each read is taken once");
        assert_eq!(read_prepared(vec![(EMF, Err(failed()))])(&[EMF, TEXT]).err(), Some(ClipboardReadError::Read(failed())));
        let mut busy = read_prepared(vec![(EMF, Err(ClipboardError::Busy)), (TEXT, Ok(text()))]);
        assert_eq!(busy(&[EMF, TEXT]).err(), Some(ClipboardReadError::Read(ClipboardError::Busy)));
    }

    /// A format passed over is still there when it reads as it did, the dates, names and lengths an
    /// app writes anew into PostScript data aside. A read that fails keeps its own error.
    #[test]
    fn a_format_passed_over_is_known_again_by_its_data() {
        let eps = |date: &str, x: u32| {
            let comments = format!("%!PS-Adobe-3.0 EPSF-3.0\r\n%%Title: {date}.eps\r\n%%CreationDate: {date}\n");
            let packet = format!("<?xpacket begin='' id=''?><xmp:CreateDate>{date}\n</xmp:CreateDate><?xpacket end='w'?>\n");
            format!("{comments}{packet}[ /CreationDate ({date}) /DOCINFO pdfmark\n{x} 0 moveto\n")
        };
        let changed = Err(ClipboardReadError::OfferChanged);
        for mime in [EPS, AICB] {
            let passed = PassedOver::new(&Flavor::new(mime, eps("Monday", 1).into_bytes()));
            let mut asked = vec![];
            let mut again = |f: Option<Flavor>| {
                passed.check(|mimes| {
                    asked.push(mimes.iter().map(|m| (*m).to_string()).collect::<Vec<_>>());
                    Ok(f)
                })
            };
            assert_eq!(again(Some(Flavor::new(mime, eps("Tuesday", 1).into_bytes()))), Ok(()), "{mime}");
            assert_eq!(again(Some(Flavor::new(mime, eps("Monday", 2).into_bytes()))), changed, "{mime}");
            assert_eq!(again(Some(Flavor::new(EMF, eps("Monday", 1).into_bytes()))), changed, "{mime}");
            assert_eq!(again(None), changed, "{mime}");
            assert_eq!(asked, vec![vec![mime.to_string()]; 4]);
        }
        // The preview picture is in comments, and a packet with no end leaves nothing out.
        for [one, other] in
            [["%%BeginPreview: 4 2 1 2\n% C0\n% C0\n", "%%BeginPreview: 4 2 1 2\n% 30\n% 30\n"], ["<?xpacket begin\n1", "<?xpacket begin\n2"]]
        {
            let eps = |data: &str| Flavor::new(EPS, data.as_bytes().to_vec());
            assert_eq!(PassedOver::new(&eps(one)).check(|_| Ok(Some(eps(other)))), changed, "{other}");
        }
        // Of the document information only the values vary: text that holds its names is art.
        for (one, other, same) in [
            ("[ /Title (a \\) b) /ModDate(D:1) /DOCINFO pdfmark", "[ /Title (c (d)) /ModDate <443A32> /DOCINFO pdfmark", true),
            ("<</Title (a) /CreationDate (1)>> pop", "<</Title (b) /CreationDate (2)>> pop", true),
            ("<< /Title (a) >> 1", "<< /Title (b) >> 2", false),
            ("/Title (a) def", "/Title (b) def", false),
            ("[ /ModDate (Monday) /Pages 1", "[ /ModDate (Tuesday) /Pages 2", false),
            ("(old /CreationDate) show", "(new /CreationDate) show", false),
            ("(a /ModDate (b) c) show", "(a /ModDate (d) c) show", false),
            ("/ModDate 1 def", "/ModDate 2 def", false),
            ("/ModDate (1", "/ModDate (2", false),
        ] {
            let eps = |data: &str| Flavor::new(EPS, data.as_bytes().to_vec());
            let expected = if same { Ok(()) } else { changed.clone() };
            assert_eq!(PassedOver::new(&eps(one)).check(|_| Ok(Some(eps(other)))), expected, "{other}");
        }
        // A binary header with a program and a TIFF preview at the places it gives, each an offset and a length.
        let headed = |[program, tiff]: [[usize; 2]; 2], body: &[u8]| {
            let mut data = vec![0xC5, 0xD0, 0xD3, 0xC6];
            for place in [program, [0, 0], tiff].concat() {
                data.extend(u32::try_from(place).unwrap().to_le_bytes());
            }
            data.extend([0xFF, 0xFF]);
            data.extend(body);
            Flavor::new(EPS, data)
        };
        let binary = |date: &str, x: u32, preview: &[u8]| {
            let program = eps(date, x).into_bytes();
            headed([[30, program.len()], [30 + program.len(), preview.len()]], &[&program, preview].concat())
        };
        let passed = PassedOver::new(&binary("Monday", 1, b"II*"));
        assert_eq!(passed.check(|_| Ok(Some(binary("Wednesday", 1, b"II*")))), Ok(()), "other places in the header");
        assert_eq!(passed.check(|_| Ok(Some(binary("Monday", 2, b"II*")))), changed);
        assert_eq!(passed.check(|_| Ok(Some(binary("Monday", 1, b"MM*")))), changed, "another preview");
        // The same bytes after the header, which names another program or preview among them.
        let places = |program: usize, tiff: usize| headed([[program, 5], [tiff, 3]], b"%!PS1%!PS2II*MM*");
        let passed = PassedOver::new(&places(30, 40));
        assert_eq!(passed.check(|_| Ok(Some(places(30, 40)))), Ok(()));
        assert_eq!(passed.check(|_| Ok(Some(places(35, 40)))), changed, "another program");
        assert_eq!(passed.check(|_| Ok(Some(places(30, 43)))), changed, "another preview place");
        assert_eq!(passed.check(|_| Ok(Some(places(30, 60)))), changed, "a preview outside the file");
        // In a file cut short, whose preview ends past its end, the dates still don't count.
        let cut = |date: &str, x: u32| headed([[30, 20], [9000, 9]], eps(date, x).as_bytes());
        let passed = PassedOver::new(&cut("Monday", 1));
        assert_eq!(passed.check(|_| Ok(Some(cut("Tuesday", 1)))), Ok(()));
        assert_eq!(passed.check(|_| Ok(Some(cut("Monday", 2)))), changed);
        let passed = PassedOver::new(&Flavor::new(FREEHAND_9, eps("Monday", 1).into_bytes()));
        assert_eq!(passed.check(|_| Ok(Some(Flavor::new(FREEHAND_9, eps("Tuesday", 1).into_bytes())))), changed, "every byte of other formats");
        let busy = ClipboardReadError::Read(ClipboardError::Busy);
        assert_eq!(passed.check(|_| Err(busy.clone())), Err(busy));
    }

    /// `make`'s flavour; these tests offer no copy.
    fn run(make: MakeFlavour) -> (Result<Option<Flavour>, String>, bool) {
        let (read, forget) = make();
        (read.map(|f| f.map(SystemPaste::into_flavour)), forget)
    }

    fn saved_text_probe(held: Option<&str>, responses: Vec<Result<Option<Flavor>, ClipboardReadError>>) -> (Result<Option<Flavour>, String>, bool) {
        let expected_count = responses.len();
        let mut responses = responses.into_iter().enumerate();
        let (called, calls) = channel();
        let read = Box::new(move |mimes: &[&str]| {
            let (call, response) = responses.next().expect("unexpected clipboard read");
            assert_eq!(mimes, [&[TEXT][..], &non_bitmap_paste_order(), PUBLIC_ORDER, &[BITMAP]][call]);
            called.send(()).unwrap();
            response
        });
        let result = run(defer_system_flavour(read, Some(held.map(|text| text.as_bytes().to_vec())), cms::working()));
        assert_eq!(calls.try_iter().count(), expected_count, "clipboard read count");
        result
    }

    #[test]
    fn saved_text_probe_reports_its_error_when_no_later_format_reads() {
        for later in [[Ok(None), Ok(None)], [Err("SVG read failed".into()), Err("PNG read failed".into())]] {
            let (result, forget) = saved_text_probe(Some("old text"), [Err("TEXT read failed".into())].into_iter().chain(later).collect());
            assert_eq!(result.unwrap_err(), "TEXT read failed");
            assert!(!forget);
        }
    }

    #[test]
    fn saved_text_probe_stops_on_terminal_errors_at_each_stage() {
        for error in [ClipboardReadError::OfferChanged, ClipboardError::Busy.into()] {
            for (earlier, expected_forget) in [
                (vec![], false),
                (vec![Err("TEXT read failed".into())], false),
                (vec![Err("TEXT read failed".into()), Err("SVG read failed".into())], false),
                (vec![Err("TEXT read failed".into()), Ok(None), Ok(Some(Flavor::text("https://example.test/picture.png")))], true),
            ] {
                let (result, forget) = saved_text_probe(Some("old text"), earlier.into_iter().chain([Err(error.clone())]).collect());
                assert_eq!(result.unwrap_err(), error.to_string());
                assert_eq!(forget, expected_forget);
            }
        }
    }

    #[test]
    fn saved_text_probe_matching_the_failed_copy_uses_the_internal_clipboard() {
        let (result, forget) = saved_text_probe(Some("old text"), vec![Ok(Some(Flavor::text("old text")))]);
        assert!(result.unwrap().is_none());
        assert!(!forget);
    }

    #[test]
    fn recovered_saved_text_in_the_non_bitmap_read_uses_the_internal_copy() {
        let held = "old text";
        let (result, forget) = saved_text_probe(Some(held), vec![Err("TEXT read failed".into()), Ok(Some(Flavor::text(held))), Ok(None)]);
        assert!(result.unwrap().is_none());
        assert!(!forget);
    }

    #[test]
    fn recovered_saved_text_in_the_non_bitmap_read_still_allows_a_png() {
        let held = "old text";
        let png = Flavor::new(PNG, crate::tests::sysclip::blue_png());
        let (result, forget) = saved_text_probe(Some(held), vec![Err("TEXT read failed".into()), Ok(Some(Flavor::text(held))), Ok(Some(png))]);
        assert_eq!(result.unwrap().unwrap().mime, PNG);
        assert!(!forget);
    }

    #[test]
    fn recovered_saved_text_in_the_full_read_uses_the_internal_copy() {
        for held in ["old text", "https://example.test/picture.png"] {
            for bitmap in [Ok(None), Err("PNG read failed".into())] {
                let (result, forget) =
                    saved_text_probe(Some(held), vec![Err("TEXT read failed".into()), Ok(None), Ok(Some(Flavor::text(held))), bitmap]);
                assert!(result.unwrap().is_none(), "the saved text must use the internal copy");
                assert!(!forget);
            }
        }
    }

    #[test]
    fn recovered_saved_picture_address_in_the_full_read_still_allows_a_png() {
        let held = "https://example.test/picture.png";
        let png = Flavor::new(PNG, crate::tests::sysclip::blue_png());
        let (result, forget) =
            saved_text_probe(Some(held), vec![Err("TEXT read failed".into()), Ok(None), Ok(Some(Flavor::text(held))), Ok(Some(png))]);
        assert_eq!(result.unwrap().unwrap().mime, PNG);
        assert!(!forget);
    }

    #[test]
    fn a_picture_address_survives_unreadable_bitmap_data_but_not_an_invalid_offer() {
        let address = "https://example.test/picture.png";
        let unreadable = ClipboardError::Undecodable.into();
        for error in [unreadable, ClipboardReadError::OfferChanged, ClipboardError::Busy.into()] {
            let failure = error.clone();
            let read = Box::new(move |mimes: &[&str]| {
                if mimes == PUBLIC_ORDER {
                    Ok(Some(Flavor::text(address)))
                } else if mimes == [BITMAP] {
                    Err(failure.clone())
                } else {
                    assert_eq!(mimes, non_bitmap_paste_order());
                    Ok(None)
                }
            });
            let (result, forget) = run(defer_system_flavour(read, None, cms::working()));
            if error.is_terminal() {
                assert_eq!(result.unwrap_err(), error.to_string());
            } else {
                let text = result.unwrap().unwrap();
                assert_eq!((text.mime, text.data.as_slice()), (TEXT, address.as_bytes()));
            }
            assert!(!forget);
        }
    }

    #[test]
    fn recovered_saved_text_preserves_terminal_errors() {
        let held = "https://example.test/picture.png";
        for error in [ClipboardReadError::OfferChanged, ClipboardError::Busy.into()] {
            for earlier in [
                vec![Err("TEXT read failed".into()), Ok(Some(Flavor::text(held)))],
                vec![Err("TEXT read failed".into()), Ok(None), Ok(Some(Flavor::text(held)))],
            ] {
                let (result, forget) = saved_text_probe(Some(held), earlier.into_iter().chain([Err(error.clone())]).collect());
                assert_eq!(result.unwrap_err(), error.to_string());
                assert!(!forget);
            }
        }
    }

    #[test]
    fn recovered_different_text_clears_the_failed_copy_with_or_without_saved_text() {
        let outcomes = [Some("old text"), None].map(|held| {
            let changed = || Ok(Some(Flavor::text("different text")));
            let (non_bitmap, forget_non_bitmap) = saved_text_probe(held, vec![Err("TEXT read failed".into()), changed()]);
            let (full, forget_full) = saved_text_probe(held, vec![Err("TEXT read failed".into()), Ok(None), changed()]);
            for result in [non_bitmap, full] {
                let text = result.unwrap().unwrap();
                assert_eq!(text.mime, TEXT);
                assert_eq!(text.data, b"different text");
            }
            (forget_non_bitmap, forget_full)
        });
        assert_eq!(outcomes, [(true, true); 2], "(non-bitmap, full) with saved text and with no saved text");
    }

    #[test]
    fn recovered_different_text_clears_the_failed_copy_even_when_a_picture_is_chosen() {
        let address = Flavor::text("https://example.test/picture.png");
        let png = Flavor::new(PNG, crate::tests::sysclip::blue_png());
        let (result, forget) = saved_text_probe(Some("old text"), vec![Err("TEXT read failed".into()), Ok(None), Ok(Some(address)), Ok(Some(png))]);
        assert_eq!(result.unwrap().unwrap().mime, PNG);
        assert!(forget);
    }

    /// Text saved after a failed Copy whose first check fails, then found beside an EMF and a PNG, on
    /// the first read or the read of the public formats: the saved text keeps the internal copy, not
    /// a picture as old as it, and other text replaces it, with its rows of cells or the EMF beside
    /// one row.
    #[test]
    fn recovered_text_beside_a_picture_is_checked_against_the_saved_text() {
        for (saved, text, pasted_as) in [
            ("a\tb\nc\td", "a\tb\nc\td", None),
            ("a\tb", "a\tb", None),
            ("words", "words", None),
            ("a\tb", "c\td\ne\tf", Some(TEXT)),
            ("a\tb", "c\td", Some(EMF)),
        ] {
            for first_read_fails in [false, true] {
                let mut probed = false;
                let read = Box::new(move |mimes: &[&str]| {
                    if mimes == [TEXT] {
                        return if std::mem::replace(&mut probed, true) { Ok(Some(Flavor::text(text))) } else { Err("TEXT read failed".into()) };
                    }
                    if mimes == [BITMAP] {
                        return Ok(Some(Flavor::new(PNG, crate::tests::sysclip::blue_png())));
                    }
                    if first_read_fails && mimes != PUBLIC_ORDER {
                        return Err("the first read failed".into());
                    }
                    Ok(Some(Flavor::new(EMF, b"picture".to_vec())))
                });
                let (result, forget) = run(defer_system_flavour(read, Some(Some(saved.as_bytes().to_vec())), cms::working()));
                let pasted = result.unwrap().map(|f| f.mime);
                assert_eq!((pasted, forget), (pasted_as, pasted_as.is_some()), "{saved:?}, {text:?}, first read fails: {first_read_fails}");
            }
        }
    }

    /// The same beside FreeHand's data or legacy paths, whether or not they can be read: the saved
    /// text keeps the internal copy, and FreeHand's drawing beside other text pastes.
    #[test]
    fn recovered_text_beside_other_art_is_checked_against_the_saved_text() {
        let drawing = vectorcraft_freehand::synth::demo();
        for (mime, data, text, keeps) in [
            (FREEHAND_9, drawing.clone(), "words", true),
            (FREEHAND_9, b"damaged".to_vec(), "words", true),
            (AICB, b"damaged".to_vec(), "words", true),
            (FREEHAND_9, drawing, "other words", false),
        ] {
            for first_read_fails in [false, true] {
                let mut probed = false;
                let data = data.clone();
                let read = Box::new(move |mimes: &[&str]| {
                    if mimes == [TEXT] {
                        return if std::mem::replace(&mut probed, true) { Ok(Some(Flavor::text(text))) } else { Err("TEXT read failed".into()) };
                    }
                    if first_read_fails && mimes != PUBLIC_ORDER {
                        return Err("the first read failed".into());
                    }
                    Ok(mimes.contains(&mime).then(|| Flavor::new(mime, data.clone())))
                });
                let (result, forget) = defer_system_flavour(read, Some(Some(b"words".to_vec())), cms::working())();
                let at = format!("{mime}, {text:?}, first read fails: {first_read_fails}");
                match result {
                    Ok(None) => assert!(keeps, "{at}: the internal copy was kept"),
                    Ok(Some(SystemPaste::Art(art))) => assert!(!keeps && art.read.is_ok(), "{at}: the art pasted"),
                    Ok(Some(_)) => panic!("{at}: another format pasted"),
                    Err(error) => panic!("{at}: {error}"),
                }
                assert_eq!(forget, !keeps, "{at}");
            }
        }
    }

    /// Text beside a picture that can't be read leaves the picture, also when the error would end a
    /// paste that has read nothing yet.
    #[test]
    fn a_picture_whose_text_cant_be_read_is_kept() {
        for error in ["TEXT read failed".into(), ClipboardReadError::OfferChanged, ClipboardError::Busy.into()] {
            let failure = error.clone();
            let read = Box::new(move |mimes: &[&str]| if mimes == [TEXT] { Err(failure.clone()) } else { Ok(Some(Flavor::new(EMF, vec![1]))) });
            let (result, _) = run(defer_system_flavour(read, None, cms::working()));
            assert_eq!(result.unwrap().unwrap().mime, EMF, "{error}");
        }
    }

    #[test]
    fn preflight_failure_allows_a_readable_bitmap() {
        let mut calls = 0;
        let read = Box::new(move |mimes: &[&str]| {
            calls += 1;
            if calls == 1 {
                assert!(!mimes.contains(&BITMAP));
                return Err("SVG read failed".into());
            }
            assert!(mimes.contains(&BITMAP));
            Ok(Some(Flavor { mime: PNG.into(), data: crate::tests::sysclip::blue_png() }))
        });
        let (result, forget) = run(defer_system_flavour(read, None, cms::working()));
        assert!(!forget);
        assert_eq!(result.unwrap().unwrap().mime, PNG);
    }

    /// Matching written vector formats use the internal clipboard on either read. Changed vector
    /// bytes and text use the system clipboard.
    #[test]
    fn preflight_failure_is_reported_when_no_format_reads() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        for full_request_fails in [false, true] {
            let calls = Arc::new(AtomicUsize::new(0));
            let attempts = Arc::clone(&calls);
            let read = Box::new(move |_: &[&str]| {
                if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
                    Err("SVG read failed".into())
                } else if full_request_fails {
                    Err("PNG read failed".into())
                } else {
                    Ok(None)
                }
            });
            assert_eq!(run(defer_system_flavour(read, None, cms::working())).0.unwrap_err(), "SVG read failed");
            assert!(calls.load(Ordering::Relaxed) > 1);
        }
    }

    #[test]
    fn preflight_busy_and_offer_invalidation_stop_format_attempts() {
        for error in [ClipboardReadError::OfferChanged, ClipboardError::Busy.into()] {
            let expected = error.to_string();
            let mut called = false;
            let read = Box::new(move |_: &[&str]| {
                assert!(!called, "terminal errors must not try another format");
                called = true;
                Err(error.clone())
            });
            assert_eq!(run(defer_system_flavour(read, None, cms::working())).0.unwrap_err(), expected);
        }
    }
}
