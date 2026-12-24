//! The interpreter: the operand and dictionary stacks, running objects and procedures, and the
//! operators that don't draw (stack, arithmetic, control, composites, dictionaries).
//!
//! Every operation counts against a budget and procedures nest only so deep, so a looping or
//! recursing program ends with [`PsError::Limit`] instead of hanging.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use craft_geom::Affine;

use super::data::Stream;
use super::graphics::{GState, Out};
use super::lex::{IMMEDIATE, Lexer, number};
use super::obj::{Dict, DictRef, Key, Obj, Op, PsError, Res, Shared, ps_err};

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

/// More operations a file may run for each byte of its program: a large file that draws a lot
/// runs proportionally more, and stays bounded by its length.
const OPS_PER_BYTE: u64 = 64;
/// Deepest procedure nesting.
const MAX_DEPTH: u32 = 400;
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
/// saved paths.
const MAX_MEMORY: usize = 1 << 30;

pub(crate) struct Interp<'a> {
    /// The list of the arrays and dictionaries made since this started ([`super::obj::track`]).
    made: u64,
    pub lex: Lexer<'a>,
    /// The files being run (`cvx exec`), innermost last: the program reads from the last one, and
    /// it is `currentfile` while it runs.
    pub running: Vec<Rc<RefCell<Stream>>>,
    pub stack: Vec<Obj>,
    pub dicts: Vec<DictRef>,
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
    depth: u32,
    ops: u64,
    /// Most operations this program may run: [`MAX_OPS`] and [`OPS_PER_BYTE`] for each byte.
    max_ops: u64,
    /// Bytes asked for so far (see [`MAX_MEMORY`]).
    allocated: usize,
    /// Name allocations already charged, retained so pointer identity remains valid after source
    /// objects are dropped and aliases can be recognized without relying on reference counts.
    charged_names: Vec<Rc<str>>,
    charged_name_ptrs: HashSet<usize>,
    seed: u32,
    /// The `save`s not restored yet, oldest first.
    saves: Vec<SaveMark>,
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
    /// The CIDFonts a FontSet's Compact Font Format data defined, by their dictionaries: the
    /// data and the font's index in it (see `cid`).
    pub cff: Vec<(DictRef, Rc<super::cid::Cff>)>,
    /// The decrypted subroutines of Type 0 CIDFonts (see `cid`).
    pub cid_subrs: super::cid::CidSubrs,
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
    /// Procedures that are read-only: those `bind` went into inside another procedure, and those
    /// given to `readonly`, `executeonly` or `noaccess`. `bind` leaves them alone (PLRM 3rd ed.,
    /// `bind` in chapter 8), so a procedure bound when it was defined keeps the names it didn't
    /// bind then, whatever operators they name by the time a later procedure that holds it is bound.
    readonly: HashSet<Shared<Obj>>,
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

/// Where a `save` was made: the graphics states saved and the journal's length then.
#[derive(Clone, Copy, Debug)]
struct SaveMark {
    gstates: usize,
    journal: usize,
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
    pub fn new(src: &'a [u8], g: GState, out: Out) -> Self {
        let made = super::obj::track();
        let system = new_dict();
        // The standard encodings are also instances of the Encoding category, the same arrays
        // (PLRM 3rd ed., §3.9.2 and `findencoding`, <https://www.adobe.com/jp/print/postscript/pdfs/PLRM.pdf>).
        let encodings = new_dict();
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
            // An integer, as interpreters have it (`systemdict /languagelevel get 2 ge`): run, the
            // name pushes it all the same.
            d.insert(Key::name("languagelevel"), Obj::Int(3));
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
        Self {
            made,
            lex: Lexer::new(src),
            running: vec![],
            stack: vec![],
            dicts: vec![system.clone(), global.clone(), user.clone()],
            system,
            user,
            global,
            status,
            error,
            internal: new_dict(),
            fonts,
            resources,
            depth: 0,
            ops: 0,
            max_ops: max_ops().saturating_add((src.len() as u64).saturating_mul(OPS_PER_BYTE)),
            allocated: 0,
            charged_names: Vec::new(),
            charged_name_ptrs: HashSet::new(),
            seed: 1,
            saves: vec![],
            journal: vec![],
            fault: None,
            glyph_width: None,
            type42: vec![],
            cmaps: vec![],
            type1: vec![],
            cff: vec![],
            cid_subrs: vec![],
            cmap_font: 0,
            predefined_cmaps: vec![],
            kshow_font: None,
            cshow: None,
            type42_counted: HashSet::new(),
            g,
            saved: vec![],
            out,
            illustrator: false,
            readonly: HashSet::new(),
        }
    }

