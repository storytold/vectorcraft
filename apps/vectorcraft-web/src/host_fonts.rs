//! Fonts the page hosting VectorCraft supplies (storytold/craft-contrib RFC-0034). The hosting
//! contract's `fonts` message gives font indexes in craft-font-index format, each by its bytes or by
//! an https URL and SHA-256, each message the page's whole set. Type set in a family they list asks
//! the font database for its face, and only then is that file fetched. The database checks what
//! arrives against the index, and the app lays the type out again.

/// The results of a sequence of requests, each in place of the one before it, whichever order they
/// arrive in: the page's last set of indexes that can be used stands, however long each one's take to
/// fetch. One that fails changes nothing, so the set before it still counts.
struct InOrder<T> {
    started: u64,
    /// The latest request whose result was used.
    used: u64,
    ready: Vec<(u64, Result<T, String>)>,
}

impl<T> Default for InOrder<T> {
    fn default() -> Self {
        InOrder { started: 0, used: 0, ready: Vec::new() }
    }
}

impl<T> InOrder<T> {
    /// A new request → its number.
    fn start(&mut self) -> u64 {
        self.started += 1;
        self.started
    }

    /// The result of request `number`.
    fn finish(&mut self, number: u64, result: Result<T, String>) {
        self.ready.push((number, result));
    }

    /// Gives `take` each result that arrived → why each that failed did. One whose later request's was
    /// used is dropped, also when it failed.
    fn use_ready(&mut self, mut take: impl FnMut(T) -> Result<(), String>) -> Vec<String> {
        let mut refused = Vec::new();
        for (number, result) in std::mem::take(&mut self.ready) {
            if number < self.used {
                continue;
            }
            match result.and_then(&mut take) {
                Ok(()) => self.used = number,
                Err(why) => refused.push(why),
            }
        }
        refused
    }
}

/// The ID of the `n`th index of a set, from 0: its source is `host:page`, then `host:page-2`, ….
fn index_id(n: usize) -> String {
    if n == 0 { "page".to_string() } else { format!("page-{}", n + 1) }
}

/// The Subresource Integrity value, `sha256-<base64>`, of a file whose SHA-256 is `sha256` in
/// hexadecimal. `None` when it isn't one.
fn integrity(sha256: &str) -> Option<String> {
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let digest: Option<Vec<u8>> = (0..64).step_by(2).map(|i| u8::from_str_radix(sha256.get(i..i + 2)?, 16).ok()).collect();
    Some(format!("sha256-{}", vectorcraft_format::base64_encode(&digest?)))
}

/// What the status line says of a face that wasn't added.
fn refused_text(family: &str, style: &str, why: &vectorcraft_text::Refusal) -> String {
    let why = match why {
        vectorcraft_text::Refusal::Fetch(why) => why.clone(),
        vectorcraft_text::Refusal::Mismatch(why) => why.to_string(),
    };
    format!("{family} {style} couldn't be loaded ({why}): its text shows in another font")
}

/// The status line for the faces (`family`, `style`, why) refused together: all of them but those
/// that type draws in all the same (`here`), from another source. `None` when that leaves none.
fn refused_status(refused: &[(String, String, vectorcraft_text::Refusal)], here: impl Fn(&str, &str) -> bool) -> Option<String> {
    let missing = refused.iter().filter(|(family, style, _)| !here(family, style));
    let lines: Vec<String> = missing.map(|(family, style, why)| refused_text(family, style, why)).collect();
    (!lines.is_empty()).then(|| lines.join("; "))
}

#[cfg(target_arch = "wasm32")]
pub(crate) use fetching::HostFonts;

#[cfg(target_arch = "wasm32")]
mod fetching {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use craft_web_host::{FontIndex, MAX_FONT_INDEX_BYTES};
    use vectorcraft_text::{FaceRequest, FontDb, FontMatch, Settled};
    use vectorcraft_ui_egui::VectorcraftApp;
    use wasm_bindgen_futures::spawn_local;

    use super::{InOrder, index_id, integrity, refused_status};
    use crate::font_download::Download;
    use crate::{font_timeout, fonts};

    /// The largest font file fetched, as for the page's other fonts (`docs/web-embed.md`).
    const MAX_FACE_BYTES: u64 = 64 << 20;

