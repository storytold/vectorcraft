use super::lookup::faces_of;
use super::map::BuilderMap;
#[cfg(not(target_arch = "wasm32"))]
use super::source::ReadSettings;
use super::source::{ArtSource, BACKGROUND_SEGMENTS, Inputs};
use super::{Arc, Document, NodeId, Point, ReadArt, Receiver, ToolContext, TryRecvError, po};
use crate::select::hover_inputs;

/// What a [`RegionCache`] map was built for: the document's address and revision, the selected ids,
/// whether filled open paths count as closed, and the fonts, plug-ins and placed files as they were
/// ([`hover_inputs`]).
pub(super) type CacheKey = (usize, (u64, u64), Vec<NodeId>, bool, (u64, u64), bool);

/// A map being built on another thread: the key it is for, the art it is built from, and the channel
/// it arrives on.
pub(super) struct Pending {
    pub(super) key: CacheKey,
    pub(super) source: Arc<ArtSource>,
    pub(super) done: Receiver<Built>,
}

/// A map and what it was built from.
#[derive(Clone, Default)]
pub(super) struct Built {
    /// The map, which the Shape Builder's merge command takes too ([`Tool::shape_builder_map`]).
    pub(super) map: Arc<BuilderMap>,
    pub(super) inputs: Arc<Inputs>,
}

/// The art for a key without a map, and its inputs when they were read already.
struct Found {
    source: Arc<ArtSource>,
    inputs: Option<Inputs>,
}

/// The planar map of the current selection, cached by its [`CacheKey`]. When the selected art did not
/// change with the document's identity or revision (a view setting, a preference, a copy of the
/// document), or with the fonts, plug-ins and placed files, the map is kept under the new key
/// ([`RegionCache::rekey`]).
#[derive(Default)]
pub(super) struct RegionCache {
    pub(super) key: Option<CacheKey>,
    pub(super) built: Built,
    /// The art the map was built from.
    source: Option<Arc<ArtSource>>,
    /// Live Paint faces (every path an edge, filled or not) rather than Shape Builder regions.
    live: bool,
    /// Gap Detection distance; changing tool options invalidates the cache.
    pub(super) gap: f64,
    /// Include Live Blends as their evaluated steps; changing it invalidates the cache.
    pub(super) live_blends: bool,
    /// The last key whose art [`Self::rekey`] compared with the map's.
    compared: Option<CacheKey>,
    /// The map being built on another thread, if any.
    pub(super) pending: Option<Pending>,
    /// The key of the last map whose build on another thread failed.
    failed: Option<CacheKey>,
    /// How many times the map has been built.
    #[cfg(test)]
    pub(super) builds: usize,
    /// How many of those builds ran on another thread.
    #[cfg(test)]
    pub(super) background: usize,
}

/// What a map is built from, on this thread or another.
struct Job {
    found: Found,
    /// The last map, which stays when the inputs are the ones it was built from.
    last: Option<Built>,
    live: bool,
    gap: f64,
}

impl Job {
    /// Reads the inputs unless they were read already, and builds the map of them: Live Paint faces
    /// with `live`, else the Shape Builder map with its edges, closing gaps up to `gap`.
    fn build(self) -> Built {
        let inputs = self.found.inputs.unwrap_or_else(|| self.found.source.read());
        if let Some(last) = self.last.filter(|last| *last.inputs == inputs) {
            return last;
        }
        let shapes = inputs.shapes.clone();
        let map = if self.live {
            let regions = if shapes.is_empty() { vec![] } else { faces_of(po::live_paint(&shapes).0) };
            BuilderMap { regions, ..Default::default() }
        } else {
            BuilderMap::of_shapes(shapes, true, self.gap).without_clip_edges(inputs.clip_inputs.clone())
        };
        Built { map: Arc::new(map), inputs: Arc::new(inputs) }
    }
}

/// Runs `job` on a new thread; None when no thread starts.
#[cfg(not(target_arch = "wasm32"))]
fn spawn_build(job: Job) -> Option<Receiver<Built>> {
    let (tx, done) = std::sync::mpsc::channel();
    let settings = ReadSettings::here();
    #[cfg(feature = "testing")]
    let gate = super::testing::take(super::testing::Work::Map);
    #[cfg(test)]
    let tell = super::background_finished().tell();
    let spawned = std::thread::Builder::new().name("vectorcraft-region-map".into()).spawn(move || {
        // The sender goes first, so the count comes after the result or the build's failure.
        #[cfg(test)]
        let (_tell, tx) = (tell, tx);
        #[cfg(feature = "testing")]
        if let Some(gate) = gate {
            gate.wait();
        }
        let source = Arc::clone(&job.found.source);
        let built = settings.run(&source.doc, || job.build());
        // The tool may have dropped the receiver meanwhile (another tool, another selection).
        let _ = tx.send(built);
    });
    spawned.is_ok().then_some(done)
}

/// The web build has no threads.
#[cfg(target_arch = "wasm32")]
fn spawn_build(_job: Job) -> Option<Receiver<Built>> {
    None
}

