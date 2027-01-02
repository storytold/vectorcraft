//! The edits of single stops that give a gradient the stops its slider shows.

use serde_json::{Value, json};
use vectorcraft_color::gradient::{add_stop, duplicate_stop, move_stop, remove_stop};
use vectorcraft_color::{Color, GradientStop};

use super::{ColorStop, GradientStops};

/// The stops of the gradient while the edits run on them.
struct Ramp {
    stops: Vec<GradientStop>,
    /// The slider's tag of each stop.
    tags: Vec<u64>,
    edits: Vec<Value>,
}

impl Ramp {
    /// Remove stop `i`; `None` when it is one of the last two.
    fn remove(&mut self, i: usize) -> Option<()> {
        self.stops = remove_stop(&self.stops, i)?;
        self.tags.remove(i);
        self.edits.push(json!({ "action": "remove", "index": i }));
        Some(())
    }

    fn move_to(&mut self, i: usize, offset: f32) {
        let (stops, at) = move_stop(&self.stops, i, offset);
        let tag = self.tags.remove(i);
        self.tags.insert(at, tag);
        self.stops = stops;
        self.edits.push(json!({ "index": i, "offset": offset }));
    }

    fn copy(&mut self, i: usize, offset: f32) {
        let (stops, at) = duplicate_stop(&self.stops, i, offset);
        let tag = self.tags[i];
        self.tags.insert(at, tag);
        self.stops = stops;
        self.edits.push(json!({ "action": "copy", "index": i, "offset": offset }));
    }

    /// Add a stop and return its index. The edit names no color and no opacity, so each gradient gives the stop those it
    /// has there.
    fn add(&mut self, offset: f32) -> usize {
        let (stops, at) = add_stop(&self.stops, GradientStop::new(offset, Color::BLACK));
        self.tags.insert(at, 0);
        self.stops = stops;
        self.edits.push(json!({ "action": "add", "offset": offset }));
        at
    }
}

/// The place where the slider inserted each of its new stops, and the location that the stop has now, in the order of the
/// insertions. `locations` are those of the new stops, and `sampled` starts with the places where the slider inserted a
/// stop. An arrow key moves the last one only. Without such places, each stop is where it was inserted.
fn insertions(locations: &[f32], sampled: &[f32]) -> Vec<(f32, f32)> {
    let moved = || {
        let (&last, others) = sampled.get(..locations.len())?.split_last()?;
        let mut left = locations.to_vec();
        for at in others {
            left.remove(left.iter().position(|location| location == at)?);
        }
        Some(others.iter().map(|at| (*at, *at)).chain([(last, *left.first()?)]).collect())
    };
    moved().unwrap_or_else(|| locations.iter().map(|at| (*at, *at)).collect())
}

/// The `stop` edits of `paint.editGradient` that turn `before`, the slider's stops of a gradient with the stops `base`,
/// into `after`. `sampled` are the places whose color the slider asked for, in order: first those where it inserted a stop.
/// Each edit counts the stops as the edits ahead of it leave them. Stops that stay as they are take no edit. `None` when
/// such edits do not give those stops.
pub(super) fn stop_edits(base: &[GradientStop], before: &GradientStops, after: &GradientStops, sampled: &[f32]) -> Option<Vec<Value>> {
    let (before, after) = (&before.color, &after.color);
    if let Some((i, j)) = swapped(before, after) {
        return Some(vec![json!({ "action": "swapColors", "index": i, "with": j })]);
    }
    // A stop's tag is its index in `before` plus one, and an added stop has the tag 0.
    let source = |stop: &ColorStop| usize::try_from(stop.tag).ok()?.checked_sub(1).filter(|i| *i < before.len());
    let mut uses = vec![0_usize; before.len()];
    for i in after.iter().filter_map(source) {
        uses[i] += 1;
    }
    let mut ramp = Ramp { stops: base.to_vec(), tags: before.iter().map(|stop| stop.tag).collect(), edits: vec![] };
    for i in (0..before.len()).rev().filter(|i| uses[*i] == 0) {
        ramp.remove(i)?;
    }
    let new: Vec<f32> = after.iter().filter(|stop| source(stop).is_none()).map(|stop| stop.location).collect();
    for (from, to) in insertions(&new, sampled) {
        let at = ramp.add(from);
        if from != to {
            ramp.move_to(at, to);
        }
    }
    let mut in_place = vec![false; before.len()];
    for stop in after {
        let Some(i) = source(stop) else { continue };
        if stop.color.a != before[i].color.a {
            return None;
        }
        let at = ramp.tags.iter().position(|tag| *tag == stop.tag)?;
        let moved = stop.location != before[i].location;
        // Of several stops with one tag, the one in its place is the source of the others.
        if uses[i] > 1 && (moved || in_place[i]) {
            ramp.copy(at, stop.location);
        } else if moved {
            ramp.move_to(at, stop.location);
        } else {
            in_place[i] = true;
        }
    }
    let placed = ramp.tags.iter().copied().zip(ramp.stops.iter().map(|stop| stop.offset));
    if !placed.eq(after.iter().map(|stop| (stop.tag, stop.location))) {
        return None;
    }
    // The last stop has no segment after it.
    for (i, (stop, shown)) in ramp.stops.iter().zip(after).enumerate().take(after.len().saturating_sub(1)) {
        if stop.midpoint != shown.midpoint {
            ramp.edits.push(json!({ "index": i, "midpoint": shown.midpoint }));
        }
    }
    Some(ramp.edits)
}