    /// Host faces fetched at once, leaving connections to the app's own requests.
    const PARALLEL: usize = 4;

    /// A set of indexes read, each with its ID.
    type Set = Vec<(String, Vec<u8>)>;

    /// A face and its file, or why it couldn't be fetched.
    type Fetched = (FaceRequest, Result<Vec<u8>, String>);

    /// The fonts the page supplies, kept across graphics restarts.
    #[derive(Clone, Default)]
    pub(crate) struct HostFonts {
        sets: Rc<RefCell<InOrder<Set>>>,
        /// The faces whose fetch ended, for the next frame.
        fetched: Rc<RefCell<Vec<Fetched>>>,
        fetching: Rc<Cell<usize>>,
    }

    impl HostFonts {
        /// The page's `fonts` message: its indexes are read in the background, and `wake` asks for a
        /// frame to take them ([`Self::take`]).
        pub(crate) fn give(&self, indexes: Vec<FontIndex>, wake: impl Fn() + 'static) {
            let number = self.sets.borrow_mut().start();
            let sets = self.sets.clone();
            spawn_local(async move {
                let read = read(indexes).await;
                sets.borrow_mut().finish(number, read);
                wake();
            });
        }

        /// Hands the font database the sets read and the faces fetched since the last frame → why each
        /// set refused was. The app lays its type out again once nothing holds its fonts.
        pub(crate) fn take(&self, app: &mut VectorcraftApp) -> Vec<String> {
            let refused = self.sets.borrow_mut().use_ready(|set| {
                FontDb::global().set_host_indexes(set).map(|_| app.note_document_fonts_changed()).map_err(|e| {
                    let why = std::error::Error::source(&e).map(|why| format!(": {why}"));
                    format!("{e}{}", why.unwrap_or_default())
                })
            });
            let mut unloaded = Vec::new();
            for (face, file) in self.fetched.take() {
                match FontDb::global().settle(&face, file) {
                    Settled::Added(1..) => app.note_document_fonts_changed(),
                    Settled::Refused(why) => {
                        log::warn!("vectorcraft-web: {} {} from the page: {why:?}", face.family, face.style);
                        unloaded.push((face.family, face.style, why));
                    }
                    // Another file gave the face already, or the app can't draw this one.
                    Settled::Added(0) => log::warn!("vectorcraft-web: {} {}: its file added no face", face.family, face.style),
                    Settled::Stale => {}
                }
            }
            let db = FontDb::global();
            // A composite font of the name is the front document's own, not the face.
            let here = |family: &str, style: &str| {
                db.composite_font(family).is_none() && db.resolve(family, style).is_some_and(|(_, found)| found == FontMatch::Exact)
            };
            if let Some(text) = refused_status(&unloaded, here) {
                app.status(text);
            }
            refused
        }

        /// Fetches the faces type has asked for, at most [`PARALLEL`] at once. The end of each calls
        /// `wake` for a frame, which hands it on and fetches the next.
        pub(crate) fn fetch_requested(&self, wake: impl Fn() + Clone + 'static) {
            for face in FontDb::global().take_face_requests(PARALLEL.saturating_sub(self.fetching.get())) {
                self.fetching.set(self.fetching.get() + 1);
                let (fonts, wake) = (self.clone(), wake.clone());
                spawn_local(async move {
                    let file = fetch_face(&face).await;
                    fonts.fetching.set(fonts.fetching.get().saturating_sub(1));
                    fonts.fetched.borrow_mut().push((face, file));
                    wake();
                });
            }
        }
    }

    async fn read(indexes: Vec<FontIndex>) -> Result<Set, String> {
        let mut set = Vec::with_capacity(indexes.len());
        for (n, index) in indexes.into_iter().enumerate() {
            let bytes = match index {
                FontIndex::Bytes(bytes) => bytes,
                FontIndex::Url { url, sha256 } => {
                    let file = Download::new(&integrity(&sha256).ok_or("its SHA-256 isn't one")?, MAX_FONT_INDEX_BYTES);
                    fetch(&url, file, MAX_FONT_INDEX_BYTES as u64).await?
                }
            };
            set.push((index_id(n), bytes));
        }
        Ok(set)
    }

