//! PostScript printing, the way Illustrator prints to a PostScript RIP.
//!
//! A PostScript driver (VersaWorks has `PSCRIPT5.DLL` and a `.ppd`) is handed the job as
//! PostScript with datatype `RAW`, so its port receives the engine's own pages: the named inks
//! in them (a `CutContour` separation, spot colours) stay named inks. Rendering the PDF through
//! the platform (PDFium/EMF or Direct2D/XPS) would leave only process colours, and a VersaWorks
//! queue would print the cut line instead of cutting it.
//!
//! The driver is recognised by its driver path or its PPD, so only a printer that can read
//! PostScript gets PostScript; every other printer keeps the PDF transport.

#![allow(unsafe_code)] // the spooler is raw Win32 (winspool.drv)

#[cfg(windows)]
mod imp {
    use std::collections::{HashMap, HashSet};
    use std::ffi::c_void;
    use std::sync::{Mutex, OnceLock};

    use windows::Win32::Graphics::Printing::{
        AbortPrinter, ClosePrinter, DOC_INFO_1W, DRIVER_INFO_6W, EndDocPrinter, EndPagePrinter, GetDefaultPrinterW, GetPrinterDriverW, OpenPrinterW,
        PRINTER_HANDLE, StartDocPrinterW, StartPagePrinter, WritePrinter,
    };
    use windows::core::{PCWSTR, PWSTR};

    /// A null-terminated UTF-16 copy of `s`.
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// The printer's name, or the default queue's: `OpenPrinterW(NULL)` opens the local print
    /// server, not the default printer, so the name is resolved first.
    fn name_of(printer: Option<&str>) -> Option<Vec<u16>> {
        printer.map(wide).or_else(default_printer)
    }

    /// The queue `printer` names, or the default queue's name when it is `None`: the name the
    /// capability probe and the submission must both use, even if the default changes meanwhile.
    pub fn resolve(printer: Option<&str>) -> Option<String> {
        let name = name_of(printer)?;
        Some(String::from_utf16_lossy(name.strip_suffix(&[0]).unwrap_or(&name)))
    }

    /// The local default printer's name from the spooler.
    fn default_printer() -> Option<Vec<u16>> {
        unsafe {
            let mut len = 0u32;
            let _ = GetDefaultPrinterW(None, &mut len);
            if len == 0 {
                return None;
            }
            let mut buffer = vec![0u16; len as usize];
            if !GetDefaultPrinterW(Some(PWSTR::from_raw(buffer.as_mut_ptr())), &mut len).as_bool() || len == 0 {
                return None;
            }
            // `len` counts the terminator the spooler wrote: cut the spare capacity, so a queue
            // that changed to a shorter name leaves no NULs in the middle of the name.
            buffer.truncate(len as usize);
            // The terminator stays, so the name is a terminated string like `wide` makes and its
            // cache key matches a named printer's.
            Some(buffer)
        }
    }

    /// Driver capability entries by printer name, so a print only reads what [`prefetch`] warmed.
    #[derive(Default)]
    struct Cache {
        entries: HashMap<String, Entry>,
        /// Bumped for every refresh, so a slow probe cannot overwrite a newer verdict.
        refreshes: u64,
    }

    struct Entry {
        /// The refresh that owns the key: only its probe may store a verdict.
        refresh: u64,
        /// The verdict of a completed probe, `None` until one finishes (or after an error).
        verdict: Option<bool>,
    }