/// The two stops of `before` whose colors `after` exchanges, when it changes nothing else. Their tags change places with
/// the colors.
fn swapped(before: &[ColorStop], after: &[ColorStop]) -> Option<(usize, usize)> {
    if before.len() != after.len() {
        return None;
    }
    let mut changed = before.iter().zip(after).enumerate().filter(|(_, (a, b))| a.tag != b.tag).map(|(i, _)| i);
    let (i, j) = (changed.next()?, changed.next()?);
    let exchanged = changed.next().is_none() && after[i].tag == before[j].tag && after[j].tag == before[i].tag;
    let stays = before.iter().zip(after).all(|(a, b)| a.location == b.location && a.midpoint == b.midpoint && a.color.a == b.color.a);
    (exchanged && stays).then_some((i, j))
}

#[cfg(test)]
mod tests {
    use craft::color_ui::gradient::stops as slider;
    use craft::color_ui::ui::gradient::{StopRow, StopRows, StopRules, default_sampler};

    use super::*;
    use crate::panels::gradient::editor_stops;

    fn stops(offsets: &[f32]) -> Vec<GradientStop> {
        offsets.iter().map(|at| GradientStop { midpoint: 0.4, ..GradientStop::new(*at, Color::BLACK) }).collect()
    }

    /// The edits that turn the stops at `offsets` into the slider's stops after `change`.
    fn edits(offsets: &[f32], change: impl FnOnce(&mut Vec<ColorStop>)) -> Option<Vec<Value>> {
        let base = stops(offsets);
        let before = editor_stops(&base);
        let mut after = before.clone();
        change(&mut after.color);
        stop_edits(&base, &before, &after, &[])
    }

