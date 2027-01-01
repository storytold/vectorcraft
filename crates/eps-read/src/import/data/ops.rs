use super::filters::{Cost, Filter, Predictor, Stream, decode, decode_into, encoded_len, fax_settings, io};
use super::pixels::{ImageColors, Pixels, Plates, Samples, Spec, by_rows, by_samples, ink_amount, masked, source};
use super::{
    Affine, Color, ColorCounts, DictRef, ImageBlob, ImageObject, Inks, Interp, Key, Lexer, Node, NodeId, NodeKind, Obj, Op, OpacityMask, Paint,
    PsError, Rc, RefCell, Res, Shared, Space, Tones, find, matrix_of, paint_bytes, process, ps_err,
};
use crate::import::graphics::{Shown, spot_bytes};
use craft_geom::FillRule;
use kurbo::{Rect, Shape};
use vectorcraft_color::cms::PROCESS_PLATES;
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_doc::cmyk::reserved;
use vectorcraft_doc::separated::{MAX_NAME, Separated};
use vectorcraft_doc::source_icc::cmyk_source;

/// Most bytes one filter or image reads.
const MAX_DATA: usize = 1 << 28;

#[cfg(test)]
thread_local! {
    /// The most bytes one filter or image reads on this thread ([`MAX_DATA`] unless a test lowered it).
    static DATA_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_DATA) };
}

/// The most bytes one filter or image reads: [`MAX_DATA`].
#[cfg(not(test))]
pub(super) const fn max_data() -> usize {
    MAX_DATA
}

/// The most bytes one filter or image reads: [`DATA_LIMIT`] of this thread.
#[cfg(test)]
pub(crate) fn max_data() -> usize {
    DATA_LIMIT.get()
}

/// Runs `f` with [`max_data`] set to `limit` on this thread, and restores it afterwards.
#[cfg(test)]
pub(crate) fn with_data_limit<R>(limit: usize, f: impl FnOnce() -> R) -> R {
    struct Restore(usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            DATA_LIMIT.set(self.0);
        }
    }
    let _restore = Restore(DATA_LIMIT.replace(limit));
    f()
}

/// Decoded bytes the measuring of an image's data left out charges one operation for. A program's
/// budget grows by 64 operations for each byte of it, so the data of one image compressed up to
/// 1024 to 1 is measured within what its own compressed bytes add.
const MEASURED_PER_OP: usize = 16;

