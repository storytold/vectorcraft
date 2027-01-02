//! The tags of a drawing, read in parts ([`craft_dxf::parts`]): the header, tables, objects and
//! blocks stay in memory, and so do the entities while they are few. The entities of a larger
//! drawing are read again in batches where they are drawn ([`Parts::each_batch`]), and what the rest
//! of the import looks up among them is kept in a short section of their own ([`Kept`]).

use std::collections::HashSet;
use std::ops::ControlFlow;
use std::sync::Arc;

use craft_dxf::model::{Document, EntityRecord};
use craft_dxf::parts::{Part, PartError, PartOptions, PartProgress, PartReader};
use craft_dxf::{DxfError, Tag, Value};
use vectorcraft_doc::cancel;
use vectorcraft_doc::source::{Chunks, ClosedFile, Source, SourceError, free_memory, need_memory};

use super::xref::XrefData;
use super::{Steps, reader};
use crate::dwg::{CANT_READ, Converted, NO_MEMORY};
use crate::rendition::{ReadFrom, Reader};

const TOO_LARGE: &str = "the drawing is too large to open";
const NOT_DXF: &str = "not a DXF drawing";
const DAMAGED_BINARY: &str = "this binary DXF file is damaged or cut short";
/// The error of a read that was canceled. The frontends show their own.
pub(super) const CANCELED: &str = "the reading was canceled";

/// How far the first pass, the pass for the texts of leaders and the one that draws the entities bring
/// the progress ([`super::STEPS`]).
pub(super) const READ: u64 = 700;
pub(super) const TEXTS: u64 = 800;

/// How much of a drawing is in memory at a time.
#[derive(Clone, Copy, Debug)]
pub(super) struct Room {
    /// About how many bytes a batch of blocks or entities takes ([`PartOptions::batch_bytes`]).
    pub batch_bytes: u64,
    /// The most batches of entities that stay in memory. A drawing with more is read again.
    pub batches: usize,
    /// The most group codes that stay in memory.
    pub tags: usize,
    /// The most bytes those group codes and their values take.
    pub bytes: u64,
    /// How many bytes of its DXF make one chunk of a drawing, for the limits of what it makes
    /// ([`Parts::chunks`]).
    pub chunk_bytes: u64,
}

impl Default for Room {
    /// Of the group codes, the web app holds at most this many. Elsewhere, past them the free memory
    /// decides ([`Memory::check`]).
    fn default() -> Self {
        Self { batch_bytes: 64 << 20, batches: 4, tags: craft_dxf::max_tags(), bytes: 6 << 30, chunk_bytes: 64 << 20 }
    }
}

/// About the most memory that a batch of a drawing takes with what is made of it (512 MiB).
pub(super) const CHUNK_MEMORY: u64 = 512 << 20;

/// What is read of a drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Want {
    /// Everything it draws; entities that don't fit in the [`Room`] are read again.
    Art,
    /// Its layouts, layers and external references.
    Info,
}

/// The DXF of a drawing: its file, or what its DWG file converts to.
enum Dxf<'s> {
    File(Source<'s>),
    /// A file in memory that the drawing shares.
    Bytes(Arc<Vec<u8>>),
    /// A file on disk that is opened for each read.
    Closed(ClosedFile),
    Converted(Arc<Converted>),
    /// The size of the DXF of a drawing that is all in memory, whose file is not read again.
    Done(u64),
}

impl ReadFrom for &Dxf<'_> {
    fn size(&self) -> u64 {
        match self {
            Dxf::File(source) => source.size(),
            Dxf::Bytes(bytes) => bytes.len() as u64,
            Dxf::Closed(file) => file.len(),
            Dxf::Converted(converted) => (&converted.dxf).size(),
            Dxf::Done(size) => *size,
        }
    }

    fn read_from(&self, at: u64, out: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Dxf::File(source) => source.read_from(at, out),
            Dxf::Bytes(bytes) => Source::Shared(bytes).read_from(at, out),
            Dxf::Converted(converted) => (&converted.dxf).read_from(at, out),
            Dxf::Closed(_) | Dxf::Done(_) => Err(std::io::Error::other("the file is closed")),
        }
    }
}

