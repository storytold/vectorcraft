//! The PostScript objects the interpreter works with, its operators and its errors.

use std::cell::{Cell, Ref, RefCell, RefMut};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::{Rc, Weak};

use super::data::Stream;
use super::graphics::GState;

/// A dictionary (keys are names; strings and integral reals are keyed as their name or number).
pub(crate) type Dict = HashMap<Key, Obj>;

/// About how many bytes a string, an array or a dictionary takes besides its values.
const OBJECT_BYTES: usize = 64;

// Not carried: an interpreter and its objects stay on one thread.
thread_local! {
    /// The bytes of the objects alive on this thread (see [`live_bytes`]).
    static LIVE: Cell<usize> = const { Cell::new(0) };
}

/// About how many bytes the strings, arrays, dictionaries and graphics state objects alive on this
/// thread take. One the program can no longer reach stops counting when it is dropped.
pub(crate) fn live_bytes() -> usize {
    LIVE.try_with(Cell::get).unwrap_or_default()
}

fn count_live(bytes: usize) {
    let _ = LIVE.try_with(|n| n.set(n.get().saturating_add(bytes)));
}

fn uncount_live(bytes: usize) {
    let _ = LIVE.try_with(|n| n.set(n.get().saturating_sub(bytes)));
}

/// Bytes counted in [`live_bytes`] for as long as this lives; a clone counts them again.
#[derive(Debug, Default)]
pub(crate) struct Live(usize);

impl Live {
    pub fn new(bytes: usize) -> Self {
        count_live(bytes);
        Self(bytes)
    }

    /// Count `bytes` more.
    pub fn grow(&mut self, bytes: usize) {
        count_live(bytes);
        self.0 = self.0.saturating_add(bytes);
    }
}

impl Clone for Live {
    fn clone(&self) -> Self {
        Self::new(self.0)
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        uncount_live(self.0);
    }
}

/// A value that counts in [`live_bytes`] for as long as it lives. What shares it holds an `Rc` of
/// it, so it counts once.
#[derive(Debug)]
pub(crate) struct Counted<T> {
    value: T,
    _live: Live,
}

impl<T> Counted<T> {
    /// `value`, which `live` counts.
    pub fn new(value: T, live: Live) -> Self {
        Self { value, _live: live }
    }
}

impl<T> std::ops::Deref for Counted<T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

/// About how many bytes a name takes besides its text, with its place in [`Names`].
const NAME_BYTES: usize = 32;

/// [`Names`] with fewer bytes than this are not looked through for dropped ones.
const NAMES_SWEEP_MIN: usize = 1 << 20;

/// The names the scanner made that the program can keep, counted in [`live_bytes`]. A name has no
/// count of its own where it is held: a dropped one keeps its memory, and its count, until the list
/// is swept.
#[derive(Debug, Default)]
pub(crate) struct Names {
    made: Vec<Weak<str>>,
    live: Live,
    /// The list is swept when its names take this many bytes.
    sweep_at: usize,
}

impl Names {
    /// Count `name`, unless it is counted already.
    pub fn add(&mut self, name: &Rc<str>) {
        // Only this list refers to names weakly.
        if Rc::weak_count(name) > 0 {
            return;
        }
        self.live.grow(name.len().saturating_add(NAME_BYTES));
        self.made.push(Rc::downgrade(name));
        if self.live.0 >= self.sweep_at.max(NAMES_SWEEP_MIN) {
            self.sweep();
            // Twice what is alive at most, so sweeping costs no more than making the names.
            self.sweep_at = self.live.0.saturating_mul(2);
        }
    }

    /// Free the names the program dropped and stop counting them.
    pub fn sweep(&mut self) {
        let mut bytes = 0usize;
        self.made.retain(|name| {
            let Some(name) = name.upgrade() else { return false };
            bytes = bytes.saturating_add(name.len().saturating_add(NAME_BYTES));
            true
        });
        self.made.shrink_to(self.made.len().saturating_mul(2));
        self.live = Live::new(bytes);
    }

    /// How many names a sweep looks at.
    pub fn len(&self) -> usize {
        self.made.len()
    }
}

/// The bytes the values of an array or a string take, with the room it has for more.
fn value_bytes<T>(values: &Vec<T>) -> usize {
    values.capacity().saturating_mul(std::mem::size_of::<T>())
}

/// A dictionary's entries, and the bytes counted for them in [`live_bytes`].
#[derive(Debug)]
pub(crate) struct Storage {
    dict: RefCell<Dict>,
    counted: Cell<usize>,
}

