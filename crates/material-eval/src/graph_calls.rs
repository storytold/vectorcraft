//! Drive nested graph cooks on a heap stack. Each suspended parent keeps its prepared
//! nodes, inputs and cache state until the child returns its actual outputs.
use crate::{Cache, Cooked, Options, graph_execution::cook_graph};
use materialcraft_core::{Graph, Package};
#[cfg(not(target_arch = "wasm32"))]
use std::task::{Context, Waker};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    future::{Future, poll_fn},
    pin::Pin,
    sync::{Arc, Mutex},
    task::Poll,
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
    pub(crate) slice_ms: Option<f64>,
    deadline: Cell<f64>,
    pub(crate) history_generation: std::cell::OnceCell<u64>,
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
    pub(crate) fn for_graph(
        graph: &Graph,
        stack: &[usize],
        digests: Arc<Mutex<crate::graph_digests::GraphDigests>>,
        properties: Arc<crate::switch_plan::PropertyCache>,
    ) -> Self {
        let calls = Self { digests, properties, ..Self::default() };
        calls.active.borrow_mut().extend(stack.iter().copied().chain([std::ptr::from_ref(graph) as usize]));
        calls
    }

    /// Poll each child on the heap and resume its parent after the child has returned.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn finish<'a, T>(&'a self, root: impl Future<Output = T>, cache: &'a Mutex<Cache>) -> Option<T> {
        let future = self.drive(root, cache);
        match std::pin::pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(result) => Some(result),
            Poll::Pending => None,
        }
    }

    pub(crate) fn sliced(&self) -> bool {
        self.slice_ms.is_some()
    }

    /// Return control to the host at a node or kernel checkpoint once its frame budget expires.
    pub(crate) async fn checkpoint(&self) {
        let Some(slice) = self.slice_ms else { return };
        if crate::now_ms() < self.deadline.get() {
            return;
        }
        let mut resumed = false;
        poll_fn(|cx| {
            if std::mem::replace(&mut resumed, true) {
                Poll::Ready(())
            } else {
                cx.waker().wake_by_ref();
                Poll::Pending
            }
        })
        .await;
        self.deadline.set(crate::now_ms() + slice);
    }

    pub(crate) async fn drive<'a, T>(&'a self, root: impl Future<Output = T>, cache: &'a Mutex<Cache>) -> T {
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

pub fn cook(package: &Package, index: usize, options: &Options, cache: &Mutex<Cache>) -> Cooked {
    pollster::block_on(cook_with_slices(package, index, options, cache, None))
}

/// Cook on the caller's executor. A slice yields between nodes and nested instances.
pub async fn cook_with_slices(package: &Package, index: usize, options: &Options<'_>, cache: &Mutex<Cache>, slice_ms: Option<f64>) -> Cooked {
    cook_with_digests(package, index, options, cache, slice_ms, Default::default(), Default::default()).await
}

pub(crate) async fn cook_with_digests(
    package: &Package,
    index: usize,
    options: &Options<'_>,
    cache: &Mutex<Cache>,
    slice_ms: Option<f64>,
    digests: Arc<Mutex<crate::graph_digests::GraphDigests>>,
    properties: Arc<crate::switch_plan::PropertyCache>,
) -> Cooked {
    let Some(graph) = package.graphs.get(index) else { return Cooked::default() };
    let mut calls = GraphCalls::for_graph(graph, &options.graph_stack, digests, properties);
    calls.slice_ms = slice_ms;
    if let Some(slice) = slice_ms {
        calls.deadline.set(crate::now_ms() + slice);
    }
    let work = Mutex::default();
    let mut measured;
    let options = if options.blur_executor.is_some() || options.editor.is_some() {
        measured = Options { device_work: Some(&work), ..options.clone() };
        measured.bind_preview_sampling();
        &measured
    } else {
        options
    };
    let mut cooked = calls.drive(cook_graph(package, index, options, cache, &calls), cache).await;
    cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner).refresh_storage();
    cooked.gpu_work = work.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner);
    cooked
}
