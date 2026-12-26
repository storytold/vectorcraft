//! The glyphs of a layout found by the text run they came from, for writers that go run by run.

/// Items of a layout (its glyphs, its ruby or its bars) by the text run each came from. The items
/// are read once, when it is made, so going through every run reads each item a fixed number of
/// times, however many runs the type has.
pub struct ByRun<'a, T> {
    items: &'a [T],
    /// The indices of each run's items, in the items' order.
    runs: Vec<Vec<usize>>,
}

impl<'a, T> ByRun<'a, T> {
    /// `items` by the run `run_of` gives for each, for the runs `0..runs`. An item of another run
    /// is left out.
    pub fn new(items: &'a [T], runs: usize, run_of: impl Fn(&T) -> usize) -> Self {
        let mut by_run = vec![vec![]; runs];
        for (i, item) in items.iter().enumerate() {
            #[cfg(any(test, feature = "test-fonts"))]
            crate::test_fonts::count_run_item();
            if let Some(run) = by_run.get_mut(run_of(item)) {
                run.push(i);
            }
        }
        Self { items, runs: by_run }
    }

    /// The items of run `run` with their indices, in the items' order; none for a run past the last.
    pub fn of(&self, run: usize) -> impl Iterator<Item = (usize, &'a T)> + '_ {
        self.runs.get(run).into_iter().flatten().filter_map(|&i| {
            #[cfg(any(test, feature = "test-fonts"))]
            crate::test_fonts::count_run_item();
            Some((i, self.items.get(i)?))
        })
    }
}