impl Storage {
    /// Count the table of a dictionary with room for `capacity` entries, when it has grown. A table
    /// keeps its size when entries are removed (`capacity` may then be less than its room).
    fn count(&self, capacity: usize) {
        // Each entry has a byte of its own besides its key and value, and an eighth of a table
        // stays free.
        let bytes = (capacity.saturating_mul(8) / 7).saturating_mul(std::mem::size_of::<(Key, Obj)>() + 1);
        if let Some(grown) = bytes.checked_sub(self.counted.get()) {
            count_live(grown);
            self.counted.set(bytes);
        }
    }
}

impl std::ops::Deref for Storage {
    type Target = RefCell<Dict>;
    fn deref(&self) -> &Self::Target {
        &self.dict
    }
}

impl Drop for Storage {
    fn drop(&mut self) {
        uncount_live(self.counted.get().saturating_add(OBJECT_BYTES));
    }
}

/// A dictionary borrowed to be changed ([`DictRef::borrow_mut`]): what it grew by is counted when
/// the borrow ends.
pub(crate) struct DictMut<'a> {
    dict: RefMut<'a, Dict>,
    storage: &'a Storage,
}

impl std::ops::Deref for DictMut<'_> {
    type Target = Dict;
    fn deref(&self) -> &Self::Target {
        &self.dict
    }
}

impl std::ops::DerefMut for DictMut<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.dict
    }
}

impl Drop for DictMut<'_> {
    fn drop(&mut self) {
        self.storage.count(self.dict.capacity());
    }
}

/// A shared, mutable dictionary.
#[derive(Clone, Debug)]
pub(crate) struct DictRef(Rc<Storage>);

impl DictRef {
    pub fn new(d: Dict) -> Self {
        let capacity = d.capacity();
        let d = Rc::new(Storage { dict: RefCell::new(d), counted: Cell::new(0) });
        count_live(OBJECT_BYTES);
        d.count(capacity);
        note(Made::Dict(Rc::downgrade(&d)));
        Self(d)
    }

    /// The dictionary, to change it. Every operator that adds entries comes through here, so the
    /// entries count in [`live_bytes`].
    pub fn borrow_mut(&self) -> DictMut<'_> {
        DictMut { dict: self.0.dict.borrow_mut(), storage: &self.0 }
    }

    /// Make the table smaller again, with room for `room` entries or for those there are when
    /// they are more, and count only that.
    pub fn shrink_to(&self, room: usize) {
        let mut d = self.0.dict.borrow_mut();
        d.shrink_to(room);
        uncount_live(self.0.counted.replace(0));
        self.0.count(d.capacity());
    }

    /// Is `o` this very dictionary?
    pub fn same(&self, o: &Self) -> bool {
        Rc::ptr_eq(&self.0, &o.0)
    }
}

/// An array or a dictionary a program made.
enum Made {
    Array(Weak<RefCell<Vec<Obj>>>),
    Dict(Weak<Storage>),
}

/// The arrays and dictionaries made on this thread since [`track`], for [`release_tracked`].
struct Tracked {
    owner: u64,
    made: Vec<Made>,
    /// The list is cleared of dropped objects when it reaches this length.
    sweep_at: usize,
}

const SWEEP_MIN: usize = 4096;

#[cfg(test)]
thread_local! {
    /// Tests: the arrays of the list last released on this thread that were still alive after it
    /// (the ones the interpreter itself still held).
    pub(crate) static ARRAYS_LEFT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: how many values [`Shared::to_vec`] has copied on this thread.
    pub(crate) static VALUES_COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// Not carried: an interpreter and its objects stay on one thread.
thread_local! {
    static TRACKED: RefCell<Option<Tracked>> = const { RefCell::new(None) };
}

/// Start listing the arrays and dictionaries made on this thread (an interpreter starting) → the
/// list's owner, for [`release_tracked`]. A list already there is dropped: its objects are freed
/// as before this existed, unless they hold each other.
pub(crate) fn track() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let owner = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // (Nothing to list on when the thread is ending.)
    let _ = TRACKED.try_with(|t| t.try_borrow_mut().map(|mut t| *t = Some(Tracked { owner, made: vec![], sweep_at: SWEEP_MIN })));
    owner
}

fn note(m: Made) {
    let _ = TRACKED.try_with(|t| {
        let Ok(mut t) = t.try_borrow_mut() else { return };
        let Some(t) = t.as_mut() else { return };
        if t.made.len() >= t.sweep_at {
            // Twice what is alive at most, so the list costs a program no more than its objects.
            t.made.retain(|m| match m {
                Made::Array(a) => a.strong_count() > 0,
                Made::Dict(d) => d.strong_count() > 0,
            });
            t.sweep_at = (t.made.len() * 2).max(SWEEP_MIN);
        }
        t.made.push(m);
    });
}

