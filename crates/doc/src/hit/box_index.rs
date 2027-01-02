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
            let level = |b: Rect| if bounds.width() >= bounds.height() { b.center().x } else { b.center().y };
            entries.select_nth_unstable_by(mid, |(a, _), (b, _)| level(*a).total_cmp(&level(*b)));
            let right = entries.split_off(mid);
            Node::Branch(Box::new(Self::new(entries)?), Box::new(Self::new(right)?))
        };
        Some(Self { bounds, node })
    }

    /// Run `take` for each value whose box shares a point with `rect`, their edges included.
    pub fn visit<'a>(&'a self, rect: Rect, take: &mut impl FnMut(&'a T)) {
        #[cfg(test)]
        super::tests::MARQUEE_REGION_WORK.set(super::tests::MARQUEE_REGION_WORK.get() + 1);
        if !rect.overlaps(self.bounds) {
            return;
        }
        match &self.node {
            Node::Leaves(entries) => {
                for (b, value) in entries {
                    #[cfg(test)]
                    super::tests::MARQUEE_REGION_WORK.set(super::tests::MARQUEE_REGION_WORK.get() + 1);
                    if rect.overlaps(*b) {
                        take(value);
                    }
                }
            }
            Node::Branch(left, right) => {
                left.visit(rect, take);
                right.visit(rect, take);
            }
        }
    }
}
