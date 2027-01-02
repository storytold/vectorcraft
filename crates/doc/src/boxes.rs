//! Boxes sorted so that the ones that meet another box are found without reading them all.

use craft_geom::Rect;

#[cfg(test)]
thread_local! {
    /// How many boxes were compared with another box to find the ones that it meets ([`Boxes::meeting`]).
    pub(crate) static BOXES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Boxes, each with a value, sorted by their left sides so that the ones that meet a box are found without reading them
/// all.
#[derive(Clone, Debug)]
pub struct Boxes<T> {
    items: Vec<(Rect, T)>,
    /// How far right the boxes up to each one reach.
    reach: Vec<f64>,
}

impl<T> Boxes<T> {
    pub fn new(mut items: Vec<(Rect, T)>) -> Self {
        items.sort_by(|a, b| a.0.x0.total_cmp(&b.0.x0));
        let mut far = f64::NEG_INFINITY;
        let reach = items
            .iter()
            .map(|(r, _)| {
                far = far.max(r.x1);
                far
            })
            .collect();
        Self { items, reach }
    }

    /// The boxes that `r` meets, those that only touch it included, each with its value, from right to left.
    pub fn meeting(&self, r: Rect) -> impl Iterator<Item = &(Rect, T)> {
        let end = self.items.partition_point(|(b, _)| b.x0 <= r.x1);
        let near = self.items.iter().zip(&self.reach).take(end).rev().take_while(move |(_, reach)| **reach >= r.x0);
        #[cfg(test)]
        let near = near.inspect(|_| BOXES_READ.set(BOXES_READ.get() + 1));
        near.map(|(item, _)| item).filter(move |(b, _)| b.x1 >= r.x0 && b.y0 <= r.y1 && b.y1 >= r.y0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_that_meet_or_touch_a_box_are_found() {
        let rects: Vec<Rect> = (0..40)
            .map(|i| {
                let (x, y) = (f64::from(i % 7) * 10.0, f64::from(i % 5) * 10.0);
                // One in nine is wide, and one in eleven is a line.
                let (w, h) = (if i % 9 == 0 { 45.0 } else { 10.0 }, if i % 11 == 0 { 0.0 } else { 10.0 });
                Rect::new(x, y, x + w, y + h)
            })
            .collect();
        let boxes = Boxes::new(rects.iter().copied().zip(0..).collect());
        let areas = [
            Rect::new(20.0, 10.0, 30.0, 20.0),
            Rect::new(0.0, 0.0, 0.0, 0.0),
            Rect::new(-9.0, -9.0, 200.0, 200.0),
            Rect::new(300.0, 0.0, 310.0, 9.0),
        ];
        for area in areas {
            let mut found: Vec<usize> = boxes.meeting(area).map(|(_, i)| *i).collect();
            found.sort_unstable();
            let meets = |b: &Rect| b.x0 <= area.x1 && area.x0 <= b.x1 && b.y0 <= area.y1 && area.y0 <= b.y1;
            let all: Vec<usize> = rects.iter().enumerate().filter(|(_, b)| meets(b)).map(|(i, _)| i).collect();
            assert_eq!(found, all, "{area:?}");
        }
    }
}
