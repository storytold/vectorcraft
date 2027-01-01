//! Close Others and Close to the Right (`file.closeOthers`, `file.closeToTheRight`): the tabs they close, and the close
//! itself once there is nothing left to ask about ([`super`]).
//!
//! A tab shows one view of a document, and a document closes with its last view. They close the tabs that were open when
//! they were asked for: a document opened while a question or the writing of a file holds them up stays open. So does a tab
//! that moves to a floating window meanwhile, for Close to the Right.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Value, json};

use super::{Subject, Then, close_all_then, close_now, position, refuse_while_picking};
use crate::VectorcraftApp;
use crate::closed_docs::{self, By};
use crate::doc_windows::views::{TabId, Win, close_window, current, find_tab, numbers, show_window, shown, tab_id, windows};
use crate::doc_windows::{docked_windows, floats};
use crate::menus::given_index;

/// Close Others or Close to the Right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseBeside {
    /// Every tab and floating window but the one it is asked for.
    Others,
    /// The tabs after the one it is asked for, in tab order.
    ToTheRight,
}

impl CloseBeside {
    /// The command that runs it.
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Others => "file.closeOthers",
            Self::ToTheRight => "file.closeToTheRight",
        }
    }

    /// The one that command `id` runs.
    pub(crate) fn of(id: &str) -> Option<Self> {
        [Self::Others, Self::ToTheRight].into_iter().find(|close| close.id() == id)
    }

    /// Whether the engine's command closes document `i` when it is asked for document `target`.
    fn closes_document(self, i: usize, target: usize) -> bool {
        match self {
            Self::Others => i != target,
            Self::ToTheRight => i > target,
        }
    }

    /// The windows it closes when it is asked for view `view` of document `i`, or for all the views of that document.
    fn windows(self, app: &VectorcraftApp, i: usize, view: Option<u32>) -> Vec<Win> {
        let stays = |w: &Win| w.0 == i && view.is_none_or(|view| view == w.1);
        match self {
            Self::Others => windows(app).into_iter().filter(|w| !stays(w)).collect(),
            Self::ToTheRight => {
                let tabs = docked_windows(app);
                let after = tabs.iter().rposition(stays).map_or(tabs.len(), |at| at + 1);
                tabs.into_iter().skip(after).collect()
            }
        }
    }

    /// The window of document `i` that comes to the front when it is asked for all the views of that document and the
    /// current window closes: the one the document shows, or its last tab where Close to the Right finds that one floating.
    fn front_window(self, app: &VectorcraftApp, i: usize) -> Win {
        let shown = (i, shown(app, i));
        let tabs: Vec<Win> = docked_windows(app).into_iter().filter(|w| w.0 == i).collect();
        match (self, tabs.last()) {
            (Self::ToTheRight, Some(last)) if !tabs.contains(&shown) => *last,
            _ => shown,
        }
    }

    /// Whether there is anything to close when it is asked for window `w`.
    pub(crate) fn closes_any(self, app: &VectorcraftApp, w: Win) -> bool {
        !self.windows(app, w.0, Some(w.1)).is_empty()
    }

    /// Why it can't run for the current window: there is nothing to close.
    pub(crate) fn off_reason(self, app: &VectorcraftApp) -> Option<&'static str> {
        let idle = current(app).is_some_and(|w| !self.closes_any(app, w));
        idle.then_some(match self {
            Self::Others => "no other tab is open",
            Self::ToTheRight => "no tab is after the current one",
        })
    }
}

/// Runs `close` with the params `p`, for view `view` of document `index`. Without `view` all the views of document
/// `index` stay, and without `index` it is asked for the current document, and for its current view without either.
/// Returns `{closed}`, the number of tabs and floating windows that closed, or what it waits for, as Close All does.
pub(crate) fn close_beside(app: &mut VectorcraftApp, close: CloseBeside, p: &Value) -> Result<Value, String> {
    crate::menus::only_params(p, &["index", "view"])?;
    let (index, view) = (given_index(p, "index")?, given_index(p, "view")?);
    refuse_while_picking(app)?;
    app.sync_views();
    let i = index.or(app.session.active_index()).ok_or("no document open")?;
    let view = match view {
        Some(view) => Some(u32::try_from(view).map_err(|_| "no such document")?),
        None => index.is_none().then(|| shown(app, i)),
    };
    let target = tab_id(app, view.map_or_else(|| close.front_window(app, i), |view| (i, view))).ok_or("no such document")?;
    let closes: HashSet<TabId> = close.windows(app, i, view).into_iter().filter_map(|w| tab_id(app, w)).collect();
    if closes.is_empty() {
        return Ok(json!({ "closed": 0 }));
    }
    let by = By::now(app);
    close_all_then(app, Then::CloseTabs(Arc::new(Tabs { close, target, whole: view.is_none(), closes })), by)
}

