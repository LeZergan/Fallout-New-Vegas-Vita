//! Many cells cooked at once, with the files one thread would have written.
//!
//! A cell's file depends on the game's data alone, so cells go to worker threads in any order.
//! What cells have in common (decoded models, cooked textures, a worldspace's persistent
//! references) is worked out once, by the first worker that asks, and shared; a worker that
//! asks meanwhile waits for it. Each worker has its own open archives (a reader seeks).

use crate::{Cooker, CookStats};
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// A map whose values are computed once each, whichever thread asks first.
pub struct Memo<K, V>(Mutex<HashMap<K, Arc<OnceLock<V>>>>);

impl<K, V> Default for Memo<K, V> {
    fn default() -> Self {
        Memo(Mutex::new(HashMap::new()))
    }
}

impl<K: Eq + Hash, V: Clone> Memo<K, V> {
    /// The value of `key`, computed with `make` the first time. Other keys are not held up.
    pub fn get(&self, key: K, make: impl FnOnce() -> V) -> V {
        let slot = self.0.lock().unwrap_or_else(|e| e.into_inner()).entry(key).or_default().clone();
        slot.get_or_init(make).clone()
    }
}

/// Worker threads for a cook: every hardware thread but one (`NVV_THREADS` names another
/// number), at most 24: past that the disk and memory hold them up.
pub fn threads() -> usize {
    if let Some(n) = std::env::var("NVV_THREADS").ok().and_then(|s| s.parse::<usize>().ok()) {
        return n.clamp(1, 64);
    }
    std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1)).clamp(1, 24)
}

/// `job` on every item, on every thread of [`threads`]; the results in the items' order.
pub fn each<T: Sync, R: Send>(items: &[T], job: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let take = || {
        let mut mine = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(i) else { return mine };
            mine.push((i, job(item)));
        }
    };
    let mut done: Vec<(usize, R)> = std::thread::scope(|s| {
        let running: Vec<_> = (0..threads().min(items.len())).map(|_| s.spawn(&take)).collect();
        running.into_iter().flat_map(|r| r.join().expect("cook worker")).collect()
    });
    done.sort_unstable_by_key(|d| d.0);
    done.into_iter().map(|d| d.1).collect()
}

impl CookStats {
    pub fn add(&mut self, o: CookStats) {
        for (k, n) in o.markers_skipped {
            *self.markers_skipped.entry(k).or_default() += n;
        }
        self.cells += o.cells;
        self.instances += o.instances;
        self.models += o.models;
        self.models_failed += o.models_failed;
        self.speedtrees_skipped += o.speedtrees_skipped;
        self.tree_billboards += o.tree_billboards;
        self.grass += o.grass;
        self.posed_clutter += o.posed_clutter;
        self.loose_left_out += o.loose_left_out;
        self.out_of_range_instances += o.out_of_range_instances;
        self.batches += o.batches;
        self.vertices += o.vertices;
        self.triangles += o.triangles;
        self.far_triangles.iter_mut().zip(o.far_triangles).for_each(|(a, b)| *a += b);
        self.empty_triangles += o.empty_triangles;
        self.solid_triangles += o.solid_triangles;
        self.glowing += o.glowing;
        self.clear_triangles += o.clear_triangles;
        self.buried_triangles += o.buried_triangles;
        self.cell_bytes += o.cell_bytes;
        self.textures += o.textures;
        self.textures_missing += o.textures_missing;
        self.texture_bytes_in += o.texture_bytes_in;
        self.texture_bytes_out += o.texture_bytes_out;
    }
}

impl<'a> Cooker<'a> {
    /// Runs `job` on every item, many at once; the results in the items' order. The first
    /// error stops the rest and is returned.
    pub fn fan_out<T: Sync, R: Send>(&mut self, items: &[T], job: impl Fn(&mut Cooker<'a>, &T) -> std::io::Result<R> + Sync) -> std::io::Result<Vec<R>> {
        let n = threads().min(items.len());
        if n <= 1 {
            return items.iter().map(|i| job(self, i)).collect();
        }
        let mut workers: Vec<Cooker<'a>> = (0..n).map(|_| self.worker()).collect();
        let next = AtomicUsize::new(0);
        let stop = AtomicBool::new(false);
        let failed: Mutex<Option<std::io::Error>> = Mutex::new(None);
        let mut done: Vec<(usize, R)> = std::thread::scope(|s| {
            let handles: Vec<_> = workers
                .iter_mut()
                .map(|w| {
                    let (next, stop, failed, job) = (&next, &stop, &failed, &job);
                    s.spawn(move || {
                        let mut out = Vec::new();
                        while !stop.load(Ordering::Relaxed) {
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            let Some(item) = items.get(i) else { break };
                            match job(w, item) {
                                Ok(r) => out.push((i, r)),
                                Err(e) => {
                                    stop.store(true, Ordering::Relaxed);
                                    failed.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert(e);
                                }
                            }
                        }
                        out
                    })
                })
                .collect();
            handles.into_iter().flat_map(|h| h.join().unwrap_or_else(|p| std::panic::resume_unwind(p))).collect()
        });
        for w in workers {
            self.take_back(w);
        }
        if let Some(e) = failed.into_inner().unwrap_or_else(|p| p.into_inner()) {
            return Err(e);
        }
        done.sort_by_key(|d| d.0);
        Ok(done.into_iter().map(|d| d.1).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_made_once_under_contention() {
        let memo: Memo<u32, usize> = Memo::default();
        let made = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for k in 0..100 {
                        let v = memo.get(k, || {
                            made.fetch_add(1, Ordering::Relaxed);
                            k as usize * 2
                        });
                        assert_eq!(v, k as usize * 2);
                    }
                });
            }
        });
        assert_eq!(made.load(Ordering::Relaxed), 100);
    }
}