#[cfg(test)]
thread_local! {
    /// How many decoded bytes the measuring of images' data left out on this thread decoded.
    pub(crate) static MEASURED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// [`MEASURED`] of this thread.
#[cfg(test)]
pub(crate) fn measured() -> u64 {
    MEASURED.get()
}

#[cfg(test)]
thread_local! {
    /// The last split of interleaved image data on this thread (see [`last_split`]).
    pub(crate) static SPLIT: std::cell::Cell<Option<(usize, usize)>> = const { std::cell::Cell::new(None) };
}

/// The last split of an ImageType 3's interleaved data on this thread since the last call: how
/// many bytes the two images' samples took, and how many bytes the program had been counted for
/// while they were made.
#[cfg(test)]
pub(crate) fn last_split() -> Option<(usize, usize)> {
    SPLIT.take()
}

/// Most data sources one image may name (a DeviceN space has up to 32 components).
const MAX_SOURCES: usize = 32;
/// Most objects of a tint transform looked at to see what it acts on.
const MAX_TINT_TOKENS: usize = 1024;
/// How deep the procedures of such a transform may nest.
const MAX_TINT_DEPTH: usize = 16;

/// What [`Interp::plate_tint_is_local`] has seen of a tint transform.
struct TintWalk {
    /// How many more objects it may look at.
    left: usize,
    /// How many ink operands each probe starts with.
    inks: usize,
    /// It holds a procedure.
    nested: bool,
    /// It collects its tints in an array of its own.
    fresh_array: bool,
}

impl TintWalk {
    /// Keep copies small and run each branch at most once, where it is written.
    fn allows_op(&mut self, op: Op, index: usize, previous_int: Option<usize>, branches: usize) -> bool {
        use Op::*;
        match op {
            If => branches == 1,
            IfElse => branches == 2,
            _ if branches != 0 => false,
            Copy => previous_int.is_some_and(|n| n <= MAX_SOURCES),
            NewArray => {
                // The writer starts with `n array astore` to collect the tints.
                self.fresh_array = !self.nested && index == 1 && previous_int.is_some_and(|n| n <= self.inks);
                self.fresh_array
            }
            Astore => index == 2 && self.fresh_array,
            Get => self.fresh_array,
            Pop | Exch | Dup | Index | Roll | Clear | Count | Mark | ClearToMark | CountToMark | Add | Sub | Mul | Div | Idiv | Mod | Neg | Abs
            | Sqrt | Sin | Cos | Atan | Exp | Ln | Log | Round | Floor | Ceiling | Truncate | Cvi | Cvr | Eq | Ne | Gt | Ge | Lt | Le | And | Or
            | Xor | Not | Bitshift | Stop => true,
            _ => false,
        }
    }
}

/// The longest chain of filters over one pending file (real programs stack two or three).
const MAX_FILTER_CHAIN: usize = 64;
/// Operations one run of a filter counts as, whatever it reads: a decoder sets up its tables and
/// its buffers before the first byte.
const RUN_OPS: usize = 256;

/// Most pixels an image may have.
const MAX_PIXELS: usize = 1 << 26;
/// The bits a sample may have (`BitsPerComponent`).
const DEPTHS: [u8; 6] = [1, 2, 4, 8, 12, 16];

/// Why an image is missing.
pub(crate) const TOO_LARGE: &str = "images too large to read were left out";
/// The warning for an image whose pixels make no picture.
pub(crate) const IMAGE_UNREAD: &str = "an image that couldn't be read was left out";
/// Why an image is at a lower resolution than the file's.
pub(crate) const REDUCED: &str = "images of more than 67 million pixels were read at a lower resolution";

/// Why an image in several inks has none of its spot inks.
pub(crate) const LOST_INKS: &str = "images that mix spot inks came in as RGB where their inks couldn't be kept as plates";
/// Why a CMYK image has none of its ink amounts.
pub(crate) const LOST_CMYK: &str = "CMYK images came in as RGB where their ink amounts couldn't be kept";

/// Most distinct colours an image converts through a tint transform.
const MAX_TINTS: usize = 1 << 16;

/// What a source of image data gives.
#[derive(Clone)]
pub(super) enum Source {
    File(Rc<RefCell<Stream>>),
    Str(Vec<u8>),
    Proc(Obj),
}

impl Interp<'_> {
    #[allow(clippy::cognitive_complexity)] // One arm for each file operator, most of them a few lines.
    pub fn data_op(&mut self, op: Op) -> Res {
        use Op::*;
        match op {
            CurrentFile => {
                let stream = self.running.last().unwrap_or(&self.program_file).clone();
                self.push(Obj::File { stream, exec: false })?;
            }
            Filter => self.filter()?,
            ReadHexString | ReadString => {
                let s = self.pop_str()?;
                let Obj::File { stream: f, .. } = self.pop()? else { return ps_err("typecheck", "") };
                // Before the file is read, so an error leaves its data where it was.
                self.check_writable(&s)?;
                let n = s.len();
                let got = if op == ReadString { self.read(&f, n)? } else { self.read_hex(&f, n)? };
                self.fill(s, &got)?;
                self.push(Obj::Bool(got.len() == n))?;
            }
            ReadLine => {
                let s = self.pop_str()?;
                let Obj::File { stream: f, .. } = self.pop()? else { return ps_err("typecheck", "") };
                self.check_writable(&s)?;
                let (line, ended) = self.read_line(&f, s.len())?;
                self.fill(s, &line)?;
                self.push(Obj::Bool(ended))?;
            }
            FlushFile => {
                // An input file is read to its end: a filter over the program's data skips it
                // (metadata read with `flushfile`). The program's own file goes on being run.
                if let Obj::File { stream, .. } = self.pop()? {
                    self.materialize(&stream)?;
                }
            }
            CloseFile => {
                self.pop()?;
            }
            File => {
                self.pop()?;
                let name = self.pop()?;
                // The standard files take what programs print (and give nothing); there is no
                // file system to open others in.
                if !["%stdout", "%stderr", "%stdin", "%lineedit", "%statementedit"].iter().any(|f| name.is(f)) {
                    return ps_err("invalidfileaccess", "file");
                }
                self.alloc(std::mem::size_of::<Stream>())?;
                self.push(Obj::File { stream: Rc::new(RefCell::new(Stream::Buf { data: vec![], pos: 0, rgb: None })), exec: false })?;
            }
            Status => match self.pop()? {
                Obj::File { .. } => self.push(Obj::Bool(true))?,
                // A file name: there are no files.
                Obj::Str(_) => self.push(Obj::Bool(false))?,
                _ => return ps_err("typecheck", ""),
            },
            BytesAvailable => {
                let Obj::File { stream: f, .. } = self.pop()? else { return ps_err("typecheck", "") };
                self.materialize(&f)?;
                let n = match &*f.borrow() {
                    Stream::Current => self.lex.left(),
                    Stream::Buf { data, pos, .. } => data.len().saturating_sub(*pos),
                    Stream::Pending { .. } => 0,
                };
                self.push(Obj::Int(n as i64))?;
            }
            ResetFile => {
                // A decoded (reusable) stream reads again from its start.
                if let Obj::File { stream: f, .. } = self.pop()?
                    && let Stream::Buf { pos, .. } = &mut *f.borrow_mut()
                {
                    *pos = 0;
                }
            }
            Write | WriteString | WriteHexString => {
                self.pop()?;
                self.pop()?;
            }
            Read => {
                let Obj::File { stream: f, .. } = self.pop()? else { return ps_err("typecheck", "") };
                match self.read(&f, 1)?.first() {
                    Some(b) => {
                        self.push(Obj::Int(i64::from(*b)))?;
                        self.push(Obj::Bool(true))?;
                    }
                    None => self.push(Obj::Bool(false))?,
                }
            }
            FilePosition => {
                let Obj::File { stream: f, .. } = self.pop()? else { return ps_err("typecheck", "") };
                let Stream::Buf { pos, .. } = &*f.borrow() else { return ps_err("ioerror", "") };
                self.push(Obj::Int(*pos as i64))?;
            }
            SetFilePosition => {
                let at = self.pop_count()?;
                let Obj::File { stream: f, .. } = self.pop()? else { return ps_err("typecheck", "") };
                let Stream::Buf { data, pos, .. } = &mut *f.borrow_mut() else { return ps_err("ioerror", "") };
                *pos = at.min(data.len());
            }
            // There are no files to delete, rename or run.
            DeleteFile | Run => {
                self.pop_str()?;
                return ps_err("undefinedfilename", "");
            }
            RenameFile => {
                self.pop_str()?;
                self.pop_str()?;
                return ps_err("undefinedfilename", "");
            }
            Token => self.token()?,
            Eexec => self.eexec()?,
            Image | ImageMask | ColorImage => self.image(op)?,
            _ => self.text_op(op)?,
        }
        Ok(())
    }

    /// `token`: the next object read from a string (and the rest of it) or a file.
    fn token(&mut self) -> Res {
        match self.pop()? {
            Obj::Str(s) => {
                // The scanner reads the string in place. The borrow ends before `scanned`, which
                // can fail or charge the budget, and before the results are pushed.
                let read = {
                    let bytes = s.borrow();
                    let mut lex = Lexer::new(&bytes);
                    // The whitespace after the token is read with it.
                    lex.next().map(|o| {
                        let immediate = lex.immediate;
                        let rest = lex.data().len();
                        o.map(|o| (o, immediate, bytes.len() - rest, rest))
                    })
                };
                // The bytes gone through: up to the end when there is no token, or a broken one.
                self.spend_bytes(if let Ok(Some((_, _, used, _))) = &read { *used } else { s.len() })?;
                let Some((o, immediate, used, rest)) = read? else { return self.push(Obj::Bool(false)) };
                let o = self.scanned(o, immediate)?;
                self.push_interval(Obj::Str(s), used, rest)?;
                self.push(o)?;
            }
            Obj::File { stream: f, .. } => {
                let (o, immediate) = self.next_in(&f)?;
                let Some(o) = o else { return self.push(Obj::Bool(false)) };
                let o = self.scanned(o, immediate)?;
                self.push(o)?;
            }
            _ => return ps_err("typecheck", "token"),
        }
        // An executable name is given to the program here instead of being run.
        if let Some(Obj::Exec(name)) = self.stack.last().cloned() {
            self.count_name(&name)?;
        }
        self.push(Obj::Bool(true))
    }

    /// The next object in file `f` (`token`, and a file being run), read with the whitespace
    /// after it, and whether it has `//name`s in it.
    pub(in super::super) fn next_in(&mut self, f: &Rc<RefCell<Stream>>) -> Res<(Option<Obj>, bool)> {
        self.materialize(f)?;
        let (o, immediate, scanned) = match &mut *f.borrow_mut() {
            Stream::Current => {
                let left = self.lex.left();
                let o = self.lex.next();
                let scanned = if o.is_ok() { left.saturating_sub(self.lex.left()) } else { left };
                (o, self.lex.immediate, scanned)
            }
            Stream::Buf { data, pos, .. } => {
                let rest = data.get(*pos..).unwrap_or_default();
                let mut lex = Lexer::new(rest);
                let o = lex.next();
                // A broken token leaves the file where it was, after a scan of up to all the rest.
                let mut scanned = rest.len();
                if o.is_ok() {
                    scanned -= lex.data().len();
                    *pos += scanned;
                }
                (o, lex.immediate, scanned)
            }
            Stream::Pending { .. } => return Ok((None, false)),
        };
        self.spend_bytes(scanned)?;
        Ok((o?, immediate))
    }

    /// Up to `n` bytes of file `f`.
    pub(in super::super) fn read(&mut self, f: &Rc<RefCell<Stream>>, n: usize) -> Res<Vec<u8>> {
        self.materialize(f)?;
        Ok(match &mut *f.borrow_mut() {
            Stream::Current => {
                let k = n.min(self.lex.data_left());
                self.spend_bytes(k)?;
                self.lex.take(k)
            }
            Stream::Buf { data, pos, .. } => {
                let start = (*pos).min(data.len());
                let end = start.saturating_add(n).min(data.len());
                self.spend_bytes(end - start)?;
                *pos = end;
                data.get(start..end).unwrap_or_default().to_vec()
            }
            Stream::Pending { .. } => vec![],
        })
    }

    /// Run `scan` over the bytes left in file `f`, in one slice, and consume as many of them as
    /// it says it used, which count against the operation budget. A file still pending after
    /// `materialize` has no bytes left. `scan` can run again on more bytes ([`Lexer::read_data`]): one
    /// that used all it got is taken to go on.
    fn scan<T>(&mut self, f: &Rc<RefCell<Stream>>, mut scan: impl FnMut(&[u8]) -> (T, usize)) -> Res<T> {
        self.materialize(f)?;
        let (found, used) = match &mut *f.borrow_mut() {
            Stream::Current => {
                let (found, used) = self.lex.read_data(|data| {
                    let (found, used) = scan(data);
                    ((found, used), Some(used))
                });
                self.lex.advance(used);
                (found, used)
            }
            Stream::Buf { data, pos, .. } => {
                let start = (*pos).min(data.len());
                let (found, used) = scan(data.get(start..).unwrap_or_default());
                *pos = start.saturating_add(used).min(data.len());
                (found, used)
            }
            Stream::Pending { .. } => scan(&[]),
        };
        self.spend_bytes(used)?;
        Ok(found)
    }

    /// `readline` from `f` into a string of `n` bytes: the line, and whether it ended at a line
    /// ending or at the end of the data. The line ending is consumed and left out of the line.
    /// CR LF is one line ending (PLRM §3.8), and a lone CR leaves the byte after it unread. A
    /// line that fills the string leaves the bytes after it unread, a line ending included.
    pub(in super::super) fn read_line(&mut self, f: &Rc<RefCell<Stream>>, n: usize) -> Res<(Vec<u8>, bool)> {
        if n == 0 {
            return Ok((vec![], false));
        }
        self.scan(f, |data| {
            let room = data.get(..n).unwrap_or(data);
            match room.iter().position(|b| matches!(b, b'\n' | b'\r')) {
                Some(i) => {
                    let crlf = room.get(i) == Some(&b'\r') && data.get(i + 1) == Some(&b'\n');
                    ((room.get(..i).unwrap_or_default().to_vec(), true), i + 1 + usize::from(crlf))
                }
                None if room.len() == n => ((room.to_vec(), false), n),
                None => ((room.to_vec(), true), room.len()),
            }
        })
    }

    /// Up to `n` bytes read as hexadecimal digits from `f` (other characters skipped). The read
    /// stops at the digit that completes the `n`th byte and leaves what follows unread. A lone
    /// digit at the end of the data gives no byte.
    pub(in super::super) fn read_hex(&mut self, f: &Rc<RefCell<Stream>>, n: usize) -> Res<Vec<u8>> {
        if n == 0 {
            return Ok(vec![]);
        }
        self.scan(f, |data| {
            let mut out = Vec::with_capacity(n.min(data.len() / 2));
            let mut high: Option<u8> = None;
            let mut used = 0;
            for &b in data {
                if out.len() == n {
                    break;
                }
                used += 1;
                let Some(v) = char::from(b).to_digit(16) else { continue };
                match high.take() {
                    Some(h) => out.push(h << 4 | v as u8),
                    None => high = Some(v as u8),
                }
            }
            (out, used)
        })
    }

    /// Skip the whitespace and the `>` that end hexadecimal data in `f`, if a `>` is next: the
    /// rest is left unread.
    pub(in super::super) fn skip_hex_end(&mut self, f: &Rc<RefCell<Stream>>) -> Res {
        self.materialize(f)?;
        let blank = |b: &u8| b.is_ascii_whitespace() || *b == 0;
        let blanks = match &mut *f.borrow_mut() {
            Stream::Current => {
                let (n, ends) = self.lex.read_data(|rest| {
                    let n = rest.iter().take_while(|b| blank(b)).count();
                    ((n, rest.get(n) == Some(&b'>')), Some(n))
                });
                if ends {
                    self.lex.advance(n + 1);
                }
                n
            }
            Stream::Buf { data, pos, .. } => {
                let rest = data.get(*pos..).unwrap_or_default();
                let n = rest.iter().take_while(|b| blank(b)).count();
                if rest.get(n) == Some(&b'>') {
                    *pos += n + 1;
                }
                n
            }
            Stream::Pending { .. } => 0,
        };
        self.spend_bytes(blanks)
    }

    /// Read bytes `got` into string `s` and push the part of `s` they fill.
    fn fill(&mut self, s: Shared<u8>, got: &[u8]) -> Res {
        self.write_str(&s, 0, got)?;
        self.push_interval(Obj::Str(s), 0, got.len())
    }

    /// Count `n` decoded bytes against the memory budget, and the time to decode them.
    fn charge_decoded(&mut self, n: usize) -> Res {
        self.alloc(n)?;
        self.spend((n / 4096) as u64)
    }

    /// The result of running a filter, `decoded`, once the work it did is counted against the
    /// operation budget: what each run costs, and one operation for each 64 bytes of `cost`. That
    /// has all the bytes a run that failed had made by then: a program catches the error, so one
    /// that fails in a loop has to end too. A run past a limit ends the program, or leaves out an
    /// image whose data is then measured and charged for ([`MEASURED_PER_OP`]): one operation for
    /// each 512 bytes it made.
    fn charge_run<T>(&mut self, cost: Cost, decoded: Res<T>) -> Res<T> {
        let made = match &decoded {
            Ok(_) => 0, // `charge_decoded` counts them, against the memory budget too.
            Err(PsError::Limit(_)) => cost.made / 512,
            Err(_) => cost.made / 64,
        };
        self.spend((RUN_OPS + made + cost.searched / 64) as u64)?;
        decoded
    }

    /// `filter`: a file that decodes its source. Over the program's own data it decodes when
    /// first read (the data follows the operator that reads it); over other data, at once.
    fn filter(&mut self) -> Res {
        // The filter keeps its name and its delimiter: both are counted before they are copied.
        let name = self.pop()?;
        self.alloc(name.text_len())?;
        self.spend_bytes(name.text_len())?;
        let name = name.text().ok_or(PsError::Ps("typecheck", "filter".into()))?;
        let sub = if &*name == "SubFileDecode" {
            let eod = self.pop_str()?;
            self.alloc(eod.len())?;
            self.spend_bytes(eod.len())?;
            let eod = eod.to_vec();
            // The count bounds what the filter reads, not what it allocates: a stream of several
            // megabytes read through `currentfile N () /SubFileDecode filter` gives its length.
            let count = usize::try_from(self.pop_int()?).map_err(|_| PsError::Ps("rangecheck", "a count".into()))?;
            (count, eod)
        } else {
            (0, vec![])
        };
        let (mut predictor, mut params) = (None, None);
        if let Some(Obj::Dict(d)) = self.stack.last().cloned() {
            self.pop()?;
            predictor = Predictor::of(&d)?;
            params = Some(d);
        }
        let fax = if &*name == "CCITTFaxDecode" { Some(fax_settings(params.as_ref())?) } else { None };
        let spec_name = name.clone();
        let spec = Filter { name, sub, predictor, fax };
        let stream = match self.pop()? {
            Obj::File { stream: f, .. } => {
                // A filter over the program's own file or the file being run waits until it is
                // first read, and keeps which of them it reads, wherever the program runs by then.
                let running = self.running.last().is_some_and(|r| Rc::ptr_eq(r, &f));
                match &*f.borrow() {
                    Stream::Buf { data, pos, .. } if !running => self.alloc(data.len().saturating_sub(*pos))?,
                    _ => {}
                }
                let pending = match &*f.borrow() {
                    Stream::Current => Some((vec![], None)),
                    Stream::Buf { .. } if running => Some((vec![], Some(f.clone()))),
                    Stream::Pending { chain, from } => {
                        // Cloning the chain copies each filter's delimiter: bound and charge it.
                        if chain.len() >= MAX_FILTER_CHAIN {
                            return Err(PsError::Limit("too many filters over one file"));
                        }
                        let copied = chain.iter().map(|c| c.sub.1.len() + 1).sum::<usize>();
                        self.alloc(copied)?;
                        self.spend((copied / 256) as u64)?;
                        Some((chain.clone(), from.clone()))
                    }
                    Stream::Buf { .. } => None,
                };
                match pending {
                    Some((mut chain, from)) => {
                        // The new filter reads a pending one's data: it has none left of its own
                        // (`flushfile` on it skips nothing more).
                        if !chain.is_empty() {
                            *f.borrow_mut() = Stream::Buf { data: vec![], pos: 0, rgb: None };
                        }
                        chain.push(spec);
                        Stream::Pending { chain, from }
                    }
                    None => {
                        let mut b = f.borrow_mut();
                        let Stream::Buf { data, pos, .. } = &mut *b else { return io("filter") };
                        let mut cost = Cost::default();
                        let run = decode(&spec, data.get(*pos..).unwrap_or_default(), &mut cost);
                        let (out, used, rgb) = self.charge_run(cost, run)?;
                        self.charge_decoded(out.len())?;
                        *pos = pos.saturating_add(used);
                        Stream::Buf { data: out, pos: 0, rgb }
                    }
                }
            }
            Obj::Str(s) => {
                self.alloc(s.borrow().len())?;
                let mut cost = Cost::default();
                let run = decode(&spec, &s.borrow(), &mut cost);
                let (data, _, rgb) = self.charge_run(cost, run)?;
                self.charge_decoded(data.len())?;
                Stream::Buf { data, pos: 0, rgb }
            }
            p @ Obj::Array { .. } => {
                let raw = self.gather(&p, max_data())?;
                let mut cost = Cost::default();
                let run = decode(&spec, &raw, &mut cost);
                let (data, _, rgb) = self.charge_run(cost, run)?;
                self.charge_decoded(data.len())?;
                Stream::Buf { data, pos: 0, rgb }
            }
            _ => return ps_err("typecheck", "filter"),
        };
        // The file object itself, and the filter it may keep.
        self.alloc(std::mem::size_of::<Stream>() + std::mem::size_of::<Filter>())?;
        let stream = Rc::new(RefCell::new(stream));
        // A reusable stream reads its source when it is made: the data follows the operator.
        if &*spec_name == "ReusableStreamDecode" {
            self.materialize(&stream)?;
        }
        self.push(Obj::File { stream, exec: false })
    }

    /// The decoded data left in file `f`, without reading it (a shading's or function's data).
    pub(in super::super) fn peek_all(&mut self, f: &Rc<RefCell<Stream>>) -> Res<Vec<u8>> {
        self.materialize(f)?;
        Ok(match &*f.borrow() {
            Stream::Buf { data, pos, .. } => {
                let left = data.get(*pos..).unwrap_or_default();
                self.spend_bytes(left.len())?;
                left.to_vec()
            }
            _ => vec![],
        })
    }

    /// Decode the filters a file waits to run over the data the program reads, from where it is
    /// now in the file they were made over: a file being run, or the program's own file.
    pub(in super::super) fn materialize(&mut self, f: &Rc<RefCell<Stream>>) -> Res {
        let input = match &*f.borrow() {
            Stream::Pending { from: Some(r), .. } => match &*r.borrow() {
                Stream::Buf { data, pos, .. } => data.len().saturating_sub(*pos),
                _ => 0,
            },
            Stream::Pending { from: None, .. } => self.lex.data_left(),
            _ => return Ok(()),
        };
        // It reads the program's file, so a function doesn't do it for a value either.
        self.not_for_values()?;
        let r = self.decode_pending(f);
        // A decode that failed is over: the stream is empty from now on, and the work it did is
        // charged, so a program that catches the error can't have it run again and again.
        if r.is_err() && matches!(&*f.borrow(), Stream::Pending { .. }) {
            *f.borrow_mut() = Stream::Buf { data: vec![], pos: 0, rgb: None };
            self.spend_bytes(input)?;
        }
        r
    }

    fn decode_pending(&mut self, f: &Rc<RefCell<Stream>>) -> Res {
        let (chain, from) = match &*f.borrow() {
            Stream::Pending { chain, from } => (chain.clone(), from.clone()),
            _ => return Ok(()),
        };
        let mut buf: Option<(Vec<u8>, Option<u8>)> = None;
        for spec in &chain {
            let mut cost = Cost::default();
            buf = Some(match buf.take() {
                None => {
                    let (data, rgb) = match &from {
                        Some(r) => {
                            let mut b = r.borrow_mut();
                            let Stream::Buf { data, pos, .. } = &mut *b else { return io("filter") };
                            let run = decode(spec, data.get(*pos..).unwrap_or_default(), &mut cost);
                            let (out, used, rgb) = self.charge_run(cost, run)?;
                            *pos = pos.saturating_add(used);
                            (out, rgb)
                        }
                        None => {
                            let run = self.lex.read_data(|raw| {
                                cost = Cost::default();
                                let run = decode(spec, raw, &mut cost);
                                let end = data_end(cost.cut, run.as_ref().map(|(_, used, _)| *used));
                                (run, end)
                            });
                            let (out, used, rgb) = self.charge_run(cost, run)?;
                            self.lex.advance(used);
                            (out, rgb)
                        }
                    };
                    self.charge_decoded(data.len())?;
                    (data, rgb)
                }
                Some((prev, was)) => {
                    let run = decode(spec, &prev, &mut cost);
                    let (data, _, rgb) = self.charge_run(cost, run)?;
                    self.charge_decoded(data.len())?;
                    (data, rgb.or(was))
                }
            });
        }
        let (data, rgb) = buf.unwrap_or_default();
        *f.borrow_mut() = Stream::Buf { data, pos: 0, rgb };
        Ok(())
    }

    /// Skip the data an image left out (too large to read) would read from the program's own
    /// file, so the program doesn't go on to read that data as PostScript. The filters that find
    /// their own end without decompressing (`ASCIIHexDecode`, `ASCII85Decode`, `SubFileDecode`)
    /// read the file up to it, the way the image reading all its data would leave it; the
    /// filters over them, which would only decode what those pass, aren't run. When the first
    /// filter decompresses, it is run alone; when it can't hold what it decompresses, it measures
    /// its data instead. Unfiltered data is read past by its `n` bytes. A failure that read
    /// nothing leaves the data where it was; one after a filter read its data leaves the file
    /// past it, with nothing more to read. An error in a data procedure, its `stop`, `exit` or
    /// `quit`, or a limit it reaches other than the size of decoded data, is the image's, as it is
    /// when the data is read.
    fn skip_data(&mut self, sources: &[Source], n: usize) -> Res {
        // The files first: the image decodes their filters before it calls a procedure.
        for src in sources {
            if let Source::File(f) = src {
                self.skip_file(f, n);
            }
        }
        // A procedure (`{ currentfile buf readhexstring pop }`) reads the data itself: it is
        // called, and what it gives dropped, until it has given the image's `n` bytes or ends.
        // Several are called in turn, as when the data is read ([`Self::read_sources`]).
        let procs = sources.iter().filter_map(|src| if let Source::Proc(p) = src { Some((p, n)) } else { None });
        let mut procs: Vec<(&Obj, usize)> = procs.collect();
        while !procs.is_empty() {
            for (p, left) in &mut procs {
                *left = match self.call(p.clone()).and_then(|()| self.pop_str()).map(|s| s.len()) {
                    // What the procedure reads is too large to hold: the import goes on without
                    // the image, as for a file's data. Any other limit (nesting, memory,
                    // operations) ends the program.
                    Ok(0) | Err(PsError::Limit("decoded data is too large")) => 0,
                    Ok(len) => left.saturating_sub(len),
                    Err(e) => return Err(e),
                };
            }
            procs.retain(|(_, left)| *left > 0);
        }
        Ok(())
    }

    /// How many bytes are left in the file that waiting filters are over: `from`, or else the
    /// program's own file.
    fn left_in(&mut self, from: Option<&Rc<RefCell<Stream>>>) -> Option<usize> {
        let Some(from) = from else { return Some(self.lex.data_left()) };
        match &*from.borrow() {
            Stream::Buf { data, pos, .. } => Some(data.len().saturating_sub(*pos)),
            Stream::Current => Some(self.lex.data_left()),
            Stream::Pending { .. } => None,
        }
    }

    /// Put the filters `chain` over `from` back in file `f`, whose decode failed, so that its data
    /// can still be skipped. `before` is what [`Self::left_in`] gave before the decode. When a filter
    /// read its data before a later one failed, `from` is past that data: `f` stays empty then, as
    /// [`Self::materialize`] leaves it, and what follows the data isn't read as more of it.
    fn put_back(&mut self, f: &Rc<RefCell<Stream>>, chain: Vec<Filter>, from: Option<Rc<RefCell<Stream>>>, before: Option<usize>) {
        if self.left_in(from.as_ref()) == before {
            *f.borrow_mut() = Stream::Pending { chain, from };
        }
    }

    /// [`Self::skip_data`] for the data of file `f`.
    fn skip_file(&mut self, f: &Rc<RefCell<Stream>>, n: usize) {
        let (chain, from) = match &mut *f.borrow_mut() {
            Stream::Pending { chain, from } => (chain.clone(), from.clone()),
            // The data unfiltered: its `n` bytes are read past, as reading them would.
            Stream::Current => {
                let k = n.min(self.lex.data_left());
                self.lex.advance(k);
                return;
            }
            Stream::Buf { data, pos, .. } => {
                *pos = pos.saturating_add(n).min(data.len());
                return;
            }
        };
        let delimited = chain.iter().take_while(|c| matches!(&*c.name, "ASCIIHexDecode" | "ASCII85Decode" | "SubFileDecode")).count();
        let head = chain.get(..delimited.max(1)).unwrap_or_default().to_vec();
        *f.borrow_mut() = Stream::Pending { chain: head, from: from.clone() };
        let before = self.left_in(from.as_ref());
        if self.materialize(f).is_err() {
            // A filter that read its data before a later one failed has the file past that data,
            // where reading the image would leave it: the file is empty from there.
            if self.left_in(from.as_ref()) != before {
                *f.borrow_mut() = Stream::Buf { data: vec![], pos: 0, rgb: None };
                return;
            }
            // Decompressed data too large to hold: the first filter only measures it instead,
            // and the file is read past it. Data that can't be decoded at all leaves the file as
            // it was; the import goes on without the image either way.
            let Some(first) = chain.first() else { return };
            // Measuring decompresses the data, which is charged by the bytes decoded (one operation
            // per [`MEASURED_PER_OP`]) and stops at what the budget still pays for: data measured
            // again and again (a reusable stream reset in a loop) runs out of the budget after a
            // few passes instead of being decoded in full on every pass.
            let most = usize::try_from(self.ops_left().saturating_mul(MEASURED_PER_OP as u64)).unwrap_or(usize::MAX);
            let (used, decoded, _) = match &from {
                Some(r) => match &*r.borrow() {
                    Stream::Buf { data, pos, .. } => encoded_len(first, data.get(*pos..).unwrap_or_default(), most),
                    _ => (None, 0, false),
                },
                None => self.lex.read_data(|raw| {
                    let measured = encoded_len(first, raw, most);
                    let (used, _, cut) = measured;
                    let end = if cut { None } else { Some(used.unwrap_or(0)) };
                    (measured, end)
                }),
            };
            #[cfg(test)]
            MEASURED.set(MEASURED.get().saturating_add(decoded as u64));
            let paid = self.spend((decoded / MEASURED_PER_OP) as u64).is_ok();
            let Some(used) = used.filter(|_| paid) else {
                *f.borrow_mut() = Stream::Pending { chain, from };
                return;
            };
            match &from {
                Some(r) => {
                    if let Stream::Buf { pos, .. } = &mut *r.borrow_mut() {
                        *pos = pos.saturating_add(used);
                    }
                }
                None => self.lex.advance(used),
            }
        }
        *f.borrow_mut() = Stream::Buf { data: vec![], pos: 0, rgb: None };
    }

    /// The rows image `s` reads at `step` (rows of `row` bytes), when its one source is the
    /// program's data with Flate or LZW last among its filters (and no predictor): the filters
    /// before it are decoded as usual, and it decodes into the rows read alone, dropping the
    /// others as it goes. `None` (nothing read) for other data, or rows read that would still be
    /// more than the reader holds. `held` is the bytes counted for them, also when it fails.
    fn read_rows(&mut self, s: &Spec, row: usize, step: usize, held: &mut usize) -> Res<Option<Vec<u8>>> {
        let ([Source::File(f)], oh) = (s.sources.as_slice(), s.h.div_ceil(step)) else { return Ok(None) };
        let (chain, from) = match &*f.borrow() {
            Stream::Pending { chain, from } => (chain.clone(), from.clone()),
            _ => return Ok(None),
        };
        let Some((last, head)) = chain.split_last() else { return Ok(None) };
        if last.predictor.is_some() || !matches!(&*last.name, "FlateDecode" | "LZWDecode") {
            return Ok(None);
        }
        let Some(kept) = row.checked_mul(oh).filter(|k| *k <= max_data()) else { return Ok(None) };
        self.alloc(kept)?;
        *held = kept;
        // The compressed data: what the filters before the last one decode, or the file itself.
        let compressed = if head.is_empty() {
            None
        } else {
            *f.borrow_mut() = Stream::Pending { chain: head.to_vec(), from: from.clone() };
            let before = self.left_in(from.as_ref());
            if let Err(e) = self.materialize(f) {
                // Past a limit the image is left out and its data skipped; any other error is the program's.
                if matches!(e, PsError::Limit(_)) {
                    self.put_back(f, chain, from, before);
                }
                return Err(e);
            }
            match std::mem::replace(&mut *f.borrow_mut(), Stream::Buf { data: vec![], pos: 0, rgb: None }) {
                Stream::Buf { data, pos, .. } => Some(data.get(pos..).unwrap_or_default().to_vec()),
                _ => Some(vec![]),
            }
        };
        let mut rows = PickedRows { kept: Vec::with_capacity(kept), seen: 0, row, step, h: s.h };
        let used = match &compressed {
            Some(data) => decode_into(last, data, &mut |chunk| rows.add(chunk)),
            None => match &from {
                Some(r) => {
                    let b = r.borrow();
                    let Stream::Buf { data, pos, .. } = &*b else { return io("filter") };
                    let used = decode_into(last, data.get(*pos..).unwrap_or_default(), &mut |chunk| rows.add(chunk));
                    drop(b);
                    if let (Some(Ok(n)), Stream::Buf { pos, .. }) = (&used, &mut *r.borrow_mut()) {
                        *pos = pos.saturating_add(*n);
                    }
                    used
                }
                None => {
                    let used = self.lex.read_data(|raw| {
                        rows.start_again();
                        let used = decode_into(last, raw, &mut |chunk| rows.add(chunk));
                        let end = used.as_ref().map_or(Some(0), |used| data_end(false, used.as_ref().copied()));
                        (used, end)
                    });
                    if let Some(Ok(n)) = &used {
                        self.lex.advance(*n);
                    }
                    used
                }
            },
        };
        let Some(used) = used else { return Ok(None) };
        // What was decoded is charged whether or not the data decoded to its end.
        self.spend_bytes(rows.seen)?;
        used?;
        *f.borrow_mut() = Stream::Buf { data: vec![], pos: 0, rgb: None };
        self.pad(&mut rows.kept, kept);
        Ok(Some(rows.kept))
    }

    /// Leave out image `s` (too large to read), skipping its data: `None`, what it gives.
    fn leave_out<T>(&mut self, s: &Spec) -> Res<Option<T>> {
        self.out.warn(TOO_LARGE);
        self.out.leave_out();
        let n = if s.stencil.is_some() { 1 } else { s.space.n() };
        let per_source = if s.sources.len() > 1 { 1 } else { n };
        let bytes = (s.w.saturating_mul(per_source).saturating_mul(usize::from(s.bpc))).div_ceil(8).saturating_mul(s.h);
        self.skip_data(&s.sources, bytes)?;
        Ok(None)
    }

    /// The bytes a data procedure gives, called until it gives an empty string or `n` bytes.
    fn gather(&mut self, p: &Obj, n: usize) -> Res<Vec<u8>> {
        Ok(self.read_sources(&[Source::Proc(p.clone())], n, n)?.pop().unwrap_or_default())
    }

    /// `n` bytes of image data from `src` (zeros past its end).
    fn source_bytes(&mut self, src: &Source, n: usize) -> Res<Vec<u8>> {
        let mut v = self.read_sources(std::slice::from_ref(src), n, n)?.pop().unwrap_or_default();
        self.pad(&mut v, n);
        Ok(v)
    }

    /// [`Self::source_bytes`] in a buffer of the image reader's own, counted while it is held: the
    /// caller stops counting its `n` bytes when it is done with them. They don't count when the
    /// read fails.
    fn held_bytes(&mut self, src: &Source, n: usize) -> Res<Vec<u8>> {
        self.alloc(n)?;
        let read = self.source_bytes(src, n);
        if read.is_err() {
            self.unalloc(n);
        }
        read
    }

    /// Fill image data `v` up to `n` bytes with zeros, and note how many its source didn't have.
    fn pad(&mut self, v: &mut Vec<u8>, n: usize) {
        self.out.miss(n.saturating_sub(v.len()));
        v.resize(n, 0);
    }

    /// Up to `n` bytes from each of `sources`, read in turn as an image reads several data sources
    /// (PLRM 3rd ed., §4.10 "Images" and `image`/`colorimage` in chapter 8: the sources are read
    /// in turn, the same amount from each): each procedure called once a round (its string,
    /// whatever its length), each file and string giving `step` bytes a round, until each has
    /// given `n` bytes or ended. Procedures that read one file get their own rows that way.
    fn read_sources(&mut self, sources: &[Source], n: usize, step: usize) -> Res<Vec<Vec<u8>>> {
        let mut out: Vec<Vec<u8>> = vec![vec![]; sources.len()];
        let mut ended = vec![false; sources.len()];
        while out.iter().zip(&ended).any(|(o, e)| o.len() < n && !e) {
            for ((src, o), e) in sources.iter().zip(out.iter_mut()).zip(ended.iter_mut()) {
                if *e || o.len() >= n {
                    continue;
                }
                let want = step.min(n - o.len());
                // The bytes of this read's own copy of a procedure's string: counted while it
                // lives, released once it is appended (the string itself is the program's, and
                // stays counted as long as the program can hold it).
                let mut copied = 0;
                let chunk = match src {
                    Source::File(f) => self.read(f, want)?,
                    // A string gives its bytes over and over.
                    Source::Str(s) => {
                        let at = o.len() % s.len().max(1);
                        s.get(at..).unwrap_or_default().iter().chain(s.iter().cycle()).take(want).copied().collect()
                    }
                    Source::Proc(p) => {
                        self.call(p.clone())?;
                        let s = self.pop_str()?;
                        self.alloc(s.len())?;
                        self.spend_bytes(s.len())?;
                        copied = s.len();
                        s.to_vec()
                    }
                };
                *e = chunk.is_empty();
                o.extend_from_slice(chunk.get(..chunk.len().min(n - o.len())).unwrap_or_default());
                drop(chunk);
                self.unalloc(copied);
                // A procedure can stop a read after giving most of its data: the copying is
                // charged, so a loop of such reads runs out of the budget.
                self.spend_bytes(copied)?;
            }
        }
        Ok(out)
    }

    /// `file eexec`: an encrypted font program follows in `file`. It isn't run: it is skipped
    /// there, up to the `cleartomark` that ends it, and the font dictionary it would complete is
    /// defined as it is, with the glyphs the Type 1 font parser reads from it (see `type1`).
    fn eexec(&mut self) -> Res {
        let src = self.pop()?;
        let mut font = None;
        if let Some(Obj::Dict(d)) = self.stack.last().cloned() {
            let name = d.borrow().get(&Key::name("FontName")).cloned().unwrap_or(Obj::Null);
            if let Some(k) = self.key_of(&name)? {
                self.pop()?;
                if !self.fonts.borrow().contains_key(&k) {
                    self.keep_key(&name, &k)?;
                }
                self.fonts.borrow_mut().insert(k, Obj::Dict(d.clone()));
                font = Some(d);
            }
        }
        // `currentfile eexec`: the program's own file or the file being run. A string operand
        // skips in the file being read.
        let f = match src {
            Obj::File { stream, .. } => stream,
            _ => self.running.last().cloned().unwrap_or_else(|| Rc::new(RefCell::new(Stream::Current))),
        };
        self.materialize(&f)?;
        let missing = || PsError::Ps("ioerror", "eexec".into());
        // The encrypted part, for the font's glyphs (a font's, of a size that can be read).
        // Copied only when the font can still be kept (it is dropped otherwise).
        let room = font.is_some() && self.type1_room();
        let keep = |part: &[u8]| (room && part.len() <= super::super::type1::MAX_PROGRAM).then(|| part.to_vec());
        // The part of `rest` before `cleartomark`, and how much of `rest` the search for it read.
        let split = |rest: &[u8]| match find(rest, b"cleartomark") {
            Some(at) => (Some(keep(rest.get(..at).unwrap_or_default())), at),
            None => (None, rest.len()),
        };
        let (part, scanned) = match &mut *f.borrow_mut() {
            Stream::Buf { data, pos, .. } => {
                let (part, scanned) = split(data.get(*pos..).unwrap_or_default());
                if part.is_some() {
                    *pos += scanned;
                }
                (part, scanned)
            }
            _ => {
                let (part, scanned) = self.lex.read_data(|rest| {
                    let (part, scanned) = split(rest);
                    let end = part.is_some().then_some(scanned);
                    ((part, scanned), end)
                });
                if part.is_some() {
                    self.lex.advance(scanned);
                }
                (part, scanned)
            }
        };
        // Charged by its length (as `search` is), found or not, so `eexec` on a large reusable
        // file in a loop runs out of the budget.
        self.spend((scanned / 64) as u64)?;
        let encrypted = part.ok_or_else(missing)?;
        if let (Some(d), Some(part)) = (font, encrypted) {
            self.attach_type1(&d, &part)?;
        }
        self.push(Obj::Mark)
    }

    // ---------- images ----------

    fn image(&mut self, op: Op) -> Res {
        let mask = op == Op::ImageMask;
        let img = match self.stack.last() {
            Some(Obj::Dict(_)) if op != Op::ColorImage => {
                let d = self.pop_dict()?;
                let kind = d.borrow().get(&Key::name("ImageType")).and_then(Obj::as_num);
                if kind == Some(3.0) && !mask {
                    self.masked_image(&d)?
                } else {
                    let spec = self.image_dict(&d, mask)?;
                    self.decode_image(spec)?
                }
            }
            _ => {
                let spec = self.image_operands(op)?;
                self.decode_image(spec)?
            }
        };
        let Some(img) = img else { return Ok(()) };
        self.place_image(img)
    }

    /// ImageType 3: an image and the mask that says where it paints (where the mask's samples
    /// read below one half through its `Decode`, as an image mask paints its 0 bits), in separate
    /// sources (`InterleaveType` 3) or interleaved with the image's by row (2) or by sample (1).
    fn masked_image(&mut self, d: &DictRef) -> Res<Option<Pixels>> {
        let get = |k: &str| d.borrow().get(&Key::name(k)).cloned();
        let (Some(Obj::Dict(data)), Some(Obj::Dict(mask))) = (get("DataDict"), get("MaskDict")) else {
            return ps_err("typecheck", "ImageType 3");
        };
        let interleave = get("InterleaveType").and_then(|o| o.as_num()).unwrap_or(1.0);
        let mut image = self.image_dict(&data, false)?;
        let mut stencil = self.image_dict(&mask, false)?;
        (stencil.space, stencil.tones) = (Space::Gray, None);
        let n = image.space.n();
        // Interleaved data is read into this decoder's own buffers, split into the two images'
        // samples: the image's stop counting once they are read from there, the mask's once both
        // are decoded (the pixels still count).
        let mut charged = (0, 0);
        if interleave != 3.0 {
            let src = image.sources.first().cloned().ok_or(PsError::Ps("undefined", "DataSource".into()))?;
            let (pixels, samples) = if interleave == 2.0 {
                let (mrow, drow) = (stencil.row_bytes(1), image.row_bytes(n));
                charged = (mrow.saturating_mul(stencil.h), drow.saturating_mul(image.h));
                let total = charged.0.saturating_add(charged.1);
                if self.leave_out_interleaved(&image, &stencil, &src, charged.1, total)? {
                    return Ok(None);
                }
                let raw = self.held_bytes(&src, total)?;
                self.split(raw, charged, |raw| by_rows(raw, (mrow, stencil.h), (drow, image.h)))?
            } else {
                // Each sample: the mask's value, then the colour's, as many bits each.
                stencil.bpc = image.bpc;
                (stencil.w, stencil.h) = (image.w, image.h);
                let row = (image.w * (n + 1) * usize::from(image.bpc)).div_ceil(8);
                let total = row.saturating_mul(image.h);
                charged = (stencil.row_bytes(1).saturating_mul(image.h), image.row_bytes(n).saturating_mul(image.h));
                if self.leave_out_interleaved(&image, &stencil, &src, charged.1, total)? {
                    return Ok(None);
                }
                let raw = self.held_bytes(&src, total)?;
                self.split(raw, charged, |raw| by_samples(raw, image.w, image.h, n, image.bpc))?
            };
            stencil.sources = vec![Source::Str(pixels)];
            image.sources = vec![Source::Str(samples)];
        }
        let samples = self.read_image(image);
        self.unalloc(charged.1);
        let decoded = match samples {
            Ok(Some(samples)) => self.masked_pixels(samples, stencil).map(Some),
            // The mask's own data (`InterleaveType` 3) is skipped with the image's.
            Ok(None) => self.leave_out(&stencil),
            Err(e) => Err(e),
        };
        self.unalloc(charged.0);
        let Some((mut img, m)) = decoded? else { return Ok(None) };
        let Some(m) = m else { return Ok(Some(img)) };
        let (w, h, mw, mh) = (img.w as usize, img.h as usize, m.w as usize, m.h as usize);
        // The mask covers the image's area with its own samples.
        img.mask_reduced = Affine::scale_non_uniform(w as f64 / mw.max(1) as f64, h as f64 / mh.max(1) as f64) * m.reduced;
        img.mask_interpolate = m.interpolate;
        // The mask's pixels stop counting: the image keeps only what they make of its own, or the
        // alpha of a finer one. (A CMYK JPEG as the mask's data has ink amounts too.)
        let mask_bytes = m.bytes();
        // A finer mask keeps its own resolution, as an image's soft mask does in PDF import.
        if mw > w || mh > h {
            let alpha: Vec<u8> = m.rgba.iter().step_by(4).map(|v| if *v < 128 { 255 } else { 0 }).collect();
            self.unalloc(mask_bytes - alpha.len());
            img.fine_mask = Some((alpha, m.w, m.h));
            return Ok(Some(img));
        }
        for (i, px) in img.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (i % w, i / w);
            // The mask's pixel over this one (in 64 bits: rows times rows overflow 32).
            let at = (y as u64 * mh as u64 / h.max(1) as u64) * mw as u64 + x as u64 * mw as u64 / w.max(1) as u64;
            if usize::try_from(at * 4).ok().and_then(|i| m.rgba.get(i)).is_none_or(|v| *v >= 128)
                && let Some(a) = px.get_mut(3)
            {
                *a = 0;
            }
        }
        self.unalloc(mask_bytes);
        Ok(Some(img))
    }

    /// The pixels of an image whose `samples` are read, and those of its `mask`, unless that is too large to
    /// read. Nothing stays counted when one of them fails.
    fn masked_pixels(&mut self, samples: Samples, mask: Spec) -> Res<(Pixels, Option<Pixels>)> {
        // A procedure that gives the mask's data can paint other art before the image, whose functions are
        // those of the page then ([`Tones::for_images`]): its colors wait for that data, with both samples held.
        let waits = samples.image.tones.is_some() && mask.sources.iter().any(|source| matches!(source, Source::Proc(_)));
        if !waits {
            let image = self.image_pixels(samples)?;
            let mask = self.decode_image(mask).inspect_err(|_| self.unalloc(image.bytes()))?;
            return Ok((image, mask));
        }
        let mask = self.read_image(mask).inspect_err(|_| self.unalloc(samples.bytes))?;
        let image = self.image_pixels(samples).inspect_err(|_| self.unalloc(mask.as_ref().map_or(0, |mask| mask.bytes)))?;
        let mask = mask.map(|mask| self.image_pixels(mask)).transpose().inspect_err(|_| self.unalloc(image.bytes()))?;
        Ok((image, mask))
    }

    /// Whether `image`, whose data `src` interleaves with its mask's, is left out before any of it
    /// is read: the `total` bytes of its samples and the mask's (`stencil`) are more than the reader
    /// holds. Its data is skipped then. When its own `samples` alone are more, and it is within the
    /// pixel cap, the read stops with the limit instead, as [`Self::decode_image`] stops for an
    /// image without a mask. A bit depth no image has is refused here too, before its size counts.
    fn leave_out_interleaved(&mut self, image: &Spec, stencil: &Spec, src: &Source, samples: usize, total: usize) -> Res<bool> {
        if [image, stencil].iter().any(|s| !DEPTHS.contains(&s.bpc)) {
            return ps_err("rangecheck", "BitsPerComponent");
        }
        if total <= max_data() {
            return Ok(false);
        }
        if samples > max_data() && reduction(image.w, image.h) == 1 {
            return Err(PsError::Limit("decoded data is too large"));
        }
        self.out.warn(TOO_LARGE);
        self.out.leave_out();
        self.skip_data(std::slice::from_ref(src), total)?;
        Ok(true)
    }

    /// Split the interleaved data `raw`, already counted, into the mask's samples and the image's,
    /// which take up to `masks` and `samples` bytes. They are counted before they are made, and
    /// `raw` stops counting once it is split.
    fn split(&mut self, raw: Vec<u8>, (masks, samples): (usize, usize), by: impl FnOnce(&[u8]) -> (Vec<u8>, Vec<u8>)) -> Res<(Vec<u8>, Vec<u8>)> {
        self.alloc(masks.saturating_add(samples))?;
        let parts = by(&raw);
        #[cfg(test)]
        SPLIT.set(Some((parts.0.len() + parts.1.len(), self.allocated())));
        self.unalloc(raw.len());
        Ok(parts)
    }

    /// The dictionary form of `image` and `imagemask`.
    fn image_dict(&mut self, d: &DictRef, mask: bool) -> Res<Spec> {
        let get = |k: &str| d.borrow().get(&Key::name(k)).cloned();
        let num = |k: &str| get(k).and_then(|o| o.as_num());
        let kind = num("ImageType").unwrap_or(1.0);
        if kind != 1.0 && kind != 4.0 {
            return ps_err("rangecheck", "ImageType");
        }
        self.spend_numbers(d, if kind == 4.0 { &["Decode", "MaskColor"] } else { &["Decode"] })?;
        let size = |k: &str| num(k).filter(|v| *v >= 1.0 && *v <= 65_535.0).map(|v| v as usize).ok_or(PsError::Ps("rangecheck", k.to_string()));
        let (w, h) = (size("Width")?, size("Height")?);
        let bpc = if mask { 1 } else { num("BitsPerComponent").unwrap_or(8.0) as u8 };
        let matrix =
            get("ImageMatrix").and_then(|o| o.items().and_then(|i| matrix_of(&i.borrow()))).ok_or(PsError::Ps("typecheck", "ImageMatrix".into()))?;
        let decode: Vec<f64> = get("Decode").and_then(|o| o.items().map(|i| i.borrow().iter().filter_map(Obj::as_num).collect())).unwrap_or_default();
        let space = if mask { Space::Gray } else { (*self.g.space).clone() };
        let multi = get("MultipleDataSources").is_some_and(|o| matches!(o, Obj::Bool(true)));
        let sources = match (get("DataSource"), multi) {
            (None, _) => vec![],
            // An image has a data source for each of its components, so many more is no image: refused before any copy.
            (Some(Obj::Array { items, exec: false }), true) if items.len() > MAX_SOURCES => return ps_err("rangecheck", "DataSource"),
            (Some(Obj::Array { items, exec: false }), true) => {
                self.spend_bytes(items.borrow().iter().map(Obj::text_len).sum())?;
                items.borrow().iter().map(source).collect::<Res<Vec<_>>>()?
            }
            (Some(src), _) => {
                self.spend_bytes(src.text_len())?;
                vec![source(&src)?]
            }
        };
        let mask_color: Option<Vec<u32>> = (kind == 4.0)
            .then(|| {
                get("MaskColor").and_then(|o| o.items().map(|i| i.borrow().iter().filter_map(|v| v.as_num().map(|v| v.max(0.0) as u32)).collect()))
            })
            .flatten();
        // An image mask paints its 0 bits with Decode [0 1], its 1 bits with [1 0].
        let stencil = mask.then(|| decode.first().is_some_and(|v| *v > 0.5));
        let interpolate = get("Interpolate").and_then(|o| if let Obj::Bool(on) = o { Some(on) } else { None });
        let tones = if mask { None } else { self.image_tones() };
        Ok(Spec { w, h, bpc, space, decode, matrix, sources, mask_color, stencil, interpolate, tones })
    }

    /// The operand forms: `w h bpc matrix src image`, `w h polarity matrix src imagemask`, and
    /// `w h bpc matrix src… multi ncomp colorimage`.
    fn image_operands(&mut self, op: Op) -> Res<Spec> {
        let (n, multi) = if op == Op::ColorImage {
            let n = self.pop_count()?;
            (n, self.pop_bool()?)
        } else {
            (1, false)
        };
        let space = match n {
            1 => Space::Gray,
            3 => Space::Rgb,
            4 => Space::Cmyk,
            _ => return ps_err("rangecheck", "colorimage"),
        };
        let mut sources = vec![];
        for _ in 0..if multi { n } else { 1 } {
            let o = self.pop()?;
            self.spend_bytes(o.text_len())?;
            sources.push(source(&o)?);
        }
        sources.reverse();
        let matrix = self.pop_matrix()?;
        let (bpc, stencil) = if op == Op::ImageMask { (1, Some(self.pop_bool()?)) } else { (self.pop_int()?.clamp(1, 16) as u8, None) };
        let size = |v: i64| usize::try_from(v).ok().filter(|v| (1..=65_535).contains(v)).ok_or(PsError::Ps("rangecheck", "image".into()));
        let h = size(self.pop_int()?)?;
        let w = size(self.pop_int()?)?;
        let tones = if stencil.is_some() { None } else { self.image_tones() };
        Ok(Spec { w, h, bpc, space, decode: vec![], matrix, sources, mask_color: None, stencil, interpolate: None, tones })
    }

    /// Decode the filters image source `f` waits to run. `false` when that goes past a limit (the
    /// decoded data the reader holds, the program's memory or its operations) and the image is
    /// `reduced` (read at a lower resolution): a decode that fails leaves the file empty
    /// (`materialize`), but such an image is left out with its data to skip, so its filters are put
    /// back for that unless one of them has read the data ([`Self::put_back`]).
    fn decode_source(&mut self, f: &Rc<RefCell<Stream>>, reduced: bool) -> Res<bool> {
        let pending = match &*f.borrow() {
            Stream::Pending { chain, from } => Some((chain.clone(), from.clone())),
            _ => None,
        };
        let pending = pending.map(|(chain, from)| {
            let before = self.left_in(from.as_ref());
            (chain, from, before)
        });
        match self.materialize(f) {
            Ok(()) => Ok(true),
            Err(PsError::Limit(_)) if reduced => {
                if let Some((chain, from, before)) = pending {
                    self.put_back(f, chain, from, before);
                }
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    /// The image's pixels and any CMYK or DeviceN ink amounts, in rows from the first one read.
    /// The returned buffers still count against the program's memory limit.
    fn decode_image(&mut self, s: Spec) -> Res<Option<Pixels>> {
        let samples = self.read_image(s)?;
        samples.map(|samples| self.image_pixels(samples)).transpose()
    }

    /// The image's samples, read from its data sources: `None` when it is left out. They still count
    /// against the program's memory limit ([`Samples::bytes`]).
    fn read_image(&mut self, s: Spec) -> Res<Option<Samples>> {
        let mut held = 0;
        let samples = self.read_holding(s, &mut held);
        if !matches!(samples, Ok(Some(_))) {
            self.unalloc(held);
        }
        samples
    }

    /// [`Self::read_image`], with the bytes counted for the samples, also when it fails, in `held`.
    fn read_holding(&mut self, mut s: Spec, held: &mut usize) -> Res<Option<Samples>> {
        if !DEPTHS.contains(&s.bpc) {
            return ps_err("rangecheck", "BitsPerComponent");
        }
        // An image of more pixels than the cap is read at a lower resolution: every `step`th
        // sample of every `step`th row (the middle one of each `step` × `step` block).
        let step = reduction(s.w, s.h);
        let n = if s.stencil.is_some() { 1 } else { s.space.n() };
        let bpc = usize::from(s.bpc);
        // A reduced image compressed last with Flate or LZW keeps only the rows it reads, as they
        // are decoded: its whole data can be more than the reader holds.
        let streamed = match if step > 1 { self.read_rows(&s, (s.w * n * bpc).div_ceil(8), step, held) } else { Ok(None) } {
            Ok(rows) => rows,
            Err(PsError::Limit(_)) => return self.leave_out(&s),
            Err(e) => return Err(e),
        };
        if streamed.is_none() {
            self.unalloc(std::mem::take(held));
        }
        for src in s.sources.iter().filter(|_| streamed.is_none()) {
            // Decoded data past the cap: a reduced image is left out (its data skipped) rather
            // than failing the file, as an image too large to read at all is.
            if let Source::File(f) = src
                && !self.decode_source(f, step > 1)?
            {
                return self.leave_out(&s);
            }
        }
        let jpeg = s.sources.iter().find_map(|src| match src {
            Source::File(f) => match &*f.borrow() {
                Stream::Buf { rgb, .. } => *rgb,
                _ => None,
            },
            _ => None,
        });
        // A decoded JPEG has 8-bit samples. They are in the image's color space when that has as many
        // components as the JPEG has channels, and else in gray, RGB or CMYK, by the channels.
        let as_declared = jpeg.is_none_or(|channels| usize::from(channels) == n && !matches!(s.space, Space::Pattern(_)));
        let (n, bpc, space) = match jpeg {
            None => (n, bpc, s.space.clone()),
            Some(_) if as_declared => (n, 8, s.space.clone()),
            Some(3) => (3, 8, Space::Rgb),
            Some(4) => (4, 8, Space::Cmyk),
            Some(_) => (1, 8, Space::Gray),
        };
        let multi = s.sources.len() > 1;
        let row_bits = if multi { s.w * bpc } else { s.w * n * bpc };
        let row = row_bits.div_ceil(8);
        // Several sources are read in turn, a row at a time each (zeros past their ends).
        let sources = if multi { &s.sources[..] } else { s.sources.get(..1).ok_or(PsError::Ps("undefined", "DataSource".into()))? };
        if sources.len() > n {
            return ps_err("rangecheck", "DataSource");
        }
        // With only the rows read kept, row `i` of the plane is the `i`th row read.
        let rows_kept = streamed.is_some();
        // The sample planes (or the rows kept) are this decoder's own and live only while the
        // image is decoded: they stop counting once it is (the pixels made from them still
        // count). What the data source procedures allocate is the program's and stays counted.
        let planes = match streamed {
            Some(rows) => vec![rows],
            None => {
                // More samples than the reader holds: a reduced image is left out (its data
                // skipped), while one within the pixel cap whose samples are still too much data
                // (16-bit CMYK, say) stops the read with the limit, as before (#3568: such a plane
                // is refused).
                let Some(plane) = row.checked_mul(s.h).filter(|p| *p <= max_data()) else {
                    if step > 1 {
                        return self.leave_out(&s);
                    }
                    return Err(PsError::Limit("decoded data is too large"));
                };
                let plane_bytes = plane.saturating_mul(sources.len());
                self.alloc(plane_bytes)?;
                *held = plane_bytes;
                let mut planes = self.read_sources(sources, row * s.h, if multi { row } else { row * s.h })?;
                for p in &mut planes {
                    self.pad(p, row * s.h);
                }
                planes
            }
        };
        // Strings given as the data aren't needed any more.
        s.sources.clear();
        Ok(Some(Samples { image: s, planes, bytes: *held, rows_kept, row, n, bpc, space, as_declared }))
    }

    /// The pixels made of `samples`, which stop counting. The returned buffers still count.
    fn image_pixels(&mut self, samples: Samples) -> Res<Pixels> {
        let mut held = samples.bytes;
        let img = self.pixels_holding(samples, &mut held);
        self.unalloc(held);
        img
    }

    /// [`Self::image_pixels`], with the bytes counted for buffers that are dropped when it returns,
    /// also when it fails, in `held`.
    fn pixels_holding(&mut self, samples: Samples, held: &mut usize) -> Res<Pixels> {
        let Samples { image: mut s, planes, bytes, rows_kept, row, n, bpc, space, as_declared } = samples;
        let step = reduction(s.w, s.h);
        let (ow, oh) = (s.w.div_ceil(step), s.h.div_ceil(step));
        // An image mask comes in as a grayscale image of what it paints (black, the rest white).
        // The art it becomes counts the memory of its copy of the paint, when it becomes any.
        let paint = s.stencil.map(|_| self.g.paint.clone());
        self.spend_bytes(paint.as_ref().map_or(0, paint_bytes))?;
        let px_bytes = if paint.is_some() { 1 } else { 4 };
        self.alloc(ow * oh * px_bytes)?;
        *held += ow * oh * px_bytes;
        if step > 1 {
            self.out.warn(REDUCED);
        }
        let sample = |plane: &[u8], y: usize, i: usize| -> u32 {
            let bit = y * row * 8 + i * bpc;
            let byte = bit / 8;
            match bpc {
                8 => u32::from(plane.get(byte).copied().unwrap_or(0)),
                16 => u32::from(plane.get(byte).copied().unwrap_or(0)) << 8 | u32::from(plane.get(byte + 1).copied().unwrap_or(0)),
                12 => {
                    let v = u32::from(plane.get(byte).copied().unwrap_or(0)) << 8 | u32::from(plane.get(byte + 1).copied().unwrap_or(0));
                    if bit.is_multiple_of(8) { v >> 4 } else { v & 0xfff }
                }
                _ => (u32::from(plane.get(byte).copied().unwrap_or(0)) >> (8 - bpc - bit % 8)) & ((1 << bpc) - 1),
            }
        };
        // All of the image's data is read: what its procedures painted comes before the image.
        let tones = s.tones.take().filter(Tones::for_images);
        // The Decode array is for the components of the image's color space.
        let mut colors = ImageColors::new(space, bpc, as_declared.then_some(s.decode.as_slice()), tones);
        if s.stencil.is_none() {
            self.keep_inks(&mut colors, (ow, oh), held)?;
        }
        let mut rgba = Vec::with_capacity(ow * oh * px_bytes);
        let mut raw = vec![0u32; n];
        for y in (0..oh).map(|y| if rows_kept { y } else { picked(y, step, s.h) }) {
            for x in (0..ow).map(|x| picked(x, step, s.w)) {
                for (c, slot) in raw.iter_mut().enumerate() {
                    *slot = match planes.as_slice() {
                        [one] => sample(one, y, x * n + c),
                        many => many.get(c).map_or(0, |p| sample(p, y, x)),
                    };
                }
                if let Some(paint_ones) = s.stencil {
                    let on = (raw.first().copied().unwrap_or(0) == 1) == paint_ones;
                    rgba.push(if on { 0 } else { 255 });
                    continue;
                }
                let masked = s.mask_color.as_ref().is_some_and(|m| masked(m, &raw));
                let [r, g, b] = self.shown_pixel(&mut colors, &raw, held)?;
                rgba.extend([r, g, b, if masked { 0 } else { 255 }]);
            }
        }
        self.warn_of_lost_inks(&colors.space, &colors.plates);
        let ink = if colors.one_ink { Some(self.paint_of(&colors.space, &[1.0])?) } else { None };
        let ImageColors { space, inks, plates, .. } = colors;
        // The pixels are the image's from here: they still count.
        *held = bytes;
        // The reduced samples cover the image's area: image space scaled to them.
        let reduced = Affine::scale_non_uniform(ow as f64 / s.w as f64, oh as f64 / s.h as f64);
        let (matrix, interpolate) = (reduced * s.matrix, s.interpolate);
        Ok(Pixels {
            w: ow as u32,
            h: oh as u32,
            rgba,
            inks,
            plates,
            ink,
            mode: space.mode(),
            paint,
            matrix,
            reduced,
            mask_reduced: reduced,
            fine_mask: None,
            interpolate,
            mask_interpolate: interpolate,
        })
    }

    /// Make room in `colors` for the ink amounts of an image of `w` × `h` pixels in CMYK or in a DeviceN
    /// space over it ([`Self::plates_of`]), counted in `held`.
    fn keep_inks(&mut self, colors: &mut ImageColors, (w, h): (usize, usize), held: &mut usize) -> Res {
        if matches!(*colors.space, Space::Cmyk) {
            let bytes = w * h * 4;
            if self.alloc(bytes).is_ok() {
                *held += bytes;
                colors.inks = Some(Vec::with_capacity(bytes));
            } else {
                self.out.warn(LOST_CMYK);
            }
        }
        colors.plates = self.plates_of(&colors.space, w as u32, h as u32)?;
        *held += colors.plates.as_ref().map_or(0, Plates::bytes);
        Ok(())
    }

    /// What a pixel whose samples are `raw` shows, in RGB. Its ink amounts join those `colors` keeps.
    /// Plates that the colors don't agree with are dropped, and no longer counted in `held`.
    fn shown_pixel(&mut self, colors: &mut ImageColors, raw: &[u32], held: &mut usize) -> Res<[u8; 3]> {
        if colors.as_stored && colors.tones.is_none() {
            return Ok(match *raw {
                [r, g, b] => [r as u8, g as u8, b as u8],
                _ => [raw.first().copied().unwrap_or(0) as u8; 3],
            });
        }
        let known = colors.shown.get(raw).copied();
        if let Some(shown) = known.filter(|_| !colors.keeps_amounts()) {
            return Ok(shown);
        }
        colors.read(raw)?;
        if let Some(tones) = &mut colors.tones {
            self.tone(tones, &colors.space, &mut colors.comps);
        }
        colors.add_amounts();
        if let Some(shown) = known {
            return Ok(shown);
        }
        let shown = if colors.one_ink {
            [255 - ink_amount(colors.comps.first().copied().unwrap_or(0.0)); 3]
        } else if colors.as_stored {
            // The functions give numbers of the space the samples are in, which aren't converted either.
            colors.as_sample()
        } else {
            let color = self.sample_color(&colors.space, &colors.comps)?;
            *held -= self.drop_unmixed(&mut colors.plates, color, &colors.comps);
            shown_sample(color, colors.inks.is_some())
        };
        if colors.shown.len() < MAX_TINTS {
            colors.shown.insert(raw.to_vec(), shown);
        }
        Ok(shown)
    }

    /// One pixel's color in `space`.
    fn sample_color(&mut self, space: &Space, comps: &[f64]) -> Res<Color> {
        let color = match space {
            Space::Gray | Space::Rgb | Space::Cmyk => process(space, comps),
            _ => match self.paint_of(space, comps)? {
                Paint::Solid { color, .. } => Some(color),
                _ => None,
            },
        };
        Ok(color.unwrap_or(Color::BLACK))
    }

    /// Plates for the ink amounts of a `w` × `h` image in `space`, still empty but counted (a byte
    /// per ink a pixel). Two or more inks over CMYK each get the color of their full-tint probe.
    /// Returns `None` for other spaces, plates that do not fit, or transforms that cannot be
    /// probed or give colors that disagree with the inks.
    fn plates_of(&mut self, space: &Space, w: u32, h: u32) -> Res<Option<Plates>> {
        let Space::Inks { names, alt, tint } = space else { return Ok(None) };
        let plate = |name: &str| !name.is_empty() && name.len() <= MAX_NAME && !["All", "None", REGISTRATION].contains(&name);
        if !matches!(**alt, Space::Cmyk)
            || names.len() < 2
            || !names.iter().enumerate().all(|(i, name)| plate(name) && !names.iter().take(i).any(|prior| prior == name))
            || !Separated::fits(w, h, names.len())
        {
            return Ok(None);
        }
        let mut walk = TintWalk { left: MAX_TINT_TOKENS, inks: names.len(), nested: false, fresh_array: false };
        if !matches!(tint, Obj::Array { exec: true, .. }) || !self.plate_tint_is_local(tint, 0, &mut walk, 0, None, 0)? {
            return Ok(None);
        }
        let before = std::mem::take(&mut self.stack);
        let fault = self.fault.take();
        let allocated = self.used().0;
        let equivalents = self.equivalents_of(names, alt, tint);
        self.stack = before;
        self.fault = fault;
        // Return the charges for local probe arrays and copies after dropping the probe stack.
        self.unalloc(self.used().0.saturating_sub(allocated));
        let Some(equivalents) = equivalents? else { return Ok(None) };
        let pixels = w as usize * h as usize;
        let bytes = pixels * names.len();
        if self.alloc(bytes).is_err() {
            return Ok(None);
        }
        let Ok(amounts) = reserved(bytes) else {
            self.unalloc(bytes);
            return Ok(None);
        };
        Ok(Some(Plates { names: names.to_vec(), equivalents, amounts, pixels }))
    }

    /// Check that a probe uses only its own operands and runs each object at most once.
    /// Array access is confined to transforms with no nested procedures.
    fn plate_tint_is_local(
        &mut self,
        obj: &Obj,
        depth: usize,
        walk: &mut TintWalk,
        index: usize,
        previous_int: Option<usize>,
        branches: usize,
    ) -> Res<bool> {
        if depth > MAX_TINT_DEPTH || walk.left == 0 {
            return Ok(false);
        }
        walk.left -= 1;
        self.spend(1)?;
        let op = match obj {
            Obj::Int(_) | Obj::Real(_) | Obj::Bool(_) => return Ok(branches == 0),
            Obj::Array { items, exec: true } => {
                walk.nested |= depth != 0;
                if (walk.nested && walk.fresh_array) || items.len() > walk.left {
                    return Ok(false);
                }
                let mut previous_int = None;
                let mut branches = 0;
                for (index, item) in items.borrow().iter().enumerate() {
                    if !self.plate_tint_is_local(item, depth + 1, walk, index, previous_int, branches)? {
                        return Ok(false);
                    }
                    previous_int = match item {
                        Obj::Int(n) => usize::try_from(*n).ok(),
                        _ => None,
                    };
                    branches = if matches!(item, Obj::Array { exec: true, .. }) { branches + 1 } else { 0 };
                }
                return Ok(branches == 0);
            }
            Obj::Op(op) => *op,
            Obj::Exec(name) => match self.plate_tint_builtin(name)? {
                Some(Obj::Op(op)) if op.name() == name.as_ref() => op,
                Some(Obj::Bool(v)) => return Ok(branches == 0 && name.as_ref() == if v { "true" } else { "false" }),
                _ => return Ok(false),
            },
            _ => return Ok(false),
        };
        Ok(walk.allows_op(op, index, previous_int, branches))
    }

    /// Resolve a name only if it comes from systemdict, charging for the dictionary search.
    fn plate_tint_builtin(&mut self, name: &Rc<str>) -> Res<Option<Obj>> {
        let n = self.dicts.len();
        self.spend((n / 16 + n.saturating_mul(name.len() / 256)) as u64)?;
        let key = Key::Name(name.clone());
        Ok(self
            .dicts
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, d)| d.borrow().get(&key).map(|v| (i, v.clone())))
            .and_then(|(i, v)| (i == 0).then_some(v)))
    }

    /// The CMYK the tint transform gives each of `names` alone at 100%, or `None` when a probe
    /// fails or disagrees with an ink's color. The caller restores the stack, even on error.
    fn equivalents_of(&mut self, names: &[Rc<str>], alt: &Space, tint: &Obj) -> Res<Option<Vec<[f32; 4]>>> {
        let mut equivalents = Vec::with_capacity(names.len());
        let mut alone = vec![0.0; names.len()];
        for (i, name) in names.iter().enumerate() {
            let Some(slot) = alone.get_mut(i) else { return Ok(None) };
            *slot = 1.0;
            let color = match self.tint_color(alt, tint, &alone) {
                Ok(color) => color,
                Err(PsError::Quit) => return Err(PsError::Quit),
                Err(PsError::Limit(_)) => {
                    // An allocation refusal leaves room for other work. Overspent operations stay counted.
                    self.spend(0)?;
                    return Ok(None);
                }
                Err(_) => return Ok(None),
            };
            alone.fill(0.0);
            let Color::Cmyk { c, m, y, k } = color else { return Ok(None) };
            let shown = [c, m, y, k];
            let same = |own: [f32; 4]| shown.iter().zip(own).all(|(a, b)| (a - b).abs() <= 0.5 / 255.0);
            if let Some(plate) = PROCESS_PLATES.iter().position(|p| **p == **name) {
                let own = std::array::from_fn(|i| if i == plate { 1.0 } else { 0.0 });
                if !same(own) {
                    return Ok(None);
                }
                equivalents.push(own);
                continue;
            }
            if let Some(Color::Cmyk { c, m, y, k }) = self.spot_color(name)
                && !same([c, m, y, k])
            {
                return Ok(None);
            }
            equivalents.push(shown);
        }
        Ok(Some(equivalents))
    }

    /// Warn when an image in `space`, of a spot ink and other inks, has no `plates` to keep them.
    fn warn_of_lost_inks(&mut self, space: &Space, plates: &Option<Plates>) {
        let spot = |name: &Rc<str>| **name != *"None" && !PROCESS_PLATES.contains(&&**name);
        if plates.is_none() && matches!(space, Space::Inks { names, .. } if names.len() > 1 && names.iter().any(spot)) {
            self.out.warn(LOST_INKS);
        }
    }

    /// Drop `plates` when the transform's color at `comps` disagrees with the stored amounts.
    /// Returns the freed byte count.
    fn drop_unmixed(&mut self, plates: &mut Option<Plates>, color: Color, comps: &[f64]) -> usize {
        let bytes = plates.take_if(|p| !p.mixed_in(color, comps)).map_or(0, |p| p.bytes());
        self.unalloc(bytes);
        bytes
    }

    /// Make an image from the plates and register its spot swatches if it succeeds.
    fn plate_image(&mut self, plates: Plates, w: u32, h: u32) -> Option<ImageBlob> {
        let bytes = plates.bytes();
        let blob = self.alloc(bytes).ok().and_then(|()| {
            let spots: Vec<_> =
                plates.names.iter().cloned().zip(plates.equivalents.iter().copied()).filter(|(name, _)| !PROCESS_PLATES.contains(&&**name)).collect();
            let blob = plates.into_image(w, h);
            self.unalloc(bytes);
            let blob = blob?;
            let new: Vec<_> = spots.into_iter().filter(|(name, _)| self.spot_color(name).is_none()).collect();
            // Without room to list its inks, the image keeps no plates.
            self.alloc(new.iter().map(|(name, _)| spot_bytes(name)).sum()).ok()?;
            for (name, [c, m, y, k]) in new {
                self.list_spot(&name, Color::cmyk(c, m, y, k));
            }
            Some(blob)
        });
        if blob.is_none() {
            self.unalloc(bytes);
            self.out.warn(LOST_INKS);
        }
        blob
    }

    /// The `w` × `h` CMYK image of the ink amounts `inks`. When it can't be made, the amounts no longer count
    /// and a warning says that the image loses its inks. It has the RGB of its pixels alone then, so the color
    /// settings that gave it are noted, as [`shown_sample`] does for an image that keeps no inks.
    fn cmyk_image(&mut self, inks: Vec<u8>, w: u32, h: u32) -> Option<ImageBlob> {
        let bytes = inks.len();
        let blob = Inks::new(w, h, inks).and_then(|i| i.into_cmyk_tiff(None, None));
        if blob.is_none() {
            self.unalloc(bytes);
            self.out.warn(LOST_CMYK);
            cmyk_source(None);
        }
        blob
    }

    /// Place decoded pixels in user space (its unit square through the image matrix).
    fn place_image(&mut self, mut img: Pixels) -> Res {
        let m = img.matrix;
        // The ink None paints nothing (PLRM 3rd ed., §4.8.4).
        let paints = !self.g.null && !matches!(img.ink, Some(Paint::None));
        let xf = (paints && m.determinant().abs() >= 1e-12).then(|| self.xf() * m.inverse());
        let Some(xf) = xf.filter(|xf| xf.as_coeffs().iter().all(|v| v.is_finite()) && xf.determinant().abs() >= 1e-12) else {
            let mask_bytes = img.fine_mask.as_ref().map_or(0, |(alpha, _, _)| alpha.len());
            self.unalloc(img.bytes() + mask_bytes);
            return Ok(());
        };
        let (shows, colors) = (img.shows(), img.colors());
        let square = Rect::new(0.0, 0.0, f64::from(img.w), f64::from(img.h));
        // A clip can leave the clear pixels alone, and then the image paints nothing.
        let shown = xf * if self.awaits_first_art() { img.shown() } else { square }.to_path(0.1);
        // An image mask is noted where it paints, below.
        if shows && img.paint.is_none() {
            self.note_image(Shown::Fill(&shown, FillRule::NonZero))?;
        }
        // A coarse image is drawn with hard pixels, and so is its mask, each by its own samples
        // and `Interpolate`. A file VectorCraft wrote says `Interpolate false` for its pixelated
        // images, whatever their size, and nothing for the others.
        let (drawn, own) = (self.out.cell * xf, self.own_writer);
        let mut hard = |interpolate: Option<bool>, samples: Affine| match interpolate {
            Some(true) => false,
            Some(false) if own => true,
            None if own => false,
            _ => {
                self.out.measure(xf * samples);
                coarse(drawn * samples)
            }
        };
        let (pixelated, mask_pixelated) = (hard(img.interpolate, img.reduced), hard(img.mask_interpolate, img.mask_reduced));
        // An image keeps its transparent pixels in itself, unless it has no room for them (CMYK, plates
        // and the gray of one ink) or they are drawn otherwise than its colors: then they are its opacity
        // mask, as a mask finer than the image is.
        let apart = img.inks.is_some() || img.plates.is_some() || img.ink.is_some() || pixelated != mask_pixelated;
        let alpha = img.fine_mask.take().or_else(|| apart.then(|| (alpha_of(&img.rgba), img.w, img.h)));
        let mask = alpha.and_then(|(alpha, w, h)| {
            let grid = Affine::scale_non_uniform(f64::from(img.w) / f64::from(w), f64::from(img.h) / f64::from(h));
            self.alpha_mask(&alpha, w, h, xf * grid, mask_pixelated)
        });
        // CMYK samples keep their ink amounts as a CMYK TIFF, as the PDF importer keeps an 8- or
        // 16-bit CMYK image's samples.
        if let Some(blob) = img.inks.and_then(|inks| self.cmyk_image(inks, img.w, img.h)) {
            let image = self.image_node(blob, img.w, img.h, xf, pixelated);
            return self.add_image(image, mask, colors);
        }
        // Samples in a DeviceN space keep a plate per ink, as in PDF import, and its spot inks are
        // swatches.
        if let Some(blob) = img.plates.and_then(|plates| self.plate_image(plates, img.w, img.h)) {
            let image = self.image_node(blob, img.w, img.h, xf, pixelated);
            return self.add_image(image, mask, colors);
        }
        // Tints of one ink are a grayscale image colorized by the ink, as in PDF import: the color and
        // the swatch of a spot ink stay, and the pixels without ink are paper.
        if let Some(ink) = img.ink {
            let Some(png) = gray_png(img.w, img.h, img.rgba.iter().step_by(4).copied().collect()) else {
                self.out.warn(IMAGE_UNREAD);
                return Ok(());
            };
            let image = self.image_node(ImageBlob::new("image/png", png), img.w, img.h, xf, pixelated);
            return self.add_colorized_image(image.with_mask(mask.map(Box::new)), ink, true, colors);
        }
        if let Some(paint) = img.paint {
            // What it paints with a gradient or a pattern is its area, seen through the mask: all of
            // it needs no opacity mask, none of it leaves no object. An empty pattern paints nothing.
            let solid = matches!(paint, Paint::Solid { .. });
            if paint.is_none() && self.g.mesh.is_none() {
                return Ok(());
            }
            let area = xf * square.to_path(0.1);
            if !solid && img.rgba.iter().all(|v| *v == 0) {
                return self.fill_area(paint, area, None);
            }
            if !solid && !shows {
                return Ok(());
            }
            let Some(png) = gray_png(img.w, img.h, img.rgba) else {
                self.out.warn(IMAGE_UNREAD);
                return Ok(());
            };
            // A mask painted in a solid color is colorized by it, as the `.ai` reader opens one and
            // the PDF reader opens a stencil mask: Fill and Recolor Artwork reach the color and a
            // spot color keeps its ink. The opacity mask of another paint is the same image in
            // white, so both show the same pixels.
            if !solid {
                let mut art = self.image_node(ImageBlob::new("image/png", png), img.w, img.h, xf, pixelated);
                art.id = self.out.doc.alloc_id();
                art.extras_mut().colorize = Some(Box::new(Paint::solid(Color::WHITE)));
                return self.fill_area(paint, area, Some((OpacityMask::new(art, true), shown)));
            }
            if shows {
                self.note_art(Shown::Fill(&shown, FillRule::NonZero))?;
            }
            let image = self.image_node(ImageBlob::new("image/png", png), img.w, img.h, xf, pixelated);
            return self.add_colorized_image(image, paint, false, colors);
        }
        if mask.is_some() {
            for a in img.rgba.iter_mut().skip(3).step_by(4) {
                *a = 255;
            }
        }
        let Ok(rgba) =
            craft_image_codecs::Image::from_raw(img.w, img.h, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, img.rgba)
        else {
            return Ok(());
        };
        let Some(png) = crate::import::png(&rgba) else {
            self.out.warn(IMAGE_UNREAD);
            return Ok(());
        };
        let image = self.image_node(ImageBlob::new("image/png", png), img.w, img.h, xf, pixelated);
        self.add_image(image, mask, colors)
    }

    /// Add the image `image`, in the colors `colors`, with `mask` as its opacity mask.
    fn add_image(&mut self, image: Node, mask: Option<OpacityMask>, colors: ColorCounts) -> Res {
        let clips = self.g.clips.clone();
        self.out.push_colored(image.with_mask(mask.map(Box::new)), &clips, colors);
        Ok(())
    }

    /// Add the grayscale image `image`, in the colors `colors`, colorized by `paint`, which overprints when
    /// the graphics state says so. Its white pixels are paper when it is `opaque`, else clear.
    fn add_colorized_image(&mut self, mut image: Node, paint: Paint, opaque: bool, colors: ColorCounts) -> Res {
        let bytes = paint_bytes(&paint);
        self.keep(bytes)?;
        image.extras_mut().colorize = Some(Box::new(paint));
        image.extras_mut().colorize_opaque = opaque;
        image.extras_mut().colorize_overprint = self.g.overprint;
        let clips = self.g.clips.clone();
        if self.out.push_colored(image, &clips, colors).is_none() {
            self.unalloc(bytes);
        }
        Ok(())
    }

    /// An image node of `blob`, which joins the document's images, drawn with hard pixels when
    /// `pixelated`.
    fn image_node(&mut self, blob: ImageBlob, w: u32, h: u32, xf: Affine, pixelated: bool) -> Node {
        let key = blob.content_key();
        self.out.doc.images.entry(key.clone()).or_insert(blob);
        let im = ImageObject { key, width: w, height: h, xf, link: None, placement: Default::default(), pixels: None };
        let mut node = Node::new(NodeId(0), NodeKind::Image(Box::new(im)));
        if pixelated {
            node.extras_mut().pixelated = true;
        }
        node
    }

    /// An image's alpha (`w` × `h` bytes) as a grayscale image over the image (`xf`): its opacity
    /// mask, as in PDF import, drawn with hard pixels when `pixelated`. `None` when it hides nothing.
    fn alpha_mask(&mut self, alpha: &[u8], w: u32, h: u32, xf: Affine, pixelated: bool) -> Option<OpacityMask> {
        if alpha.iter().all(|v| *v == 255) {
            return None;
        }
        let png = gray_png(w, h, alpha.to_vec())?;
        let mut art = self.image_node(ImageBlob::new("image/png", png), w, h, xf, pixelated);
        art.id = self.out.doc.alloc_id();
        Some(OpacityMask::new(art, true))
    }
}

