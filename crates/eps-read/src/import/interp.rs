//! The interpreter: the operand and dictionary stacks, running objects and procedures, and the
//! operators that don't draw (stack, arithmetic, control, composites, dictionaries).
//!
//! Every operation counts against a budget and procedures nest only so deep, so a looping or
//! recursing program ends with [`PsError::Limit`] instead of hanging.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

use craft_geom::Affine;
use vectorcraft_doc::source::{Chunks, Room};

use super::data::Stream;
use super::graphics::{GState, Out};
use super::lex::{IMMEDIATE, Lexer, number};
use super::obj::{Dict, DictRef, Held, Key, Obj, Op, PsError, Res, Shared, ps_err};

/// Most operations one file may run, whatever its length.
const MAX_OPS: u64 = 50_000_000;

#[cfg(test)]
thread_local! {
    /// The most operations one file may run on this thread, whatever its length ([`MAX_OPS`] unless
    /// a test lowered it).
    static OPS_LIMIT: std::cell::Cell<u64> = const { std::cell::Cell::new(MAX_OPS) };
}

/// The most operations one file may run, whatever its length: [`MAX_OPS`].
#[cfg(not(test))]
const fn max_ops() -> u64 {
    MAX_OPS
}

/// The most operations one file may run, whatever its length: [`OPS_LIMIT`] of this thread.
#[cfg(test)]
pub(crate) fn max_ops() -> u64 {
    OPS_LIMIT.get()
}

/// Runs `f` with [`max_ops`] set to `limit` on this thread, and restores it afterwards.
#[cfg(test)]
pub(crate) fn with_ops_limit<R>(limit: u64, f: impl FnOnce() -> R) -> R {
    struct Restore(u64);
    impl Drop for Restore {
        fn drop(&mut self) {
            OPS_LIMIT.set(self.0);
        }
    }
    let _restore = Restore(OPS_LIMIT.replace(limit));
    f()
}

#[cfg(test)]
thread_local! {
    /// The most memory the objects a program holds take at one time on this thread ([`MAX_MEMORY`]
    /// unless a test lowered it).
    static LIVE_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_MEMORY) };
}

/// The most memory (bytes) the strings, arrays, dictionaries and graphics states a program holds
/// take at one time: [`MAX_MEMORY`].
#[cfg(not(test))]
const fn max_live() -> usize {
    MAX_MEMORY
}

/// The most memory (bytes) the strings, arrays, dictionaries and graphics states a program holds
/// take at one time: [`LIVE_LIMIT`] of this thread.
#[cfg(test)]
pub(crate) fn max_live() -> usize {
    LIVE_LIMIT.get()
}

/// Runs `f` with [`max_live`] set to `limit` on this thread, and restores it afterwards.
#[cfg(test)]
pub(crate) fn with_live_limit<R>(limit: usize, f: impl FnOnce() -> R) -> R {
    struct Restore(usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            LIVE_LIMIT.set(self.0);
        }
    }
    let _restore = Restore(LIVE_LIMIT.replace(limit));
    f()
}

/// More operations a file may run for each byte of its program: a large file that draws a lot
/// runs proportionally more, and stays bounded by its length.
const OPS_PER_BYTE: u64 = 64;
/// Deepest procedure nesting, where the stack has room for it ([`Interp::stack_room`]).
pub(super) const MAX_DEPTH: u32 = 400;
/// Most operators other than the control ones ([`is_control`]) that may run procedures inside one
/// another on the caller's thread. The engine that runs the web app keeps part of each level on a
/// stack of its own, which can't be measured: a `kshow`, its procedure and the name that runs it
/// take 17 kB together, 24 of them about 400 kB.
pub(super) const MAX_NESTED_OPS: u32 = 24;
/// Most stack (bytes) nested procedures may take on the caller's thread, whose stack may be 1 MB
/// (the web's only one). A level takes 0.5 to 5.6 kB, by the operator that runs the procedure.
pub(super) const STACK_ROOM: usize = 384 << 10;
/// Most stack (bytes) nested procedures may take on a thread with a deep stack
/// ([`vectorcraft_text::with_deep_stack`], 16 MB): the rest is left for what the innermost one runs.
pub(super) const DEEP_STACK_ROOM: usize = 12 << 20;
/// Most operands on the stack.
const MAX_STACK: usize = 100_000;
/// Largest array, string or dictionary a program may make.
pub(crate) const MAX_ALLOC: usize = 1 << 22;
/// Most dictionaries on the dictionary stack.
const MAX_DICTS: usize = 1000;
/// Most saved graphics states.
pub(crate) const MAX_GSAVE: usize = 1000;
/// Most read-only procedures remembered (see `Interp::readonly`); each keeps its procedure.
const MAX_READONLY: usize = 1 << 16;
/// Most memory (bytes) a program may ask for in all: strings, arrays, decoded data, images,
/// saved paths. The strings, arrays and dictionaries a program holds at one time have a limit of
/// their own, as large ([`max_live`]). Both are for each chunk of the program ([`Chunks::of_art`]).
const MAX_MEMORY: usize = 1 << 30;
/// The error of a program longer than one chunk that takes the memory there is.
pub(super) const NO_MEMORY: PsError = PsError::Limit("there is not enough memory to read it");

/// Whether `op` is a control operator: a level through one takes about 1 kB of stack, as a call does.
fn is_control(op: Op) -> bool {
    matches!(op, Op::Exec | Op::If | Op::IfElse | Op::For | Op::Repeat | Op::Loop | Op::Forall | Op::Stopped)
}

/// Where the stack of this thread has grown to: the address of a value on it.
#[inline(never)]
fn stack_address() -> usize {
    let here = 0u8;
    std::ptr::from_ref(std::hint::black_box(&here)).addr()
}

pub(crate) struct Interp<'a> {
    /// The list of the arrays and dictionaries made since this started ([`super::obj::track`]).
    made: u64,
    /// The bytes of the strings, arrays and dictionaries alive on this thread when this started
    /// ([`super::obj::live_bytes`]).
    live_before: usize,
    /// The names the scanner made that the program can keep ([`Interp::count_name`]), and those of the
    /// inks of its color spaces ([`Interp::hold_name`]).
    names_scanned: super::obj::Names,
    /// The program's own file, one object whatever number of times `currentfile` gives it.
    pub program_file: Rc<RefCell<Stream>>,
    pub lex: Lexer<'a>,
    /// The files being run (`cvx exec`), innermost last: the program reads from the last one, and
    /// it is `currentfile` while it runs.
    pub running: Vec<Rc<RefCell<Stream>>>,
    pub stack: Vec<Obj>,
    pub dicts: Vec<DictRef>,
    /// Stack positions of dictionaries that list glyph names on demand.
    pub(super) glyph_dicts: Vec<usize>,
    system: DictRef,
    user: DictRef,
    global: DictRef,
    status: DictRef,
    error: DictRef,
    /// `internaldict`'s dictionary, for font programs.
    internal: DictRef,
    /// `FontDirectory`: fonts defined with `definefont`.
    pub fonts: DictRef,
    /// Resources by category (`defineresource`).
    resources: DictRef,
    pub(super) depth: u32,
    /// The operators running now other than the control ones ([`is_control`]).
    nested_ops: u32,
    /// Where the stack was when this was made ([`stack_address`]).
    stack_start: usize,
    /// Most stack (bytes) nested procedures may take from there: [`STACK_ROOM`], or
    /// [`DEEP_STACK_ROOM`] where there is that much.
    pub(super) stack_room: usize,
    ops: u64,
    /// Most operations this program may run: [`MAX_OPS`] and [`OPS_PER_BYTE`] for each byte.
    max_ops: u64,
    /// The chunks of the program ([`Chunks::of_art`]).
    chunks: Chunks,
    /// Bytes asked for so far (see [`MAX_MEMORY`]).
    allocated: usize,
    /// The memory for what is asked for, and for what is held, past one chunk's limit.
    room: [Room; 2],
    /// The most bytes counted at one time since the innermost pattern's cell being drawn started.
    pub(super) peak: usize,
    /// The program is drawing something it can do without, which may take it to half of its memory
    /// and operations at most (see [`Self::limits`]).
    pub(super) sparing: bool,
    seed: u32,
    /// The `save`s not restored yet, oldest first.
    saves: Vec<SaveMark>,
    /// How many `save`s the program made so far: the number of the last one.
    saves_made: u64,
    /// How many of those in `saves`, from the oldest on, `restore` refuses: those made before the
    /// art the program is drawing that it can do without.
    pub(super) kept_saves: usize,
    /// While [`Self::on_spare`] works out values: what to put back after it, oldest first.
    undo: Option<Vec<Undo>>,
    /// What dictionary entries were before they changed since the oldest `save` (dictionary,
    /// key, old value): `restore` puts them back, as restoring local VM does (PLRM 3rd ed.,
    /// §3.7.3 "Save and Restore": composite objects get the values they had at the `save`).
    journal: Vec<(DictRef, Key, Option<Obj>)>,
    /// Where the error that is unwinding was raised (see [`Fault`]).
    pub fault: Option<Fault>,
    /// The width a Type 3 glyph procedure gave (`setcachedevice`, `setcharwidth`).
    pub glyph_width: Option<[f64; 2]>,
    /// The TrueType data of the Type 42 fonts drawn so far, by their `sfnts` array (see
    /// `type42`; `None` when it can't be read), the most recently used last.
    pub type42: Type42Cache,
    /// The `sfnts` arrays whose TrueType data has been counted against [`MAX_MEMORY`]: a font
    /// read again after it left `type42` doesn't count again.
    pub type42_counted: HashSet<Shared<Obj>>,
    /// The mappings of the CMaps shown with so far, by their range arrays (see `cid`), the most
    /// recent last.
    pub cmaps: super::cid::CMaps,
    /// The Type 1 fonts read from the encrypted part of their programs, by the `CharStrings`
    /// dictionary given to their font dictionaries (see `type1`).
    pub type1: Vec<(DictRef, Rc<super::type1::Font>)>,
    /// What the `CharStrings` dictionaries of the fonts the file only names are copied from, by the installed font they are
    /// set in and the names they can have (see `text`).
    pub char_strings: HashMap<(Option<u32>, super::text::GlyphNames), Dict>,
    /// Those dictionaries of the fonts with Latin letters, each with the installed font it stands for: the
    /// other glyph names are looked up there (see `text`). The last dictionary has the names of those that
    /// the program has removed.
    pub named_faces: Vec<(DictRef, std::sync::Arc<vectorcraft_text::FontFace>, DictRef)>,
    /// The CIDFonts a FontSet's Compact Font Format data defined, by the dictionary that stands for
    /// the data in theirs: the data and the font's index in it (see `cid`).
    pub cff: Vec<(DictRef, Rc<super::cid::Cff>)>,
    /// The decrypted subroutines of Type 0 CIDFonts (see `cid`).
    pub cid_subrs: super::cid::CidSubrs,
    /// The character collections of the CIDFonts the file only names, by name, and the CID →
    /// Unicode CMaps read for them (see `cid`).
    pub cid_collections: super::cid::Collections,
    /// The font number `usefont` gave the CMap mappings that follow.
    pub cmap_font: i64,
    /// The predefined CMaps type was set in so far, by name, with how their strings decode
    /// (`None` when one can't be read; see `text`).
    pub predefined_cmaps: Vec<(Rc<str>, Option<Rc<super::predefined_cmap::CMapCodes>>)>,
    /// The font a `kshow` procedure sees as current while type in a CIDFont only named is set in
    /// a font of its own (see `text`).
    pub kshow_font: Option<DictRef>,
    /// The `cshow` procedure running over a composite font's type, with the font it sees as
    /// current (see `text`).
    pub cshow: Option<super::text::CShowFont>,
    pub g: GState,
    pub saved: Vec<GState>,
    pub out: Out,
    /// The program is in the legacy Illustrator format: its group operators `u` … `U` (at the top
    /// level, whatever its prolog defines them as) are groups (see the module docs of `import`).
    pub illustrator: bool,
    /// One of VectorCraft's own writers wrote the program. It writes `Interpolate false` for the
    /// document's pixelated images and nothing for the others, so an image without the entry is
    /// smoothed, as it was in the document.
    pub own_writer: bool,
    /// Procedures that are read-only: those `bind` went into inside another procedure, and those
    /// given to `readonly`, `executeonly` or `noaccess`. `bind` leaves them alone (PLRM 3rd ed.,
    /// `bind` in chapter 8), so a procedure bound when it was defined keeps the names it didn't
    /// bind then, whatever operators they name by the time a later procedure that holds it is bound.
    readonly: HashSet<Shared<Obj>>,
    /// The interpreter's own strings, `product` and `version`: read-only, whatever dictionary or
    /// interval a program reaches them through (see [`Interp::write_str`]).
    own_strings: [Shared<u8>; 2],
}