/// Empty every array and dictionary still alive of the list `owner` started (the interpreter is
/// done with them), so those holding themselves or each other are freed too: reference counts
/// alone never free `/a 1 array def a 0 a put`, and a program can leave as much of that behind as
/// it may allocate, on every import (#1714).
pub(crate) fn release_tracked(owner: u64) {
    let made = TRACKED.try_with(|t| {
        let mut t = t.try_borrow_mut().ok()?;
        t.take_if(|t| t.owner == owner).map(|t| t.made)
    });
    let made = made.ok().flatten().unwrap_or_default();
    #[cfg(test)]
    let arrays: Vec<_> = made.iter().filter_map(|m| if let Made::Array(a) = m { Some(a.clone()) } else { None }).collect();
    for m in made {
        // What it holds is taken out first and dropped with nothing borrowed.
        match m {
            Made::Array(a) => {
                let held = a.upgrade().and_then(|a| a.try_borrow_mut().ok().map(|mut values| std::mem::take(&mut *values))).unwrap_or_default();
                uncount_live(value_bytes(&held));
                drop_held(held.into_iter());
            }
            Made::Dict(d) => {
                let held = d.upgrade().and_then(|d| d.try_borrow_mut().ok().map(|mut d| std::mem::take(&mut *d)));
                drop_held(held.unwrap_or_default().into_values());
            }
        }
    }
    #[cfg(test)]
    ARRAYS_LEFT.with(|n| n.set(arrays.iter().filter(|a| a.strong_count() > 0).count()));
}

impl std::ops::Deref for DictRef {
    type Target = Rc<Storage>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for DictRef {
    fn drop(&mut self) {
        if Rc::strong_count(&self.0) == 1
            && let Ok(mut d) = self.0.try_borrow_mut()
        {
            drop_held(d.drain().map(|(_, v)| v));
        }
    }
}

// Not carried: an interpreter and its objects stay on one thread.
thread_local! {
    /// What the composite objects being dropped held, waiting for their turn (while any is).
    static HELD: RefCell<Option<Vec<Obj>>> = const { RefCell::new(None) };
}

/// Drop what a composite object held, now that nothing else refers to it, without recursion: a
/// program nests arrays and dictionaries as deep as it likes (`[ exch ]` in a loop), and dropping
/// them one inside the other overflows the stack. What `held` holds in its turn waits in [`HELD`]
/// for the outermost drop, which works through it.
fn drop_held(held: impl Iterator<Item = Obj>) {
    let holds = |o: &Obj| matches!(o, Obj::Array { .. } | Obj::Dict(_) | Obj::File { .. } | Obj::GState(_));
    // (Without the list, when the thread is ending: dropped as they come.)
    let outermost = HELD.try_with(|h| {
        let Ok(mut h) = h.try_borrow_mut() else { return false };
        let outermost = h.is_none();
        h.get_or_insert_with(Vec::new).extend(held.filter(holds));
        outermost
    });
    if !matches!(outermost, Ok(true)) {
        return;
    }
    // Each drop here puts what it held on the list instead of dropping it.
    while let Ok(Some(next)) = HELD.try_with(|h| h.try_borrow_mut().ok().and_then(|mut h| h.as_mut().and_then(Vec::pop))) {
        drop(next);
    }
    let _ = HELD.try_with(|h| h.try_borrow_mut().map(|mut h| *h = None)); // Nothing to do when the thread is ending.
}

/// What [`Shared`] values may be: bytes, or objects (which may hold more of themselves).
pub(crate) trait Held: Sized {
    /// Drop the values of storage nothing refers to any more.
    fn release(_values: Vec<Self>) {}
    /// Storage of these values was made.
    fn made(_storage: &Rc<RefCell<Vec<Self>>>) {}
}

impl Held for u8 {}

impl Held for Obj {
    fn release(values: Vec<Self>) {
        drop_held(values.into_iter());
    }
    fn made(storage: &Rc<RefCell<Vec<Self>>>) {
        note(Made::Array(Rc::downgrade(storage)));
    }
}

/// A dictionary key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    Name(Rc<str>),
    Int(i64),
    Bool(bool),
}

#[derive(Clone, Debug)]
pub(crate) enum Obj {
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    /// A literal name (`/name`).
    Name(Rc<str>),
    /// An executable name: looked up and run.
    Exec(Rc<str>),
    Str(Shared<u8>),
    /// An executable string (`cvx`): run, it runs its text as a program.
    ExecStr(Shared<u8>),
    /// An array; executable ones are procedures.
    Array {
        items: Shared<Obj>,
        exec: bool,
    },
    Dict(DictRef),
    Op(Op),
    Mark,
    /// A file; executable ones run their data as a program (`cvx exec`).
    File {
        stream: Rc<RefCell<Stream>>,
        exec: bool,
    },
    /// What `save` gives `restore`: the number of the `save`, shared by its copies.
    Save(Rc<u64>),
    /// A graphics state object (`gstate`, `currentgstate`).
    GState(Rc<GState>),
}

