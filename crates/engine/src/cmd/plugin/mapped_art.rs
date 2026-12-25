//! The checks of the 3D effects in a plug-in's output that reach over the whole output: whether the
//! document has the symbols they map onto their objects, and how much work checking those symbols'
//! art and building the effects' surfaces takes. Checking a 3D effect builds its solids or surface,
//! reads its symbols' art and cuts it at the object's faces, and an output may hold many objects
//! with such an effect.

use std::cell::{Cell, OnceCell};
use std::collections::HashSet;

use serde_json::Value;
use vectorcraft_doc::{Document, Node};
use vectorcraft_render::effects;

/// The most work the 3D effects of one output take together to check the art they map, in points
/// cut ([`effects::graphics_work`]): as many as the graphics of one effect may cut. The first effect
/// that maps any is let through whatever it takes: on its own it has the limits of one 3D effect.
const MAX_WORK: u64 = 64_000_000;

/// The most work the 3D effects of one output take together to build their solids and surfaces, in
/// steps ([`effects::geometry_work`]). Most stages of a build count their steps before they run, the
/// unions and cuts of clipping paths among them; a few count them when they end, so a build may pass
/// this by one stage, which has a limit of its own. One beveled letter takes about 70,000 steps and
/// an inflated one about 1,000,000, so this holds about ten thousand of the first or a thousand of
/// the second. The first effect is let through whatever it takes: on its own it has the limits of
/// one 3D effect.
const MAX_GEOMETRY: u64 = 1_000_000_000;

#[cfg(test)]
thread_local! {
    /// The limit [`geometry_limit`] gives on this thread: [`MAX_GEOMETRY`] unless a test sets a lower
    /// one ([`GeometryLimit`]), so that a test of the limit builds small solids.
    static GEOMETRY_LIMIT: Cell<u64> = const { Cell::new(MAX_GEOMETRY) };
}

/// A lower limit on the geometry of one output, for the tests on this thread until it is dropped:
/// the limit is [`MAX_GEOMETRY`] again then, also when the test fails.
#[cfg(test)]
pub(crate) struct GeometryLimit(());

#[cfg(test)]
impl GeometryLimit {
    pub(crate) fn new(steps: u64) -> Self {
        GEOMETRY_LIMIT.set(steps);
        Self(())
    }
}

#[cfg(test)]
impl Drop for GeometryLimit {
    fn drop(&mut self) {
        GEOMETRY_LIMIT.set(MAX_GEOMETRY);
    }
}

/// The most steps the 3D effects of one output take together: [`MAX_GEOMETRY`].
#[cfg(not(test))]
fn geometry_limit() -> u64 {
    MAX_GEOMETRY
}

/// The most steps the 3D effects of one output take together: [`MAX_GEOMETRY`], or the lower limit
/// a test set with [`GeometryLimit`].
#[cfg(test)]
fn geometry_limit() -> u64 {
    GEOMETRY_LIMIT.get()
}

/// The symbols the 3D effects of one output map, and the work of checking those effects. The checks
/// are all for one document, whose symbols stay as they are while the output is applied.
#[derive(Default)]
pub(crate) struct MappedArt {
    /// The symbols named by the 3D effects of the art that the plug-in was given.
    kept: HashSet<String>,
    /// Whether any symbol may be named that the document does not have ([`MappedArt::drawn_again`]).
    any: bool,
    /// The names of the document's symbols, read when an effect first names one.
    symbols: OnceCell<HashSet<String>>,
    work: Cell<u64>,
    /// The steps of 3D geometry the output's effects took so far.
    geometry: Cell<u64>,
}

/// The symbols that the graphics and Map Art in 3D effect parameters `params` name.
pub(super) fn names(params: &Value) -> Vec<String> {
    let graphics = effects::mapped_graphics(params).into_iter().map(|g| g.symbol);
    graphics.chain(effects::surface_maps(params).into_iter().map(|m| m.symbol)).collect()
}