    fn cache() -> &'static Mutex<Cache> {
        static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
        CACHE.get_or_init(|| Mutex::new(Cache::default()))
    }

    /// The cache key of a printer name: the name without its terminator.
    fn key_of(name: &[u16]) -> String {
        String::from_utf16_lossy(name.strip_suffix(&[0]).unwrap_or(name))
    }

    /// The cached verdict for `key`, once a probe has completed for the current refresh.
    fn cached(key: &str) -> Option<bool> {
        cache().lock().ok().and_then(|cache| cache.entries.get(key).and_then(|entry| entry.verdict))
    }

    /// Take ownership of `key` for a new probe. A verdict an earlier probe gave stays readable
    /// while the new one runs, so printing during a prefetch reads the cache instead of probing on
    /// the UI thread. [`finish`] needs the returned refresh: a probe that started earlier can no
    /// longer store its older answer.
    fn begin(key: &str) -> u64 {
        let Ok(mut cache) = cache().lock() else {
            return 0;
        };
        cache.refreshes += 1;
        let refresh = cache.refreshes;
        let verdict = cache.entries.get(key).and_then(|entry| entry.verdict);
        cache.entries.insert(key.to_owned(), Entry { refresh, verdict });
        refresh
    }

    /// Store the verdict of the probe that owns `refresh` Ã¢â€ â€™ the verdict `key` holds after this
    /// call: the probe's own when it still owns the key, the newer owner's when it does not, or
    /// `None` while that newer probe is still running. A superseded probe stores nothing.
    fn finish(key: &str, refresh: u64, verdict: Option<bool>) -> Option<bool> {
        let Ok(mut cache) = cache().lock() else {
            return verdict;
        };
        let Some(entry) = cache.entries.get_mut(key) else {
            return verdict;
        };
        if entry.refresh == refresh {
            entry.verdict = verdict;
        }
        entry.verdict
    }

    /// The string a `PWSTR` points at (empty when it is null).
    fn string_of(p: PWSTR) -> String {
        if p.is_null() {
            String::new()
        } else {
            // SAFETY: `GetPrinterDriverW` filled the strings of its buffer; they end at a NUL.
            unsafe { p.to_string().unwrap_or_default() }
        }
    }

    /// Whether `printer` (`None`: the default) has a PostScript driver: a `PSCRIPT` driver
    /// path or a PPD data file. `None` when the queue or its driver could not be read, which is
    /// not the same answer as a driver that does not read PostScript: the caller must not guess.
    pub fn is_postscript(printer: Option<&str>) -> Option<bool> {
        let name = name_of(printer)?;
        let key = key_of(&name);
        // A probe that a newer refresh supersedes must not decide the print from its own result;
        // `finish` answers with the verdict the key holds, and a retry re-probes when that newer
        // probe was still running. Contention is rare, so this normally probes once.
        for _ in 0..2 {
            if let Some(value) = cached(&key) {
                return Some(value);
            }
            let refresh = begin(&key);
            let value = probe(&name);
            if let Some(current) = finish(&key, refresh, value) {
                return Some(current);
            }
        }
        cached(&key)
    }

    /// Probe the driver of an already-resolved printer name: `Some` for a verdict, `None` when
    /// the spooler could not be asked or the driver could not be read Ã¢â‚¬â€ a print server that is
    /// closed, busy or silent is not a printer without PostScript, so that answer is never cached.
    fn probe(name: &[u16]) -> Option<bool> {
        let name = PCWSTR::from_raw(name.as_ptr());
        unsafe {
            let mut handle = PRINTER_HANDLE::default();
            OpenPrinterW(name, &mut handle, None).ok()?;
            let mut needed = 0u32;
            let _ = GetPrinterDriverW(handle, PCWSTR::null(), 6, None, &mut needed);
            // Only a driver that was read gives a verdict: a size query that answered nothing or a
            // read that failed is "not known", never "not PostScript".
            let mut verdict = None;
            if needed > 0 {
                // DRIVER_INFO_6W holds pointers and a u64: keep the buffer 8-byte aligned.
                let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
                let bytes = std::slice::from_raw_parts_mut(buffer.as_mut_ptr().cast::<u8>(), needed as usize);
                if GetPrinterDriverW(handle, PCWSTR::null(), 6, Some(bytes), &mut needed).as_bool() {
                    let info = &*buffer.as_ptr().cast::<DRIVER_INFO_6W>();
                    let driver = string_of(info.pDriverPath).to_ascii_uppercase();
                    let data = string_of(info.pDataFile).to_ascii_uppercase();
                    verdict = Some(driver.contains("PSCRIPT") || data.ends_with(".PPD"));
                }
            }
            let _ = ClosePrinter(handle);
            verdict
        }
    }

    /// Queues whose probe a prefetch worker is running, so a refreshed printer list shares the
    /// worker instead of starting another one for the same queues.
    fn in_flight() -> &'static Mutex<HashSet<String>> {
        static IN_FLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
        IN_FLIGHT.get_or_init(|| Mutex::new(HashSet::new()))
    }

    /// Probe `names` on a worker while the print dialog is open, so the print path itself only
    /// reads [`cached`]. A slow network queue no longer blocks the UI thread at Print time. Every
    /// name is probed afresh, so a queue whose driver changed since the last dialog is noticed;
    /// a queue already being probed is left to that worker.
    pub fn prefetch(names: &[String]) {
        let todo: Vec<String> = match in_flight().lock() {
            Ok(mut in_flight) => names.iter().filter(|name| in_flight.insert((*name).clone())).cloned().collect(),
            Err(_) => return,
        };
        let keep = todo.clone();
        // Prefetch only warms the cache: if no worker can start, the print path probes on demand.
        let spawned = std::thread::Builder::new().spawn(move || {
            for name in todo {
                let wide_name = wide(&name);
                let key = key_of(&wide_name);
                let refresh = begin(&key);
                finish(&key, refresh, probe(&wide_name));
                if let Ok(mut in_flight) = in_flight().lock() {
                    in_flight.remove(&name);
                }
            }
        });
        if spawned.is_err() {
            // No worker will report these, so let a later refresh probe them.
            if let Ok(mut in_flight) = in_flight().lock() {
                for name in keep {
                    in_flight.remove(&name);
                }
            }
        }
    }

    /// Spool `ps` to `printer` as one raw PostScript job. Returns the queue's note.
    pub fn send(printer: Option<&str>, title: &str, ps: &[u8]) -> Result<String, String> {
        if ps.is_empty() {
            return Err("PostScript print: the job has no data".into());
        }
        let Some(name) = name_of(printer) else {
            return Err("PostScript print: there is no default printer".into());
        };
        let name = PCWSTR::from_raw(name.as_ptr());
        let doc_name = wide(if title.trim().is_empty() { "VectorCraft" } else { title });
        let raw = wide("RAW");
        unsafe {
            let mut handle = PRINTER_HANDLE::default();
            OpenPrinterW(name, &mut handle, None).map_err(|e| format!("PostScript print: cannot open the printer: {e}"))?;
            let doc = DOC_INFO_1W {
                pDocName: PWSTR::from_raw(doc_name.as_ptr() as *mut u16),
                pOutputFile: PWSTR::null(),
                pDatatype: PWSTR::from_raw(raw.as_ptr() as *mut u16),
            };
            let job = StartDocPrinterW(handle, 1, &doc);
            if job == 0 {
                let error = std::io::Error::last_os_error();
                let _ = ClosePrinter(handle);
                return Err(format!("PostScript print: the spooler refused the job: {error}"));
            }
            let mut written = 0usize;
            let mut failure = None;
            if !StartPagePrinter(handle).as_bool() {
                failure = Some(std::io::Error::last_os_error());
            }
            while failure.is_none() && written < ps.len() {
                let len = (ps.len() - written).min(u32::MAX as usize);
                let mut wrote = 0u32;
                if !WritePrinter(handle, ps[written..].as_ptr().cast::<c_void>(), len as u32, &mut wrote).as_bool() || wrote == 0 {
                    failure = Some(std::io::Error::last_os_error());
                    break;
                }
                written += wrote as usize;
            }
            if let Some(error) = failure {
                let _ = AbortPrinter(handle);
                let _ = ClosePrinter(handle);
                return Err(format!("PostScript print: writing the job failed: {error}"));
            }
            // Capture each error as it happens: a later spooler call rewrites the thread's
            // last-error value, so reading it after cleanup would report the wrong one.
            let page_error = (!EndPagePrinter(handle).as_bool()).then(std::io::Error::last_os_error);
            let doc_error = (!EndDocPrinter(handle).as_bool()).then(std::io::Error::last_os_error);
            let _ = ClosePrinter(handle);
            if let Some(error) = page_error.or(doc_error) {
                return Err(format!("PostScript print: the spooler did not finish the job: {error}"));
            }
            Ok(format!("PostScript job {job}"))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::send;

        /// An empty job is refused before the spooler is opened, so a failed composition cannot
        /// produce a blank sheet.
        #[test]
        fn an_empty_job_is_refused() {
            assert!(send(Some("Office"), "Job", b"").is_err());
        }
    }
}

#[cfg(windows)]
pub use imp::{is_postscript, prefetch, resolve, send};

#[cfg(not(windows))]
mod imp {
    /// PostScript transport is Windows-only (the desktop's spooler); other systems keep the PDF,
    /// so there a printer is known not to take PostScript.
    pub fn is_postscript(_printer: Option<&str>) -> Option<bool> {
        Some(false)
    }

    pub fn prefetch(_names: &[String]) {}

    /// No default to resolve here: the caller's name stands, and `None` stays the browser's own
    /// choice of printer.
    pub fn resolve(printer: Option<&str>) -> Option<String> {
        printer.map(str::to_string)
    }

    pub fn send(_printer: Option<&str>, _title: &str, _ps: &[u8]) -> Result<String, String> {
        Err("PostScript printing is only available on Windows".into())
    }
}

#[cfg(not(windows))]
pub use imp::{is_postscript, prefetch, resolve, send};
