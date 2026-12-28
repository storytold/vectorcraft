//! What the dialogs and panels of this crate use of the app's `file_asks`.

use crate::VectorcraftApp;
use craft::host::{PickRequest, Picked};
use serde_json::{Map, Value, json};

/// Whose answer a continuation is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    /// The active document when asked, made active before the continuation runs. Closing or
    /// reverting it retires the request.
    Document,
    /// The active document when asked, for a file whose bytes were made before the file dialog opened. The dialog's
    /// answer makes that document active, and goes on without it once it was closed or reverted. What a replace
    /// question allows after that goes on whatever is open.
    MadeFile,
    /// Acts on no document (an app preference, a library, a shortcut set): it goes on whatever is open.
    Free,
}

/// The first file of an Open answer as the params of an open command: `path`, or the bytes with the
/// `name` the browser gave. `None` for any other answer.
pub fn open_params(picked: &Picked) -> Option<Map<String, Value>> {
    let mut params = Map::new();
    match picked {
        Picked::Paths(paths) => {
            params.insert("path".into(), json!(paths.first()?.to_string_lossy()));
        }
        Picked::Contents(files) => {
            let (name, bytes) = files.first()?;
            params.insert("name".into(), json!(name));
            params.insert("dataBase64".into(), json!(vectorcraft_svg::base64_encode(bytes)));
        }
        _ => return None,
    }
    Some(params)
}

/// Asks for files with `request`, and runs `then` with what was picked. The answer is the reply of the command that asks.
pub(crate) fn ask(
    app: &mut VectorcraftApp,
    request: PickRequest,
    owner: Owner,
    then: impl FnOnce(&mut VectorcraftApp, Picked) -> Result<Value, String> + 'static,
) -> Value {
    app.ask_files(request, owner, Box::new(then))
}