impl Obj {
    pub fn name(s: &str) -> Self {
        Self::Name(Rc::from(s))
    }

    pub fn string(bytes: Vec<u8>) -> Self {
        Self::Str(Shared::new(bytes))
    }

    pub fn array(items: Vec<Obj>) -> Self {
        Self::Array { items: Shared::new(items), exec: false }
    }

    pub fn proc(items: Vec<Obj>) -> Self {
        Self::Array { items: Shared::new(items), exec: true }
    }

    pub fn dict(d: Dict) -> Self {
        Self::Dict(DictRef::new(d))
    }

    /// The number this is (integers and finite reals: a NaN or infinite real is not a number).
    pub fn as_num(&self) -> Option<f64> {
        match *self {
            Self::Int(i) => Some(i as f64),
            Self::Real(r) if r.is_finite() => Some(r),
            _ => None,
        }
    }

    /// The name or string text (names and strings, as dictionary keys are).
    pub fn text(&self) -> Option<Rc<str>> {
        match self {
            Self::Name(n) | Self::Exec(n) => Some(n.clone()),
            Self::Str(s) | Self::ExecStr(s) => Some(Rc::from(String::from_utf8_lossy(&s.borrow()).as_ref())),
            _ => None,
        }
    }

    /// How many bytes the text of a name or a string has (0 for any other object): what
    /// [`Self::text`] and [`Self::key`] read, and copy from a string.
    pub fn text_len(&self) -> usize {
        match self {
            Self::Name(n) | Self::Exec(n) => n.len(),
            Self::Str(s) | Self::ExecStr(s) => s.len(),
            _ => 0,
        }
    }

    /// Is `name` this object's [`Self::text`]? A string is read in place up to the first difference,
    /// and one longer than `name` not at all: its text is at least as long as it is.
    pub fn is(&self, name: &str) -> bool {
        match self {
            Self::Name(n) | Self::Exec(n) => **n == *name,
            Self::Str(s) | Self::ExecStr(s) if s.len() <= name.len() => {
                let mut rest = Some(name);
                for chunk in s.borrow().utf8_chunks() {
                    rest = rest.and_then(|r| r.strip_prefix(chunk.valid()));
                    if !chunk.invalid().is_empty() {
                        rest = rest.and_then(|r| r.strip_prefix(char::REPLACEMENT_CHARACTER));
                    }
                    if rest.is_none() {
                        break;
                    }
                }
                rest == Some("")
            }
            _ => false,
        }
    }

    /// The key this is in a dictionary. Not counted against the budgets: the operators take it from
    /// `Interp::key_of`, and count a key that is kept with `Interp::keep_key`.
    pub fn key(&self) -> Option<Key> {
        match self {
            Self::Int(i) => Some(Key::Int(*i)),
            Self::Real(r) if r.fract() == 0.0 && r.abs() < 1e15 => Some(Key::Int(*r as i64)),
            Self::Bool(b) => Some(Key::Bool(*b)),
            Self::Op(op) => Some(Key::Name(Rc::from(op.name()))),
            o => o.text().map(Key::Name),
        }
    }

    /// The items of an array or procedure.
    pub fn items(&self) -> Option<&Shared<Obj>> {
        match self {
            Self::Array { items, .. } => Some(items),
            _ => None,
        }
    }

    /// The name `type` returns.
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "nulltype",
            Self::Bool(_) => "booleantype",
            Self::Int(_) => "integertype",
            Self::Real(_) => "realtype",
            Self::Name(_) | Self::Exec(_) => "nametype",
            Self::Str(_) | Self::ExecStr(_) => "stringtype",
            Self::Array { .. } => "arraytype",
            Self::Dict(_) => "dicttype",
            Self::Op(_) => "operatortype",
            Self::Mark => "marktype",
            Self::File { .. } => "filetype",
            Self::Save(_) => "savetype",
            Self::GState(_) => "gstatetype",
        }
    }

    /// A composite object, whose value lives in VM; the others are simple (PLRM 3rd ed., §3.3.1).
    pub fn is_composite(&self) -> bool {
        matches!(self, Self::Str(_) | Self::ExecStr(_) | Self::Array { .. } | Self::Dict(_) | Self::File { .. } | Self::Save(_) | Self::GState(_))
    }
}

/// The values of a string or an array: a run of storage that other strings or arrays may share
/// (`getinterval` makes a new object over part of the same values, as PostScript does).
#[derive(Clone, Debug)]
pub(crate) struct Shared<T: Held> {
    buf: Rc<RefCell<Vec<T>>>,
    at: usize,
    len: usize,
}

