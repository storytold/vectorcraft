//! DWG drawings, read as DXF: `craft_dwg` converts the bytes and the DXF reader reads the result.
//! Export writes a DWG the other way: the DXF writer's drawing, converted by `craft_dwg` ([`from_dxf`]).
//!
//! Each conversion runs in a child process once the program has called [`use_own_worker`] (and
//! [`serve_if_asked`] first thing in `main`), so a damaged file that makes the DWG reader abort
//! ends that process, not VectorCraft. Without a worker the conversion is refused, unless
//! [`allow_in_process`] was called (tests). Web builds answer that DWG can't be read or written
//! there.

use std::hash::BuildHasher;
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};
use std::time::Duration;

#[cfg(not(all(target_family = "wasm", target_os = "unknown", feature = "web-clock")))]
use std::time::Instant;
#[cfg(all(target_family = "wasm", target_os = "unknown", feature = "web-clock"))]
use web_time::Instant;

/// The system or page clock. On standalone Wasm, reading the system clock would panic.
fn now() -> Option<Instant> {
    #[cfg(all(target_family = "wasm", target_os = "unknown", not(feature = "web-clock")))]
    {
        None
    }
    #[cfg(not(all(target_family = "wasm", target_os = "unknown", not(feature = "web-clock"))))]
    {
        Some(Instant::now())
    }
}

use craft_dwg::LimitOptions;
pub use craft_dwg::{Unwritten, WORKER_ARG, allow_in_process, use_own_worker};

/// Whether this build decodes DWG drawings. Web builds and FreeBSD on 64-bit ARM have no DWG decoder.
pub const DECODES: bool = !cfg!(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64")));

/// The worker argument after [`WORKER_ARG`] that gives its deadline in milliseconds since the UNIX epoch
/// ([`use_own_worker_for`]).
const WORKER_UNTIL_ARG: &str = "--dwg-worker-until";

/// Serve one conversion and return the exit code if this process was started as a worker. A
/// worker started by [`use_own_worker_for`] exits with code 1 once its time is up, wherever the
/// conversion is. The exit code is also 1, with nothing converted, when the system does not start
/// the thread that waits for that time.
pub fn serve_if_asked() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != WORKER_ARG {
        return None;
    }
    limit_time(args, std::thread::Builder::new()).or_else(craft_dwg::serve_if_asked)
}

/// Starts the time limit that `args`, the arguments after [`WORKER_ARG`], ask for, on a thread made
/// by `timer`. Returns the exit code when the worker must not convert: its time is already up, or
/// the thread did not start.
fn limit_time(mut args: impl Iterator<Item = std::ffi::OsString>, timer: std::thread::Builder) -> Option<i32> {
    if args.next()? != WORKER_UNTIL_ARG {
        return None;
    }
    let millis = args.next()?.to_str()?.parse::<u64>().ok()?;
    let until = std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_millis(millis))?;
    if until <= std::time::SystemTime::now() {
        return Some(1);
    }
    let started = timer.spawn(move || {
        std::thread::sleep(until.duration_since(std::time::SystemTime::now()).unwrap_or_default());
        std::process::exit(1);
    });
    started.is_err().then_some(1)
}

/// [`use_own_worker`], each worker exiting once `limit` from this call is up (a deadline passed to it
/// in milliseconds since the UNIX epoch), however late it starts, so a program that ends after
/// `limit` leaves no conversion running. If this program's path can't be found, or the deadline
/// can't be written, the worker setting does not change. Web builds have no worker.
pub fn use_own_worker_for(limit: std::time::Duration) {
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    if let Ok(program) = std::env::current_exe()
        && let Some(until) = std::time::SystemTime::now().checked_add(limit).and_then(|until| until.duration_since(std::time::UNIX_EPOCH).ok())
        && let Ok(millis) = u64::try_from(until.as_millis())
    {
        craft_dwg::worker::use_worker(program, vec![WORKER_ARG.into(), WORKER_UNTIL_ARG.into(), millis.to_string().into()]);
    }
    #[cfg(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64")))]
    let _ = limit;
}

/// The largest DXF rendition kept for the next read of the same drawing (128 MiB).
const MAX_KEPT: usize = 128 << 20;

/// Is `bytes` a DWG drawing (an `AC10nn` or `AD10nn` version code first)?
pub fn is_dwg(bytes: &[u8]) -> bool {
    craft_dwg::is_dwg(bytes) || craft_dwg::is_dwg(&ac_code(bytes))
}