/// Points across an image's samples from which they are coarse ([`coarse`]): 36 samples an inch.
const COARSE_SAMPLE: f64 = 2.0;

/// Are the samples of an image coarse, which `xf` maps into the document: each at least
/// [`COARSE_SAMPLE`] across both ways? PostScript paints an enlarged image without `Interpolate`
/// (PLRM 3rd ed. §4.10, false when an image dictionary leaves it out) with hard pixels, which show
/// in such an image at the document's own size. A finer one (a photo) is smoothed when the view
/// enlarges it, as placed images are, and keeps its smooth reduced views.
pub(crate) fn coarse(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    // `xf` comes from inverted matrices: a size within rounding of the limit counts as at it.
    let wide = |v: f64| v >= COARSE_SAMPLE - 1e-6;
    wide(a.hypot(b)) && wide(c.hypot(d))
}

/// The display RGB of an image's `color`: what a fill in the color shows. The inks of a CMYK color are
/// noted ([`cmyk_source`]) unless the image `keeps` them in CMYK, as the pixels have only the RGB.
fn shown_sample(color: Color, keeps: bool) -> [u8; 3] {
    if let Color::Cmyk { c, m, y, k } = color
        && !keeps
    {
        let shown = cmyk_source(None).cmyk_to_srgb([c, m, y, k], false);
        return shown.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    }
    let [r, g, b, _] = color.to_rgba8(1.0);
    [r, g, b]
}

