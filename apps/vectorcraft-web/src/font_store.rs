//! Keeps the fonts of Type › Add Font Files… in the browser's IndexedDB
//! ([`vectorcraft_ui_egui::kept_fonts`]), which the tabs of the site share. The records are those
//! of `font_records`.
//!
//! Each request opens the database, works in one transaction and closes it, so no tab holds the
//! database while another needs it, and a font is written or removed as a whole. A transaction ends
//! as soon as no request of it is pending, so between its requests only their answers are awaited.

use std::future::Future;

use js_sys::{Array, Promise, Uint8Array};
use vectorcraft_ui_egui::kept_fonts::{Answer, KeptFont, KeptFontStore};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{IdbDatabase, IdbObjectStore, IdbRequest, IdbTransaction, IdbTransactionMode};

use crate::font_records::{Description, describe, described, reason, sort_out};

const DATABASE: &str = "vectorcraft-fonts";
const VERSION: u32 = 1;
/// The object store of the descriptions, and that of the bytes.
const DESCRIPTIONS: &str = "descriptions";
const BYTES: &str = "bytes";

/// The browser's IndexedDB.
pub struct BrowserFonts;

impl KeptFontStore for BrowserFonts {
    fn list(&self, done: Answer<Vec<KeptFont>>) {
        answer(done, async {
            let work = Work::begin(IdbTransactionMode::Readwrite).await?;
            let descriptions = work.descriptions().await?;
            let bytes = array(&work.bytes.get_all_keys().map_err(why)?).await?;
            let bytes: Vec<_> = bytes.iter().filter_map(|key| key.as_string()).collect();
            let (fonts, damaged) = sort_out(&descriptions, &bytes);
            for digest in &damaged {
                log::warn!("kept fonts: the record {digest} is incomplete");
                work.delete(digest)?;
            }
            work.finish().await?;
            Ok(fonts)
        });
    }

    fn read(&self, font: &KeptFont, done: Answer<Option<Vec<u8>>>) {
        let font = font.clone();
        answer(done, async move {
            let work = Work::begin(IdbTransactionMode::Readonly).await?;
            work.read(&font).await
        });
    }

    fn write(&self, font: &KeptFont, bytes: &[u8], done: Answer<()>) {
        // Copied out of the app's memory at once.
        let (font, bytes) = (font.clone(), Uint8Array::from(bytes));
        answer(done, async move {
            let work = Work::begin(IdbTransactionMode::Readwrite).await?;
            let text = describe(&font, &work.descriptions().await?);
            let key = JsValue::from_str(&font.digest);
            work.descriptions.put_with_key(&JsValue::from_str(&text), &key).map_err(why)?;
            work.bytes.put_with_key(&bytes, &key).map_err(why)?;
            work.finish().await
        });
    }

    fn remove(&self, digest: &str, done: Answer<()>) {
        let digest = digest.to_owned();
        answer(done, async move {
            let work = Work::begin(IdbTransactionMode::Readwrite).await?;
            work.delete(&digest)?;
            work.finish().await
        });
    }

    fn clear(&self, done: Answer<()>) {
        answer(done, async {
            let work = Work::begin(IdbTransactionMode::Readwrite).await?;
            work.descriptions.clear().map_err(why)?;
            work.bytes.clear().map_err(why)?;
            work.finish().await
        });
    }

    fn discard_damaged(&self, font: &KeptFont, done: Answer<()>) {
        let digest = font.digest.clone();
        answer(done, async move {
            let work = Work::begin(IdbTransactionMode::Readwrite).await?;
            let sound = match described(&digest, &work.descriptions().await?) {
                Some(font) => work.read(&font).await?.is_some_and(|bytes| font.is_sound(&bytes)),
                None => false,
            };
            if !sound {
                work.delete(&digest)?;
            }
            work.finish().await
        });
    }
}

/// Runs `work` off this call, hands its result to `done` and wakes the app.
fn answer<T: 'static>(done: Answer<T>, work: impl Future<Output = Result<T, String>> + 'static) {
    wasm_bindgen_futures::spawn_local(async move {
        done(work.await);
        crate::api::repaint();
    });
}

/// The open database and one transaction over both object stores. Dropping it closes the database, and
/// undoes a transaction that [`Work::finish`] has not seen end, so an error leaves no half record.
struct Work {
    database: IdbDatabase,
    transaction: IdbTransaction,
    /// Resolves with the event that ended the transaction.
    ended: Promise,
    descriptions: IdbObjectStore,
    bytes: IdbObjectStore,
}

impl Drop for Work {
    fn drop(&mut self) {
        // An error for a transaction that has ended, which needs no undoing.
        let _ = self.transaction.abort();
        self.database.close();
    }
}