    /// The Insert key adds a stop halfway to the next one, and an arrow key in the same pass moves it. The edits add the
    /// stop where the key inserted it, so each gradient gives it the color and opacity of that place. The slider shows one
    /// color everywhere, so the color of the stop does not tell the place.
    #[test]
    fn a_stop_that_is_moved_in_the_pass_that_inserts_it_is_added_where_it_was_inserted() {
        let sampler = default_sampler(StopRows::Combined);
        let rules = StopRules::new(StopRows::Combined);
        let add = |stops: &GradientStops, at: f32| slider::add(stops, StopRow::Color, at, &sampler, &rules).unwrap();
        let nudge = |stops: &GradientStops, i: usize, to: f32| slider::move_to(stops, StopRow::Color, i, to, &rules).unwrap().0;
        let base = [GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::WHITE)];
        let before = editor_stops(&base);
        let (one, i) = add(&before, 0.5);
        let (two, j) = add(&one, 0.75);
        // The slider asks for the colors that it paints after those of its insertions.
        let once = [0.5_f32, 0.0, 0.25, 1.0];
        let twice = [0.5, 0.75, 0.0, 1.0];
        let cases = [
            ("a click", add(&before, 0.3).0, [0.3, 0.0, 0.5, 1.0], json!([{ "action": "add", "offset": 0.3_f32 }])),
            ("one key", one.clone(), once, json!([{ "action": "add", "offset": 0.5 }])),
            ("a move to the right", nudge(&one, i, 0.625), once, json!([{ "action": "add", "offset": 0.5 }, { "index": 1, "offset": 0.625 }])),
            ("a move to the left", nudge(&one, i, 0.375), once, json!([{ "action": "add", "offset": 0.5 }, { "index": 1, "offset": 0.375 }])),
            (
                "a move of the second of two",
                nudge(&two, j, 0.875),
                twice,
                json!([{ "action": "add", "offset": 0.5 }, { "action": "add", "offset": 0.75 }, { "index": 2, "offset": 0.875 }]),
            ),
            (
                "a move of the second past the first",
                nudge(&two, j, 0.375),
                twice,
                json!([{ "action": "add", "offset": 0.5 }, { "action": "add", "offset": 0.75 }, { "index": 2, "offset": 0.375 }]),
            ),
        ];
        for (what, after, sampled, want) in cases {
            assert_eq!(stop_edits(&base, &before, &after, &sampled).map(Value::from), Some(want), "{what}");
        }
    }

    #[test]
    fn a_change_of_one_stop_is_an_edit_of_that_stop() {
        let at = |mut stop: ColorStop, location: f32| {
            stop.location = location;
            stop
        };
        let removed = edits(&[0.0, 0.5, 1.0], |stops| {
            stops.remove(1);
        });
        assert_eq!(removed, Some(vec![json!({ "action": "remove", "index": 1 })]));
        let added = edits(&[0.0, 1.0], |stops| {
            let new = at(stops[0], 0.25).with_tag(0).with_midpoint(0.5);
            stops[0].midpoint = 0.5;
            stops.insert(1, new);
        });
        assert_eq!(added, Some(vec![json!({ "action": "add", "offset": 0.25 })]), "the split segment is centered with the addition");
        let copied = edits(&[0.0, 0.5, 1.0], |stops| {
            let copy = at(stops[0], 0.75);
            stops[1].midpoint = 0.5;
            stops.insert(2, copy);
        });
        assert_eq!(copied, Some(vec![json!({ "action": "copy", "index": 0, "offset": 0.75 })]));
        let moved = edits(&[0.0, 0.25, 0.5, 1.0], |stops| {
            let stop = at(stops.remove(1), 0.75);
            stops.insert(2, stop);
        });
        assert_eq!(moved, Some(vec![json!({ "index": 1, "offset": 0.75 })]), "past its neighbor");
        let swapped = edits(&[0.0, 0.5, 1.0], |stops| {
            let (a, c) = (stops[0].tag, stops[2].tag);
            (stops[0].tag, stops[2].tag) = (c, a);
        });
        assert_eq!(swapped, Some(vec![json!({ "action": "swapColors", "index": 0, "with": 2 })]));
    }

    #[test]
    fn several_changes_count_the_stops_that_the_ones_before_leave() {
        let changed = edits(&[0.0, 0.25, 0.5, 1.0], |stops| {
            stops.remove(0);
            stops[1].location = 0.75;
            stops[0].midpoint = 0.3;
        });
        let want = json!([{ "action": "remove", "index": 0 }, { "index": 1, "offset": 0.75 }, { "index": 0, "midpoint": 0.3_f32 }]);
        assert_eq!(changed.map(Value::from), Some(want));
        let unchanged = edits(&[0.0, 1.0], |_| ());
        assert_eq!(unchanged, Some(vec![]), "an edit of any stop would also change the gradients where that stop is elsewhere");
    }

    #[test]
    fn a_change_that_edits_of_single_stops_do_not_make_gives_none() {
        let faded = edits(&[0.0, 0.5, 1.0], |stops| stops[1].color.a = 0.25);
        assert_eq!(faded, None, "no marker of the slider changes an opacity");
        let replaced = edits(&[0.0, 1.0], |stops| {
            stops[0] = stops[0].with_tag(0);
        });
        assert_eq!(replaced, None, "two stops never lose one");
    }
}
