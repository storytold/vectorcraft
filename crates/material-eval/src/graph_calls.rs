//! Drive nested graph cooks on a heap stack. Each suspended parent keeps its prepared
//! nodes, inputs and cache state until the child returns its actual outputs.
use crate::{Cache, Cooked, Options, graph_execution::cook_graph};
use materialcraft_core::{Graph, Package};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    future::{Future, poll_fn},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll, Waker},
};

struct Call<'a> {
    package: &'a Package,
    index: usize,
    options: Options<'a>,
    identity: usize,
}

#[derive(Default)]
pub(crate) struct GraphCalls<'a> {
    active: RefCell<BTreeSet<usize>>,
    requested: Cell<Option<Call<'a>>>,
    returned: Cell<Option<Cooked>>,
    pub(crate) properties: Arc<crate::switch_plan::PropertyCache>,
    pub(crate) digests: Arc<Mutex<crate::graph_digests::GraphDigests>>,
}

impl<'a> GraphCalls<'a> {
    pub(crate) async fn child(&self, package: &'a Package, index: usize, graph: &'a Graph, options: Options<'a>) -> Result<Cooked, String> {
        let identity = std::ptr::from_ref(graph) as usize;
        if !self.active.borrow_mut().insert(identity) {
            return Err(format!("graph `{}` uses itself through a graph instance", graph.name));
        }

        self.requested.set(Some(Call { package, index, options, identity }));
        // The driver polls this parent again only after its child has finished.
        Ok(poll_fn(|_| self.returned.take().map_or(Poll::Pending, Poll::Ready)).await)
    }
}

impl GraphCalls<'_> {
    /// Poll each child on the heap and resume its parent after the child has returned.
    async fn drive<'a, T>(&'a self, root: impl Future<Output = T>, cache: &'a Mutex<Cache>) -> T {
        type Frame<'a> = Pin<Box<dyn Future<Output = Cooked> + 'a>>;
        let mut root = std::pin::pin!(root);
        let mut stack: Vec<(usize, Frame<'_>)> = Vec::new();
        poll_fn(|cx| {
            loop {
                if let Some((identity, frame)) = stack.last_mut() {
                    if let Poll::Ready(result) = frame.as_mut().poll(cx) {
                        self.active.borrow_mut().remove(identity);
                        stack.pop();
                        self.returned.set(Some(result));
                        continue;
                    }
                } else if let Poll::Ready(result) = root.as_mut().poll(cx) {
                    return Poll::Ready(result);
                }

                let Some(call) = self.requested.take() else { return Poll::Pending };
                stack.push((call.identity, Box::pin(async move { cook_graph(call.package, call.index, &call.options, cache, self).await })));
            }
        })
        .await
    }
}

/// Cook a graph of the package, and the graphs its instances use.
pub fn cook(package: &Package, index: usize, options: &Options, cache: &Mutex<Cache>) -> Cooked {
    cook_with_digests(package, index, options, cache, Default::default(), Default::default())
}

pub(crate) fn cook_with_digests(
    package: &Package,
    index: usize,
    options: &Options<'_>,
    cache: &Mutex<Cache>,
    digests: Arc<Mutex<crate::graph_digests::GraphDigests>>,
    properties: Arc<crate::switch_plan::PropertyCache>,
) -> Cooked {
    let Some(graph) = package.graphs.get(index) else { return Cooked::default() };
    let calls = GraphCalls { digests, properties, ..GraphCalls::default() };
    calls.active.borrow_mut().insert(std::ptr::from_ref(graph) as usize);
    let future = calls.drive(cook_graph(package, index, options, cache, &calls), cache);
    // A cook waits only for the child graphs that the driver runs, so one poll finishes it
    let cooked = match std::pin::pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(cooked) => cooked,
        Poll::Pending => Cooked { canceled: true, ..Cooked::default() },
    };
    cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner).refresh_storage();
    cooked
}
