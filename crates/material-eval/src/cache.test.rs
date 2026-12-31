use super::*;
use craft_texture::{Image, Kind};

fn output(side: u32) -> Arc<Vec<NodeOutput>> {
    Arc::new(vec![NodeOutput::Image(Image::filled(side, side, Kind::Gray, [0.5; 4]))])
}

#[test]
fn separately_wrapped_float_images_share_the_capacity_charge_and_fingerprint() {
    let mut samples = Vec::with_capacity(64);
    samples.extend([0.5; 16]);
    let samples = Arc::new(samples);
    let charge = samples.capacity() * size_of::<f32>();
    let image = || Image::from_data(4, 4, Kind::Gray, samples.clone(), &craft_texture::Limits::default()).unwrap();
    let history = std::sync::Mutex::new(Cache::new(charge));
    let left = image();
    let right = image();
    assert_eq!(crate::cache_key::image_key(&left, &history), crate::cache_key::image_key(&right, &history));
    let mut cache = history.into_inner().unwrap();
    cache.put(1, Arc::new(vec![NodeOutput::Image(left)]), None);
    cache.put(2, Arc::new(vec![NodeOutput::Image(right)]), None);
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.bytes(), charge);
}

#[test]
fn a_byte_plane_stays_native_in_history_and_external_float_views_count_against_its_budget() {
    // The released pin stores bytes as floats. With packed-capable craft-texture the inherent
    // constructor and storage counter select real U8 storage. The explicit float path is the oracle on both.
    trait FloatFixture {
        fn from_unorm8(w: u32, h: u32, kind: Kind, codes: Vec<u8>, limits: &craft_texture::Limits) -> Result<Image, craft_texture::ImageError>;
        fn storage_bytes(&self) -> usize;
    }
    impl FloatFixture for Image {
        fn from_unorm8(w: u32, h: u32, kind: Kind, codes: Vec<u8>, limits: &craft_texture::Limits) -> Result<Image, craft_texture::ImageError> {
            let values = codes.into_iter().map(|v| f32::from(v) / 255.0).collect::<Vec<_>>();
            Ok(Image::from_data(w, h, kind, values, limits)?.with_integer_sampling(true))
        }
        fn storage_bytes(&self) -> usize {
            self.shared_data().capacity() * size_of::<f32>()
        }
    }

    let limits = craft_texture::Limits::default();
    let codes: Vec<_> = (0..512 * 512).map(|i| (i % 251) as u8).collect();
    let image = Image::from_unorm8(512, 512, Kind::Gray, codes.clone(), &limits).unwrap();
    let float = <Image as FloatFixture>::from_unorm8(512, 512, Kind::Gray, codes, &limits).unwrap();
    let native = image.storage_bytes();
    let budget = FloatFixture::storage_bytes(&float);
    let history = std::sync::Mutex::new(Cache::new(budget));

    assert_eq!(crate::cache_key::image_key(&image, &history), crate::cache_key::image_key(&float, &history));
    {
        let mut cache = history.lock().unwrap();
        for key in [1, 2] {
            cache.put(key, Arc::new(vec![NodeOutput::Image(image.clone())]), None);
        }
        assert_eq!(cache.len(), 2);
        assert_eq!(image.storage_bytes(), native);
        assert_eq!(cache.bytes(), native);
    }

    assert_eq!(image.data(), float.data());
    let expanded = image.storage_bytes();
    assert_eq!(history.lock().unwrap().bytes(), expanded);
    let mut package = materialcraft_core::Package::new("History");
    package.graphs.push(materialcraft_core::Graph::new("Empty"));
    crate::cook(&package, 0, &crate::Options::new(&|_| None), &history);

    let cache = history.into_inner().unwrap();
    assert_eq!(cache.is_empty(), expanded > budget);
    assert_eq!(cache.bytes(), if expanded > budget { 0 } else { expanded });
}

#[test]
fn oversized_results_are_not_retained_or_allowed_to_flush_useful_entries() {
    let mut cache = Cache::new(64);
    cache.put(1, output(4), None);
    let large = output(8);
    let weak = Arc::downgrade(&large);
    cache.put(2, large, None);

    assert!(weak.upgrade().is_none());
    assert!(cache.get(1).is_some());
    assert!(cache.get(2).is_none());
    assert!(cache.bytes() <= 64);
}

#[test]
fn a_displayed_result_larger_than_history_expires_with_its_last_owner() {
    let mut cache = Cache::new(64);
    cache.put(1, output(4), None);
    let retained = cache.bytes();
    let preview = output(8);
    cache.put(2, preview.clone(), None);

    assert!(Arc::ptr_eq(&cache.get(2).unwrap().values, &preview));
    assert_eq!(cache.bytes(), retained);
    drop(preview);
    assert!(cache.get(2).is_none());
    assert!(cache.get(1).is_some());
}

#[test]
fn disabled_and_empty_caches_do_not_retain_outputs_or_metadata() {
    let mut cache = Cache::new(0);
    cache.put(1, output(4), None);

    assert!(cache.is_empty());

    for key in 0..10_000 {
        cache.put(key, Arc::new(Vec::new()), None);
    }

    assert!(cache.is_empty());
}