impl<T: Held> Drop for Shared<T> {
    fn drop(&mut self) {
        if Rc::strong_count(&self.buf) == 1
            && let Ok(mut values) = self.buf.try_borrow_mut()
        {
            uncount_live(value_bytes(&values).saturating_add(OBJECT_BYTES));
            T::release(std::mem::take(&mut *values));
        }
    }
}

impl<T: Clone + Held> Shared<T> {
    pub fn new(v: Vec<T>) -> Self {
        count_live(value_bytes(&v).saturating_add(OBJECT_BYTES));
        let (len, buf) = (v.len(), Rc::new(RefCell::new(v)));
        T::made(&buf);
        Self { len, buf, at: 0 }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    /// The values. Only [`Self::write`] borrows the storage mutably, for the copy alone, so this
    /// never meets it.
    pub fn borrow(&self) -> Ref<'_, [T]> {
        let (at, end) = (self.at, self.at.saturating_add(self.len));
        Ref::map(self.buf.borrow(), |v| v.get(at..end).unwrap_or(&[]))
    }

    pub fn get(&self, i: usize) -> Option<T> {
        self.borrow().get(i).cloned()
    }

    pub fn to_vec(&self) -> Vec<T> {
        let v = self.borrow().to_vec();
        #[cfg(test)]
        VALUES_COPIED.with(|n| n.set(n.get() + v.len()));
        v
    }

    /// `n` values from `at`, sharing the storage (`getinterval`); `None` past the end.
    pub fn sub(&self, at: usize, n: usize) -> Option<Self> {
        (at.checked_add(n)? <= self.len).then(|| Self { buf: self.buf.clone(), at: self.at + at, len: n })
    }

    /// Write `vals` from `at`: false when they don't fit (or `vals` is borrowed from the storage).
    pub fn write(&self, at: usize, vals: &[T]) -> bool {
        if at.saturating_add(vals.len()) > self.len {
            return false;
        }
        let start = self.at + at;
        let Ok(mut v) = self.buf.try_borrow_mut() else { return false };
        match v.get_mut(start..start + vals.len()) {
            Some(d) => {
                d.clone_from_slice(vals);
                true
            }
            None => false,
        }
    }

    /// The same object (`eq` on arrays): the same values of the same storage.
    pub fn same(&self, o: &Self) -> bool {
        Rc::ptr_eq(&self.buf, &o.buf) && self.at == o.at && self.len == o.len
    }

    /// Do both see the same storage?
    pub fn shares(&self, o: &Self) -> bool {
        Rc::ptr_eq(&self.buf, &o.buf)
    }
}

/// Equal when [`Shared::same`]: the same storage and run of it (the identity of a PostScript
/// composite object, not its contents).
impl<T: Held> PartialEq for Shared<T> {
    fn eq(&self, o: &Self) -> bool {
        Rc::ptr_eq(&self.buf, &o.buf) && self.at == o.at && self.len == o.len
    }
}

impl<T: Held> Eq for Shared<T> {}

/// Hashes what [`Shared::same`] compares: the storage and the run of it.
impl<T: Held> Hash for Shared<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Rc::as_ptr(&self.buf).hash(state);
        (self.at, self.len).hash(state);
    }
}

impl Key {
    pub fn name(s: &str) -> Self {
        Self::Name(Rc::from(s))
    }

    /// The key as an object (`forall` on a dictionary).
    pub fn obj(&self) -> Obj {
        match self {
            Self::Name(n) => Obj::Name(n.clone()),
            Self::Int(i) => Obj::Int(*i),
            Self::Bool(b) => Obj::Bool(*b),
        }
    }
}