/// Takes the progress of a read and says whether to go on.
type Watch = Box<dyn FnMut(PartProgress) -> ControlFlow<()>>;

/// A [`Dxf`] opened to read its parts.
type Opened<'a, 's> = PartReader<Reader<&'a Dxf<'s>>, Watch>;

impl<'s> Dxf<'s> {
    /// The DXF of the drawing in `source`, and the notes of its conversion.
    fn of(source: Source<'s>) -> Result<(Self, Vec<String>), String> {
        let head = source.head();
        if let Some(why) = crate::dwg::unreadable(head) {
            return Err(why);
        }
        if crate::dwg::is_dwg(head) {
            let converted = crate::dwg::to_dxf(source)?;
            let notes = converted.notes.clone();
            return Ok((Self::Converted(converted), notes));
        }
        // A DWG version code with nothing after it.
        if [&b"AC10"[..], b"AD10"].iter().any(|magic| head.starts_with(magic)) {
            return Err("DWG: the file is cut short".into());
        }
        Ok((Self::File(source), vec![]))
    }

    /// Reads it from its start, reporting how far it is to `steps`.
    fn open(&self, room: Room, mut steps: Steps) -> Result<Opened<'_, 's>, String> {
        let mut options = PartOptions::default();
        options.batch_bytes = room.batch_bytes;
        options.max_tags = room.tags;
        let watch: Watch = Box::new(move |p| {
            steps.at(p.done, p.total);
            if cancel::is_cancelled() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        });
        PartReader::open(Reader::new(self), options, watch).map_err(|e| self.refusal(&e))
    }

    /// Why it can't be read.
    fn refusal(&self, e: &PartError) -> String {
        let head = match self {
            Self::File(source) => source.head(),
            Self::Bytes(bytes) => bytes,
            Self::Closed(_) | Self::Converted(_) | Self::Done(_) => &[],
        };
        let binary = head.starts_with(reader::BINARY_SENTINEL);
        match e {
            PartError::Canceled => CANCELED.into(),
            PartError::TooLarge { .. } | PartError::Dxf(DxfError::TooLarge { .. }) => TOO_LARGE.into(),
            PartError::Dxf(DxfError::OutOfMemory { .. }) => NO_MEMORY.into(),
            PartError::Io(e) if e.kind() == std::io::ErrorKind::OutOfMemory => NO_MEMORY.into(),
            PartError::Io(e) => format!("{CANT_READ}{e}"),
            _ if binary => DAMAGED_BINARY.into(),
            _ => NOT_DXF.into(),
        }
    }
}

/// What the import looks up among entities that are not kept, as an ENTITIES section that
/// [`reader::Drawing::read`] reads: a point in paper space when any entity is in it, the leaders and
/// the texts they point to, and the handles of the regions.
struct Kept {
    tags: Vec<Tag>,
    size: Size,
    paper: bool,
    /// The handles of the texts the leaders point to.
    texts: HashSet<u64>,
}

impl Kept {
    fn new() -> Self {
        Self { tags: vec![Tag::s(0, "SECTION"), Tag::s(2, "ENTITIES")], size: Size::default(), paper: false, texts: HashSet::new() }
    }

    fn entity(&mut self, kind: &str, tags: impl IntoIterator<Item = Tag>) {
        let from = self.tags.len();
        self.tags.push(Tag::s(0, kind));
        self.tags.extend(tags);
        self.size = self.size.plus(Size::of(self.tags.get(from..).unwrap_or_default()));
    }