/// The first six bytes of `bytes`, with an `AD10` start read as `AC10`.
fn ac_code(bytes: &[u8]) -> Vec<u8> {
    let mut head = bytes.get(..bytes.len().min(7)).unwrap_or(bytes).to_vec();
    if head.starts_with(b"AD10") {
        head[1] = b'C';
    }
    head
}

/// The version codes of DWG drawings and the name of each version, oldest first
/// (<https://en.wikipedia.org/wiki/.dwg#Version_history>).
const VERSIONS: [(&str, &str); 21] = [
    ("MC0.0", "R1.0"),
    ("AC1.2", "R1.2"),
    ("AC1.40", "R1.40"),
    ("AC1.50", "R2.05"),
    ("AC2.10", "R2.10"),
    ("AC2.21", "R2.21"),
    ("AC2.22", "R2.22"),
    ("AC1001", "R2.22"),
    ("AC1002", "R2.50"),
    ("AC1003", "R2.60"),
    ("AC1004", "R9"),
    ("AC1006", "R10"),
    ("AC1009", "R11/12"),
    ("AC1012", "R13"),
    ("AC1014", "R14"),
    ("AC1015", "2000"),
    ("AC1018", "2004"),
    ("AC1021", "2007"),
    ("AC1024", "2010"),
    ("AC1027", "2013"),
    ("AC1032", "2018"),
];

/// The version codes the DWG reader reads, each also with `AD` in place of `AC` except `AC1006`.
const READS: [&str; 10] = ["AC1006", "AC1009", "AC1012", "AC1014", "AC1015", "AC1018", "AC1021", "AC1024", "AC1027", "AC1032"];

/// Why `bytes` can't be read when they start with a DWG version code that the DWG reader does
/// not read: the message names the version and says to save the drawing as DXF or as a DWG
/// version that is read. `None` for any other bytes, a DWG drawing of a version that is read
/// included.
pub fn unreadable(bytes: &[u8]) -> Option<String> {
    let head = ac_code(bytes);
    let numbered = head.starts_with(b"AC10");
    if !numbered && ![&b"MC0."[..], b"AC1.", b"AC2."].iter().any(|m| head.starts_with(m)) {
        return None;
    }
    if numbered && READS.iter().any(|c| head.starts_with(c.as_bytes())) && !bytes.starts_with(b"AD1006") {
        return None;
    }
    let named = match VERSIONS.iter().find(|(c, _)| head.starts_with(c.as_bytes())) {
        Some((code, name)) => format!("DWG {name} ({})", if bytes.starts_with(b"AD") { code.replacen("AC", "AD", 1) } else { code.to_string() }),
        None => {
            let shown: String = bytes.iter().take(6).take_while(|b| b.is_ascii_graphic()).map(|&b| char::from(b)).collect();
            format!("DWG version {shown}")
        }
    };
    Some(format!(
        "this drawing is {named}, a DWG version VectorCraft can't read: save it from the CAD app as a DXF, or as a DWG from R10 to 2018, and open that"
    ))
}

/// A DWG drawing as DXF bytes, and what the conversion left out.
#[derive(Debug, PartialEq)]
pub(crate) struct Converted {
    pub dxf: Vec<u8>,
    pub notes: Vec<String>,
    /// The most group codes to read from `dxf` ([`LimitOptions::max_tags`]). It grows with the size
    /// of DXF the conversion was allowed, unless [`craft_dxf::MAX_TAGS_ENV`] sets it.
    pub max_tags: usize,
}

type Outcome = Result<Arc<Converted>, String>;

/// The outcome of the last drawing converted, by a hash of its bytes and its length, and the
/// conversions a [`Held`] keeps. Open reads a drawing's layouts, draws a preview of each in its
/// dialog and then opens it, and each of those reads the same file; a file the conversion refused
/// (or whose worker stopped) is refused again without another conversion for [`FAILURE_KEPT`],
/// after which the next read converts it again.
#[derive(Default)]
struct Kept {
    hasher: std::collections::hash_map::RandomState,
    /// The last outcome, by key, and when it was kept.
    last: Option<((u64, usize), Outcome, Option<Instant>)>,
    /// The conversions handed out by [`hold`], while a [`Held`] for each exists.
    held: Vec<((u64, usize), Weak<Converted>)>,
}