/// The tabs that Close Others or Close to the Right closes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Tabs {
    close: CloseBeside,
    /// The tab it was asked for, which stays open.
    target: TabId,
    /// Whether it was asked for the whole document of that tab, whose other tabs stay open too.
    whole: bool,
    closes: HashSet<TabId>,
}

impl Tabs {
    /// Whether window `w` is one of them. Close to the Right leaves one that floats by now.
    pub(super) fn has(&self, app: &VectorcraftApp, w: Win) -> bool {
        let stays = self.close == CloseBeside::ToTheRight && floats(app, w);
        !stays && tab_id(app, w).is_some_and(|id| self.closes.contains(&id))
    }

    /// Whether document `i` closes with them: none of its views stays open.
    fn closes_at(&self, app: &VectorcraftApp, i: usize) -> bool {
        let views = numbers(app, i);
        !views.is_empty() && views.into_iter().all(|n| self.has(app, (i, n)))
    }

    /// Whether the document `uid` closes with them.
    pub(super) fn closes(&self, app: &VectorcraftApp, uid: u64) -> bool {
        position(app, uid).is_some_and(|i| self.closes_at(app, i))
    }

    /// The documents that close with them, in tab order.
    pub(super) fn documents(&self, app: &VectorcraftApp) -> Vec<u64> {
        let open = app.session.documents().iter().enumerate();
        open.filter(|(i, _)| self.closes_at(app, *i)).map(|(_, d)| d.uid).collect()
    }

    /// Whether what the close `subject` closes is all among them. Close All and Quit close every tab, later ones too.
    pub(super) fn cover(&self, app: &VectorcraftApp, subject: &Subject) -> bool {
        match subject {
            (Then::CloseTabs(others), None) => windows(app).into_iter().all(|w| !others.has(app, w) || self.has(app, w)),
            (_, uid) => uid.is_some_and(|uid| self.closes(app, uid)),
        }
    }
}

/// Closes `tabs` without asking about their documents, and returns `{closed}`. Document `front` is in front afterwards,
/// or the tab the close was asked for when there is no `front`.
pub(super) fn close_tabs(app: &mut VectorcraftApp, tabs: &Tabs, front: Option<u64>, by: &By) -> Result<Value, String> {
    // What stays comes to the front first, so that no tab is shown only to be closed.
    show_kept(app, tabs, front);
    let closing: Vec<Win> = windows(app).into_iter().filter(|w| tabs.has(app, *w)).collect();
    let (whole, views): (Vec<Win>, Vec<Win>) = closing.iter().partition(|w| tabs.closes_at(app, w.0));
    for w in views {
        close_window(app, w)?;
    }
    let mut documents: Vec<usize> = whole.into_iter().map(|w| w.0).collect();
    documents.dedup();
    close_documents(app, tabs, &documents, front, by)?;
    Ok(json!({ "closed": closing.len() }))
}

/// Puts document `front` in front, or the tab that the close of `tabs` was asked for when there is none.
fn show_kept(app: &mut VectorcraftApp, tabs: &Tabs, front: Option<u64>) {
    if let Some(i) = front.and_then(|uid| position(app, uid)) {
        if app.session.active_index() != Some(i) {
            crate::chrome::show_document(app, i);
        }
    } else if let Some(target) = find_tab(app, tabs.target).filter(|target| current(app) != Some(*target)) {
        show_window(app, target);
    }
}

/// Closes `documents`, which are in tab order. Where the engine's command closes the same ones, that command runs, so
/// the journal and an action that is being recorded get the one step that was asked for. The step has no parameters when
/// the close was asked for the current window alone, with its document `front` in front, and otherwise the `index` of the
/// document it was asked for.
fn close_documents(app: &mut VectorcraftApp, tabs: &Tabs, documents: &[usize], front: Option<u64>, by: &By) -> Result<(), String> {
    if documents.is_empty() {
        return Ok(());
    }
    let open = 0..app.session.documents().len();
    let same = |target: &usize| open.filter(|i| tabs.close.closes_document(*i, *target)).eq(documents.iter().copied());
    let Some(target) = position(app, tabs.target.0).filter(same) else {
        for i in documents.iter().rev() {
            close_now(app, *i, None, by)?;
        }
        return Ok(());
    };
    let for_current = !tabs.whole && front == Some(tabs.target.0) && current(app) == find_tab(app, tabs.target);
    let p = if for_current { json!({}) } else { json!({ "index": target }) };
    let r = closed_docs::closing(app, by, None, |session| session.execute(tabs.close.id(), &p));
    app.sync_views();
    r.map(drop).map_err(|e| e.to_string())
}
