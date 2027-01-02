//! An index of values by the boxes round them.

use craft_geom::Rect;

/// Values with a box each, in a tree of the boxes round them. It finds the values whose box meets another box
/// without a look at every one of them.
pub struct BoxIndex<T> {
    /// The box round all of them.
    pub(super) bounds: Rect,
    node: Node<T>,
}

enum Node<T> {
    Leaves(Vec<(Rect, T)>),
    Branch(Box<BoxIndex<T>>, Box<BoxIndex<T>>),
}

/// The box round the boxes of `entries`. `None` without any.
fn around<T>(entries: &[(Rect, T)]) -> Option<Rect> {
    entries.iter().map(|(b, _)| *b).reduce(|a, b| a.union(b))
}

impl<T> BoxIndex<T> {
    /// `None` without `entries`.
    pub fn new(mut entries: Vec<(Rect, T)>) -> Option<Self> {
        let bounds = around(&entries)?;
        let node = if entries.len() <= 8 {
            Node::Leaves(entries)
        } else {
            let mid = entries.len() / 2;
            let count = entries.len() as f64;
            let (width, height) = entries.iter().fold((0.0, 0.0), |(w, h), (b, _)| (w + b.width() / count, h + b.height() / count));
            // Puts the boxes into two halves by `place`. Gives the area where the center of a box of average size is
            // when it meets a half, for both halves together: the smaller it is, the fewer halves a search visits. For
            // boxes on one line each area is 0, so the width and height of the halves decide there.
            let mut halve = |place: fn(Rect) -> f64| -> (f64, f64) {
                entries.select_nth_unstable_by(mid, |(a, _), (b, _)| place(*a).total_cmp(&place(*b)));
                let (first, second) = entries.split_at(mid);
                [first, second].into_iter().filter_map(around).fold((0.0, 0.0), |(area, sides), half| {
                    (area + (half.width() + width) * (half.height() + height), sides + half.width() + half.height())
                })
            };
            if halve(|b| b.center().x) < halve(|b| b.center().y) {
                halve(|b| b.center().x);
            }
            let right = entries.split_off(mid);
            Node::Branch(Box::new(Self::new(entries)?), Box::new(Self::new(right)?))
        };
        Some(Self { bounds, node })
    }

    /// Run `take` for each value whose box shares a point with `rect`, their edges included.
    pub fn visit<'a>(&'a self, rect: Rect, take: &mut impl FnMut(&'a T)) {
        let mut steps = usize::MAX;
        self.visit_within(rect, &mut steps, &mut |value| {
            take(value);
            true
        });
    }

    /// [`visit`](Self::visit) until `take` returns false or `steps` runs out, which counts down for each part of the
    /// tree. Returns false when it stops before the end.
    pub fn visit_within<'a>(&'a self, rect: Rect, steps: &mut usize, take: &mut impl FnMut(&'a T) -> bool) -> bool {
        #[cfg(test)]
        super::tests::MARQUEE_REGION_WORK.set(super::tests::MARQUEE_REGION_WORK.get() + 1);
        let Some(rest) = steps.checked_sub(1) else { return false };
        *steps = rest;
        if !rect.overlaps(self.bounds) {
            return true;
        }
        match &self.node {
            Node::Leaves(entries) => entries.iter().all(|(b, value)| {
                #[cfg(test)]
                super::tests::MARQUEE_REGION_WORK.set(super::tests::MARQUEE_REGION_WORK.get() + 1);
                !rect.overlaps(*b) || take(value)
            }),
            Node::Branch(left, right) => left.visit_within(rect, steps, take) && right.visit_within(rect, steps, take),
        }
    }
}
