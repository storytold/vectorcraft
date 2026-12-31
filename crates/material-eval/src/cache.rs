use crate::expandable_plane::{ExpandablePlane, allocation};
use crate::{NodeOutput, ResolvedBaseParameters};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

const MAX_ENTRIES: usize = 8192;

#[derive(Clone)]
pub(crate) struct CachedOutputs {
    pub values: Arc<Vec<NodeOutput>>,
    pub bases: Option<Arc<[ResolvedBaseParameters]>>,
}

/// LRU cache of node outputs, bounded by bytes
pub struct Cache {
    entries: HashMap<u64, (CachedOutputs, usize, u64)>,
    // Oldest first. Repeated hits append cheaply and stale stamps are discarded in batches.
    recency: VecDeque<(u64, u64)>,
    // Each reference is owned by an entry, so a live plane address cannot be recycled
    plane_refs: HashMap<usize, usize>,
    expandable: HashMap<usize, ExpandablePlane>,
    // A large export must not displace a displayed plane merely because two keys share low bits.
    live: HashMap<u64, crate::weak_outputs::WeakOutputs>,
    live_order: VecDeque<u64>,
    bytes: usize,
    material_bytes: usize,
    cap: usize,
    pub(crate) generation: u64,
    tick: u64,
    pub(crate) input_hashes: HashMap<usize, crate::input_fingerprint::InputFingerprint>,
    pub(crate) graph_hashes: HashMap<usize, (std::sync::Weak<materialcraft_core::GraphData>, u64)>,
}

#[cfg(test)]
#[path = "cache.test.rs"]
mod tests;

impl Default for Cache {
    fn default() -> Self {
        // Active graph results are retained separately; history must not reserve a gigabyte
        Cache::new((Self::DEFAULT_MIB as usize) << 20)
    }
}

impl Cache {
    pub const DEFAULT_MIB: u32 = 256;

    pub fn new(cap_bytes: usize) -> Cache {
        Cache {
            entries: HashMap::new(),
            recency: VecDeque::new(),
            plane_refs: HashMap::new(),
            expandable: HashMap::new(),
            live: HashMap::new(),
            live_order: VecDeque::new(),
            bytes: 0,
            material_bytes: 0,
            cap: cap_bytes,
            generation: 0,
            tick: 0,
            input_hashes: HashMap::new(),
            graph_hashes: HashMap::new(),
        }
    }

    pub fn bytes(&self) -> usize {
        self.material_bytes + self.bytes + self.expandable.values().map(|plane| plane.growth().0).sum::<usize>()
    }

    /// All material graphs in a replacement preview share the same host memory allowance.
    pub fn material_budget(&self) -> usize {
        self.cap
    }

    /// The displayed preview owns its planes, so only the remaining space can retain history.
    pub fn set_material_bytes(&mut self, bytes: usize) {
        self.material_bytes = bytes;
        self.trim(MAX_ENTRIES);
    }

    /// Apply a new history budget without discarding newer results that still fit.
    pub fn set_limit(&mut self, bytes: usize) {
        self.cap = bytes;
        if bytes == 0 {
            self.clear();
        } else {
            self.refresh_storage();
            self.trim(MAX_ENTRIES);
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn limit(&self) -> usize {
        self.cap.saturating_sub(self.material_bytes)
    }

    pub(crate) fn enabled(&self) -> bool {
        self.limit() != 0
    }

    pub fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.entries.clear();
        self.recency.clear();
        self.plane_refs.clear();
        self.expandable.clear();
        self.live.clear();
        self.live_order.clear();
        self.input_hashes.clear();
        self.graph_hashes.clear();
        self.bytes = 0;
    }

    pub(crate) fn get(&mut self, key: u64) -> Option<CachedOutputs> {
        self.tick = self.tick.saturating_add(1);
        let tick = self.tick;
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.2 = tick;

            // Prefer a live device plane to uploading its history copy
            let outputs = self
                .live
                .get(&key)
                .and_then(crate::weak_outputs::WeakOutputs::upgrade)
                .filter(|live| matches!(live.values.as_slice(), [NodeOutput::Device(_)]))
                .unwrap_or_else(|| entry.0.clone());
            self.touch(key);
            return Some(outputs);
        }

        self.live.get(&key)?.upgrade()
    }