/// Where a PostScript error was raised: the operator that raised it (none for an unknown name)
/// and the named procedures it ran in, innermost first, so the user and we can see the cause.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Fault {
    pub op: Option<&'static str>,
    pub procs: Vec<Rc<str>>,
}

/// The TrueType data of Type 42 fonts by their `sfnts` array (see [`Interp::type42`]).
pub(crate) type Type42Cache = Vec<(Shared<Obj>, Option<Rc<super::type42::Font>>)>;

/// Most procedure names a [`Fault`] keeps.
const FAULT_PROCS: usize = 3;

/// What is left of a budget apart from the program's (see [`Interp::on_spare`]): operations, and
/// bytes asked for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spare {
    pub ops: u64,
    pub memory: usize,
}

/// What ends a program that [`Interp::on_spare`] runs when it does more than work out values. It is
/// not an error `stopped` catches: the program would go on to other values than it has on its own.
const NOT_FOR_VALUES: PsError = PsError::Limit("a value is worked out with an operator that does more than that");

/// What a change made while [`Interp::on_spare`] works out values replaced.
enum Undo {
    /// The value of a dictionary's entry (`None`: it had no such entry).
    Entry(DictRef, Key, Option<Obj>),
    /// The items of a run of an array.
    Items(Shared<Obj>, Vec<Obj>),
    /// The bytes of a run of a string.
    Bytes(Shared<u8>, Vec<u8>),
    /// How many entries a dictionary had room for before it grew (`maxlength` tells).
    Room(DictRef, usize),
}

/// Make the entry `k` of `d` what it was: `old`, or none.
fn put_back(d: &DictRef, k: Key, old: Option<Obj>) {
    let mut d = d.borrow_mut();
    match old {
        Some(v) => d.insert(k, v),
        None => d.remove(&k),
    };
}

/// Where a `save` was made: the journal's length then, and the number its save object
/// ([`Obj::Save`]) and the graphics state it saved ([`GState::save`]) have, which no other `save`
/// of the program gets.
#[derive(Clone, Debug)]
struct SaveMark {
    number: u64,
    journal: usize,
    /// What its [`Obj::Save`] objects share: gone when the program holds none of them.
    object: Weak<u64>,
}

fn new_dict() -> DictRef {
    DictRef::new(Dict::new())
}

/// An encoding vector: 256 `/.notdef` names (type is read as Latin-1 whatever the encoding).
fn encoding() -> Obj {
    Obj::array(vec![Obj::name(".notdef"); 256])
}

/// The resource categories there are to begin with (instances of `Category`).
const CATEGORIES: &str = "Category Generic Font CIDFont CMap FontSet Encoding Form Pattern ProcSet ColorSpace Halftone \r
                          ColorRendering IdiomSet InkParams TrapParams OutputDevice ControlLanguage Localization PDL HWOptions \r
                          Filter ColorSpaceFamily Emulator IODevice ColorRenderingType FMapType FontType FormType HalftoneType \r
                          ImageType PatternType FunctionType ShadingType";

impl<'a> Interp<'a> {
    /// An interpreter of the program `src`.
    #[cfg(test)]
    pub fn new(src: &'a [u8], g: GState, out: Out) -> Self {
        Self::over(Lexer::new(src), g, out)
    }

    /// An interpreter of the program that `lex` scans.
    pub fn over(lex: Lexer<'a>, g: GState, out: Out) -> Self {
        let made = super::obj::track();
        let live_before = super::obj::live_bytes();
        let system = new_dict();
        // The standard encodings are also instances of the Encoding category, the same arrays
        // (PLRM 3rd ed., §3.9.2 and `findencoding`, <https://www.adobe.com/jp/print/postscript/pdfs/PLRM.pdf>).
        let encodings = new_dict();
        let (product, version) = (Shared::new(b"VectorCraft".to_vec()), Shared::new(b"3010".to_vec()));
        let own_strings = [product.clone(), version.clone()];
        let (product, version, revision) = (Obj::Str(product), Obj::Str(version), Obj::Int(1));
        {
            let mut d = system.borrow_mut();
            for (op, name) in Op::ALL.iter().filter(|(op, _)| !Op::PROCSET.contains(op)) {
                d.insert(Key::name(name), Obj::Op(*op));
            }
            for name in ["StandardEncoding", "ISOLatin1Encoding"] {
                let e = encoding();
                d.insert(Key::name(name), e.clone());
                encodings.borrow_mut().insert(Key::name(name), e);
            }
            // The constants, and what the interpreter is, as values (PLRM 3rd ed., §8.2): `get` and
            // `load` find the value itself (`systemdict /languagelevel get 2 ge`), and run, the
            // name pushes it all the same.
            for (name, v) in [
                ("true", Obj::Bool(true)),
                ("false", Obj::Bool(false)),
                ("null", Obj::Null),
                ("languagelevel", Obj::Int(3)),
                ("version", version),
                ("product", product.clone()),
                ("revision", revision.clone()),
                ("serialnumber", Obj::Int(0)),
            ] {
                d.insert(Key::name(name), v);
            }
        }
        // Each category's implementation dictionary (`/Generic /Category findresource`).
        let categories: Dict =
            CATEGORIES.split_whitespace().map(|c| (Key::name(c), Obj::dict(Dict::from([(Key::name("Category"), Obj::name(c))])))).collect();
        let resources = new_dict();
        resources.borrow_mut().insert(Key::name("Category"), Obj::dict(categories));
        resources.borrow_mut().insert(Key::name("Encoding"), Obj::Dict(encodings));
        // The procedure sets that build CMaps and CIDFonts (CIDInit) and font sets (FontSetInit),
        // and the predefined Identity CMaps.
        let cid_init: Dict = Op::PROCSET.iter().map(|op| (Key::name(op.name()), Obj::Op(*op))).collect();
        let font_set_init = Dict::from([(Key::name("StartData"), Obj::Op(Op::StartData))]);
        resources.borrow_mut().insert(
            Key::name("ProcSet"),
            Obj::dict(Dict::from([(Key::name("CIDInit"), Obj::dict(cid_init)), (Key::name("FontSetInit"), Obj::dict(font_set_init))])),
        );
        resources.borrow_mut().insert(
            Key::name("CMap"),
            Obj::dict(Dict::from([
                (Key::name("Identity-H"), super::cid::identity("Identity-H", false)),
                (Key::name("Identity-V"), super::cid::identity("Identity-V", true)),
            ])),
        );
        let fonts = new_dict();
        system.borrow_mut().insert(Key::name("FontDirectory"), Obj::Dict(fonts.clone()));
        for name in ["GlobalFontDirectory", "SharedFontDirectory"] {
            system.borrow_mut().insert(Key::name(name), Obj::Dict(fonts.clone()));
        }
        let (user, global, status, error) = (new_dict(), new_dict(), new_dict(), new_dict());
        // Programs older than language level 2 ask statusdict for the product and its revision, with the same
        // values as systemdict's (PostScript Language Reference Supplement for versions 3010 and 3011, §6.2,
        // <https://web.archive.org/web/2016/http://partners.adobe.com/public/developer/en/ps/PS3010and3011.Supplement.pdf>),
        // and for how many process colors the device prints in. Without that number they take it for a device
        // that prints in black alone.
        status.borrow_mut().extend([(Key::name("product"), product), (Key::name("revision"), revision), (Key::name("processcolors"), Obj::Int(4))]);
        // Errors don't reach the program's handler, but prologs wrap the one they find.
        error.borrow_mut().insert(Key::name("handleerror"), Obj::proc(vec![]));
        // The standard dictionaries are values in systemdict, so `get`, `load` and `where` find
        // them as dictionaries (`/globaldict where { /globaldict get begin } if`).
        for (name, d) in [
            ("systemdict", &system),
            ("userdict", &user),
            ("globaldict", &global),
            ("statusdict", &status),
            ("errordict", &error),
            ("$error", &error),
        ] {
            system.borrow_mut().insert(Key::name(name), Obj::Dict(d.clone()));
        }
        let max_ops = max_ops().saturating_add((lex.left() as u64).saturating_mul(OPS_PER_BYTE));
        let chunks = Chunks::of_art(lex.left() as u64);
        let out = out.in_chunks(chunks);
        Self {
            made,
            live_before,
            names_scanned: super::obj::Names::default(),
            program_file: Rc::new(RefCell::new(Stream::Current)),
            lex,
            running: vec![],
            stack: vec![],
            dicts: vec![system.clone(), global.clone(), user.clone()],
            glyph_dicts: vec![],
            system,
            user,
            global,
            status,
            error,
            internal: new_dict(),
            fonts,
            resources,
            depth: 0,
            nested_ops: 0,
            stack_start: stack_address(),
            stack_room: STACK_ROOM,
            ops: 0,
            max_ops,
            chunks,
            allocated: 0,
            room: [Room::new(MAX_MEMORY, 1), Room::new(max_live(), 1)],
            peak: 0,
            sparing: false,
            seed: 1,
            saves: vec![],
            saves_made: 0,
            kept_saves: 0,
            undo: None,
            journal: vec![],
            fault: None,
            glyph_width: None,
            type42: vec![],
            cmaps: vec![],
            type1: vec![],
            char_strings: HashMap::new(),
            named_faces: vec![],
            cff: vec![],
            cid_subrs: vec![],
            cid_collections: super::cid::Collections::default(),
            cmap_font: 0,
            predefined_cmaps: vec![],
            kshow_font: None,
            cshow: None,
            type42_counted: HashSet::new(),
            g,
            saved: vec![],
            out,
            illustrator: false,
            own_writer: false,
            readonly: HashSet::new(),
            own_strings,
        }
    }

    /// Run the program to its end, its first `showpage` or `quit`, or the first object there is no room for
    /// ([`Out::full`]).
    pub fn run(&mut self) -> Res {
        match self.run_tokens() {
            Err(PsError::Quit) => Ok(()),
            end => end,
        }
    }

    fn run_tokens(&mut self) -> Res {
        loop {
            // The end counts as an operation, so a limit that the last one went past, or that an image
            // left out hid, ends the program with its error.
            let Some(o) = self.lex.next()? else { return self.tick() };
            let o = self.scanned(o, self.lex.immediate)?;
            // A group begins before its `u` runs (`Some(true)`) and ends after its `U`
            // has (`Some(false)`).
            let group = match &o {
                Obj::Exec(name) if self.illustrator => match &**name {
                    "u" => Some(true),
                    "U" => Some(false),
                    _ => None,
                },
                _ => None,
            };
            if group == Some(true) {
                self.out.begin_group();
            }
            self.exec_token(o)?;
            if group == Some(false) {
                self.out.end_group();
            }
        }
    }

    /// Empty the standard dictionaries, so the memory they hold is freed with the interpreter:
    /// systemdict holds itself, and programs link dictionaries into each other.
    pub fn release(&mut self) {
        for d in [&self.system, &self.user, &self.global, &self.status, &self.error, &self.internal, &self.fonts, &self.resources] {
            if let Ok(mut d) = d.try_borrow_mut() {
                d.clear();
            }
        }
        self.dicts.clear();
        self.glyph_dicts.clear();
        self.stack.clear();
        self.journal.clear();
        // What the program linked into itself, reachable or not.
        super::obj::release_tracked(self.made);
    }

    /// The bytes counted against [`MAX_MEMORY`] now.
    #[cfg(test)]
    pub(crate) fn allocated(&self) -> usize {
        self.allocated
    }

    // ---------- the operand stack ----------

    pub fn push(&mut self, o: Obj) -> Res {
        if self.stack.len() >= MAX_STACK {
            return Err(PsError::Limit("the operand stack overflowed"));
        }
        self.stack.push(o);
        Ok(())
    }

    pub fn push_num(&mut self, v: f64) -> Res {
        self.push(if v.is_finite() { Obj::Real(v) } else { Obj::Real(0.0) })
    }

    pub fn pop(&mut self) -> Res<Obj> {
        self.stack.pop().ok_or(PsError::Ps("stackunderflow", String::new()))
    }

    pub fn pop_num(&mut self) -> Res<f64> {
        match self.pop()?.as_num() {
            Some(v) if v.is_finite() => Ok(v),
            Some(_) => ps_err("undefinedresult", ""),
            None => ps_err("typecheck", "a number"),
        }
    }

    /// `N` numbers, in the order they were pushed.
    pub fn nums<const N: usize>(&mut self) -> Res<[f64; N]> {
        let mut out = [0.0; N];
        for slot in out.iter_mut().rev() {
            *slot = self.pop_num()?;
        }
        Ok(out)
    }

