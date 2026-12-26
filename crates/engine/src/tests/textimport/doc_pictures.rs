//! The inline and floating pictures of a placed Word 97-2003 document (File → Place), as inline
//! graphics of its text.

use std::io::Write;

use craft_geom::Rect;
use serde_json::json;

use super::session;

include!("../support/textimport/doc_pictures.rs");
