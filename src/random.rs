//! Picking things at random.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};

pub struct Kind {
    pub key: char,
    pub label: &'static str,
    pub one: &'static str,
    pub many: &'static str,
}

pub const SONGS: usize = 0;
pub const ALBUMS: usize = 1;

pub const KINDS: [Kind; 3] = [
    Kind { key: 's', label: "Songs", one: "song", many: "songs" },
    Kind { key: 'b', label: "Albums", one: "album", many: "albums" },
    Kind { key: 'a', label: "Artists, with all their songs", one: "artist", many: "artists" },
];

/// `n` different items in random order, or all of them if there aren't that many.
pub fn pick<T>(mut from: Vec<T>, n: usize) -> Vec<T> {
    // The standard library seeds its hash maps from the system's randomness; borrow that.
    let source = RandomState::new();
    let n = n.min(from.len());
    for i in 0..n {
        let mut h = source.build_hasher();
        h.write_usize(i);
        let j = i + (h.finish() % (from.len() - i) as u64) as usize;
        from.swap(i, j);
    }
    from.truncate(n);
    from
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_picks_the_same_thing_twice() {
        let mut p = pick((0..100).collect(), 60);
        assert_eq!(p.len(), 60);
        p.sort();
        p.dedup();
        assert_eq!(p.len(), 60);
        assert_eq!(pick(vec![1, 2], 10).len(), 2);
        assert!(pick(Vec::<u8>::new(), 3).is_empty());
    }

    #[test]
    fn everything_has_a_fair_chance() {
        let mut seen = [0; 10];
        for _ in 0..5000 {
            pick((0..10).collect::<Vec<usize>>(), 2).into_iter().for_each(|i| seen[i] += 1);
        }
        assert!(seen.iter().all(|n| (800..1200).contains(n)), "{seen:?}");
    }
}