    /// Takes a point in paper space when any of `entities` is in it.
    fn look_for_paper(&mut self, entities: &[EntityRecord<'_>]) {
        if !self.paper && entities.iter().any(EntityRecord::paper_space) {
            self.paper = true;
            self.entity("POINT", [Tag::i(67, 1)]);
        }
    }

    /// Takes what is looked up among `entities`, except the texts.
    fn look(&mut self, entities: &[EntityRecord<'_>]) {
        self.look_for_paper(entities);
        for e in entities {
            match e.kind {
                "LEADER" => {
                    self.want(e);
                    self.entity(e.kind, e.tags.iter().cloned());
                }
                "REGION" => self.entity(e.kind, e.record().handle().map(|h| Tag::s(5, format!("{h:X}")))),
                _ => {}
            }
        }
    }

    /// Wants the text that `e` points to when it is a leader.
    fn want(&mut self, e: &EntityRecord<'_>) {
        if e.kind == "LEADER" {
            self.texts.extend(e.groups().handle(340));
        }
    }

    /// Takes the texts among `entities` that the leaders point to.
    fn take_texts(&mut self, entities: &[EntityRecord<'_>]) {
        for e in entities.iter().filter(|e| e.kind == "MTEXT") {
            if e.record().handle().is_some_and(|h| self.texts.contains(&h)) {
                self.entity(e.kind, e.tags.iter().cloned());
            }
        }
    }

    fn section(mut self) -> Vec<Tag> {
        self.tags.push(Tag::s(0, "ENDSEC"));
        self.tags
    }
}

/// How much memory tags take.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Size {
    tags: usize,
    pub bytes: u64,
}

impl Size {
    pub fn of(tags: &[Tag]) -> Self {
        let text = |tag: &Tag| match &tag.value {
            Value::Str(text) | Value::Hex(text) | Value::Invalid(text) => text.len(),
            Value::Real(_) | Value::Int(_) | Value::Bool(_) => 0,
        };
        let bytes = tags.iter().map(|tag| (size_of::<Tag>() + text(tag)) as u64).sum();
        Self { tags: tags.len(), bytes }
    }

    fn plus(self, more: Self) -> Self {
        Self { tags: self.tags.saturating_add(more.tags), bytes: self.bytes.saturating_add(more.bytes) }
    }

    fn fits(self, room: Room) -> bool {
        self.tags <= room.tags && self.bytes <= room.bytes
    }
}

/// The tags in memory while a drawing is read.
struct Memory {
    room: Room,
    /// Everything outside the blocks and the entities, then the blocks.
    held: Vec<Vec<Tag>>,
    size: Size,
    /// The entities, while they fit.
    entities: Vec<Vec<Tag>>,
    entities_size: Size,
    /// Whether the entities didn't fit.
    in_batches: bool,
}

impl Memory {
    fn add(&mut self, part: Vec<Tag>) {
        self.size = self.size.plus(Size::of(&part));
        self.held.push(part);
    }

    /// Holds a batch of entities. When there is no room for it, all of them are let go.
    fn add_entities(&mut self, batch: Vec<Tag>) {
        if self.in_batches {
            return;
        }
        self.entities_size = self.entities_size.plus(Size::of(&batch));
        self.entities.push(batch);
        let fits = self.entities.len() <= self.room.batches && self.size.plus(self.entities_size).fits(self.room);
        if !fits {
            self.in_batches = true;
            self.entities = vec![];
            self.entities_size = Size::default();
        }
    }

    /// Fails when what is in memory, with `kept` when that takes the place of the entities, has no room and
    /// there is no free memory for another batch. Where the free memory isn't known, and in the web app, only the
    /// room is allowed.
    fn check(&self, kept: &Kept) -> Result<(), String> {
        let with = if self.in_batches { kept.size } else { self.entities_size };
        if self.size.plus(with).fits(self.room) {
            return Ok(());
        }
        if cfg!(target_family = "wasm") || free_memory().is_none() {
            return Err(TOO_LARGE.into());
        }
        need_memory(CHUNK_MEMORY).map_err(|_| NO_MEMORY.into())
    }
}

/// Why the file of a drawing can't be read.
fn unread(e: &SourceError) -> String {
    match e {
        SourceError::Io(e) => format!("{CANT_READ}{e}"),
        e => e.to_string(),
    }
}

impl Parts<'static> {
    /// Reads all that the DXF or DWG drawing in `file` draws, and fails when the file changes meanwhile.
    /// A file on disk is not kept open: [`Self::each_batch`] opens it again, and fails when it changed.
    pub fn read_owned(file: XrefData, room: Room) -> Result<Self, String> {
        let read = Parts::read(file.source(), room, Want::Art);
        file.source().finish().map_err(|e| unread(&e))?;
        let Parts { dxf, file_bytes, room, held, in_batches, notes } = read?;
        let dxf = match (dxf, &file) {
            (dxf, _) if !in_batches => Dxf::Done((&dxf).size()),
            (Dxf::Converted(converted), _) => Dxf::Converted(converted),
            (_, XrefData::Memory(bytes)) => Dxf::Bytes(bytes.clone()),
            (_, XrefData::Disk(file)) => Dxf::Closed(file.to_reopen()),
        };
        Ok(Self { dxf, file_bytes, room, held, in_batches, notes })
    }
}

impl std::fmt::Debug for Parts<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Parts").field("file_bytes", &self.file_bytes).field("in_batches", &self.in_batches).finish_non_exhaustive()
    }
}