/// The alpha of straight RGBA pixels, a byte a pixel.
fn alpha_of(rgba: &[u8]) -> Vec<u8> {
    rgba.iter().skip(3).step_by(4).copied().collect()
}

/// `w` × `h` gray samples as a grayscale PNG, with the reader's fast compression.
fn gray_png(w: u32, h: u32, gray: Vec<u8>) -> Option<Vec<u8>> {
    let raw = craft_image_codecs::Image::from_raw(w, h, craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, gray).ok()?;
    crate::import::png(&raw)
}

/// Where the data that a filter read ends ([`Lexer::read_data`]), `run` being the bytes it used. `cut`:
/// the data ended with its source ([`Cost::cut`]). An error in data that didn't is damage in it, which
/// stays whatever follows.
fn data_end(cut: bool, run: Result<usize, &PsError>) -> Option<usize> {
    match run {
        Err(PsError::Limit(_)) => Some(0),
        _ if cut => None,
        Ok(used) => Some(used),
        Err(_) => Some(0),
    }
}

/// The rows of an image that a reduced copy of it keeps, from its data as it is decoded.
struct PickedRows {
    kept: Vec<u8>,
    /// The bytes decoded.
    seen: usize,
    /// The bytes of a row.
    row: usize,
    step: usize,
    /// The image's rows.
    h: usize,
}