    /// Run the program to its end, its first `showpage` or `quit`.
    pub fn run(&mut self) -> Res {
        loop {
            let Some(o) = self.lex.next()? else { return Ok(()) };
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
            match self.exec_token(o) {
                Err(PsError::Quit) => return Ok(()),
                r => r?,
            }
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
        self.stack.clear();
        self.journal.clear();
        // What the program linked into itself, reachable or not.
        super::obj::release_tracked(self.made);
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
    pub fn lookup(&self, name: &Rc<str>) -> Option<Obj> {
        self.lookup_key(&Key::Name(name.clone()))
    }

    /// The value of any key (`load` takes numbers too) on the dictionary stack.
    fn lookup_key(&self, key: &Key) -> Option<Obj> {
        self.dicts.iter().rev().find_map(|d| d.borrow().get(key).cloned())
    }

    /// Count `bytes` the program makes against [`MAX_MEMORY`].
    pub fn alloc(&mut self, bytes: usize) -> Res {
        self.allocated = self.allocated.saturating_add(bytes);
        if self.allocated > MAX_MEMORY {
            return Err(PsError::Limit("the program uses too much memory"));
        }
        Ok(())
    }

    /// Stop counting `bytes` the program no longer holds: buffers an operator made for itself and
    /// freed before it returned. Never for what the program's own procedures allocated.
    pub(crate) fn unalloc(&mut self, bytes: usize) {
        self.allocated = self.allocated.saturating_sub(bytes);
    }

    fn tick(&mut self) -> Res {
        self.spend(1)
    }

    /// Charge for work on `n` bytes or objects in one operator: one operation per 256, as `search`
    /// charges per 64 bytes, so a loop of big copies runs out of the budget.
    pub fn spend_bytes(&mut self, n: usize) -> Res {
        self.spend((n / 256) as u64)
    }

    /// The operations left in the budget (`max_ops`).
    pub fn ops_left(&self) -> u64 {
        self.max_ops.saturating_sub(self.ops)
    }

    /// Count `ops` operations' worth of work against the budget (`max_ops`): what an operator that costs
    /// far more than one operation (laying out type) does in a loop has to end too.
    pub fn spend(&mut self, ops: u64) -> Res {
        self.ops = self.ops.saturating_add(ops);
        if self.ops > self.max_ops {
            return Err(PsError::Limit("the program runs too long"));
        }
        Ok(())
    }

    /// An object as read or met in a procedure body: executable names and operators run, the
    /// rest (procedures too) is pushed.
    fn exec_token(&mut self, o: Obj) -> Res {
        self.tick()?;
        match o {
            Obj::Exec(name) => {
                let Some(v) = self.lookup(&name) else {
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
            Obj::ExecStr(s) => self.run_program(&s.to_vec()),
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
                    Some(v) => self.call(v),
                    None => ps_err("undefined", &name),
                };
                self.depth -= 1;
                r
            }
            o => self.push(o),
        }
    }

    fn enter(&mut self) -> Res {
        if self.depth >= MAX_DEPTH {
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

    /// An object as the scanner gives it: with `immediate`, its `//name`s replaced by their
    /// values (down through procedures), as they are when read.
    pub fn scanned(&mut self, o: Obj, immediate: bool) -> Res<Obj> {
        // Every scan builds a fresh string or procedure, so a loop that rescans one text is charged
        // for each copy it keeps, not only for the text.
        self.charge_scanned(&o, 0)?;
        if immediate { self.resolve(o, 0) } else { Ok(o) }
    }

    /// Count the storage of the string or procedure the scanner just made against [`MAX_MEMORY`],
    /// and the time to build it.
    fn charge_scanned(&mut self, o: &Obj, depth: usize) -> Res {
        match o {
            Obj::Name(name) | Obj::Exec(name) => self.charge_name(name),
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

    fn charge_name(&mut self, name: &Rc<str>) -> Res {
        let ptr = Rc::as_ptr(name) as *const () as usize;
        if self.charged_name_ptrs.contains(&ptr) {
            return Ok(());
        }
        // Preflight capacity growth before either tracking container reserves memory. The vector
        // grows geometrically; the set grows by hash-table buckets. Charge the realized capacity
        // deltas below, rather than a per-name allowance that can undercount a growth step.
        let next_len = self.charged_names.len().saturating_add(1);
        let old_set_bytes = name_tracker_set_bytes(self.charged_name_ptrs.capacity());
        let old_vec_capacity = self.charged_names.capacity();
        let set_capacity_bound = if next_len > self.charged_name_ptrs.capacity() {
            name_tracker_raw_buckets(self.charged_name_ptrs.capacity()).saturating_mul(2).max(name_tracker_raw_buckets(next_len))
        } else {
            name_tracker_raw_buckets(self.charged_name_ptrs.capacity())
        };
        let vec_capacity_bound = if next_len > old_vec_capacity { old_vec_capacity.saturating_mul(2).max(next_len).max(4) } else { old_vec_capacity };
        let growth_bound = name_tracker_set_bytes_from_buckets(set_capacity_bound)
            .saturating_sub(old_set_bytes)
            .saturating_add(vec_capacity_bound.saturating_sub(old_vec_capacity).saturating_mul(std::mem::size_of::<Rc<str>>()));
        let name_bytes = name.len().saturating_add(2 * std::mem::size_of::<usize>());
        if self.allocated.saturating_add(name_bytes).saturating_add(growth_bound) > MAX_MEMORY {
            return Err(PsError::Limit("the program uses too much memory"));
        }
        self.charged_name_ptrs.try_reserve(1).map_err(|_| PsError::Limit("the program uses too much memory"))?;
        self.charged_names.try_reserve(1).map_err(|_| PsError::Limit("the program uses too much memory"))?;
        let set_growth = name_tracker_set_bytes(self.charged_name_ptrs.capacity()).saturating_sub(old_set_bytes);
        let vec_growth = self.charged_names.capacity().saturating_sub(old_vec_capacity).saturating_mul(std::mem::size_of::<Rc<str>>());
        self.alloc(name_bytes.saturating_add(set_growth).saturating_add(vec_growth))?;
        self.charged_name_ptrs.insert(ptr);
        self.charged_names.push(name.clone());
        Ok(())
    }

    fn resolve(&self, o: Obj, depth: usize) -> Res<Obj> {
        match o {
            Obj::Exec(n) if n.starts_with(IMMEDIATE) => {
                let name = n.get(IMMEDIATE.len()..).unwrap_or_default();
                self.lookup(&Rc::from(name)).ok_or_else(|| PsError::Ps("undefined", name.to_string()))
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
        self.op_inner(op).map_err(|e| match e {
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
                self.push(Obj::array(items))?;
            }
            DictEnd => {
                let items = self.pop_to_mark()?;
                let mut d = Dict::new();
                for pair in items.chunks(2) {
                    let [k, v] = pair else { return ps_err("rangecheck", ">>") };
                    let key = k.key().ok_or(PsError::Ps("typecheck", ">>".into()))?;
                    self.reserve_dict_entry(&mut d, &key)?;
                    d.insert(key, v.clone());
                }
                self.alloc(dict_handle_bytes())?;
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
                let v = match self.pop()? {
                    Obj::Str(s) => string_number(&s.borrow())?,
                    o => o.as_num().ok_or(PsError::Ps("typecheck", String::new()))?,
                };
                if !(v.is_finite() && v.abs() < 9e15) {
                    return ps_err("rangecheck", "");
                }
                self.push(Obj::Int(v.trunc() as i64))?;
            }
            Cvr => {
                let v = match self.pop()? {
                    Obj::Str(s) => string_number(&s.borrow())?,
                    o => o.as_num().ok_or(PsError::Ps("typecheck", String::new()))?,
                };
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
                let same = equal(&a, &b);
                self.push(Obj::Bool(same == (op == Eq)))?;
            }
            Gt | Ge | Lt | Le => {
                let (b, a) = (self.pop()?, self.pop()?);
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
                let r = if s >= 0 { v.checked_shl(s.min(63) as u32) } else { v.checked_shr(s.saturating_neg().min(63) as u32) };
                self.push(Obj::Int(r.unwrap_or(0)))?;
            }
            True => self.push(Obj::Bool(true))?,
            False => self.push(Obj::Bool(false))?,
            Null => self.push(Obj::Null)?,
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
                    show_text(&self.pop()?)
                };
                if !s.write(0, text.as_bytes()) {
                    return ps_err("rangecheck", "");
                }
                self.push_interval(Obj::Str(s), 0, text.len())?;
            }
            ReadOnly | ExecuteOnly | NoAccess => self.restrict_access(),
            SetPacking | SetGlobal | SetObjectFormat => {
                self.pop()?;
            }
            Rcheck | Wcheck => {
                self.pop()?;
                self.push(Obj::Bool(true))?;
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
                    Obj::Dict(d) => {
                        let key = k.key().ok_or(PsError::Ps("typecheck", String::new()))?;
                        let v = d.borrow().get(&key).cloned();
                        v.ok_or_else(|| PsError::Ps("undefined", show_text(&k)))?
                    }
                    _ => return ps_err("typecheck", ""),
                };
                self.push(o)?;
            }
            Put => {
                let (v, k, c) = (self.pop()?, self.pop()?, self.pop()?);
                let written = match c {
                    Obj::Array { items, .. } => items.write(index(&k)?, std::slice::from_ref(&v)),
                    Obj::Str(s) => {
                        let b = v.as_num().ok_or(PsError::Ps("typecheck", String::new()))?;
                        s.write(index(&k)?, &[b as i64 as u8])
                    }
                    Obj::Dict(d) => {
                        let key = k.key().ok_or(PsError::Ps("typecheck", String::new()))?;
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
                        self.spend_bytes(from.len())?;
                        items.write(at, &from.to_vec())
                    }
                    (Obj::Str(s), Obj::Str(from)) => {
                        self.spend_bytes(from.len())?;
                        s.write(at, &from.to_vec())
                    }
                    _ => return ps_err("typecheck", ""),
                };
                if !written {
                    return ps_err("rangecheck", "");
                }
            }
            Aload => {
                let items = self.pop_array()?;
                for o in items.to_vec() {
                    self.push(o)?;
                }
                self.push(Obj::Array { items, exec: false })?;
            }
            Astore => {
                let items = self.pop_array()?;
                let at = self.stack.len().checked_sub(items.len()).ok_or(PsError::Ps("stackunderflow", String::new()))?;
                if !items.write(0, self.stack.get(at..).unwrap_or_default()) {
                    return ps_err("rangecheck", "");
                }
                self.stack.truncate(at);
                self.push(Obj::Array { items, exec: false })?;
            }
            Search | AnchorSearch => self.search_string(op)?,
            NewDict => {
                self.pop_count()?;
                // Charge the map and shared handle. The operand is a capacity hint; actual map
                // capacity is charged as it grows in `insert`.
                self.alloc(dict_handle_bytes())?;
                self.push(Obj::dict(Default::default()))?;
            }
            Begin => {
                let d = self.pop_dict()?;
                if self.dicts.len() >= MAX_DICTS {
                    return Err(PsError::Limit("the dictionary stack overflowed"));
                }
                self.dicts.push(d);
            }
            End => {
                // systemdict, globaldict and userdict stay.
                if self.dicts.len() <= 3 {
                    return ps_err("dictstackunderflow", "end");
                }
                self.dicts.pop();
            }
            Def => {
                let v = self.pop()?;
                let k = self.pop()?.key().ok_or(PsError::Ps("typecheck", String::new()))?;
                let d = self.dicts.last().cloned().ok_or(PsError::Ps("dictstackunderflow", String::new()))?;
                self.insert(&d, k, Some(v))?;
            }
            Load => {
                let k = self.pop()?;
                let key = k.key().ok_or(PsError::Ps("typecheck", String::new()))?;
                let v = self.lookup_key(&key).ok_or_else(|| PsError::Ps("undefined", show_text(&k)))?;
                self.push(v)?;
            }
            Store => {
                let v = self.pop()?;
                let k = self.pop()?.key().ok_or(PsError::Ps("typecheck", String::new()))?;
                let d = self.dicts.iter().rev().find(|d| d.borrow().contains_key(&k)).or(self.dicts.last()).cloned();
                let d = d.ok_or(PsError::Ps("dictstackunderflow", String::new()))?;
                self.insert(&d, k, Some(v))?;
            }
            Known => {
                let k = self.pop()?;
                let d = self.pop_dict()?;
                let found = known(&d, &k)?;
                self.push(Obj::Bool(found))?;
            }
            Where => {
                let k = self.pop()?.key().ok_or(PsError::Ps("typecheck", String::new()))?;
                match self.dicts.iter().rev().find(|d| d.borrow().contains_key(&k)).cloned() {
                    Some(d) => {
                        self.push(Obj::Dict(d))?;
                        self.push(Obj::Bool(true))?;
                    }
                    None => self.push(Obj::Bool(false))?,
                }
            }
            Undef => {
                let k = self.pop()?.key().ok_or(PsError::Ps("typecheck", String::new()))?;
                let d = self.pop_dict()?;
                self.insert(&d, k, None)?;
            }
            CurrentDict => {
                let d = self.dicts.last().cloned().ok_or(PsError::Ps("dictstackunderflow", String::new()))?;
                self.push(Obj::Dict(d))?;
            }
            CountDictStack => self.push(Obj::Int(self.dicts.len() as i64))?,
            DictStack => {
                // The dictionary stack, bottom first, stored into the array's start.
                let items = self.pop_array()?;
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
                self.push(Obj::Save(self.saves.len()))?;
                self.saves.push(SaveMark { gstates: self.saved.len(), journal: self.journal.len() });
            }
            Restore => {
                let Obj::Save(i) = self.pop()? else { return ps_err("typecheck", "") };
                // A save restored already (or through an outer one) is no longer valid: §3.7.3,
                // `invalidrestore`.
                let mark = self.saves.get(i).copied().ok_or(PsError::Ps("invalidrestore", String::new()))?;
                self.saves.truncate(i);
                // The dictionaries as they were at the save, newest change undone first.
                for (d, k, old) in self.journal.drain(mark.journal..).rev() {
                    let mut d = d.borrow_mut();
                    match old {
                        Some(v) => d.insert(k, v),
                        None => d.remove(&k),
                    };
                }
                while self.saved.len() >= mark.gstates && !self.saved.is_empty() {
                    self.grestore();
                }
            }
            VmStatus => {
                for v in [0, 1 << 20, 1 << 30] {
                    self.push(Obj::Int(v))?;
                }
            }
            Version => self.push(Obj::string(b"3010".to_vec()))?,
            Revision => self.push(Obj::Int(1))?,
            SerialNumber => self.push(Obj::Int(0))?,
            Product => self.push(Obj::string(b"VectorCraft".to_vec()))?,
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
            ClearDictStack => self.dicts.truncate(3),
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
                self.alloc(dict_handle_bytes())?;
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
                if !items.write(0, &from) {
                    return ps_err("rangecheck", "copy");
                }
                self.push_interval(Obj::Array { items, exec }, 0, from.len())?;
            }
            Obj::Str(s) => {
                let from = self.pop_str()?.to_vec();
                self.spend_bytes(from.len())?;
                if !s.write(0, &from) {
                    return ps_err("rangecheck", "copy");
                }
                self.push_interval(Obj::Str(s), 0, from.len())?;
            }
            Obj::Dict(d) => {
                let source = self.pop_dict()?;
                let temporary_bytes = source.borrow().len().saturating_mul(std::mem::size_of::<(Key, Obj)>());
                self.alloc(temporary_bytes)?;
                let result = (|| {
                    let from: Vec<_> = source.borrow().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                    for (k, v) in from {
                        self.insert(&d, k, Some(v))?;
                    }
                    self.push(Obj::Dict(d))
                })();
                self.unalloc(temporary_bytes);
                result?;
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
                for b in s.to_vec() {
                    self.push(Obj::Int(i64::from(b)))?;
                    if !self.body(&p)? {
                        break;
                    }
                }
            }
            Obj::Dict(d) => {
                let pairs: Vec<(Key, Obj)> = d.borrow().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                for (k, v) in pairs {
                    self.push(k.obj())?;
                    self.push(v)?;
                    if !self.body(&p)? {
                        break;
                    }
                }
            }
            _ => return ps_err("typecheck", "forall"),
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
                    if let Some(o @ Obj::Op(_)) = self.lookup(&name) {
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
    /// is open the old value is kept for `restore`.
    pub fn insert(&mut self, d: &DictRef, k: Key, v: Option<Obj>) -> Res {
        if v.is_some() {
            self.reserve_dict_entry(&mut d.borrow_mut(), &k)?;
        }
        let old = {
            let mut dm = d.borrow_mut();
            if v.is_some() && dm.len() >= MAX_ALLOC && !dm.contains_key(&k) {
                return Err(PsError::Limit("a dictionary grew too large"));
            }
            match v {
                Some(v) => dm.insert(k.clone(), v),
                None => dm.remove(&k),
            }
        };
        if !self.saves.is_empty() {
            self.alloc(2 * std::mem::size_of::<Obj>())?;
            self.journal.push((d.clone(), k, old));
        }
        Ok(())
    }

    /// Preflight and account a dictionary's actual capacity growth before inserting a new key.
    pub(crate) fn reserve_dict_entry(&mut self, d: &mut Dict, k: &Key) -> Res {
        if d.contains_key(k) {
            return Ok(());
        }
        if d.len() >= MAX_ALLOC {
            return Err(PsError::Limit("a dictionary grew too large"));
        }
        if let Key::Name(name) = k {
            self.charge_name(name)?;
        }
        if d.len() < d.capacity() {
            return Ok(());
        }
        let next_len = d.len().saturating_add(1);
        // Bound HashMap growth before calling `try_reserve`, which can allocate. This generous
        // power-of-two envelope is used only for admission; charge the exact realized capacity.
        let reserve_bound = next_len.checked_next_power_of_two().unwrap_or(usize::MAX).saturating_mul(4);
        let max_bytes = reserve_bound.saturating_mul(dict_bucket_bytes());
        if self.allocated.saturating_add(max_bytes) > MAX_MEMORY {
            return Err(PsError::Limit("the program uses too much memory"));
        }
        let before = d.capacity();
        d.try_reserve(1).map_err(|_| PsError::Limit("the program uses too much memory"))?;
        let buckets = dict_raw_buckets(d.capacity()).saturating_sub(dict_raw_buckets(before));
        self.alloc(buckets.saturating_mul(dict_bucket_bytes()))
    }

    /// Account a freshly built map and its shared mutable handle.
    pub(crate) fn account_new_dict(&mut self, d: &Dict) -> Res {
        let bytes = dict_handle_bytes().saturating_add(dict_raw_buckets(d.capacity()).saturating_mul(dict_bucket_bytes()));
        for key in d.keys() {
            if let Key::Name(name) = key {
                self.charge_name(name)?;
            }
        }
        self.alloc(bytes)
    }

    /// Precharge a cloned map plus one possible inserted key before its allocation occurs.
    pub(crate) fn account_dict_clone_with_entry(&mut self, d: &Dict) -> Res {
        let growth_bound = d.len().saturating_add(1).checked_next_power_of_two().unwrap_or(usize::MAX).saturating_mul(4);
        let bytes = dict_handle_bytes()
            .saturating_add(dict_raw_buckets(d.capacity()).saturating_mul(dict_bucket_bytes()))
            .saturating_add(growth_bound.saturating_mul(dict_bucket_bytes()))
            .saturating_add("VCMatrix".len() + 2 * std::mem::size_of::<usize>());
        self.alloc(bytes)
    }

    // ---------- resources ----------

    /// The resources of `category`.
    pub fn category(&mut self, category: &Obj) -> Res<DictRef> {
        let k = category.key().ok_or(PsError::Ps("typecheck", String::new()))?;
        if let Some(o) = self.resources.borrow().get(&k).cloned() {
            return match o {
                Obj::Dict(d) => Ok(d),
                _ => ps_err("typecheck", ""),
            };
        }
        self.alloc(dict_handle_bytes())?;
        let d = new_dict();
        let resources = self.resources.clone();
        self.reserve_dict_entry(&mut resources.borrow_mut(), &k)?;
        // Resource categories outlive a `restore`: resources defined while a category is first
        // used remain in that category's dictionary after the save is unwound.
        resources.borrow_mut().insert(k, Obj::Dict(d.clone()));
        Ok(d)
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
        if category.text().as_deref() == Some("Font") { Ok(self.fonts.clone()) } else { self.category(category) }
    }

    /// `template proc scratch category resourceforall`: `proc` run on each instance name that
    /// matches `template`, copied into `scratch` (in name order).
    pub fn resource_for_all(&mut self) -> Res {
        let category = self.pop()?;
        let scratch = self.pop_str()?;
        let p = self.pop_proc()?;
        let template = self.pop_str()?.to_vec();
        let mut names: Vec<Vec<u8>> = self.instances(&category)?.borrow().keys().map(|k| show_text(&k.obj()).into_bytes()).collect();
        names.sort();
        for name in names {
            if !self.matches(&template, &name)? {
                continue;
            }
            if !scratch.write(0, &name) {
                return ps_err("rangecheck", "resourceforall");
            }
            self.push_interval(Obj::Str(scratch.clone()), 0, name.len())?;
            if !self.body(&p)? {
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
                return Ok(template.get(t..).unwrap_or_default().iter().all(|b| *b == b'*'));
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

/// Approximate the heap storage of an empty dictionary and its shared mutable handle.
fn dict_handle_bytes() -> usize {
    std::mem::size_of::<Dict>().saturating_add(std::mem::size_of::<Rc<RefCell<Dict>>>()).saturating_add(std::mem::size_of::<RefCell<Dict>>())
}

fn dict_bucket_bytes() -> usize {
    std::mem::size_of::<(Key, Obj)>().saturating_add(1)
}

/// HashMap reports usable entries, which can be fewer than the allocated raw buckets.
fn dict_raw_buckets(capacity: usize) -> usize {
    capacity.saturating_mul(8).saturating_add(6) / 7
}

/// Approximate the raw buckets and control bytes allocated by the name-tracking set.
fn name_tracker_raw_buckets(capacity: usize) -> usize {
    if capacity == 0 { 0 } else { dict_raw_buckets(capacity).max(4) }
}

fn name_tracker_set_bytes_from_buckets(buckets: usize) -> usize {
    if buckets == 0 { 0 } else { buckets.saturating_mul(std::mem::size_of::<usize>() + 1).saturating_add(1) }
}

fn name_tracker_set_bytes(capacity: usize) -> usize {
    name_tracker_set_bytes_from_buckets(name_tracker_raw_buckets(capacity))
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

/// `known`: a key may be any object but null (PLRM 3rd ed., §3.3.9, <https://www.adobe.com/jp/print/postscript/pdfs/PLRM.pdf>),
/// and one that can't be a key here (an array, a dictionary, a real with a fraction) is in no
/// dictionary, since `put` here refuses it.
fn known(d: &DictRef, k: &Obj) -> Res<bool> {
    match k.key() {
        Some(key) => Ok(d.borrow().contains_key(&key)),
        None if matches!(k, Obj::Null) => ps_err("typecheck", "known"),
        None => Ok(false),
    }
}

/// `eq`: numbers by value, strings and names by text, composites by identity.
fn equal(a: &Obj, b: &Obj) -> bool {
    match (a, b) {
        (Obj::Null, Obj::Null) | (Obj::Mark, Obj::Mark) => true,
        (Obj::Bool(x), Obj::Bool(y)) => x == y,
        (Obj::Array { items: x, .. }, Obj::Array { items: y, .. }) => x.same(y),
        (Obj::Dict(x), Obj::Dict(y)) => Rc::ptr_eq(x, y),
        (Obj::Op(x), Obj::Op(y)) => x == y,
        _ => match (a.as_num(), b.as_num()) {
            (Some(x), Some(y)) => x == y,
            _ => matches!((a.text(), b.text()), (Some(x), Some(y)) if x == y),
        },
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

#[cfg(test)]
mod dictionary_accounting_tests {
    use super::*;

    #[test]
    fn dictionary_growth_is_charged_once_and_replacement_does_not_grow() {
        let doc = vectorcraft_doc::Document::new(10.0, 10.0);
        let out = Out::new(doc, Affine::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut interp = Interp::new(b"", GState::default(), out);
        let d = interp.user.clone();
        let key = Key::name("accounting-test");
        let Key::Name(name) = &key else { panic!("the accounting key is a name") };
        let before = interp.allocated;
        let capacity_before = d.borrow().capacity();
        let name_set_capacity_before = interp.charged_name_ptrs.capacity();
        let name_vec_capacity_before = interp.charged_names.capacity();

        interp.insert(&d, key.clone(), Some(Obj::Int(1))).unwrap();
        let after_insert = interp.allocated;
        let capacity_after = d.borrow().capacity();
        let raw_growth = dict_raw_buckets(capacity_after) - dict_raw_buckets(capacity_before);
        let name_charge = name.len()
            + 2 * std::mem::size_of::<usize>()
            + name_tracker_set_bytes(interp.charged_name_ptrs.capacity()).saturating_sub(name_tracker_set_bytes(name_set_capacity_before))
            + interp.charged_names.capacity().saturating_sub(name_vec_capacity_before).saturating_mul(std::mem::size_of::<Rc<str>>());
        assert_eq!(after_insert - before, name_charge + raw_growth * dict_bucket_bytes());

        interp.insert(&d, key.clone(), Some(Obj::Int(2))).unwrap();
        assert_eq!(interp.allocated, after_insert);
        assert!(matches!(d.borrow().get(&key), Some(Obj::Int(2))));

        interp.insert(&d, key.clone(), None).unwrap();
        assert_eq!(interp.allocated, after_insert);
        assert!(!d.borrow().contains_key(&key));
    }

    #[test]
    fn dictionary_growth_limit_fails_before_mutation() {
        let doc = vectorcraft_doc::Document::new(10.0, 10.0);
        let out = Out::new(doc, Affine::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut interp = Interp::new(b"", GState::default(), out);
        let d = interp.user.clone();
        let key = Key::name("over-limit");
        interp.allocated = MAX_MEMORY - std::mem::size_of::<(Key, Obj)>() + 1;

        assert!(matches!(interp.insert(&d, key.clone(), Some(Obj::Int(1))), Err(PsError::Limit(_))));
        assert!(!d.borrow().contains_key(&key));
    }

    #[test]
    fn literal_dictionary_duplicate_keys_keep_last_value_and_charge_only_growth() {
        let doc = vectorcraft_doc::Document::new(10.0, 10.0);
        let out = Out::new(doc, Affine::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut interp = Interp::new(b"", GState::default(), out);
        let mut literal = Dict::new();
        let key = Key::name("duplicate");

        interp.reserve_dict_entry(&mut literal, &key).unwrap();
        literal.insert(key.clone(), Obj::Int(1));
        let charged = interp.allocated;
        interp.reserve_dict_entry(&mut literal, &key).unwrap();
        literal.insert(key.clone(), Obj::Int(2));

        assert_eq!(literal.len(), 1);
        assert!(matches!(literal.get(&key), Some(Obj::Int(2))));
        assert_eq!(interp.allocated, charged);
    }

    #[test]
    fn literal_dictionary_budget_is_checked_before_reserving_capacity() {
        let doc = vectorcraft_doc::Document::new(10.0, 10.0);
        let out = Out::new(doc, Affine::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut interp = Interp::new(b"", GState::default(), out);
        let mut literal = Dict::new();
        interp.allocated = MAX_MEMORY - 1;

        assert!(matches!(interp.reserve_dict_entry(&mut literal, &Key::name("budget")), Err(PsError::Limit(_))));
        assert_eq!(literal.capacity(), 0);
        assert!(literal.is_empty());
    }

    #[test]
    fn insertion_with_reserved_capacity_needs_no_growth_budget() {
        let doc = vectorcraft_doc::Document::new(10.0, 10.0);
        let out = Out::new(doc, Affine::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut interp = Interp::new(b"", GState::default(), out);
        let mut literal = Dict::new();
        literal.try_reserve(1).unwrap();
        let key = Key::name("reserved");
        let Key::Name(name) = &key else { panic!("the reserved key is a name") };
        interp.charge_name(name).unwrap();
        interp.allocated = MAX_MEMORY;
        let alias = key.clone();

        interp.reserve_dict_entry(&mut literal, &alias).unwrap();
        literal.insert(alias.clone(), Obj::Int(1));
        assert!(matches!(literal.get(&alias), Some(Obj::Int(1))));
    }

    #[test]
    fn resource_categories_account_creation_once() {
        let doc = vectorcraft_doc::Document::new(10.0, 10.0);
        let out = Out::new(doc, Affine::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut interp = Interp::new(b"", GState::default(), out);
        let before = interp.allocated;
        let category = Obj::name("AccountingTestCategory");
        let first = interp.category(&category).unwrap();
        let after_first = interp.allocated;
        let second = interp.category(&category).unwrap();

        assert!(first.same(&second));
        assert!(after_first > before);
        assert_eq!(interp.allocated, after_first);
    }

    #[test]
    fn unique_string_key_storage_is_charged() {
        let doc = vectorcraft_doc::Document::new(10.0, 10.0);
        let out = Out::new(doc, Affine::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut interp = Interp::new(b"", GState::default(), out);
        let mut literal = Dict::new();
        let key = Key::Name(Rc::from("temporary-string-key"));
        let before = interp.allocated;
        let set_capacity_before = interp.charged_name_ptrs.capacity();
        let names_capacity_before = interp.charged_names.capacity();
        let dict_capacity_before = literal.capacity();
        interp.reserve_dict_entry(&mut literal, &key).unwrap();
        let expected = "temporary-string-key".len()
            + 2 * std::mem::size_of::<usize>()
            + name_tracker_set_bytes(interp.charged_name_ptrs.capacity()).saturating_sub(name_tracker_set_bytes(set_capacity_before))
            + interp.charged_names.capacity().saturating_sub(names_capacity_before).saturating_mul(std::mem::size_of::<Rc<str>>())
            + dict_raw_buckets(literal.capacity()).saturating_sub(dict_raw_buckets(dict_capacity_before)).saturating_mul(dict_bucket_bytes());
        assert_eq!(interp.allocated - before, expected);
    }

    #[test]
    fn name_tracking_capacity_growth_is_charged_at_growth_boundaries() {
        let doc = vectorcraft_doc::Document::new(10.0, 10.0);
        let out = Out::new(doc, Affine::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut interp = Interp::new(b"", GState::default(), out);
        let mut grew_set = false;
        let mut grew_vec = false;

        for index in 0..7_169 {
            let name: Rc<str> = Rc::from(format!("tracked-name-{index}"));
            let before = interp.allocated;
            let old_set_capacity = interp.charged_name_ptrs.capacity();
            let old_vec_capacity = interp.charged_names.capacity();
            interp.charge_name(&name).unwrap();
            let expected = name.len()
                + 2 * std::mem::size_of::<usize>()
                + name_tracker_set_bytes(interp.charged_name_ptrs.capacity()).saturating_sub(name_tracker_set_bytes(old_set_capacity))
                + interp.charged_names.capacity().saturating_sub(old_vec_capacity).saturating_mul(std::mem::size_of::<Rc<str>>());
            assert_eq!(interp.allocated - before, expected);
            grew_set |= interp.charged_name_ptrs.capacity() > old_set_capacity;
            grew_vec |= interp.charged_names.capacity() > old_vec_capacity;
        }

        assert!(grew_set);
        assert!(grew_vec);
    }

    #[test]
    fn fresh_dictionary_names_are_registered_for_shared_copies() {
        let doc = vectorcraft_doc::Document::new(10.0, 10.0);
        let out = Out::new(doc, Affine::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut interp = Interp::new(b"", GState::default(), out);
        let key = Key::Name(Rc::from("PageSize"));
        let source = new_dict();
        source.borrow_mut().insert(key.clone(), Obj::Int(1));
        interp.account_new_dict(&source.borrow()).unwrap();
        let after_source = interp.allocated;

        let mut copy = Dict::new();
        interp.reserve_dict_entry(&mut copy, &key).unwrap();

        assert_eq!(interp.allocated - after_source, dict_raw_buckets(copy.capacity()) * dict_bucket_bytes());
    }

    #[test]
    fn untracked_name_with_a_live_owner_is_charged_once_as_a_dictionary_key() {
        let doc = vectorcraft_doc::Document::new(10.0, 10.0);
        let out = Out::new(doc, Affine::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut interp = Interp::new(b"", GState::default(), out);
        let name = Obj::Name(Rc::from("retained-dictionary-key"));
        let key = name.key().unwrap();
        let Key::Name(name_ref) = &key else { panic!("name must produce a name key") };
        assert_eq!(Rc::strong_count(name_ref), 2, "the source object remains live beside its key");

        let dict = new_dict();
        let before = interp.allocated;
        let capacity_before = dict.borrow().capacity();
        let name_set_capacity_before = interp.charged_name_ptrs.capacity();
        let name_vec_capacity_before = interp.charged_names.capacity();
        interp.insert(&dict, key.clone(), Some(Obj::Int(1))).unwrap();
        let after_insert = interp.allocated;
        let capacity_after = dict.borrow().capacity();
        let name_charge = "retained-dictionary-key".len()
            + 2 * std::mem::size_of::<usize>()
            + name_tracker_set_bytes(interp.charged_name_ptrs.capacity()).saturating_sub(name_tracker_set_bytes(name_set_capacity_before))
            + interp.charged_names.capacity().saturating_sub(name_vec_capacity_before).saturating_mul(std::mem::size_of::<Rc<str>>());
        let bucket_charge = (dict_raw_buckets(capacity_after) - dict_raw_buckets(capacity_before)) * dict_bucket_bytes();

        assert_eq!(after_insert - before, name_charge + bucket_charge);
        assert!(Rc::strong_count(name_ref) >= 3, "the source, key, and dictionary keep the name live");

        interp.insert(&dict, key, Some(Obj::Int(2))).unwrap();
        assert_eq!(interp.allocated, after_insert, "replacing the same key must not charge it again");
        assert!(matches!(dict.borrow().get(&Key::name("retained-dictionary-key")), Some(Obj::Int(2))));
        assert!(matches!(name, Obj::Name(_)), "keep the original owner alive through insertion");
    }

    #[test]
    fn scanned_name_is_charged_once_when_used_as_dictionary_key() {
        let doc = vectorcraft_doc::Document::new(10.0, 10.0);
        let out = Out::new(doc, Affine::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut interp = Interp::new(b"", GState::default(), out);
        let name = interp.scanned(Obj::Name(Rc::from("scanned-name")), false).unwrap();
        let after_scan = interp.allocated;
        let key = name.key().unwrap();
        drop(name);
        let mut literal = Dict::new();
        interp.reserve_dict_entry(&mut literal, &key).unwrap();

        assert_eq!(interp.allocated - after_scan, dict_raw_buckets(literal.capacity()) * dict_bucket_bytes());
    }

    #[test]
    fn scanned_name_and_tracking_capacity_stay_charged() {
        let doc = vectorcraft_doc::Document::new(10.0, 10.0);
        let out = Out::new(doc, Affine::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut interp = Interp::new(b"", GState::default(), out);
        let before = interp.allocated;
        let name = interp.scanned(Obj::Name(Rc::from("retained-name")), false).unwrap();

        assert!(matches!(name, Obj::Name(_)));
        let expected = "retained-name".len()
            + 2 * std::mem::size_of::<usize>()
            + name_tracker_set_bytes(interp.charged_name_ptrs.capacity())
            + interp.charged_names.capacity() * std::mem::size_of::<Rc<str>>();
        assert_eq!(interp.allocated - before, expected);
    }

    #[test]
    fn resource_defined_in_new_category_survives_restore() {
        let doc = vectorcraft_doc::Document::new(10.0, 10.0);
        let out = Out::new(doc, Affine::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]), craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let source = b"save /r 123 /Form defineresource pop restore /r /Form findresource";
        let mut interp = Interp::new(source, GState::default(), out);
        interp.run().unwrap();

        assert!(matches!(interp.stack.last(), Some(Obj::Int(123))));
    }
}