/// A drawing read.
pub(super) struct Parts<'s> {
    dxf: Dxf<'s>,
    /// The size of the drawing's own file.
    file_bytes: u64,
    room: Room,
    /// The tags in memory, each a list that [`Document::read`] reads: everything outside the blocks and
    /// the entities, then the blocks, then the entities or what is looked up among them.
    pub held: Vec<Vec<Tag>>,
    /// Whether the entities are not in `held`, but read by [`Self::each_batch`].
    in_batches: bool,
    /// What the read left out: where the file is damaged, and what the DWG conversion couldn't read.
    pub notes: Vec<String>,
}

impl<'s> Parts<'s> {
    /// Reads `want` of the DXF or DWG drawing in `source`.
    pub fn read(source: Source<'s>, room: Room, want: Want) -> Result<Self, String> {
        let (dxf, conversion_notes) = Dxf::of(source)?;
        let start = if matches!(dxf, Dxf::Converted(_)) { crate::dwg::CONVERTED } else { 0 };
        let file_bytes = source.len();
        let mut reader = dxf.open(room, Steps::new(file_bytes, start, READ))?;
        let mut memory = Memory { room, held: vec![], size: Size::default(), entities: vec![], entities_size: Size::default(), in_batches: false };
        let mut kept = Kept::new();
        // Whether there is a paper layout, which is all that is wanted of the entities for `Want::Info`.
        let mut paper = None;
        let mut ended = false;
        while let Some(part) = reader.next_part().map_err(|e| dxf.refusal(&e))? {
            match part {
                Part::Entities(_) if want == Want::Info && *paper.get_or_insert_with(|| reader::has_paper_layout(&document(&memory.held))) => break,
                Part::Entities(batch) if want == Want::Info => {
                    memory.in_batches = true;
                    kept.look_for_paper(&Document::read(&batch).entities);
                    paper = Some(kept.paper);
                }
                Part::Entities(batch) => {
                    kept.look(&Document::read(&batch).entities);
                    memory.add_entities(batch);
                }
                Part::Drawing(part) => {
                    ended = part.last().is_some_and(|tag| tag.code == 0 && tag.str_ref().is_some_and(|value| value.trim_end() == "EOF"));
                    memory.add(part);
                }
                Part::Blocks(part) => memory.add(part),
                _ => {}
            }
            memory.check(&kept)?;
        }
        let mut notes: Vec<String> = match reader.damaged() {
            Some(line) => vec![format!("the file is damaged at line {line}: what follows is left out")],
            None if !ended => vec!["the DXF end-of-file marker is missing: the drawing may be incomplete".into()],
            None => vec![],
        };
        drop(reader);
        notes.extend(conversion_notes);
        let mut parts = Self { dxf, file_bytes, room, held: std::mem::take(&mut memory.held), in_batches: memory.in_batches, notes };
        if memory.in_batches {
            if want == Want::Art {
                parts.find_texts(&mut kept, &memory)?;
            }
            parts.held.push(kept.section());
        } else {
            parts.held.append(&mut memory.entities);
        }
        Ok(parts)
    }