impl PickedRows {
    /// Drops the rows, to take the data from its start.
    fn start_again(&mut self) {
        self.kept.clear();
        self.seen = 0;
    }

    /// Takes the next decoded bytes.
    fn add(&mut self, mut chunk: &[u8]) -> Res {
        while !chunk.is_empty() {
            let (r, off) = (self.seen / self.row.max(1), self.seen % self.row.max(1));
            let take = (self.row - off).min(chunk.len());
            if r < self.h && picked(r / self.step, self.step, self.h) == r {
                self.kept.extend_from_slice(chunk.get(..take).unwrap_or_default());
            }
            self.seen += take;
            chunk = chunk.get(take..).unwrap_or_default();
        }
        // Past the image's data and as much again the data is not an image's: it stops there.
        if self.seen > self.row.saturating_mul(self.h).saturating_add(max_data()) {
            return Err(PsError::Limit("decoded data is too large"));
        }
        Ok(())
    }
}

/// The sample (or row) of `len` a reduced image reads as its `i`th at `step`: the middle one of
/// its block of `step`, the last one in a short last block.
fn picked(i: usize, step: usize, len: usize) -> usize {
    (i * step + step / 2).min(len.saturating_sub(1))
}

/// The step [`Interp::decode_image`] reads a `w` × `h` image at: 1 (every sample) within
/// [`MAX_PIXELS`], else the least that brings the samples it reads within it.
fn reduction(w: usize, h: usize) -> usize {
    let mut step = 1;
    while w.div_ceil(step).saturating_mul(h.div_ceil(step)) > MAX_PIXELS {
        step += 1;
    }
    step
}