impl MappedArt {
    /// For the output of a plug-in that was given the art `had`: a symbol that a 3D effect in it
    /// names may be named again when the document does not have it.
    pub(crate) fn from_art<'a>(had: impl IntoIterator<Item = &'a Node>) -> Self {
        let mut kept = HashSet::new();
        for n in had {
            n.walk(&mut |n| {
                let items = n.appearance.items.iter().flat_map(|i| i.effects());
                for e in n.appearance.effects.iter().chain(items).filter(|e| effects::is_three_d(&e.id)) {
                    kept.extend(names(&e.params));
                }
            });
        }
        Self { kept, ..Self::default() }
    }

    /// For a generator's output drawn in place of its art `had`. When a 3D effect in that art names a
    /// symbol, the output may name one that the document does not have: renaming a symbol changes its
    /// name in the art, and the generator still gives the name it had.
    pub(crate) fn drawn_again<'a>(had: impl IntoIterator<Item = &'a Node>) -> Self {
        let art = Self::from_art(had);
        Self { any: !art.kept.is_empty(), ..art }
    }

    /// Counts the `work` ([`effects::graphics_work`]) that checking one effect took. An error when
    /// the output takes more than [`MAX_WORK`] with it.
    pub(super) fn charge(&self, work: u64) -> Result<(), String> {
        let before = self.work.get();
        let total = before.saturating_add(work);
        self.work.set(total);
        if before > 0 && work > 0 && total > MAX_WORK {
            return Err("the plug-in maps too much symbol art onto its objects: map it onto fewer objects, or use simpler symbols".into());
        }
        Ok(())
    }

    /// `check` of one 3D effect, with the steps of geometry the output has left
    /// ([`effects::within_geometry_work`]): any number for its first effect. An error when the
    /// output takes more than [`MAX_GEOMETRY`] with this effect, whose build then stopped as
    /// [`effects::within_geometry_work`] stops it.
    pub(super) fn within_geometry<T>(&self, check: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let taken = self.geometry.get();
        let left = if taken == 0 { u64::MAX } else { geometry_limit().saturating_sub(taken) };
        let before = effects::geometry_work();
        let checked = effects::within_geometry_work(left, check);
        let work = effects::geometry_work().saturating_sub(before);
        self.geometry.set(taken.saturating_add(work));
        if work > left {
            return Err(format!(
                "the 3D effects of the plug-in's output take more than {} steps to build together: give fewer objects a 3D effect, or use simpler shapes",
                geometry_limit()
            ));
        }
        checked
    }

    /// The first of the symbols `named` that `doc` does not have and that may not be named without it
    /// ([`MappedArt::from_art`], [`MappedArt::drawn_again`]).
    pub(super) fn missing<'n>(&self, doc: &Document, named: &'n [String]) -> Option<&'n str> {
        if self.any || named.is_empty() {
            return None;
        }
        let symbols = self.symbols.get_or_init(|| doc.symbols.iter().map(|s| s.name.clone()).collect());
        named.iter().find(|name| !symbols.contains(*name) && !self.kept.contains(*name)).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{PathData, Point, SubPath};
    use serde_json::json;
    use vectorcraft_doc::{Appearance, Effect, Symbol};

    use super::*;

    fn path(d: &mut Document) -> Node {
        let points = [Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0)];
        Node::path(d.alloc_id(), PathData::single(SubPath::polyline(&points, true)), Appearance::default())
    }

    fn mapping(names: &[&str]) -> Value {
        json!({"graphics": names.iter().map(|n| json!({"symbol": n})).collect::<Vec<_>>()})
    }

    #[test]
    fn an_output_past_the_limit_is_refused_but_its_first_effect_is_not() {
        let art = MappedArt::default();
        assert_eq!(art.charge(0), Ok(()), "an effect that maps nothing");
        assert_eq!(art.charge(2 * MAX_WORK), Ok(()), "one effect has the limits of one effect");
        assert_eq!(art.charge(0), Ok(()));
        let e = art.charge(1).unwrap_err();
        assert!(e.contains("too much symbol art"), "{e}");
        // Effects within the limit together are taken, up to the limit itself.
        let art = MappedArt::default();
        assert_eq!(art.charge(MAX_WORK / 2), Ok(()));
        assert_eq!(art.charge(MAX_WORK / 2), Ok(()));
        assert!(art.charge(1).is_err());
        // The count does not wrap around.
        assert!(art.charge(u64::MAX).is_err());
        assert!(art.charge(1).is_err());
    }

    /// The geometry of an output's 3D effects is counted together, up to the limit itself, and the
    /// build of the effect past it is stopped. The first effect has only the limits of one effect.
    #[test]
    fn the_geometry_of_an_output_has_a_limit_after_its_first_effect() {
        let limit = GeometryLimit::new(100);
        let step = |steps: usize| move || Ok::<_, String>(vectorcraft_three_d::spend_geometry_work(steps));
        let art = MappedArt::default();
        assert_eq!(art.within_geometry(step(60)), Ok(true));
        assert_eq!(art.within_geometry(step(40)), Ok(true), "at the limit");
        assert_eq!(art.within_geometry(step(0)), Ok(true));
        let e = art.within_geometry(step(1)).unwrap_err();
        assert!(e.contains("more than 100 steps"), "{e}");
        // What the check found is not reported in place of the limit it was stopped by.
        let stopped = art.within_geometry(|| {
            assert!(!vectorcraft_three_d::spend_geometry_work(1), "stopped before the step");
            Err::<(), _>("too complex".to_string())
        });
        assert!(stopped.unwrap_err().contains("more than 100 steps"));
        // Within the limit the check's own error is.
        let art = MappedArt::default();
        assert_eq!(art.within_geometry(|| Err::<(), _>("too complex".to_string())), Err("too complex".to_string()));
        // A first effect past the limit is let through, and nothing after it.
        assert_eq!(art.within_geometry(step(101)), Ok(true), "one effect has the limits of one effect");
        assert!(art.within_geometry(step(1)).is_err());
        // The limit ends with the check.
        assert!(vectorcraft_three_d::spend_geometry_work(1_000));
        // The lower limit of a test ends with it.
        drop(limit);
        assert_eq!(geometry_limit(), MAX_GEOMETRY);
    }

    #[test]
    fn a_missing_symbol_may_be_named_again_where_the_given_art_names_it() {
        let mut d = Document::new(100.0, 100.0);
        let mark = path(&mut d);
        d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(mark), dynamic: false });
        let art = MappedArt::default();
        assert_eq!(art.missing(&d, &names(&json!({}))), None);
        assert_eq!(art.missing(&d, &names(&mapping(&["Mark"]))), None);
        assert_eq!(art.missing(&d, &names(&mapping(&["Mark", "Gone", "Lost"]))), Some("Gone"));
        assert_eq!(art.missing(&d, &names(&json!({"mapArt": [{"surface": 1, "symbol": "Lost"}]}))), Some("Lost"));
        // Named by a 3D effect of an object in a group.
        let mut solid = path(&mut d);
        solid.appearance.effects.push(Effect { id: "threeD.extrude".into(), params: mapping(&["Gone"]), visible: true });
        let group = Node::group(d.alloc_id(), vec![Arc::new(solid)]);
        let art = MappedArt::from_art([&group]);
        assert_eq!(art.missing(&d, &names(&mapping(&["Gone"]))), None);
        assert_eq!(art.missing(&d, &names(&mapping(&["Gone", "Lost"]))), Some("Lost"));
        // Art drawn again may name any symbol where it named one before.
        assert_eq!(MappedArt::drawn_again([&group]).missing(&d, &names(&mapping(&["Lost"]))), None);
        let plain = path(&mut d);
        assert_eq!(MappedArt::drawn_again([&plain]).missing(&d, &names(&mapping(&["Lost"]))), Some("Lost"));
    }
}