    /// The tags in memory as one drawing.
    pub fn document(&self) -> Document<'_> {
        document(&self.held)
    }

    /// This drawing when its entities are not in memory, so that they are read by [`Self::each_batch`].
    pub fn not_held(&self) -> Option<&Self> {
        self.in_batches.then_some(self)
    }

    /// How much memory the tags held take.
    pub fn held_bytes(&self) -> u64 {
        self.held.iter().map(|tags| Size::of(tags).bytes).sum()
    }

    /// How many bytes of DXF the drawing has.
    pub fn dxf_bytes(&self) -> u64 {
        (&self.dxf).size()
    }

    /// The chunks of a drawing whose DXF, and that of the drawings it references, takes `dxf_bytes`.
    pub fn chunks(&self, dxf_bytes: u64) -> Chunks {
        Chunks::of(dxf_bytes, self.room.chunk_bytes)
    }

    /// Hands every entity of the ENTITIES section to `draw`, a batch at a time, in file order. An error of
    /// `draw` ends the read.
    pub fn each_batch(&self, draw: impl FnMut(&[EntityRecord<'_>]) -> Result<(), String>) -> Result<(), String> {
        self.batches(TEXTS, super::STEPS, draw)
    }

    fn batches(&self, from: u64, to: u64, draw: impl FnMut(&[EntityRecord<'_>]) -> Result<(), String>) -> Result<(), String> {
        let Dxf::Closed(file) = &self.dxf else { return self.batches_of(&self.dxf, from, to, draw) };
        let file = file.open().map_err(|e| unread(&e))?;
        let source = Source::File(&file);
        let read = self.batches_of(&Dxf::File(source), from, to, draw);
        source.finish().map_err(|e| unread(&e))?;
        read
    }

    /// [`Self::batches`] of `dxf`, this drawing's DXF opened.
    fn batches_of(&self, dxf: &Dxf<'_>, from: u64, to: u64, mut draw: impl FnMut(&[EntityRecord<'_>]) -> Result<(), String>) -> Result<(), String> {
        let mut reader = dxf.open(self.room, Steps::new(self.file_bytes, from, to))?;
        while let Some(part) = reader.next_part().map_err(|e| dxf.refusal(&e))? {
            if let Part::Entities(tags) = part {
                draw(&Document::read(&tags).entities)?;
            }
        }
        Ok(())
    }

    /// Adds the texts that the leaders point to, those in blocks too, to `kept`. The file is read again
    /// only when a leader points to one.
    fn find_texts(&self, kept: &mut Kept, memory: &Memory) -> Result<(), String> {
        for block in &self.document().blocks {
            block.entities.iter().for_each(|e| kept.want(e));
        }
        if kept.texts.is_empty() {
            return Ok(());
        }
        self.batches(READ, TEXTS, |entities| {
            kept.take_texts(entities);
            memory.check(kept)
        })
    }
}

/// The drawing whose tags are in `held`, in the order of [`Parts::held`].
pub(super) fn document(held: &[Vec<Tag>]) -> Document<'_> {
    let mut parts = held.iter().map(|tags| Document::read(tags));
    let mut whole = parts.next().unwrap_or_default();
    for part in parts {
        whole.blocks.extend(part.blocks);
        whole.entities.extend(part.entities);
    }
    whole
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drawing_the_memory_does_not_hold_is_not_called_damaged() {
        for bytes in [&b"0\nSECTION\n"[..], reader::BINARY_SENTINEL] {
            let e = PartError::Dxf(DxfError::OutOfMemory { tags: 5 });
            assert_eq!(Dxf::File(Source::Borrowed(bytes)).refusal(&e), NO_MEMORY);
        }
    }

    #[test]
    fn a_file_the_system_does_not_read_gives_the_error_of_the_system() {
        let e = || std::io::Error::other("no files");
        assert_eq!(unread(&SourceError::Io(e())), format!("{CANT_READ}no files"));
        assert_eq!(Dxf::File(Source::Borrowed(b"")).refusal(&PartError::Io(e())), format!("{CANT_READ}no files"));
        assert_eq!(unread(&SourceError::Changed), SourceError::Changed.to_string());
    }
}