    /// The face's file, from the first of its URLs that gives it.
    async fn fetch_face(face: &FaceRequest) -> Result<Vec<u8>, String> {
        let size = face.file.size;
        if size > MAX_FACE_BYTES {
            return Err(format!("its file is over {} MiB", MAX_FACE_BYTES >> 20));
        }
        let integrity = integrity(&face.file.sha256).ok_or("its SHA-256 isn't one")?;
        let mut last = "its index gives no URL for it".to_string();
        for url in &face.urls {
            let file = Download::new(&integrity, MAX_FACE_BYTES as usize).of_size(size as usize);
            match fetch(url, file, size).await {
                Ok(file) => return Ok(file),
                Err(why) => last = why,
            }
        }
        Err(last)
    }

    /// `file` from `url`, in the time a file of `size` bytes gets.
    async fn fetch(url: &str, mut file: Download, size: u64) -> Result<Vec<u8>, String> {
        fonts::fetch_listed(url, &mut file, font_timeout::for_size(size)).await.map_err(|why| format!("{url}: {why}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Uses what arrived in `sets` → the sets used and the refusals. "bad" is a set that can't be used.
    fn used(sets: &mut InOrder<&'static str>) -> (Vec<&'static str>, Vec<String>) {
        let mut used = Vec::new();
        let refused = sets.use_ready(|set| {
            if set == "bad" {
                return Err("not an index".into());
            }
            used.push(set);
            Ok(())
        });
        (used, refused)
    }

    #[test]
    fn the_last_set_stands_whatever_order_sets_arrive_in() {
        let mut sets = InOrder::default();
        let (first, second, third) = (sets.start(), sets.start(), sets.start());
        sets.finish(third, Ok("third"));
        sets.finish(first, Ok("first"));
        sets.finish(second, Err("HTTP 404".into()));
        assert_eq!(used(&mut sets), (vec!["third"], vec![]), "an earlier set's late result or failure is dropped");
        let fourth = sets.start();
        sets.finish(fourth, Ok("fourth"));
        assert_eq!(used(&mut sets), (vec!["fourth"], vec![]));
    }

    #[test]
    fn a_set_that_fails_leaves_the_one_before_it() {
        for later in [Err("HTTP 404".to_string()), Ok("bad")] {
            let why = later.clone().err().unwrap_or("not an index".into());
            let mut sets = InOrder::default();
            let (first, second) = (sets.start(), sets.start());
            sets.finish(second, later);
            assert_eq!(used(&mut sets), (vec![], vec![why]));
            sets.finish(first, Ok("first"));
            assert_eq!(used(&mut sets), (vec!["first"], vec![]));
        }
    }

    #[test]
    fn the_integrity_value_is_the_digest_in_base64() {
        // The SHA-256 of an empty file.
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(integrity(empty).as_deref(), Some("sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU="));
        assert_eq!(integrity(&empty[1..]), None);
        assert_eq!(integrity(&empty.replace('e', "x")), None);
    }

    #[test]
    fn each_index_of_a_set_has_its_own_id() {
        assert_eq!([index_id(0), index_id(1), index_id(2)], ["page", "page-2", "page-3"]);
    }

    #[test]
    fn a_refused_face_names_the_font_and_the_reason() {
        let text = refused_text("Abril Fatface", "Regular", &vectorcraft_text::Refusal::Fetch("HTTP 404".into()));
        assert!(text.contains("Abril Fatface Regular") && text.contains("HTTP 404"), "{text}");
    }

    #[test]
    fn faces_refused_together_share_a_line_but_for_those_another_source_gave() {
        let refused = ["Abril Fatface", "Noto Sans Devanagari", "Alef"]
            .map(|family| (family.to_string(), "Regular".to_string(), vectorcraft_text::Refusal::Fetch("HTTP 404".into())));
        let text = refused_status(&refused, |family, _| family == "Noto Sans Devanagari").unwrap();
        assert!(text.contains("Abril Fatface Regular") && text.contains("; Alef Regular") && !text.contains("Devanagari"), "{text}");
        assert_eq!(refused_status(&refused, |_, _| true), None);
    }
}
