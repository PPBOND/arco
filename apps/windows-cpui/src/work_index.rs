use std::ops::Add;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Totals {
    pub rows: usize,
    pub items: usize,
    pub failed: usize,
    pub read: usize,
    pub edits: usize,
    pub commands: usize,
    pub web: usize,
    pub images: usize,
    pub thoughts: usize,
    pub additions: u64,
    pub deletions: u64,
    pub work: Option<u64>,
    pub answer: Option<u64>,
    pub non_user: Option<u64>,
    pub end: Option<u64>,
}
impl Add for Totals {
    type Output = Self;
    fn add(self, b: Self) -> Self {
        Self {
            rows: self.rows + b.rows,
            items: self.items + b.items,
            failed: self.failed + b.failed,
            read: self.read + b.read,
            edits: self.edits + b.edits,
            commands: self.commands + b.commands,
            web: self.web + b.web,
            images: self.images + b.images,
            thoughts: self.thoughts + b.thoughts,
            additions: self.additions.saturating_add(b.additions),
            deletions: self.deletions.saturating_add(b.deletions),
            work: self.work.max(b.work),
            answer: self.answer.max(b.answer),
            non_user: self.non_user.max(b.non_user),
            end: self.end.max(b.end),
        }
    }
}
pub(super) trait Measured {
    fn measure(&self) -> Totals;
}
type Link<V> = Option<Box<Node<V>>>;
struct Node<V> {
    key: u64,
    value: V,
    left: Link<V>,
    right: Link<V>,
    height: i32,
    min: u64,
    max: u64,
    total: Totals,
}
fn height<V>(n: &Link<V>) -> i32 {
    n.as_ref().map_or(0, |n| n.height)
}
fn total<V>(n: &Link<V>) -> Totals {
    n.as_ref().map_or(Totals::default(), |n| n.total)
}
impl<V: Measured> Node<V> {
    fn new(key: u64, value: V) -> Box<Self> {
        let total = value.measure();
        Box::new(Self {
            key,
            value,
            left: None,
            right: None,
            height: 1,
            min: key,
            max: key,
            total,
        })
    }
    fn refresh(&mut self) {
        self.height = 1 + height(&self.left).max(height(&self.right));
        self.min = self.left.as_ref().map_or(self.key, |n| n.min);
        self.max = self.right.as_ref().map_or(self.key, |n| n.max);
        self.total = total(&self.left) + self.value.measure() + total(&self.right);
    }
    fn left(mut self: Box<Self>) -> Box<Self> {
        let mut root = self.right.take().unwrap();
        self.right = root.left.take();
        self.refresh();
        root.left = Some(self);
        root.refresh();
        root
    }
    fn right(mut self: Box<Self>) -> Box<Self> {
        let mut root = self.left.take().unwrap();
        self.left = root.right.take();
        self.refresh();
        root.right = Some(self);
        root.refresh();
        root
    }
    fn balanced(mut self: Box<Self>) -> Box<Self> {
        self.refresh();
        let d = height(&self.left) - height(&self.right);
        if d > 1 {
            let left = self.left.as_ref().unwrap();
            if height(&left.right) > height(&left.left) {
                self.left = self.left.take().map(Self::left);
            }
            self.right()
        } else if d < -1 {
            let right = self.right.as_ref().unwrap();
            if height(&right.left) > height(&right.right) {
                self.right = self.right.take().map(Self::right);
            }
            self.left()
        } else {
            self
        }
    }
    fn insert(node: Link<V>, key: u64, value: V) -> Box<Self> {
        let Some(mut node) = node else {
            return Self::new(key, value);
        };
        match key.cmp(&node.key) {
            std::cmp::Ordering::Less => {
                node.left = Some(Self::insert(node.left.take(), key, value))
            }
            std::cmp::Ordering::Greater => {
                node.right = Some(Self::insert(node.right.take(), key, value))
            }
            std::cmp::Ordering::Equal => node.value = value,
        }
        node.balanced()
    }
    fn pop_min(mut node: Box<Self>) -> (Box<Self>, Link<V>) {
        let Some(left) = node.left.take() else {
            let rest = node.right.take();
            return (node, rest);
        };
        let (first, rest) = Self::pop_min(left);
        node.left = rest;
        (first, Some(node.balanced()))
    }
    fn remove(node: Link<V>, key: u64) -> Link<V> {
        let mut node = node?;
        match key.cmp(&node.key) {
            std::cmp::Ordering::Less => node.left = Self::remove(node.left.take(), key),
            std::cmp::Ordering::Greater => node.right = Self::remove(node.right.take(), key),
            std::cmp::Ordering::Equal => {
                let Some(right) = node.right.take() else {
                    return node.left.take();
                };
                let (mut next, rest) = Self::pop_min(right);
                next.left = node.left.take();
                next.right = rest;
                return Some(next.balanced());
            }
        }
        Some(node.balanced())
    }
    fn range(&self, start: u64, end: u64) -> Totals {
        if self.max < start || self.min > end {
            return Totals::default();
        }
        if start <= self.min && self.max <= end {
            return self.total;
        }
        let own = if start <= self.key && self.key <= end {
            self.value.measure()
        } else {
            Totals::default()
        };
        self.left
            .as_ref()
            .map_or(Totals::default(), |n| n.range(start, end))
            + own
            + self
                .right
                .as_ref()
                .map_or(Totals::default(), |n| n.range(start, end))
    }
}
pub(super) struct Index<V> {
    root: Link<V>,
}
impl<V> Default for Index<V> {
    fn default() -> Self {
        Self { root: None }
    }
}
impl<V: Measured> Index<V> {
    pub(super) fn try_for_each(&self, mut visit: impl FnMut(&V) -> Option<()>) -> Option<()> {
        let mut pending = Vec::new();
        if let Some(root) = self.root.as_deref() {
            pending.push(root);
        }
        while let Some(node) = pending.pop() {
            visit(&node.value)?;
            if let Some(right) = node.right.as_deref() {
                pending.push(right);
            }
            if let Some(left) = node.left.as_deref() {
                pending.push(left);
            }
        }
        Some(())
    }
    pub fn insert(&mut self, key: u64, value: V) {
        self.root = Some(Node::insert(self.root.take(), key, value));
    }
    pub fn remove(&mut self, key: u64) {
        self.root = Node::remove(self.root.take(), key);
    }
    pub fn get(&self, key: u64) -> Option<&V> {
        let mut node = self.root.as_deref();
        while let Some(n) = node {
            match key.cmp(&n.key) {
                std::cmp::Ordering::Less => node = n.left.as_deref(),
                std::cmp::Ordering::Greater => node = n.right.as_deref(),
                std::cmp::Ordering::Equal => return Some(&n.value),
            }
        }
        None
    }
    pub fn first(&self) -> Option<(u64, &V)> {
        let mut node = self.root.as_deref()?;
        while let Some(left) = node.left.as_deref() {
            node = left;
        }
        Some((node.key, &node.value))
    }
    pub fn floor(&self, key: u64) -> Option<(u64, &V)> {
        let mut best = None;
        let mut node = self.root.as_deref();
        while let Some(n) = node {
            if n.key > key {
                node = n.left.as_deref()
            } else {
                best = Some((n.key, &n.value));
                node = n.right.as_deref()
            }
        }
        best
    }
    pub fn next(&self, key: u64) -> Option<(u64, &V)> {
        let mut best = None;
        let mut node = self.root.as_deref();
        while let Some(n) = node {
            if n.key <= key {
                node = n.right.as_deref()
            } else {
                best = Some((n.key, &n.value));
                node = n.left.as_deref()
            }
        }
        best
    }
    pub fn total(&self) -> Totals {
        total(&self.root)
    }
    pub fn range(&self, start: u64, end: u64) -> Totals {
        if start > end {
            return Totals::default();
        }
        self.root
            .as_ref()
            .map_or(Totals::default(), |n| n.range(start, end))
    }
    pub fn before(&self, key: u64) -> Totals {
        key.checked_sub(1)
            .map_or(Totals::default(), |end| self.range(0, end))
    }
    // Row keys and drawing only need a prefix count, not tool and usage
    // aggregates. Follow one search path and read the subtree row counts.
    pub fn rows_before(&self, key: u64) -> usize {
        let mut node = self.root.as_deref();
        let mut rows = 0;
        while let Some(n) = node {
            if key < n.key {
                node = n.left.as_deref();
            } else if key == n.key {
                return rows + n.left.as_deref().map_or(0, |left| left.total.rows);
            } else {
                node = n.right.as_deref();
                rows += n.total.rows - node.map_or(0, |right| right.total.rows);
            }
        }
        rows
    }
    pub fn at_item(&self, mut item: usize) -> Option<(u64, &V)> {
        let mut node = self.root.as_deref();
        while let Some(n) = node {
            let left = total(&n.left).items;
            if item < left {
                node = n.left.as_deref();
                continue;
            }
            item -= left;
            let own = n.value.measure().items;
            if item < own {
                return Some((n.key, &n.value));
            }
            item -= own;
            node = n.right.as_deref();
        }
        None
    }
    pub fn at_row(&self, mut row: usize) -> Option<(u64, &V, usize)> {
        let mut node = self.root.as_deref();
        while let Some(n) = node {
            let left = total(&n.left).rows;
            if row < left {
                node = n.left.as_deref();
                continue;
            }
            row -= left;
            let own = n.value.measure().rows;
            if row < own {
                return Some((n.key, &n.value, row));
            }
            row -= own;
            node = n.right.as_deref();
        }
        None
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    impl Measured for Totals {
        fn measure(&self) -> Totals {
            *self
        }
    }
    fn validate<V: Measured>(node: &Link<V>) -> (i32, Totals) {
        let Some(n) = node else {
            return (0, Totals::default());
        };
        let (lh, ls) = validate(&n.left);
        let (rh, rs) = validate(&n.right);
        assert!((lh - rh).abs() <= 1);
        assert_eq!(n.height, 1 + lh.max(rh));
        assert!(n.left.as_ref().is_none_or(|l| l.max < n.key));
        assert!(n.right.as_ref().is_none_or(|r| r.min > n.key));
        let sum = ls + n.value.measure() + rs;
        assert_eq!(sum, n.total);
        (n.height, sum)
    }
    #[test]
    fn adversarial_prepend_and_append_orders_keep_logarithmic_height() {
        for descending in [false, true] {
            let mut t = Index::default();
            for i in 0..30000 {
                let key = if descending { 29999 - i } else { i };
                t.insert(
                    key,
                    Totals {
                        rows: 1,
                        items: 1,
                        ..Totals::default()
                    },
                );
            }
            let (h, total) = validate(&t.root);
            assert!(h < 24, "{h}");
            assert_eq!(total.items, 30000);
            for i in (0..30000).step_by(2) {
                t.remove(i);
            }
            let (h, total) = validate(&t.root);
            assert!(h < 24);
            assert_eq!(total.items, 15000);
            for i in 0..15000 {
                assert_eq!(t.at_row(i).unwrap().0, 2 * i as u64 + 1);
            }
        }
    }
    #[test]
    fn changing_weights_and_deleting_boundaries_match_an_ordered_model() {
        use std::collections::BTreeMap;
        let mut t = Index::default();
        let mut model = BTreeMap::new();
        let mut state = 7u64;
        for _ in 0..8000 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            let key = state % 251;
            if state.is_multiple_of(7) {
                t.remove(key);
                model.remove(&key);
            } else {
                let v = Totals {
                    rows: (state % 5) as usize,
                    items: 1,
                    failed: state.is_multiple_of(3) as usize,
                    work: Some(key),
                    ..Totals::default()
                };
                t.insert(key, v);
                model.insert(key, v);
            }
            validate(&t.root);
            let sum = model.values().fold(Totals::default(), |a, b| a + *b);
            assert_eq!(t.total(), sum);
            let lo = state % 251;
            let hi = (lo + 31).min(250);
            let expected = model
                .range(lo..=hi)
                .fold(Totals::default(), |a, (_, b)| a + *b);
            assert_eq!(t.range(lo, hi), expected);
            assert_eq!(t.rows_before(key), t.before(key).rows);
            assert_eq!(t.rows_before(u64::MAX), sum.rows);
            assert_eq!(
                t.floor(key).map(|(k, _)| k),
                model.range(..=key).next_back().map(|(&k, _)| k)
            );
            assert_eq!(
                t.next(key).map(|(k, _)| k),
                model
                    .range((std::ops::Bound::Excluded(key), std::ops::Bound::Unbounded))
                    .next()
                    .map(|(&k, _)| k)
            );
        }
        let mut row = 0;
        for (&key, v) in &model {
            for within in 0..v.rows {
                let (k, _, offset) = t.at_row(row).unwrap();
                assert_eq!((k, offset), (key, within));
                row += 1;
            }
        }
        assert!(t.at_row(row).is_none());
    }
}
