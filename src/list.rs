//! A selection in a scrolling, filterable list. `sel` is always an index into
//! the full data, so it means the same thing with or without a filter.

#[derive(Default)]
pub struct List {
    sel: usize,
    len: usize,
    shown: Option<Vec<usize>>,
    /// First visible row, and how many fit. Kept up to date by the drawing code.
    pub top: usize,
    pub height: usize,
}

impl List {
    pub fn set_len(&mut self, len: usize) {
        self.len = len;
        self.shown = None;
        self.sel = self.sel.min(len.saturating_sub(1));
    }

    pub fn restart(&mut self, len: usize) {
        self.set_len(len);
        self.sel = 0;
        self.top = 0;
    }

    pub fn filter(&mut self, keep: Option<Vec<usize>>) {
        self.shown = keep;
        if let Some(v) = &self.shown {
            if v.binary_search(&self.sel).is_err() {
                self.sel = v.first().copied().unwrap_or(self.sel);
                self.top = 0;
            }
        }
    }

    pub fn count(&self) -> usize {
        self.shown.as_ref().map_or(self.len, Vec::len)
    }

    /// Data index of a visible row.
    pub fn index(&self, row: usize) -> Option<usize> {
        match &self.shown {
            Some(v) => v.get(row).copied(),
            None => (row < self.len).then_some(row),
        }
    }

    pub fn row(&self) -> usize {
        match &self.shown {
            Some(v) => v.binary_search(&self.sel).unwrap_or(0),
            None => self.sel,
        }
    }

    pub fn selected(&self) -> Option<usize> {
        self.index(self.row())
    }

    pub fn select(&mut self, index: usize) {
        self.sel = index.min(self.len.saturating_sub(1));
    }

    pub fn go(&mut self, row: usize) {
        if let Some(i) = self.index(row.min(self.count().saturating_sub(1))) {
            self.sel = i;
        }
    }

    pub fn step(&mut self, by: isize) {
        self.go(self.row().saturating_add_signed(by));
    }

    /// Scroll just enough to show the selection, with a little context round it.
    pub fn fit(&mut self, height: usize) {
        self.height = height;
        let (row, margin) = (self.row(), 2.min(height.saturating_sub(1) / 2));
        if row < self.top + margin {
            self.top = row.saturating_sub(margin);
        } else if row + margin + 1 > self.top + height {
            self.top = row + margin + 1 - height;
        }
        self.top = self.top.min(self.count().saturating_sub(height));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_within_the_filter_and_keeps_its_place_without_it() {
        let mut l = List::default();
        l.set_len(100);
        l.filter(Some(vec![5, 40, 90]));
        assert_eq!(l.selected(), Some(5));
        l.step(1);
        l.step(50);
        assert_eq!((l.selected(), l.count()), (Some(90), 3));
        l.filter(None);
        assert_eq!(l.selected(), Some(90));
        l.set_len(10);
        assert_eq!(l.selected(), Some(9));
    }

    #[test]
    fn empty_lists_and_filters_are_harmless() {
        let mut l = List::default();
        l.step(-1);
        l.step(1);
        l.fit(0);
        assert_eq!(l.selected(), None);
        l.set_len(3);
        l.filter(Some(vec![]));
        l.step(1);
        assert_eq!(l.selected(), None);
    }

    #[test]
    fn scrolls_to_show_the_selection() {
        let mut l = List::default();
        l.set_len(100);
        l.go(50);
        l.fit(10);
        assert!(l.top <= 50 && 50 < l.top + 10);
        l.go(99);
        l.fit(10);
        assert_eq!(l.top, 90);
    }
}