impl Kept {
    fn key(&self, bytes: &[u8]) -> (u64, usize) {
        (self.hasher.hash_one(bytes), bytes.len())
    }

    fn get(&self, key: (u64, usize), now: Option<Instant>) -> Option<Outcome> {
        // A failure is kept only with a clock to tell when its time is up.
        let fresh = |outcome: &Outcome, at: &Option<Instant>| {
            outcome.is_ok() || matches!((now, at), (Some(now), Some(at)) if now.saturating_duration_since(*at) < FAILURE_KEPT)
        };
        if let Some((_, outcome, _)) = self.last.as_ref().filter(|(k, outcome, at)| *k == key && fresh(outcome, at)) {
            return Some(outcome.clone());
        }
        self.held.iter().filter(|(k, _)| *k == key).find_map(|(_, c)| c.upgrade()).map(Ok)
    }

    fn hold(&mut self, key: (u64, usize), converted: &Arc<Converted>) {
        self.held.retain(|(_, c)| c.strong_count() > 0);
        self.held.push((key, Arc::downgrade(converted)));
    }

    fn keep(&mut self, key: (u64, usize), outcome: &Outcome, now: Option<Instant>) {
        if (now.is_none() && outcome.is_err()) || outcome.as_ref().is_ok_and(|c| c.dxf.len() > MAX_KEPT) {
            self.last = None;
        } else {
            self.last = Some((key, outcome.clone(), now));
        }
    }
}

/// How long a failed conversion is returned again for the same bytes. A worker can fail for a
/// passing cause (memory, its deadline, a failed start), so a later read converts the drawing again.
const FAILURE_KEPT: Duration = Duration::from_secs(10);

/// The conversion of `bytes` that `kept` holds, else `convert`'s, which `kept` then holds. The
/// lock is not held while `convert` runs, so another drawing can be converted at the same time.
fn through(kept: &Mutex<Kept>, bytes: &[u8], convert: impl FnOnce(&[u8]) -> Result<Converted, String>) -> Outcome {
    through_at(kept, bytes, &now, convert)
}

/// [`through`] with the time read from `now`; an outcome is kept from when `convert` returned.
fn through_at(
    kept: &Mutex<Kept>,
    bytes: &[u8],
    now: &dyn Fn() -> Option<Instant>,
    convert: impl FnOnce(&[u8]) -> Result<Converted, String>,
) -> Outcome {
    let key = {
        let kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
        let key = kept.key(bytes);
        if let Some(outcome) = kept.get(key, now()) {
            return outcome;
        }
        key
    };
    let outcome = convert(bytes).map(Arc::new);
    kept.lock().unwrap_or_else(PoisonError::into_inner).keep(key, &outcome, now());
    outcome
}

/// [`through`], and the conversion stays where `kept` finds it while the [`Held`] lasts.
fn hold_in(kept: &Mutex<Kept>, bytes: &[u8], convert: impl FnOnce(&[u8]) -> Result<Converted, String>) -> Result<Held, String> {
    let converted = through(kept, bytes, convert)?;
    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    let key = kept.key(bytes);
    kept.hold(key, &converted);
    Ok(Held { _converted: converted })
}

static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Mutex::default);

/// `bytes` (a DWG drawing) as DXF, within [`opening_limits`].
pub(crate) fn to_dxf(bytes: &[u8]) -> Outcome {
    through(&KEPT, bytes, convert)
}

/// A DWG drawing's conversion, kept for every read of the same bytes ([`crate::info`],
/// [`crate::import`]) while this value exists, whatever other drawings are converted meanwhile and
/// however large its DXF is.
#[derive(Debug, Clone)]
pub struct Held {
    _converted: Arc<Converted>,
}

impl Held {
    /// How many bytes of DXF the held conversion keeps in memory.
    pub fn dxf_len(&self) -> usize {
        self._converted.dxf.len()
    }

    /// Whether `self` and `other` hold the same conversion.
    pub fn same(&self, other: &Held) -> bool {
        Arc::ptr_eq(&self._converted, &other._converted)
    }
}

/// Convert `bytes` (a DWG drawing), or take the conversion already kept, and keep it while the
/// returned [`Held`] exists → the conversion's error when it fails.
pub fn hold(bytes: &[u8]) -> Result<Held, String> {
    hold_in(&KEPT, bytes, convert)
}

