//! Bounded duplicate detector: remembers the most recent keys and forgets the oldest.

use std::collections::{HashSet, VecDeque};

pub struct Deduper {
    capacity: usize,
    seen: HashSet<String>,
    order: VecDeque<String>,
}

impl Deduper {
    pub fn new(capacity: usize) -> Self {
        Self { capacity: capacity.max(1), seen: HashSet::new(), order: VecDeque::new() }
    }

    /// Returns `true` if the key is new (and records it), `false` if it was seen recently.
    pub fn insert(&mut self, key: String) -> bool {
        if self.seen.contains(&key) {
            return false;
        }
        if self.order.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.seen.remove(&oldest);
            }
        }
        self.seen.insert(key.clone());
        self.order.push_back(key);
        true
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_duplicates_and_forgets_oldest() {
        let mut d = Deduper::new(2);
        assert!(d.insert("a".into()));
        assert!(!d.insert("a".into()));
        assert!(d.insert("b".into()));
        assert!(d.insert("c".into())); // evicts "a"
        assert_eq!(d.len(), 2);
        assert!(d.insert("a".into())); // forgotten, so new again
        assert!(!d.insert("c".into()));
    }
}