/// Why interpretation stopped.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PsError {
    /// A PostScript error (`stopped` catches it): its name and the operator or name it was raised
    /// at.
    Ps(&'static str, String),
    /// `exit` outside a loop body is propagated up to the loop.
    Exit,
    /// `stop`.
    Stop,
    /// `quit`, or the end of the page: interpretation is over, without an error.
    Quit,
    /// A limit was reached (operations, nesting, memory): the file is abandoned.
    Limit(&'static str),
}

pub(crate) type Res<T = ()> = Result<T, PsError>;

/// `v` limited to the range between `a` and `b` (in either order). Unlike `f64::clamp` this never
/// panics: when one bound is NaN the range collapses to the other bound (both NaN gives `v`), and a
/// NaN `v` gives the lower bound.
pub(crate) fn clamp_between(v: f64, a: f64, b: f64) -> f64 {
    v.max(a.min(b)).min(a.max(b))
}

/// A PostScript error raised at `at`.
pub(crate) fn ps_err<T>(name: &'static str, at: &str) -> Res<T> {
    Err(PsError::Ps(name, at.to_string()))
}

macro_rules! ops {
    ($($v:ident = $n:literal),* $(,)?) => {
        /// The operators the interpreter knows.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Op { $($v),* }

        impl Op {
            /// Every operator with its name (`systemdict`).
            pub const ALL: &'static [(Op, &'static str)] = &[$((Op::$v, $n)),*];

            /// The operators of the CIDInit procedure set (PLRM 3rd ed., §5.11.4), found through
            /// it rather than systemdict.
            pub const PROCSET: &'static [Op] = &[
                Op::BeginCMap, Op::EndCMap, Op::UseCMap, Op::BeginCodeSpaceRange, Op::EndCodeSpaceRange, Op::UseFont,
                Op::BeginBfChar, Op::EndBfChar, Op::BeginBfRange, Op::EndBfRange, Op::BeginCidChar, Op::EndCidChar,
                Op::BeginCidRange, Op::EndCidRange, Op::BeginNotDefChar, Op::EndNotDefChar, Op::BeginNotDefRange,
                Op::EndNotDefRange, Op::BeginRearrangedFont, Op::EndRearrangedFont, Op::BeginUseMatrix, Op::EndUseMatrix,
                Op::StartData,
            ];

            pub fn name(self) -> &'static str {
                match self { $(Op::$v => $n),* }
            }

            /// Whether this only works out values: it changes nothing but the operands, the
            /// dictionary stack, the numbers `rand` gives, and what dictionaries, arrays and strings
            /// hold. The ones that draw, read files, or change the graphics state, a `save` or
            /// anything else are not here.
            pub fn computes(self) -> bool {
                use Op::*;
                matches!(
                    self,
                    Pop | Exch | Dup | Copy | Index | Roll | Clear | Count | Mark | MarkBracket | CloseArray | DictBegin | DictEnd
                        | ClearToMark | CountToMark | Add | Sub | Mul | Div | Idiv | Mod | Neg | Abs | Sqrt | Sin | Cos | Atan | Exp | Ln
                        | Log | Round | Floor | Ceiling | Truncate | Cvi | Cvr | Rand | Srand | Rrand | Eq | Ne | Gt | Ge | Lt | Le | And
                        | Or | Xor | Not | Bitshift | Exec | If | IfElse | For | Repeat | Loop | Exit | Forall
                        | Stopped | Stop | Type | Cvx | Cvlit | Xcheck | Cvn | Cvs | Cvrs | Rcheck | Wcheck | NewArray | PackedArray
                        | Length | Get | Put | GetInterval | PutInterval | Aload | Astore | NewString | Search | AnchorSearch | NewDict
                        | MaxLength | Begin | End | Def | Load | Store | Known | Where | Undef | CurrentDict | CountDictStack
                        | SystemDict | UserDict | GlobalDict | SetPacking | CurrentPacking | SetGlobal | CurrentGlobal | Gcheck
                )
            }
        }
    };
}