    pub fn pop_int(&mut self) -> Res<i64> {
        match self.pop()? {
            Obj::Int(i) => Ok(i),
            Obj::Real(r) if r.fract() == 0.0 && r.abs() < 1e15 => Ok(r as i64),
            _ => ps_err("typecheck", "an integer"),
        }
    }

    /// A count or index: a non-negative integer, at most [`MAX_ALLOC`].
    pub fn pop_count(&mut self) -> Res<usize> {
        let i = self.pop_int()?;
        if !(0..=MAX_ALLOC as i64).contains(&i) {
            return ps_err("rangecheck", "a count");
        }
        Ok(i as usize)
    }

    pub fn pop_bool(&mut self) -> Res<bool> {
        match self.pop()? {
            Obj::Bool(b) => Ok(b),
            _ => ps_err("typecheck", "a boolean"),
        }
    }

    pub fn pop_dict(&mut self) -> Res<DictRef> {
        match self.pop()? {
            Obj::Dict(d) => Ok(d),
            _ => ps_err("typecheck", "a dictionary"),
        }
    }

    pub fn pop_str(&mut self) -> Res<Shared<u8>> {
        match self.pop()? {
            Obj::Str(s) | Obj::ExecStr(s) => Ok(s),
            _ => ps_err("typecheck", "a string"),
        }
    }

    /// Is `s` one of the interpreter's own strings, or part of one?
    fn is_own_string(&self, s: &Shared<u8>) -> bool {
        self.own_strings.iter().any(|own| own.shares(s))
    }

    /// `invalidaccess` when string `s` is the interpreter's own (`product` is read-only, PLRM 3rd
    /// ed., §8.2).
    pub fn check_writable(&self, s: &Shared<u8>) -> Res {
        if self.is_own_string(s) { ps_err("invalidaccess", "") } else { Ok(()) }
    }

    /// Write `bytes` into string `s` from `at` ([`Self::write`]): `rangecheck` when they don't fit,
    /// `invalidaccess` when it is read-only ([`Self::check_writable`]).
    pub fn write_str(&mut self, s: &Shared<u8>, at: usize, bytes: &[u8]) -> Res {
        self.check_writable(s)?;
        if self.write(s, at, bytes, Undo::Bytes)? { Ok(()) } else { ps_err("rangecheck", "") }
    }

    /// An array or procedure.
    pub fn pop_array(&mut self) -> Res<Shared<Obj>> {
        match self.pop()? {
            Obj::Array { items, .. } => Ok(items),
            _ => ps_err("typecheck", "an array"),
        }
    }

    /// A matrix operand (an array of six numbers).
    pub fn pop_matrix(&mut self) -> Res<Affine> {
        let items = self.pop_array()?;
        matrix_of(&items.borrow()).ok_or(PsError::Ps("typecheck", "a matrix".into()))
    }

    /// Store `m` into the matrix operand `items` and push it back.
    pub fn put_matrix(&mut self, items: Shared<Obj>, m: Affine) -> Res {
        if items.len() != 6 || !items.write(0, &m.as_coeffs().map(Obj::Real)) {
            return ps_err("rangecheck", "a matrix");
        }
        self.push(Obj::Array { items, exec: false })
    }

    // ---------- names and running ----------

    /// The value of name `name` on the dictionary stack.
    fn lookup(&mut self, name: &Rc<str>) -> Res<Option<Obj>> {
        self.lookup_key(&Key::Name(name.clone()))
    }

    /// The value of any key (`load` takes numbers too) on the dictionary stack.
    fn lookup_key(&mut self, key: &Key) -> Res<Option<Obj>> {
        self.spend_lookup(key)?;
        if self.has_glyph_dict(key) {
            return Ok(self.dict_listing(key)?.map(|(_, value)| value.unwrap_or_else(|| Obj::string(vec![]))));
        }
        Ok(self.dicts.iter().rev().find_map(|d| d.borrow().get(key).cloned()))
    }

    /// The topmost dictionary with an entry for `key`.
    fn dict_with(&mut self, key: &Key) -> Res<Option<DictRef>> {
        self.spend_lookup(key)?;
        if self.has_glyph_dict(key) {
            return Ok(self.dict_listing(key)?.map(|(d, _)| d));
        }
        Ok(self.dicts.iter().rev().find(|d| d.borrow().contains_key(key)).cloned())
    }

    /// Check whether a name can be listed by a stacked glyph dictionary.
    fn has_glyph_dict(&self, key: &Key) -> bool {
        !self.glyph_dicts.is_empty() && matches!(key, Key::Name(_))
    }

    /// Find the first entry, including glyphs listed on demand.
    fn dict_listing(&mut self, key: &Key) -> Res<Option<(DictRef, Option<Obj>)>> {
        let mut glyphs = self.glyph_dicts.len();
        for i in (0..self.dicts.len()).rev() {
            let Some(d) = self.dicts.get(i) else { continue };
            if let Some(value) = d.borrow().get(key).cloned() {
                return Ok(Some((d.clone(), Some(value))));
            }
            if glyphs > 0 && self.glyph_dicts.get(glyphs - 1) == Some(&i) {
                glyphs -= 1;
                let d = d.clone();
                if self.glyph_listed(&d, key)?.is_some() {
                    return Ok(Some((d, None)));
                }
            }
        }
        Ok(None)
    }

    /// Push a dictionary and record its position if it lists glyphs.
    fn push_dict(&mut self, d: DictRef) -> Res {
        if !self.named_faces.is_empty() {
            self.spend(self.named_faces.len().div_ceil(16) as u64)?;
            if self.named_faces.iter().any(|(strings, ..)| strings.same(&d)) {
                self.glyph_dicts.push(self.dicts.len());
            }
        }
        self.dicts.push(d);
        Ok(())
    }

    /// Pop a dictionary and remove its recorded glyph position.
    pub(super) fn pop_dict_stack(&mut self) {
        self.dicts.pop();
        if self.glyph_dicts.last() == Some(&self.dicts.len()) {
            self.glyph_dicts.pop();
        }
    }

    /// `undef`: remove a key from a dictionary, also a glyph name that it only lists ([`Self::glyph_listed`]).
    fn undef(&mut self) -> Res {
        let k = self.pop()?;
        let key = self.key_of(&k)?.ok_or(PsError::Ps("typecheck", String::new()))?;
        let d = self.pop_dict()?;
        // Only what is put back later keeps the key of an entry removed.
        if self.keeps_old_values() {
            self.keep_key(&k, &key)?;
        }
        self.insert(&d, key.clone(), None)?;
        if let Some(removed) = self.glyph_listed(&d, &key)? {
            self.keep_key_in(&removed, &k, &key)?;
            self.insert(&removed, key, Some(Obj::Null))?;
        }
        Ok(())
    }

    /// Count looking `key` up on the dictionary stack: one operation for each 16 dictionaries, and
    /// each of them reads a name whole, one operation for each 256 bytes of it.
    fn spend_lookup(&mut self, key: &Key) -> Res {
        let name = if let Key::Name(name) = key { name.len() } else { 0 };
        let dicts = self.dicts.len();
        self.spend((dicts / 16 + dicts.saturating_mul(name / 256)) as u64)
    }

    /// The key `o` is in a dictionary (`None` when it can't be one). A string is copied into its
    /// key, and a dictionary reads all of it: counted first, so a loop of long ones runs out of
    /// the operation budget. Whatever keeps the key calls [`Self::keep_key`] too.
    pub fn key_of(&mut self, o: &Obj) -> Res<Option<Key>> {
        self.spend_bytes(o.text_len())?;
        Ok(o.key())
    }

    /// Count `key`, which [`Self::key_of`] made of `o`, against [`MAX_MEMORY`] when it is a copy of
    /// a string. Only for a key that is kept: a dictionary that has the key already keeps its own.
    pub fn keep_key(&mut self, o: &Obj, key: &Key) -> Res {
        match (o, key) {
            (Obj::Str(_) | Obj::ExecStr(_), Key::Name(copy)) => self.alloc(copy.len()),
            _ => Ok(()),
        }
    }

    /// [`Self::keep_key`] for a key that [`Self::insert`] puts a value under in `d`: `d` keeps a new
    /// key, and while a `save` is open or [`Self::on_spare`] works out values, what is put back
    /// later keeps every one.
    fn keep_key_in(&mut self, d: &DictRef, o: &Obj, key: &Key) -> Res {
        let kept = self.keeps_old_values() || !d.borrow().contains_key(key);
        if kept { self.keep_key(o, key) } else { Ok(()) }
    }

    /// Does [`Self::insert`] keep the value it replaces, with its key: for `restore`, or for the end
    /// of [`Self::on_spare`]?
    fn keeps_old_values(&self) -> bool {
        self.undo.is_some() || !self.saves.is_empty()
    }

    /// `get` of a dictionary: what `d` has under key `k`.
    fn value_in(&mut self, d: &DictRef, k: &Obj) -> Res<Obj> {
        let key = self.key_of(k)?.ok_or(PsError::Ps("typecheck", String::new()))?;
        let value = d.borrow().get(&key).cloned();
        match value {
            Some(value) => Ok(value),
            None if self.glyph_listed(d, &key)?.is_some() => Ok(Obj::string(vec![])),
            None => Err(PsError::Ps("undefined", show_text(k))),
        }
    }

    /// `known`: a key may be any object but null (PLRM 3rd ed., §3.3.9, <https://www.adobe.com/jp/print/postscript/pdfs/PLRM.pdf>),
    /// and one that can't be a key here (an array, a dictionary, a real with a fraction) is in no
    /// dictionary, since `put` here refuses it.
    fn known(&mut self, d: &DictRef, k: &Obj) -> Res<bool> {
        match self.key_of(k)? {
            Some(key) => {
                let found = d.borrow().contains_key(&key);
                Ok(found || self.glyph_listed(d, &key)?.is_some())
            }
            None if matches!(k, Obj::Null) => ps_err("typecheck", "known"),
            None => Ok(false),
        }
    }

    /// The number `cvi` and `cvr` convert: a number, or what a string says ([`string_number`],
    /// which may copy it).
    fn pop_converted(&mut self) -> Res<f64> {
        match self.pop()? {
            Obj::Str(s) => {
                self.spend_bytes(s.len())?;
                string_number(&s.borrow())
            }
            o => o.as_num().ok_or(PsError::Ps("typecheck", String::new())),
        }
    }

    /// Count `bytes` the program makes against [`MAX_MEMORY`]. Bytes refused are not counted: the
    /// program doesn't get them, and it may go on.
    pub fn alloc(&mut self, bytes: usize) -> Res {
        let after = self.allocated.saturating_add(bytes);
        if after > self.limits().0 {
            return Err(PsError::Limit("the program uses too much memory"));
        }
        // What [`Self::on_spare`] may ask for is small, and is counted from the end of all there is.
        if self.undo.is_none() {
            self.room[0].check(after).map_err(|_| NO_MEMORY)?;
        }
        self.allocated = after;
        self.peak = self.peak.max(after);
        Ok(())
    }

    /// Stop counting `bytes` the program no longer holds: buffers an operator made for itself and
    /// freed before it returned. Never for what the program's own procedures allocated.
    pub(crate) fn unalloc(&mut self, bytes: usize) {
        self.allocated = self.allocated.saturating_sub(bytes);
    }

    /// How many `save`s are not restored yet.
    pub(super) fn open_saves(&self) -> usize {
        self.saves.len()
    }

    /// Did a `save` that isn't restored yet save graphics state `g`?
    pub(super) fn saved_by_open_save(&self, g: &GState) -> bool {
        // The numbers rise from the oldest `save` on.
        g.save.is_some_and(|number| self.saves.binary_search_by_key(&number, |mark| mark.number).is_ok())
    }

    /// Put the dictionaries back as they were at the `i`th `save` not restored yet, newest change
    /// undone first, and forget it and those after it. Gives its number; `None` when there is no
    /// such `save`.
    pub(super) fn undo_saves(&mut self, i: usize) -> Option<u64> {
        let mark = self.saves.get(i).cloned()?;
        self.saves.truncate(i);
        for (d, k, old) in self.journal.drain(mark.journal..).rev() {
            put_back(&d, k, old);
        }
        Some(mark.number)
    }

    /// Forget the `save`s not restored yet from the `i`th on, and keep what changed since. An older
    /// `save` can still put that back; with none left, nothing can, and it isn't kept for `restore`.
    /// They stay when the program still holds the object of one of them, in a dictionary or an array:
    /// it can restore that one later.
    pub(super) fn forget_saves(&mut self, i: usize) {
        if self.saves.iter().skip(i).any(|mark| mark.object.strong_count() > 0) {
            return;
        }
        self.saves.truncate(i);
        if self.saves.is_empty() {
            self.journal.clear();
        }
    }