impl RegionCache {
    pub(super) fn live_paint() -> Self {
        Self { live: true, ..Default::default() }
    }

    pub(super) fn key_for(cx: &ToolContext, open_filled_as_closed: bool) -> CacheKey {
        Self::key_for_with(cx, open_filled_as_closed, false)
    }

    pub(super) fn key_for_with(cx: &ToolContext, open_filled_as_closed: bool, live_blends: bool) -> CacheKey {
        (cx.doc as *const Document as usize, cx.revision, cx.selection.objects.clone(), open_filled_as_closed, hover_inputs(), live_blends)
    }

    fn current_key(&self, cx: &ToolContext, open_filled_as_closed: bool) -> CacheKey {
        Self::key_for_with(cx, open_filled_as_closed, self.live_blends)
    }

    /// Is the map the one for the document's revision and the selection of `cx`? Also in a copy of
    /// the document at that revision (a save stamps its dates on a copy).
    pub(super) fn is_current(&self, cx: &ToolContext, open_filled_as_closed: bool) -> bool {
        let same = |k: &CacheKey| {
            (k.1, k.3, k.5) == (cx.revision, open_filled_as_closed, self.live_blends) && k.2 == cx.selection.objects && !self.outside_changed()
        };
        self.key.as_ref().is_some_and(same)
    }

    /// Did the fonts, plug-ins or placed files change since the map was made, where its art depends on
    /// them ([`ArtSource::reads_outside`])?
    pub(super) fn outside_changed(&self) -> bool {
        self.source.as_ref().is_some_and(|s| s.reads_outside()) && self.key.as_ref().is_some_and(|k| k.4 != hover_inputs())
    }

    /// The art of the selection of `cx`, not read yet.
    fn found(&self, cx: &ToolContext, open_filled_as_closed: bool) -> Found {
        Found { source: Arc::new(ArtSource::new_with(cx, self.live, open_filled_as_closed, self.live_blends)), inputs: None }
    }

    fn job(&self, found: Found) -> Job {
        // Without a key, an option put the map away: it is for other settings.
        Job { found, last: self.key.is_some().then(|| self.built.clone()), live: self.live, gap: self.gap }
    }

    fn install(&mut self, key: CacheKey, source: Arc<ArtSource>, built: Built) {
        #[cfg(test)]
        if !Arc::ptr_eq(&self.built.map, &built.map) {
            self.builds += 1;
        }
        self.built = built;
        self.source = Some(source);
        self.key = Some(key);
    }

    /// Forgets the map and any map being built (the tool options changed). The old map stays for the
    /// highlight until the next one is there. It lets go of its sweep now, unless a merge (the last
    /// one done too) or a build on another thread still has the map.
    pub(super) fn clear(&mut self) {
        self.key = None;
        self.pending = None;
        self.failed = None;
        if let Some(map) = Arc::get_mut(&mut self.built.map) {
            map.release_sweep();
        }
    }

    /// Is a map being built on another thread?
    pub(super) fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    /// The inputs of the map, with the art they were read from.
    pub(super) fn read_art(&self) -> Option<ReadArt> {
        let source = self.source.clone().filter(|_| self.key.is_some())?;
        Some(ReadArt { source, inputs: Arc::clone(&self.built.inputs) })
    }

    /// The map for a gesture: the installed one while only the outside inputs differ from its key, so a
    /// drag keeps the map it started on. After any other change of the key, and when the build for the
    /// key failed on another thread, the map [`Self::get`] gives, which can read the art on this thread.
    pub(super) fn for_gesture(&mut self, cx: &ToolContext, open_filled_as_closed: bool) -> &BuilderMap {
        let doc = cx.doc as *const Document as usize;
        let kept = |k: &CacheKey| (k.0, k.1, k.3, k.5) == (doc, cx.revision, open_filled_as_closed, self.live_blends) && k.2 == cx.selection.objects;
        let failed = self.failed.as_ref().is_some_and(|k| *k == self.current_key(cx, open_filled_as_closed));
        if !failed && self.key.as_ref().is_some_and(kept) {
            return &self.built.map;
        }
        self.get(cx, open_filled_as_closed)
    }

    /// The map, built again only when the key changes, with filled open paths closed when
    /// `open_filled_as_closed` (Shape Builder only). A Shape Builder map has the outline edges too,
    /// so hovering and erasing use the same map. Waits for a map being built on another thread for
    /// the same key.
    pub(super) fn get(&mut self, cx: &ToolContext, open_filled_as_closed: bool) -> &BuilderMap {
        let key = self.current_key(cx, open_filled_as_closed);
        if self.key.as_ref() != Some(&key) {
            let found = self.rekey(cx, open_filled_as_closed);
            if self.key.as_ref() == Some(&key) {
                return &self.built.map;
            }
            let built = self.pending.take().filter(|p| p.key == key).and_then(|p| Some((p.source, p.done.recv().ok()?)));
            let (source, built) = match built {
                Some(b) => {
                    #[cfg(test)]
                    {
                        self.background += 1;
                    }
                    b
                }
                None => {
                    let found = found.unwrap_or_else(|| self.found(cx, open_filled_as_closed));
                    (Arc::clone(&found.source), self.job(found).build())
                }
            };
            self.install(key, source, built);
        }
        &self.built.map
    }