#[test]
fn lowering_the_budget_preserves_recent_planes_and_zero_releases_weak_hints() {
    let mut cache = Cache::new(256);
    let preview = output(4);
    cache.put(1, preview.clone(), None);
    cache.put(2, output(4), None);
    cache.put(3, output(4), None);
    // Repeated warm cooks compact the access history before the limit changes.
    for _ in 0..256 {
        assert!(cache.get(2).is_some());
    }

    cache.set_limit(64);
    assert!(cache.bytes() <= 64);
    assert!(cache.get(3).is_none());
    assert!(cache.get(2).is_some());
    assert!(cache.get(1).is_some(), "the open preview can still supply its plane");

    cache.set_limit(0);
    assert!(cache.get(1).is_none());
    assert!(cache.is_empty());
    cache.set_limit(256);
    assert!(cache.get(1).is_none());
}

#[test]
fn repeated_edits_release_evicted_buffers_and_keep_recent_hits() {
    let mut cache = Cache::new(128);
    let first = output(4);
    let first_weak = Arc::downgrade(&first);
    cache.put(0, first, None);
    cache.put(1, output(4), None);

    assert!(cache.get(0).is_some());

    cache.put(2, output(4), None);

    assert!(cache.get(1).is_none());
    assert!(first_weak.upgrade().is_some());

    for key in 3..1_000 {
        cache.put(key, output(4), None);

        assert!(cache.bytes() <= 128);
        assert!(cache.len() <= 2);
    }

    assert!(first_weak.upgrade().is_none());

    cache.clear();

    assert_eq!(cache.bytes(), 0);
    assert!(cache.is_empty());
}

#[test]
fn bridges_and_bound_bitmaps_share_a_plane_budget_until_the_last_owner_is_evicted() {
    let source = output(4);
    let image = source[0].as_image().unwrap().clone();
    let bound = NodeOutput::BoundBitmap { stored: image.clone(), texture: image, texture_format: materialcraft_core::OutputFormat::U16 };
    let mut cache = Cache::new(128);
    cache.put(1, source, None);
    cache.put(2, Arc::new(vec![bound]), None);
    cache.put(3, output(4), None);

    assert!(cache.get(1).is_some());
    assert!(cache.get(2).is_some());
    assert!(cache.get(3).is_some());

    cache.put(1, output(4), None);

    assert!(cache.get(1).is_some());
    assert!(cache.get(2).is_none());
    assert!(cache.get(3).is_some());
    assert!(cache.bytes() <= 128);
}

#[test]
fn an_early_miss_preserves_later_hits_in_a_graph_larger_than_the_cache() {
    use materialcraft_core::{Graph, Package, Value};

    let mut graph = Graph::new("Pressure");
    graph.size = [4, 4];
    for value in [0.25, 0.5, 0.75] {
        let id = graph.add_node("uniform", [0.0; 2]);
        let node = graph.node_mut(id).unwrap();
        node.params.insert("color_mode".into(), Value::Bool(false));
        node.params.insert("color".into(), Value::Color([value; 4]));
    }
    let mut package = Package::new("Preview");
    package.graphs.push(graph);
    let cache = std::sync::Mutex::new(Cache::new(2 * 16 * 16 * size_of::<f32>()));
    let options = crate::Options::new(&|_| None);
    let first = crate::cook(&package, 0, &options, &cache);
    let live = crate::cook(&package, 0, &options, &cache);
    assert!(live.nodes.values().all(|node| node.cached), "the displayed preview still owns every result");
    let expected: Vec<_> = first.nodes.keys().map(|id| (*id, first.image(*id, 0).unwrap().data().to_vec())).collect();
    drop(first);
    drop(live);

    let repeat = crate::cook(&package, 0, &options, &cache);

    assert!(repeat.nodes.values().any(|node| node.cached));
    assert!(repeat.nodes.values().any(|node| !node.cached));
    for (id, pixels) in expected {
        assert_eq!(pixels, repeat.image(id, 0).unwrap().data());
    }
}

#[test]
fn a_live_hint_checks_the_full_key_and_clear_forgets_external_owners() {
    let mut cache = Cache::new(64);
    let preview = output(4);
    cache.put(5, preview.clone(), None);
    cache.put(6, output(4), None);

    let other_key = 5 + MAX_ENTRIES as u64;
    assert!(cache.get(other_key).is_none());
    let other = output(4);
    cache.put(other_key, other.clone(), None);
    cache.put(6, output(4), None);
    assert!(Arc::ptr_eq(&cache.get(other_key).unwrap().values, &other));
    assert!(Arc::ptr_eq(&cache.get(5).unwrap().values, &preview));

    let temporary_copy = output(4);
    cache.put(5, temporary_copy.clone(), None);
    cache.put(6, output(4), None);
    drop(temporary_copy);
    assert!(Arc::ptr_eq(&cache.get(5).unwrap().values, &preview));
    cache.clear();
    assert!(cache.get(5).is_none());
}
