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

impl<T> BoxIndex<T> {
    /// `None` without `entries`.
    pub fn new(mut entries: Vec<(Rect, T)>) -> Option<Self> {
        let bounds = entries.iter().map(|(b, _)| *b).reduce(|a, b| a.union(b))?;
        let node = if entries.len() <= 8 {
            Node::Leaves(entries)
        } else {
            let mid = entries.len() / 2;
            // Split along the axis on which the centers lie farther apart. On the longer side of `bounds`, long strips
            // above each other would fall into halves of the same height.
            let centers = entries.iter().map(|(b, _)| Rect::from_points(b.center(), b.center())).reduce(|a, b| a.union(b))?;
            let level = |b: Rect| if centers.width() >= centers.height() { b.center().x } else { b.center().y };
            entries.select_nth_unstable_by(mid, |(a, _), (b, _)| level(*a).total_cmp(&level(*b)));
            let right = entries.split_off(mid);
            Node::Branch(Box::new(Self::new(entries)?), Box::new(Self::new(right)?))
        };
        Some(Self { bounds, node })
    }

    /// Run `take` for each value whose box shares a point with `rect`, their edges included.
    pub fn visit<'a>(&'a self, rect: Rect, take: &mut impl FnMut(&'a T)) {
        self.visit_within(rect, &mut usize::MAX, &mut |value| {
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