    pub(crate) fn put(&mut self, key: u64, outputs: Arc<Vec<NodeOutput>>, bases: Option<Arc<[ResolvedBaseParameters]>>) {
        if !self.enabled() {
            return;
        }
        let outputs = if outputs.iter().any(|output| matches!(output, NodeOutput::Device(_) | NodeOutput::DeviceValue(_))) {
            self.remove(key);
            let live = CachedOutputs { values: outputs, bases: bases.clone() };
            self.remember_live(key, &live);

            // Leave room for other history entries and never trigger a download for undo
            const MIN_HISTORY_IMAGES: usize = 32;

            let [NodeOutput::Device(image)] = live.values.as_slice() else { return };
            let Some(host) = image.ready_host() else { return };
            if allocation(host).1 > self.limit() / MIN_HISTORY_IMAGES {
                return;
            }

            Arc::new(vec![NodeOutput::Image(host.clone())])
        } else {
            outputs
        };
        let local = outputs.iter().fold(bases.as_deref().map_or(0, std::mem::size_of_val), |size, output| size.saturating_add(output.value_bytes()));
        let mut standalone = local;
        let mut planes = Vec::new();
        for plane in outputs.iter().flat_map(NodeOutput::planes) {
            let (owner, bytes, can_grow) = allocation(plane);
            let id = owner.as_ptr().cast::<()>() as usize;
            if !planes.iter().any(|&(other, _, _)| id == other) {
                standalone = standalone.saturating_add(bytes);
                planes.push((id, bytes, can_grow.then(|| plane.clone())));
            }
        }
        self.remove(key);
        if outputs.is_empty() || standalone == 0 {
            return;
        }
        let entry = CachedOutputs { values: outputs, bases };
        if standalone > self.limit() {
            self.remember_live(key, &entry);
            return;
        }

        // Claim the new entry's references before evicting a bridge that shares its plane
        self.bytes += local;
        for (id, bytes, growing) in planes {
            let refs = self.plane_refs.entry(id).or_default();
            if *refs == 0 {
                self.bytes += bytes;
                if let Some(image) = growing {
                    self.expandable.insert(id, ExpandablePlane { image, charged: bytes });
                }
            }
            *refs += 1;
        }
        self.trim(MAX_ENTRIES - 1);
        self.tick = self.tick.saturating_add(1);
        self.entries.insert(key, (entry, local, self.tick));
        self.touch(key);
    }

    /// Charge any float views opened by other owners since the last cook or budget change.
    pub(crate) fn refresh_storage(&mut self) {
        self.expandable.retain(|_, plane| {
            let (extra, can_grow) = plane.growth();
            self.bytes += extra;
            plane.charged += extra;
            can_grow
        });
        if self.bytes > self.limit() {
            self.trim(MAX_ENTRIES);
        }
    }

    fn touch(&mut self, key: u64) {
        // At most two stamps per live entry on average, with a small floor for tiny histories.
        if self.recency.len() >= 2 * self.entries.len().max(32) {
            self.recency.retain(|&(tick, key)| self.entries.get(&key).is_some_and(|entry| entry.2 == tick));
        }
        self.recency.push_back((self.tick, key));
    }

    fn remember_live(&mut self, key: u64, outputs: &CachedOutputs) {
        let Some(hint) = crate::weak_outputs::WeakOutputs::from_live(outputs) else { return };
        if let Some(existing) = self.live.get_mut(&key) {
            // An export may own an equivalent plane only until its files are written.
            // Keep the existing owner's result as long as its ports can still be borrowed.
            if !existing.is_live() {
                *existing = hint;
            }
            return;
        }
        if self.live_order.len() == MAX_ENTRIES
            && let Some(oldest) = self.live_order.pop_front()
        {
            self.live.remove(&oldest);
        }
        self.live_order.push_back(key);
        self.live.insert(key, hint);
    }

    fn trim(&mut self, max_entries: usize) {
        while self.bytes > self.limit() || self.entries.len() > max_entries {
            let Some((tick, oldest_key)) = self.recency.pop_front() else { break };
            if self.entries.get(&oldest_key).is_some_and(|entry| entry.2 == tick)
                && let Some(outputs) = self.remove(oldest_key)
            {
                self.remember_live(oldest_key, &outputs);
            }
        }
    }

    fn remove(&mut self, key: u64) -> Option<CachedOutputs> {
        let (entry, local, _) = self.entries.remove(&key)?;
        self.bytes -= local;
        let mut seen = Vec::new();
        for plane in entry.values.iter().flat_map(NodeOutput::planes) {
            let (owner, bytes, _) = allocation(plane);
            let id = owner.as_ptr().cast::<()>() as usize;
            if seen.contains(&id) {
                continue;
            }
            seen.push(id);
            if let Some(refs) = self.plane_refs.get_mut(&id) {
                *refs -= 1;
                if *refs == 0 {
                    self.plane_refs.remove(&id);
                    self.bytes -= self.expandable.remove(&id).map_or(bytes, |plane| plane.charged);
                }
            }
        }
        Some(entry)
    }
}