    /// Count one operation, and check what the program holds by then: the entries and elements made
    /// from operands are counted where they are held ([`super::obj::live_bytes`]), not by
    /// [`Self::alloc`]. The program ends once there is no room for more art ([`Out::full`]).
    pub(super) fn tick(&mut self) -> Res {
        if self.out.full {
            return Err(PsError::Quit);
        }
        if self.holds_too_much() {
            // Names the program dropped can still count. A program near the limit can sweep them
            // over and over, so the work is charged.
            self.spend((self.names_scanned.len() / 4) as u64)?;
            self.names_scanned.sweep();
            if self.holds_too_much() {
                return Err(PsError::Limit("the program uses too much memory"));
            }
        }
        let held = self.held();
        self.room[1].check(held).map_err(|_| NO_MEMORY)?;
        self.spend(1)
    }

    /// The memory (bytes) of what the program holds now.
    fn held(&self) -> usize {
        super::obj::live_bytes().saturating_sub(self.live_before)
    }

    fn holds_too_much(&self) -> bool {
        let most = self.chunks.count(max_live());
        self.held() > if self.sparing { most / 2 } else { most }
    }

    /// The most memory (bytes) the program may ask for in all: [`MAX_MEMORY`] for each chunk of it.
    fn max_memory(&self) -> usize {
        self.chunks.count(MAX_MEMORY)
    }

    /// Charge for work on `n` bytes or objects in one operator: one operation per 256, as `search`
    /// charges per 64 bytes, so a loop of big copies runs out of the budget.
    pub fn spend_bytes(&mut self, n: usize) -> Res {
        self.spend((n / 256) as u64)
    }

    /// Count comparing `a` with `b`: the bytes of the names and strings among them.
    fn spend_compared(&mut self, a: &Obj, b: &Obj) -> Res {
        self.spend_bytes(a.text_len().saturating_add(b.text_len()))
    }

    /// Count copying dictionary `d`, or going through its entries: one operation for each, and its
    /// free room by [`Self::spend_bytes`], since that is gone through with them.
    pub fn spend_entries(&mut self, d: &DictRef) -> Res {
        let (entries, room) = (d.borrow().len(), d.borrow().capacity());
        self.spend(entries as u64)?;
        self.spend_bytes(room)
    }

    /// Count reading the arrays under `keys` in shading, function, pattern, form or image dictionary
    /// `d`, which the program may give any length. `keys` names only what the caller reads: a
    /// dictionary may have others.
    pub fn spend_numbers(&mut self, d: &DictRef, keys: &[&str]) -> Res {
        let n: usize = {
            let d = d.borrow();
            keys.iter().filter_map(|k| d.get(&Key::name(k))?.items()).map(Shared::len).sum()
        };
        self.spend_items(n)
    }

    /// Count reading `n` elements of an array in place: one operation for each 16. A gradient
    /// stitched from a thousand pieces reads their bounds for each of its stops, millions of
    /// numbers, and may be painted many times.
    pub fn spend_items(&mut self, n: usize) -> Res {
        self.spend((n / 16) as u64)
    }

    /// The operations left in the budget ([`Self::limits`]).
    pub fn ops_left(&self) -> u64 {
        self.limits().1.saturating_sub(self.ops)
    }

    /// The most memory (bytes) and operations the program may use now: half of all it has while
    /// [`Self::sparing`].
    fn limits(&self) -> (usize, u64) {
        let memory = self.max_memory();
        if self.sparing { (memory / 2, self.max_ops / 2) } else { (memory, self.max_ops) }
    }

    /// The memory (bytes) and operations the program has used so far.
    pub fn used(&self) -> (usize, u64) {
        (self.allocated, self.ops)
    }

    /// Would work the program can do without, which takes `cost` ([`Self::used`]), leave it half of
    /// what it may use?
    pub fn affords(&self, cost: (usize, u64)) -> bool {
        self.allocated.saturating_add(cost.0) <= self.max_memory() / 2
            && self.ops.saturating_add(cost.1) <= self.max_ops / 2
            && self.held() <= self.chunks.count(max_live()) / 2
    }

    /// Count the half of the operations that work the program can do without may take as used, so it
    /// does no more of it: work that reached a limit can have cost more than was counted.
    pub fn spend_half(&mut self) {
        self.ops = self.ops.max(self.max_ops / 2);
    }

    /// Count `ops` operations' worth of work against the budget (`max_ops`): what an operator that costs
    /// far more than one operation (laying out type) does in a loop has to end too.
    pub fn spend(&mut self, ops: u64) -> Res {
        self.ops = self.ops.saturating_add(ops);
        let most = self.limits().1;
        if self.ops > most {
            if self.sparing {
                // The program goes on with the other half, however much this work would have cost.
                self.ops = most;
            }
            return Err(PsError::Limit("the program runs too long"));
        }
        Ok(())
    }

    /// The values `f` works out on the budget `spare`, which goes down by what `f` takes; `None`
    /// when `f` fails or needs more, which isn't an error of the program. The program's own procedures
    /// run in it only as far as they work out values ([`Op::computes`]). Either way the program finds
    /// everything as it was: its budget, the operands, the dictionary stack, and what dictionaries,
    /// arrays and strings held.
    pub(super) fn on_spare<R>(&mut self, spare: &mut Spare, f: impl FnOnce(&mut Self) -> Res<R>) -> Option<R> {
        let (depth, seed, fault) = (self.depth, self.seed, self.fault.clone());
        let ops = std::mem::replace(&mut self.ops, 0);
        let max_ops = std::mem::replace(&mut self.max_ops, spare.ops);
        let spared = self.max_memory().saturating_sub(spare.memory);
        let allocated = std::mem::replace(&mut self.allocated, spared);
        // `spare` is all this may take, also in a cell that may take half of the program's budget.
        let (sparing, peak) = (std::mem::replace(&mut self.sparing, false), self.peak);
        self.undo = Some(vec![]);
        // Copies, so a procedure that counts or reads the operands under its own gives the value it
        // gives in the program. `spare` pays for the time they take.
        let copied = std::mem::size_of_val(self.stack.as_slice())
            + std::mem::size_of_val(self.dicts.as_slice())
            + std::mem::size_of_val(self.glyph_dicts.as_slice());
        let r = self.spend_bytes(copied).and_then(|()| {
            let (stack, dicts, glyph_dicts) = (self.stack.clone(), self.dicts.clone(), self.glyph_dicts.clone());
            let r = f(self);
            (self.stack, self.dicts, self.glyph_dicts) = (stack, dicts, glyph_dicts);
            r
        });
        // The newest change is undone first.
        for undo in self.undo.take().unwrap_or_default().into_iter().rev() {
            match undo {
                Undo::Entry(d, k, old) => put_back(&d, k, old),
                // The run the values came from, so they fit.
                Undo::Items(run, old) => _ = run.write(0, &old),
                Undo::Bytes(run, old) => _ = run.write(0, &old),
                Undo::Room(d, room) => d.shrink_to(room),
            }
        }
        spare.ops = self.ops_left();
        spare.memory = self.max_memory().saturating_sub(self.allocated);
        (self.ops, self.max_ops, self.allocated) = (ops, max_ops, allocated);
        (self.sparing, self.peak) = (sparing, peak);
        (self.depth, self.seed, self.fault) = (depth, seed, fault);
        r.ok()
    }

    /// For what does more than work out values, such as reading a file: an error while
    /// [`Self::on_spare`] runs.
    pub(super) fn not_for_values(&self) -> Res {
        if self.undo.is_some() { Err(NOT_FOR_VALUES) } else { Ok(()) }
    }

    /// Charge for the `n` values an operator is about to copy into storage of its own, while
    /// [`Self::on_spare`] works out values: the time and the memory they take.
    fn charge_copy<T>(&mut self, n: usize) -> Res {
        if self.undo.is_none() {
            return Ok(());
        }
        self.spend_bytes(n)?;
        self.alloc(n.saturating_mul(std::mem::size_of::<T>()))
    }

    /// The bytes the whole table of `d` takes, filled or not, while [`Self::on_spare`] works out
    /// values: what a copy of it counts there. 0 otherwise.
    fn table_on_spare(&self, d: &DictRef) -> usize {
        if self.undo.is_none() { 0 } else { d.borrow().capacity().saturating_mul(std::mem::size_of::<(Key, Obj)>()) }
    }

    /// [`Self::unalloc`] for a copy an operator held while a procedure ran. While [`Self::on_spare`]
    /// works out values it goes on counting: that budget is for all the bytes asked for.
    fn give_back(&mut self, bytes: usize) {
        if self.undo.is_none() {
            self.unalloc(bytes);
        }
    }

    /// Write `vals` into an array or string from `at` ([`Shared::write`]). While
    /// [`Self::on_spare`] works out values, what was there is kept as an `undo`, within the budget.
    fn write<T: Clone + Held>(&mut self, to: &Shared<T>, at: usize, vals: &[T], undo: fn(Shared<T>, Vec<T>) -> Undo) -> Res<bool> {
        if self.undo.is_some()
            && let Some(run) = to.sub(at, vals.len())
        {
            self.alloc(std::mem::size_of_val(vals).saturating_add(std::mem::size_of::<Undo>()))?;
            let old = run.to_vec();
            if let Some(changes) = &mut self.undo {
                changes.push(undo(run, old));
            }
        }
        Ok(to.write(at, vals))
    }

    /// An object as read or met in a procedure body: executable names and operators run, the
    /// rest (procedures too) is pushed.
    fn exec_token(&mut self, o: Obj) -> Res {
        self.tick()?;
        match o {
            Obj::Exec(name) => {
                let Some(v) = self.lookup(&name)? else {
                    self.fault.get_or_insert_default();
                    return ps_err("undefined", &name);
                };
                let proc = matches!(v, Obj::Array { exec: true, .. });
                let r = self.call(v);
                if proc
                    && matches!(r, Err(PsError::Ps(..)))
                    && let Some(f) = self.fault.as_mut()
                    && f.procs.len() < FAULT_PROCS
                {
                    f.procs.push(name);
                }
                r
            }
            Obj::Op(op) => self.op(op),
            // An executable string runs, as an operator does (procedures are pushed).
            s @ Obj::ExecStr(_) => self.call(s),
            o => self.push(o),
        }
    }

    /// Run a value (what a name stands for, or `exec`'s operand): procedures and operators run,
    /// executable names are looked up, the rest is pushed.
    pub fn call(&mut self, v: Obj) -> Res {
        match v {
            Obj::Array { items, exec: true } => self.run_proc(&items),
            Obj::File { stream, exec: true } => self.run_file(&stream),
            Obj::ExecStr(s) => {
                // It runs from a copy, held until it ends.
                let held = s.len();
                self.spend_bytes(held)?;
                self.alloc(held)?;
                let r = self.run_program(&s.to_vec());
                self.give_back(held);
                r
            }
            // Through the depth guard: `stopped` and the like call back into here.
            Obj::Op(op) => {
                self.enter()?;
                let r = self.op(op);
                self.depth -= 1;
                r
            }
            Obj::Exec(name) => {
                self.enter()?;
                let r = match self.lookup(&name) {
                    Ok(Some(v)) => self.call(v),
                    Ok(None) => ps_err("undefined", &name),
                    Err(e) => Err(e),
                };
                self.depth -= 1;
                r
            }
            o => self.push(o),
        }
    }

    /// Go one level deeper: every procedure, file and string run, by whatever operator, comes through
    /// here. An error past [`MAX_DEPTH`] levels, when they took [`Self::stack_room`], or, on the
    /// caller's stack, past [`MAX_NESTED_OPS`].
    fn enter(&mut self) -> Res {
        if self.depth >= MAX_DEPTH
            || self.stack_start.abs_diff(stack_address()) > self.stack_room
            || (self.nested_ops > MAX_NESTED_OPS && self.stack_room <= STACK_ROOM)
        {
            return Err(PsError::Limit("procedures nest too deeply"));
        }
        self.depth += 1;
        Ok(())
    }

    fn run_proc(&mut self, items: &Shared<Obj>) -> Res {
        self.enter()?;
        let r = self.run_items(items);
        self.depth -= 1;
        r
    }

