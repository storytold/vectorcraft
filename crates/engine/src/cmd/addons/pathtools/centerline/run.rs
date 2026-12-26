//! A centerline traced away from its command, off the UI thread.
use super::{COMMAND, Settings, Strokes, trace};
use crate::cmd::{bad, brushsym, edit, params::check_params};
use crate::{EngineError, Result, Session};
use serde_json::Value;
use std::sync::Arc;
use vectorcraft_doc::cancel::{self, CancelToken};
use vectorcraft_doc::{Document, NodeId, Selection};

/// What one run traces: the shapes of one version of a document, and the settings they are traced with.
#[derive(Clone)]
pub(super) struct Shapes {
    pub(super) doc: Arc<Document>,
    pub(super) roots: Vec<NodeId>,
    pub(super) settings: Settings,
}

impl PartialEq for Shapes {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.doc, &other.doc) && self.roots == other.roots && self.settings == other.settings
    }
}

/// A centerline run made away from `addon.pathtools.centerline`. [`CenterlineRun::prepare`] takes what the command
/// traces from the session, [`CenterlineRun::run`] traces it without the session, on any thread, and
/// [`CenterlineFound::hand_in`] gives the result to the command. Two runs are equal when they trace the same shapes of
/// the same document version with the same settings; `keepOriginal` does not change what is traced.
#[derive(Clone)]
pub struct CenterlineRun {
    shapes: Shapes,
    /// The `ids` it was prepared with, if any, and the objects that were selected.
    ids: Option<Value>,
    selected: Vec<NodeId>,
}

impl PartialEq for CenterlineRun {
    fn eq(&self, other: &Self) -> bool {
        self.shapes == other.shapes
    }
}

/// The art and the selection a preview in the active document starts from: those of the interaction in progress, or
/// the document's own.
fn baseline(s: &Session) -> Result<(&Arc<Document>, &Selection)> {
    let st = s.doc()?;
    Ok(st.interaction.as_ref().map_or((&st.doc, &st.selection), |it| (&it.doc, &*it.selection)))
}

impl CenterlineRun {
    /// Would [`CenterlineRun::prepare`] with `p` give this run again? Found without looking for the shapes in the
    /// document, for a check on every frame.
    pub fn is_for(&self, s: &Session, p: &Value) -> bool {
        baseline(s).is_ok_and(|(doc, selection)| {
            Arc::ptr_eq(doc, &self.shapes.doc) && selection.objects == self.selected && (self.ids.is_some() || selection.symbol_part.is_none())
        }) && p.get("ids") == self.ids.as_ref()
            && check_params(COMMAND, p).is_ok()
            && Settings::of(p).is_ok_and(|settings| settings == self.shapes.settings)
    }

    /// What a preview of the command with params `p` traces in the active document: the art and the selection of the
    /// interaction in progress, which each preview starts from, or the document's own. A key the command does not take is
    /// refused, as the command refuses it before it runs.
    pub fn prepare(s: &Session, p: &Value) -> Result<Self> {
        check_params(COMMAND, p)?;
        let settings = Settings::of(p)?;
        let (doc, selection) = baseline(s)?;
        let roots = match p.get("ids") {
            Some(ids) => {
                let ids: Option<Vec<_>> = ids.as_array().and_then(|ids| ids.iter().map(|id| id.as_u64().map(NodeId)).collect());
                let ids = ids
                    .filter(|ids| ids.iter().all(|id| doc.node(*id).is_some_and(|node| !node.is_ruler_guide())))
                    .ok_or_else(|| bad(COMMAND, "`ids` must name objects of the document"))?;
                edit::outermost(doc, ids)
            }
            None if selection.symbol_part.is_some() => return Err(brushsym::part_only()),
            None => edit::roots_in_paint_order(doc, &selection.objects),
        };
        if roots.is_empty() {
            return Err(bad(COMMAND, "select closed filled paths"));
        }
        Ok(Self { shapes: Shapes { doc: doc.clone(), roots, settings }, ids: p.get("ids").cloned(), selected: selection.objects.clone() })
    }

    /// Traces the shapes until `token` is canceled → the strokes, or why there are none.
    pub fn run(self, token: &CancelToken) -> CenterlineFound {
        let strokes = cancel::scope(token, None, || crate::guard::catch_panic(|| trace(&self.shapes)))
            .unwrap_or_else(|msg| Err(EngineError::Internal { cmd: COMMAND.into(), msg }));
        CenterlineFound { shapes: self.shapes, strokes }
    }
}

/// What a [`CenterlineRun`] traced, or the error it ended with.
pub struct CenterlineFound {
    shapes: Shapes,
    pub(super) strokes: Result<Strokes>,
}

impl CenterlineFound {
    /// Is this the result of `run`?
    pub fn answers(&self, run: &CenterlineRun) -> bool {
        self.shapes == run.shapes
    }

    /// Hand it to the next `addon.pathtools.centerline`, which applies it, or refuses with its error, when it traces the
    /// same shapes with the same settings, and otherwise traces for itself.
    pub fn hand_in(self: &Arc<Self>, s: &mut Session) {
        s.centerline_hand_off = Some(self.clone());
    }

    /// Drop what was handed in and no command took, as when the command was refused before it ran.
    pub fn drop_handed(s: &mut Session) {
        s.centerline_hand_off = None;
    }

    /// The strokes or the error for `shapes`; `None` when it traced something else.
    pub(super) fn strokes_of(&self, shapes: &Shapes) -> Option<Result<Strokes>> {
        (self.shapes == *shapes).then(|| match &self.strokes {
            Ok(strokes) => Ok(strokes.clone()),
            Err(EngineError::BadParams { cmd, msg }) => Err(bad(cmd, msg.clone())),
            Err(EngineError::Internal { cmd, msg }) => Err(EngineError::Internal { cmd: cmd.clone(), msg: msg.clone() }),
            Err(EngineError::Cancelled) => Err(EngineError::Cancelled),
            Err(other) => Err(EngineError::Other(other.to_string())),
        })
    }
}