ops! {
    // Stack.
    Pop = "pop", Exch = "exch", Dup = "dup", Copy = "copy", Index = "index", Roll = "roll", Clear = "clear", Count = "count",
    Mark = "mark", MarkBracket = "[", CloseArray = "]", DictBegin = "<<", DictEnd = ">>", ClearToMark = "cleartomark",
    CountToMark = "counttomark",
    // Arithmetic.
    Add = "add", Sub = "sub", Mul = "mul", Div = "div", Idiv = "idiv", Mod = "mod", Neg = "neg", Abs = "abs", Sqrt = "sqrt",
    Sin = "sin", Cos = "cos", Atan = "atan", Exp = "exp", Ln = "ln", Log = "log", Round = "round", Floor = "floor",
    Ceiling = "ceiling", Truncate = "truncate", Cvi = "cvi", Cvr = "cvr", Rand = "rand", Srand = "srand", Rrand = "rrand",
    // Relations and logic.
    Eq = "eq", Ne = "ne", Gt = "gt", Ge = "ge", Lt = "lt", Le = "le", And = "and", Or = "or", Xor = "xor", Not = "not",
    Bitshift = "bitshift",
    // Control.
    Exec = "exec", If = "if", IfElse = "ifelse", For = "for", Repeat = "repeat", Loop = "loop", Exit = "exit",
    Forall = "forall", Stopped = "stopped", Stop = "stop", Quit = "quit", CountExecStack = "countexecstack",
    // Types.
    Type = "type", Cvx = "cvx", Cvlit = "cvlit", Xcheck = "xcheck", Cvn = "cvn", Cvs = "cvs", Cvrs = "cvrs",
    ReadOnly = "readonly", ExecuteOnly = "executeonly", NoAccess = "noaccess", Rcheck = "rcheck", Wcheck = "wcheck",
    // Composites.
    NewArray = "array", PackedArray = "packedarray", SetPacking = "setpacking", CurrentPacking = "currentpacking",
    Length = "length", Get = "get", Put = "put", GetInterval = "getinterval", PutInterval = "putinterval",
    Aload = "aload", Astore = "astore", NewString = "string", Search = "search", AnchorSearch = "anchorsearch",
    // Dictionaries.
    NewDict = "dict", MaxLength = "maxlength", Begin = "begin", End = "end", Def = "def", Load = "load", Store = "store",
    Known = "known", Where = "where", Undef = "undef", CurrentDict = "currentdict", CountDictStack = "countdictstack",
    DictStack = "dictstack", SystemDict = "systemdict", UserDict = "userdict", GlobalDict = "globaldict", StatusDict = "statusdict",
    ErrorDict = "errordict", DollarError = "$error", InternalDict = "internaldict", Bind = "bind",
    // Virtual memory and the environment.
    Save = "save", Restore = "restore", SetGlobal = "setglobal", CurrentGlobal = "currentglobal", VmStatus = "vmstatus",
    RealTime = "realtime", UserTime = "usertime",
    Print = "print", EqPrint = "=", EqEqPrint = "==", Pstack = "pstack", Stack = "stack", Flush = "flush",
    // Graphics state.
    Gsave = "gsave", Grestore = "grestore", GrestoreAll = "grestoreall", InitGraphics = "initgraphics",
    GStateNew = "gstate", CurrentGState = "currentgstate", SetGState = "setgstate",
    SetLineWidth = "setlinewidth", CurrentLineWidth = "currentlinewidth", SetLineCap = "setlinecap",
    CurrentLineCap = "currentlinecap", SetLineJoin = "setlinejoin", CurrentLineJoin = "currentlinejoin",
    SetMiterLimit = "setmiterlimit", CurrentMiterLimit = "currentmiterlimit", SetDash = "setdash", CurrentDash = "currentdash",
    SetGray = "setgray", CurrentGray = "currentgray", SetRgbColor = "setrgbcolor", CurrentRgbColor = "currentrgbcolor",
    SetHsbColor = "sethsbcolor", SetCmykColor = "setcmykcolor", CurrentCmykColor = "currentcmykcolor",
    SetColorSpace = "setcolorspace", CurrentColorSpace = "currentcolorspace", SetColor = "setcolor", CurrentColor = "currentcolor",
    SetPattern = "setpattern", MakePattern = "makepattern", SetOverprint = "setoverprint", CurrentOverprint = "currentoverprint",
    SetTransfer = "settransfer", SetColorTransfer = "setcolortransfer", CurrentTransfer = "currenttransfer",
    CurrentColorTransfer = "currentcolortransfer",
    // Device settings without an effect on the art.
    SetFlat = "setflat", CurrentFlat = "currentflat", SetScreen = "setscreen", SetHalftone = "sethalftone",
    SetBlackGeneration = "setblackgeneration", SetUnderColorRemoval = "setundercolorremoval",
    SetColorRendering = "setcolorrendering", SetSmoothness = "setsmoothness",
    SetStrokeAdjust = "setstrokeadjust", CurrentStrokeAdjust = "currentstrokeadjust", SetPageDevice = "setpagedevice",
    CurrentPageDevice = "currentpagedevice", SetUserParams = "setuserparams", SetSystemParams = "setsystemparams",
    CurrentUserParams = "currentuserparams", CurrentSystemParams = "currentsystemparams",
    SetObjectFormat = "setobjectformat", ShowPage = "showpage", CopyPage = "copypage", ErasePage = "erasepage",
    CurrentScreen = "currentscreen", SetColorScreen = "setcolorscreen", CurrentHalftone = "currenthalftone",
    CurrentBlackGeneration = "currentblackgeneration", CurrentUnderColorRemoval = "currentundercolorremoval",
    SetCacheLimit = "setcachelimit", UCache = "ucache", SetUCacheParams = "setucacheparams", FindEncoding = "findencoding",
    // Coordinates.
    Matrix = "matrix", IdentMatrix = "identmatrix", DefaultMatrix = "defaultmatrix", CurrentMatrix = "currentmatrix",
    SetMatrix = "setmatrix", InitMatrix = "initmatrix", Concat = "concat", ConcatMatrix = "concatmatrix",
    Translate = "translate", Scale = "scale", Rotate = "rotate", Transform = "transform", ITransform = "itransform",
    DTransform = "dtransform", IDTransform = "idtransform", InvertMatrix = "invertmatrix",
    // Paths and painting.
    NewPath = "newpath", CurrentPoint = "currentpoint", MoveTo = "moveto", RMoveTo = "rmoveto", LineTo = "lineto",
    RLineTo = "rlineto", CurveTo = "curveto", RCurveTo = "rcurveto", Arc = "arc", Arcn = "arcn", Arct = "arct",
    Arcto = "arcto", ClosePath = "closepath", FlattenPath = "flattenpath", ReversePath = "reversepath",
    PathBBox = "pathbbox", ClipPath = "clippath", InitClip = "initclip", Clip = "clip", EoClip = "eoclip",
    RectClip = "rectclip", ClipSave = "clipsave", ClipRestore = "cliprestore", Fill = "fill", EoFill = "eofill",
    Stroke = "stroke", RectFill = "rectfill", RectStroke = "rectstroke", ShFill = "shfill",
    // Images.
    Image = "image", ImageMask = "imagemask", ColorImage = "colorimage",
    // Files.
    CurrentFile = "currentfile", Filter = "filter", ReadHexString = "readhexstring", ReadString = "readstring",
    ReadLine = "readline", FlushFile = "flushfile", CloseFile = "closefile", File = "file", Eexec = "eexec",
    // Fonts and type.
    FindFont = "findfont", ScaleFont = "scalefont", MakeFont = "makefont", SetFont = "setfont", SelectFont = "selectfont",
    CurrentFont = "currentfont", DefineFont = "definefont", UndefineFont = "undefinefont", FindResource = "findresource",
    DefineResource = "defineresource", UndefineResource = "undefineresource", ResourceStatus = "resourcestatus",
    ResourceForAll = "resourceforall", Show = "show", AShow = "ashow",
    WidthShow = "widthshow", AWidthShow = "awidthshow", XShow = "xshow", YShow = "yshow", XYShow = "xyshow",
    KShow = "kshow", CShow = "cshow", GlyphShow = "glyphshow", StringWidth = "stringwidth", CharPath = "charpath",
    SetCacheDevice = "setcachedevice", SetCharWidth = "setcharwidth", SetCacheDevice2 = "setcachedevice2", RootFont = "rootfont",
    // Forms, devices and files programs probe (no output device or file system here).
    ExecForm = "execform", NullDevice = "nulldevice", PdfMark = "pdfmark", Status = "status", Token = "token",
    BytesAvailable = "bytesavailable", ResetFile = "resetfile", Write = "write", WriteString = "writestring",
    WriteHexString = "writehexstring", Echo = "echo", StrokePath = "strokepath", PathForAll = "pathforall",
    // Queries and settings without an effect on the art.
    CurrentHsbColor = "currenthsbcolor", CurrentColorRendering = "currentcolorrendering",
    FindColorRendering = "findcolorrendering", CurrentColorScreen = "currentcolorscreen", CurrentSmoothness = "currentsmoothness",
    SetHalftonePhase = "sethalftonephase", CurrentHalftonePhase = "currenthalftonephase", SetDevParams = "setdevparams",
    CurrentDevParams = "currentdevparams", Gcheck = "gcheck", Scheck = "scheck", CurrentShared = "currentshared",
    SetShared = "setshared", ClearDictStack = "cleardictstack", ExecStack = "execstack", SetCacheParams = "setcacheparams",
    CurrentCacheParams = "currentcacheparams", CacheStatus = "cachestatus", UCacheStatus = "ucachestatus",
    SetVmThreshold = "setvmthreshold", VmReclaim = "vmreclaim", StartJob = "startjob", CurrentObjectFormat = "currentobjectformat",
    Read = "read", FilePosition = "fileposition",
    SetFilePosition = "setfileposition", DeleteFile = "deletefile", RenameFile = "renamefile", Run = "run",
    // CID-keyed fonts: `composefont`, and the operators of the CIDInit procedure set (CMaps and
    // `StartData`, which FontSetInit has too), which aren't in systemdict (see `Op::PROCSET`).
    ComposeFont = "composefont", BeginCMap = "begincmap", EndCMap = "endcmap", UseCMap = "usecmap",
    BeginCodeSpaceRange = "begincodespacerange", EndCodeSpaceRange = "endcodespacerange", UseFont = "usefont",
    BeginBfChar = "beginbfchar", EndBfChar = "endbfchar", BeginBfRange = "beginbfrange", EndBfRange = "endbfrange",
    BeginCidChar = "begincidchar", EndCidChar = "endcidchar", BeginCidRange = "begincidrange", EndCidRange = "endcidrange",
    BeginNotDefChar = "beginnotdefchar", EndNotDefChar = "endnotdefchar", BeginNotDefRange = "beginnotdefrange",
    EndNotDefRange = "endnotdefrange", BeginRearrangedFont = "beginrearrangedfont", EndRearrangedFont = "endrearrangedfont",
    BeginUseMatrix = "beginusematrix", EndUseMatrix = "endusematrix", StartData = "StartData",
    // User paths.
    UFill = "ufill", UEoFill = "ueofill", UStroke = "ustroke", UAppend = "uappend", UPath = "upath", SetBBox = "setbbox",
}