    /// Run file `f` (`cvx exec`), reading its objects from it as it goes. While it runs it is
    /// `currentfile`, the topmost file being run (PLRM 3rd ed., `currentfile`, <https://www.adobe.com/jp/print/postscript/pdfs/PLRM.pdf>),
    /// so data the program reads from there (an inline image's samples) comes from `f`, after the
    /// object that reads it. The program's own file is being run already.
    fn run_file(&mut self, f: &Rc<RefCell<Stream>>) -> Res {
        self.not_for_values()?;
        if matches!(&*f.borrow(), Stream::Current) {
            return Ok(());
        }
        // Its data, decoded from the program it was made over, before it becomes the program.
        self.materialize(f)?;
        self.enter()?;
        self.running.push(f.clone());
        let r = loop {
            match self.next_in(f) {
                Ok((Some(o), immediate)) => {
                    if let Err(e) = self.scanned(o, immediate).and_then(|o| self.exec_token(o)) {
                        break Err(e);
                    }
                }
                Ok((None, _)) => break Ok(()),
                Err(e) => break Err(e),
            }
        };
        self.running.pop();
        self.depth -= 1;
        r
    }

    /// Run `program` (an executable string), token by token.
    fn run_program(&mut self, program: &[u8]) -> Res {
        self.enter()?;
        let mut lex = Lexer::new(program);
        let r = loop {
            match lex.next() {
                Ok(Some(o)) => {
                    if let Err(e) = self.scanned(o, lex.immediate).and_then(|o| self.exec_token(o)) {
                        break Err(e);
                    }
                }
                Ok(None) => break Ok(()),
                Err(e) => break Err(e),
            }
        };
        self.depth -= 1;
        r
    }

    /// Count a name the scanner made and the program can keep: one text can run again and again, and
    /// each run makes its names anew. They don't count by [`Self::alloc`], which refuses every byte
    /// once an image left out has used up the memory, while the program goes on.
    pub fn count_name(&mut self, name: &Rc<str>) -> Res {
        self.hold_name(name);
        self.spend_bytes(name.len())
    }

    /// Count the text of `name` in what the program holds, once, for as long as anything has it.
    pub fn hold_name(&mut self, name: &Rc<str>) {
        self.names_scanned.add(name);
    }

    /// [`Self::count_name`] for scanned object `o`, or for the names in the procedure it is.
    fn count_names(&mut self, o: &Obj, depth: usize) -> Res {
        match o {
            // It runs and isn't kept, so a long program can have any number of them. `token`, which
            // gives it to the program, counts it.
            Obj::Exec(_) if depth == 0 => Ok(()),
            Obj::Name(name) | Obj::Exec(name) => self.count_name(name),
            Obj::Array { items, .. } if depth < MAX_DEPTH as usize => items.borrow().iter().try_for_each(|i| self.count_names(i, depth + 1)),
            _ => Ok(()),
        }
    }

    /// An object as the scanner gives it: with `immediate`, its `//name`s replaced by their
    /// values (down through procedures), as they are when read.
    pub fn scanned(&mut self, o: Obj, immediate: bool) -> Res<Obj> {
        self.count_names(&o, 0)?;
        // Every scan builds a fresh string or procedure, so a loop that rescans one text is charged
        // for each copy it keeps, not only for the text.
        self.charge_scanned(&o, 0)?;
        if immediate { self.resolve(o, 0) } else { Ok(o) }
    }

    /// Count the storage of the string or procedure the scanner just made against [`MAX_MEMORY`],
    /// and the time to build it. Names count by [`Self::count_name`].
    fn charge_scanned(&mut self, o: &Obj, depth: usize) -> Res {
        match o {
            Obj::Str(s) => {
                self.alloc(s.len())?;
                self.spend_bytes(s.len())
            }
            Obj::Array { items, .. } if depth < MAX_DEPTH as usize => {
                self.alloc(items.len().saturating_mul(std::mem::size_of::<Obj>()))?;
                self.spend_bytes(items.len())?;
                items.borrow().iter().try_for_each(|i| self.charge_scanned(i, depth + 1))
            }
            _ => Ok(()),
        }
    }

    fn resolve(&mut self, o: Obj, depth: usize) -> Res<Obj> {
        match o {
            Obj::Exec(n) if n.starts_with(IMMEDIATE) => {
                let name = n.get(IMMEDIATE.len()..).unwrap_or_default();
                self.lookup(&Rc::from(name))?.ok_or_else(|| PsError::Ps("undefined", name.to_string()))
            }
            Obj::Array { items, exec: true } if depth < MAX_DEPTH as usize => {
                for i in 0..items.len() {
                    let Some(item) = items.get(i) else { break };
                    if matches!(&item, Obj::Exec(n) if n.starts_with(IMMEDIATE)) || matches!(&item, Obj::Array { exec: true, .. }) {
                        // A procedure the scanner just made: nothing else reads it.
                        items.write(i, &[self.resolve(item, depth + 1)?]);
                    }
                }
                Ok(Obj::Array { items, exec: true })
            }
            o => Ok(o),
        }
    }

    fn run_items(&mut self, items: &Shared<Obj>) -> Res {
        let mut i = 0;
        loop {
            let Some(o) = items.get(i) else { return Ok(()) };
            i += 1;
            self.exec_token(o)?;
        }
    }