/// The limits for opening a DWG: 512 MiB of DWG, and from 1 GiB of DXF to 8 GiB where the free memory
/// holds it. Where craft-dwg can't read the free memory (it reads it on Linux only) and
/// [`craft_dwg::MEMORY_ENV`] doesn't give it, the DXF limit is 1 GiB. An error for a drawing over a
/// DXF limit under 8 GiB says what was known of the memory.
fn opening_limits() -> LimitOptions {
    LimitOptions::for_machine()
}

/// The limits for writing a DWG: [`opening_limits`] with the memory this process holds, the open
/// drawing included, counted as free, so that holding the drawing does not lower the limit it opened
/// under. [`craft_dwg::MEMORY_ENV`], when set, is the whole figure. The worker needs memory of its own,
/// so a DXF within the limit can still fail to convert.
fn saving_limits() -> LimitOptions {
    LimitOptions::for_saving()
}

fn convert(bytes: &[u8]) -> Result<Converted, String> {
    convert_within(bytes, opening_limits())
}

/// The conversion of `bytes` (a DWG drawing) within `limits`.
fn convert_within(bytes: &[u8], limits: LimitOptions) -> Result<Converted, String> {
    if let Some(why) = unreadable(bytes) {
        return Err(why);
    }
    let (dxf, notes) = craft_dwg::decode_options(bytes, limits).map_err(|e| worded(&e))?;
    Ok(Converted { dxf, notes: notes.iter().map(|n| worded(n)).collect(), max_tags: limits.max_tags() })
}

/// Can a DWG file of `version` be written? DWG export writes 2000, 2004, 2007, 2010, 2013 and 2018. craft-dwg also
/// writes R13 and R14, which DWG export does not offer yet.
pub fn writes(version: crate::DxfVersion) -> bool {
    !matches!(version, crate::DxfVersion::R12 | crate::DxfVersion::R13 | crate::DxfVersion::R14)
        && craft_dwg::VERSIONS.iter().any(|(code, _)| *code == version.acadver())
}

/// A DWG file of `version` from `dxf`, an ASCII DXF of that version as [`crate::export_drawings`]
/// writes it, and what the DWG writer left out: how many records of each DXF type. The conversion
/// runs in the worker, as reading does.
///
/// # Errors
///
/// When `version` is one a DWG can't be written as, `dxf` is larger than the free memory allows (1 GiB
/// always is allowed, more than 8 GiB never), or the conversion fails.
pub fn from_dxf(dxf: &[u8], version: crate::DxfVersion) -> Result<(Vec<u8>, craft_dwg::Unwritten), String> {
    if !writes(version) {
        return Err(format!("DWG version `{}` can't be written: use {}", version.id(), written_versions()));
    }
    from_dxf_within(dxf, version, saving_limits())
}

/// The DWG file of `version` from `dxf`, converted within `limits`.
fn from_dxf_within(dxf: &[u8], version: crate::DxfVersion, limits: LimitOptions) -> Result<(Vec<u8>, craft_dwg::Unwritten), String> {
    craft_dwg::encode_kept_noted_options(dxf, version.acadver(), None, limits)
}

/// The versions a DWG can be written as, as the `version` param names them ("2000, 2004 … or 2018").
pub fn written_versions() -> String {
    let ids: Vec<&str> = crate::DxfVersion::ALL.iter().rev().filter(|v| writes(**v)).map(|v| v.id()).collect();
    match ids.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        Some((last, _)) => (*last).to_string(),
        None => String::new(),
    }
}

/// The warning for what the DWG writer left out of `files` files, by DXF type, else none.
pub fn left_out_warning(left_out: &craft_dwg::Unwritten, files: usize) -> Option<String> {
    let total: usize = left_out.values().sum();
    if total == 0 {
        return None;
    }
    let kinds: Vec<String> = left_out.iter().map(|(kind, n)| format!("{kind} × {n}")).collect();
    let of = if files > 1 { format!("these {files} drawings") } else { "this drawing".to_string() };
    let records = if total == 1 { "record" } else { "records" };
    Some(format!("DWG: {total} {records} of {of} can't be written in this DWG version and were left out ({})", kinds.join(", ")))
}

