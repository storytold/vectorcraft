//! Art made into clipping paths.

use vectorcraft_color::Paint;
use vectorcraft_doc::{Appearance, Node, NodeKind};
use vectorcraft_engine_base::{EngineError, Result};

/// Turn path, compound path or text `c` into a clipping path (its paint goes).
pub fn as_clipping_path(c: &mut Node) -> Result<()> {
    check_clipping_path(c)?;
    mark_clipping_path(c);
    Ok(())
}

pub fn mark_clipping_path(c: &mut Node) {
    unpaint(c);
    c.set_clipping_path(true);
}

pub fn is_clipping_path_kind(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Text(_))
}

pub fn check_clipping_path(n: &Node) -> Result<()> {
    if is_clipping_path_kind(n) {
        Ok(())
    } else {
        Err(EngineError::Other("the top object must be a path, compound path or text object to use as a clipping mask".into()))
    }
}

/// Take away the paint of path, compound path or text `c`: its fills and strokes, and its
/// characters' fill and stroke colors.
pub fn unpaint(c: &mut Node) {
    c.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    if let NodeKind::Text(t) = &mut c.kind {
        for r in &mut t.runs {
            (r.style.fill, r.style.stroke) = (Paint::None, Paint::None);
        }
    }
}