impl Work {
    async fn begin(mode: IdbTransactionMode) -> Result<Self, String> {
        let database = open().await?;
        let names = Array::of2(&JsValue::from_str(DESCRIPTIONS), &JsValue::from_str(BYTES));
        let parts = database.transaction_with_str_sequence_and_mode(&names, mode).and_then(|transaction| {
            let (descriptions, bytes) = (transaction.object_store(DESCRIPTIONS)?, transaction.object_store(BYTES)?);
            Ok((transaction, descriptions, bytes))
        });
        let (transaction, descriptions, bytes) = match parts {
            Ok(parts) => parts,
            Err(e) => {
                database.close();
                return Err(why(e));
            }
        };
        let ended = Promise::new(&mut |resolve, _| {
            transaction.set_oncomplete(Some(&resolve));
            transaction.set_onabort(Some(&resolve));
        });
        Ok(Work { database, transaction, ended, descriptions, bytes })
    }

    /// Waits until everything asked for is stored. A transaction the browser ends early (a full
    /// store) changes nothing and is an error.
    async fn finish(self) -> Result<(), String> {
        let event: web_sys::Event = JsFuture::from(self.ended.clone()).await.map_err(why)?.unchecked_into();
        if event.type_() == "complete" {
            return Ok(());
        }
        Err(self.transaction.error().map_or_else(|| reason("").to_owned(), |e| why(e.into())))
    }

    fn delete(&self, digest: &str) -> Result<(), String> {
        let key = JsValue::from_str(digest);
        self.descriptions.delete(&key).map_err(why)?;
        self.bytes.delete(&key).map_err(why)?;
        Ok(())
    }

    /// Every stored description.
    async fn descriptions(&self) -> Result<Vec<Description>, String> {
        // Asked for together: both answers are in the order of the keys.
        let (keys, texts) = (self.descriptions.get_all_keys().map_err(why)?, self.descriptions.get_all().map_err(why)?);
        let (keys, texts) = (array(&keys).await?, array(&texts).await?);
        Ok(keys.iter().zip(texts.iter()).filter_map(|(key, text)| Some((key.as_string()?, text.as_string()))).collect())
    }

    /// Returns the stored bytes of `font`, or `None` if the record is missing. An invalid
    /// description or a size mismatch returns an empty vector without copying the stored bytes.
    async fn read(&self, font: &KeptFont) -> Result<Option<Vec<u8>>, String> {
        let request = self.bytes.get(&JsValue::from_str(&font.digest)).map_err(why)?;
        let value = result(&request).await?;
        if value.is_undefined() {
            return Ok(None);
        }
        let whole = value.dyn_into::<Uint8Array>().ok().filter(|bytes| bytes.length() as usize == font.size && font.has_valid_description());
        Ok(Some(whole.map(|bytes| bytes.to_vec()).unwrap_or_default()))
    }
}

/// Opens the database and makes its object stores the first time.
async fn open() -> Result<IdbDatabase, String> {
    let factory = web_sys::window().and_then(|window| window.indexed_db().ok().flatten()).ok_or_else(|| reason("").to_owned())?;
    let request = factory.open_with_u32(DATABASE, VERSION).map_err(why)?;
    let upgrade = {
        let request = request.clone();
        Closure::<dyn FnMut()>::new(move || {
            let Ok(database) = request.result().map(|database| database.unchecked_into::<IdbDatabase>()) else { return };
            for name in [DESCRIPTIONS, BYTES] {
                if let Err(e) = database.create_object_store(name) {
                    log::warn!("kept fonts: {}", why(e));
                }
            }
        })
    };
    request.set_onupgradeneeded(Some(upgrade.as_ref().unchecked_ref()));
    let database = result(&request).await;
    // Held until the database is open, after which it is not called.
    drop(upgrade);
    Ok(database?.unchecked_into())
}

/// Waits for the answer of `request`.
async fn result(request: &IdbRequest) -> Result<JsValue, String> {
    let settled = Promise::new(&mut |resolve, reject| {
        request.set_onsuccess(Some(&resolve));
        request.set_onerror(Some(&reject));
    });
    match JsFuture::from(settled).await {
        Ok(_) => request.result().map_err(why),
        Err(_) => Err(request.error().ok().flatten().map_or_else(|| reason("").to_owned(), |e| why(e.into()))),
    }
}

async fn array(request: &IdbRequest) -> Result<Array, String> {
    Ok(result(request).await?.unchecked_into())
}

/// The message for the user of the error `e`, whose details go to the console.
fn why(e: JsValue) -> String {
    log::warn!("kept fonts: {e:?}");
    let name = e.dyn_ref::<web_sys::DomException>().map(web_sys::DomException::name).unwrap_or_default();
    reason(&name).to_owned()
}