    /// Run `proc` as a loop body: `Ok(false)` when it ran `exit`.
    pub fn body(&mut self, proc: &Obj) -> Res<bool> {
        self.tick()?;
        match self.call(proc.clone()) {
            Ok(()) => Ok(true),
            Err(PsError::Exit) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Run a procedure operand, executable or not (`exec`, `if`, loops).
    pub fn pop_proc(&mut self) -> Res<Obj> {
        match self.pop()? {
            Obj::Array { items, .. } => Ok(Obj::Array { items, exec: true }),
            o @ (Obj::Op(_) | Obj::Exec(_)) => Ok(o),
            _ => ps_err("typecheck", "a procedure"),
        }
    }

    // ---------- operators ----------

    pub fn op(&mut self, op: Op) -> Res {
        let counted = u32::from(!is_control(op));
        self.nested_ops += counted;
        let done = self.op_inner(op);
        self.nested_ops -= counted;
        // What follows is not read either: it could fail, and a file whose program failed shows its preview. The
        // operator itself can fail too after the object that had no room.
        if self.out.full {
            return Err(PsError::Quit);
        }
        done.map_err(|e| match e {
            PsError::Ps(name, at) => {
                // The innermost operator raised it (`exec` running a procedure doesn't).
                self.fault.get_or_insert(Fault { op: Some(op.name()), procs: vec![] });
                PsError::Ps(name, if at.is_empty() { op.name().to_string() } else { at })
            }
            e => e,
        })
    }

    fn arithmetic(&mut self, op: Op) -> Res {
        let (b, a) = (self.pop()?, self.pop()?);
        let integer = match (&a, &b) {
            (Obj::Int(x), Obj::Int(y)) => match op {
                Op::Add => x.checked_add(*y).map(Obj::Int),
                Op::Sub => x.checked_sub(*y).map(Obj::Int),
                _ => x.checked_mul(*y).map(Obj::Int),
            },
            _ => None,
        };
        let result = match integer {
            Some(value) => value,
            None => {
                let (x, y) = (a.as_num().ok_or(PsError::Ps("typecheck", String::new()))?, b.as_num().ok_or(PsError::Ps("typecheck", String::new()))?);
                let value = match op {
                    Op::Add => x + y,
                    Op::Sub => x - y,
                    _ => x * y,
                };
                if !value.is_finite() {
                    return ps_err("undefinedresult", "");
                }
                Obj::Real(value)
            }
        };
        self.push(result)
    }

    fn math_function(&mut self, op: Op) -> Res {
        let result = match op {
            Op::Sqrt => self.pop_num()?.sqrt(),
            Op::Sin => self.pop_num()?.to_radians().sin(),
            Op::Cos => self.pop_num()?.to_radians().cos(),
            Op::Ln => self.pop_num()?.ln(),
            Op::Log => self.pop_num()?.log10(),
            Op::Exp => {
                let [base, exponent] = self.nums()?;
                base.powf(exponent)
            }
            _ => {
                let [num, den] = self.nums()?;
                num.atan2(den).to_degrees().rem_euclid(360.0)
            }
        };
        if !result.is_finite() {
            return ps_err("undefinedresult", "");
        }
        self.push(Obj::Real(result))
    }

    fn logical_op(&mut self, op: Op) -> Res {
        let (b, a) = (self.pop()?, self.pop()?);
        let result = match (a, b) {
            (Obj::Bool(x), Obj::Bool(y)) => Obj::Bool(match op {
                Op::And => x && y,
                Op::Or => x || y,
                _ => x ^ y,
            }),
            (Obj::Int(x), Obj::Int(y)) => Obj::Int(match op {
                Op::And => x & y,
                Op::Or => x | y,
                _ => x ^ y,
            }),
            _ => return ps_err("typecheck", ""),
        };
        self.push(result)
    }

    fn for_loop(&mut self) -> Res {
        let p = self.pop_proc()?;
        let (limit, inc, init) = (self.pop()?, self.pop()?, self.pop()?);
        match (&init, &inc, &limit) {
            (Obj::Int(i0), Obj::Int(d), Obj::Int(l)) => {
                let (mut i, d, l) = (*i0, *d, *l);
                while (d >= 0 && i <= l) || (d < 0 && i >= l) {
                    self.push(Obj::Int(i))?;
                    if !self.body(&p)? {
                        break;
                    }
                    i = i.checked_add(d).ok_or(PsError::Ps("rangecheck", String::new()))?;
                    if d == 0 {
                        self.tick()?;
                    }
                }
            }
            _ => {
                let n = |o: &Obj| o.as_num().filter(|v| v.is_finite()).ok_or(PsError::Ps("typecheck", String::new()));
                let (i0, d, l) = (n(&init)?, n(&inc)?, n(&limit)?);
                let mut k = 0.0;
                loop {
                    let i = i0 + d * k;
                    if !((d >= 0.0 && i <= l) || (d < 0.0 && i >= l)) {
                        break;
                    }
                    self.push(Obj::Real(i))?;
                    if !self.body(&p)? {
                        break;
                    }
                    k += 1.0;
                }
            }
        }
        Ok(())
    }

    fn search_string(&mut self, op: Op) -> Res {
        let seek = self.pop_str()?;
        let s = self.pop_str()?;
        // Both strings are read in place, and the borrows end before the results are pushed.
        let (len, n, at) = {
            let (text, seek) = (s.borrow(), seek.borrow());
            self.spend((text.len() / 64) as u64)?;
            let at = if op == Op::Search { super::lex::find(&text, &seek) } else { text.starts_with(&seek).then_some(0) };
            (text.len(), seek.len(), at)
        };
        match at {
            Some(i) => {
                let o = Obj::Str(s);
                if op == Op::Search {
                    self.push_interval(o.clone(), i + n, len - i - n)?;
                    self.push_interval(o.clone(), i, n)?;
                    self.push_interval(o, 0, i)?;
                } else {
                    self.push_interval(o.clone(), n, len - n)?;
                    self.push_interval(o, 0, n)?;
                }
                self.push(Obj::Bool(true))?;
            }
            None => {
                self.push(Obj::Str(s))?;
                self.push(Obj::Bool(false))?;
            }
        }
        Ok(())
    }

    fn op_inner(&mut self, op: Op) -> Res {
        use Op::*;
        if !op.computes() {
            self.not_for_values()?;
        }
        match op {
            Pop => {
                self.pop()?;
            }
            Exch => {
                let (b, a) = (self.pop()?, self.pop()?);
                self.push(b)?;
                self.push(a)?;
            }
            Dup => {
                let a = self.stack.last().cloned().ok_or(PsError::Ps("stackunderflow", String::new()))?;
                self.push(a)?;
            }
            Copy => self.copy()?,
            Index => {
                let n = self.pop_count()?;
                let at = self.stack.len().checked_sub(n + 1).ok_or(PsError::Ps("rangecheck", String::new()))?;
                let o = self.stack.get(at).cloned().ok_or(PsError::Ps("rangecheck", String::new()))?;
                self.push(o)?;
            }
            Roll => {
                let j = self.pop_int()?;
                let n = self.pop_count()?;
                let at = self.stack.len().checked_sub(n).ok_or(PsError::Ps("rangecheck", String::new()))?;
                if n > 0 {
                    self.spend_bytes(n)?;
                    let k = j.rem_euclid(n as i64) as usize;
                    if let Some(s) = self.stack.get_mut(at..) {
                        s.rotate_right(k);
                    }
                }
            }
            Clear => self.stack.clear(),
            Count => self.push(Obj::Int(self.stack.len() as i64))?,
            Mark | MarkBracket | DictBegin => self.push(Obj::Mark)?,
            CloseArray => {
                let items = self.pop_to_mark()?;
                self.charge_copy::<Obj>(items.len())?;
                self.push(Obj::array(items))?;
            }
            DictEnd => {
                let items = self.pop_to_mark()?;
                self.charge_copy::<(Key, Obj)>(items.len() / 2)?;
                let mut d = Dict::new();
                for pair in items.chunks(2) {
                    let [k, v] = pair else { return ps_err("rangecheck", ">>") };
                    let key = self.key_of(k)?.ok_or(PsError::Ps("typecheck", ">>".into()))?;
                    if !d.contains_key(&key) {
                        self.keep_key(k, &key)?;
                    }
                    d.insert(key, v.clone());
                }
                self.push(Obj::dict(d))?;
            }
            ClearToMark => {
                self.pop_to_mark()?;
            }
            CountToMark => {
                self.spend_bytes(self.stack.len())?;
                let n = self.stack.iter().rev().position(|o| matches!(o, Obj::Mark)).ok_or(PsError::Ps("unmatchedmark", String::new()))?;
                self.push(Obj::Int(n as i64))?;
            }
            Add | Sub | Mul => self.arithmetic(op)?,
            Div => {
                let [a, b] = self.nums()?;
                if b == 0.0 {
                    return ps_err("undefinedresult", "");
                }
                self.push_num(a / b)?;
            }
            Idiv | Mod => {
                let (b, a) = (self.pop_int()?, self.pop_int()?);
                let r = if op == Idiv { a.checked_div(b) } else { a.checked_rem(b) };
                self.push(Obj::Int(r.ok_or(PsError::Ps("undefinedresult", String::new()))?))?;
            }
            Neg | Abs => match self.pop()? {
                Obj::Int(i) => self.push(Obj::Int(if op == Neg { i.saturating_neg() } else { i.saturating_abs() }))?,
                Obj::Real(r) => self.push(Obj::Real(if op == Neg { -r } else { r.abs() }))?,
                _ => return ps_err("typecheck", ""),
            },
            Sqrt | Sin | Cos | Exp | Ln | Log | Atan => self.math_function(op)?,
            Round | Floor | Ceiling | Truncate => match self.pop()? {
                Obj::Int(i) => self.push(Obj::Int(i))?,
                Obj::Real(r) => self.push(Obj::Real(match op {
                    Round => (r + 0.5).floor(),
                    Floor => r.floor(),
                    Ceiling => r.ceil(),
                    _ => r.trunc(),
                }))?,
                _ => return ps_err("typecheck", ""),
            },
            Cvi => {
                let v = self.pop_converted()?;
                if !(v.is_finite() && v.abs() < 9e15) {
                    return ps_err("rangecheck", "");
                }
                self.push(Obj::Int(v.trunc() as i64))?;
            }
            Cvr => {
                let v = self.pop_converted()?;
                self.push_num(v)?;
            }
            Rand => {
                // A small linear congruential generator: deterministic, like a fresh printer.
                self.seed = self.seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                self.push(Obj::Int(i64::from(self.seed >> 1)))?;
            }
            Srand => self.seed = self.pop_int()? as u32,
            Rrand => self.push(Obj::Int(i64::from(self.seed)))?,
            Eq | Ne => {
                let (b, a) = (self.pop()?, self.pop()?);
                self.spend_compared(&a, &b)?;
                let same = equal(&a, &b);
                self.push(Obj::Bool(same == (op == Eq)))?;
            }
            Gt | Ge | Lt | Le => {
                let (b, a) = (self.pop()?, self.pop()?);
                self.spend_compared(&a, &b)?;
                let ord = match (&a, &b) {
                    (Obj::Str(x), Obj::Str(y)) => x.borrow().partial_cmp(&*y.borrow()),
                    _ => a.as_num().zip(b.as_num()).and_then(|(x, y)| x.partial_cmp(&y)),
                }
                .ok_or(PsError::Ps("typecheck", String::new()))?;
                let r = match op {
                    Gt => ord.is_gt(),
                    Ge => ord.is_ge(),
                    Lt => ord.is_lt(),
                    _ => ord.is_le(),
                };
                self.push(Obj::Bool(r))?;
            }
            And | Or | Xor => self.logical_op(op)?,
            Not => match self.pop()? {
                Obj::Bool(b) => self.push(Obj::Bool(!b))?,
                Obj::Int(i) => self.push(Obj::Int(!i))?,
                _ => return ps_err("typecheck", ""),
            },
            Bitshift => {
                let (s, v) = (self.pop_int()?, self.pop_int()?);
                let bits = v as u64;
                let r = if s >= 0 {
                    u32::try_from(s).ok().and_then(|n| bits.checked_shl(n))
                } else {
                    u32::try_from(s.unsigned_abs()).ok().and_then(|n| bits.checked_shr(n))
                };
                self.push(Obj::Int(r.unwrap_or(0) as i64))?;
            }
            Exec => {
                let o = self.pop()?;
                self.call(o)?;
            }
            If => {
                let p = self.pop_proc()?;
                if self.pop_bool()? {
                    self.call(p)?;
                }
            }
            IfElse => {
                let (no, yes) = (self.pop_proc()?, self.pop_proc()?);
                let pick = if self.pop_bool()? { yes } else { no };
                self.call(pick)?;
            }
            For => self.for_loop()?,
            Repeat => {
                let p = self.pop_proc()?;
                let n = self.pop_int()?;
                if n < 0 {
                    return ps_err("rangecheck", "");
                }
                for _ in 0..n {
                    if !self.body(&p)? {
                        break;
                    }
                }
            }
            Loop => {
                let p = self.pop_proc()?;
                while self.body(&p)? {}
            }
            Exit => return Err(PsError::Exit),
            Forall => self.forall()?,
            Stopped => {
                let p = self.pop()?;
                let depth = self.depth;
                match self.call(p) {
                    Ok(()) => self.push(Obj::Bool(false))?,
                    Err(PsError::Ps(..) | PsError::Stop | PsError::Exit) => {
                        self.depth = depth;
                        self.fault = None;
                        self.push(Obj::Bool(true))?;
                    }
                    Err(e) => return Err(e),
                }
            }
            Stop => return Err(PsError::Stop),
            Quit => return Err(PsError::Quit),
            CountExecStack => self.push(Obj::Int(i64::from(self.depth) + 1))?,
            Type => {
                let o = self.pop()?;
                self.push(Obj::Exec(Rc::from(o.type_name())))?;
            }
            Cvx => {
                let o = match self.pop()? {
                    Obj::Array { items, .. } => Obj::Array { items, exec: true },
                    Obj::File { stream, .. } => Obj::File { stream, exec: true },
                    Obj::Str(s) => Obj::ExecStr(s),
                    Obj::Name(n) => Obj::Exec(n),
                    o => o,
                };
                self.push(o)?;
            }
            Cvlit => {
                let o = match self.pop()? {
                    Obj::Array { items, .. } => Obj::Array { items, exec: false },
                    Obj::File { stream, .. } => Obj::File { stream, exec: false },
                    Obj::ExecStr(s) => Obj::Str(s),
                    Obj::Exec(n) => Obj::Name(n),
                    o => o,
                };
                self.push(o)?;
            }
            Xcheck => {
                let o = self.pop()?;
                self.push(Obj::Bool(matches!(
                    o,
                    Obj::Array { exec: true, .. } | Obj::File { exec: true, .. } | Obj::ExecStr(_) | Obj::Exec(_) | Obj::Op(_)
                )))?;
            }
            Cvn => {
                let s = self.pop_str()?;
                self.spend_bytes(s.len())?;
                // The name is a copy of the string (a bigger one when bytes are replaced).
                self.alloc(s.len().saturating_mul(3))?;
                let n: Rc<str> = Rc::from(String::from_utf8_lossy(&s.borrow()).as_ref());
                self.push(Obj::Name(n))?;
            }
            Cvs | Cvrs => {
                let s = self.pop_str()?;
                let text = if op == Cvrs {
                    let radix = self.pop_int()?;
                    let v = self.pop_num()?;
                    if !(2..=36).contains(&radix) {
                        return ps_err("rangecheck", "");
                    }
                    radix_text(v as i64, radix as u32)
                } else {
                    let o = self.pop()?;
                    self.spend_bytes(o.text_len())?;
                    show_text(&o)
                };
                self.write_str(&s, 0, text.as_bytes())?;
                self.push_interval(Obj::Str(s), 0, text.len())?;
            }
            ReadOnly | ExecuteOnly | NoAccess => self.restrict_access(),
            SetPacking | SetGlobal | SetObjectFormat => {
                self.pop()?;
            }
            Rcheck => {
                self.pop()?;
                self.push(Obj::Bool(true))?;
            }
            Wcheck => {
                let writable = !matches!(self.pop()?, Obj::Str(s) | Obj::ExecStr(s) if self.is_own_string(&s));
                self.push(Obj::Bool(writable))?;
            }
            CurrentPacking | CurrentGlobal => self.push(Obj::Bool(false))?,
            NewArray => {
                let n = self.pop_count()?;
                self.alloc(n * std::mem::size_of::<Obj>())?;
                self.push(Obj::array(vec![Obj::Null; n]))?;
            }
            PackedArray => {
                let n = self.pop_count()?;
                let at = self.stack.len().checked_sub(n).ok_or(PsError::Ps("stackunderflow", String::new()))?;
                self.charge_copy::<Obj>(n)?;
                let items = self.stack.split_off(at);
                self.push(Obj::array(items))?;
            }
            NewString => {
                let n = self.pop_count()?;
                self.alloc(n)?;
                self.push(Obj::string(vec![0; n]))?;
            }
            Length => {
                let n = match self.pop()? {
                    Obj::Array { items, .. } => items.len(),
                    Obj::Str(s) | Obj::ExecStr(s) => s.len(),
                    Obj::Dict(d) => d.borrow().len(),
                    Obj::Name(n) | Obj::Exec(n) => n.len(),
                    _ => return ps_err("typecheck", ""),
                };
                self.push(Obj::Int(n as i64))?;
            }
            MaxLength => {
                let d = self.pop_dict()?;
                let n = d.borrow().len().max(d.borrow().capacity());
                self.push(Obj::Int(n as i64))?;
            }
            Get => {
                let k = self.pop()?;
                let o = match self.pop()? {
                    Obj::Array { items, .. } => items.get(index(&k)?).ok_or(PsError::Ps("rangecheck", String::new()))?,
                    Obj::Str(s) | Obj::ExecStr(s) => Obj::Int(i64::from(s.get(index(&k)?).ok_or(PsError::Ps("rangecheck", String::new()))?)),
                    Obj::Dict(d) => self.value_in(&d, &k)?,
                    _ => return ps_err("typecheck", ""),
                };
                self.push(o)?;
            }
            Put => {
                let (v, k, c) = (self.pop()?, self.pop()?, self.pop()?);
                let written = match c {
                    Obj::Array { items, .. } => self.write(&items, index(&k)?, std::slice::from_ref(&v), Undo::Items)?,
                    Obj::Str(s) => {
                        let b = v.as_num().ok_or(PsError::Ps("typecheck", String::new()))?;
                        self.write_str(&s, index(&k)?, &[b as i64 as u8])?;
                        true
                    }
                    Obj::Dict(d) => {
                        let key = self.key_of(&k)?.ok_or(PsError::Ps("typecheck", String::new()))?;
                        self.keep_key_in(&d, &k, &key)?;
                        self.insert(&d, key, Some(v))?;
                        true
                    }
                    _ => return ps_err("typecheck", ""),
                };
                if !written {
                    return ps_err("rangecheck", "");
                }
            }
            GetInterval => {
                let n = self.pop_count()?;
                let at = self.pop_count()?;
                let o = self.pop()?;
                self.push_interval(o, at, n)?;
            }
            PutInterval => {
                let src = self.pop()?;
                let at = self.pop_count()?;
                let written = match (self.pop()?, src) {
                    (Obj::Array { items, .. }, Obj::Array { items: from, .. }) => {
                        // Its elements are copied, as `copy` copies an array's.
                        self.spend(from.len() as u64)?;
                        self.write(&items, at, &from.to_vec(), Undo::Items)?
                    }
                    (Obj::Str(s), Obj::Str(from)) => {
                        self.spend_bytes(from.len())?;
                        self.write_str(&s, at, &from.to_vec())?;
                        true
                    }
                    _ => return ps_err("typecheck", ""),
                };
                if !written {
                    return ps_err("rangecheck", "");
                }
            }
            Aload => {
                let items = self.pop_array()?;
                self.spend(items.len() as u64)?;
                for o in items.to_vec() {
                    self.push(o)?;
                }
                self.push(Obj::Array { items, exec: false })?;
            }
            Astore => {
                let items = self.pop_array()?;
                let at = self.stack.len().checked_sub(items.len()).ok_or(PsError::Ps("stackunderflow", String::new()))?;
                let vals = self.stack.split_off(at);
                if !self.write(&items, 0, &vals, Undo::Items)? {
                    return ps_err("rangecheck", "");
                }
                self.push(Obj::Array { items, exec: false })?;
            }
            Search | AnchorSearch => self.search_string(op)?,
            NewDict => {
                self.pop_count()?;
                self.push(Obj::dict(Default::default()))?;
            }
            Begin => {
                let d = self.pop_dict()?;
                if self.dicts.len() >= MAX_DICTS {
                    return Err(PsError::Limit("the dictionary stack overflowed"));
                }
                self.push_dict(d)?;
            }
            End => {
                // systemdict, globaldict and userdict stay.
                if self.dicts.len() <= 3 {
                    return ps_err("dictstackunderflow", "end");
                }
                self.pop_dict_stack();
            }
            Def => {
                let v = self.pop()?;
                let k = self.pop()?;
                let key = self.key_of(&k)?.ok_or(PsError::Ps("typecheck", String::new()))?;
                let d = self.dicts.last().cloned().ok_or(PsError::Ps("dictstackunderflow", String::new()))?;
                self.keep_key_in(&d, &k, &key)?;
                self.insert(&d, key, Some(v))?;
            }
            Load => {
                let k = self.pop()?;
                let key = self.key_of(&k)?.ok_or(PsError::Ps("typecheck", String::new()))?;
                let v = self.lookup_key(&key)?.ok_or_else(|| PsError::Ps("undefined", show_text(&k)))?;
                self.push(v)?;
            }
            Store => {
                let v = self.pop()?;
                let k = self.pop()?;
                let key = self.key_of(&k)?.ok_or(PsError::Ps("typecheck", String::new()))?;
                let d = self.dict_with(&key)?.or_else(|| self.dicts.last().cloned());
                let d = d.ok_or(PsError::Ps("dictstackunderflow", String::new()))?;
                self.keep_key_in(&d, &k, &key)?;
                self.insert(&d, key, Some(v))?;
            }
            Known => {
                let k = self.pop()?;
                let d = self.pop_dict()?;
                let found = self.known(&d, &k)?;
                self.push(Obj::Bool(found))?;
            }
            Where => {
                let k = self.pop()?;
                let k = self.key_of(&k)?.ok_or(PsError::Ps("typecheck", String::new()))?;
                match self.dict_with(&k)? {
                    Some(d) => {
                        self.push(Obj::Dict(d))?;
                        self.push(Obj::Bool(true))?;
                    }
                    None => self.push(Obj::Bool(false))?,
                }
            }
            Undef => self.undef()?,
            CurrentDict => {
                let d = self.dicts.last().cloned().ok_or(PsError::Ps("dictstackunderflow", String::new()))?;
                self.push(Obj::Dict(d))?;
            }
            CountDictStack => self.push(Obj::Int(self.dicts.len() as i64))?,
            DictStack => {
                // The dictionary stack, bottom first, stored into the array's start.
                let items = self.pop_array()?;
                self.spend(self.dicts.len() as u64)?;
                let dicts: Vec<Obj> = self.dicts.iter().map(|d| Obj::Dict(d.clone())).collect();
                let part = items.sub(0, dicts.len()).filter(|p| p.write(0, &dicts)).ok_or(PsError::Ps("rangecheck", String::new()))?;
                self.push(Obj::Array { items: part, exec: false })?;
            }
            SystemDict => self.push(Obj::Dict(self.system.clone()))?,
            UserDict => self.push(Obj::Dict(self.user.clone()))?,
            GlobalDict => self.push(Obj::Dict(self.global.clone()))?,
            StatusDict => self.push(Obj::Dict(self.status.clone()))?,
            ErrorDict | DollarError => self.push(Obj::Dict(self.error.clone()))?,
            InternalDict => {
                // The operand is a password that every interpreter accepts.
                self.pop_int()?;
                self.push(Obj::Dict(self.internal.clone()))?;
            }
            Bind => {
                let o = self.pop()?;
                if let Obj::Array { items, .. } = &o {
                    self.bind(items, 0)?;
                }
                self.push(o)?;
            }
            Save => {
                self.gsave()?;
                let number = self.saves_made + 1;
                let shared = Rc::new(number);
                let object = Rc::downgrade(&shared);
                self.push(Obj::Save(shared))?;
                self.saves_made = number;
                if let Some(g) = self.saved.last_mut() {
                    g.save = Some(number);
                }
                self.saves.push(SaveMark { number, journal: self.journal.len(), object });
            }
            Restore => {
                let Obj::Save(number) = self.pop()? else { return ps_err("typecheck", "") };
                // A save restored already (or through an outer one) is no longer valid: §3.7.3,
                // `invalidrestore`. The numbers of the open ones go up. Nor is one made before a cell
                // that is being drawn again: the program goes on from there with it.
                let open = self.saves.binary_search_by_key(&*number, |mark| mark.number).ok().filter(|i| *i >= self.kept_saves);
                let number = open.and_then(|i| self.undo_saves(i)).ok_or(PsError::Ps("invalidrestore", String::new()))?;
                // Back to the graphics state it saved. That one is gone when the art it was made
                // in has ended (a pattern's cell, a form, a glyph): then back to the one the first
                // `save` after it saved here, or the current one stays when there is none.
                if let Some(depth) = self.saved.iter().position(|g| g.save.is_some_and(|n| n >= number)) {
                    self.saved.truncate(depth + 1);
                    self.grestore();
                }
            }
            VmStatus => {
                for v in [0, 1 << 20, 1 << 30] {
                    self.push(Obj::Int(v))?;
                }
            }
            RealTime | UserTime => self.push(Obj::Int(0))?,
            Print | EqPrint | EqEqPrint => {
                self.pop()?;
            }
            Pstack | Stack | Flush => {}
            // What every interpreter (not only a distiller) answers, as Ghostscript does: the marks
            // are dropped.
            PdfMark => {
                self.pop_to_mark()?;
            }
            // True for a simple object, and for a composite one in global VM (PLRM 3rd ed., `gcheck`);
            // every composite here is in local VM. Procsets that copy values into global VM leave
            // alone those whose `gcheck` is true, such as a halftone's numbers.
            Gcheck | Scheck => {
                let simple = !self.pop()?.is_composite();
                self.push(Obj::Bool(simple))?;
            }
            CurrentShared => self.push(Obj::Bool(false))?,
            SetShared | SetVmThreshold | VmReclaim | Echo => {
                self.pop()?;
            }
            ClearDictStack => {
                self.dicts.truncate(3);
                self.glyph_dicts.clear();
            }
            ExecStack => {
                let items = self.pop_array()?;
                self.push_interval(Obj::Array { items, exec: false }, 0, 0)?;
            }
            SetCacheParams => {
                self.pop_to_mark()?;
            }
            CurrentCacheParams | UCacheStatus => {
                self.push(Obj::Mark)?;
                for _ in 0..if op == UCacheStatus { 5 } else { 2 } {
                    self.push(Obj::Int(1 << 20))?;
                }
            }
            // An empty font cache of a device's sizes, in `cachestatus`'s order (PLRM 3rd ed.,
            // chapter 8): bytes used and most, fonts used and most, glyphs used and most, and the
            // most bytes one cached glyph may take (positive on a real device: programs divide by it).
            CacheStatus => {
                for v in [0, 1 << 20, 0, 1000, 0, 10_000, 25_000] {
                    self.push(Obj::Int(v))?;
                }
            }
            StartJob => {
                self.pop()?;
                self.pop()?;
                self.push(Obj::Bool(false))?;
            }
            CurrentObjectFormat => self.push(Obj::Int(0))?,
            SetDevParams => {
                self.pop_dict()?;
                self.pop()?;
            }
            CurrentDevParams => {
                self.pop()?;
                self.push(Obj::dict(Dict::new()))?;
            }
            _ => self.graphics_op(op)?,
        }
        Ok(())
    }

    /// The objects above the topmost mark, which is removed.
    fn pop_to_mark(&mut self) -> Res<Vec<Obj>> {
        self.spend_bytes(self.stack.len())?;
        let at = self.stack.iter().rposition(|o| matches!(o, Obj::Mark)).ok_or(PsError::Ps("unmatchedmark", String::new()))?;
        let items = self.stack.split_off(at + 1);
        self.stack.pop();
        Ok(items)
    }

    /// `copy`: the top `n` operands again, or a composite into another.
    fn copy(&mut self) -> Res {
        match self.pop()? {
            Obj::Int(n) => {
                let n = usize::try_from(n).map_err(|_| PsError::Ps("rangecheck", String::new()))?;
                let at = self.stack.len().checked_sub(n).ok_or(PsError::Ps("stackunderflow", String::new()))?;
                self.alloc(n * std::mem::size_of::<Obj>())?;
                let top: Vec<Obj> = self.stack.get(at..).unwrap_or_default().to_vec();
                for o in top {
                    self.push(o)?;
                }
            }
            Obj::Array { items, exec } => {
                let source = self.pop_array()?;
                // Its elements are read and written: work in proportion, and a copy held meanwhile.
                self.spend(source.len() as u64)?;
                self.alloc(source.len().saturating_mul(std::mem::size_of::<Obj>()))?;
                let from = source.to_vec();
                if !self.write(&items, 0, &from, Undo::Items)? {
                    return ps_err("rangecheck", "copy");
                }
                self.push_interval(Obj::Array { items, exec }, 0, from.len())?;
            }
            Obj::Str(s) => {
                let from = self.pop_str()?;
                self.spend_bytes(from.len())?;
                let from = from.to_vec();
                self.write_str(&s, 0, &from)?;
                self.push_interval(Obj::Str(s), 0, from.len())?;
            }
            Obj::Dict(d) => {
                let from = self.pop_dict()?;
                self.spend_entries(&from)?;
                self.keep(self.table_on_spare(&from))?;
                let from = from.borrow().clone();
                for (k, v) in from {
                    // `d` reads all of a name to find its place.
                    self.spend_bytes(if let Key::Name(name) = &k { name.len() } else { 0 })?;
                    self.insert(&d, k, Some(v))?;
                }
                self.push(Obj::Dict(d))?;
            }
            _ => return ps_err("typecheck", "copy"),
        }
        Ok(())
    }

    /// `n` items of an array or string from `at`, sharing its storage.
    pub fn push_interval(&mut self, o: Obj, at: usize, n: usize) -> Res {
        let range = || PsError::Ps("rangecheck", String::new());
        let r = match o {
            Obj::Array { items, exec } => Obj::Array { items: items.sub(at, n).ok_or_else(range)?, exec },
            Obj::Str(s) => Obj::Str(s.sub(at, n).ok_or_else(range)?),
            Obj::ExecStr(s) => Obj::ExecStr(s.sub(at, n).ok_or_else(range)?),
            _ => return ps_err("typecheck", "getinterval"),
        };
        self.push(r)
    }

    fn forall(&mut self) -> Res {
        let p = self.pop_proc()?;
        match self.pop()? {
            Obj::Array { items, .. } => {
                let mut i = 0;
                while let Some(o) = items.get(i) {
                    i += 1;
                    self.push(o)?;
                    if !self.body(&p)? {
                        break;
                    }
                }
            }
            Obj::Str(s) | Obj::ExecStr(s) => {
                // While values are worked out all of it counts, also when the procedure stops early.
                self.charge_copy::<u8>(s.len())?;
                // Read in place, as an array is.
                let mut i = 0;
                while let Some(b) = s.get(i) {
                    i += 1;
                    self.push(Obj::Int(i64::from(b)))?;
                    if !self.body(&p)? {
                        break;
                    }
                }
            }
            Obj::Dict(d) => {
                // The entries are copied and held while the procedure runs.
                self.spend_entries(&d)?;
                let entries = d.borrow().len().saturating_mul(std::mem::size_of::<(Key, Obj)>());
                let held = entries.max(self.table_on_spare(&d));
                self.keep(held)?;
                let pairs: Vec<(Key, Obj)> = d.borrow().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                let r = self.each_entry(pairs, &p);
                self.give_back(held);
                r?;
            }
            _ => return ps_err("typecheck", "forall"),
        }
        Ok(())
    }

    /// `forall`'s loop over the entries of a dictionary.
    fn each_entry(&mut self, pairs: Vec<(Key, Obj)>, p: &Obj) -> Res {
        for (k, v) in pairs {
            self.push(k.obj())?;
            self.push(v)?;
            if !self.body(p)? {
                break;
            }
        }
        Ok(())
    }

    /// Replace the names in a procedure that stand for operators by the operators, down through
    /// nested procedures.
    fn bind(&mut self, items: &Shared<Obj>, depth: u32) -> Res {
        if depth > 64 || self.readonly.contains(items) {
            return Ok(());
        }
        for i in 0..items.len() {
            // Procedures that hold one another twice would be visited exponentially often.
            self.tick()?;
            match items.get(i) {
                Some(Obj::Exec(name)) => {
                    if let Some(o @ Obj::Op(_)) = self.lookup(&name)? {
                        // `i` is in range and nothing is reading the procedure: the write can't fail.
                        items.write(i, &[o]);
                    }
                }
                Some(Obj::Array { items: inner, exec: true }) if !inner.shares(items) => {
                    self.bind(&inner, depth + 1)?;
                    // `bind` makes each procedure it goes into read-only.
                    self.mark_readonly(inner);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// `readonly`, `executeonly`, `noaccess`: the object stays on the stack; a procedure is
    /// recorded as read-only, the only access the reader keeps (for `bind`).
    fn restrict_access(&mut self) {
        if let Some(Obj::Array { items, exec: true }) = self.stack.last() {
            let items = items.clone();
            self.mark_readonly(items);
        }
    }

    /// Record procedure `items` as read-only, for [`Self::bind`]. Past [`MAX_READONLY`] of them
    /// the rest stay writable: a later `bind` may then bind their names, as it did before.
    fn mark_readonly(&mut self, items: Shared<Obj>) {
        if self.readonly.len() < MAX_READONLY {
            self.readonly.insert(items);
        }
    }

    /// Put `v` under `k` in `d` (`None`: remove it), within [`MAX_ALLOC`] entries; while a `save`
    /// is open the old value is kept for `restore`, and while [`Self::on_spare`] works out values,
    /// for its end. On an error `d` is as it was. The caller counts the key ([`Self::key_of`],
    /// [`Self::keep_key_in`]).
    pub fn insert(&mut self, d: &DictRef, k: Key, v: Option<Obj>) -> Res {
        if v.is_some() {
            let dm = d.borrow();
            if dm.len() >= MAX_ALLOC && !dm.contains_key(&k) {
                return Err(PsError::Limit("a dictionary grew too large"));
            }
        }
        // A full dictionary moves its entries to a table twice as large, and back when undone.
        let full = Some(d.borrow().capacity()).filter(|room| v.is_some() && d.borrow().len() == *room);
        self.charge_copy::<(Key, Obj)>(full.unwrap_or(0).saturating_mul(2))?;
        // Counted before the change, so none is made that couldn't be undone.
        if self.keeps_old_values() {
            self.alloc(2 * std::mem::size_of::<Obj>())?;
        }
        let (old, room, grew) = {
            let mut dm = d.borrow_mut();
            let room = dm.capacity();
            let old = match v {
                Some(v) => dm.insert(k.clone(), v),
                None => dm.remove(&k),
            };
            (old, room, dm.capacity() > room)
        };
        if let Some(undo) = &mut self.undo {
            if grew {
                undo.push(Undo::Room(d.clone(), room));
            }
            undo.push(Undo::Entry(d.clone(), k, old));
        } else if !self.saves.is_empty() {
            self.journal.push((d.clone(), k, old));
        }
        Ok(())
    }

    // ---------- resources ----------

    /// The resources of `category`, an empty dictionary the first time it is named.
    pub fn category(&mut self, category: &Obj) -> Res<DictRef> {
        let k = self.key_of(category)?.ok_or(PsError::Ps("typecheck", String::new()))?;
        if !self.resources.borrow().contains_key(&k) {
            self.keep_key(category, &k)?;
        }
        let mut all = self.resources.borrow_mut();
        Ok(all.entry(k).or_insert_with(|| Obj::Dict(new_dict())).clone()).and_then(|o| match o {
            Obj::Dict(d) => Ok(d),
            _ => ps_err("typecheck", ""),
        })
    }

    /// Is `o` the standard encoding (`Some(false)`) or the ISO Latin-1 encoding (`Some(true)`)
    /// of systemdict, whose names here are all `.notdef`?
    pub fn standard_encoding(&self, o: &Obj) -> Option<bool> {
        let items = o.items()?;
        let s = self.system.borrow();
        let is = |k: &str| s.get(&Key::name(k)).and_then(Obj::items).is_some_and(|e| e.same(items));
        if is("StandardEncoding") {
            Some(false)
        } else if is("ISOLatin1Encoding") {
            Some(true)
        } else {
            None
        }
    }

    /// The instances of `category`: `FontDirectory` for fonts.
    pub fn instances(&mut self, category: &Obj) -> Res<DictRef> {
        if category.is("Font") { Ok(self.fonts.clone()) } else { self.category(category) }
    }

    /// `template proc scratch category resourceforall`: `proc` run on each instance name that
    /// matches `template`, copied into `scratch` (in name order).
    pub fn resource_for_all(&mut self) -> Res {
        let category = self.pop()?;
        let scratch = self.pop_str()?;
        let p = self.pop_proc()?;
        let template = self.pop_str()?;
        let found = self.instances(&category)?;
        self.spend_entries(&found)?;
        // The template and the names are copied and held while `proc` runs.
        let names: usize = found.borrow().keys().map(|k| std::mem::size_of::<Vec<u8>>() + k.obj().text_len()).sum();
        let held = names.saturating_add(template.len());
        self.spend_bytes(held)?;
        self.alloc(held)?;
        let mut names: Vec<Vec<u8>> = found.borrow().keys().map(|k| show_text(&k.obj()).into_bytes()).collect();
        names.sort();
        let r = self.each_instance(names, &template.to_vec(), &scratch, &p);
        self.unalloc(held);
        r
    }

    /// `resourceforall`'s loop: `p` run on each of `names` that matches `template`, copied into
    /// `scratch`.
    fn each_instance(&mut self, names: Vec<Vec<u8>>, template: &[u8], scratch: &Shared<u8>, p: &Obj) -> Res {
        for name in names {
            if !self.matches(template, &name)? {
                continue;
            }
            self.write_str(scratch, 0, &name)?;
            self.push_interval(Obj::Str(scratch.clone()), 0, name.len())?;
            if !self.body(p)? {
                break;
            }
        }
        Ok(())
    }

    /// Does `name` match a `resourceforall` template: `*` any run of bytes, `?` any one, `\` the
    /// next one as it is? Each step counts as an operation.
    fn matches(&mut self, template: &[u8], name: &[u8]) -> Res<bool> {
        let (mut t, mut n) = (0, 0);
        // Where the last `*` was followed (template, name): a mismatch after it retries from there.
        let mut star: Option<(usize, usize)> = None;
        loop {
            self.tick()?;
            if n == name.len() {
                let rest = template.get(t..).unwrap_or_default();
                self.spend_bytes(rest.len())?;
                return Ok(rest.iter().all(|b| *b == b'*'));
            }
            let (want, width) = match template.get(t) {
                Some(b'*') => {
                    t += 1;
                    star = Some((t, n));
                    continue;
                }
                Some(b'?') => (name.get(n).copied(), 1),
                Some(b'\\') => (template.get(t + 1).copied(), 2),
                c => (c.copied(), 1),
            };
            if want.is_some() && want == name.get(n).copied() {
                (t, n) = (t + width, n + 1);
                continue;
            }
            // The last `*` takes one more byte, else there is no match.
            let Some((st, sn)) = star else { return Ok(false) };
            star = Some((st, sn + 1));
            (t, n) = (st, sn + 1);
        }
    }
}

/// An array or string index.
/// The number a string holds by the PostScript syntax (`cvi`, `cvr`: PLRM 3rd ed., chapter 8),
/// radix numbers such as `16#20` included.
fn string_number(s: &[u8]) -> Res<f64> {
    let text = String::from_utf8_lossy(s);
    match number(text.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0')) {
        Some(Obj::Int(i)) => Ok(i as f64),
        Some(Obj::Real(r)) => Ok(r),
        _ => ps_err("typecheck", ""),
    }
}

fn index(k: &Obj) -> Res<usize> {
    match *k {
        Obj::Int(i) if i >= 0 => Ok(i as usize),
        _ => ps_err("rangecheck", "an index"),
    }
}

/// `eq`: numbers by value, strings and names by text, composites by identity. Two strings are equal
/// when their bytes are (PLRM 3rd ed., `eq` in chapter 8); both are read in place.
fn equal(a: &Obj, b: &Obj) -> bool {
    match (a, b) {
        (Obj::Null, Obj::Null) | (Obj::Mark, Obj::Mark) => true,
        (Obj::Bool(x), Obj::Bool(y)) => x == y,
        (Obj::Array { items: x, .. }, Obj::Array { items: y, .. }) => x.same(y),
        (Obj::Dict(x), Obj::Dict(y)) => Rc::ptr_eq(x, y),
        (Obj::File { stream: x, .. }, Obj::File { stream: y, .. }) => Rc::ptr_eq(x, y),
        (Obj::GState(x), Obj::GState(y)) => Rc::ptr_eq(x, y),
        (Obj::Save(x), Obj::Save(y)) => x == y,
        (Obj::Op(x), Obj::Op(y)) => x == y,
        (Obj::Name(x) | Obj::Exec(x), Obj::Name(y) | Obj::Exec(y)) => x == y,
        (Obj::Str(x) | Obj::ExecStr(x), Obj::Str(y) | Obj::ExecStr(y)) => *x.borrow() == *y.borrow(),
        (Obj::Name(n) | Obj::Exec(n), Obj::Str(s) | Obj::ExecStr(s)) | (Obj::Str(s) | Obj::ExecStr(s), Obj::Name(n) | Obj::Exec(n)) => {
            // A name holds a string's bytes with the invalid ones replaced, as `cvn` makes it.
            String::from_utf8_lossy(&s.borrow()) == **n
        }
        _ => matches!((a.as_num(), b.as_num()), (Some(x), Some(y)) if x == y),
    }
}

/// The text `cvs` writes for `o`.
fn show_text(o: &Obj) -> String {
    match o {
        Obj::Int(i) => i.to_string(),
        Obj::Real(r) => {
            let s = format!("{r}");
            if s.contains('.') || s.contains('e') { s } else { format!("{s}.0") }
        }
        Obj::Bool(b) => b.to_string(),
        Obj::Name(n) | Obj::Exec(n) => n.to_string(),
        Obj::Str(s) | Obj::ExecStr(s) => String::from_utf8_lossy(&s.borrow()).into_owned(),
        Obj::Op(op) => op.name().to_string(),
        _ => "--nostringval--".into(),
    }
}

/// `v` in `radix`, as `cvrs` writes it (negative numbers as their 32-bit two's complement).
fn radix_text(v: i64, radix: u32) -> String {
    let mut n = if v < 0 { u64::from(v as u32) } else { v as u64 };
    if n == 0 {
        return "0".into();
    }
    let mut digits = vec![];
    while n > 0 {
        digits.push(std::char::from_digit((n % u64::from(radix)) as u32, radix).unwrap_or('0').to_ascii_uppercase());
        n /= u64::from(radix);
    }
    digits.iter().rev().collect()
}

/// A matrix from six numbers.
pub(crate) fn matrix_of(items: &[Obj]) -> Option<Affine> {
    let [a, b, c, d, e, f] = items else { return None };
    let v = [a, b, c, d, e, f].map(|o| o.as_num().filter(|v| v.is_finite()));
    let [Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)] = v else { return None };
    Some(Affine::new([a, b, c, d, e, f]))
}

/// A matrix as an array.
pub(crate) fn matrix_obj(m: Affine) -> Obj {
    Obj::array(m.as_coeffs().iter().map(|v| Obj::Real(*v)).collect())
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use craft_geom::Rect;
    use vectorcraft_doc::Document;
    use vectorcraft_doc::source::{SPARE_MEMORY, with_art_chunk, with_free};

    /// The bytes charged by an operator need free memory past one chunk even when it holds no new objects.
    #[test]
    fn allocations_past_one_chunk_need_memory() {
        for (free, expected) in [(SPARE_MEMORY, Err(NO_MEMORY)), (SPARE_MEMORY + MAX_MEMORY as u64, Ok(()))] {
            with_free(Some(free), None, || {
                with_art_chunk(1, || {
                    let page = Rect::new(0.0, 0.0, 10.0, 10.0);
                    let out = Out::new(Document::new(10.0, 10.0), Affine::IDENTITY, page);
                    let mut it = Interp::new(b"  ", GState::default(), out);
                    let held = it.held();
                    assert_eq!(it.alloc(MAX_MEMORY), Ok(()));
                    assert_eq!(it.alloc(1), expected);
                    assert_eq!(it.allocated(), MAX_MEMORY + usize::from(expected.is_ok()));
                    assert_eq!(it.held(), held);
                    it.release();
                });
            });
        }
    }
}