/// craft-dwg's message or note on reading a DWG, in VectorCraft's words.
fn worded(message: &str) -> String {
    message
        .replace("accepted by this bridge", "VectorCraft opens")
        .replace("types this bridge can't preserve", "types VectorCraft can't read")
        .replace("; saving over the original file would lose them", "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counting<'a>(calls: &'a std::cell::Cell<usize>, dxf: &'a [u8]) -> impl FnOnce(&[u8]) -> Result<Converted, String> + 'a {
        move |_| {
            calls.set(calls.get() + 1);
            Ok(Converted { dxf: dxf.to_vec(), notes: vec![], max_tags: craft_dxf::MAX_TAGS })
        }
    }

    /// A limit that follows the memory is one whose error names the memory; a fixed one says that the
    /// file is probably damaged.
    #[test]
    fn opening_and_saving_take_limits_that_follow_the_free_memory() {
        assert_ne!(opening_limits().memory(), craft_dwg::FreeMemory::Fixed);
        assert_ne!(saving_limits().memory(), craft_dwg::FreeMemory::Fixed);
    }

    /// A machine with more memory free gets a larger DXF, and more group codes are read from it.
    #[cfg(all(target_pointer_width = "64", not(all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_conversion_carries_the_group_code_limit_its_memory_allows() {
        allow_in_process();
        let dxf = "  0\nSECTION\n  2\nHEADER\n  9\n$ACADVER\n  1\nAC1032\n  0\nENDSEC\n  0\nEOF\n";
        let dwg = craft_dwg::dxf_to_dwg_as(dxf.as_bytes(), "AC1018").unwrap();
        let (least, more) = (LimitOptions::for_memory(0), LimitOptions::for_memory(64 << 30));
        assert!(more.max_dxf_bytes() > least.max_dxf_bytes());
        for limits in [least, more] {
            assert_eq!(convert_within(&dwg, limits).unwrap().max_tags, limits.max_tags());
        }
    }

    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_conversion_past_the_size_it_is_given_is_refused_both_ways() {
        allow_in_process();
        let dxf = b"  0\nSECTION\n  2\nHEADER\n  9\n$ACADVER\n  1\nAC1032\n  0\nENDSEC\n  0\nEOF\n";
        let within = |max_dxf_bytes| LimitOptions::fixed(craft_dwg::Limits { max_dxf_bytes, ..craft_dwg::Limits::DEFAULT });
        let (dwg, _) = from_dxf_within(dxf, crate::DxfVersion::R2018, within(dxf.len())).unwrap();
        assert!(is_dwg(&dwg));
        let e = from_dxf_within(dxf, crate::DxfVersion::R2018, within(dxf.len() - 1)).unwrap_err();
        assert!(e.contains("larger than"), "{e}");
        let e = convert_within(&dwg, within(1)).unwrap_err();
        assert!(e.contains("drawing data"), "{e}");
    }

    /// A worker whose time limit cannot start exits with code 1. One that was given no time limit starts no thread and
    /// goes on to its conversion.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn a_worker_whose_time_limit_cannot_start_does_not_convert() {
        // (No system has room for a stack this large.)
        let refused = || std::thread::Builder::new().stack_size(1 << 62);
        let in_an_hour = std::time::SystemTime::now() + Duration::from_secs(3600);
        let millis = in_an_hour.duration_since(std::time::UNIX_EPOCH).unwrap().as_millis().to_string();
        assert_eq!(limit_time([WORKER_UNTIL_ARG.into(), millis.into()].into_iter(), refused()), Some(1));
        assert_eq!(limit_time(std::iter::empty(), refused()), None);
    }

    #[test]
    fn the_same_drawing_is_converted_once_and_another_drawing_again() {
        let kept = Mutex::new(Kept::default());
        let calls = std::cell::Cell::new(0);
        let a = through(&kept, b"AC1015 one", counting(&calls, b"0\nEOF\n")).unwrap();
        let again = through(&kept, b"AC1015 one", counting(&calls, b"other")).unwrap();
        assert_eq!(calls.get(), 1);
        assert_eq!(again.dxf, a.dxf);
        through(&kept, b"AC1015 two", counting(&calls, b"0\nEOF\n")).unwrap();
        assert_eq!(calls.get(), 2);
        // The first drawing is no longer held.
        through(&kept, b"AC1015 one", counting(&calls, b"0\nEOF\n")).unwrap();
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn a_refused_file_is_refused_again_without_converting_and_an_oversized_rendition_is_not_kept() {
        let kept = Mutex::new(Kept::default());
        let calls = std::cell::Cell::new(0);
        let start = Instant::now();
        let at_start = move || Some(start);
        assert_eq!(through_at(&kept, b"AC1015 bad", &at_start, |_| Err("DWG: no".to_string())).unwrap_err(), "DWG: no");
        let again = through_at(&kept, b"AC1015 bad", &at_start, counting(&calls, b"0\nEOF\n"));
        assert_eq!((again.unwrap_err().as_str(), calls.get()), ("DWG: no", 0));
        let big = vec![b' '; MAX_KEPT + 1];
        through(&kept, b"AC1015 big", counting(&calls, &big)).unwrap();
        through(&kept, b"AC1015 big", counting(&calls, &big)).unwrap();
        assert_eq!(calls.get(), 2, "a rendition over MAX_KEPT is converted again");
    }

    #[test]
    fn a_failed_conversion_is_tried_again_once_its_time_is_up() {
        let kept = Mutex::new(Kept::default());
        let calls = std::cell::Cell::new(0);
        let clock = std::cell::Cell::new(Instant::now());
        let now = || Some(clock.get());
        // The worker fails after running for longer than FAILURE_KEPT: the failure is kept from then.
        let slow_failure = |_: &[u8]| {
            clock.set(clock.get() + FAILURE_KEPT * 2);
            Err("DWG: stopped".to_string())
        };
        assert!(through_at(&kept, b"AC1015 bad", &now, slow_failure).is_err());
        clock.set(clock.get() + FAILURE_KEPT / 2);
        let within = through_at(&kept, b"AC1015 bad", &now, counting(&calls, b"0\nEOF\n"));
        assert_eq!((within.unwrap_err().as_str(), calls.get()), ("DWG: stopped", 0));
        clock.set(clock.get() + FAILURE_KEPT / 2);
        let later = through_at(&kept, b"AC1015 bad", &now, counting(&calls, b"0\nEOF\n"));
        assert_eq!((later.unwrap().dxf.as_slice(), calls.get()), (b"0\nEOF\n".as_slice(), 1));
        // A conversion that worked is kept whatever the time.
        clock.set(clock.get() + FAILURE_KEPT * 100);
        through_at(&kept, b"AC1015 bad", &now, counting(&calls, b"other")).unwrap();
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn without_a_clock_a_failed_conversion_is_not_kept() {
        let kept = Mutex::new(Kept::default());
        let calls = std::cell::Cell::new(0);
        let none = || None;
        assert_eq!(through_at(&kept, b"AC1015 bad", &none, |_| Err("DWG: no".to_string())).unwrap_err(), "DWG: no");
        let again = through_at(&kept, b"AC1015 bad", &none, counting(&calls, b"0\nEOF\n"));
        assert_eq!((again.unwrap().dxf.as_slice(), calls.get()), (b"0\nEOF\n".as_slice(), 1), "converted again");
        // A conversion that worked is kept with no clock too.
        through_at(&kept, b"AC1015 bad", &none, counting(&calls, b"other")).unwrap();
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn a_held_drawing_is_not_converted_again_until_its_hold_is_dropped() {
        let kept = Mutex::new(Kept::default());
        let calls = std::cell::Cell::new(0);
        let big = vec![b' '; MAX_KEPT + 1];
        let one = hold_in(&kept, b"AC1015 one", counting(&calls, b"0\nEOF\n")).unwrap();
        let large = hold_in(&kept, b"AC1015 big", counting(&calls, &big)).unwrap();
        through(&kept, b"AC1015 two", counting(&calls, b"0\nEOF\n")).unwrap();
        assert_eq!(calls.get(), 3);
        // Another drawing converted since, and a rendition over MAX_KEPT, are still found.
        through(&kept, b"AC1015 one", counting(&calls, b"other")).unwrap();
        assert_eq!(through(&kept, b"AC1015 big", counting(&calls, b"other")).unwrap().dxf.len(), big.len());
        assert_eq!(calls.get(), 3);
        drop((one, large));
        through(&kept, b"AC1015 one", counting(&calls, b"0\nEOF\n")).unwrap();
        through(&kept, b"AC1015 big", counting(&calls, &big)).unwrap();
        assert_eq!(calls.get(), 5, "a dropped hold no longer keeps its conversion");
        let refused = hold_in(&kept, b"AC1015 bad", |_| Err("DWG: no".to_string()));
        assert_eq!(refused.unwrap_err(), "DWG: no");
    }

    #[test]
    fn messages_name_what_vectorcraft_does() {
        let m = worded("DWG: the file is 9.9 MB, larger than the 1.0 MB accepted by this bridge");
        assert_eq!(m, "DWG: the file is 9.9 MB, larger than the 1.0 MB VectorCraft opens");
        let n = worded("DWG: 2 objects of types this bridge can't preserve were left out (X × 2); saving over the original file would lose them");
        assert_eq!(n, "DWG: 2 objects of types VectorCraft can't read were left out (X × 2)");
    }

    #[test]
    fn a_version_before_2000_is_refused_before_converting() {
        // No worker is configured here, so a conversion that ran would fail for that reason instead.
        let e = from_dxf(b"  0\nEOF\n", crate::DxfVersion::R14).unwrap_err();
        assert!(e.starts_with("DWG version `R14` can't be written: use 2000,") && e.ends_with("or 2018"), "{e}");
        assert!(writes(crate::DxfVersion::R2000) && !writes(crate::DxfVersion::R13) && !writes(crate::DxfVersion::R12));
    }

    #[test]
    fn records_the_dwg_writer_left_out_are_counted_by_type() {
        assert_eq!(left_out_warning(&craft_dwg::Unwritten::new(), 1), None);
        let one: craft_dwg::Unwritten = [("ACME_WIDGET".to_string(), 1)].into_iter().collect();
        let w = left_out_warning(&one, 1).unwrap();
        assert!(w.contains("1 record of this drawing") && w.contains("ACME_WIDGET × 1"), "{w}");
        let some: craft_dwg::Unwritten = [("ACME_WIDGET".to_string(), 2), ("ACME_OBJECT".to_string(), 1)].into_iter().collect();
        let w = left_out_warning(&some, 3).unwrap();
        assert!(w.contains("3 records of these 3 drawings") && w.contains("ACME_OBJECT × 1, ACME_WIDGET × 2"), "{w}");
    }

    #[test]
    fn a_dwg_version_the_reader_skips_is_named_with_what_to_save_it_as() {
        let named = [
            (&b"AC1001\x00\x00\x00\x00"[..], "DWG R2.22 (AC1001)"),
            (b"AD1006\x00\x00\x00\x00", "DWG R10 (AD1006)"),
            (b"AD1004\x00\x00\x00\x00", "DWG R9 (AD1004)"),
            (b"AC1.50\x00\x00\x00\x00", "DWG R2.05 (AC1.50)"),
            (b"AC1.2\x00\x00\x00\x00", "DWG R1.2 (AC1.2)"),
            (b"MC0.0\x00\x00\x00\x00", "DWG R1.0 (MC0.0)"),
            (b"AC1033\x00\x00\x00\x00", "DWG version AC1033"),
            (b"AC1010\x00\x00\x00\x00", "DWG version AC1010"),
            (b"AC10\x00\x00\x00\x00", "DWG version AC10"),
        ];
        for (bytes, name) in named {
            let why = unreadable(bytes).unwrap_or_default();
            assert!(why.starts_with(&format!("this drawing is {name},")), "{name}: {why}");
            assert!(why.contains("as a DXF, or as a DWG from R10 to 2018"), "{why}");
        }
        for read in [
            &b"AC1006\x00\x00"[..],
            b"AC1009\x00\x00",
            b"AD1009\x00\x00",
            b"AC1018\x00\x00",
            b"AC1032\x00\x00",
            b"AD1015\x00\x00",
            b"0\nSECTION\n",
            b"AC",
            b"",
        ] {
            assert_eq!(unreadable(read), None, "{:?}", String::from_utf8_lossy(read));
        }
    }

    #[test]
    fn an_ad_version_code_is_a_dwg_drawing() {
        assert!(is_dwg(b"AD1018\x00\x00") && is_dwg(b"AC1018\x00\x00"));
        assert!(!is_dwg(b"AD10\x00\x00\x00") && !is_dwg(b"AD1018") && !is_dwg(b"0\nSECTION\n"));
    }

    #[test]
    fn a_dwg_version_the_reader_skips_is_refused_before_converting() {
        let e = hold(b"AC1004\x00\x00\x00\x00").unwrap_err();
        assert!(e.starts_with("this drawing is DWG R9 (AC1004),"), "{e}");
    }
}
