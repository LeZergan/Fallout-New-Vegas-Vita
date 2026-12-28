//! Files that are there and could not be read: asked for again after a while, a few times.
//! A read the card refused once left a hole in the world (no ground, no collision, no
//! navmesh) for as long as the place was kept.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant};

/// Times one is asked for again before it counts as not there (a damaged file stays so).
const TIMES: u32 = 4;
/// The first pause; each after it is twice as long: 1.5 s in all.
const PAUSE: Duration = Duration::from_millis(100);

/// What `read` gives, begun again when it dies halfway (no memory for a moment), at last None. Who asked a worker waits
/// for the answer: with none, a square stayed "being read" and the place never came (Vita, 2026-12-28).
pub fn tried<T>(mut read: impl FnMut() -> T) -> Option<T> {
    for n in 0..TIMES {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(&mut read)) {
            Ok(t) => return Some(t),
            Err(_) => std::thread::sleep(PAUSE * 2u32.pow(n)),
        }
    }
    None
}

/// What is to be asked for again, by its key: the times it failed and when it is due.
pub struct Again<K>(HashMap<K, (u32, Instant)>);

impl<K> Default for Again<K> {
    fn default() -> Self {
        Again(HashMap::new())
    }
}

impl<K: Hash + Eq> Again<K> {
    /// `k` could not be read: whether it is worth another go.
    pub fn failed(&mut self, k: K, now: Instant) -> bool {
        let n = self.0.get(&k).map_or(0, |t| t.0);
        if n >= TIMES {
            self.0.remove(&k);
            return false;
        }
        self.0.insert(k, (n + 1, now + PAUSE * 2u32.pow(n)));
        true
    }

    /// `k` failed and its pause is not over.
    pub fn waits(&self, k: &K, now: Instant) -> bool {
        self.0.get(k).is_some_and(|t| t.1 > now)
    }

    /// `k` is in.
    pub fn done(&mut self, k: &K) {
        if !self.0.is_empty() {
            self.0.remove(k);
        }
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.0.retain(|k, _| keep(k));
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_that_dies_is_begun_again_and_always_answers() {
        let mut n = 0;
        let third = tried(|| {
            n += 1;
            assert!(n > 2, "no memory");
            n
        });
        assert_eq!((third, tried(|| 7)), (Some(3), Some(7)));
        assert_eq!(tried(|| -> u32 { panic!("never any") }), None);
    }

    #[test]
    fn a_failed_read_is_asked_for_again_a_few_times_then_given_up() {
        let (mut a, t) = (Again::default(), Instant::now());
        assert!(!a.waits(&1, t));
        assert!(a.failed(1, t));
        assert!(a.waits(&1, t) && !a.waits(&1, t + PAUSE) && !a.waits(&2, t));
        assert!((1..TIMES).all(|_| a.failed(1, t)));
        assert!(!a.failed(1, t) && a.is_empty());
    }

    #[test]
    fn one_that_came_in_starts_anew() {
        let (mut a, t) = (Again::default(), Instant::now());
        for _ in 0..10 {
            assert!(a.failed(1, t));
            a.done(&1);
        }
        assert!(a.is_empty());
    }
}