    /// When the map, or the map being built, is for the selection of `cx` but for another revision
    /// or address of the document or other outside inputs, and the selected art is what it is made from
    /// ([`ArtSource::same_art`]), files it under the key of `cx`: nothing it is made from changed.
    /// Art that is not heavy is read too, so its map also stays when a change of the art leaves its
    /// inputs as they were. Returns the art when that did not file a map, for the caller to build from.
    fn rekey(&mut self, cx: &ToolContext, open_filled_as_closed: bool) -> Option<Found> {
        let key = self.current_key(cx, open_filled_as_closed);
        let other = |k: &CacheKey| *k != key && (&k.2, k.3, k.5) == (&key.2, key.3, key.5);
        if self.pending.as_ref().is_some_and(|p| p.key == key) {
            return None;
        }
        let installed = self.key.as_ref().is_some_and(other);
        let building = self.pending.as_ref().is_some_and(|p| other(&p.key));
        // The art is compared once for each key.
        if (!installed && !building) || self.compared.as_ref() == Some(&key) {
            return None;
        }
        self.compared = Some(key.clone());
        let mut found = self.found(cx, open_filled_as_closed);
        if installed {
            let mut same = self.source.as_ref().is_some_and(|s| s.same_art(&found.source));
            if !same && !found.source.heavy {
                same = *self.built.inputs == *found.inputs.insert(found.source.read());
            }
            if same {
                self.key = Some(key);
                self.source = Some(found.source);
                return None;
            }
        }
        if let Some(p) = self.pending.as_mut().filter(|p| other(&p.key) && p.source.same_art(&found.source)) {
            p.key = key;
            p.source = found.source;
            return None;
        }
        Some(found)
    }

    /// The art of the selection of `cx`, not read here: that of the map or of the map being built when
    /// it is for that selection.
    pub(super) fn source_for(&mut self, cx: &ToolContext, open_filled_as_closed: bool) -> Arc<ArtSource> {
        let found = self.rekey(cx, open_filled_as_closed);
        let key = self.current_key(cx, open_filled_as_closed);
        let installed = self.source.as_ref().filter(|_| self.key.as_ref() == Some(&key));
        let building = || self.pending.as_ref().filter(|p| p.key == key).map(|p| &p.source);
        installed.or_else(building).cloned().unwrap_or_else(|| found.unwrap_or_else(|| self.found(cx, open_filled_as_closed)).source)
    }

    /// Takes the map being built on another thread once it has arrived, or with `wait` once it
    /// arrives, as the map for the key it was built for.
    pub(super) fn settle(&mut self, wait: bool) {
        let Some(p) = self.pending.take() else { return };
        let got = if wait { p.done.recv().map_err(|_| TryRecvError::Disconnected) } else { p.done.try_recv() };
        match got {
            Ok(built) => {
                #[cfg(test)]
                {
                    self.background += 1;
                }
                self.install(p.key, p.source, built);
            }
            // The build failed (a bug in the planar map): hovering does not build it again, and a
            // gesture builds it on the calling thread, which reports the failure.
            Err(TryRecvError::Disconnected) => self.failed = Some(p.key),
            Err(TryRecvError::Empty) => self.pending = Some(p),
        }
    }

    /// The map as [`Self::get`] gives it, without waiting: when the key changes and the art or its
    /// inputs have more than [`BACKGROUND_SEGMENTS`] segments, the art is read and the map is built on
    /// another thread, and this is None until it arrives ([`Self::waiting`] holds meanwhile). A map
    /// being built for an earlier key is let finish before the next one starts.
    pub(super) fn ready(&mut self, cx: &ToolContext, open_filled_as_closed: bool) -> Option<&BuilderMap> {
        self.settle(false);
        let key = self.current_key(cx, open_filled_as_closed);
        if self.key.as_ref() == Some(&key) {
            return Some(&self.built.map);
        }
        let found = self.rekey(cx, open_filled_as_closed);
        if self.key.as_ref() == Some(&key) {
            return Some(&self.built.map);
        }
        if self.pending.is_some() || self.failed.as_ref() == Some(&key) {
            return None;
        }
        let mut found = found.unwrap_or_else(|| self.found(cx, open_filled_as_closed));
        let source = Arc::clone(&found.source);
        let background = source.heavy || found.inputs.get_or_insert_with(|| source.read()).segments() > BACKGROUND_SEGMENTS;
        if background && cfg!(not(target_arch = "wasm32")) {
            if let Some(done) = spawn_build(self.job(found)) {
                self.pending = Some(Pending { key, source, done });
                return None;
            }
            // No thread started: build here.
            return Some(self.get(cx, open_filled_as_closed));
        }
        let built = self.job(found).build();
        self.install(key, source, built);
        Some(&self.built.map)
    }

    pub(super) fn at(&mut self, cx: &ToolContext, p: Point) -> Option<usize> {
        self.get(cx, true).region_at(p)
    }
}
